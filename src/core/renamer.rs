//! Renames files on disk without ever overwriting one.
//!
//! Every step is written to a journal in the project folder before it is taken.
//! If the app stops half way, the journal says where each file is, and opening
//! the project again finishes the job.

use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use super::naming_engine::split_extension;

const JOURNAL: &str = "rename-journal.txt";
/// Follows the step that did not work.
const FAILED: &str = "!";
const UPDATE_EVERY: Duration = Duration::from_millis(80);

/// A file to rename. Paths are absolute, or relative to the project folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move {
    pub sample: i64,
    pub from: PathBuf,
    pub to: PathBuf,
}

/// The files of one rename batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameWork {
    pub batch: i64,
    pub project_folder: PathBuf,
    pub moves: Vec<Move>,
}

/// Where a file ended up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub sample: i64,
    pub path: PathBuf,
    pub error: Option<String>,
}

#[derive(Debug)]
pub enum RenameEvent {
    Progress { done: usize, total: usize },
    Finished(Vec<Outcome>),
}

/// Renaming on a worker thread.
#[derive(Debug)]
pub struct RenameJob {
    pub batch: i64,
    pub events: Receiver<RenameEvent>,
    worker: Option<JoinHandle<()>>,
}

impl RenameJob {
    pub fn start(work: RenameWork, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, events) = channel();
        let batch = work.batch;
        let worker = std::thread::Builder::new().name("renamer".to_owned()).spawn(move || {
            let total = work.moves.len();
            let mut last_update = Instant::now();
            let outcomes = run(&work, |done| {
                if last_update.elapsed() >= UPDATE_EVERY {
                    last_update = Instant::now();
                    let _ = sender.send(RenameEvent::Progress { done, total });
                    wake();
                }
            });
            // The receiver waits for this even when the app is closing.
            let _ = sender.send(RenameEvent::Finished(outcomes));
            wake();
        })?;
        Ok(Self { batch, events, worker: Some(worker) })
    }

    /// Waits until every file has been dealt with.
    pub fn join(&mut self) {
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the renamer panicked");
        }
    }
}

/// Renames the files and reports where each one is. Call [`forget_journal`]
/// once the result is stored.
pub fn run(work: &RenameWork, mut progress: impl FnMut(usize)) -> Vec<Outcome> {
    let mut disk = match Disk::start(&work.project_folder, work.batch) {
        Ok(disk) => disk,
        Err(error) => {
            tracing::error!(%error, "no journal, so nothing is renamed");
            let reason = format!("the project folder can't be written to: {error}");
            return work
                .moves
                .iter()
                .map(|item| Outcome {
                    sample: item.sample,
                    path: item.from.clone(),
                    error: Some(reason.clone()),
                })
                .collect();
        }
    };

    // A name that another file is waiting for is given up first.
    let targets: HashMap<String, i64> =
        work.moves.iter().map(|item| (key(&item.to), item.sample)).collect();
    let mut at: HashMap<i64, PathBuf> = HashMap::new();
    let mut blocked: HashMap<i64, String> = HashMap::new();
    for item in &work.moves {
        if targets.get(&key(&item.from)).is_some_and(|waiting| *waiting != item.sample) {
            let temporary = temporary_path(work.batch, item);
            match disk.rename(item.sample, &item.from, &temporary) {
                Ok(()) => drop(at.insert(item.sample, temporary)),
                Err(error) => drop(blocked.insert(item.sample, explain(&error))),
            }
        }
    }

    let mut outcomes = Vec::with_capacity(work.moves.len());
    for (index, item) in work.moves.iter().enumerate() {
        let mut outcome = Outcome { sample: item.sample, path: item.from.clone(), error: None };
        if let Some(reason) = blocked.remove(&item.sample) {
            outcome.error = Some(reason);
        } else {
            let temporary = at.remove(&item.sample);
            let from = temporary.as_ref().unwrap_or(&item.from);
            match disk.rename(item.sample, from, &item.to) {
                Ok(()) => outcome.path = item.to.clone(),
                Err(error) => {
                    outcome.error = Some(explain(&error));
                    if let Some(temporary) = temporary {
                        outcome.path = disk.put_back(item, temporary);
                    }
                }
            }
        }
        if let Some(reason) = &outcome.error {
            tracing::warn!(from = %item.from.display(), to = %item.to.display(), reason, "not renamed");
        }
        outcomes.push(outcome);
        progress(index + 1);
    }
    outcomes
}

