//! Safe, cancellable backup and restore engine for projects, drumkits, and app data.
//!
//! Guarantees:
//! - Original audio files, projects, and drumkits are only ever read during backup.
//! - Archives are written to a temporary file first and moved into a unique destination
//!   name so an existing backup is never overwritten and a cancelled/failed run leaves
//!   no partial archive behind.
//! - Restoring a project validates every archive entry against path traversal and always
//!   creates a fresh folder, never overwriting an existing project.
//! - Open projects are snapshotted via SQLite `VACUUM INTO` (`Library::snapshot_db`) so
//!   backups are transactionally consistent even while the exclusive DB lock is held.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use walkdir::WalkDir;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use super::flp_analyzer::SimpleDate;
use super::library::{Library, PROJECT_FILE};
use crate::{
    config::AppPaths,
    database::models::Location,
    utils::filesystem::{safe_component, write_atomic},
};

const MANIFEST_NAME: &str = "backup.toml";
const FORMAT_VERSION: u32 = 1;
const UPDATE_EVERY: Duration = Duration::from_millis(75);
const LARGE_FILE: u64 = 4_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackupKind {
    Project,
    Kit,
    SettingsAndTemplates,
}

impl BackupKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Kit => "Drumkit",
            Self::SettingsAndTemplates => "Settings & Templates",
        }
    }
}

/// Records an external referenced sample bundled inside a self-contained project backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundledReference {
    pub sample_id: i64,
    pub original_path: String,
    /// Relative path inside the restored project folder (e.g. `samples/referenced/42-kick.wav`).
    pub relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupManifest {
    pub format_version: u32,
    pub kind: BackupKind,
    pub app_version: String,
    pub created_at_secs: u64,
    pub name: String,
    #[serde(default)]
    pub includes_referenced_samples: bool,
    pub file_count: usize,
    pub total_bytes: u64,
    #[serde(default)]
    pub bundled_references: Vec<BundledReference>,
}

#[derive(Debug, Error)]
pub enum BackupError {
    #[error("{0}")]
    Invalid(String),
    #[error("backup was cancelled")]
    Cancelled,
    #[error("{path}: {error}")]
    Io { path: String, error: io::Error },
    #[error("archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("database error: {0}")]
    Database(String),
}

pub type Result<T> = std::result::Result<T, BackupError>;

trait At<T> {
    fn at(self, path: impl ToString) -> Result<T>;
}

impl<T> At<T> for io::Result<T> {
    fn at(self, path: impl ToString) -> Result<T> {
        self.map_err(|error| BackupError::Io { path: path.to_string(), error })
    }
}

#[derive(Debug, Clone)]
pub struct BackupDone {
    pub kind: BackupKind,
    pub archive: PathBuf,
    pub files_written: usize,
    pub total_bytes: u64,
    pub skipped_missing: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum RestoreDone {
    Project {
        folder: PathBuf,
        project_file: PathBuf,
        files_restored: usize,
        relinked_samples: usize,
    },
    SettingsAndTemplates {
        files_restored: usize,
        settings_restored: bool,
    },
}

#[derive(Debug, Clone)]
pub enum BackupOutcome {
    Created(BackupDone),
    Restored(RestoreDone),
}

#[derive(Debug)]
pub enum BackupEvent {
    Progress { done: usize, total: usize, current: String },
    Finished(Result<BackupOutcome>),
}

/// Summary of an automatic `kit_edit` backup stored inside `<project>/backups/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedKitBackup {
    pub name: String,
    pub path: PathBuf,
    pub file_count: usize,
    pub total_bytes: u64,
    pub modified_secs: u64,
}

/// Lists existing automatic `kit_edit` backups inside a project's `backups/` folder,
/// newest first.
pub fn list_kit_edit_backups(project_folder: &Path) -> Vec<SavedKitBackup> {
    let dir = project_folder.join("backups");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let modified_secs = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let mut file_count = 0usize;
        let mut total_bytes = 0u64;
        for child in WalkDir::new(&path).into_iter().flatten() {
            if child.file_type().is_file() {
                file_count += 1;
                total_bytes = total_bytes.saturating_add(child.metadata().map_or(0, |m| m.len()));
            }
        }
        out.push(SavedKitBackup { name, path, file_count, total_bytes, modified_secs });
    }
    out.sort_by(|a, b| b.modified_secs.cmp(&a.modified_secs).then_with(|| a.name.cmp(&b.name)));
    out
}

