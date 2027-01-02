//! Multi-folder FL Studio `.flp` usage analyzer with date filtering, EDM/Trap
//! style classification, and cancellable background scanning on `std::thread`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::categorizer;
use super::flp_parser::{
    CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_SAMPLER, FlpProject, find_flp_files, parse_flp,
};
use super::flp_resolver::{Resolved, canonical_sample_key, cached_sample_resolver};
use crate::database::models::{Category, CategoryKind};

/// High-level drumkit style bucket (optional EDM vs. Trap split).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrumStyle {
    Trap,
    Edm,
}

impl DrumStyle {
    pub const ALL: [Self; 2] = [Self::Trap, Self::Edm];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trap => "Trap",
            Self::Edm => "EDM",
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Trap => Self::Edm,
            Self::Edm => Self::Trap,
        }
    }
}

impl fmt::Display for DrumStyle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Built-in kit/sample substrings that classify a sound as EDM rather than Trap.
pub const DEFAULT_EDM_KIT_KEYWORDS: &[&str] = &[
    "vengeance",
    "trance sensation",
    "essential clubsounds",
    "essential house",
    "uk garage",
    "ukg",
    "xylarion",
    "aethral",
    "techcore",
    "aets",
    "snail's house",
    "snails house",
    "snail house",
    "omfg",
    "all in rhyx",
    "rhyx",
    "lapix",
    "hitech ninja",
    "kshmr",
    "cymatics",
];

const EDM_PREFIX_CODES: &[&str] = &["vec", "veh", "vep", "ves", "ved", "vmh", "vts", "aets", "hns"];

const RECORDED_PATH_MARKERS: &[&str] =
    &[r"\audio\recorded\", r"\audio\rendered\", r"\audio\sliced audio\", r"\audio\consolidated\"];

/// Quick date-range presets for filtering `.flp` projects by modified date.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DatePreset {
    #[default]
    AllTime,
    Last30Days,
    Last90Days,
    Last6Months,
    LastYear,
    ThisYear,
    Custom,
}

impl DatePreset {
    pub const ALL: [Self; 7] = [
        Self::AllTime,
        Self::Last30Days,
        Self::Last90Days,
        Self::Last6Months,
        Self::LastYear,
        Self::ThisYear,
        Self::Custom,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AllTime => "All Time",
            Self::Last30Days => "Last 30 days",
            Self::Last90Days => "Last 90 days",
            Self::Last6Months => "Last 6 months",
            Self::LastYear => "Last year",
            Self::ThisYear => "This year",
            Self::Custom => "Custom range",
        }
    }

    pub fn bounds(
        self,
        custom_since: &str,
        custom_until: &str,
    ) -> Result<(Option<SimpleDate>, Option<SimpleDate>), String> {
        match self {
            Self::AllTime => Ok((None, None)),
            Self::Last30Days => Ok((Some(SimpleDate::days_ago(30)), None)),
            Self::Last90Days => Ok((Some(SimpleDate::days_ago(90)), None)),
            Self::Last6Months => Ok((Some(SimpleDate::days_ago(183)), None)),
            Self::LastYear => Ok((Some(SimpleDate::days_ago(365)), None)),
            Self::ThisYear => {
                let today = SimpleDate::today_utc();
                Ok((SimpleDate::new(today.year, 1, 1), None))
            }
            Self::Custom => {
                let since = if custom_since.trim().is_empty() {
                    None
                } else {
                    Some(SimpleDate::parse(custom_since)?)
                };
                let until = if custom_until.trim().is_empty() {
                    None
                } else {
                    Some(SimpleDate::parse_upper(custom_until)?)
                };
                if let (Some(s), Some(u)) = (since, until)
                    && s > u
                {
                    return Err("Start date must be on or before end date".to_owned());
                }
                Ok((since, until))
            }
        }
    }
}

