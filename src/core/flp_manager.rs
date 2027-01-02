//! Keeps track of how far along music projects are, whatever program they were
//! made with. The project files are only read. What the user notes about them is
//! in a file of its own.

use std::{
    collections::{HashMap, HashSet},
    fs::{File, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use super::{
    audio_match::{self, ExportMatcherCache},
    categorizer,
    daw_files::{self, Metadata},
    flp_parser::{CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_AUTOMATION, CHANNEL_TYPE_GENERATOR, FlpProject, is_backup_flp},
    flp_sounds,
    flp_synth::SynthTimbre,
    importer::now,
};
use crate::{database::models::CategoryKind, utils::filesystem::write_atomic};

/// Folders where programs put copies of projects by themselves.
const BACKUP_FOLDERS: [&str; 6] =
    ["backup", "auto-backups", "session file backups", "history", "autosave", "auto save"];

fn is_backup_folder(name: &str) -> bool {
    BACKUP_FOLDERS.contains(&name.to_lowercase().as_str())
}

/// Whether the scan leaves out a file because of a folder it is in. `path` starts at the
/// folder that is scanned.
pub fn is_in_backup_folder(path: &Path) -> bool {
    let mut folders = path.parent().into_iter().flat_map(Path::components);
    folders.any(|folder| is_backup_folder(&folder.as_os_str().to_string_lossy()))
}

/// How long notes must stay unchanged before they are written.
const SAVE_DELAY: Duration = Duration::from_millis(600);
/// How long to wait after they could not be written.
const RETRY_DELAY: Duration = Duration::from_secs(30);
const UPDATE_EVERY: Duration = Duration::from_millis(80);

/// Bumped when FLP analysis adds new derived fields so cached entries re-scan once.
pub const ANALYSIS_VERSION: u8 = 2;

/// How far along a song is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    #[serde(alias = "idea")]
    Melody,
    Arranging,
    Mixing,
    Mastering,
    Finished,
}

impl Phase {
    pub const ALL: [Self; 5] =
        [Self::Melody, Self::Arranging, Self::Mixing, Self::Mastering, Self::Finished];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Melody => "Melody",
            Self::Arranging => "Arranging",
            Self::Mixing => "Mixing",
            Self::Mastering => "Mastering",
            Self::Finished => "Finished",
        }
    }
}

/// Automatically infers a project's workflow phase from its FL Studio structure.
pub fn infer_flp_phase(project: &FlpProject, has_exported_audio: bool) -> Phase {
    let active_patterns = project.patterns.iter().filter(|p| !p.notes.is_empty()).count();
    let bar_ticks = project.bar_ticks().max(1);
    let active_clips: Vec<_> = project
        .primary_arrangement()
        .map(|arr| arr.clips.iter().filter(|c| !c.muted).collect())
        .unwrap_or_default();
    let active_clip_count = active_clips.len();
    let song_bars = active_clips
        .iter()
        .map(|c| c.pos.saturating_add(c.length.max(1)))
        .max()
        .map_or(0, |ticks| ticks.div_ceil(bar_ticks));

    let sounds = flp_sounds::pick(project);
    let mut has_drums = false;
    let mut has_melody = false;
    for ch in &project.channels {
        if !ch.is_used() || matches!(ch.channel_type, Some(CHANNEL_TYPE_AUTOMATION)) {
            continue;
        }
        let timbre = sounds.get(&ch.iid).copied();
        if timbre == Some(SynthTimbre::Drumkit) {
            has_drums = true;
            continue;
        }
        if matches!(ch.channel_type, Some(CHANNEL_TYPE_GENERATOR)) {
            has_melody = true;
            continue;
        }
        if matches!(ch.channel_type, Some(CHANNEL_TYPE_AUDIO_CLIP)) {
            continue;
        }
        let norm = ch.sample_path.replace('\\', "/");
        let (folder, fname) = norm.rsplit_once('/').unwrap_or(("", &norm));
        let name = if !fname.is_empty() { fname } else { &ch.name };
        if let Some(kind) = categorizer::suggest_kind(name, folder) {
            if matches!(
                kind,
                CategoryKind::Kicks
                    | CategoryKind::Snares
                    | CategoryKind::Claps
                    | CategoryKind::HiHats
                    | CategoryKind::Percussion
                    | CategoryKind::Bass808
            ) {
                has_drums = true;
            }
        }
    }

    let fx_count = project.fx_plugins.len();
    let has_mastering_fx = project.fx_plugins.iter().any(|fx| {
        let l = fx.to_ascii_lowercase();
        [
            "ozone",
            "pro-l",
            "pro l",
            "maximus",
            "soft clipper",
            "fruity limiter",
            "loudmax",
            "gclip",
            "standardclip",
            "gold clip",
            "t-racks",
            "soothe",
            "gullfoss",
            "l2",
            "clipper",
        ]
        .iter()
        .any(|needle| l.contains(needle))
    });

    if has_exported_audio && song_bars >= 24 {
        Phase::Finished
    } else if song_bars >= 24
        && has_drums
        && has_melody
        && active_clip_count >= 8
        && has_mastering_fx
    {
        Phase::Mastering
    } else if song_bars >= 16 && has_drums && has_melody && active_clip_count >= 6 && fx_count >= 4
    {
        Phase::Mixing
    } else if (active_clip_count >= 4 && song_bars >= 8)
        || (active_patterns >= 2 && (has_drums || active_clip_count >= 2))
    {
        Phase::Arranging
    } else {
        Phase::Melody
    }
}