/// Keeps a temporary snapshot file cleaned up even on error or cancellation.
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Prepared work for backing up an open project on a worker thread.
pub struct ProjectBackupWork {
    name: String,
    dest_dir: PathBuf,
    db_snapshot: PathBuf,
    files: Vec<(String, PathBuf)>,
    bundled_references: Vec<BundledReference>,
    skipped_missing: Vec<String>,
    includes_referenced_samples: bool,
}

/// Takes a consistent SQLite snapshot on the GUI thread (while the exclusive DB lock
/// is held) and gathers the read-only file list for the background worker.
pub fn prepare_project_backup(
    library: &Library,
    dest_dir: PathBuf,
    include_referenced_samples: bool,
) -> Result<ProjectBackupWork> {
    fs::create_dir_all(&dest_dir).at(dest_dir.display())?;
    let ts = now_secs();
    let snap_name = format!("~essentialkit-db-snap-{}-{ts}.rumble.tmp", std::process::id());
    let db_snapshot = dest_dir.join(snap_name);
    let _ = fs::remove_file(&db_snapshot);
    library.snapshot_db(&db_snapshot).map_err(|err| BackupError::Database(err.to_string()))?;

    let mut files = Vec::new();
    let folder = library.folder();
    for entry in WalkDir::new(folder).min_depth(1).into_iter().filter_entry(|e| {
        if e.depth() == 1 {
            let name = e.file_name().to_string_lossy();
            // Skip recursive backups folder, temp staging folders, and live DB/journal files.
            if name.eq_ignore_ascii_case("backups")
                || name.starts_with('~')
                || name.eq_ignore_ascii_case(PROJECT_FILE)
                || name.starts_with("project.rumble-")
            {
                return false;
            }
        }
        true
    }) {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if !entry.file_type().is_file() {
            continue;
        }
        let Ok(rel) = entry.path().strip_prefix(folder) else {
            continue;
        };
        let zip_rel = path_to_slash(rel);
        if !zip_rel.is_empty() {
            files.push((zip_rel, entry.path().to_path_buf()));
        }
    }

    let mut bundled_references = Vec::new();
    let mut skipped_missing = Vec::new();

    if include_referenced_samples {
        for sample in library.samples() {
            let Location::Reference(ref src) = sample.info.location else {
                continue;
            };
            if !src.is_file() {
                skipped_missing.push(src.display().to_string());
                continue;
            }
            let base = src
                .file_name()
                .and_then(|n| n.to_str())
                .map(safe_component)
                .unwrap_or_else(|| format!("sample-{}.wav", sample.id));
            let rel = format!("samples/referenced/{}-{base}", sample.id);
            files.push((rel.clone(), src.clone()));
            bundled_references.push(BundledReference {
                sample_id: sample.id,
                original_path: src.display().to_string(),
                relative_path: rel,
            });
        }
    }

    Ok(ProjectBackupWork {
        name: library.name().to_owned(),
        dest_dir,
        db_snapshot,
        files,
        bundled_references,
        skipped_missing,
        includes_referenced_samples: include_referenced_samples,
    })
}

/// Work queued onto a background [`BackupJob`].
pub enum BackupTask {
    Project(ProjectBackupWork),
    KitFolder { kit_dir: PathBuf, dest_dir: PathBuf },
    SettingsAndTemplates { paths: AppPaths, dest_dir: PathBuf },
    RestoreProject { archive: PathBuf, target_parent: PathBuf, relink_bundled_references: bool },
    RestoreSettingsAndTemplates { archive: PathBuf, paths: AppPaths },
}

