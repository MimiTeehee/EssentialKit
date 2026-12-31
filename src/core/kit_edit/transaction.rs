//! Changes files inside a folder that has to survive anything: all of the
//! changes happen, or none of them.
//!
//! 1. New files are finished in a `~rumble-save-…` folder beside the kit, so on
//!    the same drive. Files that will be replaced or removed are copied to the
//!    backup and compared with it. Until here, the kit is only read.
//! 2. The list of steps is written to a journal.
//! 3. Files leave their places, folders go and come, and files take their new
//!    places. Each step is a rename that never overwrites.
//!
//! If a step fails, the journal is undone from the back. If RUMBLE or the PC
//! stops halfway, [`recover`] does the same the next time.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File, FileTimes, TryLockError},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use super::{At, KitError, Result, changed_at, key, refused};
use crate::{
    core::{
        audio_trim::{Trim, TrimError, Wav},
        export_engine::{join, rename, zip_time},
        image_engine,
        image_fit::Cut,
        importer::now,
    },
    utils::filesystem::{safe_component, write_atomic},
};

const STAGING: &str = "~rumble-save-";
/// The id of the edited kit that a staging folder belongs to, and the name of
/// its folder.
const OWNER: &str = "kit.txt";
/// Held for as long as a save is running.
const LOCK: &str = "lock";
/// The list of steps, there while the kit is being changed. Its name says how
/// far the save is, and changes in one step. With this one, files only leave the
/// kit.
const LEAVING: &str = "leaving.toml";
/// Everything that had to leave has left, and files take their new places.
const ARRIVING: &str = "arriving.toml";
const DONE: &str = "done.toml";
const OLD: &str = "old-";
const NEW: &str = "new-";

/// How a file looked when the user agreed to the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    /// Milliseconds since 1970.
    pub changed: u64,
}

impl Stamp {
    fn of(found: &fs::Metadata) -> Self {
        Self { size: found.len(), changed: changed_at(found) }
    }
}

/// A file that leaves its place, because it is moved, replaced or removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leaving {
    pub path: String,
    pub stamp: Stamp,
}

/// Where the contents of a file come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A copy of a file, which can be anywhere.
    Copy(PathBuf),
    Bytes(Vec<u8>),
    Cut(PathBuf, Cut),
    /// A WAV of a part of a sample.
    Trimmed(PathBuf, Trim),
    /// The file itself, from [`Work::leaving`].
    Moved(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arriving {
    pub path: String,
    pub source: Source,
}

/// Changes to a folder. All paths start from `root` and have `/` between
/// levels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Work {
    /// The folder that the kit is in.
    pub root: PathBuf,
    /// Folder name of the kit, which the paths start with.
    pub kit: String,
    /// What the kit's folder is called in the end.
    pub rename_to: Option<String>,
    /// Tells the projects that edit kits apart.
    pub id: String,
    /// Where the folder with the backup goes. Can be on another drive.
    pub backups: PathBuf,
    pub leaving: Vec<Leaving>,
    /// Folders that go if nothing is left in them.
    pub remove_folders: Vec<String>,
    /// Folders that have to be there. Those around them are made too.
    pub make_folders: Vec<String>,
    pub arriving: Vec<Arriving>,
    /// Kept for [`Recovery::Finished`].
    pub note: String,
}

impl Work {
    pub fn is_empty(&self) -> bool {
        self.leaving.is_empty()
            && self.arriving.is_empty()
            && self.make_folders.is_empty()
            && self.remove_folders.is_empty()
            && self.rename_to.is_none()
    }
}

/// What [`recover`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Recovery {
    #[default]
    Nothing,
    /// The kit is as it was before the save.
    PutBack,
    /// The save had happened. Has [`Work::note`].
    Finished(String),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// Has everything that was replaced or removed. `None` if nothing was.
    pub backup: Option<PathBuf>,
    /// A temporary folder that could not be removed. The save itself is fine.
    pub leftover: Option<PathBuf>,
    /// Only the temporary folder knows of the save. [`recover`] removes it.
    pub unknown: bool,
}

/// Paths start from the root, so the kit can be on a drive that gets another
/// letter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    /// Out of the kit, to this name in the staging folder.
    Take {
        path: String,
        staged: String,
    },
    RemoveFolder {
        path: String,
    },
    MakeFolder {
        path: String,
    },
    /// Into the kit, from this name in the staging folder.
    Put {
        staged: String,
        path: String,
    },
    /// The kit's own folder.
    Rename {
        from: String,
        to: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    note: String,
    steps: Vec<Step>,
}

/// Makes the changes. When this fails, the folder is as it was, unless the
/// error is [`KitError::NotRestored`].
///
/// `finished` is called once the save has happened, and before the staging folder
/// goes. If it returns `false`, that folder stays for [`recover`]. `progress` is called before each step.
pub fn run(
    work: &Work,
    cancel: &AtomicBool,
    progress: impl FnMut(usize, usize, &str),
    finished: impl FnOnce() -> bool,
) -> Result<Outcome> {
    run_with(work, cancel, progress, finished, |_| Ok(()))
}