/// Computes the song duration in seconds for an FL Studio project.
pub fn flp_duration_secs(project: &FlpProject) -> Option<f64> {
    let tps = project.ticks_per_second();
    if tps <= 0.0 || !tps.is_finite() {
        return None;
    }
    let bar = project.bar_ticks().max(1);
    let max_ticks = project
        .primary_arrangement()
        .and_then(|arr| {
            arr.clips
                .iter()
                .filter(|c| !c.muted)
                .map(|c| c.pos.saturating_add(c.length))
                .max()
        })
        .filter(|&t| t > 0)
        .or_else(|| {
            project
                .patterns
                .iter()
                .filter(|p| !p.notes.is_empty())
                .map(|p| p.length_ticks(bar))
                .max()
        })?;
    let secs = f64::from(max_ticks) / tps;
    (secs >= 1.0 && secs.is_finite()).then_some(secs)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Todo {
    pub text: String,
    pub done: bool,
}

/// A project file and what the user keeps track of. Times are in seconds since
/// 1970.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub path: PathBuf,
    /// The program, such as “FL Studio”, or the file ending of a type that the
    /// user added.
    pub daw: String,
    pub size: u64,
    pub modified: i64,
    /// The file was not there when the folders were scanned last.
    #[serde(skip_serializing_if = "is_false")]
    pub missing: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub hidden: bool,
    pub phase: Phase,
    /// True once the user explicitly picked a phase (disables auto-phase overwrite).
    #[serde(skip_serializing_if = "is_false")]
    pub phase_manual: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase_changed: Option<i64>,
    /// User-defined custom tags attached to this project.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// User-imported final audio export (WAV/MP3/FLAC) to play instead of MIDI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked_audio: Option<PathBuf>,
    /// Auto-matched exported audio file found by name or duration+BPM/key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched_audio: Option<PathBuf>,
    /// Cached existence flag for `linked_audio` (refreshed on load/scan/link/click).
    #[serde(skip)]
    pub linked_audio_exists: bool,
    /// Cached existence flag for `linked_audio` or `matched_audio` (avoids `is_file()` in `rows()`).
    #[serde(skip)]
    pub audio_export_exists: bool,
    /// Estimated MIDI/playlist length in seconds (for smart export matching).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub midi_duration_secs: Option<f64>,
    #[serde(skip_serializing_if = "is_zero_u8")]
    pub analysis_version: u8,
    /// `YYYY-MM-DD`
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deadline: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// What the user typed. It goes before what the file says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_bpm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub own_key: Option<String>,
    pub metadata: Metadata,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<Todo>,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn is_zero_u8(value: &u8) -> bool {
    *value == 0
}

impl Project {
    pub fn name(&self) -> String {
        self.path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn bpm(&self) -> Option<f64> {
        self.own_bpm.or(self.metadata.bpm)
    }

    pub fn key(&self) -> Option<&str> {
        self.own_key.as_deref().or(self.metadata.key.as_deref())
    }

    /// Refreshes cached `linked_audio_exists` / `audio_export_exists` flags from disk.
    pub fn refresh_audio_cache(&mut self) {
        self.linked_audio_exists = self.linked_audio.as_deref().is_some_and(Path::is_file);
        self.audio_export_exists =
            self.linked_audio_exists || self.matched_audio.as_deref().is_some_and(Path::is_file);
    }

    /// Returns the user-linked final export if cached as present, otherwise the auto-matched export.
    pub fn audio_export(&self) -> Option<&Path> {
        if self.linked_audio_exists {
            return self.linked_audio.as_deref();
        }
        if self.audio_export_exists {
            return self.matched_audio.as_deref();
        }
        None
    }

    pub fn has_linked_audio(&self) -> bool {
        self.linked_audio_exists
    }

    pub fn set_phase(&mut self, phase: Phase) {
        self.phase_manual = true;
        if self.phase != phase {
            self.phase = phase;
            self.phase_changed = Some(now());
        }
    }

    /// Whether the user noted anything that must not get lost.
    pub fn is_tracked(&self) -> bool {
        self.phase != Phase::Melody
            || self.phase_manual
            || self.phase_changed.is_some()
            || self.hidden
            || self.deadline.is_some()
            || !self.notes.is_empty()
            || self.own_bpm.is_some()
            || self.own_key.is_some()
            || !self.todos.is_empty()
            || !self.tags.is_empty()
            || self.linked_audio.is_some()
    }
}

fn lock(file: &Path) -> Result<File, TryLockError> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder).map_err(TryLockError::Error)?;
    }
    let lock = file.with_extension("lock");
    let lock = File::options().write(true).create(true).truncate(false).open(lock);
    let lock = lock.map_err(TryLockError::Error)?;
    lock.try_lock()?;
    Ok(lock)
}