/// Running background backup or restore job. Dropping it requests cancellation.
pub struct BackupJob {
    pub events: Receiver<BackupEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl BackupJob {
    pub fn start(task: BackupTask, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let worker = std::thread::Builder::new().name("backup".to_owned()).spawn(move || {
            let mut last_emit: Option<Instant> = None;
            let mut progress = |done: usize, total: usize, current: &str| {
                if done == 0
                    || done == total
                    || last_emit.is_none_or(|t| t.elapsed() >= UPDATE_EVERY)
                {
                    last_emit = Some(Instant::now());
                    let _ = sender.send(BackupEvent::Progress {
                        done,
                        total,
                        current: current.to_owned(),
                    });
                    wake();
                }
            };
            let result = match task {
                BackupTask::Project(work) => {
                    run_project_backup(work, &cancel_worker, &mut progress)
                        .map(BackupOutcome::Created)
                }
                BackupTask::KitFolder { kit_dir, dest_dir } => {
                    backup_kit_folder(&kit_dir, &dest_dir, &cancel_worker, &mut progress)
                        .map(BackupOutcome::Created)
                }
                BackupTask::SettingsAndTemplates { paths, dest_dir } => {
                    backup_settings_and_templates(&paths, &dest_dir, &cancel_worker, &mut progress)
                        .map(BackupOutcome::Created)
                }
                BackupTask::RestoreProject {
                    archive,
                    target_parent,
                    relink_bundled_references,
                } => restore_project_backup(
                    &archive,
                    &target_parent,
                    relink_bundled_references,
                    &cancel_worker,
                    &mut progress,
                )
                .map(BackupOutcome::Restored),
                BackupTask::RestoreSettingsAndTemplates { archive, paths } => {
                    restore_settings_and_templates(&archive, &paths, &cancel_worker, &mut progress)
                        .map(BackupOutcome::Restored)
                }
            };
            let _ = sender.send(BackupEvent::Finished(result));
            wake();
        })?;
        Ok(Self { events, cancel, worker: Some(worker) })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn join(&mut self) {
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the backup worker panicked");
        }
    }
}

impl Drop for BackupJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Runs a prepared project backup synchronously (also used by [`BackupJob`]).
pub fn run_project_backup(
    work: ProjectBackupWork,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<BackupDone> {
    let _snap_guard = TempFileGuard(work.db_snapshot.clone());
    let mut entries = Vec::with_capacity(work.files.len() + 1);
    entries.push((PROJECT_FILE.to_owned(), work.db_snapshot));
    entries.extend(work.files);

    let date = SimpleDate::today_utc();
    let stem = format!("{}-project-backup-{date}", safe_component(&work.name));
    write_backup_zip(
        &WriteBackupParams {
            kind: BackupKind::Project,
            name: &work.name,
            dest_dir: &work.dest_dir,
            base_stem: &stem,
            entries: &entries,
            includes_referenced_samples: work.includes_referenced_samples,
            bundled_references: work.bundled_references,
            skipped_missing: work.skipped_missing,
        },
        cancel,
        &mut progress,
    )
}

/// Backs up a drumkit folder (and its sibling `<Kit>.nfo` if present) into a `.zip` archive.
/// Strictly read-only on `kit_dir`.
pub fn backup_kit_folder(
    kit_dir: &Path,
    dest_dir: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<BackupDone> {
    if !kit_dir.is_dir() {
        return Err(BackupError::Invalid(format!(
            "kit folder does not exist: {}",
            kit_dir.display()
        )));
    }
    let kit_name = kit_dir.file_name().and_then(|n| n.to_str()).unwrap_or("Drumkit").to_owned();
    let mut entries = Vec::new();

    for entry in WalkDir::new(kit_dir).min_depth(1).into_iter().filter_entry(|e| {
        let name = e.file_name().to_string_lossy();
        !name.starts_with("~rumble-") && !name.starts_with("~essentialkit-")
    }) {
        if cancel.load(Ordering::Relaxed) {
            return Err(BackupError::Cancelled);
        }
        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                let path = err.path().unwrap_or(kit_dir).display().to_string();
                let io_err = err.into_io_error().unwrap_or_else(|| io::Error::other("walk error"));
                return Err(BackupError::Io { path, error: io_err });
            }
        };
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(rel) = entry.path().strip_prefix(kit_dir) {
            let zip_rel = format!("kit/{}", path_to_slash(rel));
            entries.push((zip_rel, entry.path().to_path_buf()));
        }
    }

    // Include sibling `<KitName>.nfo` if present next to the kit folder.
    let mut nfo_name = kit_dir.file_name().unwrap_or_default().to_owned();
    nfo_name.push(".nfo");
    let beside_nfo = kit_dir.with_file_name(&nfo_name);
    if beside_nfo.is_file() {
        let fname = nfo_name.to_string_lossy();
        entries.push((format!("beside/{fname}"), beside_nfo));
    }

    let date = SimpleDate::today_utc();
    let stem = format!("{}-kit-backup-{date}", safe_component(&kit_name));
    write_backup_zip(
        &WriteBackupParams {
            kind: BackupKind::Kit,
            name: &kit_name,
            dest_dir,
            base_stem: &stem,
            entries: &entries,
            includes_referenced_samples: false,
            bundled_references: Vec::new(),
            skipped_missing: Vec::new(),
        },
        cancel,
        &mut progress,
    )
}

/// Backs up `settings.toml` and all saved templates into a single `.zip` archive.
pub fn backup_settings_and_templates(
    paths: &AppPaths,
    dest_dir: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<BackupDone> {
    let mut entries = Vec::new();
    if paths.settings_file.is_file() {
        entries.push(("settings.toml".to_owned(), paths.settings_file.clone()));
    }
    if paths.templates_dir.is_dir() {
        for entry in WalkDir::new(&paths.templates_dir).min_depth(1).into_iter().flatten() {
            if cancel.load(Ordering::Relaxed) {
                return Err(BackupError::Cancelled);
            }
            if !entry.file_type().is_file() {
                continue;
            }
            if let Ok(rel) = entry.path().strip_prefix(&paths.templates_dir) {
                entries.push((
                    format!("templates/{}", path_to_slash(rel)),
                    entry.path().to_path_buf(),
                ));
            }
        }
    }
    if entries.is_empty() {
        return Err(BackupError::Invalid(
            "there are no saved settings or templates to back up yet".to_owned(),
        ));
    }

    let date = SimpleDate::today_utc();
    let stem = format!("EssentialKit-settings-backup-{date}");
    write_backup_zip(
        &WriteBackupParams {
            kind: BackupKind::SettingsAndTemplates,
            name: "Settings & Templates",
            dest_dir,
            base_stem: &stem,
            entries: &entries,
            includes_referenced_samples: false,
            bundled_references: Vec::new(),
            skipped_missing: Vec::new(),
        },
        cancel,
        &mut progress,
    )
}

/// Reads the manifest from a backup `.zip` without extracting it.
pub fn inspect_backup(archive_path: &Path) -> Result<BackupManifest> {
    let file = File::open(archive_path).at(archive_path.display())?;
    let mut zip = ZipArchive::new(file)?;
    let mut entry = zip
        .by_name(MANIFEST_NAME)
        .map_err(|_| BackupError::Invalid("this ZIP is not an EssentialKit backup".to_owned()))?;
    let mut text = String::new();
    entry.read_to_string(&mut text).at(MANIFEST_NAME)?;
    let manifest: BackupManifest = toml::from_str(&text)
        .map_err(|err| BackupError::Invalid(format!("backup manifest is not valid: {err}")))?;
    if manifest.format_version > FORMAT_VERSION {
        return Err(BackupError::Invalid(
            "this backup was made with a newer version of EssentialKit".to_owned(),
        ));
    }
    Ok(manifest)
}

/// Restores a project backup `.zip` into a fresh unique folder under `target_parent`.
/// Never overwrites any existing project.
pub fn restore_project_backup(
    archive_path: &Path,
    target_parent: &Path,
    relink_bundled_references: bool,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<RestoreDone> {
    let manifest = inspect_backup(archive_path)?;
    if manifest.kind != BackupKind::Project {
        return Err(BackupError::Invalid(format!(
            "expected a Project backup, but this archive is a {} backup",
            manifest.kind.label()
        )));
    }

    fs::create_dir_all(target_parent).at(target_parent.display())?;
    let staging =
        create_unique_dir(target_parent, &format!("~essentialkit-restore-{}", std::process::id()))?;

    let extract_result = (|| -> Result<(usize, usize)> {
        let file = File::open(archive_path).at(archive_path.display())?;
        let mut zip = ZipArchive::new(file)?;
        let total = zip.len();
        let mut restored = 0usize;

        for i in 0..total {
            if cancel.load(Ordering::Relaxed) {
                return Err(BackupError::Cancelled);
            }
            let mut entry = zip.by_index(i)?;
            let name = entry.name()?.into_owned();
            if name == MANIFEST_NAME || entry.is_dir() {
                continue;
            }
            let rel = validate_archive_rel_path(&name)?;
            progress(i, total, &name);
            let out_path = staging.join(&rel);
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).at(parent.display())?;
            }
            let mut out = File::create_new(&out_path).at(out_path.display())?;
            io::copy(&mut entry, &mut out).at(out_path.display())?;
            out.sync_all().at(out_path.display())?;
            restored += 1;
        }

        let db_path = staging.join(PROJECT_FILE);
        if !db_path.is_file() {
            return Err(BackupError::Invalid("backup does not contain project.rumble".to_owned()));
        }

        let mut relinked = 0usize;
        if !manifest.bundled_references.is_empty() {
            let conn =
                Connection::open(&db_path).map_err(|e| BackupError::Database(e.to_string()))?;
            for bundled in &manifest.bundled_references {
                let rel_ok = validate_archive_rel_path(&bundled.relative_path)?;
                let restored_copy = staging.join(&rel_ok);
                if !restored_copy.is_file() {
                    continue;
                }
                let orig_exists = Path::new(&bundled.original_path).is_file();
                if relink_bundled_references || !orig_exists {
                    let stored = rel_ok.to_string_lossy().replace('\\', "/");
                    // Store as a managed sample inside the restored project folder.
                    let updated = conn
                        .execute(
                            "UPDATE sample SET managed = 1, path = ?1 WHERE id = ?2",
                            params![stored, bundled.sample_id],
                        )
                        .map_err(|e| BackupError::Database(e.to_string()))?;
                    relinked += updated;
                }
            }
        }

        Ok((restored, relinked))
    })();

    let (files_restored, relinked_samples) = match extract_result {
        Ok(counts) => counts,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(err);
        }
    };

