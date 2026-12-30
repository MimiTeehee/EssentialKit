use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::{Parser, ValueEnum};

use essentialkit::analyzer::{AnalysisResult, AnalyzeOptions, SimpleDate, analyze_directories};
use essentialkit::classifier::{DRUM_CATEGORIES, DrumStyle, NON_DRUM_CATEGORIES};
use essentialkit::kit_builder::{BuildOptions, KitBuildResult, build_drumkit};
use essentialkit::resolver::{AUDIO_EXTENSIONS, suggest_kit_output_dir_multi};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum StyleArg {
    All,
    Trap,
    Edm,
}

#[derive(Parser, Debug)]
#[command(
    name = "essentialkit-cli",
    version,
    about = "Scan FL Studio (.flp) projects, rank your most-used EDM & Trap drum samples, and build a drumkit."
)]
struct Cli {
    /// One or more directories containing .flp project files.
    #[arg(required = true, value_name = "FLP_DIR")]
    flp_dirs: Vec<PathBuf>,

    /// Output folder for the generated drumkit (defaults to ./EssentialKit_<name>).
    #[arg(short, long, value_name = "DIR")]
    output: Option<PathBuf>,

    /// Optional maximum sounds per drum category (0 = unlimited; prefer --min-uses).
    #[arg(short = 'n', long, default_value_t = 0)]
    per_category: usize,

    /// Optional overall limit on total sounds copied across all folders.
    #[arg(long)]
    top: Option<usize>,

    /// Minimum number of projects a sound must appear in.
    #[arg(long, default_value_t = 1)]
    min_uses: usize,

    /// Filter output to a specific style (all, trap, or edm).
    #[arg(long, value_enum, default_value_t = StyleArg::All)]
    style: StyleArg,

    /// Do not split the output drumkit into top-level EDM/ and Trap/ folders.
    #[arg(long)]
    no_split_style: bool,

    /// Keep original sample filenames instead of renaming sequentially (e.g. 808 (1).wav).
    #[arg(long)]
    keep_names: bool,

    /// Extra kit name keyword(s) to classify as EDM (repeatable).
    #[arg(long = "edm-kit", value_name = "KEYWORD")]
    edm_kits: Vec<String>,

    /// Extra sample/drums folder to search for moved files (repeatable).
    #[arg(short = 's', long = "search-dir", value_name = "DIR")]
    search_dirs: Vec<PathBuf>,

    /// Do not auto-discover FL Studio search paths from Windows Registry.
    #[arg(long)]
    no_auto_fl: bool,

    /// Analyze and print the top drums without copying any files.
    #[arg(long)]
    dry_run: bool,

    /// Remove existing output directory before creating the new drumkit.
    #[arg(long)]
    clean: bool,

    /// Only scan .flp files directly inside FLP_DIR (skip subfolders).
    #[arg(long)]
    no_recursive: bool,

    /// Include Backup folders and autosaved/overwritten .flp files.
    #[arg(long)]
    include_backups: bool,

    /// Only include .flp projects modified on or after this date (YYYY-MM-DD, YYYY-MM, or YYYY).
    #[arg(long, value_name = "DATE")]
    since: Option<String>,

    /// Only include .flp projects modified on or before this date (YYYY-MM-DD, YYYY-MM, or YYYY).
    #[arg(long, value_name = "DATE")]
    until: Option<String>,

    /// Only include .flp projects modified within the last N days (overrides --since if newer).
    #[arg(long, value_name = "DAYS")]
    last_days: Option<u64>,

    /// Include channel rack samples even if they have 0 pattern notes / playlist clips.
    #[arg(long)]
    include_unused: bool,

    /// Only inspect Sampler channels (ignore playlist Audio Clips).
    #[arg(long)]
    sampler_only: bool,

    /// Include .mp3/.ogg/.flac/.aif/.aiff in addition to .wav files.
    #[arg(long)]
    all_audio: bool,

    /// Only include specific categories (e.g. Kicks Snares Hi-Hats 808s).
    #[arg(long, num_args = 1..)]
    categories: Option<Vec<String>>,

    /// Also include uncategorized Sampler .wav files in an Other/ folder.
    #[arg(long)]
    include_other: bool,

    /// Also include detected loops in a Loops/ folder.
    #[arg(long)]
    include_loops: bool,

    /// Also include melodic one-shots in a Melodic/ folder.
    #[arg(long)]
    include_melodic: bool,

    /// Do not write kit_summary.txt and kit_report.json inside the output folder.
    #[arg(long)]
    no_report: bool,

    /// Show project names, source paths, and discovered search directories.
    #[arg(short, long)]
    verbose: bool,
}