/// Lightweight calendar date (`YYYY-MM-DD`) using proleptic Gregorian day math.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SimpleDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl SimpleDate {
    pub fn new(year: i32, month: u32, day: u32) -> Option<Self> {
        if !(1..=12).contains(&month) || !(1970..=9999).contains(&year) {
            return None;
        }
        let max_d = days_in_month(year, month);
        if day < 1 || day > max_d {
            return None;
        }
        Some(Self { year, month, day })
    }

    /// Parse `YYYY-MM-DD`, `YYYY-MM` (first of month), or `YYYY` (Jan 1).
    pub fn parse(s: &str) -> Result<Self, String> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err("Empty date".to_owned());
        }
        let parts: Vec<&str> = trimmed.split(['-', '/']).collect();
        match parts.as_slice() {
            [y_s] => {
                let y =
                    y_s.parse::<i32>().map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                Self::new(y, 1, 1).ok_or_else(|| format!("Out-of-range date '{trimmed}'"))
            }
            [y_s, m_s] => {
                let y =
                    y_s.parse::<i32>().map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                let m =
                    m_s.parse::<u32>().map_err(|_| format!("Invalid month in date '{trimmed}'"))?;
                Self::new(y, m, 1).ok_or_else(|| format!("Out-of-range date '{trimmed}'"))
            }
            [y_s, m_s, d_s] => {
                let y =
                    y_s.parse::<i32>().map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                let m =
                    m_s.parse::<u32>().map_err(|_| format!("Invalid month in date '{trimmed}'"))?;
                let d =
                    d_s.parse::<u32>().map_err(|_| format!("Invalid day in date '{trimmed}'"))?;
                Self::new(y, m, d).ok_or_else(|| format!("Invalid calendar date '{trimmed}'"))
            }
            _ => Err(format!("Expected YYYY-MM-DD, got '{trimmed}'")),
        }
    }

    /// Parse an upper-bound date (`YYYY` -> Dec 31, `YYYY-MM` -> last day of month).
    pub fn parse_upper(s: &str) -> Result<Self, String> {
        let trimmed = s.trim();
        let parts: Vec<&str> = trimmed.split(['-', '/']).collect();
        match parts.as_slice() {
            [y_s] => {
                let y =
                    y_s.parse::<i32>().map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                Self::new(y, 12, 31).ok_or_else(|| format!("Out-of-range date '{trimmed}'"))
            }
            [y_s, m_s] => {
                let y =
                    y_s.parse::<i32>().map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                let m =
                    m_s.parse::<u32>().map_err(|_| format!("Invalid month in date '{trimmed}'"))?;
                if !(1..=12).contains(&m) {
                    return Err(format!("Invalid month in date '{trimmed}'"));
                }
                let d = days_in_month(y, m);
                Self::new(y, m, d).ok_or_else(|| format!("Out-of-range date '{trimmed}'"))
            }
            _ => Self::parse(trimmed),
        }
    }

    /// Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
    pub fn from_days_since_epoch(z: i64) -> Self {
        let z = z + 719_468;
        let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
        let doe = (z - era * 146_097) as u64;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let y = (yoe as i64) + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = (y + i64::from(m <= 2)) as i32;
        Self { year, month: m as u32, day: d as u32 }
    }

    /// Howard Hinnant's days-from-civil algorithm (days since 1970-01-01).
    pub fn to_days_since_epoch(self) -> i64 {
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u64;
        let m = u64::from(self.month);
        let d = u64::from(self.day);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + (doe as i64) - 719_468
    }

    pub fn from_system_time(st: SystemTime) -> Option<Self> {
        let dur = st.duration_since(UNIX_EPOCH).ok()?;
        let days = (dur.as_secs() / 86_400) as i64;
        Some(Self::from_days_since_epoch(days))
    }

    pub fn today_utc() -> Self {
        Self::from_system_time(SystemTime::now()).unwrap_or(Self { year: 2026, month: 1, day: 1 })
    }

    pub fn days_ago(days: i64) -> Self {
        let today = Self::today_utc().to_days_since_epoch();
        Self::from_days_since_epoch(today - days.max(0))
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 30,
    }
}