    let base_name = format!("{} (restored)", safe_component(&manifest.name));
    let final_folder =
        move_to_unique_dir(&staging, target_parent, &base_name).inspect_err(|_| {
            let _ = fs::remove_dir_all(&staging);
        })?;
    let project_file = final_folder.join(PROJECT_FILE);
    progress(files_restored, files_restored, PROJECT_FILE);

    Ok(RestoreDone::Project {
        folder: final_folder,
        project_file,
        files_restored,
        relinked_samples,
    })
}

/// Restores `settings.toml` and templates from a Settings & Templates backup archive
/// using atomic writes. Existing templates not in the archive are left alone.
pub fn restore_settings_and_templates(
    archive_path: &Path,
    paths: &AppPaths,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<RestoreDone> {
    let manifest = inspect_backup(archive_path)?;
    if manifest.kind != BackupKind::SettingsAndTemplates {
        return Err(BackupError::Invalid(format!(
            "expected a Settings & Templates backup, but this archive is a {} backup",
            manifest.kind.label()
        )));
    }

    let file = File::open(archive_path).at(archive_path.display())?;
    let mut zip = ZipArchive::new(file)?;
    let total = zip.len();
    let mut files_restored = 0usize;
    let mut settings_restored = false;

    for i in 0..total {
        if cancel.load(Ordering::Relaxed) {
            return Err(BackupError::Cancelled);
        }
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.into_owned();
        if name == MANIFEST_NAME || entry.is_dir() {
            continue;
        }
        let rel = validate_archive_rel_path(&name)?;
        progress(i, total, &name);
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).at(&name)?;

        if name == "settings.toml" {
            write_atomic(&paths.settings_file, &bytes).at(paths.settings_file.display())?;
            settings_restored = true;
            files_restored += 1;
        } else if let Some(rest) = name.strip_prefix("templates/") {
            let clean = validate_archive_rel_path(rest)?;
            let target = paths.templates_dir.join(clean);
            write_atomic(&target, &bytes).at(target.display())?;
            files_restored += 1;
        } else {
            let _ = rel;
        }
    }

    Ok(RestoreDone::SettingsAndTemplates { files_restored, settings_restored })
}

