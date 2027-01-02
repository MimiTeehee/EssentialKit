//! Read-only FLP folder hierarchy analyzer, 3-stage recording detector, safe move
//! planner, and persistent 1-click Undo Journal for FL Studio project libraries.
//!
//! Safety guarantees:
//! - `.flp` binary contents are NEVER modified.
//! - Existing destination files/folders are NEVER overwritten.
//! - FL 21+ project folders (containing `Audio/`, `Recorded/`, `Samples/`, or matching
//!   `ev=202` `DataPath`) are moved atomically as whole bundles so relative links never break.
//! - Every batch writes a persistent JSON Undo Journal so 1-click Undo restores every file
//!   and prunes only empty directories created by that run.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use walkdir::WalkDir;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::{
    audio_file, categorizer,
    flp_analyzer::SimpleDate,
    flp_parser::{
        CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_SAMPLER, FlpProject, ParseMode, is_backup_flp,
        parse_flp_with_mode,
    },
    flp_resolver::{AUDIO_EXTENSIONS, SampleResolver, cached_sample_resolver},
    flp_synth::resolve_project_sample,
};
use crate::{
    database::models::CategoryKind,
    utils::filesystem::{safe_component, write_atomic},
};

const RECORDING_FOLDER_TOKENS: &[&str] = &[
    "recordings",
    "recording",
    "vocals",
    "vocal",
    "vox",
    "recorded",
    "songs",
    "song",
    "tracks",
    "sessions",
    "session",
    "with vocals",
    "with recordings",
    "rec",
];

const BEAT_FOLDER_TOKENS: &[&str] = &[
    "beats",
    "beat",
    "instrumentals",
    "instrumental",
    "inst",
    "no vocals",
    "no recordings",
    "unrecorded",
    "prod",
    "production",
    "demos",
    "ideas",
];

const VOCAL_NAME_TOKENS: &[&str] = &[
    "vox",
    "vocal",
    "vocals",
    "verse",
    "hook",
    "chorus",
    "adlib",
    "adlibs",
    "main",
    "lead",
    "mic",
    "take",
    "rec",
    "record",
    "recording",
    "rap",
    "sing",
    "harm",
    "harmony",
    "dub",
    "bgv",
    "freestyle",
    "acapella",
    "bridge",
    "intro vox",
];

const LOOP_PACK_MARKERS: &[&str] = &[
    "loop",
    "loops",
    "splice",
    "cymatics",
    "kshmr",
    "vengeance",
    "oneshot",
    "one-shot",
    "one_shot",
    "prod tag",
    "producer tag",
    "riser",
    "sweep",
    "transition",
    "downlifter",
    "uplifter",
    "drumloop",
    "melody loop",
];

const VOCAL_FX_PLUGINS: &[&str] = &[
    "auto-tune",
    "autotune",
    "melodyne",
    "newtone",
    "pitcher",
    "waves tune",
    "metatune",
    "deesser",
    "de-esser",
    "vocal rider",
    "nectar",
    "little alterboy",
    "antares",
    "graillon",
    "crispy tuner",
];

const FL_PROJECT_SUBDIRS: &[&str] = &["audio", "recorded", "samples", "rendered", "sliced audio"];

const DEFAULT_EXCLUDED_SUBFOLDERS: &[&str] = &[
    "drums",
    "drumkits",
    "drum kits",
    "kits",
    "samples",
    "sample packs",
    "packs",
    "one shots",
    "oneshots",
    "loops",
    "presets",
    "soundfonts",
    "vsts",
    "plugins",
    "backup",
    "backups",
    "trash",
    "autosave",
    "exports",
    "renders",
    "bounces",
    "stems",
];

/// High-level organizer destination bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectBucket {
    Beats,
    Recordings,
}

impl ProjectBucket {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Beats => "Beats",
            Self::Recordings => "Recordings",
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Beats => Self::Recordings,
            Self::Recordings => Self::Beats,
        }
    }
}

/// Detailed 3-stage recording detection classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingClass {
    /// Confirmed vocal/instrument recording (Stage 2 provenance or Stage 3 score >= 7).
    ConfirmedRecording,
    /// Pure beat / instrumental (no vocal recordings found).
    BeatOnly,
    /// Only consolidated/rendered beat stems found (treated as Beat).
    BouncedStemOnly,
    /// Borderline evidence (score 4..=6); unchecked by default for user confirmation.
    NeedsReview,
}

impl RecordingClass {
    pub const fn label(self) -> &'static str {
        match self {
            Self::ConfirmedRecording => "Recording",
            Self::BeatOnly => "Beat",
            Self::BouncedStemOnly => "Beat (Bounced)",
            Self::NeedsReview => "Needs Review",
        }
    }

    pub const fn default_bucket(self) -> ProjectBucket {
        match self {
            Self::ConfirmedRecording | Self::NeedsReview => ProjectBucket::Recordings,
            Self::BeatOnly | Self::BouncedStemOnly => ProjectBucket::Beats,
        }
    }
}

/// Whether the organized unit is a standalone `.flp` file or an atomic FL 21+ project folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnitKind {
    SingleFile,
    ProjectFolder,
}

/// Which year to use when filling `{year}` in the folder pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YearSource {
    /// Keep existing 4-digit year folder if already inside one; otherwise modified date.
    #[default]
    ExistingFolderOrModified,
    /// Filesystem last-modified timestamp.
    Modified,
    /// Filesystem creation timestamp (falling back to modified).
    Created,
    /// Earliest of FLP header creation date (`ev=237`), created date, and modified date.
    FlpOrEarliest,
}

impl YearSource {
    pub const ALL: [Self; 4] =
        [Self::ExistingFolderOrModified, Self::Modified, Self::Created, Self::FlpOrEarliest];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ExistingFolderOrModified => "Keep existing year",
            Self::Modified => "Modified date",
            Self::Created => "Created date",
            Self::FlpOrEarliest => "Earliest date",
        }
    }
}

/// How confidently we inferred the user's folder convention from existing subfolders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConventionConfidence {
    /// Both beats & recordings layouts were directly observed in the root folder.
    High,
    /// One bucket (or year-only) was observed and the complementary pattern was mirrored.
    Mirrored,
    /// Root folder was flat/unstructured; starter templates are suggested.
    FlatStarter,
}

/// Inferred (and user-editable) folder layout convention.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderConvention {
    pub beats_pattern: String,
    pub recordings_pattern: String,
    pub confidence: ConventionConfidence,
    pub summary: String,
    pub observed_patterns: Vec<(String, usize)>,
}

impl FolderConvention {
    pub fn starter_templates() -> [(&'static str, &'static str, &'static str); 3] {
        [
            ("Year / Type / FLPs", "{year}/beats/flps", "{year}/recordings/flps"),
            ("Year / FLPs", "{year}/flps", "{year}/recordings/flps"),
            ("Type / Year", "Beats/{year}", "Recordings/{year}"),
        ]
    }

    pub fn pattern_for(&self, bucket: ProjectBucket) -> &str {
        match bucket {
            ProjectBucket::Beats => &self.beats_pattern,
            ProjectBucket::Recordings => &self.recordings_pattern,
        }
    }
}

/// Render a pattern like `"{year}/recordings/flps"` into a safe relative `PathBuf`.
/// Rejects path traversal (`..`) and root prefixes so destinations can never escape `root`.
pub fn render_pattern(pattern: &str, year: u16) -> PathBuf {
    let replaced =
        pattern.replace("{year}", &year.to_string()).replace("{YEAR}", &year.to_string());
    let mut rel = PathBuf::new();
    for raw_seg in replaced.split(['/', '\\']) {
        let trimmed = raw_seg.trim();
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            continue;
        }
        let cleaned = safe_component(trimmed);
        if !cleaned.is_empty() {
            rel.push(cleaned);
        }
    }
    rel
}

/// Organizer scan & planning options.
#[derive(Debug, Clone)]
pub struct OrganizeOptions {
    /// Destination library root (analyzed to infer convention AND receives organized projects).
    pub root_dir: PathBuf,
    /// Optional separate inbox folder to sort INTO `root_dir`. If `None`, organizes `root_dir` itself.
    pub inbox_dir: Option<PathBuf>,
    /// Subfolders skipped completely during scanning, convention inference, and moves (e.g. `Drums`).
    pub excluded_dirs: Vec<PathBuf>,
    pub skip_backups: bool,
    pub preserve_project_folders: bool,
    pub move_companion_demos: bool,
    pub year_source: YearSource,
    pub search_dirs: Vec<PathBuf>,
    pub auto_discover_fl: bool,
    pub extra_recording_keywords: Vec<String>,
}

/// Lists immediate non-hidden subfolders of `root`, flagging common non-project folders
/// (like `Drums`, `Kits`, `Samples`, `Backups`) as excluded by default.
pub fn list_root_subfolders(root: &Path) -> Vec<(PathBuf, String, bool)> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let low = name.to_ascii_lowercase();
        let default_excluded = DEFAULT_EXCLUDED_SUBFOLDERS.iter().any(|k| low == *k);
        out.push((clean_abs_path(&p), name, default_excluded));
    }
    out.sort_by_key(|(_, name, _)| name.to_lowercase());
    out
}

/// Analyzed `.flp` project record produced by background analysis.
#[derive(Debug, Clone)]
pub struct AnalyzedProject {
    pub flp_path: PathBuf,
    pub unit_path: PathBuf,
    pub unit_kind: UnitKind,
    pub display_name: String,
    pub companion_demos: Vec<PathBuf>,
    pub existing_year_folder: Option<u16>,
    pub modified_year: u16,
    pub created_year: Option<u16>,
    pub flp_created_year: Option<u16>,
    pub classification: RecordingClass,
    pub score: i32,
    pub evidence: Vec<String>,
    pub bpm: f64,
    pub parse_warning: Option<String>,
}