/// Windows compares paths without case.
fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    projects: Vec<Project>,
}

enum WriteCmd {
    Save { file: PathBuf, projects: Vec<Project> },
    Flush(Sender<io::Result<()>>),
}

struct ProjectsWriter {
    tx: Sender<WriteCmd>,
    handle: Option<JoinHandle<()>>,
    last_failed: Arc<AtomicBool>,
}

impl ProjectsWriter {
    fn spawn() -> io::Result<Self> {
        let (tx, rx) = channel::<WriteCmd>();
        let last_failed = Arc::new(AtomicBool::new(false));
        let failed_flag = Arc::clone(&last_failed);
        let handle = std::thread::Builder::new().name("projects-writer".to_owned()).spawn(move || {
            let mut last_err: Option<io::Error> = None;
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    WriteCmd::Save { file, projects } => {
                        let res = write_projects_atomic(&file, &projects);
                        if let Err(err) = res {
                            tracing::error!(%err, path = %file.display(), "projects not saved");
                            failed_flag.store(true, Ordering::Release);
                            last_err = Some(err);
                        } else {
                            failed_flag.store(false, Ordering::Release);
                            last_err = None;
                        }
                    }
                    WriteCmd::Flush(ack) => {
                        let reply = match last_err.take() {
                            Some(err) => Err(err),
                            None => Ok(()),
                        };
                        let _ = ack.send(reply);
                    }
                }
            }
        })?;
        Ok(Self { tx, handle: Some(handle), last_failed })
    }
}

impl std::fmt::Debug for ProjectsWriter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectsWriter").finish_non_exhaustive()
    }
}

impl Drop for ProjectsWriter {
    fn drop(&mut self) {
        let (ack_tx, ack_rx) = channel();
        if self.tx.send(WriteCmd::Flush(ack_tx)).is_ok() {
            let _ = ack_rx.recv();
        }
        // Replace sender? Handle joins cleanly after thread sees closed channel if dropped after.
        // We can't drop `self.tx` before `join`, so wait for flush ack above and detach join.
        let _ = self.handle.take();
    }
}

fn write_projects_atomic(file: &Path, list: &[Project]) -> io::Result<()> {
    let text = toml::to_string(&Stored { projects: list.to_vec() })
        .map_err(|error| io::Error::other(error.to_string()))?;
    write_atomic(file, text.as_bytes())
}

/// All projects that are known, and the file they are kept in.
#[derive(Debug, Default)]
pub struct Projects {
    /// `None` when the file is there but can't be read, or another window has
    /// it, so it is left alone.
    file: Option<PathBuf>,
    /// Held as long as this is open, so that no other window writes the file.
    lock: Option<File>,
    list: Vec<Project>,
    /// Lowercased path -> index in `list` for O(1) lookups.
    path_index: HashMap<String, usize>,
    /// Since when there are changes that are not stored.
    changed: Option<Instant>,
    /// Incremented whenever `list` changes (used to invalidate dashboard stats cache).
    revision: u64,
    writer: Option<ProjectsWriter>,
}