struct WriteBackupParams<'a> {
    kind: BackupKind,
    name: &'a str,
    dest_dir: &'a Path,
    base_stem: &'a str,
    entries: &'a [(String, PathBuf)],
    includes_referenced_samples: bool,
    bundled_references: Vec<BundledReference>,
    skipped_missing: Vec<String>,
}

fn write_backup_zip(
    params: &WriteBackupParams<'_>,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(usize, usize, &str),
) -> Result<BackupDone> {
    fs::create_dir_all(params.dest_dir).at(params.dest_dir.display())?;
    let tmp_name = format!("~essentialkit-backup-{}-{}.zip.tmp", std::process::id(), now_secs());
    let tmp_path = params.dest_dir.join(tmp_name);
    let _ = fs::remove_file(&tmp_path);

    let write_result = (|| -> Result<(usize, u64)> {
        let tmp_file = File::create_new(&tmp_path).at(tmp_path.display())?;
        let mut writer = ZipWriter::new(tmp_file);
        let total = params.entries.len();
        let mut files_written = 0usize;
        let mut total_bytes = 0u64;

        for (idx, (zip_path, disk_path)) in params.entries.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return Err(BackupError::Cancelled);
            }
            progress(idx, total, zip_path);
            let meta = fs::metadata(disk_path).at(disk_path.display())?;
            let size = meta.len();
            // Store already-compressed audio formats directly for speed; deflate text/DB/WAV.
            let compressed_already = zip_path.rsplit_once('.').is_some_and(|(_, ext)| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "mp3" | "ogg" | "flac" | "png" | "jpg" | "jpeg" | "webp" | "zip"
                )
            });
            let method = if compressed_already {
                CompressionMethod::Stored
            } else {
                CompressionMethod::Deflated
            };
            let opts = SimpleFileOptions::default()
                .compression_method(method)
                .large_file(size >= LARGE_FILE);
            writer.start_file(zip_path, opts)?;
            let mut src = File::open(disk_path).at(disk_path.display())?;
            let copied = io::copy(&mut src, &mut writer).at(disk_path.display())?;
            total_bytes = total_bytes.saturating_add(copied);
            files_written += 1;
        }

        let manifest = BackupManifest {
            format_version: FORMAT_VERSION,
            kind: params.kind,
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            created_at_secs: now_secs(),
            name: params.name.to_owned(),
            includes_referenced_samples: params.includes_referenced_samples,
            file_count: files_written,
            total_bytes,
            bundled_references: params.bundled_references.clone(),
        };
        let manifest_toml = toml::to_string_pretty(&manifest)
            .map_err(|e| BackupError::Invalid(format!("could not encode manifest: {e}")))?;
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file(MANIFEST_NAME, opts)?;
        writer.write_all(manifest_toml.as_bytes()).at(MANIFEST_NAME)?;

        let file = writer.finish()?;
        file.sync_all().at(tmp_path.display())?;
        Ok((files_written, total_bytes))
    })();

    let (files_written, total_bytes) = match write_result {
        Ok(res) => res,
        Err(err) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(err);
        }
    };

    let final_archive = move_to_unique_file(&tmp_path, params.dest_dir, params.base_stem, "zip")
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp_path);
        })?;
    progress(files_written, files_written, "Done");

    Ok(BackupDone {
        kind: params.kind,
        archive: final_archive,
        files_written,
        total_bytes,
        skipped_missing: params.skipped_missing.clone(),
    })
}