/// `before` is called before each step in the kit. Tests make it fail.
fn run_with(
    work: &Work,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
    finished: impl FnOnce() -> bool,
    before: impl FnMut(usize) -> Result<()>,
) -> Result<Outcome> {
    if is_unfinished(work) {
        return refused("an earlier save of this kit was cut off. Open the kit again first");
    }
    let staging = Staging::create(work)?;
    let mut backup = None;
    let prepared = prepare(work, &staging, &mut backup, cancel, &mut progress);
    let result = prepared.and_then(|steps| commit(work, &staging, &steps, &mut progress, before));
    if let Err(error) = result {
        if !matches!(error, KitError::NotRestored { .. }) {
            staging.finish();
            // Nothing was replaced or removed, so it would only confuse.
            if let Some(backup) = backup {
                remove_all(&backup);
            }
        }
        return Err(error);
    }
    if !finished() {
        return Ok(Outcome { backup, leftover: None, unknown: true });
    }
    let folder = staging.folder.clone();
    let leftover = (!staging.finish()).then_some(folder);
    Ok(Outcome { backup, leftover, unknown: false })
}

/// Makes the new files and the backup, and decides on the steps.
fn prepare(
    work: &Work,
    staging: &Staging,
    backup: &mut Option<PathBuf>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize, &str),
) -> Result<Vec<Step>> {
    let moved: HashSet<&str> = work
        .arriving
        .iter()
        .filter_map(|file| match &file.source {
            Source::Moved(from) => Some(from.as_str()),
            _ => None,
        })
        .collect();
    let lost: Vec<&Leaving> =
        work.leaving.iter().filter(|file| !moved.contains(file.path.as_str())).collect();
    let made = work.arriving.iter().filter(|file| !matches!(file.source, Source::Moved(_)));
    let total = lost.len() + made.count();
    let mut done = 0;
    let mut next = |path: &str| {
        done += 1;
        progress(done, total, path.rsplit('/').next().unwrap_or_default());
        if cancel.load(Ordering::Relaxed) { Err(KitError::Cancelled) } else { Ok(()) }
    };

    if !lost.is_empty() {
        let folder = &*backup.insert(create_backup(&work.backups, &work.kit)?);
        for file in &lost {
            next(&file.path)?;
            let from = join(&work.root, &file.path);
            check_stamp(&from, file)?;
            let to = join(folder, &file.path);
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).at(parent.display())?;
            }
            copy(&from, &to, cancel)?;
            if !same_contents(&from, &to, cancel)? {
                return refused(format!("the backup of {} is not the same", file.path));
            }
        }
    }

    let mut steps = Vec::new();
    let mut staged = HashMap::new();
    for (index, file) in work.leaving.iter().enumerate() {
        let name = format!("{OLD}{index}");
        if staged.insert(file.path.as_str(), name.clone()).is_some() {
            return refused(format!("{} would leave twice", file.path));
        }
        steps.push(Step::Take { path: file.path.clone(), staged: name });
    }
    let mut remove = work.remove_folders.clone();
    // Folders inside others go first.
    remove.sort_by_key(|path| std::cmp::Reverse(path.matches('/').count()));
    steps.extend(remove.iter().cloned().map(|path| Step::RemoveFolder { path }));

    let removed: HashSet<String> = remove.iter().map(|path| key(path)).collect();
    let mut known = HashSet::new();
    let around = work.arriving.iter().filter_map(|file| Some(file.path.rsplit_once('/')?.0));
    for folder in work.make_folders.iter().map(String::as_str).chain(around) {
        let ends = folder.match_indices('/').map(|(at, _)| at).chain([folder.len()]);
        for path in ends.map(|end| &folder[..end]) {
            // A step for a folder that was there before would remove it in an undo.
            // For Windows, `Kicks` is there as long as `kicks` is.
            let there = join(&work.root, path).is_dir() && !removed.contains(&key(path));
            if known.insert(path) && !there {
                steps.push(Step::MakeFolder { path: path.to_owned() });
            }
        }
    }

    for (index, file) in work.arriving.iter().enumerate() {
        let name = match &file.source {
            // Taken out of the map, because a file can only go to one place.
            Source::Moved(from) => match staged.remove(from.as_str()) {
                Some(name) => name,
                None => return refused(format!("{from} can't be moved to {}", file.path)),
            },
            source => {
                next(&file.path)?;
                let name = format!("{NEW}{index}");
                let to = staging.folder.join(&name);
                match source {
                    Source::Copy(from) => copy(from, &to, cancel)?,
                    Source::Bytes(bytes) => write(&to, bytes)?,
                    Source::Cut(from, cut) => {
                        let made = image_engine::cut(from, cut).map_err(|error| {
                            KitError::Refused(format!("{}: {error}", from.display()))
                        })?;
                        write(&to, &made)?;
                    }
                    Source::Trimmed(from, trim) => write_trimmed(from, *trim, &to, cancel)?,
                    Source::Moved(_) => {}
                }
                name
            }
        };
        steps.push(Step::Put { staged: name, path: file.path.clone() });
    }
    if let Some(to) = work.rename_to.clone() {
        steps.push(Step::Rename { from: work.kit.clone(), to });
    }
    Ok(steps)
}