impl AnalyzedProject {
    pub fn resolve_year(&self, source: YearSource) -> u16 {
        match source {
            YearSource::ExistingFolderOrModified => {
                self.existing_year_folder.unwrap_or(self.modified_year)
            }
            YearSource::Modified => self.modified_year,
            YearSource::Created => {
                self.created_year.or(self.flp_created_year).unwrap_or(self.modified_year)
            }
            YearSource::FlpOrEarliest => {
                let mut best = self.modified_year;
                if let Some(y) = self.created_year {
                    best = best.min(y);
                }
                if let Some(y) = self.flp_created_year {
                    best = best.min(y);
                }
                best
            }
        }
    }
}

/// Full output of the read-only analysis phase.
#[derive(Debug, Clone)]
pub struct AnalyzeResult {
    pub root_dir: PathBuf,
    pub inbox_dir: Option<PathBuf>,
    pub convention: FolderConvention,
    pub projects: Vec<AnalyzedProject>,
    pub skipped_backups: usize,
    pub cancelled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanStatus {
    Ready,
    AlreadyInPlace,
    Conflict(String),
}

/// One proposed move/copy row in the Preview Diff table.
#[derive(Debug, Clone)]
pub struct PlannedMove {
    pub project_idx: usize,
    pub source_unit: PathBuf,
    pub destination_unit: PathBuf,
    pub unit_kind: UnitKind,
    pub companion_moves: Vec<(PathBuf, PathBuf)>,
    pub bucket: ProjectBucket,
    pub year: u16,
    pub status: PlanStatus,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyMode {
    #[default]
    Move,
    Copy,
}

/// One completed filesystem action recorded in the persistent Undo Journal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalEntry {
    pub source: PathBuf,
    pub destination: PathBuf,
    pub unit_kind: UnitKind,
    pub companion_moves: Vec<(PathBuf, PathBuf)>,
}

/// Persistent crash-safe Undo Journal stored as JSON in `<app_data>/history/`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrganizeJournal {
    pub version: u32,
    pub id: String,
    pub created_at_secs: u64,
    pub root_dir: PathBuf,
    pub mode: ApplyMode,
    pub entries: Vec<JournalEntry>,
    pub created_dirs: Vec<PathBuf>,
    pub backup_zip: Option<PathBuf>,
    pub undone: bool,
}

#[derive(Debug, Clone)]
pub struct ApplyResult {
    pub journal_path: PathBuf,
    pub journal: OrganizeJournal,
    pub succeeded: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct UndoResult {
    pub restored: usize,
    pub pruned_dirs: usize,
    pub errors: Vec<String>,
}

#[derive(Debug)]
pub enum AnalyzeEvent {
    Discovering,
    Progress { done: usize, total: usize, current: String },
    Finished(Box<AnalyzeResult>),
}

/// Cancellable background analysis worker.
pub struct AnalyzeJob {
    pub events: Receiver<AnalyzeEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl AnalyzeJob {
    pub fn start(options: OrganizeOptions, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_flag = Arc::clone(&cancel);
        let worker = std::thread::Builder::new().name("flp-organizer-analyze".to_owned()).spawn(
            move || {
                let result = analyze_library(&options, &cancel_flag, &tx, &wake);
                let _ = tx.send(AnalyzeEvent::Finished(Box::new(result)));
                wake();
            },
        )?;
        Ok(Self { events: rx, cancel, worker: Some(worker) })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn join(&mut self) {
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

/// Minimal RIFF WAV header inspection (reads first chunk headers only, zero audio decoding).
#[derive(Debug, Clone, Copy, Default)]
struct WavMeta {
    audio_format: u16,
    channels: u16,
    duration_ms: Option<u64>,
    has_loop_chunk: bool,
}

fn inspect_wav_header(path: &Path) -> Option<WavMeta> {
    let mut file = File::open(path).ok()?;
    let mut buf = [0u8; 65_536];
    let n = file.read(&mut buf).ok()?;
    if n < 12 || &buf[0..4] != b"RIFF" || &buf[8..12] != b"WAVE" {
        return None;
    }
    let mut meta = WavMeta::default();
    let mut byte_rate: u32 = 0;
    let mut data_size: Option<u32> = None;
    let mut off = 12usize;
    while off + 8 <= n {
        let chunk_id = &buf[off..off + 4];
        let chunk_len = u32::from_le_bytes(buf[off + 4..off + 8].try_into().ok()?) as usize;
        let payload_start = off + 8;
        if chunk_id == b"fmt " && payload_start + 16 <= n {
            meta.audio_format = u16::from_le_bytes([buf[payload_start], buf[payload_start + 1]]);
            meta.channels = u16::from_le_bytes([buf[payload_start + 2], buf[payload_start + 3]]);
            byte_rate =
                u32::from_le_bytes(buf[payload_start + 8..payload_start + 12].try_into().ok()?);
        } else if chunk_id == b"data" {
            data_size = Some(chunk_len as u32);
        } else if chunk_id == b"acid" || chunk_id == b"smpl" {
            meta.has_loop_chunk = true;
        }
        let step = 8usize.saturating_add(chunk_len).saturating_add(chunk_len & 1);
        if step == 0 || off.checked_add(step).is_none() {
            break;
        }
        off += step;
    }
    if let Some(ds) = data_size
        && byte_rate > 0
    {
        meta.duration_ms = Some(u64::from(ds) * 1000 / u64::from(byte_rate));
    }
    Some(meta)
}

fn parse_four_digit_year(segment: &str) -> Option<u16> {
    let trimmed = segment.trim();
    if trimmed.len() == 4
        && trimmed.bytes().all(|b| b.is_ascii_digit())
        && let Ok(y) = trimmed.parse::<u16>()
        && (2000..=2099).contains(&y)
    {
        return Some(y);
    }
    None
}

fn is_recording_folder_name(seg: &str, extra_keywords: &[String]) -> bool {
    let low = seg.trim().to_ascii_lowercase();
    RECORDING_FOLDER_TOKENS.iter().any(|k| low == *k)
        || extra_keywords
            .iter()
            .any(|k| !k.trim().is_empty() && low == k.trim().to_ascii_lowercase())
}

fn is_beat_folder_name(seg: &str) -> bool {
    let low = seg.trim().to_ascii_lowercase();
    BEAT_FOLDER_TOKENS.iter().any(|k| low == *k)
}

fn is_generic_bucket_dir(name: &str, extra_keywords: &[String]) -> bool {
    let low = name.trim().to_ascii_lowercase();
    parse_four_digit_year(&low).is_some()
        || is_recording_folder_name(&low, extra_keywords)
        || is_beat_folder_name(&low)
        || matches!(low.as_str(), "flps" | "flp" | "projects" | "project" | "audio" | "files")
}

/// Detect whether an `.flp` lives inside a dedicated FL 21+ project folder bundle.
fn detect_unit(
    flp_path: &Path,
    scan_root: &Path,
    project: &FlpProject,
    preserve_folders: bool,
    extra_keywords: &[String],
) -> (PathBuf, UnitKind) {
    if !preserve_folders {
        return (flp_path.to_path_buf(), UnitKind::SingleFile);
    }
    let Some(parent) = flp_path.parent() else {
        return (flp_path.to_path_buf(), UnitKind::SingleFile);
    };
    if same_path(parent, scan_root) {
        return (flp_path.to_path_buf(), UnitKind::SingleFile);
    }
    let parent_name = parent.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if is_generic_bucket_dir(parent_name, extra_keywords) {
        return (flp_path.to_path_buf(), UnitKind::SingleFile);
    }

    // Check if ev=202 DataPath points directly to this parent folder or a child of it.
    let data_path_matches = !project.data_path.trim().is_empty() && {
        let dp = Path::new(project.data_path.trim());
        same_path(dp, parent) || dp.parent().is_some_and(|p| same_path(p, parent))
    };

    // Or check if parent contains FL project subfolders (`Audio/`, `Recorded/`, `Samples/`).
    let has_fl_subdir = fs::read_dir(parent).ok().is_some_and(|entries| {
        entries.flatten().any(|e| {
            e.path().is_dir()
                && e.file_name()
                    .to_str()
                    .is_some_and(|n| FL_PROJECT_SUBDIRS.iter().any(|s| n.eq_ignore_ascii_case(s)))
        })
    });

    // Make sure parent doesn't hold multiple unrelated .flp projects (only 1 project or matching stem).
    let flp_stem = flp_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let single_song_dir = fs::read_dir(parent).ok().is_some_and(|entries| {
        let flps: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("flp"))
                    && !is_backup_flp(p)
            })
            .collect();
        flps.len() <= 1 || parent_name.eq_ignore_ascii_case(flp_stem)
    });

    if (data_path_matches || has_fl_subdir) && single_song_dir {
        (parent.to_path_buf(), UnitKind::ProjectFolder)
    } else {
        (flp_path.to_path_buf(), UnitKind::SingleFile)
    }
}

fn find_companion_demos(flp_path: &Path) -> Vec<PathBuf> {
    let Some(parent) = flp_path.parent() else {
        return Vec::new();
    };
    let Some(stem) = flp_path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(p_stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !p_stem.eq_ignore_ascii_case(stem) {
            continue;
        }
        if p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
            AUDIO_EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed))
        }) {
            out.push(p);
        }
    }
    out.sort();
    out
}

