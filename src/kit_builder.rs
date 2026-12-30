//! Build an organized drumkit folder from ranked FL Studio sample usage.
//!
//! Supports splitting the output kit into top-level `EDM/` and `Trap/` folders
//! (`EDM/Kicks/`, `Trap/808s/`, etc.) and renaming exported files sequentially
//! by usage rank (`808 (1).wav`, `Kick (1).wav`, `Snare (1).wav`, etc.).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::analyzer::{AnalysisResult, SampleStats};
use crate::classifier::{DRUM_CATEGORIES, DrumStyle, NON_DRUM_CATEGORIES, format_numbered_filename};

/// Returns `true` if `output_dir` already looks like an existing EssentialKit drumkit
/// (has `kit_report.json`, `kit_summary.txt`, or standard kit subfolders).
pub fn is_existing_kit(output_dir: &Path) -> bool {
    if !output_dir.is_dir() {
        return false;
    }
    if output_dir.join("kit_report.json").is_file() || output_dir.join("kit_summary.txt").is_file()
    {
        return true;
    }
    if output_dir.join("Trap").is_dir() || output_dir.join("EDM").is_dir() {
        return true;
    }
    DRUM_CATEGORIES
        .iter()
        .any(|cat| output_dir.join(cat).is_dir())
}

/// Remove previously generated category folders inside an existing EssentialKit directory
/// before writing updated ranked sounds, leaving unrelated user files untouched.
fn clean_managed_kit_folders(output_dir: &Path) -> io::Result<()> {
    if !output_dir.is_dir() {
        return Ok(());
    }
    for style in DrumStyle::ALL {
        let style_dir = output_dir.join(style.as_str());
        if style_dir.is_dir() {
            fs::remove_dir_all(&style_dir)?;
        }
    }
    for &cat in DRUM_CATEGORIES.iter().chain(NON_DRUM_CATEGORIES.iter()) {
        let cat_dir = output_dir.join(cat);
        if cat_dir.is_dir() {
            fs::remove_dir_all(&cat_dir)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub per_category: usize,
    pub top_total: Option<usize>,
    pub min_uses: usize,
    pub categories: Option<HashSet<String>>,
    pub style_filter: Option<DrumStyle>,
    pub split_by_style: bool,
    pub rename_sequential: bool,
    pub include_other: bool,
    pub include_loops: bool,
    pub include_melodic: bool,
    pub dry_run: bool,
    pub clean_output: bool,
    pub update_existing: bool,
    pub write_report: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self {
            per_category: 0,
            top_total: None,
            min_uses: 1,
            categories: None,
            style_filter: None,
            split_by_style: true,
            rename_sequential: true,
            include_other: false,
            include_loops: false,
            include_melodic: false,
            dry_run: false,
            clean_output: false,
            update_existing: true,
            write_report: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CopiedSample {
    pub sample: SampleStats,
    pub exported_filename: String,
    pub destination_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct KitBucket {
    pub style: Option<DrumStyle>,
    pub category: String,
    pub items: Vec<(SampleStats, String)>, // (sample, exported_filename)
}

impl KitBucket {
    pub fn display_header(&self) -> String {
        match self.style {
            Some(st) => format!("{st} / {}", self.category),
            None => self.category.clone(),
        }
    }

    pub fn relative_folder(&self) -> PathBuf {
        match self.style {
            Some(st) => PathBuf::from(st.as_str()).join(&self.category),
            None => PathBuf::from(&self.category),
        }
    }
}

#[derive(Debug, Clone)]
pub struct KitBuildResult {
    pub output_dir: PathBuf,
    pub dry_run: bool,
    pub was_update: bool,
    pub split_by_style: bool,
    pub rename_sequential: bool,
    pub copied: Vec<CopiedSample>,
    pub missing: Vec<SampleStats>,
    pub buckets: Vec<KitBucket>,
    pub report_json_path: Option<PathBuf>,
    pub summary_txt_path: Option<PathBuf>,
}

#[derive(Serialize)]
struct FailedFlpReport {
    path: PathBuf,
    error: String,
}

#[derive(Serialize)]
struct KitSampleReport {
    exported_filename: String,
    #[serde(flatten)]
    sample: SampleStats,
    kit_path: Option<PathBuf>,
}

#[derive(Serialize)]
struct KitJsonReport {
    source_flp_dirs: Vec<PathBuf>,
    date_since: Option<String>,
    date_until: Option<String>,
    total_flps_found: usize,
    skipped_by_date: usize,
    parsed_flps: usize,
    failed_flps: Vec<FailedFlpReport>,
    search_dirs: Vec<PathBuf>,
    indexed_audio_files: usize,
    output_dir: PathBuf,
    split_by_style: bool,
    rename_sequential: bool,
    copied_count: usize,
    missing_count: usize,
    folders: BTreeMap<String, Vec<KitSampleReport>>,
    missing_samples: Vec<SampleStats>,
}

fn build_allowed_categories(opts: &BuildOptions) -> HashSet<String> {
    if let Some(ref cats) = opts.categories {
        return cats.clone();
    }
    let mut allowed: HashSet<String> = DRUM_CATEGORIES.iter().map(|s| (*s).to_string()).collect();
    if opts.include_other {
        allowed.insert("Other".to_string());
    }
    if opts.include_loops {
        allowed.insert("Loops".to_string());
    }
    if opts.include_melodic {
        allowed.insert("Melodic".to_string());
    }
    allowed
}

fn sort_ranked(items: &mut [SampleStats]) {
    items.sort_by(|a, b| {
        b.project_count
            .cmp(&a.project_count)
            .then_with(|| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()))
    });
}

fn unique_dest_path(folder: &Path, filename: &str) -> PathBuf {
    let candidate = folder.join(filename);
    if !candidate.exists() {
        return candidate;
    }

    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    let ext = path.extension().and_then(|e| e.to_str());

    let mut counter = 2usize;
    loop {
        let numbered = match ext {
            Some(e) => format!("{stem} ({counter}).{e}"),
            None => format!("{stem} ({counter})"),
        };
        let cand = folder.join(numbered);
        if !cand.exists() {
            return cand;
        }
        counter += 1;
    }
}

fn unique_dry_dest_path(folder: &Path, filename: &str, seen: &mut HashSet<String>) -> PathBuf {
    let first = folder.join(filename);
    let first_key = first.to_string_lossy().to_lowercase();
    if seen.insert(first_key) {
        return first;
    }

    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename);
    let ext = path.extension().and_then(|e| e.to_str());

    let mut counter = 2usize;
    loop {
        let numbered = match ext {
            Some(e) => format!("{stem} ({counter}).{e}"),
            None => format!("{stem} ({counter})"),
        };
        let cand = folder.join(numbered);
        let key = cand.to_string_lossy().to_lowercase();
        if seen.insert(key) {
            return cand;
        }
        counter += 1;
    }
}

/// Preview the exact relative export path (`Trap/808s/808 (1).wav`) for every selected sample.
/// Used by the GUI table & inspector to show numbered names live before exporting.
pub fn compute_export_preview_map(
    selected_samples: &[SampleStats],
    split_by_style: bool,
    rename_sequential: bool,
) -> HashMap<String, (String, String)> {
    // Returns key -> (exported_filename, relative_path_display)
    let mut grouped: BTreeMap<(Option<DrumStyle>, String), Vec<SampleStats>> = BTreeMap::new();
    for s in selected_samples {
        if s.resolved_path.is_none() {
            continue;
        }
        let st = if split_by_style { Some(s.style) } else { None };
        grouped
            .entry((st, s.category.clone()))
            .or_default()
            .push(s.clone());
    }

    let mut map = HashMap::new();
    for ((st, cat), mut items) in grouped {
        sort_ranked(&mut items);
        let folder = match st {
            Some(style) => format!("{style}/{cat}"),
            None => cat.clone(),
        };
        for (idx, s) in items.iter().enumerate() {
            let exported = if rename_sequential {
                format_numbered_filename(&cat, idx + 1, &s.filename)
            } else {
                s.filename.clone()
            };
            let rel = format!("{folder}/{exported}");
            map.insert(s.key.clone(), (exported, rel));
        }
    }
    map
}

fn format_summary_text(
    analysis: &AnalysisResult,
    build: &KitBuildResult,
    per_category: usize,
    min_uses: usize,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    let dirs_str: Vec<String> = analysis
        .flp_dirs
        .iter()
        .map(|p| p.display().to_string())
        .collect();

    lines.push("EssentialKit Drumkit Summary".to_string());
    lines.push("=".repeat(64));
    lines.push(format!("Source FLP directories : {}", dirs_str.join(", ")));
    if analysis.date_since.is_some() || analysis.date_until.is_some() {
        let since_s = analysis
            .date_since
            .map(|d| d.to_string())
            .unwrap_or_else(|| "any".to_string());
        let until_s = analysis
            .date_until
            .map(|d| d.to_string())
            .unwrap_or_else(|| "today".to_string());
        lines.push(format!(
            "Date filter            : {since_s} .. {until_s} ({} skipped outside range)",
            analysis.skipped_by_date
        ));
    }
    lines.push(format!(
        "Projects scanned       : {}/{} parsed",
        analysis.parsed_flps, analysis.total_flps_found
    ));
    lines.push(format!(
        "Output drumkit         : {}",
        build.output_dir.display()
    ));
    let per_cat_label = if per_category == 0 {
        "unlimited".to_string()
    } else {
        per_category.to_string()
    };
    lines.push(format!(
        "Selection              : min_uses={min_uses}, per_category={per_cat_label}, split_edm_trap={}, rename_numbered={}",
        build.split_by_style, build.rename_sequential
    ));
    lines.push(format!("Sounds copied          : {}", build.copied.len()));
    if !build.missing.is_empty() {
        lines.push(format!(
            "Top sounds missing     : {} (not found on disk)",
            build.missing.len()
        ));
    }
    lines.push(String::new());

    for bucket in &build.buckets {
        lines.push(format!(
            "[{}] ({} sounds)",
            bucket.display_header(),
            bucket.items.len()
        ));
        lines.push("-".repeat(64));
        for (idx, (s, exported_name)) in bucket.items.iter().enumerate() {
            let mut proj_preview = s
                .projects
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            if s.projects.len() > 5 {
                proj_preview.push_str(&format!(", +{} more", s.projects.len() - 5));
            }
            if exported_name != &s.filename {
                lines.push(format!(
                    "  {:2}. {}  <-  {} ({} proj)",
                    idx + 1,
                    exported_name,
                    s.filename,
                    s.project_count
                ));
            } else {
                lines.push(format!(
                    "  {:2}. {} ({} proj)",
                    idx + 1,
                    s.filename,
                    s.project_count
                ));
            }
            lines.push(format!("      Projects: {proj_preview}"));
        }
        lines.push(String::new());
    }

    if !build.missing.is_empty() {
        lines.push("Missing Sounds (referenced in FLPs but not found on disk)".to_string());
        lines.push("-".repeat(64));
        for s in &build.missing {
            let first_raw = s.raw_paths.first().map(String::as_str).unwrap_or("");
            lines.push(format!(
                "  - [{} / {}] {} ({} proj) -> {}",
                s.style, s.category, s.filename, s.project_count, first_raw
            ));
        }
        lines.push(String::new());
    }

    lines.join("\n")
}

#[allow(clippy::too_many_arguments)]
fn materialize_buckets(
    analysis: &AnalysisResult,
    buckets: Vec<KitBucket>,
    missing: Vec<SampleStats>,
    output_dir: &Path,
    split_by_style: bool,
    rename_sequential: bool,
    dry_run: bool,
    clean_output: bool,
    update_existing: bool,
    write_report: bool,
    per_category: usize,
    min_uses: usize,
) -> io::Result<KitBuildResult> {
    let abs_output = if output_dir.is_absolute() {
        output_dir.to_path_buf()
    } else {
        std::env::current_dir()?.join(output_dir)
    };

    let was_update = is_existing_kit(&abs_output);

    let mut result = KitBuildResult {
        output_dir: abs_output.clone(),
        dry_run,
        was_update,
        split_by_style,
        rename_sequential,
        copied: Vec::new(),
        missing,
        buckets,
        report_json_path: None,
        summary_txt_path: None,
    };

    if !dry_run {
        if clean_output && abs_output.is_dir() {
            fs::remove_dir_all(&abs_output)?;
        } else if update_existing && was_update {
            clean_managed_kit_folders(&abs_output)?;
        }
        fs::create_dir_all(&abs_output)?;
    }

    for bucket in &result.buckets {
        let folder_dir = abs_output.join(bucket.relative_folder());
        if !dry_run {
            fs::create_dir_all(&folder_dir)?;
        }

        let mut dry_seen: HashSet<String> = HashSet::new();
        for (s, target_name) in &bucket.items {
            let Some(ref src_path) = s.resolved_path else {
                continue;
            };
            let dest = if dry_run {
                unique_dry_dest_path(&folder_dir, target_name, &mut dry_seen)
            } else {
                let d = unique_dest_path(&folder_dir, target_name);
                fs::copy(src_path, &d)?;
                d
            };
            let final_name = dest
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(target_name)
                .to_string();
            result.copied.push(CopiedSample {
                sample: s.clone(),
                exported_filename: final_name,
                destination_path: dest,
            });
        }
    }

    if !dry_run && write_report {
        let summary_path = abs_output.join("kit_summary.txt");
        let report_path = abs_output.join("kit_report.json");

        let summary_txt = format_summary_text(analysis, &result, per_category, min_uses);
        fs::write(&summary_path, summary_txt)?;

        let mut folders_map: BTreeMap<String, Vec<KitSampleReport>> = BTreeMap::new();
        for bucket in &result.buckets {
            let folder_key = bucket.display_header();
            let entries = bucket
                .items
                .iter()
                .map(|(s, exported_name)| {
                    let copied = result.copied.iter().find(|c| c.sample.key == s.key);
                    KitSampleReport {
                        exported_filename: copied
                            .map(|c| c.exported_filename.clone())
                            .unwrap_or_else(|| exported_name.clone()),
                        sample: s.clone(),
                        kit_path: copied.map(|c| c.destination_path.clone()),
                    }
                })
                .collect();
            folders_map.insert(folder_key, entries);
        }

        let report_payload = KitJsonReport {
            source_flp_dirs: analysis.flp_dirs.clone(),
            date_since: analysis.date_since.map(|d| d.to_string()),
            date_until: analysis.date_until.map(|d| d.to_string()),
            total_flps_found: analysis.total_flps_found,
            skipped_by_date: analysis.skipped_by_date,
            parsed_flps: analysis.parsed_flps,
            failed_flps: analysis
                .failed_flps
                .iter()
                .map(|(p, e)| FailedFlpReport {
                    path: p.clone(),
                    error: e.clone(),
                })
                .collect(),
            search_dirs: analysis.search_dirs.clone(),
            indexed_audio_files: analysis.indexed_audio_files,
            output_dir: abs_output.clone(),
            split_by_style,
            rename_sequential,
            copied_count: result.copied.len(),
            missing_count: result.missing.len(),
            folders: folders_map,
            missing_samples: result.missing.clone(),
        };

        let json_str = serde_json::to_string_pretty(&report_payload)
            .map_err(|e| io::Error::other(e.to_string()))?;
        fs::write(&report_path, json_str)?;

        result.summary_txt_path = Some(summary_path);
        result.report_json_path = Some(report_path);
    }

    Ok(result)
}

/// Select the most commonly used drums and copy them into an organized drumkit folder.
pub fn build_drumkit(
    analysis: &AnalysisResult,
    output_dir: &Path,
    opts: &BuildOptions,
) -> io::Result<KitBuildResult> {
    let allowed = build_allowed_categories(opts);
    let mut missing: Vec<SampleStats> = Vec::new();
    let mut raw_buckets: Vec<(Option<DrumStyle>, String, Vec<SampleStats>)> = Vec::new();

    if opts.split_by_style {
        let grouped = analysis.by_style_and_category(
            false,
            Some(&allowed),
            opts.style_filter,
            opts.min_uses,
            false,
        );
        for (style, cat, items) in grouped {
            let mut picked: Vec<SampleStats> = Vec::new();
            for s in items {
                let exists = s.resolved_path.as_ref().is_some_and(|p| p.is_file());
                if !exists {
                    if opts.per_category == 0 || picked.len() < opts.per_category {
                        missing.push(s.clone());
                    }
                    continue;
                }
                picked.push(s.clone());
                if opts.per_category > 0 && picked.len() >= opts.per_category {
                    break;
                }
            }
            if !picked.is_empty() {
                raw_buckets.push((Some(style), cat, picked));
            }
        }
    } else {
        let grouped = analysis.by_category(false, Some(&allowed), opts.min_uses, false);
        for (cat, items) in grouped {
            let mut picked: Vec<SampleStats> = Vec::new();
            for s in items {
                if let Some(sf) = opts.style_filter
                    && s.style != sf
                {
                    continue;
                }
                let exists = s.resolved_path.as_ref().is_some_and(|p| p.is_file());
                if !exists {
                    if opts.per_category == 0 || picked.len() < opts.per_category {
                        missing.push(s.clone());
                    }
                    continue;
                }
                picked.push(s.clone());
                if opts.per_category > 0 && picked.len() >= opts.per_category {
                    break;
                }
            }
            if !picked.is_empty() {
                raw_buckets.push((None, cat, picked));
            }
        }
    }

    // Optional overall cap across all buckets
    if let Some(top_total) = opts.top_total
        && top_total > 0
    {
        let mut all_selected: Vec<SampleStats> = raw_buckets
            .iter()
            .flat_map(|(_, _, items)| items.iter().cloned())
            .collect();
        if all_selected.len() > top_total {
            sort_ranked(&mut all_selected);
            let keep_keys: HashSet<String> = all_selected
                .into_iter()
                .take(top_total)
                .map(|s| s.key)
                .collect();
            raw_buckets = raw_buckets
                .into_iter()
                .filter_map(|(st, cat, items)| {
                    let kept: Vec<SampleStats> = items
                        .into_iter()
                        .filter(|s| keep_keys.contains(&s.key))
                        .collect();
                    if kept.is_empty() {
                        None
                    } else {
                        Some((st, cat, kept))
                    }
                })
                .collect();
        }
    }

    let buckets: Vec<KitBucket> = raw_buckets
        .into_iter()
        .map(|(style, category, mut items)| {
            sort_ranked(&mut items);
            let paired = items
                .into_iter()
                .enumerate()
                .map(|(idx, s)| {
                    let name = if opts.rename_sequential {
                        format_numbered_filename(&category, idx + 1, &s.filename)
                    } else {
                        s.filename.clone()
                    };
                    (s, name)
                })
                .collect();
            KitBucket {
                style,
                category,
                items: paired,
            }
        })
        .collect();

    materialize_buckets(
        analysis,
        buckets,
        missing,
        output_dir,
        opts.split_by_style,
        opts.rename_sequential,
        opts.dry_run,
        opts.clean_output,
        opts.update_existing,
        opts.write_report,
        opts.per_category,
        opts.min_uses,
    )
}

/// Build or update a drumkit directly from an explicit list of GUI-selected samples.
#[allow(clippy::too_many_arguments)]
pub fn build_drumkit_from_selection(
    analysis: &AnalysisResult,
    selected_samples: &[SampleStats],
    output_dir: &Path,
    split_by_style: bool,
    rename_sequential: bool,
    clean_output: bool,
    update_existing: bool,
    write_report: bool,
) -> io::Result<KitBuildResult> {
    let mut missing = Vec::new();
    let mut grouped: BTreeMap<(Option<DrumStyle>, String), Vec<SampleStats>> = BTreeMap::new();

    for s in selected_samples {
        let exists = s.resolved_path.as_ref().is_some_and(|p| p.is_file());
        if !exists {
            missing.push(s.clone());
            continue;
        }
        let st = if split_by_style { Some(s.style) } else { None };
        grouped
            .entry((st, s.category.clone()))
            .or_default()
            .push(s.clone());
    }

    let style_order: Vec<Option<DrumStyle>> = if split_by_style {
        vec![Some(DrumStyle::Trap), Some(DrumStyle::Edm)]
    } else {
        vec![None]
    };

    let mut buckets: Vec<KitBucket> = Vec::new();
    for st in style_order {
        for &cat in DRUM_CATEGORIES {
            if let Some(mut items) = grouped.remove(&(st, cat.to_string())) {
                sort_ranked(&mut items);
                let paired = items
                    .into_iter()
                    .enumerate()
                    .map(|(idx, s)| {
                        let name = if rename_sequential {
                            format_numbered_filename(cat, idx + 1, &s.filename)
                        } else {
                            s.filename.clone()
                        };
                        (s, name)
                    })
                    .collect();
                buckets.push(KitBucket {
                    style: st,
                    category: cat.to_string(),
                    items: paired,
                });
            }
        }
        let extra_keys: Vec<(Option<DrumStyle>, String)> = grouped
            .keys()
            .filter(|(k_st, _)| *k_st == st)
            .cloned()
            .collect();
        for k in extra_keys {
            if let Some(mut items) = grouped.remove(&k) {
                sort_ranked(&mut items);
                let cat = k.1.clone();
                let paired = items
                    .into_iter()
                    .enumerate()
                    .map(|(idx, s)| {
                        let name = if rename_sequential {
                            format_numbered_filename(&cat, idx + 1, &s.filename)
                        } else {
                            s.filename.clone()
                        };
                        (s, name)
                    })
                    .collect();
                buckets.push(KitBucket {
                    style: k.0,
                    category: cat,
                    items: paired,
                });
            }
        }
    }

    materialize_buckets(
        analysis,
        buckets,
        missing,
        output_dir,
        split_by_style,
        rename_sequential,
        false,
        clean_output,
        update_existing,
        write_report,
        0,
        1,
    )
}