fn validate_archive_rel_path(name: &str) -> Result<PathBuf> {
    if name.is_empty() || name.contains('\\') || name.starts_with('/') {
        return Err(BackupError::Invalid(format!("unsafe archive path: {name}")));
    }
    let mut clean = PathBuf::new();
    for comp in Path::new(name).components() {
        match comp {
            Component::Normal(part) => {
                let s = part
                    .to_str()
                    .ok_or_else(|| BackupError::Invalid(format!("non-UTF-8 path: {name}")))?;
                if s.is_empty() || s.contains(':') {
                    return Err(BackupError::Invalid(format!("unsafe archive path: {name}")));
                }
                clean.push(s);
            }
            _ => return Err(BackupError::Invalid(format!("unsafe archive path: {name}"))),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(BackupError::Invalid(format!("empty archive path: {name}")));
    }
    Ok(clean)
}

fn move_to_unique_file(tmp: &Path, dir: &Path, stem: &str, ext: &str) -> Result<PathBuf> {
    let mut candidate = dir.join(format!("{stem}.{ext}"));
    let mut number = 2usize;
    loop {
        match super::export_engine::rename(tmp, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                candidate = dir.join(format!("{stem} ({number}).{ext}"));
                number += 1;
            }
            Err(err) => return Err(err).at(candidate.display()),
        }
    }
}