fn commit(
    work: &Work,
    staging: &Staging,
    steps: &[Step],
    progress: &mut dyn FnMut(usize, usize, &str),
    mut before: impl FnMut(usize) -> Result<()>,
) -> Result<()> {
    let journal = Journal { note: work.note.clone(), steps: steps.to_vec() };
    let text = toml::to_string(&journal).map_err(io::Error::other).at("The list of steps")?;
    write_atomic(&staging.folder.join(LEAVING), text.as_bytes()).at(staging.folder.display())?;

    let stamps: HashMap<&str, &Leaving> =
        work.leaving.iter().map(|file| (file.path.as_str(), file)).collect();
    let mark = |from: &str, to: &str| {
        rename(&staging.folder.join(from), &staging.folder.join(to)).at(staging.folder.display())
    };
    let mut all = || {
        let mut arriving = false;
        for (index, step) in steps.iter().enumerate() {
            let (Step::Take { path, .. }
            | Step::Put { path, .. }
            | Step::MakeFolder { path }
            | Step::RemoveFolder { path }
            | Step::Rename { from: path, .. }) = step;
            progress(index, steps.len(), path.rsplit('/').next().unwrap_or_default());
            before(index)?;
            if step.arrives() && !arriving {
                mark(LEAVING, ARRIVING)?;
                arriving = true;
            }
            if let Step::Take { path, .. } = step {
                // The backup has what was there before, not what is there now.
                check_stamp(&join(&work.root, path), stamps[path.as_str()])?;
            }
            step.take(&work.root, &staging.folder)?;
        }
        // From here on, the save has happened.
        mark(if arriving { ARRIVING } else { LEAVING }, DONE)
    };
    let Err(cause) = all() else { return Ok(()) };
    if undo(&work.root, &staging.folder, steps) {
        Err(cause)
    } else {
        let folder = staging.folder.clone();
        Err(KitError::NotRestored { cause: Box::new(cause), folder })
    }
}

impl Step {
    /// Whether it puts something in its new place.
    fn arrives(&self) -> bool {
        matches!(self, Self::Put { .. } | Self::Rename { .. })
    }

    fn take(&self, root: &Path, staging: &Path) -> Result<()> {
        match self {
            Self::Take { path, staged } => {
                rename(&join(root, path), &staging.join(staged)).at(path)
            }
            Self::Put { staged, path } => rename(&staging.join(staged), &join(root, path)).at(path),
            Self::MakeFolder { path } => {
                let folder = join(root, path);
                match fs::create_dir(&folder) {
                    Err(_) if folder.is_dir() => Ok(()),
                    result => result.at(path),
                }
            }
            Self::RemoveFolder { path } => {
                // Only works while it is empty. Otherwise it stays, and that is fine.
                if let Err(error) = fs::remove_dir(join(root, path)) {
                    tracing::warn!(%error, path, "folder stays");
                }
                Ok(())
            }
            Self::Rename { from, to } => rename(&root.join(from), &root.join(to)).at(to),
        }
    }
}

/// Puts everything back, however many of the steps were taken. Looks only at
/// the disk, so it can be called again after it was cut off itself. Returns
/// whether every file is back.
fn undo(root: &Path, staging: &Path, steps: &[Step]) -> bool {
    undo_with(root, staging, steps, || {})
}