impl fmt::Display for SimpleDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

fn flp_file_date(path: &Path) -> Option<SimpleDate> {
    let meta = std::fs::metadata(path).ok()?;
    let time = meta.modified().or_else(|_| meta.created()).ok()?;
    SimpleDate::from_system_time(time)
}

/// Pure-Rust token-level check for EDM sample pack prefix codes like `VEC4`, `VEH2`, `AETS2`, `HNS1`.
fn has_edm_prefix_code(filename: &str) -> bool {
    let tokens: Vec<String> =
        super::words::split(filename).into_iter().map(|w| w.text.to_ascii_lowercase()).collect();
    for (idx, tok) in tokens.iter().enumerate() {
        for &code in EDM_PREFIX_CODES {
            if tok == code
                && tokens.get(idx + 1).is_some_and(|next| {
                    !next.is_empty() && next.chars().all(|c| c.is_ascii_digit())
                })
            {
                return true;
            }
            if let Some(rest) = tok.strip_prefix(code)
                && !rest.is_empty()
                && rest.chars().all(|c| c.is_ascii_digit())
            {
                return true;
            }
        }
    }
    false
}

/// Classify whether a sample belongs to EDM or Trap based on kit path, prefix codes,
/// and user-configured extra EDM keywords.
pub fn classify_style(sample_path: &str, extra_edm_keywords: &[String]) -> DrumStyle {
    let lower = sample_path.replace('/', "\\").to_lowercase();
    if DEFAULT_EDM_KIT_KEYWORDS.iter().any(|kw| lower.contains(kw)) {
        return DrumStyle::Edm;
    }
    if extra_edm_keywords
        .iter()
        .map(|kw| kw.trim().to_lowercase())
        .any(|kw| !kw.is_empty() && lower.contains(&kw))
    {
        return DrumStyle::Edm;
    }
    let basename = lower.rsplit('\\').next().unwrap_or(&lower);
    if has_edm_prefix_code(basename) {
        return DrumStyle::Edm;
    }
    DrumStyle::Trap
}

fn is_recorded_or_rendered(path: &str) -> bool {
    let norm = path.replace('/', "\\").to_lowercase();
    if RECORDED_PATH_MARKERS.iter().any(|m| norm.contains(m)) {
        return true;
    }
    let basename = norm.rsplit('\\').next().unwrap_or(&norm);
    basename.ends_with("_record.wav")
        || basename.contains("_consolidated")
        || basename.trim_start().starts_with("untitled_")
}

fn has_allowed_extension(raw_path: &str, allowed_exts: &[String]) -> bool {
    let norm = raw_path.replace('/', "\\");
    let fname = norm.rsplit('\\').next().unwrap_or(&norm);
    let Some((_, ext)) = fname.rsplit_once('.') else {
        return false;
    };
    allowed_exts.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed.trim_start_matches('.')))
}

fn default_categories() -> Vec<Category> {
    CategoryKind::ALL
        .into_iter()
        .zip(1..)
        .map(|(kind, id)| Category { id, name: kind.default_name().to_owned(), kind: Some(kind) })
        .collect()
}

fn category_name_for(
    raw_path: &str,
    resolved: &Resolved,
    channel_name: &str,
    cats: &[Category],
) -> (String, bool) {
    let try_path = |path_str: &str| -> Option<(String, bool)> {
        let norm = path_str.replace('\\', "/");
        let (folder, fname) = norm.rsplit_once('/').unwrap_or(("", &norm));
        let id = categorizer::suggest(fname, folder, cats).or_else(|| {
            (!channel_name.trim().is_empty())
                .then(|| categorizer::suggest(channel_name, folder, cats))
                .flatten()
        })?;
        let cat = cats.iter().find(|c| c.id == id)?;
        let is_drum = !matches!(cat.kind, Some(CategoryKind::Loops | CategoryKind::Other));
        Some((cat.name.clone(), is_drum))
    };

    if let Resolved::Found(path) = resolved
        && let Some(hit) = try_path(&path.to_string_lossy())
    {
        return hit;
    }
    if let Some(hit) = try_path(raw_path) {
        return hit;
    }
    ("Other".to_owned(), false)
}