fn resolve_category_names(requested: &[String]) -> Result<HashSet<String>, String> {
    let mut lookup: HashMap<String, &'static str> = HashMap::new();
    for &c in DRUM_CATEGORIES.iter().chain(NON_DRUM_CATEGORIES.iter()) {
        lookup.insert(c.to_lowercase(), c);
    }

    let aliases: &[(&str, &str)] = &[
        ("kick", "Kicks"),
        ("kicks", "Kicks"),
        ("808", "808s"),
        ("808s", "808s"),
        ("bass", "808s"),
        ("snare", "Snares"),
        ("snares", "Snares"),
        ("clap", "Claps"),
        ("claps", "Claps"),
        ("hihat", "Hi-Hats"),
        ("hihats", "Hi-Hats"),
        ("hi-hat", "Hi-Hats"),
        ("hi-hats", "Hi-Hats"),
        ("hat", "Hi-Hats"),
        ("hats", "Hi-Hats"),
        ("hh", "Hi-Hats"),
        ("openhat", "Open Hats"),
        ("openhats", "Open Hats"),
        ("open-hat", "Open Hats"),
        ("open-hats", "Open Hats"),
        ("oh", "Open Hats"),
        ("perc", "Percs"),
        ("percs", "Percs"),
        ("rim", "Rims"),
        ("rims", "Rims"),
        ("tom", "Toms"),
        ("toms", "Toms"),
        ("crash", "Cymbals & Crashes"),
        ("crashes", "Cymbals & Crashes"),
        ("cymbal", "Cymbals & Crashes"),
        ("cymbals", "Cymbals & Crashes"),
        ("fx", "FX & Risers"),
        ("sfx", "FX & Risers"),
        ("riser", "FX & Risers"),
        ("risers", "FX & Risers"),
        ("vox", "Vox & Chants"),
        ("chant", "Vox & Chants"),
        ("chants", "Vox & Chants"),
        ("loop", "Loops"),
        ("loops", "Loops"),
        ("melodic", "Melodic"),
        ("other", "Other"),
    ];
    for &(alias, canonical) in aliases {
        lookup.insert(alias.to_string(), canonical);
    }

    let mut resolved = HashSet::new();
    let mut invalid = Vec::new();
    for raw in requested {
        let key = raw.trim().to_lowercase();
        if let Some(&canonical) = lookup.get(&key) {
            resolved.insert(canonical.to_string());
        } else {
            invalid.push(raw.clone());
        }
    }

    if !invalid.is_empty() {
        return Err(format!(
            "Unknown category name(s): {}\nAvailable drum categories: {}",
            invalid.join(", "),
            DRUM_CATEGORIES.join(", ")
        ));
    }

    Ok(resolved)
}

fn pad_display(s: &str, width: usize) -> String {
    let char_len = s.chars().count();
    if char_len >= width {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(width - char_len))
    }
}