/// Infer the user's folder layout convention from existing `.flp` project paths under `root`.
pub fn infer_hierarchy(
    root: &Path,
    unit_paths: &[PathBuf],
    extra_recording_keywords: &[String],
) -> FolderConvention {
    #[derive(Clone, PartialEq, Eq, Hash)]
    enum PatternKind {
        Recording,
        Beat,
        Neutral,
    }

    let mut rec_votes: HashMap<String, usize> = HashMap::new();
    let mut beat_votes: HashMap<String, usize> = HashMap::new();
    let mut neutral_votes: HashMap<String, usize> = HashMap::new();
    let mut all_counts: HashMap<String, usize> = HashMap::new();

    for unit in unit_paths {
        let Some(parent) = unit.parent() else {
            continue;
        };
        let Ok(rel) = parent.strip_prefix(root) else {
            continue;
        };
        let segs: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(os) => os.to_str().map(str::to_owned),
                _ => None,
            })
            .collect();
        if segs.is_empty() {
            continue;
        }
        if segs.iter().any(|s| {
            let l = s.to_ascii_lowercase();
            matches!(l.as_str(), "backup" | "backups" | "trash" | "autosave")
        }) {
            continue;
        }

        let mut kind = PatternKind::Neutral;
        let mut tokenized = Vec::with_capacity(segs.len());
        for seg in &segs {
            if parse_four_digit_year(seg).is_some() {
                tokenized.push("{year}".to_owned());
            } else {
                if is_recording_folder_name(seg, extra_recording_keywords) {
                    kind = PatternKind::Recording;
                } else if is_beat_folder_name(seg) && kind != PatternKind::Recording {
                    kind = PatternKind::Beat;
                }
                tokenized.push(seg.clone());
            }
        }
        let pat = tokenized.join("/");
        *all_counts.entry(pat.clone()).or_insert(0) += 1;
        match kind {
            PatternKind::Recording => *rec_votes.entry(pat).or_insert(0) += 1,
            PatternKind::Beat => *beat_votes.entry(pat).or_insert(0) += 1,
            PatternKind::Neutral => {
                if tokenized.iter().any(|t| t == "{year}") {
                    *neutral_votes.entry(pat).or_insert(0) += 1;
                }
            }
        }
    }

    let best_of = |map: &HashMap<String, usize>| -> Option<String> {
        map.iter().max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0))).map(|(k, _)| k.clone())
    };

    let best_rec = best_of(&rec_votes);
    let best_beat = best_of(&beat_votes);
    let best_neutral = best_of(&neutral_votes);

    let mut observed: Vec<(String, usize)> = all_counts.into_iter().collect();
    observed.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    observed.truncate(6);

    match (best_beat, best_rec, best_neutral) {
        (Some(beats), Some(recs), _) => FolderConvention {
            summary: "Matched".to_owned(),
            beats_pattern: beats,
            recordings_pattern: recs,
            confidence: ConventionConfidence::High,
            observed_patterns: observed,
        },
        (None, Some(recs), Some(neutral)) => FolderConvention {
            summary: "Matched".to_owned(),
            beats_pattern: neutral,
            recordings_pattern: recs,
            confidence: ConventionConfidence::High,
            observed_patterns: observed,
        },
        (None, Some(recs), None) => {
            let mirrored_beats = replace_bucket_segment(&recs, "beats", extra_recording_keywords);
            FolderConvention {
                summary: "Mirrored".to_owned(),
                beats_pattern: mirrored_beats,
                recordings_pattern: recs,
                confidence: ConventionConfidence::Mirrored,
                observed_patterns: observed,
            }
        }
        (Some(beats), None, _) => {
            let mirrored_recs =
                replace_bucket_segment(&beats, "recordings", extra_recording_keywords);
            FolderConvention {
                summary: "Mirrored".to_owned(),
                beats_pattern: beats,
                recordings_pattern: mirrored_recs,
                confidence: ConventionConfidence::Mirrored,
                observed_patterns: observed,
            }
        }
        (None, None, Some(neutral)) => {
            let recs = insert_recordings_into_neutral(&neutral);
            FolderConvention {
                summary: "Mirrored".to_owned(),
                beats_pattern: neutral,
                recordings_pattern: recs,
                confidence: ConventionConfidence::Mirrored,
                observed_patterns: observed,
            }
        }
        (None, None, None) => FolderConvention {
            beats_pattern: "{year}/beats/flps".to_owned(),
            recordings_pattern: "{year}/recordings/flps".to_owned(),
            confidence: ConventionConfidence::FlatStarter,
            summary: "Suggested".to_owned(),
            observed_patterns: observed,
        },
    }
}

fn replace_bucket_segment(pattern: &str, replacement: &str, extra_rec: &[String]) -> String {
    let mut replaced = false;
    let segs: Vec<String> = pattern
        .split('/')
        .map(|seg| {
            if !replaced && (is_recording_folder_name(seg, extra_rec) || is_beat_folder_name(seg)) {
                replaced = true;
                match_case(seg, replacement)
            } else {
                seg.to_owned()
            }
        })
        .collect();
    if replaced { segs.join("/") } else { format!("{pattern}/{replacement}") }
}

fn insert_recordings_into_neutral(neutral: &str) -> String {
    let segs: Vec<&str> = neutral.split('/').collect();
    if let Some(pos) = segs.iter().position(|s| *s == "{year}") {
        let mut out: Vec<String> = segs.iter().map(|s| (*s).to_owned()).collect();
        out.insert(pos + 1, "recordings".to_owned());
        out.join("/")
    } else {
        format!("{neutral}/recordings")
    }
}

fn match_case(template: &str, word: &str) -> String {
    if template.chars().all(|c| !c.is_alphabetic() || c.is_uppercase()) {
        word.to_ascii_uppercase()
    } else if template.chars().next().is_some_and(char::is_uppercase) {
        let mut chars = word.chars();
        match chars.next() {
            Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
            None => String::new(),
        }
    } else {
        word.to_owned()
    }
}

/// Checks for FL Studio live disk-recorder timestamp (`YYYY-MM-DD_HH-MM-SS` or `YYYY-MM-DD HH-MM-SS`).
fn has_fl_recording_timestamp(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() < 19 {
        return false;
    }
    for i in 0..=bytes.len() - 19 {
        let s = &bytes[i..i + 19];
        let is_date = s[0..4].iter().all(u8::is_ascii_digit)
            && s[4] == b'-'
            && s[5..7].iter().all(u8::is_ascii_digit)
            && s[7] == b'-'
            && s[8..10].iter().all(u8::is_ascii_digit)
            && matches!(s[10], b'_' | b' ' | b'-')
            && s[11..13].iter().all(u8::is_ascii_digit)
            && matches!(s[13], b'-' | b'_')
            && s[14..16].iter().all(u8::is_ascii_digit)
            && matches!(s[16], b'-' | b'_')
            && s[17..19].iter().all(u8::is_ascii_digit);
        if is_date {
            return true;
        }
    }
    false
}

/// Checks if a filename carries a pack-loop BPM tag like `140bpm` or `128_bpm`.
fn has_bpm_tag(lower_name: &str) -> bool {
    let bytes = lower_name.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i..].starts_with(b"bpm") {
            let mut j = i;
            while j > 0 && matches!(bytes[j - 1], b' ' | b'_' | b'-') {
                j -= 1;
            }
            let digits_end = j;
            while j > 0 && bytes[j - 1].is_ascii_digit() {
                j -= 1;
            }
            let len = digits_end - j;
            if (2..=3).contains(&len) {
                return true;
            }
        }
    }
    false
}

fn contains_token(haystack_lower: &str, tokens: &[&str], extra: &[String]) -> bool {
    let words: Vec<String> =
        super::words::split(haystack_lower).into_iter().map(|w| w.text.to_lowercase()).collect();
    if tokens.iter().any(|t| {
        if t.contains(' ') { haystack_lower.contains(t) } else { words.iter().any(|w| w == t) }
    }) {
        return true;
    }
    extra.iter().any(|k| {
        let low = k.trim().to_ascii_lowercase();
        !low.is_empty() && haystack_lower.contains(&low)
    })
}

