//! Aggregate sample usage statistics across directories of FL Studio projects.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::classifier::{
    Classification, DRUM_CATEGORIES, DrumStyle, classify_sample, classify_style,
};
use crate::flp_parser::{
    CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_SAMPLER, FlpProject, find_flp_files, parse_flp,
};
use crate::resolver::{SampleResolver, canonical_sample_key};

/// Lightweight calendar date (`YYYY-MM-DD`) using exact proleptic Gregorian day math.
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

    /// Parse `YYYY-MM-DD` or `YYYY/MM/DD` (also accepts `YYYY-MM` -> first of month, or `YYYY` -> Jan 1).
    pub fn parse(s: &str) -> Result<Self, String> {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return Err("Empty date".to_string());
        }
        let parts: Vec<&str> = trimmed.split(['-', '/']).collect();
        match parts.as_slice() {
            [y_s] => {
                let y = y_s
                    .parse::<i32>()
                    .map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                Self::new(y, 1, 1).ok_or_else(|| format!("Out-of-range date '{trimmed}'"))
            }
            [y_s, m_s] => {
                let y = y_s
                    .parse::<i32>()
                    .map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                let m = m_s
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid month in date '{trimmed}'"))?;
                Self::new(y, m, 1).ok_or_else(|| format!("Out-of-range date '{trimmed}'"))
            }
            [y_s, m_s, d_s] => {
                let y = y_s
                    .parse::<i32>()
                    .map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                let m = m_s
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid month in date '{trimmed}'"))?;
                let d = d_s
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid day in date '{trimmed}'"))?;
                Self::new(y, m, d).ok_or_else(|| format!("Invalid calendar date '{trimmed}'"))
            }
            _ => Err(format!("Expected YYYY-MM-DD, got '{trimmed}'")),
        }
    }

    /// Parse an upper-bound date (`YYYY` -> Dec 31, `YYYY-MM` -> last day of month, `YYYY-MM-DD` -> exact).
    pub fn parse_upper(s: &str) -> Result<Self, String> {
        let trimmed = s.trim();
        let parts: Vec<&str> = trimmed.split(['-', '/']).collect();
        match parts.as_slice() {
            [y_s] => {
                let y = y_s
                    .parse::<i32>()
                    .map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                Self::new(y, 12, 31).ok_or_else(|| format!("Out-of-range date '{trimmed}'"))
            }
            [y_s, m_s] => {
                let y = y_s
                    .parse::<i32>()
                    .map_err(|_| format!("Invalid year in date '{trimmed}'"))?;
                let m = m_s
                    .parse::<u32>()
                    .map_err(|_| format!("Invalid month in date '{trimmed}'"))?;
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
        Self {
            year,
            month: m as u32,
            day: d as u32,
        }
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
        Self::from_system_time(SystemTime::now()).unwrap_or(Self {
            year: 2026,
            month: 1,
            day: 1,
        })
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
    /// Inclusive lower date bound on `.flp` modified date (`None` = no lower bound).
    pub date_since: Option<SimpleDate>,
    /// Inclusive upper date bound on `.flp` modified date (`None` = no upper bound).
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
            extensions: vec!["wav".to_string()],
            extra_edm_keywords: Vec::new(),
            date_since: None,
            date_until: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SampleStats {
    #[serde(skip_serializing)]
    pub key: String,
    pub filename: String,
    pub style: DrumStyle,
    pub category: String,
    pub is_drum: bool,
    pub matched_by: String,
    pub project_count: usize,
    pub total_hits: usize,
    pub resolved_path: Option<PathBuf>,
    pub channel_types: Vec<String>,
    pub projects: Vec<String>,
    pub raw_paths: Vec<String>,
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
}

impl AnalysisResult {
    /// Group ranked samples by category in canonical drumkit folder order.
    pub fn by_category(
        &self,
        drums_only: bool,
        include_categories: Option<&HashSet<String>>,
        min_uses: usize,
        only_resolved: bool,
    ) -> Vec<(String, Vec<&SampleStats>)> {
        let mut grouped: BTreeMap<String, Vec<&SampleStats>> = BTreeMap::new();

        for s in &self.samples {
            if s.project_count < min_uses {
                continue;
            }
            if only_resolved && s.resolved_path.is_none() {
                continue;
            }
            if let Some(allowed) = include_categories {
                if !allowed.contains(&s.category) {
                    continue;
                }
            } else if drums_only && !s.is_drum {
                continue;
            }
            grouped.entry(s.category.clone()).or_default().push(s);
        }

        let mut ordered: Vec<(String, Vec<&SampleStats>)> = Vec::new();
        for &cat in DRUM_CATEGORIES {
            if let Some(items) = grouped.remove(cat) {
                ordered.push((cat.to_string(), items));
            }
        }
        for (cat, items) in grouped {
            ordered.push((cat, items));
        }
        ordered
    }

    /// Group ranked samples by `(DrumStyle, category)` in canonical drumkit folder order.
    pub fn by_style_and_category(
        &self,
        drums_only: bool,
        include_categories: Option<&HashSet<String>>,
        style_filter: Option<DrumStyle>,
        min_uses: usize,
        only_resolved: bool,
    ) -> Vec<(DrumStyle, String, Vec<&SampleStats>)> {
        let mut grouped: BTreeMap<(DrumStyle, String), Vec<&SampleStats>> = BTreeMap::new();

        for s in &self.samples {
            if s.project_count < min_uses {
                continue;
            }
            if only_resolved && s.resolved_path.is_none() {
                continue;
            }
            if let Some(sf) = style_filter
                && s.style != sf
            {
                continue;
            }
            if let Some(allowed) = include_categories {
                if !allowed.contains(&s.category) {
                    continue;
                }
            } else if drums_only && !s.is_drum {
                continue;
            }
            grouped
                .entry((s.style, s.category.clone()))
                .or_default()
                .push(s);
        }

        let mut ordered: Vec<(DrumStyle, String, Vec<&SampleStats>)> = Vec::new();
        for &style in DrumStyle::ALL {
            for &cat in DRUM_CATEGORIES {
                if let Some(items) = grouped.remove(&(style, cat.to_string())) {
                    ordered.push((style, cat.to_string(), items));
                }
            }
            let extra_keys: Vec<(DrumStyle, String)> = grouped
                .keys()
                .filter(|(st, _)| *st == style)
                .cloned()
                .collect();
            for k in extra_keys {
                if let Some(items) = grouped.remove(&k) {
                    ordered.push((k.0, k.1, items));
                }
            }
        }
        ordered
    }
}

fn best_classification(
    raw_path: &str,
    resolved_path: Option<&Path>,
    channel_name: &str,
) -> Classification {
    if let Some(res) = resolved_path {
        let res_str = res.to_string_lossy();
        let cls = classify_sample(&res_str, channel_name);
        if cls.is_drum || matches!(cls.category, "Recorded" | "Loops" | "Melodic") {
            return cls;
        }
    }
    let raw_cls = classify_sample(raw_path, channel_name);
    if raw_cls.category == "Other"
        && let Some(res) = resolved_path
    {
        return classify_sample(&res.to_string_lossy(), channel_name);
    }
    raw_cls
}

fn best_style(
    raw_path: &str,
    resolved_path: Option<&Path>,
    extra_edm_keywords: &[String],
) -> DrumStyle {
    if let Some(res) = resolved_path
        && classify_style(&res.to_string_lossy(), extra_edm_keywords) == DrumStyle::Edm
    {
        return DrumStyle::Edm;
    }
    classify_style(raw_path, extra_edm_keywords)
}

fn has_allowed_extension(raw_path: &str, allowed_exts: &[String]) -> bool {
    let norm = raw_path.replace('/', "\\");
    let fname = norm.rsplit('\\').next().unwrap_or(&norm);
    let Some(dot) = fname.rfind('.') else {
        return false;
    };
    let ext = &fname[dot + 1..];
    allowed_exts
        .iter()
        .any(|allowed| ext.eq_ignore_ascii_case(allowed.trim_start_matches('.')))
}

struct AccSample {
    key: String,
    filename: String,
    style: DrumStyle,
    category: String,
    is_drum: bool,
    matched_by: String,
    resolved_path: Option<PathBuf>,
    projects: BTreeSet<String>,
    raw_paths: BTreeSet<String>,
    channel_types: BTreeSet<String>,
    total_hits: usize,
}

/// Scan one or more FLP directories in parallel and compute ranked sample statistics.
pub fn analyze_directories(flp_dirs: &[PathBuf], options: &AnalyzeOptions) -> AnalysisResult {
    let normalized_dirs: Vec<PathBuf> = flp_dirs
        .iter()
        .map(|d| {
            std::fs::canonicalize(d)
                .map(|p| {
                    let s = p.to_string_lossy();
                    s.strip_prefix(r"\\?\")
                        .map(PathBuf::from)
                        .unwrap_or(p)
                })
                .unwrap_or_else(|_| d.clone())
        })
        .collect();

    let mut seen_flps: HashSet<String> = HashSet::new();
    let mut discovered_flps: Vec<PathBuf> = Vec::new();
    for dir in &normalized_dirs {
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

    let resolver = SampleResolver::new(&options.search_dirs, options.auto_discover_fl);
    let parsed_projects: Vec<FlpProject> = flp_files.par_iter().map(|p| parse_flp(p)).collect();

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

            let resolved = resolver.resolve(&ch.sample_path);
            let cls = best_classification(&ch.sample_path, resolved.as_deref(), &ch.name);

            if cls.category == "Recorded" {
                continue;
            }
            if ch.channel_type == Some(CHANNEL_TYPE_AUDIO_CLIP) && !cls.is_drum {
                continue;
            }

            let style = best_style(
                &ch.sample_path,
                resolved.as_deref(),
                &options.extra_edm_keywords,
            );

            let key = canonical_sample_key(&ch.sample_path, resolved.as_deref());
            let entry = acc_map.entry(key.clone()).or_insert_with(|| {
                let filename = resolved
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| {
                        let norm = ch.sample_path.replace('/', "\\");
                        norm.rsplit('\\').next().unwrap_or(&norm).to_string()
                    });

                AccSample {
                    key,
                    filename,
                    style,
                    category: cls.category.to_string(),
                    is_drum: cls.is_drum,
                    matched_by: cls.matched_by.to_string(),
                    resolved_path: resolved.clone(),
                    projects: BTreeSet::new(),
                    raw_paths: BTreeSet::new(),
                    channel_types: BTreeSet::new(),
                    total_hits: 0,
                }
            });

            if entry.resolved_path.is_none()
                && let Some(ref res) = resolved
            {
                entry.resolved_path = Some(res.clone());
                if let Some(name) = res.file_name().and_then(|n| n.to_str()) {
                    entry.filename = name.to_string();
                }
            }
            if !entry.is_drum && cls.is_drum {
                entry.category = cls.category.to_string();
                entry.is_drum = true;
                entry.matched_by = cls.matched_by.to_string();
            }
            if style == DrumStyle::Edm {
                entry.style = DrumStyle::Edm;
            }

            entry.projects.insert(proj_label.clone());
            entry.raw_paths.insert(ch.sample_path.clone());
            entry.channel_types.insert(ch.type_name());
            entry.total_hits += ch.total_hits();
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
                matched_by: acc.matched_by,
                project_count,
                total_hits: acc.total_hits,
                resolved_path: acc.resolved_path,
                channel_types: acc.channel_types.into_iter().collect(),
                projects,
                raw_paths: acc.raw_paths.into_iter().collect(),
            }
        })
        .collect();

    samples.sort_by(|a, b| {
        b.project_count
            .cmp(&a.project_count)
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
        search_dirs: resolver.search_dirs,
        indexed_audio_files,
        samples,
    }
}