#[derive(Debug, Clone)]
pub struct AnalyzeOptions {
    pub search_dirs: Vec<PathBuf>,
    pub auto_discover_fl: bool,
    pub recursive: bool,
    pub include_backups: bool,
    pub only_used: bool,
    pub sampler_only: bool,
    pub extensions: Vec<String>,
    pub extra_edm_keywords: Vec<String>,
    pub date_since: Option<SimpleDate>,
    pub date_until: Option<SimpleDate>,
}

impl Default for AnalyzeOptions {
    fn default() -> Self {
        Self {
            search_dirs: Vec::new(),
            auto_discover_fl: true,
            recursive: true,
            include_backups: false,
            only_used: true,
            sampler_only: false,
            extensions: vec![
                "wav".to_owned(),
                "mp3".to_owned(),
                "flac".to_owned(),
                "ogg".to_owned(),
                "aiff".to_owned(),
                "aif".to_owned(),
            ],
            extra_edm_keywords: Vec::new(),
            date_since: None,
            date_until: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SampleStats {
    pub key: String,
    pub filename: String,
    pub style: DrumStyle,
    pub category: String,
    pub is_drum: bool,
    pub project_count: usize,
    pub total_hits: usize,
    pub resolved: Resolved,
    pub channel_types: Vec<String>,
    pub projects: Vec<String>,
    pub raw_paths: Vec<String>,
}

impl SampleStats {
    pub fn resolved_path(&self) -> Option<&Path> {
        self.resolved.path()
    }
}

#[derive(Debug, Clone)]
pub struct AnalysisResult {
    pub flp_dirs: Vec<PathBuf>,
    pub total_flps_found: usize,
    pub total_flps_before_date_filter: usize,
    pub skipped_by_date: usize,
    pub date_since: Option<SimpleDate>,
    pub date_until: Option<SimpleDate>,
    pub oldest_flp_date: Option<SimpleDate>,
    pub newest_flp_date: Option<SimpleDate>,
    pub parsed_flps: usize,
    pub failed_flps: Vec<(PathBuf, String)>,
    pub search_dirs: Vec<PathBuf>,
    pub indexed_audio_files: usize,
    pub samples: Vec<SampleStats>,
    pub cancelled: bool,
}

#[derive(Debug)]
pub enum ScanEvent {
    Discovering,
    Indexing { search_dirs: usize },
    Progress { done: usize, total: usize, current: String },
    Finished(Box<AnalysisResult>),
}

/// Running background `.flp` scan. Dropping it cancels the worker.
pub struct ScanJob {
    pub events: Receiver<ScanEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ScanJob {
    pub fn start(
        flp_dirs: Vec<PathBuf>,
        options: AnalyzeOptions,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);
        let worker =
            std::thread::Builder::new().name("flp-scanner".to_owned()).spawn(move || {
                let result = analyze_directories_with_progress(
                    &flp_dirs,
                    &options,
                    &cancel_worker,
                    Some((&sender, &wake)),
                );
                let _ = sender.send(ScanEvent::Finished(Box::new(result)));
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
            tracing::error!("the FLP scanner worker panicked");
        }
    }
}

impl Drop for ScanJob {
    fn drop(&mut self) {
        self.cancel();
    }
}

struct AccSample {
    key: String,
    filename: String,
    style: DrumStyle,
    category: String,
    is_drum: bool,
    resolved: Resolved,
    projects: BTreeSet<String>,
    raw_paths: BTreeSet<String>,
    channel_types: BTreeSet<String>,
    total_hits: usize,
}

/// Scan one or more `.flp` directories synchronously (useful for tests).
pub fn analyze_directories(
    flp_dirs: &[PathBuf],
    options: &AnalyzeOptions,
    cancel: &AtomicBool,
) -> AnalysisResult {
    analyze_directories_with_progress(flp_dirs, options, cancel, None)
}

fn analyze_directories_with_progress(
    flp_dirs: &[PathBuf],
    options: &AnalyzeOptions,
    cancel: &AtomicBool,
    progress: Option<(&Sender<ScanEvent>, &(dyn Fn() + Send))>,
) -> AnalysisResult {
    let emit = |event: ScanEvent| {
        if let Some((tx, wake)) = progress {
            let _ = tx.send(event);
            wake();
        }
    };

    emit(ScanEvent::Discovering);

    let normalized_dirs: Vec<PathBuf> = flp_dirs
        .iter()
        .map(|d| {
            std::fs::canonicalize(d)
                .map(|p| {
                    let s = p.to_string_lossy();
                    s.strip_prefix(r"\\?\").map(PathBuf::from).unwrap_or(p)
                })
                .unwrap_or_else(|_| d.clone())
        })
        .collect();

    let mut seen_flps: HashSet<String> = HashSet::new();
    let mut discovered_flps: Vec<PathBuf> = Vec::new();
    for dir in &normalized_dirs {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        for path in find_flp_files(dir, options.recursive, options.include_backups) {
            let norm = path.to_string_lossy().to_lowercase();
            if seen_flps.insert(norm) {
                discovered_flps.push(path);
            }
        }
    }

    let total_flps_before_date_filter = discovered_flps.len();
    let has_date_filter = options.date_since.is_some() || options.date_until.is_some();
    let mut oldest_flp_date: Option<SimpleDate> = None;
    let mut newest_flp_date: Option<SimpleDate> = None;
    let mut skipped_by_date = 0usize;
    let mut flp_files: Vec<PathBuf> = Vec::with_capacity(discovered_flps.len());

    for path in discovered_flps {
        let fdate = flp_file_date(&path);
        if let Some(d) = fdate {
            oldest_flp_date = Some(oldest_flp_date.map_or(d, |cur| cur.min(d)));
            newest_flp_date = Some(newest_flp_date.map_or(d, |cur| cur.max(d)));
        }
        if has_date_filter {
            let keep = match fdate {
                Some(d) => {
                    let ge_since = options.date_since.is_none_or(|s| d >= s);
                    let le_until = options.date_until.is_none_or(|u| d <= u);
                    ge_since && le_until
                }
                None => false,
            };
            if !keep {
                skipped_by_date += 1;
                continue;
            }
        }
        flp_files.push(path);
    }

    if cancel.load(Ordering::Relaxed) {
        return AnalysisResult {
            flp_dirs: normalized_dirs,
            total_flps_found: flp_files.len(),
            total_flps_before_date_filter,
            skipped_by_date,
            date_since: options.date_since,
            date_until: options.date_until,
            oldest_flp_date,
            newest_flp_date,
            parsed_flps: 0,
            failed_flps: Vec::new(),
            search_dirs: Vec::new(),
            indexed_audio_files: 0,
            samples: Vec::new(),
            cancelled: true,
        };
    }

    emit(ScanEvent::Indexing { search_dirs: options.search_dirs.len() });
    let resolver = cached_sample_resolver(&options.search_dirs, options.auto_discover_fl);
    let cats = default_categories();

    let total = flp_files.len();
    let workers = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8).min(total.max(1));
    let next_idx = AtomicUsize::new(0);
    let done_count = AtomicUsize::new(0);
    let last_emit = Mutex::new(Instant::now());
    let has_progress = progress.is_some();
    let mut ordered_results: Vec<(usize, FlpProject)> = if workers <= 1 || total <= 4 {
        let mut out = Vec::with_capacity(total);
        for (idx, path) in flp_files.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if idx == 0 || last_emit.lock().is_ok_and(|t| t.elapsed() >= Duration::from_millis(75)) {
                let current = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
                emit(ScanEvent::Progress { done: idx, total, current });
                if let Ok(mut t) = last_emit.lock() {
                    *t = Instant::now();
                }
            }
            out.push((idx, parse_flp(path)));
        }
        out
    } else {
        let (prog_tx, prog_rx) = channel::<(usize, String)>();
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    let flp_files = &flp_files;
                    let next_idx = &next_idx;
                    let done_count = &done_count;
                    let last_emit = &last_emit;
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
                            let path = &flp_files[idx];
                            let proj = parse_flp(path);
                            let done = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                            if has_progress
                                && (done == 1
                                    || done == total
                                    || last_emit.try_lock().is_ok_and(|mut t| {
                                        if t.elapsed() >= Duration::from_millis(75) {
                                            *t = Instant::now();
                                            true
                                        } else {
                                            false
                                        }
                                    }))
                            {
                                let current =
                                    path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_owned();
                                let _ = prog_tx.send((done, current));
                            }
                            local.push((idx, proj));
                        }
                        local
                    })
                })
                .collect();
            drop(prog_tx);
            while let Ok((done, current)) = prog_rx.recv() {
                emit(ScanEvent::Progress { done, total, current });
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
    let cancelled = cancel.load(Ordering::Relaxed);
    ordered_results.sort_by_key(|(idx, _)| *idx);
    let parsed_projects: Vec<FlpProject> = ordered_results.into_iter().map(|(_, p)| p).collect();

    let mut parsed_count = 0usize;
    let mut failed_flps: Vec<(PathBuf, String)> = Vec::new();
    let mut acc_map: HashMap<String, AccSample> = HashMap::new();

    for project in parsed_projects {
        if let Some(err) = project.parse_error {
            failed_flps.push((project.path, err));
            continue;
        }
        parsed_count += 1;
        let proj_label = project.name();

        for ch in &project.channels {
            if ch.sample_path.is_empty() {
                continue;
            }
            let allowed_type = match ch.channel_type {
                Some(CHANNEL_TYPE_SAMPLER) => true,
                Some(CHANNEL_TYPE_AUDIO_CLIP) => !options.sampler_only,
                _ => false,
            };
            if !allowed_type {
                continue;
            }
            if options.only_used && !ch.is_used() {
                continue;
            }
            if !has_allowed_extension(&ch.sample_path, &options.extensions) {
                continue;
            }
            if is_recorded_or_rendered(&ch.sample_path) {
                continue;
            }

            let resolved = resolver.resolve(&ch.sample_path);
            if let Resolved::Found(ref path) = resolved
                && is_recorded_or_rendered(&path.to_string_lossy())
            {
                continue;
            }

            let (category, is_drum) =
                category_name_for(&ch.sample_path, &resolved, &ch.name, &cats);
            if ch.channel_type == Some(CHANNEL_TYPE_AUDIO_CLIP) && !is_drum {
                continue;
            }

            let style = match &resolved {
                Resolved::Found(path)
                    if classify_style(&path.to_string_lossy(), &options.extra_edm_keywords)
                        == DrumStyle::Edm =>
                {
                    DrumStyle::Edm
                }
                _ => classify_style(&ch.sample_path, &options.extra_edm_keywords),
            };

            let key = canonical_sample_key(&ch.sample_path, &resolved);
            let entry = acc_map.entry(key.clone()).or_insert_with(|| {
                let filename = resolved
                    .path()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| {
                        let norm = ch.sample_path.replace('/', "\\");
                        norm.rsplit('\\').next().unwrap_or(&norm).to_owned()
                    });
                AccSample {
                    key,
                    filename,
                    style,
                    category: category.clone(),
                    is_drum,
                    resolved: resolved.clone(),
                    projects: BTreeSet::new(),
                    raw_paths: BTreeSet::new(),
                    channel_types: BTreeSet::new(),
                    total_hits: 0,
                }
            });

            if matches!(entry.resolved, Resolved::Missing) && !matches!(resolved, Resolved::Missing)
            {
                if let Resolved::Found(ref p) = resolved
                    && let Some(name) = p.file_name().and_then(|n| n.to_str())
                {
                    entry.filename = name.to_owned();
                }
                entry.resolved = resolved;
            }
            if !entry.is_drum && is_drum {
                entry.category = category;
                entry.is_drum = true;
            }
            if style == DrumStyle::Edm {
                entry.style = DrumStyle::Edm;
            }

            entry.projects.insert(proj_label.clone());
            entry.raw_paths.insert(ch.sample_path.clone());
            entry.channel_types.insert(ch.type_name().to_owned());
            entry.total_hits = entry.total_hits.saturating_add(ch.total_hits());
        }
    }

    let mut samples: Vec<SampleStats> = acc_map
        .into_values()
        .map(|acc| {
            let mut projects: Vec<String> = acc.projects.into_iter().collect();
            projects.sort_by_key(|p| p.to_lowercase());
            let project_count = projects.len();

            SampleStats {
                key: acc.key,
                filename: acc.filename,
                style: acc.style,
                category: acc.category,
                is_drum: acc.is_drum,
                project_count,
                total_hits: acc.total_hits,
                resolved: acc.resolved,
                channel_types: acc.channel_types.into_iter().collect(),
                projects,
                raw_paths: acc.raw_paths.into_iter().collect(),
            }
        })
        .collect();

    samples.sort_by(|a, b| {
        b.project_count
            .cmp(&a.project_count)
            .then_with(|| b.total_hits.cmp(&a.total_hits))
            .then_with(|| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()))
    });

    let indexed_audio_files = resolver.indexed_file_count();
    AnalysisResult {
        flp_dirs: normalized_dirs,
        total_flps_found: flp_files.len(),
        total_flps_before_date_filter,
        skipped_by_date,
        date_since: options.date_since,
        date_until: options.date_until,
        oldest_flp_date,
        newest_flp_date,
        parsed_flps: parsed_count,
        failed_flps,
        search_dirs: resolver.search_dirs.clone(),
        indexed_audio_files,
        samples,
        cancelled,
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{self, FileTimes};

    use super::*;
    use crate::core::flp_parser::build_synthetic_flp;

    #[test]
    fn simple_date_parsing_and_calendar_math() {
        let d = SimpleDate::parse("2024-02-29").unwrap();
        assert_eq!(d.to_string(), "2024-02-29");
        assert_eq!(SimpleDate::from_days_since_epoch(d.to_days_since_epoch()), d);
        assert!(SimpleDate::parse("2025-02-29").is_err());
        assert_eq!(
            SimpleDate::parse_upper("2026-02").unwrap(),
            SimpleDate::new(2026, 2, 28).unwrap()
        );
        assert_eq!(
            SimpleDate::parse_upper("2024-02").unwrap(),
            SimpleDate::new(2024, 2, 29).unwrap()
        );
    }

    #[test]
    fn classifies_edm_vs_trap_without_regex() {
        for edm in [
            r"C:\Drums\Vengeance - Essential Clubsounds Vol.4\VEC4 Kick 01.wav",
            r"C:\Drums\Xylarion - Techcore\AETS2 Tech Kick 08.wav",
            r"C:\Drums\KSHMR Vol 3\Kick.wav",
            r"C:\Drums\Pack\HNS1 Clap 07.wav",
        ] {
            assert_eq!(classify_style(edm, &[]), DrumStyle::Edm, "{edm}");
        }
        assert_eq!(classify_style(r"C:\Drums\Sochi Kit\808\winner.wav", &[]), DrumStyle::Trap);
        assert_eq!(
            classify_style(r"C:\Drums\Dylan Brady\kick.wav", &["dylan brady".to_owned()]),
            DrumStyle::Edm
        );
    }

    #[test]
    fn analyzes_multiple_folders_dates_moved_samples_and_corrupt_files() {
        let td = tempfile::tempdir().unwrap();
        let dir_a = td.path().join("2025_FLPS");
        let dir_b = td.path().join("2026_FLPS");
        let drums = td.path().join("Drums").join("Kicks");
        fs::create_dir_all(&dir_a).unwrap();
        fs::create_dir_all(&dir_b).unwrap();
        fs::create_dir_all(&drums).unwrap();

        let kick = drums.join("VEC4 Kick 01.wav");
        fs::write(&kick, b"KICK").unwrap();

        let flp_old = build_synthetic_flp(
            "26.1.4.5589",
            1,
            &[(0, CHANNEL_TYPE_SAMPLER, "k", r"F:\OldDrums\Kicks\VEC4 Kick 01.wav")],
            &[0],
            &[],
            88,
        );
        let flp_new = build_synthetic_flp(
            "26.1.4.5589",
            1,
            &[(0, CHANNEL_TYPE_SAMPLER, "k", r"C:\Moved\Kicks\VEC4 Kick 01.wav")],
            &[0, 0],
            &[],
            88,
        );

        let set_mtime = |path: &Path, date: SimpleDate| {
            let secs = (date.to_days_since_epoch() as u64) * 86_400 + 43_200;
            let st = UNIX_EPOCH + Duration::from_secs(secs);
            let f = fs::File::options().write(true).open(path).unwrap();
            f.set_times(FileTimes::new().set_modified(st)).unwrap();
        };

        let p_old = dir_a.join("old.flp");
        let p_new = dir_b.join("new.flp");
        let p_bad = dir_b.join("broken.flp");
        fs::write(&p_old, &flp_old).unwrap();
        fs::write(&p_new, &flp_new).unwrap();
        fs::write(&p_bad, b"not an flp").unwrap();
        set_mtime(&p_old, SimpleDate::new(2025, 3, 15).unwrap());
        set_mtime(&p_new, SimpleDate::new(2026, 9, 20).unwrap());
        set_mtime(&p_bad, SimpleDate::new(2026, 9, 21).unwrap());

        let cancel = AtomicBool::new(false);
        let all = analyze_directories(
            &[dir_a.clone(), dir_b.clone()],
            &AnalyzeOptions {
                search_dirs: vec![td.path().join("Drums")],
                auto_discover_fl: false,
                ..Default::default()
            },
            &cancel,
        );
        assert_eq!(all.parsed_flps, 2);
        assert_eq!(all.failed_flps.len(), 1);
        assert_eq!(all.samples.len(), 1);
        assert_eq!(all.samples[0].project_count, 2);
        assert_eq!(all.samples[0].total_hits, 3);
        assert_eq!(all.samples[0].style, DrumStyle::Edm);
        assert!(all.samples[0].resolved_path().is_some());

        let only_2026 = analyze_directories(
            &[dir_a, dir_b],
            &AnalyzeOptions {
                search_dirs: vec![td.path().join("Drums")],
                auto_discover_fl: false,
                date_since: SimpleDate::new(2026, 1, 1),
                ..Default::default()
            },
            &cancel,
        );
        assert_eq!(only_2026.skipped_by_date, 1);
        assert_eq!(only_2026.parsed_flps, 1);
        assert_eq!(only_2026.samples[0].project_count, 1);
    }

    #[test]
    fn cancellation_stops_scan_cleanly() {
        let td = tempfile::tempdir().unwrap();
        let flp = td.path().join("a.flp");
        fs::write(&flp, b"FLhd").unwrap();
        let cancel = AtomicBool::new(true);
        let res = analyze_directories(
            &[td.path().to_path_buf()],
            &AnalyzeOptions { auto_discover_fl: false, ..Default::default() },
            &cancel,
        );
        assert!(res.cancelled);
        assert_eq!(res.parsed_flps, 0);
    }
}