/// 3-stage recording classifier for a single parsed project using corpus-wide sample counts.
pub fn classify_project_recordings(
    project: &FlpProject,
    resolver: &SampleResolver,
    search_dirs: &[PathBuf],
    corpus_sample_counts: &HashMap<String, usize>,
    extra_keywords: &[String],
) -> (RecordingClass, i32, Vec<String>) {
    let flp_dir = project.path.parent();
    let flp_mtime = fs::metadata(&project.path).ok().and_then(|m| m.modified().ok());
    let data_path_lower = project.data_path.replace('/', "\\").to_ascii_lowercase();
    let search_roots_lower: Vec<String> = search_dirs
        .iter()
        .map(|d| d.to_string_lossy().replace('/', "\\").to_ascii_lowercase())
        .collect();

    let has_vocal_fx = project.fx_plugins.iter().any(|fx| {
        let low = fx.to_ascii_lowercase();
        VOCAL_FX_PLUGINS.iter().any(|k| low.contains(k))
    });

    let mut saw_bounced_stem = false;
    let mut best_score: i32 = 0;
    let mut best_evidence: Vec<String> = Vec::new();
    let mut confirmed_evidence: Vec<String> = Vec::new();

    // Count non-vetoed AudioClip channels to detect multi-take vocal clusters.
    let mut audio_clip_candidates = 0usize;
    for ch in &project.channels {
        if ch.channel_type == Some(CHANNEL_TYPE_AUDIO_CLIP)
            && !ch.sample_path.is_empty()
            && (ch.playlist_count == 0 || ch.active_playlist_count > 0)
        {
            audio_clip_candidates += 1;
        }
    }

    for ch in &project.channels {
        if ch.sample_path.trim().is_empty() {
            continue;
        }
        // Skip channels that are neither AudioClip nor Sampler nor Unknown.
        if !matches!(ch.channel_type, Some(CHANNEL_TYPE_AUDIO_CLIP | CHANNEL_TYPE_SAMPLER) | None) {
            continue;
        }
        // Stage 1 veto: AudioClip explicitly placed on playlist ONLY as muted clips.
        if ch.channel_type == Some(CHANNEL_TYPE_AUDIO_CLIP)
            && ch.playlist_count > 0
            && ch.active_playlist_count == 0
        {
            continue;
        }

        let raw_norm = ch.sample_path.replace('/', "\\");
        let raw_lower = raw_norm.to_ascii_lowercase();
        let resolved = resolve_project_sample(project, &ch.sample_path, resolver);
        let eff_norm = resolved
            .as_ref()
            .map(|p| p.to_string_lossy().replace('/', "\\"))
            .unwrap_or_else(|| raw_norm.clone());
        let eff_lower = eff_norm.to_ascii_lowercase();
        let fname = eff_norm.rsplit('\\').next().unwrap_or(&eff_norm);
        let fname_lower = fname.to_ascii_lowercase();
        let folder_for_cat = eff_norm.replace('\\', "/");

        // Stage 2 definitive FL provenance check FIRST for explicit `\Audio\Recorded\` paths
        // (even if user's FL User Data folder overlaps a search dir or file is currently offline!).
        let in_fl_recorded = raw_lower.contains(r"\audio\recorded\")
            || eff_lower.contains(r"\audio\recorded\")
            || raw_lower.contains(r"\recorded\")
            || eff_lower.contains(r"\recorded\");
        let is_fl_insert_rec = has_fl_recording_timestamp(fname)
            && (ch.channel_type == Some(CHANNEL_TYPE_AUDIO_CLIP)
                || fname_lower.contains("insert")
                || fname_lower.contains("rec"));
        if in_fl_recorded || is_fl_insert_rec {
            confirmed_evidence.push(if in_fl_recorded {
                format!("FL Recorded folder: {fname}")
            } else {
                format!("FL live disk recording timestamp: {fname}")
            });
            continue;
        }

        // Stage 1 hard vetoes: rendered / consolidated / sliced stems -> BouncedStemOnly (Beat!)
        if raw_lower.contains(r"\audio\rendered\")
            || raw_lower.contains(r"\audio\consolidated\")
            || raw_lower.contains(r"\audio\sliced audio\")
            || eff_lower.contains(r"\audio\rendered\")
            || eff_lower.contains(r"\audio\consolidated\")
            || eff_lower.contains(r"\audio\sliced audio\")
            || fname_lower.contains("_consolidated")
            || fname_lower.contains("_freeze")
            || fname_lower.contains("consolidated")
        {
            saw_bounced_stem = true;
            continue;
        }

        // Stage 1 hard veto: FL factory packs or user sample/drum library roots
        if raw_lower.contains(r"\patches\packs\")
            || eff_lower.contains(r"\patches\packs\")
            || search_roots_lower.iter().any(|root| !root.is_empty() && eff_lower.starts_with(root))
        {
            continue;
        }

        // Stage 1 hard veto: Drum / FX category or commercial pack loop markers
        if let Some(kind) = categorizer::suggest_kind(fname, &folder_for_cat)
            && matches!(
                kind,
                CategoryKind::Kicks
                    | CategoryKind::Snares
                    | CategoryKind::Claps
                    | CategoryKind::HiHats
                    | CategoryKind::Percussion
                    | CategoryKind::Bass808
                    | CategoryKind::Fx
            )
        {
            continue;
        }
        if has_bpm_tag(&fname_lower) || LOOP_PACK_MARKERS.iter().any(|m| fname_lower.contains(m)) {
            continue;
        }

        // Inspect WAV header / probe duration if file exists on disk.
        let wav_meta = resolved.as_deref().and_then(inspect_wav_header);
        let duration_ms = wav_meta
            .and_then(|w| w.duration_ms)
            .or_else(|| resolved.as_deref().and_then(|p| audio_file::probe(p).ok()?.duration_ms));

        if let Some(ms) = duration_ms
            && ms < 3_500
        {
            // Short one-shots / chops are never full recordings.
            continue;
        }
        if wav_meta.is_some_and(|w| w.has_loop_chunk) {
            continue;
        }

        // Stage 3 multi-signal scoring (primarily AudioClips, or long non-drum samples >= 5s)
        let is_audio_clip = ch.channel_type == Some(CHANNEL_TYPE_AUDIO_CLIP);
        if !is_audio_clip && duration_ms.unwrap_or(0) < 5_000 {
            continue;
        }

        let mut score: i32 = 0;
        let mut ev: Vec<String> = Vec::new();

        // Project-local check
        let is_project_local = resolved.as_deref().is_some_and(|p| {
            flp_dir.is_some_and(|d| p.starts_with(d))
                || (!data_path_lower.is_empty() && eff_lower.starts_with(&data_path_lower))
        });
        if is_project_local {
            score += 3;
            ev.push(format!("Project-local audio: {fname}"));
        }

        // Corpus uniqueness
        let corpus_key = fname_lower.clone();
        let song_count = corpus_sample_counts.get(&corpus_key).copied().unwrap_or(1);
        if song_count == 1 {
            score += 3;
            ev.push("Unique to this project".to_owned());
        } else if song_count >= 2 {
            score -= 4;
            ev.push(format!("Shared across {song_count} projects (likely reusable loop/tag)"));
        }

        // Mono & >= 5s
        if wav_meta.is_some_and(|w| w.channels == 1) && duration_ms.unwrap_or(0) >= 5_000 {
            score += 3;
            ev.push("Mono audio ≥ 5s".to_owned());
        }

        // 32-bit IEEE float WAV (FL Studio's native recording format)
        if wav_meta.is_some_and(|w| w.audio_format == 3) {
            score += 2;
            ev.push("32-bit float WAV (FL recording format)".to_owned());
        }

        // Multi-take cluster
        if is_audio_clip && audio_clip_candidates >= 2 {
            score += 3;
            ev.push(format!("{audio_clip_candidates} active audio clips in arrangement"));
        }

        // Non-bar-quantized duration (live takes rarely end on an exact bar boundary)
        if let Some(ms) = duration_ms
            && ms >= 5_000
        {
            let bar_ms =
                (60_000.0 / project.bpm().max(40.0)) * f64::from(project.beats_per_bar.max(1));
            let bars = ms as f64 / bar_ms;
            let nearest = bars.round();
            if (bars - nearest).abs() > 0.08 {
                score += 2;
                ev.push("Unquantized live-take length".to_owned());
            }
        }

        // Vocal / recording keywords in filename, channel name, or track names
        let name_hay = format!("{} {}", fname_lower, ch.name.to_ascii_lowercase());
        if contains_token(&name_hay, VOCAL_NAME_TOKENS, extra_keywords) {
            score += 2;
            ev.push(format!("Vocal/recording name: {}", ch.display_name()));
        }

        // Audio mtime near project edit window (within 7 days)
        if let (Some(flp_t), Some(aud_t)) =
            (flp_mtime, resolved.as_deref().and_then(|p| fs::metadata(p).ok()?.modified().ok()))
        {
            let diff = flp_t
                .duration_since(aud_t)
                .or_else(|e| Ok::<_, std::time::SystemTimeError>(e.duration()))
                .map_or(u64::MAX, |d| d.as_secs());
            if diff <= 7 * 86_400 {
                score += 2;
                ev.push("Recorded in same session window".to_owned());
            }
        }

        // Vocal FX plugin tie-breaker
        if has_vocal_fx {
            score += 1;
            ev.push("Vocal tuning/FX plugin on mixer".to_owned());
        }

        if score > best_score {
            best_score = score;
            best_evidence = ev;
        }
    }

    if !confirmed_evidence.is_empty() {
        return (RecordingClass::ConfirmedRecording, 10, confirmed_evidence);
    }
    if best_score >= 7 {
        (RecordingClass::ConfirmedRecording, best_score, best_evidence)
    } else if best_score >= 4 {
        (RecordingClass::NeedsReview, best_score, best_evidence)
    } else if saw_bounced_stem {
        (
            RecordingClass::BouncedStemOnly,
            best_score,
            vec!["Only rendered/consolidated beat stems found".to_owned()],
        )
    } else {
        (
            RecordingClass::BeatOnly,
            best_score,
            vec!["No vocal/audio recordings detected".to_owned()],
        )
    }
}

/// Perform full read-only library analysis: discover `.flp` files, infer existing hierarchy,
/// detect recordings with corpus-wide uniqueness, and collect timestamps.
pub fn analyze_library(
    options: &OrganizeOptions,
    cancel: &AtomicBool,
    tx: &Sender<AnalyzeEvent>,
    wake: &dyn Fn(),
) -> AnalyzeResult {
    let _ = tx.send(AnalyzeEvent::Discovering);
    wake();

    let root = clean_abs_path(&options.root_dir);
    let scan_target =
        options.inbox_dir.as_deref().map(clean_abs_path).unwrap_or_else(|| root.clone());
    let excluded: Vec<PathBuf> = options.excluded_dirs.iter().map(|p| clean_abs_path(p)).collect();
    let is_excluded = |path: &Path| -> bool {
        if excluded.is_empty() {
            return false;
        }
        let cleaned = clean_abs_path(path);
        excluded.iter().any(|ex| same_path(&cleaned, ex) || path_is_inside(&cleaned, ex))
    };

    // 1. Discover existing `.flp` files under `root` to infer the user's convention.
    let mut root_flps = Vec::new();
    let mut skipped_backups = 0usize;
    let root_walk =
        WalkDir::new(&root).into_iter().filter_entry(|e| e.depth() == 0 || !is_excluded(e.path()));
    for entry in root_walk.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return cancelled_result(root, options.inbox_dir.clone());
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let p = entry.path();
        if !p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("flp")) {
            continue;
        }
        if options.skip_backups && is_backup_flp(p) {
            if options.inbox_dir.is_none() {
                skipped_backups += 1;
            }
            continue;
        }
        root_flps.push(clean_abs_path(p));
    }

    // 2. Discover target `.flp` files to organize (either `root` itself or `inbox_dir`).
    let target_flps = if options.inbox_dir.is_some() {
        let mut inbox_flps = Vec::new();
        let inbox_walk = WalkDir::new(&scan_target)
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || !is_excluded(e.path()));
        for entry in inbox_walk.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return cancelled_result(root, options.inbox_dir.clone());
            }
            if !entry.file_type().is_file() {
                continue;
            }
            let p = entry.path();
            if !p
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("flp"))
            {
                continue;
            }
            if options.skip_backups && is_backup_flp(p) {
                skipped_backups += 1;
                continue;
            }
            inbox_flps.push(clean_abs_path(p));
        }
        inbox_flps
    } else {
        root_flps.clone()
    };

    let resolver = cached_sample_resolver(&options.search_dirs, options.auto_discover_fl);
    let total = target_flps.len();

    // 3. Parse every target `.flp` in parallel in Summary mode (which includes
    //    active_playlist_count, data_path, ev=237 creation timestamp, tempo_bpm, and fx_plugins
    //    without loading notes/clips or heavy VST wrapper state).
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(8)
        .min(total.max(1));
    let mut indexed_projects: Vec<(usize, FlpProject)> = if workers <= 1 || total <= 4 {
        let mut out = Vec::with_capacity(total);
        for (idx, flp_path) in target_flps.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                return cancelled_result(root, options.inbox_dir.clone());
            }
            let name = flp_path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
            if idx % 5 == 0 || idx + 1 == total {
                let _ = tx.send(AnalyzeEvent::Progress { done: idx + 1, total, current: name });
                wake();
            }
            out.push((idx, parse_flp_with_mode(flp_path, ParseMode::Summary)));
        }
        out
    } else {
        let next_idx = AtomicUsize::new(0);
        let done_count = AtomicUsize::new(0);
        let (prog_tx, prog_rx) = channel::<(usize, String)>();
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let target_flps = &target_flps;
                    let next_idx = &next_idx;
                    let done_count = &done_count;
                    let prog_tx = prog_tx.clone();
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
                            let flp_path = &target_flps[idx];
                            let project = parse_flp_with_mode(flp_path, ParseMode::Summary);
                            let done = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                            if done % 5 == 0 || done == 1 || done == total {
                                let name = flp_path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("")
                                    .to_owned();
                                let _ = prog_tx.send((done, name));
                            }
                            local.push((idx, project));
                        }
                        local
                    })
                })
                .collect();
            drop(prog_tx);
            while let Ok((done, current)) = prog_rx.recv() {
                let _ = tx.send(AnalyzeEvent::Progress { done, total, current });
                wake();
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
        return cancelled_result(root, options.inbox_dir.clone());
    }
    indexed_projects.sort_by_key(|(idx, _)| *idx);
    let parsed_projects: Vec<FlpProject> = indexed_projects.into_iter().map(|(_, p)| p).collect();
    let mut corpus_counts: HashMap<String, usize> = HashMap::new();
    for project in &parsed_projects {
        let mut seen_in_proj: HashSet<String> = HashSet::new();
        for ch in &project.channels {
            if !ch.sample_path.trim().is_empty() {
                let norm = ch.sample_path.replace('/', "\\");
                if let Some(fname) = norm.rsplit('\\').next().filter(|s| !s.is_empty())
                    && seen_in_proj.insert(fname.to_ascii_lowercase())
                {
                    *corpus_counts.entry(fname.to_ascii_lowercase()).or_insert(0) += 1;
                }
            }
        }
    }

    // 4. Detect atomic units for root FLPs (for accurate convention inference!) and target FLPs.
    let root_units: Vec<PathBuf> = if options.inbox_dir.is_none() {
        parsed_projects
            .iter()
            .map(|p| {
                detect_unit(
                    &p.path,
                    &root,
                    p,
                    options.preserve_project_folders,
                    &options.extra_recording_keywords,
                )
                .0
            })
            .collect()
    } else {
        let rtotal = root_flps.len();
        let rworkers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(8)
            .min(rtotal.max(1));
        if rworkers <= 1 || rtotal <= 4 {
            root_flps
                .iter()
                .map(|p| {
                    let stub = parse_flp_with_mode(p, ParseMode::Summary);
                    detect_unit(
                        p,
                        &root,
                        &stub,
                        options.preserve_project_folders,
                        &options.extra_recording_keywords,
                    )
                    .0
                })
                .collect()
        } else {
            let next_idx = AtomicUsize::new(0);
            let mut units: Vec<(usize, PathBuf)> = std::thread::scope(|s| {
                let handles: Vec<_> = (0..rworkers)
                    .map(|_| {
                        let root_flps = &root_flps;
                        let root = &root;
                        let next_idx = &next_idx;
                        s.spawn(move || {
                            let mut local = Vec::new();
                            loop {
                                if cancel.load(Ordering::Relaxed) {
                                    break;
                                }
                                let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                                if idx >= rtotal {
                                    break;
                                }
                                let p = &root_flps[idx];
                                let stub = parse_flp_with_mode(p, ParseMode::Summary);
                                let unit = detect_unit(
                                    p,
                                    root,
                                    &stub,
                                    options.preserve_project_folders,
                                    &options.extra_recording_keywords,
                                )
                                .0;
                                local.push((idx, unit));
                            }
                            local
                        })
                    })
                    .collect();
                let mut combined = Vec::with_capacity(rtotal);
                for h in handles {
                    if let Ok(mut part) = h.join() {
                        combined.append(&mut part);
                    }
                }
                combined
            });
            units.sort_by_key(|(idx, _)| *idx);
            units.into_iter().map(|(_, u)| u).collect()
        }
    };

    let convention = infer_hierarchy(&root, &root_units, &options.extra_recording_keywords);

    // 5. Classify each project and resolve dates + companion demos.
    let mut projects = Vec::with_capacity(parsed_projects.len());
    let mut seen_units: HashSet<String> = HashSet::new();
    let current_year = SimpleDate::today_utc().year as u16;

    for project in parsed_projects {
        let (unit_path, unit_kind) = detect_unit(
            &project.path,
            &scan_target,
            &project,
            options.preserve_project_folders,
            &options.extra_recording_keywords,
        );
        // Deduplicate if two `.flp` files live inside the same atomic project folder.
        let unit_key = unit_path.to_string_lossy().to_lowercase();
        if !seen_units.insert(unit_key) {
            continue;
        }

        let (classification, score, evidence) = classify_project_recordings(
            &project,
            &resolver,
            &options.search_dirs,
            &corpus_counts,
            &options.extra_recording_keywords,
        );

        let meta = fs::metadata(&project.path).ok();
        let modified_year = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(SimpleDate::from_system_time)
            .map_or(current_year, |d| d.year as u16);
        let created_year = meta
            .as_ref()
            .and_then(|m| m.created().ok())
            .and_then(SimpleDate::from_system_time)
            .map(|d| d.year as u16);

        let existing_year_folder = unit_path.parent().and_then(|p| {
            let rel = p.strip_prefix(&root).ok().or_else(|| p.strip_prefix(&scan_target).ok())?;
            rel.components().find_map(|c| match c {
                Component::Normal(os) => os.to_str().and_then(parse_four_digit_year),
                _ => None,
            })
        });

        let companion_demos = if options.move_companion_demos && unit_kind == UnitKind::SingleFile {
            find_companion_demos(&project.path)
        } else {
            Vec::new()
        };

        let display_name =
            unit_path.file_name().and_then(|n| n.to_str()).unwrap_or("unknown").to_owned();

        projects.push(AnalyzedProject {
            flp_path: project.path.clone(),
            unit_path,
            unit_kind,
            display_name,
            companion_demos,
            existing_year_folder,
            modified_year,
            created_year,
            flp_created_year: project.created_year,
            classification,
            score,
            evidence,
            bpm: project.bpm(),
            parse_warning: project.parse_error,
        });
    }

    projects.sort_by_key(|a| a.display_name.to_lowercase());

    AnalyzeResult {
        root_dir: root,
        inbox_dir: options.inbox_dir.clone(),
        convention,
        projects,
        skipped_backups,
        cancelled: false,
    }
}