impl Projects {
    /// Also returns what the user should know, if something went wrong. A file
    /// that isn't valid is kept as a copy.
    pub fn load(file: &Path) -> (Self, Option<String>) {
        let mut projects = Self { file: Some(file.to_path_buf()), ..Self::default() };
        let in_use = match lock(file) {
            Ok(lock) => {
                projects.lock = Some(lock);
                None
            }
            Err(TryLockError::WouldBlock) => {
                projects.file = None;
                Some("The app is open in another window, which keeps the Manager's notes. Changes to them in this window are not saved.".to_owned())
            }
            // Some drives can't lock. The notes are kept there all the same.
            Err(TryLockError::Error(error)) => {
                tracing::warn!(%error, path = %file.display(), "projects not locked");
                None
            }
        };
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return (projects, in_use),
            Err(error) => {
                tracing::error!(%error, path = %file.display(), "projects not read");
                projects.file = None;
                let text = format!(
                    "The Manager's notes could not be read ({error}). Changes are not saved until you start the app again."
                );
                return (projects, Some(text));
            }
        };
        match toml::from_str::<Stored>(&text) {
            Ok(stored) => {
                projects.list = stored.projects;
                for project in &mut projects.list {
                    project.refresh_audio_cache();
                }
                projects.rebuild_path_index();
                (projects, in_use)
            }
            Err(error) => {
                tracing::error!(%error, path = %file.display(), "projects are not valid");
                let copy = file.with_extension("toml.invalid");
                if std::fs::copy(file, &copy).is_err() {
                    projects.file = None;
                }
                let text = format!(
                    "The Manager's notes could not be understood. The old file was kept at {}.",
                    copy.display()
                );
                (projects, Some(text))
            }
        }
    }

    /// Whether changes are stored at all.
    pub fn is_stored(&self) -> bool {
        self.file.is_some()
    }

    pub fn all(&self) -> &[Project] {
        &self.list
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// O(1) lookup by lowercased path.
    pub fn index_of(&self, path: &Path) -> Option<usize> {
        self.path_index.get(&key(path)).copied()
    }

    fn rebuild_path_index(&mut self) {
        self.path_index.clear();
        self.path_index.reserve(self.list.len());
        for (index, project) in self.list.iter().enumerate() {
            self.path_index.insert(key(&project.path), index);
        }
    }

    /// Changes a project. It is stored a moment later, by [`store`](Self::store).
    pub fn change(&mut self, index: usize, change: impl FnOnce(&mut Project)) {
        if let Some(project) = self.list.get_mut(index) {
            let before = project.clone();
            change(project);
            if project.linked_audio != before.linked_audio
                || project.matched_audio != before.matched_audio
            {
                project.refresh_audio_cache();
            }
            if project.path != before.path {
                self.path_index.remove(&key(&before.path));
                self.path_index.insert(key(&project.path), index);
            }
            if *project != before {
                self.changed = Some(Instant::now());
                self.revision = self.revision.wrapping_add(1);
            }
        }
    }

    /// Takes a project off the list. Its file stays.
    pub fn forget(&mut self, index: usize) {
        if index < self.list.len() {
            self.list.remove(index);
            self.rebuild_path_index();
            self.changed = Some(Instant::now());
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// Writes what has changed, once that is a moment ago or right away.
    /// Background auto-saves (`right_away == false`) run on a writer thread so the GUI
    /// thread never stalls on large TOML writes. Returns how long to wait for the next try.
    pub fn store(&mut self, right_away: bool) -> io::Result<Option<Duration>> {
        if let Some(writer) = &self.writer
            && writer.last_failed.swap(false, Ordering::AcqRel)
            && self.changed.is_none()
        {
            self.changed = Some(Instant::now() + RETRY_DELAY);
        }
        let Some(since) = self.changed else {
            if right_away && let Some(writer) = &self.writer {
                let (ack_tx, ack_rx) = channel();
                if writer.tx.send(WriteCmd::Flush(ack_tx)).is_ok()
                    && let Ok(res) = ack_rx.recv()
                {
                    res?;
                }
            }
            return Ok(None);
        };
        let left = SAVE_DELAY.saturating_sub(since.elapsed());
        if !right_away && !left.is_zero() {
            return Ok(Some(left));
        }
        self.changed = None;
        let Some(file) = self.file.clone() else { return Ok(None) };
        let snapshot = self.list.clone();

        if right_away {
            if let Some(writer) = &self.writer {
                let (ack_tx, ack_rx) = channel();
                let _ = writer.tx.send(WriteCmd::Save { file, projects: snapshot });
                let _ = writer.tx.send(WriteCmd::Flush(ack_tx));
                let res = ack_rx
                    .recv()
                    .unwrap_or_else(|_| Err(io::Error::other("projects writer disconnected")));
                if res.is_err() {
                    self.changed = Some(Instant::now() + RETRY_DELAY);
                }
                return res.map(|()| None);
            }
            let written = write_projects_atomic(&file, &snapshot);
            if written.is_err() {
                self.changed = Some(Instant::now() + RETRY_DELAY);
            }
            return written.map(|()| None);
        }

        if self.writer.is_none() {
            match ProjectsWriter::spawn() {
                Ok(w) => self.writer = Some(w),
                Err(err) => {
                    tracing::warn!(%err, "falling back to sync projects save");
                    let written = write_projects_atomic(&file, &snapshot);
                    if written.is_err() {
                        self.changed = Some(Instant::now() + RETRY_DELAY);
                    }
                    return written.map(|()| None);
                }
            }
        }
        if let Some(writer) = &self.writer
            && writer.tx.send(WriteCmd::Save { file, projects: snapshot }).is_err()
        {
            self.changed = Some(Instant::now() + RETRY_DELAY);
        }
        Ok(None)
    }

    /// What a scan has to know about the projects that are there already.
    pub fn known(&self) -> Vec<Known> {
        self.list
            .iter()
            .map(|project| Known {
                path: project.path.clone(),
                size: project.size,
                modified: project.modified,
                metadata: project.metadata.clone(),
                midi_duration_secs: project.midi_duration_secs,
                matched_audio: project.matched_audio.clone(),
                inferred_phase: None,
                analysis_version: project.analysis_version,
            })
            .collect()
    }

    /// Takes over what a scan found. Projects with notes always stay. One that
    /// was moved keeps its notes, if its name and size say that it is the same.
    pub fn merge(&mut self, scan: Scan) {
        let places: HashMap<String, usize> =
            self.list.iter().enumerate().map(|(index, p)| (key(&p.path), index)).collect();
        let gone: HashSet<String> = scan.gone.iter().map(|path| key(path)).collect();
        for project in &mut self.list {
            project.missing = gone.contains(&key(&project.path));
        }
        let mut found_again = HashSet::new();
        let mut new = Vec::new();
        for found in scan.found {
            match places.get(&key(&found.path)) {
                Some(&index) => {
                    found_again.insert(index);
                    self.list[index].update(found);
                }
                None => new.push(found),
            }
        }
        let same = |project: &Project, found: &Found| {
            project.size == found.size
                && project.path.file_name().map(|name| key(Path::new(name)))
                    == found.path.file_name().map(|name| key(Path::new(name)))
        };
        let mut moves = Vec::new();
        let mut added = Vec::new();
        for (at, found) in new.iter().enumerate() {
            let mut lost = self.list.iter().enumerate().filter(|(_, p)| p.missing && same(p, found));
            let one = match (lost.next(), lost.next()) {
                (Some((index, project)), None) => {
                    // Copies of it can be in several places.
                    let copies = new.iter().filter(|other| same(project, other)).count();
                    (copies == 1).then_some(index)
                }
                _ => None,
            };
            match one {
                Some(index) => moves.push((index, at)),
                None => added.push(at),
            }
        }
        for (index, at) in moves {
            found_again.insert(index);
            self.list[index].update(new[at].clone());
        }
        let mut index = 0;
        self.list.retain(|project| {
            let stays = found_again.contains(&index) || project.is_tracked();
            index += 1;
            stays
        });
        self.list.extend(added.into_iter().map(|at| {
            let mut project = Project::default();
            project.update(new[at].clone());
            project
        }));
        self.rebuild_path_index();
        self.changed = Some(Instant::now());
        self.revision = self.revision.wrapping_add(1);
    }
}

impl Project {
    fn update(&mut self, found: Found) {
        let Found {
            path,
            daw,
            size,
            modified,
            metadata,
            midi_duration_secs,
            matched_audio,
            inferred_phase,
            analysis_version,
        } = found;
        (self.path, self.daw, self.size, self.modified) = (path, daw, size, modified);
        self.metadata = metadata;
        self.midi_duration_secs = midi_duration_secs;
        self.matched_audio = matched_audio;
        self.analysis_version = analysis_version;
        if !self.phase_manual
            && self.phase_changed.is_none()
            && let Some(auto_phase) = inferred_phase
        {
            self.phase = auto_phase;
        }
        self.missing = false;
        self.refresh_audio_cache();
    }
}

/// See [`Projects::known`].
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    path: PathBuf,
    size: u64,
    modified: i64,
    metadata: Metadata,
    midi_duration_secs: Option<f64>,
    matched_audio: Option<PathBuf>,
    inferred_phase: Option<Phase>,
    analysis_version: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub daw: String,
    pub size: u64,
    pub modified: i64,
    pub metadata: Metadata,
    pub midi_duration_secs: Option<f64>,
    pub matched_audio: Option<PathBuf>,
    pub inferred_phase: Option<Phase>,
    pub analysis_version: u8,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scan {
    pub found: Vec<Found>,
    /// Known projects whose file is not there.
    pub gone: Vec<PathBuf>,
    /// Folders that could not be opened.
    pub unreadable: Vec<PathBuf>,
}

#[derive(Debug)]
pub enum ScanEvent {
    Progress {
        done: usize,
        total: usize,
        current: String,
    },
    /// `None` when it was cancelled.
    Finished(Option<Scan>),
}

/// Looks for projects on a worker thread.
#[derive(Debug)]
pub struct ScanJob {
    pub events: Receiver<ScanEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ScanJob {
    /// `types` are more file endings that count as projects.
    pub fn start(
        folders: Vec<PathBuf>,
        types: Vec<String>,
        known: Vec<Known>,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        let worker = std::thread::Builder::new().name("project scan".to_owned()).spawn(move || {
            let mut last_update: Option<Instant> = None;
            let result = scan(&folders, &types, known, &cancelled, |done, total, current| {
                if last_update.is_none_or(|last| last.elapsed() >= UPDATE_EVERY) {
                    last_update = Some(Instant::now());
                    let current = current.to_owned();
                    let _ = sender.send(ScanEvent::Progress { done, total, current });
                    wake();
                }
            });
            // Fails only when the app has closed in the meantime.
            let _ = sender.send(ScanEvent::Finished(result));
            wake();
        })?;
        Ok(Self { events, cancel, worker: Some(worker) })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn join(&mut self) {
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the project scan panicked");
        }
    }
}

impl Drop for ScanJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The program of a project file, or `None` if it is something else or a copy
/// that a program made by itself.
fn daw_of(path: &Path, types: &[String]) -> Option<String> {
    let name = path.file_name()?.to_str()?.to_lowercase();
    if is_backup_flp(path) || name.contains("_autosave") {
        return None;
    }
    if let Some(daw) = daw_files::daw_of(path) {
        return Some(daw.to_owned());
    }
    let ending = path.extension()?.to_str()?;
    let known = types.iter().find(|known| known.trim_start_matches('.').eq_ignore_ascii_case(ending));
    known.map(|_| ending.to_uppercase())
}

/// Returns `None` when it was cancelled. Changes nothing.
fn scan(
    folders: &[PathBuf],
    types: &[String],
    known: Vec<Known>,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Option<Scan> {
    let mut scan = Scan::default();
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for folder in folders {
        if std::fs::read_dir(folder).is_err() {
            scan.unreadable.push(folder.clone());
            continue;
        }
        let mut walk = WalkDir::new(folder).sort_by_file_name().into_iter();
        while let Some(entry) = walk.next() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            // A folder inside that can't be opened doesn't stop the others.
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let is_folder = entry.file_type().is_dir();
            if is_folder && entry.depth() > 0 {
                let name = entry.file_name().to_string_lossy();
                let bundle = daw_files::is_bundle(path);
                if bundle || is_backup_folder(&name) {
                    walk.skip_current_dir();
                }
                if !bundle {
                    continue;
                }
            } else if !entry.file_type().is_file() {
                continue;
            }
            // Folders in the list can be inside each other.
            if let Some(daw) = daw_of(path, types)
                && seen.insert(key(path))
            {
                files.push((path.to_path_buf(), daw));
            }
        }
    }

    let known: HashMap<String, Known> = known.into_iter().map(|k| (key(&k.path), k)).collect();
    let total = files.len();
    let export_cache = Mutex::new(ExportMatcherCache::new());
    let next_idx = AtomicUsize::new(0);
    let done_count = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8)
        .min(total.max(1));

    let process_one = |path: PathBuf, daw: String| -> Option<Found> {
        let about = std::fs::metadata(&path).ok()?;
        let size = if about.is_dir() { size_of(&path) } else { about.len() };
        let modified = seconds(about.modified());
        // One that nothing is known of may just have been in use. Re-analyze once when
        // `analysis_version` bumps so existing FLP entries gain key, duration, auto-phase, and export match.
        let is_flp = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("flp"));
        let before = known.get(&key(&path)).filter(|k| {
            k.size == size
                && k.modified == modified
                && k.metadata != Metadata::default()
                && (!is_flp || k.analysis_version >= ANALYSIS_VERSION)
        });
        let (metadata, midi_duration_secs, matched_audio, inferred_phase, ver) =
            if let Some(k) = before {
                (
                    k.metadata.clone(),
                    k.midi_duration_secs,
                    k.matched_audio.clone().filter(|p| p.is_file()),
                    k.inferred_phase,
                    k.analysis_version,
                )
            } else if is_flp {
                if let Some((meta, flp)) = daw_files::read_flp_full_safe(&path) {
                    let dur = flp_duration_secs(&flp);
                    let matched = {
                        let mut cache = export_cache.lock().unwrap_or_else(|e| e.into_inner());
                        audio_match::find_matching_export_cached(
                            &path,
                            meta.bpm,
                            meta.key.as_deref(),
                            dur,
                            &mut cache,
                        )
                    };
                    let auto_phase = infer_flp_phase(&flp, matched.is_some());
                    (meta, dur, matched, Some(auto_phase), ANALYSIS_VERSION)
                } else {
                    (Metadata::default(), None, None, None, ANALYSIS_VERSION)
                }
            } else {
                let meta = daw_files::read(&path);
                let matched = {
                    let mut cache = export_cache.lock().unwrap_or_else(|e| e.into_inner());
                    audio_match::find_matching_export_cached(
                        &path,
                        meta.bpm,
                        meta.key.as_deref(),
                        None,
                        &mut cache,
                    )
                };
                (meta, None, matched, None, ANALYSIS_VERSION)
            };
        Some(Found {
            path,
            daw,
            size,
            modified,
            metadata,
            midi_duration_secs,
            matched_audio,
            inferred_phase,
            analysis_version: ver,
        })
    };

    let mut indexed_found: Vec<(usize, Found)> = if workers <= 1 || total <= 4 {
        let mut out = Vec::with_capacity(total);
        for (done, (path, daw)) in files.into_iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return None;
            }
            progress(done, total, &path.file_name().unwrap_or_default().to_string_lossy());
            if let Some(found) = process_one(path, daw) {
                out.push((done, found));
            }
        }
        out
    } else {
        let (prog_tx, prog_rx) = channel::<(usize, String)>();
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let files = &files;
                    let next_idx = &next_idx;
                    let done_count = &done_count;
                    let prog_tx = prog_tx.clone();
                    let process_one = &process_one;
                    s.spawn(move || {
                        let mut local = Vec::new();
                        loop {
                            if cancel.load(Ordering::Relaxed) {
                                break;
                            }
                            let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                            if idx >= total {
                                break;
                            }
                            let (ref path, ref daw) = files[idx];
                            let found = process_one(path.clone(), daw.clone());
                            let done = done_count.fetch_add(1, Ordering::Relaxed);
                            let _ = prog_tx.send((
                                done,
                                path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
                            ));
                            if let Some(found) = found {
                                local.push((idx, found));
                            }
                        }
                        local
                    })
                })
                .collect();
            drop(prog_tx);
            while let Ok((done, current)) = prog_rx.recv() {
                progress(done, total, &current);
            }
            let mut combined = Vec::with_capacity(total);
            for h in handles {
                if let Ok(mut part) = h.join() {
                    combined.append(&mut part);
                }
            }
            combined
        })
    };
    if cancel.load(Ordering::Relaxed) {
        return None;
    }
    indexed_found.sort_by_key(|(idx, _)| *idx);
    scan.found = indexed_found.into_iter().map(|(_, f)| f).collect();
    scan.gone = known
        .into_values()
        .filter(|known| !seen.contains(&key(&known.path)) && !known.path.exists())
        .map(|known| known.path)
        .collect();
    Some(scan)
}