/// `before` is called before each change. Tests stop there.
fn undo_with(root: &Path, staging: &Path, steps: &[Step], mut before: impl FnMut()) -> bool {
    let mut restored = true;
    let mut failed = |path: &str, error: &io::Error| {
        tracing::error!(%error, path, "not put back");
        restored = false;
    };
    // What arrived goes first. Only once everything had left can a missing file in
    // the staging folder mean that it arrived. Files can swap names, so the kit
    // alone doesn't tell.
    let arriving = staging.join(ARRIVING);
    if is_there(&arriving) {
        for step in steps.iter().rev().filter(|step| step.arrives()) {
            before();
            match step {
                Step::Rename { from, to } => {
                    // If only capitals differ, both seem to be there.
                    if has_name(root, to)
                        && !has_name(root, from)
                        && let Err(error) = rename(&root.join(to), &root.join(from))
                    {
                        failed(from, &error);
                    }
                }
                Step::Put { staged, path } => {
                    let (staged, place) = (staging.join(staged), join(root, path));
                    if !is_there(&staged)
                        && is_there(&place)
                        && let Err(error) = rename(&place, &staged)
                    {
                        failed(path, &error);
                    }
                }
                _ => {}
            }
        }
        before();
        if restored && let Err(error) = rename(&arriving, &staging.join(LEAVING)) {
            tracing::error!(%error, "could not note how far the undo is");
            restored = false;
        }
        if !restored {
            // The next try has to start here again.
            return false;
        }
    }
    let mut failed = |path: &str, error: &io::Error| {
        tracing::error!(%error, path, "not put back");
        restored = false;
    };
    for step in steps.iter().rev() {
        match step {
            Step::MakeFolder { path } => {
                before();
                let _ = fs::remove_dir(join(root, path));
            }
            Step::RemoveFolder { path } => {
                before();
                let folder = join(root, path);
                if !folder.is_dir()
                    && let Err(error) = fs::create_dir_all(&folder)
                {
                    failed(path, &error);
                }
            }
            Step::Take { path, staged } => {
                before();
                let staged = staging.join(staged);
                if is_there(&staged)
                    && let Err(error) = put_back(&staged, &join(root, path))
                {
                    failed(path, &error);
                }
            }
            Step::Put { .. } | Step::Rename { .. } => {}
        }
    }
    restored
}

/// If another program made a file in this place since, both are kept.
fn put_back(staged: &Path, place: &Path) -> io::Result<()> {
    let name = place.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name.as_str(), String::new()),
    };
    let mut target = place.to_path_buf();
    let mut number = 2;
    loop {
        match rename(staged, &target) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                target = place.with_file_name(format!("{stem} ({number}){extension}"));
                number += 1;
            }
            result => return result,
        }
    }
}

/// Whether a folder has something with exactly this name.
fn has_name(folder: &Path, name: &str) -> bool {
    fs::read_dir(folder)
        .is_ok_and(|entries| entries.flatten().any(|entry| entry.file_name() == *name))
}

fn is_there(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

fn check_stamp(path: &Path, file: &Leaving) -> Result<()> {
    let found = path.symlink_metadata().at(&file.path)?;
    if Stamp::of(&found) == file.stamp {
        Ok(())
    } else {
        refused(format!("{} was changed by another program", file.path))
    }
}

/// Makes a new file, which is really on the disk once this returns.
fn write(path: &Path, contents: &[u8]) -> Result<()> {
    let mut file = File::create_new(path).at(path.display())?;
    file.write_all(contents).at(path.display())?;
    file.sync_all().at(path.display())
}

/// The same with a WAV of a part of a sample.
fn write_trimmed(from: &Path, trim: Trim, to: &Path, cancel: &AtomicBool) -> Result<()> {
    let mut file = File::create_new(to).at(to.display())?;
    let made = Wav::new(from, trim, cancel).and_then(|wav| wav.write(&mut file, cancel));
    made.map_err(|error| match error {
        TrimError::Cancelled => KitError::Cancelled,
        TrimError::Write(error) => KitError::Disk { path: to.display().to_string(), error },
        _ => KitError::Refused(format!("{} can't be trimmed: {error}", from.display())),
    })?;
    file.sync_all().at(to.display())
}

/// Copies in pieces, so that cancelling does not wait for a large file.
fn copy(from: &Path, to: &Path, cancel: &AtomicBool) -> Result<()> {
    let mut source = File::open(from).at(from.display())?;
    let found = source.metadata().at(from.display())?;
    let mut file = File::create_new(to).at(to.display())?;
    let mut buffer = vec![0; 256 * 1024];
    let mut copied = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(KitError::Cancelled);
        }
        let count = read(&mut source, &mut buffer).at(from.display())?;
        if count == 0 {
            break;
        }
        file.write_all(&buffer[..count]).at(to.display())?;
        copied += count as u64;
    }
    if copied != found.len() {
        return refused(format!("{} changed while it was copied", from.display()));
    }
    if let Ok(time) = found.modified() {
        // Only nice to have.
        let _ = file.set_times(FileTimes::new().set_modified(time));
    }
    file.sync_all().at(to.display())
}

/// Fills the buffer, unless the file ends before that.
fn read(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

/// Whether two files are the same, byte for byte.
pub fn same_contents(one: &Path, other: &Path, cancel: &AtomicBool) -> Result<bool> {
    let mut files = [File::open(one).at(one.display())?, File::open(other).at(other.display())?];
    let sizes = [files[0].metadata().at(one.display())?, files[1].metadata().at(other.display())?];
    if sizes[0].len() != sizes[1].len() {
        return Ok(false);
    }
    let mut buffers = [vec![0; 256 * 1024], vec![0; 256 * 1024]];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(KitError::Cancelled);
        }
        let count = read(&mut files[0], &mut buffers[0]).at(one.display())?;
        let second = read(&mut files[1], &mut buffers[1]).at(other.display())?;
        if count != second || buffers[0][..count] != buffers[1][..count] {
            return Ok(false);
        }
        if count == 0 {
            return Ok(true);
        }
    }
}