fn cancelled_result(root_dir: PathBuf, inbox_dir: Option<PathBuf>) -> AnalyzeResult {
    AnalyzeResult {
        root_dir,
        inbox_dir,
        convention: FolderConvention {
            beats_pattern: "{year}/beats/flps".to_owned(),
            recordings_pattern: "{year}/recordings/flps".to_owned(),
            confidence: ConventionConfidence::FlatStarter,
            summary: "Cancelled".to_owned(),
            observed_patterns: Vec::new(),
        },
        projects: Vec::new(),
        skipped_backups: 0,
        cancelled: true,
    }
}

/// Build the preview diff plan from analyzed projects, convention, and per-row overrides.
pub fn build_move_plan(
    root: &Path,
    projects: &[AnalyzedProject],
    convention: &FolderConvention,
    year_source: YearSource,
    bucket_overrides: &HashMap<usize, ProjectBucket>,
    year_overrides: &HashMap<usize, u16>,
    enabled_overrides: &HashMap<usize, bool>,
) -> Vec<PlannedMove> {
    let mut moves = Vec::with_capacity(projects.len());
    let mut claimed_destinations: HashMap<String, usize> = HashMap::new();

    for (idx, proj) in projects.iter().enumerate() {
        let bucket = bucket_overrides
            .get(&idx)
            .copied()
            .unwrap_or_else(|| proj.classification.default_bucket());
        let year =
            year_overrides.get(&idx).copied().unwrap_or_else(|| proj.resolve_year(year_source));

        let rel_dir = render_pattern(convention.pattern_for(bucket), year);
        let target_dir = root.join(rel_dir);
        let unit_name = proj.unit_path.file_name().unwrap_or_default();
        let destination_unit = target_dir.join(unit_name);

        let companion_moves: Vec<(PathBuf, PathBuf)> = proj
            .companion_demos
            .iter()
            .filter_map(|src| {
                let fname = src.file_name()?;
                Some((src.clone(), target_dir.join(fname)))
            })
            .collect();

        let status = if same_path(&proj.unit_path, &destination_unit) {
            PlanStatus::AlreadyInPlace
        } else if destination_unit.exists() {
            PlanStatus::Conflict(
                "A file or folder with this name already exists at the destination".to_owned(),
            )
        } else {
            let key = destination_unit.to_string_lossy().to_lowercase();
            if let Some(&other) = claimed_destinations.get(&key) {
                PlanStatus::Conflict(format!(
                    "Name collides with another planned project ({})",
                    projects[other].display_name
                ))
            } else {
                claimed_destinations.insert(key, idx);
                PlanStatus::Ready
            }
        };

        let default_enabled = matches!(status, PlanStatus::Ready)
            && (proj.classification != RecordingClass::NeedsReview
                || bucket_overrides.contains_key(&idx));
        let enabled = match status {
            PlanStatus::Ready => enabled_overrides.get(&idx).copied().unwrap_or(default_enabled),
            PlanStatus::AlreadyInPlace | PlanStatus::Conflict(_) => false,
        };

        moves.push(PlannedMove {
            project_idx: idx,
            source_unit: proj.unit_path.clone(),
            destination_unit,
            unit_kind: proj.unit_kind,
            companion_moves,
            bucket,
            year,
            status,
            enabled,
        });
    }

    moves
}