fn size_of(folder: &Path) -> u64 {
    let files = WalkDir::new(folder).into_iter().flatten();
    files.filter_map(|entry| entry.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum()
}

fn seconds(time: io::Result<SystemTime>) -> i64 {
    let since = time.ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |since| since.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn run(folders: &[&Path], types: &[&str], projects: &mut Projects) -> Scan {
        let folders: Vec<_> = folders.iter().map(|folder| folder.to_path_buf()).collect();
        let types: Vec<_> = types.iter().map(|&ending| ending.to_owned()).collect();
        let cancel = AtomicBool::new(false);
        let found = scan(&folders, &types, projects.known(), &cancel, |_, _, _| {}).unwrap();
        projects.merge(found.clone());
        found
    }

    fn names(projects: &Projects) -> Vec<String> {
        projects.all().iter().map(Project::name).collect()
    }

    #[test]
    fn projects_of_all_programs_are_found_without_their_backups() {
        let dir = tempfile::tempdir().unwrap();
        for file in [
            "a.flp",
            "b.ALS",
            "c.txt",
            "d.xyz",
            "Backup/a.flp",
            "a (autosaved at 12h).flp",
            "e_AutoSave.cpr",
            "f.logicx/Alternatives/000/ProjectData",
        ] {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, file).unwrap();
        }
        let mut projects = Projects::default();
        run(&[dir.path(), dir.path()], &[".xyz"], &mut projects);
        let daws: Vec<_> = projects.all().iter().map(|p| p.daw.as_str()).collect();
        assert_eq!(names(&projects), ["a", "b", "d", "f"]);
        assert_eq!(daws, ["FL Studio", "Ableton Live", "XYZ", "Logic Pro"]);
        assert!(projects.all()[3].size > 0);
        let gone = dir.path().join("gone");
        assert_eq!(run(&[&gone], &[], &mut projects).unreadable, [gone]);
        assert!(projects.all().is_empty(), "nothing was noted about them");
    }

    #[test]
    fn notes_follow_a_file_that_moved_and_stay_when_it_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("Song.flp"), "one").unwrap();
        fs::write(old.join("Other.flp"), "two").unwrap();
        let mut projects = Projects::default();
        run(&[&old, &new], &[], &mut projects);
        let song = names(&projects).iter().position(|name| name == "Song").unwrap();
        projects.change(song, |project| project.set_phase(Phase::Mixing));

        fs::rename(old.join("Song.flp"), new.join("Song.flp")).unwrap();
        run(&[&old, &new], &[], &mut projects);
        assert_eq!(projects.all().len(), 2);
        let moved = projects.all().iter().find(|p| p.name() == "Song").unwrap();
        assert_eq!((moved.phase, moved.path.clone()), (Phase::Mixing, new.join("Song.flp")));
        assert!(!moved.missing);

        // Two copies: nobody can say which one it is.
        fs::remove_file(new.join("Song.flp")).unwrap();
        for folder in ["copy 1", "copy 2"] {
            fs::create_dir_all(old.join(folder)).unwrap();
            fs::write(old.join(folder).join("Song.flp"), "one").unwrap();
        }
        fs::remove_file(old.join("Other.flp")).unwrap();
        run(&[&old, &new], &[], &mut projects);
        assert_eq!(names(&projects), ["Song"; 3]);
        assert_eq!(projects.all().iter().filter(|p| p.missing).count(), 1);
        assert!(projects.all().iter().all(|p| p.missing == (p.phase == Phase::Mixing)));
    }

    #[test]
    fn a_second_window_leaves_the_notes_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data/flp-manager.toml");
        for name in ["a.flp", "b.flp"] {
            fs::write(dir.path().join(name), name).unwrap();
        }
        let (mut first, problem) = Projects::load(&file);
        assert!(problem.is_none() && first.is_stored());
        run(&[dir.path()], &[], &mut first);
        first.change(0, |project| project.notes = "first".to_owned());
        first.store(true).unwrap();

        let (mut second, problem) = Projects::load(&file);
        assert!(problem.unwrap().contains("another window"));
        assert_eq!(second.all(), first.all(), "it can still show them");
        second.change(1, |project| project.notes = "second".to_owned());
        second.store(true).unwrap();
        assert!(!second.is_stored());
        assert!(!fs::read_to_string(&file).unwrap().contains("second"));

        drop(first);
        let (third, problem) = Projects::load(&file);
        assert!(problem.is_none() && third.is_stored());
        assert_eq!(third.all()[0].notes, "first");
    }

    #[test]
    fn a_file_that_told_nothing_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.rpp"), "<REAPER_PROJECT 0.1 \"7.0\"\n  TEMPO 93 4 4\n>\n").unwrap();
        let mut projects = Projects::default();
        run(&[dir.path()], &[], &mut projects);
        assert_eq!(projects.all()[0].bpm(), Some(93.0));
        // As if it had been in use the first time.
        projects.change(0, |project| project.metadata = Metadata::default());
        run(&[dir.path()], &[], &mut projects);
        assert_eq!(projects.all()[0].bpm(), Some(93.0));
        // Others are not, because that takes long.
        projects.change(0, |project| project.metadata.bpm = Some(1.0));
        run(&[dir.path()], &[], &mut projects);
        assert_eq!(projects.all()[0].bpm(), Some(1.0));
    }

    #[test]
    fn notes_are_stored_and_a_broken_file_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("data/flp-manager.toml");
        fs::write(dir.path().join("a.flp"), "a").unwrap();
        let (mut projects, problem) = Projects::load(&file);
        assert_eq!(problem, None);
        run(&[dir.path()], &[], &mut projects);
        projects.change(0, |project| {
            project.notes = "Zweite Strophe fehlt\n“808” lauter".to_owned();
            project.deadline = Some("2027-02-01".to_owned());
            project.todos.push(Todo { text: "Mix".to_owned(), done: true });
            project.own_bpm = Some(141.5);
        });
        assert!(projects.store(false).unwrap().is_some(), "not yet");
        assert!(projects.store(true).unwrap().is_none());
        drop(projects.lock.take());
        let (again, _) = Projects::load(&file);
        assert_eq!(again.all(), projects.all());
        drop(again);

        fs::write(&file, "projects = [broken").unwrap();
        let (empty, problem) = Projects::load(&file);
        assert!(empty.all().is_empty() && problem.is_some());
        let kept = fs::read_to_string(file.with_extension("toml.invalid")).unwrap();
        assert_eq!(kept, "projects = [broken");
    }

    #[test]
    fn old_idea_phase_migrates_to_melody_and_infers_phases() {
        let old = r#"phase = "idea""#;
        let p: Project = toml::from_str(old).unwrap();
        assert_eq!(p.phase, Phase::Melody);

        let mut flp = super::super::flp_parser::FlpProject::blank("sketch.flp".into());
        flp.tempo_bpm = Some(140.0);
        // Single melody channel, no drums, no playlist -> Melody
        flp.channels.push(super::super::flp_parser::FlpChannel {
            iid: 0,
            channel_type: Some(CHANNEL_TYPE_GENERATOR),
            enabled: true,
            name: "Keys".to_owned(),
            plugin_name: "FL Keys".to_owned(),
            preset_name: None,
            library_name: None,
            sample_path: String::new(),
            color: None,
            note_count: 8,
            playlist_count: 0,
            active_playlist_count: 0,
        });
        flp.patterns.push(super::super::flp_parser::FlpPattern {
            id: 1,
            name: "Mel".to_owned(),
            color: None,
            notes: vec![super::super::flp_parser::FlpNote {
                pos: 0,
                duration: 96,
                channel_iid: 0,
                key: 60,
                fine_pitch: 120,
                pan: 64,
                velocity: 100,
                flags: 0,
            }],
        });
        assert_eq!(infer_flp_phase(&flp, false), Phase::Melody);

        // Add a drum channel + second active pattern -> Arranging
        flp.channels.push(super::super::flp_parser::FlpChannel {
            iid: 1,
            channel_type: Some(super::super::flp_parser::CHANNEL_TYPE_SAMPLER),
            enabled: true,
            name: "Kick".to_owned(),
            plugin_name: "Sampler".to_owned(),
            preset_name: None,
            library_name: None,
            sample_path: r"C:\Kits\Kick 01.wav".to_owned(),
            color: None,
            note_count: 4,
            playlist_count: 0,
            active_playlist_count: 0,
        });
        flp.patterns.push(super::super::flp_parser::FlpPattern {
            id: 2,
            name: "Drums".to_owned(),
            color: None,
            notes: vec![super::super::flp_parser::FlpNote {
                pos: 0,
                duration: 24,
                channel_iid: 1,
                key: 60,
                fine_pitch: 120,
                pan: 64,
                velocity: 100,
                flags: 0,
            }],
        });
        assert_eq!(infer_flp_phase(&flp, false), Phase::Arranging);

        // Populate 24 bars (24 * 384 = 9216 ticks) across 8 clips + 4 FX -> Mixing
        let clips: Vec<_> = (0..8u32)
            .map(|i| super::super::flp_parser::PlaylistClip {
                pos: i * 1152,
                length: 1152,
                track_index: 0,
                kind: super::super::flp_parser::PlaylistClipKind::Pattern(1),
                muted: false,
                start_offset_beats: None,
            })
            .collect();
        flp.arrangements.push(super::super::flp_parser::FlpArrangement {
            id: 0,
            name: "Main".to_owned(),
            clips,
        });
        flp.fx_plugins = ["EQ", "Comp", "Reverb", "Delay"].map(str::to_owned).to_vec();
        assert_eq!(infer_flp_phase(&flp, false), Phase::Mixing);

        // Add mastering limiter -> Mastering
        flp.fx_plugins.push("FabFilter Pro-L 2".to_owned());
        assert_eq!(infer_flp_phase(&flp, false), Phase::Mastering);

        // With exported audio -> Finished
        assert_eq!(infer_flp_phase(&flp, true), Phase::Finished);
    }

    #[test]
    fn custom_tags_and_linked_audio_mark_project_tracked() {
        let mut p = Project::default();
        assert!(!p.is_tracked());
        p.tags.push("Placement".to_owned());
        assert!(p.is_tracked());
        p.tags.clear();
        p.linked_audio = Some(PathBuf::from("C:/Exports/song.wav"));
        assert!(p.is_tracked());
    }
}
