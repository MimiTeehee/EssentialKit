//! Finds audio in files, folders and ZIP archives on a worker thread.
//!
//! Originals are only ever opened for reading. In copy mode, and always for
//! ZIPs, audio is written into the project folder under a name not yet in use.
//! The worker never touches the project file: it sends samples back in batches
//! and the owner of the [`Library`](super::library::Library) stores them.

use std::{
    collections::HashSet,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use zip::ZipArchive;

use super::{audio_file, library::SAMPLES_DIR};
use crate::{
    database::models::{AudioFormat, Location, NewSample},
    utils::filesystem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportMode {
    /// The library points at the user's own files.
    #[default]
    Reference,
    /// Files are copied into the project folder.
    Copy,
}

#[derive(Debug, Clone)]
pub struct ImportRequest {
    /// Files, folders and ZIP archives the user picked.
    pub sources: Vec<PathBuf>,
    pub mode: ImportMode,
    pub keep_folders: bool,
    pub project_folder: PathBuf,
    /// Keys of samples that are already in the project.
    pub known: HashSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub imported: usize,
    /// Files that were in the project before, or were picked twice.
    pub already_present: usize,
    /// Files that are not supported audio.
    pub unsupported: Vec<Problem>,
    /// Audio that could not be read or copied.
    pub failed: Vec<Problem>,
    pub cancelled: bool,
}

#[derive(Debug)]
pub enum ImportEvent {
    Scanning { found: usize },
    Progress { done: usize, total: usize, current: String },
    Samples(Vec<NewSample>),
    Finished(ImportReport),
}

/// A running import. Dropping it asks the worker to stop.
#[derive(Debug)]
pub struct ImportJob {
    pub events: Receiver<ImportEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ImportJob {
    /// Starts the worker. `wake` is called whenever there is something to read.
    pub fn start(request: ImportRequest, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            request,
            sender,
            wake: Box::new(wake),
            cancel: Arc::clone(&cancel),
            report: ImportReport::default(),
            batch: Vec::new(),
            done: 0,
            total: 0,
            last_update: Instant::now(),
        };
        let worker =
            std::thread::Builder::new().name("importer".to_owned()).spawn(|| worker.run())?;
        Ok(Self { events, cancel, worker: Some(worker) })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Waits until the worker has stopped. Its last events can still be read.
    pub fn join(&mut self) {
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the importer panicked");
        }
    }
}

impl Drop for ImportJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

const BATCH: usize = 100;
const UPDATE_EVERY: Duration = Duration::from_millis(80);
/// Archives can claim to unpack to anything. No single sample is this large.
const MAX_ENTRY: u64 = 2 * 1024 * 1024 * 1024;

struct FileFound {
    path: PathBuf,
    format: AudioFormat,
    /// Folder relative to the picked one, starting with its name.
    folder: PathBuf,
}

struct EntryFound {
    index: usize,
    name: String,
    format: AudioFormat,
    folder: PathBuf,
}

struct ArchiveFound {
    path: PathBuf,
    archive: ZipArchive<io::BufReader<File>>,
    entries: Vec<EntryFound>,
}

struct Worker {
    request: ImportRequest,
    sender: Sender<ImportEvent>,
    wake: Box<dyn Fn() + Send>,
    cancel: Arc<AtomicBool>,
    report: ImportReport,
    batch: Vec<NewSample>,
    done: usize,
    total: usize,
    last_update: Instant,
}

impl Worker {
    fn run(mut self) {
        let mut files = Vec::new();
        let mut archives = Vec::new();
        for source in std::mem::take(&mut self.request.sources) {
            if self.cancelled() {
                break;
            }
            // Relative paths would stop working when the app starts elsewhere.
            let source = std::path::absolute(&source).unwrap_or(source);
            if source.is_dir() {
                self.scan_folder(&source, &mut files);
            } else if is_zip(&source) {
                archives.extend(self.scan_archive(&source));
            } else {
                self.scan_file(source, PathBuf::new(), &mut files);
            }
            self.send(ImportEvent::Scanning { found: files.len() });
        }

        self.total =
            files.len() + archives.iter().map(|archive| archive.entries.len()).sum::<usize>();
        for file in files {
            if self.cancelled() {
                break;
            }
            self.import_file(file);
        }
        for archive in archives {
            self.import_archive(archive);
        }
        self.flush();
        self.report.cancelled = self.cancelled();
        tracing::info!(
            imported = self.report.imported,
            already_present = self.report.already_present,
            unsupported = self.report.unsupported.len(),
            failed = self.report.failed.len(),
            cancelled = self.report.cancelled,
            "import finished"
        );
        let report = std::mem::take(&mut self.report);
        self.send(ImportEvent::Finished(report));
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The receiver disappears only when the app is closing, so a failed send
    /// needs no handling beyond stopping, which `Drop` has already asked for.
    fn send(&self, event: ImportEvent) {
        let _ = self.sender.send(event);
        (self.wake)();
    }

    fn scan_folder(&mut self, root: &Path, files: &mut Vec<FileFound>) {
        let root_name = PathBuf::from(root.file_name().unwrap_or_default());
        // Links are not followed, so a folder can never contain itself.
        for entry in WalkDir::new(root) {
            if self.cancelled() {
                return;
            }
            match entry {
                Ok(entry) if entry.file_type().is_file() => {
                    let inner = entry.path().parent().and_then(|p| p.strip_prefix(root).ok());
                    let folder = match inner {
                        Some(inner) if inner.as_os_str().is_empty() => root_name.clone(),
                        Some(inner) => root_name.join(inner),
                        None => root_name.clone(),
                    };
                    if is_zip(entry.path()) {
                        self.unsupported(
                            entry.path(),
                            "a ZIP inside a folder: import it by itself",
                        );
                    } else {
                        self.scan_file(entry.into_path(), folder, files);
                    }
                }
                Ok(_) => {}
                Err(error) => {
                    let path = error.path().unwrap_or(root).display().to_string();
                    let reason = error
                        .io_error()
                        .map_or_else(|| "could not be opened".to_owned(), ToString::to_string);
                    self.report.failed.push(Problem { path, reason });
                }
            }
            if self.last_update.elapsed() >= UPDATE_EVERY {
                self.last_update = Instant::now();
                self.send(ImportEvent::Scanning { found: files.len() });
            }
        }
    }

    fn scan_file(&mut self, path: PathBuf, folder: PathBuf, files: &mut Vec<FileFound>) {
        if is_system_file(&path) {
            return;
        }
        match format_of(&path) {
            Some(format) => files.push(FileFound { path, format, folder }),
            None => self.unsupported(&path, "not a supported audio format"),
        }
    }

    fn scan_archive(&mut self, path: &Path) -> Option<ArchiveFound> {
        let opened = File::open(path).map_err(|error| error.to_string()).and_then(|file| {
            ZipArchive::new(io::BufReader::new(file)).map_err(|error| error.to_string())
        });
        let mut archive = match opened {
            Ok(archive) => archive,
            Err(error) => {
                self.failed(path.display(), format!("the ZIP could not be opened: {error}"));
                return None;
            }
        };
        let stem = PathBuf::from(filesystem::safe_component(
            &path.file_stem().unwrap_or_default().to_string_lossy(),
        ));
        let mut entries = Vec::new();
        for index in 0..archive.len() {
            // Raw access reads the entry's header without unpacking it.
            let (raw_name, inside, directory, encrypted, size) = match archive.by_index_raw(index) {
                Ok(entry) => (
                    entry
                        .name()
                        .map(|name| name.into_owned())
                        .unwrap_or_else(|_| String::from_utf8_lossy(entry.name_raw()).into_owned()),
                    entry.enclosed_name(),
                    entry.is_dir(),
                    entry.encrypted(),
                    entry.size(),
                ),
                Err(error) => {
                    self.failed(path.display(), format!("entry {index}: {error}"));
                    continue;
                }
            };
            let shown = format!("{} › {raw_name}", path.display());
            // `None` means the name points outside the archive.
            let Some(inside) = inside else {
                self.failed(shown, "the name inside the ZIP is not safe to unpack");
                continue;
            };
            if directory || is_system_file(&inside) || raw_name.starts_with("__MACOSX") {
                continue;
            }
            let Some(format) = format_of(&inside) else {
                self.unsupported(Path::new(&shown), "not a supported audio format");
                continue;
            };
            if encrypted {
                self.failed(shown, "the ZIP is password protected");
                continue;
            }
            if size > MAX_ENTRY {
                self.failed(shown, "larger than 2 GB");
                continue;
            }
            let inner = safe_path(inside.parent().unwrap_or(Path::new("")));
            // Most kits hold one folder named like the ZIP. Do not repeat it.
            let folder = if inner.starts_with(&stem) { inner } else { stem.join(inner) };
            entries.push(EntryFound { index, name: raw_name, format, folder });
        }
        Some(ArchiveFound { path: path.to_path_buf(), archive, entries })
    }

    fn import_file(&mut self, file: FileFound) {
        let FileFound { path, format, folder } = file;
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.progress(&name);
        let Some(text) = path.to_str().map(str::to_owned) else {
            self.failed(path.display(), "the path has characters that can't be stored");
            return;
        };
        let key = source_key(&text);
        if !self.request.known.insert(key.clone()) {
            self.report.already_present += 1;
            return;
        }
        // Checked before copying, so that nothing broken lands in the project.
        let info = match audio_file::probe(&path) {
            Ok(info) => info,
            Err(error) => {
                self.request.known.remove(&key);
                self.failed(text, error);
                return;
            }
        };
        let location = match self.request.mode {
            ImportMode::Reference => Location::Reference(path),
            ImportMode::Copy => {
                let copied = File::open(&path).and_then(|mut original| {
                    self.write_managed(&safe_path(&folder), &name, &mut original, info.size)
                });
                match copied {
                    Ok(relative) => Location::Managed(relative),
                    Err(error) => {
                        self.request.known.remove(&key);
                        self.failed(text, format!("could not be copied: {error}"));
                        return;
                    }
                }
            }
        };
        self.imported(NewSample {
            source_key: key,
            name,
            location,
            origin: text,
            folder: self.shown_folder(&folder),
            format,
            size: info.size,
            duration_ms: info.duration_ms,
            added_at: now(),
        });
    }

    fn import_archive(&mut self, found: ArchiveFound) {
        let ArchiveFound { path, mut archive, entries } = found;
        let zip_key = source_key(&path.to_string_lossy());
        for entry in entries {
            if self.cancelled() {
                return;
            }
            let EntryFound { index, name: raw_name, format, folder } = entry;
            let last = raw_name.rsplit(['/', '\\']).next().unwrap_or(&raw_name);
            let name = filesystem::safe_component(last);
            self.progress(&name);
            let shown = format!("{} › {raw_name}", path.display());
            let key = format!("{zip_key}|{raw_name}");
            if !self.request.known.insert(key.clone()) {
                self.report.already_present += 1;
                continue;
            }
            let unpacked = archive
                .by_index(index)
                .map_err(io::Error::other)
                .and_then(|mut entry| {
                    let size = entry.size();
                    self.write_managed(&folder, &name, &mut entry, size)
                })
                .map_err(|error| format!("could not be unpacked: {error}"))
                .and_then(|relative| {
                    let full = self.request.project_folder.join(&relative);
                    audio_file::probe(&full).map(|info| (relative, info)).map_err(|error| {
                        // Ours, written a moment ago, and not a usable sample.
                        let _ = std::fs::remove_file(&full);
                        error.to_string()
                    })
                });
            match unpacked {
                Ok((relative, info)) => self.imported(NewSample {
                    source_key: key,
                    name,
                    location: Location::Managed(relative),
                    origin: shown,
                    folder: self.shown_folder(&folder),
                    format,
                    size: info.size,
                    duration_ms: info.duration_ms,
                    added_at: now(),
                }),
                Err(reason) => {
                    self.request.known.remove(&key);
                    self.failed(shown, reason);
                }
            }
        }
    }

    /// Writes audio into the project's sample folder under a free name.
    /// Returns the path relative to the project.
    fn write_managed(
        &self,
        folder: &Path,
        name: &str,
        from: &mut dyn Read,
        size: u64,
    ) -> io::Result<PathBuf> {
        let mut relative = PathBuf::from(SAMPLES_DIR);
        if self.request.keep_folders {
            relative.push(folder);
        }
        let directory = self.request.project_folder.join(&relative);
        std::fs::create_dir_all(&directory)?;
        let (mut file, name) = filesystem::create_unique(&directory, name)?;
        // One byte over the stated size is enough to notice a lie about it.
        let copied = io::copy(&mut from.take(size.saturating_add(1)), &mut file);
        drop(file);
        let result = copied.and_then(|written| {
            if written == size {
                Ok(())
            } else {
                Err(io::Error::new(io::ErrorKind::InvalidData, "the size does not match"))
            }
        });
        if let Err(error) = result {
            // Ours, and incomplete.
            let _ = std::fs::remove_file(directory.join(&name));
            return Err(error);
        }
        Ok(relative.join(name))
    }

    fn shown_folder(&self, folder: &Path) -> String {
        if !self.request.keep_folders {
            return String::new();
        }
        let parts: Vec<_> =
            folder.components().map(|part| part.as_os_str().to_string_lossy()).collect();
        parts.join("/")
    }

    fn progress(&mut self, current: &str) {
        let first = self.done == 0;
        self.done += 1;
        if first || self.last_update.elapsed() >= UPDATE_EVERY {
            self.last_update = Instant::now();
            self.flush();
            let (done, total) = (self.done, self.total);
            self.send(ImportEvent::Progress { done, total, current: current.to_owned() });
        }
    }

    fn imported(&mut self, sample: NewSample) {
        self.report.imported += 1;
        self.batch.push(sample);
        if self.batch.len() >= BATCH {
            self.flush();
        }
    }

    fn flush(&mut self) {
        if !self.batch.is_empty() {
            let batch = std::mem::take(&mut self.batch);
            self.send(ImportEvent::Samples(batch));
        }
    }

    fn unsupported(&mut self, path: &Path, reason: &str) {
        let path = path.display().to_string();
        self.report.unsupported.push(Problem { path, reason: reason.to_owned() });
    }

    fn failed(&mut self, path: impl ToString, reason: impl ToString) {
        let problem = Problem { path: path.to_string(), reason: reason.to_string() };
        tracing::warn!(path = problem.path, reason = problem.reason, "not imported");
        self.report.failed.push(problem);
    }
}

fn format_of(path: &Path) -> Option<AudioFormat> {
    AudioFormat::from_extension(path.extension()?.to_str()?)
}

pub fn is_zip(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

/// Files that Windows and macOS leave behind. Nobody means to import these, so
/// they are not worth reporting.
fn is_system_file(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with("._")
        || [".DS_Store", "Thumbs.db", "desktop.ini"].iter().any(|n| name.eq_ignore_ascii_case(n))
}

/// Windows paths ignore case, so keys do too.
pub fn source_key(path: &str) -> String {
    if cfg!(windows) {
        path.strip_prefix(r"\\?\").unwrap_or(path).to_lowercase()
    } else {
        path.to_owned()
    }
}

/// Makes every level of a path valid as a Windows folder name.
fn safe_path(path: &Path) -> PathBuf {
    path.components()
        .map(|part| filesystem::safe_component(&part.as_os_str().to_string_lossy()))
        .collect()
}

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64)
}