/// Execute all enabled `Ready` planned moves safely, optionally writing a `.flp` ZIP backup
/// first, and persisting a crash-safe Undo Journal in `history_dir`.
pub fn execute_plan(
    root: &Path,
    projects: &[AnalyzedProject],
    plan: &[PlannedMove],
    mode: ApplyMode,
    history_dir: &Path,
    backup_dir: Option<&Path>,
) -> io::Result<ApplyResult> {
    let active: Vec<&PlannedMove> =
        plan.iter().filter(|m| m.enabled && m.status == PlanStatus::Ready).collect();

    let ts = now_secs();
    let batch_id = format!("flp-organize-{ts}-{}", std::process::id());
    fs::create_dir_all(history_dir)?;
    let journal_path = history_dir.join(format!("{batch_id}.json"));

    let mut errors = Vec::new();
    let mut skipped = 0usize;

    // Optional pre-move ZIP backup of every affected `.flp` file (super fast, `.flp` files are small!).
    let backup_zip = if let Some(bdir) = backup_dir
        && !active.is_empty()
    {
        let flp_files: Vec<PathBuf> = active
            .iter()
            .filter_map(|m| projects.get(m.project_idx).map(|p| p.flp_path.clone()))
            .collect();
        match write_flp_backup_zip(root, &flp_files, bdir, ts) {
            Ok(zip_path) => Some(zip_path),
            Err(err) => {
                return Err(io::Error::other(format!(
                    "Pre-move .flp backup failed (no files were moved): {err}"
                )));
            }
        }
    } else {
        None
    };

    let mut journal = OrganizeJournal {
        version: 1,
        id: batch_id,
        created_at_secs: ts,
        root_dir: root.to_path_buf(),
        mode,
        entries: Vec::new(),
        created_dirs: Vec::new(),
        backup_zip,
        undone: false,
    };

    let mut created_set: HashSet<String> = HashSet::new();

    for item in active {
        if !item.source_unit.exists() {
            skipped += 1;
            errors.push(format!("Skipped missing source: {}", item.source_unit.display()));
            continue;
        }
        if item.destination_unit.exists() {
            skipped += 1;
            errors.push(format!(
                "Skipped existing destination (never overwritten): {}",
                item.destination_unit.display()
            ));
            continue;
        }
        if let Some(parent) = item.destination_unit.parent()
            && let Err(err) =
                create_dir_tracking(parent, &mut journal.created_dirs, &mut created_set)
        {
            errors.push(format!("Could not create {}: {err}", parent.display()));
            continue;
        }

        let transfer_res = match (mode, item.unit_kind) {
            (ApplyMode::Move, UnitKind::SingleFile) => {
                move_file_safe(&item.source_unit, &item.destination_unit)
            }
            (ApplyMode::Move, UnitKind::ProjectFolder) => {
                move_dir_safe(&item.source_unit, &item.destination_unit)
            }
            (ApplyMode::Copy, UnitKind::SingleFile) => {
                fs::copy(&item.source_unit, &item.destination_unit).map(drop)
            }
            (ApplyMode::Copy, UnitKind::ProjectFolder) => {
                copy_dir_recursive(&item.source_unit, &item.destination_unit)
            }
        };

        if let Err(err) = transfer_res {
            errors.push(format!(
                "Failed to {} {}: {err}",
                if mode == ApplyMode::Move { "move" } else { "copy" },
                item.source_unit.display()
            ));
            continue;
        }

        // Companion demo files (best-effort, never overwriting!)
        let mut done_companions = Vec::new();
        for (c_src, c_dst) in &item.companion_moves {
            if !c_src.exists() || c_dst.exists() {
                continue;
            }
            let c_res = match mode {
                ApplyMode::Move => move_file_safe(c_src, c_dst),
                ApplyMode::Copy => fs::copy(c_src, c_dst).map(drop),
            };
            if c_res.is_ok() {
                done_companions.push((c_src.clone(), c_dst.clone()));
            }
        }

        journal.entries.push(JournalEntry {
            source: item.source_unit.clone(),
            destination: item.destination_unit.clone(),
            unit_kind: item.unit_kind,
            companion_moves: done_companions,
        });
    }

    let succeeded = journal.entries.len();
    if succeeded > 0 {
        let json = serde_json::to_vec_pretty(&journal)
            .map_err(|e| io::Error::other(format!("journal serialization error: {e}")))?;
        write_atomic(&journal_path, &json)?;
    }

    Ok(ApplyResult { journal_path, journal, succeeded, skipped, errors })
}

/// Undo a previously executed organize batch from its JSON journal file.
pub fn undo_batch(journal_path: &Path) -> io::Result<UndoResult> {
    let raw = fs::read_to_string(journal_path)?;
    let mut journal: OrganizeJournal = serde_json::from_str(&raw)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("invalid journal: {e}")))?;
    if journal.undone {
        return Ok(UndoResult {
            restored: 0,
            pruned_dirs: 0,
            errors: vec!["This batch was already undone.".to_owned()],
        });
    }

    let mut restored = 0usize;
    let mut errors = Vec::new();

    for entry in journal.entries.iter().rev() {
        for (c_src, c_dst) in entry.companion_moves.iter().rev() {
            if c_dst.exists() {
                match journal.mode {
                    ApplyMode::Move => {
                        if !c_src.exists() {
                            if let Some(p) = c_src.parent() {
                                let _ = fs::create_dir_all(p);
                            }
                            let _ = move_file_safe(c_dst, c_src);
                        }
                    }
                    ApplyMode::Copy => {
                        let _ = fs::remove_file(c_dst);
                    }
                }
            }
        }

        if !entry.destination.exists() {
            errors.push(format!("Missing moved item to restore: {}", entry.destination.display()));
            continue;
        }
        match journal.mode {
            ApplyMode::Move => {
                if entry.source.exists() {
                    errors.push(format!(
                        "Original location is now occupied (skipped): {}",
                        entry.source.display()
                    ));
                    continue;
                }
                if let Some(parent) = entry.source.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let res = match entry.unit_kind {
                    UnitKind::SingleFile => move_file_safe(&entry.destination, &entry.source),
                    UnitKind::ProjectFolder => move_dir_safe(&entry.destination, &entry.source),
                };
                match res {
                    Ok(()) => restored += 1,
                    Err(err) => {
                        errors.push(format!("Could not restore {}: {err}", entry.source.display()))
                    }
                }
            }
            ApplyMode::Copy => {
                let res = match entry.unit_kind {
                    UnitKind::SingleFile => fs::remove_file(&entry.destination),
                    UnitKind::ProjectFolder => {
                        // Only delete copied project folders if original still exists safely!
                        if entry.source.exists() {
                            fs::remove_dir_all(&entry.destination)
                        } else {
                            Err(io::Error::other(
                                "original source no longer exists; keeping copy for safety",
                            ))
                        }
                    }
                };
                match res {
                    Ok(()) => restored += 1,
                    Err(err) => errors.push(format!(
                        "Could not remove copy {}: {err}",
                        entry.destination.display()
                    )),
                }
            }
        }
    }

    // Prune ONLY empty directories created by this batch, deepest first (never `remove_dir_all`!).
    let mut dirs = journal.created_dirs.clone();
    dirs.sort_by_key(|a| std::cmp::Reverse(a.components().count()));
    let mut pruned_dirs = 0usize;
    for d in dirs {
        if fs::remove_dir(&d).is_ok() {
            pruned_dirs += 1;
        }
    }

    if errors.is_empty() || restored > 0 {
        journal.undone = true;
        if let Ok(json) = serde_json::to_vec_pretty(&journal) {
            let _ = write_atomic(journal_path, &json);
        }
    }

    Ok(UndoResult { restored, pruned_dirs, errors })
}

/// List saved organize batches from `history_dir`, newest first.
pub fn list_batches(history_dir: &Path) -> Vec<(PathBuf, OrganizeJournal)> {
    let Ok(entries) = fs::read_dir(history_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path)
            && let Ok(journal) = serde_json::from_str::<OrganizeJournal>(&raw)
        {
            out.push((path, journal));
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.1.created_at_secs));
    out
}