fn create_unique_dir(parent: &Path, base: &str) -> Result<PathBuf> {
    let mut candidate = parent.join(base);
    let mut number = 2usize;
    loop {
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                candidate = parent.join(format!("{base} ({number})"));
                number += 1;
            }
            Err(err) => return Err(err).at(candidate.display()),
        }
    }
}

fn move_to_unique_dir(staging: &Path, parent: &Path, base: &str) -> Result<PathBuf> {
    let mut candidate = parent.join(base);
    let mut number = 2usize;
    loop {
        match super::export_engine::rename(staging, &candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                candidate = parent.join(format!("{base} ({number})"));
                number += 1;
            }
            Err(err) => return Err(err).at(candidate.display()),
        }
    }
}

fn path_to_slash(path: &Path) -> String {
    path.components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Settings;
    use crate::database::models::{AudioFormat, NewSample};

    #[test]
    fn project_backup_and_restore_round_trip_with_bundled_references() {
        let root = tempfile::tempdir().unwrap();
        let projects_dir = root.path().join("projects");
        let backups_dir = root.path().join("backups");
        let ext_dir = root.path().join("external_drums");
        fs::create_dir_all(&ext_dir).unwrap();

        let ext_wav = ext_dir.join("MyKick.wav");
        fs::write(&ext_wav, b"RIFF_FAKE_WAV_BYTES").unwrap();

        let mut library =
            Library::create(&projects_dir, "TestKit", &Settings::built_in_categories()).unwrap();
        library
            .add_samples(
                vec![NewSample {
                    source_key: "ref:kick".to_owned(),
                    name: "MyKick.wav".to_owned(),
                    location: Location::Reference(ext_wav.clone()),
                    origin: ext_wav.display().to_string(),
                    folder: String::new(),
                    format: AudioFormat::Wav,
                    size: 19,
                    duration_ms: Some(120),
                    added_at: 1,
                }],
                true,
            )
            .unwrap();

        // Project stays open (exclusively locked) while we back it up!
        let work = prepare_project_backup(&library, backups_dir.clone(), true).unwrap();
        let cancel = AtomicBool::new(false);
        let done = run_project_backup(work, &cancel, |_, _, _| {}).unwrap();
        assert!(done.archive.is_file());
        assert_eq!(done.kind, BackupKind::Project);
        assert!(done.skipped_missing.is_empty());

        let manifest = inspect_backup(&done.archive).unwrap();
        assert!(manifest.includes_referenced_samples);
        assert_eq!(manifest.bundled_references.len(), 1);

        // Delete the external sample to prove the self-contained restore still works!
        fs::remove_file(&ext_wav).unwrap();

        let restore_parent = root.path().join("restored_projects");
        let restored =
            restore_project_backup(&done.archive, &restore_parent, false, &cancel, |_, _, _| {})
                .unwrap();
        let RestoreDone::Project { project_file, relinked_samples, .. } = restored else {
            panic!("expected project restore");
        };
        assert_eq!(relinked_samples, 1);

        let opened = Library::open(&project_file).unwrap();
        assert_eq!(opened.samples().len(), 1);
        let restored_path = opened.path_of(&opened.samples()[0]);
        assert!(restored_path.is_file());
        assert_eq!(fs::read(restored_path).unwrap(), b"RIFF_FAKE_WAV_BYTES");
    }

    #[test]
    fn kit_folder_backup_includes_files_and_beside_nfo_without_overwriting() {
        let root = tempfile::tempdir().unwrap();
        let kit = root.path().join("MyDrums");
        fs::create_dir_all(kit.join("Kicks")).unwrap();
        fs::write(kit.join("Kicks").join("Kick 1.wav"), b"WAVDATA").unwrap();
        fs::write(root.path().join("MyDrums.nfo"), b"Color=$0000FF\r\n").unwrap();

        let backups_dir = root.path().join("backups");
        let cancel = AtomicBool::new(false);
        let first = backup_kit_folder(&kit, &backups_dir, &cancel, |_, _, _| {}).unwrap();
        let second = backup_kit_folder(&kit, &backups_dir, &cancel, |_, _, _| {}).unwrap();
        assert_ne!(first.archive, second.archive);
        assert!(first.archive.is_file());
        assert!(second.archive.is_file());

        let zip = ZipArchive::new(File::open(&first.archive).unwrap()).unwrap();
        let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        assert!(names.contains(&"kit/Kicks/Kick 1.wav".to_owned()));
        assert!(names.contains(&"beside/MyDrums.nfo".to_owned()));
        assert!(names.contains(&MANIFEST_NAME.to_owned()));
    }

    #[test]
    fn settings_and_templates_backup_and_restore_work() {
        let root = tempfile::tempdir().unwrap();
        let paths = AppPaths::rooted_at(root.path().join("appdata"));
        let settings = Settings { scale_percent: 125, ..Settings::default() };
        settings.save(&paths.settings_file).unwrap();
        fs::create_dir_all(&paths.templates_dir).unwrap();
        fs::write(paths.templates_dir.join("trap.toml"), b"name = 'Trap'\n").unwrap();

        let backups_dir = root.path().join("backups");
        let cancel = AtomicBool::new(false);
        let done =
            backup_settings_and_templates(&paths, &backups_dir, &cancel, |_, _, _| {}).unwrap();

        // Restore into a fresh AppPaths root.
        let target = AppPaths::rooted_at(root.path().join("appdata_restored"));
        let res =
            restore_settings_and_templates(&done.archive, &target, &cancel, |_, _, _| {}).unwrap();
        assert!(matches!(
            res,
            RestoreDone::SettingsAndTemplates { settings_restored: true, files_restored: 2 }
        ));
        assert_eq!(Settings::load(&target.settings_file).settings.scale_percent, 125);
        assert_eq!(
            fs::read_to_string(target.templates_dir.join("trap.toml")).unwrap(),
            "name = 'Trap'\n"
        );
    }

    #[test]
    fn rejects_zip_slip_and_leaves_no_partial_file_on_cancel() {
        assert!(validate_archive_rel_path("../evil.txt").is_err());
        assert!(validate_archive_rel_path("a/../../evil.txt").is_err());
        assert!(validate_archive_rel_path(r"a\b.txt").is_err());
        assert!(validate_archive_rel_path("/abs.txt").is_err());
        assert!(validate_archive_rel_path("C:/drive.txt").is_err());
        assert!(validate_archive_rel_path("samples/Kick 1.wav").is_ok());

        let root = tempfile::tempdir().unwrap();
        let kit = root.path().join("Kit");
        fs::create_dir_all(&kit).unwrap();
        fs::write(kit.join("a.wav"), b"123").unwrap();
        let backups = root.path().join("backups");
        let cancel = AtomicBool::new(true);
        let err = backup_kit_folder(&kit, &backups, &cancel, |_, _, _| {}).unwrap_err();
        assert!(matches!(err, BackupError::Cancelled));
        // No leftover files in backups dir (or backups dir wasn't even created).
        let remaining = fs::read_dir(&backups).map(|d| d.count()).unwrap_or(0);
        assert_eq!(remaining, 0);
    }
}