fn format_commas(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

fn print_results(
    analysis: &AnalysisResult,
    build: &KitBuildResult,
    elapsed_ms: u128,
    verbose: bool,
) {
    println!();
    println!("EssentialKit v{}", env!("CARGO_PKG_VERSION"));
    println!("{}", "=".repeat(68));

    let failed_suffix = if analysis.failed_flps.is_empty() {
        String::new()
    } else {
        format!(" ({} failed)", analysis.failed_flps.len())
    };
    println!(
        "FLPs scanned        : {}/{} parsed{failed_suffix} ({elapsed_ms} ms)",
        analysis.parsed_flps, analysis.total_flps_found
    );
    if analysis.date_since.is_some() || analysis.date_until.is_some() {
        let s = analysis
            .date_since
            .map(|d| d.to_string())
            .unwrap_or_else(|| "any".to_string());
        let u = analysis
            .date_until
            .map(|d| d.to_string())
            .unwrap_or_else(|| "today".to_string());
        println!(
            "Date filter         : {s} .. {u} ({} of {} FLPs skipped)",
            analysis.skipped_by_date, analysis.total_flps_before_date_filter
        );
    }
    println!(
        "Sample index        : {} audio files across {} search dir(s)",
        format_commas(analysis.indexed_audio_files),
        analysis.search_dirs.len()
    );
    if verbose {
        for sd in &analysis.search_dirs {
            println!("                      - {}", sd.display());
        }
    }

    let drum_total = analysis.samples.iter().filter(|s| s.is_drum).count();
    let drum_trap = analysis
        .samples
        .iter()
        .filter(|s| s.is_drum && s.style == DrumStyle::Trap)
        .count();
    let drum_edm = analysis
        .samples
        .iter()
        .filter(|s| s.is_drum && s.style == DrumStyle::Edm)
        .count();
    let drum_resolved = analysis
        .samples
        .iter()
        .filter(|s| s.is_drum && s.resolved_path.is_some())
        .count();
    println!(
        "Unique drums found  : {drum_total} ({drum_trap} Trap, {drum_edm} EDM; {drum_resolved} on disk)"
    );
    println!(
        "Selected for kit    : {} sounds across {} folders (split={}, numbered={})",
        build.copied.len(),
        build.buckets.len(),
        build.split_by_style,
        build.rename_sequential
    );
    println!(
        "Output directory    : {}{}",
        build.output_dir.display(),
        if build.dry_run { " [DRY RUN]" } else { "" }
    );
    println!();

    if build.buckets.is_empty() {
        println!("No matching resolved drum sounds found with the current filters.");
        return;
    }

    for bucket in &build.buckets {
        println!("[{}] ({})", bucket.display_header(), bucket.items.len());
        for (idx, (s, exported_name)) in bucket.items.iter().enumerate() {
            if build.rename_sequential {
                println!(
                    "  {:2}. {} <- {} {:2} proj",
                    idx + 1,
                    pad_display(exported_name, 16),
                    pad_display(&s.filename, 38),
                    s.project_count
                );
            } else {
                println!(
                    "  {:2}. {} {:2} proj",
                    idx + 1,
                    pad_display(&s.filename, 46),
                    s.project_count
                );
            }
            if verbose {
                let mut projs = s
                    .projects
                    .iter()
                    .take(6)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                if s.projects.len() > 6 {
                    projs.push_str(&format!(", +{} more", s.projects.len() - 6));
                }
                println!("      in:  {projs}");
                if let Some(ref p) = s.resolved_path {
                    println!("      src: {}", p.display());
                }
            }
        }
        println!();
    }

    if !build.missing.is_empty() {
        println!(
            "Note: {} top-ranked sound(s) could not be found on disk:",
            build.missing.len()
        );
        for s in build.missing.iter().take(10) {
            println!(
                "  - [{} / {}] {} ({} proj)",
                s.style, s.category, s.filename, s.project_count
            );
        }
        if build.missing.len() > 10 {
            println!(
                "  ... and {} more (see kit_summary.txt)",
                build.missing.len() - 10
            );
        }
        println!();
    }

    if !build.dry_run {
        let action = if build.was_update {
            "Drumkit updated at"
        } else {
            "Drumkit created at"
        };
        println!("{action}: {}", build.output_dir.display());
        if let Some(ref summary) = build.summary_txt_path {
            println!("Summary report    : {}", summary.display());
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let missing_dirs: Vec<String> = cli
        .flp_dirs
        .iter()
        .filter(|d| !d.is_dir())
        .map(|d| d.display().to_string())
        .collect();
    if !missing_dirs.is_empty() {
        eprintln!("Error: FLP directory not found: {}", missing_dirs.join(", "));
        return ExitCode::FAILURE;
    }

    let categories = match cli.categories {
        Some(ref req) => match resolve_category_names(req) {
            Ok(set) => Some(set),
            Err(msg) => {
                eprintln!("Error: {msg}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };

    let style_filter = match cli.style {
        StyleArg::All => None,
        StyleArg::Trap => Some(DrumStyle::Trap),
        StyleArg::Edm => Some(DrumStyle::Edm),
    };

    let extensions: Vec<String> = if cli.all_audio {
        AUDIO_EXTENSIONS.iter().map(|e| (*e).to_string()).collect()
    } else {
        vec!["wav".to_string()]
    };

    let mut date_since = match cli.since {
        Some(ref s) => match SimpleDate::parse(s) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("Error: invalid --since date: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    let date_until = match cli.until {
        Some(ref s) => match SimpleDate::parse_upper(s) {
            Ok(d) => Some(d),
            Err(e) => {
                eprintln!("Error: invalid --until date: {e}");
                return ExitCode::FAILURE;
            }
        },
        None => None,
    };
    if let Some(days) = cli.last_days {
        let cutoff = SimpleDate::days_ago(days as i64);
        date_since = Some(date_since.map_or(cutoff, |prev| prev.max(cutoff)));
    }
    if let (Some(s), Some(u)) = (date_since, date_until)
        && s > u
    {
        eprintln!("Error: --since ({s}) cannot be after --until ({u})");
        return ExitCode::FAILURE;
    }

    let started = Instant::now();

    let analyze_opts = AnalyzeOptions {
        search_dirs: cli.search_dirs,
        auto_discover_fl: !cli.no_auto_fl,
        recursive: !cli.no_recursive,
        include_backups: cli.include_backups,
        only_used: !cli.include_unused,
        sampler_only: cli.sampler_only,
        extensions,
        extra_edm_keywords: cli.edm_kits,
        date_since,
        date_until,
    };

    let analysis = analyze_directories(&cli.flp_dirs, &analyze_opts);

    let output_dir = cli
        .output
        .clone()
        .unwrap_or_else(|| suggest_kit_output_dir_multi(&analysis.search_dirs, &cli.flp_dirs));

    let build_opts = BuildOptions {
        per_category: cli.per_category,
        top_total: cli.top,
        min_uses: cli.min_uses,
        categories,
        style_filter,
        split_by_style: !cli.no_split_style,
        rename_sequential: !cli.keep_names,
        include_other: cli.include_other,
        include_loops: cli.include_loops,
        include_melodic: cli.include_melodic,
        dry_run: cli.dry_run,
        clean_output: cli.clean,
        update_existing: true,
        write_report: !cli.no_report,
    };

    let build = match build_drumkit(&analysis, &output_dir, &build_opts) {
        Ok(b) => b,
        Err(err) => {
            eprintln!("Error building drumkit: {err}");
            return ExitCode::FAILURE;
        }
    };

    print_results(&analysis, &build, started.elapsed().as_millis(), cli.verbose);
    ExitCode::SUCCESS
}