fn create_dir_tracking(
    dir: &Path,
    created: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
) -> io::Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    // Collect every missing ancestor in top-down order before creating.
    let mut missing = Vec::new();
    let mut cur = dir;
    while !cur.exists() {
        missing.push(cur.to_path_buf());
        let Some(p) = cur.parent() else {
            break;
        };
        cur = p;
    }
    missing.reverse();
    for m in missing {
        fs::create_dir(&m)?;
        let key = m.to_string_lossy().to_lowercase();
        if seen.insert(key) {
            created.push(m);
        }
    }
    Ok(())
}

fn move_file_safe(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device(&err) => {
            let src_len = fs::metadata(src)?.len();
            let copied = fs::copy(src, dst)?;
            if copied != src_len {
                let _ = fs::remove_file(dst);
                return Err(io::Error::other("cross-drive copy size mismatch"));
            }
            fs::remove_file(src)
        }
        Err(err) => Err(err),
    }
}

fn move_dir_safe(src: &Path, dst: &Path) -> io::Result<()> {
    match fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(err) if is_cross_device(&err) => {
            copy_dir_recursive(src, dst)?;
            // Verify every file exists with matching size before removing original folder.
            for entry in WalkDir::new(src).into_iter().flatten() {
                if entry.file_type().is_file()
                    && let Ok(rel) = entry.path().strip_prefix(src)
                {
                    let dst_file = dst.join(rel);
                    let src_len = entry.metadata().map_or(0, |m| m.len());
                    let dst_len = fs::metadata(&dst_file).map_or(u64::MAX, |m| m.len());
                    if src_len != dst_len {
                        return Err(io::Error::other("cross-drive folder verification failed"));
                    }
                }
            }
            fs::remove_dir_all(src)
        }
        Err(err) => Err(err),
    }
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in WalkDir::new(src).min_depth(1) {
        let entry = entry.map_err(io::Error::other)?;
        let rel = entry.path().strip_prefix(src).map_err(io::Error::other)?;
        let target = dst.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&target)?;
        } else if entry.file_type().is_file() {
            if let Some(p) = target.parent() {
                fs::create_dir_all(p)?;
            }
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn is_cross_device(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::CrossesDevices || err.raw_os_error() == Some(17)
}

fn write_flp_backup_zip(
    root: &Path,
    flp_files: &[PathBuf],
    backup_dir: &Path,
    ts: u64,
) -> io::Result<PathBuf> {
    fs::create_dir_all(backup_dir)?;
    let date = SimpleDate::today_utc();
    let zip_name = format!("flp-organizer-backup-{date}-{ts}.zip");
    let final_path = backup_dir.join(&zip_name);
    let temp_path = backup_dir.join(format!("~{zip_name}.{}.tmp", std::process::id()));

    let write_res = (|| -> io::Result<()> {
        let file = File::create(&temp_path)?;
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut used_names = HashSet::new();

        for (i, flp) in flp_files.iter().enumerate() {
            if !flp.is_file() {
                continue;
            }
            let rel = flp
                .strip_prefix(root)
                .map(|r| r.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| {
                    flp.file_name().and_then(|n| n.to_str()).unwrap_or("project.flp").to_owned()
                });
            let mut archive_name = rel;
            if !used_names.insert(archive_name.to_lowercase()) {
                archive_name = format!("{i}_{archive_name}");
            }
            zip.start_file(archive_name, opts).map_err(io::Error::other)?;
            let mut src = File::open(flp)?;
            let mut buf = Vec::new();
            src.read_to_end(&mut buf)?;
            zip.write_all(&buf)?;
        }
        zip.finish().map_err(io::Error::other)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&temp_path);
        return Err(err);
    }
    fs::rename(&temp_path, &final_path)?;
    Ok(final_path)
}

fn clean_abs_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map(|cwd| cwd.join(path)).unwrap_or_else(|_| path.to_path_buf())
    };
    if let Ok(canon) = fs::canonicalize(&abs) {
        let s = canon.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
        return canon;
    }
    abs
}

fn same_path(a: &Path, b: &Path) -> bool {
    let na = clean_abs_path(a).to_string_lossy().replace('/', "\\").to_lowercase();
    let nb = clean_abs_path(b).to_string_lossy().replace('/', "\\").to_lowercase();
    na.trim_end_matches('\\') == nb.trim_end_matches('\\')
}