/// Works out what an interrupted batch had done, and gives files that were
/// left under a temporary name a proper one.
pub fn recover(work: &RenameWork) -> Vec<Outcome> {
    let journal = work.project_folder.join(JOURNAL);
    let text = std::fs::read_to_string(&journal).unwrap_or_default();
    let exists = |path: &Path| work.project_folder.join(path).symlink_metadata().is_ok();
    let mut at: HashMap<i64, PathBuf> =
        work.moves.iter().map(|item| (item.sample, item.from.clone())).collect();

    // A step that was cut off while it was written was never taken.
    let complete = text.rfind('\n').map_or("", |end| &text[..end]);
    // Without its own header, the journal is left over from another batch.
    let steps = complete.strip_prefix(&header(work.batch)).unwrap_or_default();
    let mut lines = steps.lines().filter(|line| !line.is_empty()).peekable();
    while let Some(line) = lines.next() {
        let mut parts = line.split('\t');
        let (Some(sample), Some(from), Some(to)) =
            (parts.next().and_then(|id| id.parse::<i64>().ok()), parts.next(), parts.next())
        else {
            continue;
        };
        let happened = match lines.peek() {
            Some(&FAILED) => false,
            Some(_) => true,
            // The last step was started, but maybe not finished.
            // Both names of a change in case exist, as far as Windows says.
            None if key(Path::new(from)) == key(Path::new(to)) => {
                has_exact_name(&work.project_folder.join(to))
            }
            None => !exists(Path::new(from)) && exists(Path::new(to)),
        };
        if happened {
            at.insert(sample, PathBuf::from(to));
        }
    }

    // Journal lines can be lost in a power cut. The disk itself still shows a
    // rename whose old name is gone and whose new one nobody else has.
    let mut claimed: HashSet<PathBuf> = at.values().cloned().collect();
    for item in &work.moves {
        if at[&item.sample] == item.from
            && !exists(&item.from)
            && exists(&item.to)
            && claimed.insert(item.to.clone())
        {
            at.insert(item.sample, item.to.clone());
        }
    }

    let mut disk = Disk { folder: work.project_folder.clone(), journal: None };
    work.moves
        .iter()
        .map(|item| {
            let mut path = at.remove(&item.sample).unwrap_or_else(|| item.from.clone());
            if path == temporary_path(work.batch, item) {
                path = match disk.rename(item.sample, &path, &item.to) {
                    Ok(()) => item.to.clone(),
                    Err(_) => disk.put_back(item, path),
                };
            }
            let error = (path != item.to).then(|| "RUMBLE was closed too early".to_owned());
            Outcome { sample: item.sample, path, error }
        })
        .collect()
}

/// Whether a file has this name with the same capitals.
fn has_exact_name(path: &Path) -> bool {
    let entries = path.parent().and_then(|folder| std::fs::read_dir(folder).ok());
    entries.is_some_and(|entries| {
        entries.flatten().any(|entry| Some(entry.file_name().as_os_str()) == path.file_name())
    })
}

/// Removes the journal once the project file has the result.
pub fn forget_journal(project_folder: &Path) {
    match std::fs::remove_file(project_folder.join(JOURNAL)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => {
            tracing::warn!(%error, "the rename journal was not removed");
        }
        _ => {}
    }
}

/// Windows compares filenames without case.
pub fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn header(batch: i64) -> String {
    format!("RUMBLE rename {batch}")
}

fn temporary_path(batch: i64, item: &Move) -> PathBuf {
    item.from.with_file_name(format!("~rumble-{batch}-{}.tmp", item.sample))
}

/// The disk, with a record of every step taken on it.
struct Disk {
    folder: PathBuf,
    journal: Option<File>,
}

impl Disk {
    fn start(folder: &Path, batch: i64) -> io::Result<Self> {
        let mut journal = File::create(folder.join(JOURNAL))?;
        journal.write_all(format!("{}\n", header(batch)).as_bytes())?;
        Ok(Self { folder: folder.to_path_buf(), journal: Some(journal) })
    }

    fn rename(&mut self, sample: i64, from: &Path, to: &Path) -> io::Result<()> {
        if let Some(journal) = &mut self.journal {
            let (Some(from), Some(to)) = (plain(from), plain(to)) else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "unusual path"));
            };
            // One write, so a crash can't leave half a line and then a step.
            journal.write_all(format!("{sample}\t{from}\t{to}\n").as_bytes())?;
        }
        let result =
            renamore::rename_exclusive_fallback(self.folder.join(from), self.folder.join(to));
        if result.is_err()
            && let Some(journal) = &mut self.journal
        {
            journal.write_all(format!("{FAILED}\n").as_bytes())?;
        }
        result.map(drop)
    }

    /// Gives a file its old name again, or one close to it if that is taken.
    /// Returns where it is now.
    fn put_back(&mut self, item: &Move, temporary: PathBuf) -> PathBuf {
        let name = item.from.file_name().unwrap_or_default().to_string_lossy();
        let (stem, extension) = split_extension(&name);
        let others = (2..100)
            .map(|number| item.from.with_file_name(format!("{stem} ({number}){extension}")));
        for candidate in std::iter::once(item.from.clone()).chain(others) {
            match self.rename(item.sample, &temporary, &candidate) {
                Ok(()) => return candidate,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    tracing::error!(%error, path = %temporary.display(), "file keeps a temporary name");
                    break;
                }
            }
        }
        temporary
    }
}

/// A path that can be a field in the journal.
fn plain(path: &Path) -> Option<&str> {
    path.to_str().filter(|text| !text.contains(['\t', '\n', '\r']))
}