/// A new folder such as `Kit 2026-12-29 18.28.05`, in UTC.
fn create_backup(backups: &Path, kit: &str) -> Result<PathBuf> {
    fs::create_dir_all(backups).at(backups.display())?;
    let time = zip_time(now());
    let name = format!(
        "{} {}-{:02}-{:02} {:02}.{:02}.{:02}",
        safe_component(kit),
        time.year(),
        time.month(),
        time.day(),
        time.hour(),
        time.minute(),
        time.second()
    );
    let mut path = backups.join(&name);
    let mut number = 2;
    loop {
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                path = backups.join(format!("{name} ({number})"));
                number += 1;
            }
            Err(error) => return Err(error).at(backups.display()),
        }
    }
}

/// Windows doesn't remove write-protected files.
fn allow_removing(file: &fs::DirEntry) {
    #[cfg(windows)]
    if let Ok(found) = file.metadata()
        && found.permissions().readonly()
    {
        use std::os::windows::{ffi::OsStrExt, fs::MetadataExt};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_READONLY, SetFileAttributesW,
        };
        let attrs = found.file_attributes() & !FILE_ATTRIBUTE_READONLY;
        let wide: Vec<u16> = file.path().as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 path string.
        unsafe {
            SetFileAttributesW(wide.as_ptr(), attrs);
        }
    }
    #[cfg(not(windows))]
    let _ = file;
}

/// Tries more than once, because other programs may look at new files.
fn remove_all(folder: &Path) -> bool {
    for _ in 0..5 {
        match fs::remove_dir_all(folder) {
            Ok(()) => return true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return true,
            Err(error) => {
                tracing::warn!(%error, path = %folder.display(), "folder not removed");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    false
}

/// A folder beside the kit for files that are on their way.
struct Staging {
    folder: PathBuf,
    lock: File,
}

impl Staging {
    fn create(Work { root, id, kit, .. }: &Work) -> Result<Self> {
        let process = std::process::id();
        let mut number = 1;
        let folder = loop {
            let folder = root.join(format!("{STAGING}{process}-{number}"));
            match fs::create_dir(&folder) {
                Ok(()) => break folder,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
                Err(error) => return Err(error).at(root.display()),
            }
        };
        let owned = || {
            let lock = File::create_new(folder.join(LOCK))?;
            // Some network drives can't lock. Saving works there all the same.
            let _ = lock.try_lock();
            fs::write(folder.join(OWNER), format!("{id}\n{kit}"))?;
            Ok(lock)
        };
        match owned() {
            Ok(lock) => Ok(Self { folder, lock }),
            Err(error) => {
                remove_all(&folder);
                Err(error).at(root.display())
            }
        }
    }

    /// Returns whether the folder is gone. What is in it is not needed any more.
    fn finish(self) -> bool {
        // If this is cut off, the next start must not take the rest for a save that
        // was cut off, but still has to know whose it is.
        for name in [LEAVING, ARRIVING, DONE] {
            let _ = fs::remove_file(self.folder.join(name));
        }
        if let Ok(entries) = fs::read_dir(&self.folder) {
            for entry in entries.flatten().filter(|entry| entry.file_name() != OWNER) {
                allow_removing(&entry);
                let _ = fs::remove_file(entry.path());
            }
        }
        // Windows doesn't remove files that are open.
        drop(self.lock);
        remove_all(&self.folder)
    }
}

/// Whether a save of the same kit was cut off, also from another project.
fn is_unfinished(work: &Work) -> bool {
    staging_folders(&work.root)
        .iter()
        .any(|found| found.is_for(&work.id, &work.kit) && journal(&found.folder).is_some())
}

/// The journal of a save that is neither finished nor undone.
fn journal(staging: &Path) -> Option<&'static str> {
    [LEAVING, ARRIVING].into_iter().find(|name| is_there(&staging.join(name)))
}

struct Found {
    folder: PathBuf,
    id: String,
    kit: String,
}

impl Found {
    fn is_for(&self, id: &str, kit: &str) -> bool {
        self.id == id || key(&self.kit) == key(kit)
    }
}

fn staging_folders(root: &Path) -> Vec<Found> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let mut found: Vec<Found> = entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(STAGING))
        .filter_map(|entry| {
            let folder = entry.path();
            let owner = fs::read_to_string(folder.join(OWNER)).ok()?;
            let (id, kit) = owner.split_once('\n')?;
            Some(Found { folder, id: id.to_owned(), kit: kit.to_owned() })
        })
        .collect();
    found.sort_by(|a, b| a.folder.cmp(&b.folder));
    found
}