fn path_is_inside(path: &Path, dir: &Path) -> bool {
    let np = clean_abs_path(path).to_string_lossy().replace('/', "\\").to_lowercase();
    let mut nd = clean_abs_path(dir).to_string_lossy().replace('/', "\\").to_lowercase();
    if !nd.ends_with('\\') {
        nd.push('\\');
    }
    np.starts_with(&nd)
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::flp_parser::CHANNEL_TYPE_GENERATOR;

    fn encode_varint(mut n: usize) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let b = (n & 0x7F) as u8;
            n >>= 7;
            if n > 0 {
                out.push(b | 0x80);
            } else {
                out.push(b);
                break;
            }
        }
        out
    }

    fn ev_utf16(ev_id: u8, text: &str) -> Vec<u8> {
        let mut payload = Vec::new();
        for u in text.encode_utf16() {
            payload.extend_from_slice(&u.to_le_bytes());
        }
        payload.extend_from_slice(&0u16.to_le_bytes());
        let mut out = vec![ev_id];
        out.extend(encode_varint(payload.len()));
        out.extend(payload);
        out
    }

    fn make_flp(channels: &[(u8, &str, &str)], data_path: Option<&str>) -> Vec<u8> {
        let mut body = Vec::new();
        body.extend([172, 1]);
        if let Some(dp) = data_path {
            body.extend(ev_utf16(202, dp));
        }
        for (idx, (ch_type, name, sample)) in channels.iter().enumerate() {
            body.push(64);
            body.extend_from_slice(&(idx as u16).to_le_bytes());
            body.extend([21, *ch_type]);
            body.extend(ev_utf16(203, name));
            if !sample.is_empty() {
                body.extend(ev_utf16(196, sample));
            }
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"FLhd");
        out.extend_from_slice(&6u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(channels.len() as u16).to_le_bytes());
        out.extend_from_slice(&96u16.to_le_bytes());
        out.extend_from_slice(b"FLdt");
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend(body);
        out
    }

    fn write_wav(path: &Path, channels: u16, audio_format: u16, duration_secs: f32) {
        let sample_rate: u32 = 8_000;
        let bits_per_sample: u16 = if audio_format == 3 { 32 } else { 16 };
        let block_align = channels * (bits_per_sample / 8);
        let byte_rate = sample_rate * u32::from(block_align);
        let data_bytes = (byte_rate as f32 * duration_secs) as u32;
        let riff_size = 36 + data_bytes;

        let mut buf = Vec::with_capacity(44 + data_bytes as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_size.to_le_bytes());
        buf.extend_from_slice(b"WAVE");
        buf.extend_from_slice(b"fmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&audio_format.to_le_bytes());
        buf.extend_from_slice(&channels.to_le_bytes());
        buf.extend_from_slice(&sample_rate.to_le_bytes());
        buf.extend_from_slice(&byte_rate.to_le_bytes());
        buf.extend_from_slice(&block_align.to_le_bytes());
        buf.extend_from_slice(&bits_per_sample.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_bytes.to_le_bytes());
        buf.resize(44 + data_bytes as usize, 0);
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(path, buf).unwrap();
    }

    #[test]
    fn infers_user_year_and_recordings_hierarchy_and_mirrors_missing_bucket() {
        let root = PathBuf::from(r"Z:\FLProjects");
        let units = vec![
            root.join("2024").join("recordings").join("flps").join("song1.flp"),
            root.join("2025").join("recordings").join("flps").join("song2.flp"),
            root.join("2024").join("beats").join("flps").join("beat1.flp"),
            root.join("2025").join("beats").join("flps").join("beat2.flp"),
            root.join("unsorted.flp"),
        ];
        let conv = infer_hierarchy(&root, &units, &[]);
        assert_eq!(conv.confidence, ConventionConfidence::High);
        assert_eq!(conv.recordings_pattern, "{year}/recordings/flps");
        assert_eq!(conv.beats_pattern, "{year}/beats/flps");

        // Single-bucket layout (year/recordings/flps + year/flps)
        let units2 = vec![
            root.join("2025").join("recordings").join("flps").join("vox.flp"),
            root.join("2025").join("flps").join("beat.flp"),
        ];
        let conv2 = infer_hierarchy(&root, &units2, &[]);
        assert_eq!(conv2.confidence, ConventionConfidence::High);
        assert_eq!(conv2.recordings_pattern, "{year}/recordings/flps");
        assert_eq!(conv2.beats_pattern, "{year}/flps");

        // Only recordings observed -> mirrors Beats
        let units3 = vec![root.join("2025").join("recordings").join("flps").join("vox.flp")];
        let conv3 = infer_hierarchy(&root, &units3, &[]);
        assert_eq!(conv3.confidence, ConventionConfidence::Mirrored);
        assert_eq!(conv3.recordings_pattern, "{year}/recordings/flps");
        assert_eq!(conv3.beats_pattern, "{year}/beats/flps");

        // Flat folder -> starter template
        let conv4 = infer_hierarchy(&root, &[root.join("loose.flp")], &[]);
        assert_eq!(conv4.confidence, ConventionConfidence::FlatStarter);
    }

    #[test]
    fn recording_detector_distinguishes_vocals_from_bounced_stems_and_loops() {
        let dir = tempfile::tempdir().unwrap();
        let resolver = SampleResolver::new(&[], false);

        // 1. Offline FL \Audio\Recorded\ -> ConfirmedRecording
        let rec_flp = dir.path().join("offline_vocal.flp");
        fs::write(
            &rec_flp,
            make_flp(
                &[(
                    CHANNEL_TYPE_AUDIO_CLIP,
                    "Lead Vox",
                    r"C:\Users\Me\Documents\Image-Line\FL Studio\Audio\Recorded\Track_Insert 1_2025-05-01_14-20-11.wav",
                )],
                None,
            ),
        )
        .unwrap();
        let p_rec = parse_flp_with_mode(&rec_flp, ParseMode::Full);
        let (cls, _, _) = classify_project_recordings(&p_rec, &resolver, &[], &HashMap::new(), &[]);
        assert_eq!(cls, RecordingClass::ConfirmedRecording);

        // 2. Consolidated beat stem -> BouncedStemOnly (routes to Beats!)
        let bounce_flp = dir.path().join("consolidated_beat.flp");
        fs::write(
            &bounce_flp,
            make_flp(
                &[(
                    CHANNEL_TYPE_AUDIO_CLIP,
                    "Melody_consolidated",
                    r"C:\Users\Me\Documents\Image-Line\FL Studio\Audio\Rendered\Melody_consolidated.wav",
                )],
                None,
            ),
        )
        .unwrap();
        let p_bounce = parse_flp_with_mode(&bounce_flp, ParseMode::Full);
        let (cls_b, _, _) =
            classify_project_recordings(&p_bounce, &resolver, &[], &HashMap::new(), &[]);
        assert_eq!(cls_b, RecordingClass::BouncedStemOnly);
        assert_eq!(cls_b.default_bucket(), ProjectBucket::Beats);

        // 3. Stage 3 mono 32-bit float project-local vocal take >= 5s -> ConfirmedRecording
        let song_dir = dir.path().join("MySong");
        let vocal_wav = song_dir.join("Verse_Take1.wav");
        write_wav(&vocal_wav, 1, 3, 6.3);
        let stage3_flp = song_dir.join("MySong.flp");
        fs::write(
            &stage3_flp,
            make_flp(
                &[(CHANNEL_TYPE_AUDIO_CLIP, "Verse Main", &vocal_wav.display().to_string())],
                None,
            ),
        )
        .unwrap();
        let p_s3 = parse_flp_with_mode(&stage3_flp, ParseMode::Full);
        let mut corpus = HashMap::new();
        corpus.insert("verse_take1.wav".to_owned(), 1);
        let (cls_s3, score, _) = classify_project_recordings(&p_s3, &resolver, &[], &corpus, &[]);
        assert_eq!(cls_s3, RecordingClass::ConfirmedRecording, "score={score}");

        // 4. Recurring producer loop with 140bpm tag -> BeatOnly
        let loop_wav = dir.path().join("Cymatics_Guitar_140bpm_Loop.wav");
        write_wav(&loop_wav, 2, 1, 8.0);
        let beat_flp = dir.path().join("beat_with_loop.flp");
        fs::write(
            &beat_flp,
            make_flp(
                &[
                    (CHANNEL_TYPE_GENERATOR, "Serum", ""),
                    (CHANNEL_TYPE_AUDIO_CLIP, "Guitar Loop", &loop_wav.display().to_string()),
                ],
                None,
            ),
        )
        .unwrap();
        let p_beat = parse_flp_with_mode(&beat_flp, ParseMode::Full);
        let (cls_beat, _, _) =
            classify_project_recordings(&p_beat, &resolver, &[], &HashMap::new(), &[]);
        assert_eq!(cls_beat, RecordingClass::BeatOnly);
    }

    #[test]
    fn executes_moves_preserves_fl21_folders_never_overwrites_and_undoes_cleanly() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("FLProjects");
        let history = temp.path().join("history");
        let backups = temp.path().join("backups");

        let year = SimpleDate::today_utc().year as u16;
        // Existing user structure: <year>/beats/flps & <year>/recordings/flps
        fs::create_dir_all(root.join(format!("{year}/beats/flps"))).unwrap();
        fs::create_dir_all(root.join(format!("{year}/recordings/flps"))).unwrap();
        fs::write(
            root.join(format!("{year}/beats/flps/existing_beat.flp")),
            make_flp(&[(CHANNEL_TYPE_GENERATOR, "FL Keys", "")], None),
        )
        .unwrap();
        fs::write(
            root.join(format!("{year}/recordings/flps/existing_song.flp")),
            make_flp(&[(CHANNEL_TYPE_AUDIO_CLIP, "Vox", r"C:\Audio\Recorded\vox_take.wav")], None),
        )
        .unwrap();

        // Older year folder preserved untouched under ExistingFolderOrModified!
        fs::create_dir_all(root.join("2023/beats/flps")).unwrap();
        let kept_2023 = root.join("2023/beats/flps/classic_2023.flp");
        fs::write(&kept_2023, make_flp(&[(CHANNEL_TYPE_GENERATOR, "Classic", "")], None)).unwrap();

        // Unsorted loose beat at root + matching MP3 demo
        let loose_beat = root.join("NewBeat.flp");
        let loose_demo = root.join("NewBeat.mp3");
        fs::write(&loose_beat, make_flp(&[(CHANNEL_TYPE_GENERATOR, "Piano", "")], None)).unwrap();
        fs::write(&loose_demo, b"ID3-DEMO").unwrap();

        // Unsorted FL 21+ project folder containing a vocal recording
        let fl21_dir = root.join("VocalSession");
        fs::create_dir_all(fl21_dir.join("Recorded")).unwrap();
        let fl21_wav = fl21_dir.join("Recorded").join("Hook.wav");
        write_wav(&fl21_wav, 1, 3, 6.0);
        fs::write(
            fl21_dir.join("VocalSession.flp"),
            make_flp(
                &[(CHANNEL_TYPE_AUDIO_CLIP, "Hook", &fl21_wav.display().to_string())],
                Some(&fl21_dir.display().to_string()),
            ),
        )
        .unwrap();

        // Duplicate name collision test: a loose file with the same name as `existing_beat.flp`
        let colliding = root.join("existing_beat.flp");
        fs::write(&colliding, make_flp(&[(CHANNEL_TYPE_GENERATOR, "Collision", "")], None))
            .unwrap();

        // Excluded subfolder (`Drums/`) containing an `.flp` must never be touched!
        let drums_dir = root.join("Drums");
        fs::create_dir_all(&drums_dir).unwrap();
        let drums_flp = drums_dir.join("DrumTemplate.flp");
        fs::write(&drums_flp, make_flp(&[(CHANNEL_TYPE_GENERATOR, "Drums", "")], None)).unwrap();

        let opts = OrganizeOptions {
            root_dir: root.clone(),
            inbox_dir: None,
            excluded_dirs: vec![drums_dir.clone()],
            skip_backups: true,
            preserve_project_folders: true,
            move_companion_demos: true,
            year_source: YearSource::Modified,
            search_dirs: Vec::new(),
            auto_discover_fl: false,
            extra_recording_keywords: Vec::new(),
        };
        let (tx, _rx) = channel();
        let res = analyze_library(&opts, &AtomicBool::new(false), &tx, &|| ());
        assert!(
            !res.projects.iter().any(|p| same_path(&p.flp_path, &drums_flp)),
            "excluded Drums subfolder must be skipped completely"
        );
        assert_eq!(res.convention.beats_pattern, "{year}/beats/flps");
        assert_eq!(res.convention.recordings_pattern, "{year}/recordings/flps");

        let plan = build_move_plan(
            &root,
            &res.projects,
            &res.convention,
            YearSource::ExistingFolderOrModified,
            &HashMap::new(),
            &HashMap::new(),
            &HashMap::new(),
        );

        // Older 2023 beat stays in place instead of being yanked into current year!
        let row_2023 = plan.iter().find(|m| same_path(&m.source_unit, &kept_2023)).unwrap();
        assert_eq!(row_2023.status, PlanStatus::AlreadyInPlace);
        assert_eq!(row_2023.year, 2023);

        // Collision row must be flagged Conflict and disabled!
        let coll_row = plan.iter().find(|m| same_path(&m.source_unit, &colliding)).unwrap();
        assert!(matches!(coll_row.status, PlanStatus::Conflict(_)));
        assert!(!coll_row.enabled);

        // Execute plan with ZIP backup enabled!
        let applied =
            execute_plan(&root, &res.projects, &plan, ApplyMode::Move, &history, Some(&backups))
                .unwrap();
        assert_eq!(applied.succeeded, 2);
        assert!(applied.journal.backup_zip.as_ref().is_some_and(|p| p.is_file()));

        let expected_beat = root.join(format!("{year}/beats/flps/NewBeat.flp"));
        let expected_demo = root.join(format!("{year}/beats/flps/NewBeat.mp3"));
        let expected_fl21 = root.join(format!("{year}/recordings/flps/VocalSession"));
        assert!(expected_beat.is_file());
        assert!(expected_demo.is_file());
        assert!(expected_fl21.join("VocalSession.flp").is_file());
        assert!(
            expected_fl21.join("Recorded/Hook.wav").is_file(),
            "FL 21+ bundle preserved intact!"
        );
        assert!(!loose_beat.exists());
        assert!(!fl21_dir.exists());
        assert!(colliding.is_file(), "colliding file untouched");

        // 1-click Undo restores every moved file, demo, and project folder!
        let undone = undo_batch(&applied.journal_path).unwrap();
        assert_eq!(undone.restored, 2);
        assert!(undone.errors.is_empty(), "{:?}", undone.errors);
        assert!(loose_beat.is_file());
        assert!(loose_demo.is_file());
        assert!(fl21_dir.join("VocalSession.flp").is_file());
        assert!(fl21_dir.join("Recorded/Hook.wav").is_file());
        assert!(!expected_beat.exists());
        assert!(!expected_fl21.exists());
    }
}