fn explain(error: &io::Error) -> String {
    /// `ERROR_SHARING_VIOLATION`
    const IN_USE: i32 = 32;
    match error.kind() {
        io::ErrorKind::AlreadyExists => "a file with the new name is already there".to_owned(),
        io::ErrorKind::NotFound => "the file is not there any more".to_owned(),
        _ if cfg!(windows) && error.raw_os_error() == Some(IN_USE) => {
            "another program is using the file".to_owned()
        }
        io::ErrorKind::PermissionDenied => "the file or folder is protected".to_owned(),
        _ => error.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn folder_with(names: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in names {
            fs::write(dir.path().join(name), name).unwrap();
        }
        dir
    }

    fn work(dir: &tempfile::TempDir, moves: &[(&str, &str)]) -> RenameWork {
        let moves = moves.iter().zip(1..).map(|((from, to), sample)| Move {
            sample,
            from: from.into(),
            to: to.into(),
        });
        RenameWork { batch: 5, project_folder: dir.path().to_path_buf(), moves: moves.collect() }
    }

    /// Which original each name now holds.
    fn contents(dir: &tempfile::TempDir) -> Vec<(String, String)> {
        let mut found: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_name() != JOURNAL)
            .map(|entry| {
                let name = entry.file_name().into_string().unwrap();
                (name, fs::read_to_string(entry.path()).unwrap())
            })
            .collect();
        found.sort();
        found
    }

    fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
        expected.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect()
    }

    #[test]
    fn chains_swaps_and_case_changes_work() {
        let dir = folder_with(&["1", "2", "3", "a", "b", "clap"]);
        let work = work(
            &dir,
            &[("1", "2"), ("2", "3"), ("3", "4"), ("a", "b"), ("b", "a"), ("clap", "CLAP")],
        );
        let outcomes = run(&work, |_| ());
        assert!(outcomes.iter().all(|outcome| outcome.error.is_none()), "{outcomes:?}");
        assert_eq!(
            contents(&dir),
            pairs(&[("2", "1"), ("3", "2"), ("4", "3"), ("CLAP", "clap"), ("a", "b"), ("b", "a")])
        );
        // The same after reading it back from the journal.
        assert_eq!(recover(&work), outcomes);
        forget_journal(dir.path());
        assert!(!dir.path().join(JOURNAL).exists());
    }

    #[test]
    fn nothing_is_overwritten_and_nothing_is_lost() {
        let dir = folder_with(&["1", "2", "taken"]);
        // "2" steps aside for "1", but then can't have its own new name.
        let work = work(&dir, &[("1", "2"), ("2", "taken"), ("gone", "new")]);
        let outcomes = run(&work, |_| ());
        assert_eq!(outcomes[0].error, None);
        assert_eq!(outcomes[1].path, PathBuf::from("2 (2)"));
        assert!(outcomes[1].error.is_some() && outcomes[2].error.is_some());
        assert_eq!(contents(&dir), pairs(&[("2", "1"), ("2 (2)", "2"), ("taken", "taken")]));
        let recovered = recover(&work);
        assert_eq!(recovered[1].path, outcomes[1].path);
    }

    /// Stops after every possible step and checks that recovery always leaves
    /// each file with a proper name and knows which one it is.
    #[test]
    fn an_interruption_at_any_point_is_recovered() {
        let names = ["1", "2", "a", "b", "x"];
        let moves = [("1", "2"), ("2", "3"), ("a", "b"), ("b", "a"), ("x", "y")];
        let full = folder_with(&names);
        run(&work(&full, &moves), |_| ());
        let journal = fs::read_to_string(full.path().join(JOURNAL)).unwrap();
        let lines: Vec<&str> = journal.lines().skip(1).collect();
        assert_eq!(lines.len(), 8, "{journal}");

        for written in 0..=lines.len() {
            for last_taken in [false, true] {
                let dir = folder_with(&names);
                let taken = if last_taken { written } else { written.saturating_sub(1) };
                for line in &lines[..taken] {
                    let parts: Vec<&str> = line.split('\t').collect();
                    fs::rename(dir.path().join(parts[1]), dir.path().join(parts[2])).unwrap();
                }
                let text: String =
                    lines[..written].iter().map(|line| format!("{line}\n")).collect();
                let text = format!("{}\n{text}9\t1", header(5));
                fs::write(dir.path().join(JOURNAL), text).unwrap();

                let work = work(&dir, &moves);
                let outcomes = recover(&work);
                let found: HashMap<String, String> = contents(&dir).into_iter().collect();
                assert_eq!(found.len(), names.len());
                for (outcome, item) in outcomes.iter().zip(&work.moves) {
                    let path = outcome.path.to_str().unwrap();
                    assert!(!path.contains("~rumble"), "{written} {last_taken}: {path}");
                    assert_eq!(found[path], item.from.to_str().unwrap(), "{written} {last_taken}");
                }
            }
        }
    }
}