/// Deals with what a save left behind when it was cut off. If it was not done
/// yet, the kit goes back to what it was before.
pub fn recover(root: &Path, id: &str, kit: &str) -> Result<Recovery> {
    let mut recovery = Recovery::Nothing;
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(STAGING) {
            // Only works if it is empty, so if it was cut off at the very end.
            let _ = fs::remove_dir(entry.path());
        }
    }
    for found in staging_folders(root).into_iter().filter(|found| found.is_for(id, kit)) {
        let Found { folder, id: owner, .. } = found;
        let done = is_there(&folder.join(DONE));
        if done && owner != id {
            // The project that it belongs to still has to hear of it.
            continue;
        }
        let mut lock = File::options();
        let lock = lock.write(true).create(true).truncate(false).open(folder.join(LOCK));
        let lock = lock.at(folder.display())?;
        if let Err(TryLockError::WouldBlock) = lock.try_lock() {
            return refused("this kit is being saved in another window");
        }
        let read = |name: &str| -> Result<Journal> {
            let text = fs::read_to_string(folder.join(name)).at(folder.display())?;
            toml::from_str(&text).map_err(io::Error::other).at(folder.display())
        };
        if done {
            recovery = Recovery::Finished(read(DONE)?.note);
        } else if let Some(journal) = journal(&folder) {
            if !undo(root, &folder, &read(journal)?.steps) {
                let text = "a save was cut off, and not every file could be put back";
                let cause = Box::new(KitError::Refused(text.to_owned()));
                return Err(KitError::NotRestored { cause, folder });
            }
            recovery = Recovery::PutBack;
        }
        // Without either of them, the save never got to the kit.
        Staging { folder, lock }.finish();
    }
    Ok(recovery)
}

#[cfg(test)]
mod tests {
    use std::{
        collections::BTreeMap,
        panic::{AssertUnwindSafe, catch_unwind},
    };

    use super::*;

    /// Files with their contents, and folders with `None`.
    type Tree = BTreeMap<String, Option<String>>;

    fn tree(folder: &Path) -> Tree {
        walkdir::WalkDir::new(folder)
            .min_depth(1)
            .into_iter()
            .map(|entry| {
                let entry = entry.unwrap();
                let path = entry.path().strip_prefix(folder).unwrap();
                let text = entry.file_type().is_file().then(|| fs::read(entry.path()).unwrap());
                (
                    path.to_string_lossy().replace('\\', "/"),
                    text.map(|text| String::from_utf8(text).unwrap()),
                )
            })
            .collect()
    }

    fn expected(files: &[(&str, &str)], folders: &[&str]) -> Tree {
        let files = files.iter().map(|(path, text)| ((*path).to_owned(), Some((*text).to_owned())));
        files.chain(folders.iter().map(|path| ((*path).to_owned(), None))).collect()
    }

    struct Setup {
        dir: tempfile::TempDir,
        work: Work,
    }

    /// Renames a folder in upper and lower case only, swaps two samples, replaces
    /// and removes others, and moves a file that RUMBLE doesn't know.
    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Packs");
        for (path, text) in [
            ("Kit/kicks/a.wav", "a"),
            ("Kit/kicks/b.wav", "b"),
            ("Kit/kicks/readme.txt", "mine"),
            ("Kit/kicks.nfo", "old look"),
            ("Kit/Old/gone.wav", "gone"),
            ("Kit/Old/Deep/also.wav", "also"),
            ("Kit/Snares/s.wav", "s"),
            ("Kit/notes.txt", "untouched"),
            ("Kit/Row/1.wav", "one"),
            ("Kit/Row/2.wav", "two"),
            ("Kit/Row/3.wav", "three"),
            ("Kit.nfo", "old kit"),
            ("Other/x.wav", "x"),
        ] {
            let path = join(&root, path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let new = dir.path().join("new.wav");
        fs::write(&new, "new").unwrap();
        let leaving = [
            "Kit/kicks/a.wav",
            "Kit/kicks/b.wav",
            "Kit/kicks/readme.txt",
            "Kit/kicks.nfo",
            "Kit/Old/gone.wav",
            "Kit/Old/Deep/also.wav",
            "Kit/Row/1.wav",
            "Kit/Row/2.wav",
            "Kit/Row/3.wav",
            "Kit.nfo",
        ];
        let leaving = leaving.map(|path| Leaving {
            path: path.to_owned(),
            stamp: Stamp::of(&join(&root, path).metadata().unwrap()),
        });
        let moved = |from: &str| Source::Moved(from.to_owned());
        let arriving = [
            ("Kit/Kicks/b.wav", moved("Kit/kicks/a.wav")),
            ("Kit/Kicks/a.wav", moved("Kit/kicks/b.wav")),
            ("Kit/Kicks/readme.txt", moved("Kit/kicks/readme.txt")),
            // Each takes the name of the next one.
            ("Kit/Row/2.wav", moved("Kit/Row/1.wav")),
            ("Kit/Row/3.wav", moved("Kit/Row/2.wav")),
            ("Kit/Row/4.wav", moved("Kit/Row/3.wav")),
            ("Kit/Kicks.nfo", Source::Bytes(b"new look".to_vec())),
            ("Kit/Fresh/Deep/new.wav", Source::Copy(new)),
            ("Kit.nfo", Source::Bytes(b"new kit".to_vec())),
        ];
        let work = Work {
            root,
            kit: "Kit".to_owned(),
            rename_to: Some("KIT".to_owned()),
            id: "7".to_owned(),
            note: "after".to_owned(),
            backups: dir.path().join("backups"),
            leaving: leaving.into(),
            remove_folders: ["Kit/kicks", "Kit/Old", "Kit/Old/Deep"].map(str::to_owned).into(),
            make_folders: ["Kit/Kicks", "Kit/Empty"].map(str::to_owned).into(),
            arriving: arriving
                .map(|(path, source)| Arriving { path: path.to_owned(), source })
                .into(),
        };
        Setup { dir, work }
    }

    fn saved() -> Tree {
        expected(
            &[
                ("KIT/Kicks/a.wav", "b"),
                ("KIT/Kicks/b.wav", "a"),
                ("KIT/Kicks/readme.txt", "mine"),
                ("KIT/Kicks.nfo", "new look"),
                ("KIT/Fresh/Deep/new.wav", "new"),
                ("KIT/Snares/s.wav", "s"),
                ("KIT/notes.txt", "untouched"),
                ("KIT/Row/2.wav", "one"),
                ("KIT/Row/3.wav", "two"),
                ("KIT/Row/4.wav", "three"),
                ("Kit.nfo", "new kit"),
                ("Other/x.wav", "x"),
            ],
            &[
                "KIT/Row",
                "KIT",
                "KIT/Kicks",
                "KIT/Empty",
                "KIT/Fresh",
                "KIT/Fresh/Deep",
                "KIT/Snares",
                "Other",
            ],
        )
    }

    static NOT_CANCELLED: AtomicBool = AtomicBool::new(false);

    #[test]
    fn everything_changes_and_the_backup_has_what_went() {
        let Setup { dir: _dir, work } = setup();
        let done = run(&work, &NOT_CANCELLED, |_, _, _| {}, || true).unwrap();
        assert_eq!(tree(&work.root), saved());
        assert_eq!(done.leftover, None);
        let backup = tree(&done.backup.unwrap());
        assert_eq!(
            backup,
            expected(
                &[
                    ("Kit/kicks.nfo", "old look"),
                    ("Kit/Old/gone.wav", "gone"),
                    ("Kit/Old/Deep/also.wav", "also"),
                    ("Kit.nfo", "old kit"),
                ],
                &["Kit", "Kit/Old", "Kit/Old/Deep"],
            )
        );
        assert_eq!(recover(&work.root, "7", "Kit").unwrap(), Recovery::Nothing);
    }

    /// How many steps the save in [`setup`] has.
    fn steps() -> usize {
        let Setup { dir: _dir, work } = setup();
        let mut count = 0;
        run_with(
            &work,
            &NOT_CANCELLED,
            |_, _, _| {},
            || true,
            |_| {
                count += 1;
                Ok(())
            },
        )
        .unwrap();
        count
    }

    #[test]
    fn a_failure_at_any_step_changes_nothing() {
        for failing in 0..steps() {
            let Setup { dir: _dir, work } = setup();
            let before = tree(&work.root);
            let result = run_with(
                &work,
                &NOT_CANCELLED,
                |_, _, _| {},
                || true,
                |step| {
                    if step == failing { refused("failed") } else { Ok(()) }
                },
            );
            assert!(matches!(result, Err(KitError::Refused(_))), "{failing}");
            assert_eq!(tree(&work.root), before, "step {failing}");
            assert_eq!(tree(&work.backups), Tree::new(), "step {failing}");
        }
    }

    #[test]
    fn a_crash_at_any_step_is_put_right_later() {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|info| {
            if info.payload().downcast_ref::<&str>() != Some(&"crash") {
                eprintln!("{info}");
            }
        }));
        for crashing in 0..steps() {
            let Setup { dir: _dir, work } = setup();
            let before = tree(&work.root);
            let crash = catch_unwind(AssertUnwindSafe(|| {
                run_with(
                    &work,
                    &NOT_CANCELLED,
                    |_, _, _| {},
                    || true,
                    |step| {
                        if step == crashing { panic!("crash") } else { Ok(()) }
                    },
                )
            }));
            assert!(crash.is_err());
            let again = run(&work, &NOT_CANCELLED, |_, _, _| {}, || true);
            assert!(matches!(again, Err(KitError::Refused(_))), "a new save has to wait");
            assert_eq!(recover(&work.root, "8", "Another kit").unwrap(), Recovery::Nothing);
            assert_eq!(recover(&work.root, "8", "kit").unwrap(), Recovery::PutBack);
            assert_eq!(tree(&work.root), before, "step {crashing}");
            run(&work, &NOT_CANCELLED, |_, _, _| {}, || true).unwrap();
            assert_eq!(tree(&work.root), saved(), "step {crashing}");
        }
        std::panic::set_hook(hook);
    }

    /// Two failures in a row: the save stops, and so does putting things back.
    #[test]
    fn an_undo_that_is_cut_off_goes_on_later() {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let mut problems = Vec::new();
        for crashing in 0..steps() {
            for cut in 0.. {
                let Setup { dir: _dir, work } = setup();
                let before = tree(&work.root);
                let crash = catch_unwind(AssertUnwindSafe(|| {
                    run_with(
                        &work,
                        &NOT_CANCELLED,
                        |_, _, _| {},
                        || true,
                        |step| if step == crashing { panic!() } else { Ok(()) },
                    )
                }));
                assert!(crash.is_err());
                let folder = staging_folders(&work.root).remove(0).folder;
                let text = fs::read_to_string(folder.join(journal(&folder).unwrap())).unwrap();
                let steps = toml::from_str::<Journal>(&text).unwrap().steps;
                let mut calls = 0;
                let undone = catch_unwind(AssertUnwindSafe(|| {
                    undo_with(&work.root, &folder, &steps, || {
                        assert!(calls != cut);
                        calls += 1;
                    })
                }));
                let recovery = recover(&work.root, "7", "Kit");
                if !matches!(recovery, Ok(Recovery::PutBack)) || tree(&work.root) != before {
                    problems.push((crashing, cut));
                }
                // Then it was cut off after the last step, before the journal went.
                if undone.is_ok() {
                    break;
                }
            }
        }
        std::panic::set_hook(hook);
        assert_eq!(problems, []);
    }

    #[test]
    fn a_crash_before_the_first_step_only_leaves_copies() {
        let Setup { dir: _dir, work } = setup();
        let before = tree(&work.root);
        let staging = Staging::create(&work).unwrap();
        fs::write(staging.folder.join("new-0"), "half").unwrap();
        assert!(matches!(recover(&work.root, "7", "Kit"), Err(KitError::Refused(_))), "running");
        drop(staging);
        assert_eq!(recover(&work.root, "7", "Kit").unwrap(), Recovery::Nothing);
        assert_eq!(tree(&work.root), before);
    }

    #[test]
    fn files_from_other_programs_are_never_overwritten() {
        let Setup { dir: _dir, work } = setup();
        // Changed after the backup was made.
        let before = tree(&work.root);
        let changed = join(&work.root, "Kit/Old/gone.wav");
        let result = run_with(
            &work,
            &NOT_CANCELLED,
            |_, _, _| {},
            || true,
            |step| {
                if step == 0 {
                    fs::write(&changed, "changed").unwrap();
                }
                Ok(())
            },
        );
        assert!(matches!(result, Err(KitError::Refused(_))));
        let mut now = tree(&work.root);
        assert_eq!(
            now.insert("Kit/Old/gone.wav".into(), Some("gone".into())).unwrap().unwrap(),
            "changed"
        );
        assert_eq!(now, before);

        // Appeared in the place of a new file, or of one that has to go back.
        for (path, back) in [("Kit/Fresh/Deep/new.wav", None), ("Kit.nfo", Some("Kit (2).nfo"))] {
            let Setup { dir: _dir, work } = setup();
            let before = tree(&work.root);
            let last = steps() - work.arriving.len() - 1;
            let result = run_with(
                &work,
                &NOT_CANCELLED,
                |_, _, _| {},
                || true,
                |step| {
                    if step == last {
                        fs::write(join(&work.root, path), "theirs").unwrap();
                    }
                    Ok(())
                },
            );
            assert!(matches!(result, Err(KitError::Disk { .. })), "{path}: {result:?}");
            let now = tree(&work.root);
            assert_eq!(now[path].as_deref(), Some("theirs"));
            if let Some(back) = back {
                assert_eq!(now[back], before[path]);
            }
            for (old, text) in before.iter().filter(|(old, _)| *old != path) {
                assert_eq!(now.get(old), Some(text), "{old}");
            }
        }
    }

    #[test]
    fn cancelling_and_missing_sources_change_nothing() {
        let Setup { dir, work } = setup();
        let before = tree(&work.root);
        let cancel = AtomicBool::new(false);
        let result =
            run(&work, &cancel, |done, _, _| cancel.store(done == 5, Ordering::Relaxed), || true);
        assert!(matches!(result, Err(KitError::Cancelled)));
        assert_eq!(tree(&work.root), before);

        fs::remove_file(dir.path().join("new.wav")).unwrap();
        let result = run(&work, &NOT_CANCELLED, |_, _, _| {}, || true);
        assert!(matches!(result, Err(KitError::Disk { .. })));
        assert_eq!(tree(&work.root), before);
        assert_eq!(tree(&work.backups), Tree::new());
    }
}
