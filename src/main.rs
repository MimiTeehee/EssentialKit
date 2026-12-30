#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod glass;
mod liquid_glass_gl;
mod sf_svg;
mod theme;
mod ui_widgets;
mod waveform;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{
    Align, Color32, CornerRadius, FontId, Id, Layout, Margin, Order, Pos2, Rect, RichText, Stroke,
    TextFormat, Vec2, ViewportCommand,
};
use serde::{Deserialize, Serialize};

use essentialkit::analyzer::{
    AnalysisResult, AnalyzeOptions, SampleStats, SimpleDate, analyze_directories,
};
use essentialkit::classifier::{DRUM_CATEGORIES, DrumStyle};
use essentialkit::kit_builder::{
    KitBuildResult, build_drumkit_from_selection, compute_export_preview_map, is_existing_kit,
};
use essentialkit::resolver::{
    AUDIO_EXTENSIONS, discover_fl_studio_paths, suggest_kit_output_dir_multi,
};

use crate::audio::AudioPlayer;
use crate::glass::DecodedWallpaper;
use crate::liquid_glass_gl::GlassDrawParams;
use crate::sf_svg::{SfSymbol, paint_sf};
use crate::theme::{
    OpenExplorerTheme, apply_openexplorer_visuals, install_openexplorer_fonts,
    load_openexplorer_theme, tahoe_sidebar_pill_colors,
};
use crate::waveform::{WaveformCache, WaveformState, paint_waveform};

const APPLE_GREEN: Color32 = Color32::from_rgb(48, 209, 88);
const SIDEBAR_AUTO_HIDE_W: f32 = 580.0;
const UI_SCALE_MIN: f32 = 0.90;
const UI_SCALE_MAX: f32 = 1.60;
const UI_SCALE_DEFAULT: f32 = 1.15;
const MAIN_SB_GUTTER: f32 = 24.0;
const PANEL_SB_GUTTER: f32 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
enum DatePreset {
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
    fn label(self) -> &'static str {
        match self {
            DatePreset::AllTime => "All Time",
            DatePreset::Last30Days => "Last 30 Days",
            DatePreset::Last90Days => "Last 90 Days",
            DatePreset::Last6Months => "Last 6 Months",
            DatePreset::LastYear => "Last Year",
            DatePreset::ThisYear => "This Year",
            DatePreset::Custom => "Custom",
        }
    }

    fn short_badge(self) -> &'static str {
        match self {
            DatePreset::AllTime => "All",
            DatePreset::Last30Days => "30d",
            DatePreset::Last90Days => "90d",
            DatePreset::Last6Months => "6m",
            DatePreset::LastYear => "1y",
            DatePreset::ThisYear => "YTD",
            DatePreset::Custom => "Date",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct SavedPrefs {
    /// Legacy single-folder field (kept synced with `flp_dirs[0]` for seamless migration).
    flp_dir: String,
    /// Multi-folder FLP scan list.
    flp_dirs: Vec<String>,
    output_dir: String,
    extra_search_dirs: Vec<String>,
    per_category: usize,
    min_uses: usize,
    only_used: bool,
    include_audio_clips: bool,
    recursive: bool,
    include_backups: bool,
    all_audio: bool,
    include_other: bool,
    include_loops: bool,
    include_melodic: bool,
    clean_output: bool,
    sidebar_open: bool,
    show_missing: bool,
    split_by_style: bool,
    rename_sequential: bool,
    extra_edm_keywords: Vec<String>,
    date_preset: DatePreset,
    date_since: String,
    date_until: String,
    liquid_glass_override: Option<bool>,
    glass_opacity_override: Option<f32>,
    ui_scale_override: Option<f32>,
}

impl Default for SavedPrefs {
    fn default() -> Self {
        Self {
            flp_dir: String::new(),
            flp_dirs: Vec::new(),
            output_dir: String::new(),
            extra_search_dirs: Vec::new(),
            per_category: 0,
            min_uses: 1,
            only_used: true,
            include_audio_clips: true,
            recursive: true,
            include_backups: false,
            all_audio: false,
            include_other: false,
            include_loops: false,
            include_melodic: false,
            clean_output: false,
            sidebar_open: true,
            show_missing: true,
            split_by_style: true,
            rename_sequential: true,
            extra_edm_keywords: Vec::new(),
            date_preset: DatePreset::AllTime,
            date_since: String::new(),
            date_until: String::new(),
            liquid_glass_override: None,
            glass_opacity_override: None,
            ui_scale_override: Some(UI_SCALE_DEFAULT),
        }
    }
}

struct ScanMessage {
    analysis: AnalysisResult,
    elapsed_ms: u128,
}

struct BuildMessage {
    result: Result<KitBuildResult, String>,
}

#[derive(Debug, Clone)]
enum BuildFeedback {
    Built {
        count: usize,
        was_update: bool,
        output_dir: PathBuf,
    },
    Error(String),
}

enum DisplayRow {
    Header { title: String, count: usize },
    Sample(SampleStats),
}

struct EssentialKitApp {
    prefs: SavedPrefs,
    theme: OpenExplorerTheme,
    output_was_auto: bool,
    auto_fl_dirs: Vec<PathBuf>,

    // Cached check for whether output_dir already contains an existing EssentialKit drumkit
    output_kit_exists: bool,
    last_kit_check: Instant,
    last_kit_check_path: String,

    // Frameless window & Liquid Glass backdrop state
    hwnd_raw: isize,
    window_revealed: bool,
    startup_frames: u8,
    glass_applied: bool,
    theme_applied: bool,
    last_focused: bool,
    wallpaper_sig: Option<(String, u64)>,
    wallpaper_avg_srgb: Option<[f32; 3]>,
    wallpaper_rx: Option<mpsc::Receiver<Option<DecodedWallpaper>>>,
    last_wp_poll: Instant,

    // Layout & overlays
    sidebar_width: f32,
    options_open: bool,
    options_opened_this_frame: bool,
    options_anchor: Pos2,
    folders_open: bool,
    folders_opened_this_frame: bool,
    folders_anchor: Pos2,
    date_open: bool,
    date_opened_this_frame: bool,
    date_anchor: Pos2,
    main_pane_rect: Rect,

    // Category & style state
    enabled_categories: HashSet<String>,
    active_category_filter: Option<String>,
    active_style_filter: Option<DrumStyle>,
    new_edm_keyword: String,

    // Scan & build async state
    scanning: bool,
    scan_rx: Option<mpsc::Receiver<ScanMessage>>,
    building: bool,
    build_rx: Option<mpsc::Receiver<BuildMessage>>,
    scan_options_dirty: bool,

    // Results & selection state
    analysis: Option<AnalysisResult>,
    last_scan_ms: Option<u128>,
    selected_keys: HashSet<String>,
    manual_override: bool,
    inspected_key: Option<String>,

    // Table filters
    search_query: String,
    show_selected_only: bool,

    // Audio, waveforms & feedback
    audio: AudioPlayer,
    waveforms: WaveformCache,
    feedback: Option<BuildFeedback>,
}

impl EssentialKitApp {
    fn new(cc: &eframe::CreationContext<'_>, initial_flp_dirs: Vec<PathBuf>) -> Self {
        let mut theme = load_openexplorer_theme();

        // Prevent egui's built-in Ctrl+/- zoom from fighting our persisted `ui_scale`
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);

        let mut prefs: SavedPrefs = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY))
            .unwrap_or_default();

        // Migrate legacy single `flp_dir` into `flp_dirs` seamlessly
        if prefs.flp_dirs.is_empty() && !prefs.flp_dir.trim().is_empty() {
            prefs.flp_dirs.push(prefs.flp_dir.trim().to_string());
        }
        prefs.flp_dirs.retain(|d| !d.trim().is_empty());

        if let Some(lg) = prefs.liquid_glass_override {
            theme.liquid_glass = lg;
        }
        if let Some(op) = prefs.glass_opacity_override {
            theme.glass_opacity = op.clamp(0.20, 1.0);
        }
        theme.ui_scale = prefs
            .ui_scale_override
            .unwrap_or_else(|| theme.ui_scale.max(UI_SCALE_DEFAULT))
            .clamp(UI_SCALE_MIN, UI_SCALE_MAX);

        install_openexplorer_fonts(&cc.egui_ctx, &theme.font_name);
        apply_openexplorer_visuals(&cc.egui_ctx, &theme, true);

        let auto_fl = discover_fl_studio_paths();
        let all_search_dirs: Vec<PathBuf> = prefs
            .extra_search_dirs
            .iter()
            .map(PathBuf::from)
            .chain(auto_fl.search_dirs.iter().cloned())
            .collect();

        let mut auto_scan_on_start = false;
        let mut output_was_auto = prefs.output_dir.is_empty();

        let cli_dirs: Vec<PathBuf> = initial_flp_dirs
            .into_iter()
            .filter(|d| d.is_dir())
            .collect();
        if !cli_dirs.is_empty() {
            prefs.flp_dirs = cli_dirs
                .iter()
                .map(|d| d.display().to_string())
                .collect();
            prefs.flp_dir = prefs.flp_dirs[0].clone();
            prefs.output_dir = suggest_kit_output_dir_multi(&all_search_dirs, &cli_dirs)
                .display()
                .to_string();
            output_was_auto = true;
            auto_scan_on_start = true;
        } else if !prefs.flp_dirs.is_empty() {
            prefs.flp_dir = prefs.flp_dirs[0].clone();
            let valid_dirs: Vec<PathBuf> = prefs
                .flp_dirs
                .iter()
                .map(|s| PathBuf::from(s.trim()))
                .filter(|p| p.is_dir())
                .collect();
            let out_p = PathBuf::from(prefs.output_dir.trim());
            // Upgrade old auto-suggested output path (outside Drums) if it hasn't been created yet
            if !valid_dirs.is_empty() && (prefs.output_dir.trim().is_empty() || !out_p.exists()) {
                let suggested = suggest_kit_output_dir_multi(&all_search_dirs, &valid_dirs);
                prefs.output_dir = suggested.display().to_string();
                output_was_auto = true;
            }
        }

        let initial_out_exists = is_existing_kit(Path::new(prefs.output_dir.trim()));
        let initial_out_str = prefs.output_dir.clone();

        let enabled_categories: HashSet<String> = DRUM_CATEGORIES
            .iter()
            .map(|s| (*s).to_string())
            .collect();

        let mut app = Self {
            prefs,
            theme,
            output_was_auto,
            auto_fl_dirs: auto_fl.search_dirs,
            output_kit_exists: initial_out_exists,
            last_kit_check: Instant::now(),
            last_kit_check_path: initial_out_str,
            hwnd_raw: 0,
            window_revealed: false,
            startup_frames: 0,
            glass_applied: false,
            theme_applied: false,
            last_focused: true,
            wallpaper_sig: None,
            wallpaper_avg_srgb: None,
            wallpaper_rx: None,
            last_wp_poll: Instant::now() - Duration::from_secs(10),
            sidebar_width: 268.0,
            options_open: false,
            options_opened_this_frame: false,
            options_anchor: Pos2::new(280.0, 48.0),
            folders_open: false,
            folders_opened_this_frame: false,
            folders_anchor: Pos2::new(280.0, 48.0),
            date_open: false,
            date_opened_this_frame: false,
            date_anchor: Pos2::new(430.0, 48.0),
            main_pane_rect: Rect::NOTHING,
            enabled_categories,
            active_category_filter: None,
            active_style_filter: None,
            new_edm_keyword: String::new(),
            scanning: false,
            scan_rx: None,
            building: false,
            build_rx: None,
            scan_options_dirty: false,
            analysis: None,
            last_scan_ms: None,
            selected_keys: HashSet::new(),
            manual_override: false,
            inspected_key: None,
            search_query: String::new(),
            show_selected_only: false,
            audio: AudioPlayer::new(),
            waveforms: WaveformCache::new(),
            feedback: None,
        };

        if auto_scan_on_start {
            app.start_scan(Some(&cc.egui_ctx));
        }

        app
    }

    fn combined_search_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self
            .prefs
            .extra_search_dirs
            .iter()
            .map(PathBuf::from)
            .collect();
        dirs.extend(self.auto_fl_dirs.iter().cloned());
        dirs
    }

    fn refresh_existing_kit_flag(&mut self, force: bool) {
        let cur = self.prefs.output_dir.trim();
        if force
            || cur != self.last_kit_check_path
            || self.last_kit_check.elapsed() >= Duration::from_millis(1200)
        {
            self.output_kit_exists = !cur.is_empty() && is_existing_kit(Path::new(cur));
            self.last_kit_check_path = cur.to_string();
            self.last_kit_check = Instant::now();
        }
    }

    fn set_ui_scale(&mut self, scale: f32, ctx: &egui::Context) {
        let snapped = ((scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX) / 0.05).round() * 0.05)
            .clamp(UI_SCALE_MIN, UI_SCALE_MAX);
        self.theme.ui_scale = snapped;
        self.prefs.ui_scale_override = Some(snapped);
        ctx.set_zoom_factor(snapped);
        ctx.request_repaint();
    }

    fn sync_glass_backdrop(&mut self) {
        if self.hwnd_raw == 0 {
            return;
        }
        glass::enforce_frameless_window(self.hwnd_raw);
        glass::apply_liquid_glass(self.hwnd_raw, self.theme.colors.is_dark());
        self.glass_applied = true;
    }

    fn maybe_refresh_wallpaper(&mut self, ctx: &egui::Context, force: bool) {
        if !self.theme.liquid_glass {
            return;
        }
        if let Some(ref rx) = self.wallpaper_rx
            && let Ok(res) = rx.try_recv()
        {
            self.wallpaper_rx = None;
            if let Some(wp) = res {
                self.wallpaper_sig = Some(wp.signature.clone());
                self.wallpaper_avg_srgb = Some(wp.avg_srgb);
                liquid_glass_gl::set_wallpaper(Arc::new(wp));
                ctx.request_repaint();
            }
        }

        let dirty = glass::take_wallpaper_dirty();
        let poll_due = self.last_wp_poll.elapsed() >= Duration::from_secs(2);
        if !force && !dirty && !poll_due {
            return;
        }
        self.last_wp_poll = Instant::now();
        if self.wallpaper_rx.is_some() {
            return;
        }

        let Some(sig) = glass::current_wallpaper_signature() else {
            return;
        };
        if !force && self.wallpaper_sig.as_ref() == Some(&sig) {
            return;
        }

        let (tx, rx) = mpsc::channel();
        self.wallpaper_rx = Some(rx);
        let ctx_bg = ctx.clone();
        thread::Builder::new()
            .name("essentialkit-wp".to_string())
            .spawn(move || {
                let decoded = glass::load_wallpaper_rgba(sig);
                let _ = tx.send(decoded);
                ctx_bg.request_repaint();
            })
            .ok();
    }

    fn reload_openexplorer_theme(&mut self, ctx: &egui::Context) {
        let mut fresh = load_openexplorer_theme();
        self.prefs.liquid_glass_override = None;
        self.prefs.glass_opacity_override = None;
        fresh.ui_scale = self.theme.ui_scale;
        install_openexplorer_fonts(ctx, &fresh.font_name);
        self.theme = fresh;
        apply_openexplorer_visuals(ctx, &self.theme, self.last_focused);
        self.sync_glass_backdrop();
        self.maybe_refresh_wallpaper(ctx, true);
    }

    fn configured_flp_dirs(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        let raw_list: Vec<&str> = if self.prefs.flp_dirs.is_empty() {
            if self.prefs.flp_dir.trim().is_empty() {
                Vec::new()
            } else {
                vec![self.prefs.flp_dir.trim()]
            }
        } else {
            self.prefs
                .flp_dirs
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect()
        };
        for s in raw_list {
            let key = s.to_lowercase();
            if seen.insert(key) {
                out.push(PathBuf::from(s));
            }
        }
        out
    }

    fn sync_auto_output_dir(&mut self) {
        let dirs = self.configured_flp_dirs();
        if dirs.is_empty() {
            return;
        }
        if self.output_was_auto || self.prefs.output_dir.trim().is_empty() {
            let suggested = suggest_kit_output_dir_multi(&self.combined_search_dirs(), &dirs);
            self.prefs.output_dir = suggested.display().to_string();
            self.output_was_auto = true;
            self.refresh_existing_kit_flag(true);
        }
    }

    fn set_flp_dirs(&mut self, dirs: Vec<PathBuf>) {
        let mut deduped = Vec::new();
        let mut seen = HashSet::new();
        for d in dirs {
            let s = d.display().to_string();
            let k = s.to_lowercase();
            if !s.trim().is_empty() && seen.insert(k) {
                deduped.push(s);
            }
        }
        self.prefs.flp_dirs = deduped;
        self.prefs.flp_dir = self.prefs.flp_dirs.first().cloned().unwrap_or_default();
        self.sync_auto_output_dir();
        self.scan_options_dirty = false;
    }

    fn add_flp_dirs(&mut self, dirs: Vec<PathBuf>) {
        // Ensure any typed single path is preserved before appending
        if self.prefs.flp_dirs.is_empty() && !self.prefs.flp_dir.trim().is_empty() {
            self.prefs.flp_dirs.push(self.prefs.flp_dir.trim().to_string());
        }
        let mut seen: HashSet<String> = self
            .prefs
            .flp_dirs
            .iter()
            .map(|s| s.trim().to_lowercase())
            .collect();
        for d in dirs {
            let s = d.display().to_string();
            let k = s.to_lowercase();
            if !s.trim().is_empty() && seen.insert(k) {
                self.prefs.flp_dirs.push(s);
            }
        }
        self.prefs.flp_dir = self.prefs.flp_dirs.first().cloned().unwrap_or_default();
        self.sync_auto_output_dir();
        self.scan_options_dirty = false;
    }

    fn remove_flp_dir(&mut self, idx: usize) {
        if idx < self.prefs.flp_dirs.len() {
            self.prefs.flp_dirs.remove(idx);
            self.prefs.flp_dir = self.prefs.flp_dirs.first().cloned().unwrap_or_default();
            self.sync_auto_output_dir();
            if self.analysis.is_some() {
                self.scan_options_dirty = true;
            }
        }
    }

    fn effective_date_bounds(&self) -> Result<(Option<SimpleDate>, Option<SimpleDate>), String> {
        match self.prefs.date_preset {
            DatePreset::AllTime => Ok((None, None)),
            DatePreset::Last30Days => Ok((Some(SimpleDate::days_ago(30)), None)),
            DatePreset::Last90Days => Ok((Some(SimpleDate::days_ago(90)), None)),
            DatePreset::Last6Months => Ok((Some(SimpleDate::days_ago(182)), None)),
            DatePreset::LastYear => Ok((Some(SimpleDate::days_ago(365)), None)),
            DatePreset::ThisYear => {
                let y = SimpleDate::today_utc().year;
                Ok((SimpleDate::new(y, 1, 1), None))
            }
            DatePreset::Custom => {
                let since = if self.prefs.date_since.trim().is_empty() {
                    None
                } else {
                    Some(SimpleDate::parse(&self.prefs.date_since)?)
                };
                let until = if self.prefs.date_until.trim().is_empty() {
                    None
                } else {
                    Some(SimpleDate::parse_upper(&self.prefs.date_until)?)
                };
                if let (Some(s), Some(u)) = (since, until)
                    && s > u
                {
                    return Err(format!("Start date ({s}) is after end date ({u})."));
                }
                Ok((since, until))
            }
        }
    }

    fn is_date_filter_active(&self) -> bool {
        match self.prefs.date_preset {
            DatePreset::AllTime => false,
            DatePreset::Custom => {
                !self.prefs.date_since.trim().is_empty() || !self.prefs.date_until.trim().is_empty()
            }
            _ => true,
        }
    }

    fn date_filter_short_label(&self) -> String {
        match self.prefs.date_preset {
            DatePreset::AllTime => String::new(),
            DatePreset::ThisYear => format!("{}", SimpleDate::today_utc().year),
            DatePreset::Custom => {
                let s = self.prefs.date_since.trim();
                let u = self.prefs.date_until.trim();
                match (s.is_empty(), u.is_empty()) {
                    (false, true) => format!("{s}+"),
                    (true, false) => format!("≤{u}"),
                    (false, false) => format!("{s}.."),
                    (true, true) => String::new(),
                }
            }
            other => other.short_badge().to_string(),
        }
    }

    fn start_scan(&mut self, ctx: Option<&egui::Context>) {
        let flp_dirs = self.configured_flp_dirs();
        if flp_dirs.is_empty() {
            self.feedback = Some(BuildFeedback::Error(
                "Choose at least one FLP folder first.".to_string(),
            ));
            return;
        }
        let missing: Vec<String> = flp_dirs
            .iter()
            .filter(|d| !d.is_dir())
            .map(|d| d.display().to_string())
            .collect();
        if !missing.is_empty() {
            self.feedback = Some(BuildFeedback::Error(format!(
                "Folder not found: {}",
                missing[0]
            )));
            return;
        }

        let (date_since, date_until) = match self.effective_date_bounds() {
            Ok(bounds) => bounds,
            Err(err) => {
                self.feedback = Some(BuildFeedback::Error(err));
                return;
            }
        };

        if self.prefs.output_dir.trim().is_empty() {
            let suggested = suggest_kit_output_dir_multi(&self.combined_search_dirs(), &flp_dirs);
            self.prefs.output_dir = suggested.display().to_string();
            self.output_was_auto = true;
            self.refresh_existing_kit_flag(true);
        }

        let extensions = if self.prefs.all_audio {
            AUDIO_EXTENSIONS.iter().map(|e| (*e).to_string()).collect()
        } else {
            vec!["wav".to_string()]
        };

        let opts = AnalyzeOptions {
            search_dirs: self
                .prefs
                .extra_search_dirs
                .iter()
                .map(PathBuf::from)
                .collect(),
            auto_discover_fl: true,
            recursive: self.prefs.recursive,
            include_backups: self.prefs.include_backups,
            only_used: self.prefs.only_used,
            sampler_only: !self.prefs.include_audio_clips,
            extensions,
            extra_edm_keywords: self.prefs.extra_edm_keywords.clone(),
            date_since,
            date_until,
        };

        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.cloned();
        self.scanning = true;
        self.scan_rx = Some(rx);
        self.scan_options_dirty = false;
        self.feedback = None;

        thread::Builder::new()
            .name("essentialkit-scan".to_string())
            .spawn(move || {
                let started = Instant::now();
                let analysis = analyze_directories(&flp_dirs, &opts);
                let elapsed_ms = started.elapsed().as_millis();
                let _ = tx.send(ScanMessage {
                    analysis,
                    elapsed_ms,
                });
                if let Some(c) = ctx_bg {
                    c.request_repaint();
                }
            })
            .ok();
    }

    fn allowed_categories(&self) -> HashSet<String> {
        let mut allowed = self.enabled_categories.clone();
        if self.prefs.include_other {
            allowed.insert("Other".to_string());
        } else {
            allowed.remove("Other");
        }
        if self.prefs.include_loops {
            allowed.insert("Loops".to_string());
        } else {
            allowed.remove("Loops");
        }
        if self.prefs.include_melodic {
            allowed.insert("Melodic".to_string());
        } else {
            allowed.remove("Melodic");
        }
        allowed
    }

    fn max_project_uses_in_scan(&self) -> usize {
        self.analysis
            .as_ref()
            .and_then(|a| {
                a.samples
                    .iter()
                    .filter(|s| s.is_drum)
                    .map(|s| s.project_count)
                    .max()
            })
            .unwrap_or(10)
            .max(2)
    }

    fn recompute_auto_selection(&mut self) {
        self.selected_keys.clear();
        self.manual_override = false;

        let Some(ref analysis) = self.analysis else {
            return;
        };

        let allowed = self.allowed_categories();
        let min_uses = self.prefs.min_uses.max(1);

        // Select every resolved sound in enabled categories meeting the minimum-project threshold
        // (no arbitrary per-section hard cap).
        for s in &analysis.samples {
            if s.project_count >= min_uses
                && s.resolved_path.is_some()
                && allowed.contains(&s.category)
            {
                self.selected_keys.insert(s.key.clone());
            }
        }
    }

    fn export_preview_map(&self) -> HashMap<String, (String, String)> {
        let Some(ref analysis) = self.analysis else {
            return HashMap::new();
        };
        let selected: Vec<SampleStats> = analysis
            .samples
            .iter()
            .filter(|s| self.selected_keys.contains(&s.key) && s.resolved_path.is_some())
            .cloned()
            .collect();
        compute_export_preview_map(
            &selected,
            self.prefs.split_by_style,
            self.prefs.rename_sequential,
        )
    }

    fn start_build(&mut self, ctx: Option<&egui::Context>) {
        let Some(ref analysis) = self.analysis else {
            return;
        };

        let out_str = self.prefs.output_dir.trim();
        if out_str.is_empty() {
            self.feedback = Some(BuildFeedback::Error(
                "Choose an output folder first.".to_string(),
            ));
            return;
        }

        let selected_samples: Vec<SampleStats> = analysis
            .samples
            .iter()
            .filter(|s| self.selected_keys.contains(&s.key) && s.resolved_path.is_some())
            .cloned()
            .collect();

        if selected_samples.is_empty() {
            self.feedback = Some(BuildFeedback::Error(
                "No resolved sounds selected.".to_string(),
            ));
            return;
        }

        let analysis_clone = analysis.clone();
        let out_dir = PathBuf::from(out_str);
        let split_style = self.prefs.split_by_style;
        let rename_seq = self.prefs.rename_sequential;
        let clean = self.prefs.clean_output;
        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.cloned();

        self.building = true;
        self.build_rx = Some(rx);
        self.feedback = None;

        thread::Builder::new()
            .name("essentialkit-build".to_string())
            .spawn(move || {
                let res = build_drumkit_from_selection(
                    &analysis_clone,
                    &selected_samples,
                    &out_dir,
                    split_style,
                    rename_seq,
                    clean,
                    true,
                    true,
                )
                .map_err(|e| e.to_string());
                let _ = tx.send(BuildMessage { result: res });
                if let Some(c) = ctx_bg {
                    c.request_repaint();
                }
            })
            .ok();
    }

    fn poll_background_tasks(&mut self) {
        if let Some(ref rx) = self.scan_rx
            && let Ok(msg) = rx.try_recv()
        {
            self.scanning = false;
            self.scan_rx = None;
            self.last_scan_ms = Some(msg.elapsed_ms);

            let total = msg.analysis.total_flps_found;
            let skipped = msg.analysis.skipped_by_date;
            let max_uses = msg
                .analysis
                .samples
                .iter()
                .filter(|s| s.is_drum)
                .map(|s| s.project_count)
                .max()
                .unwrap_or(1);
            if self.prefs.min_uses > max_uses && max_uses > 0 {
                self.prefs.min_uses = max_uses;
            }
            self.analysis = Some(msg.analysis);
            self.inspected_key = None;
            self.recompute_auto_selection();
            self.refresh_existing_kit_flag(true);

            if total == 0 {
                if skipped > 0 {
                    self.feedback = Some(BuildFeedback::Error(format!(
                        "No FLPs in that date range ({skipped} outside range)."
                    )));
                } else {
                    self.feedback = Some(BuildFeedback::Error(
                        "No .flp files found in the selected folder(s).".to_string(),
                    ));
                }
            }
        }

        if let Some(ref rx) = self.build_rx
            && let Ok(msg) = rx.try_recv()
        {
            self.building = false;
            self.build_rx = None;
            match msg.result {
                Ok(build) => {
                    self.output_kit_exists = true;
                    self.feedback = Some(BuildFeedback::Built {
                        count: build.copied.len(),
                        was_update: build.was_update,
                        output_dir: build.output_dir,
                    });
                }
                Err(err) => {
                    self.feedback = Some(BuildFeedback::Error(err));
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let (dropped, shift_held) = ctx.input(|i| (i.raw.dropped_files.clone(), i.modifiers.shift));
        if dropped.is_empty() {
            return;
        }
        let mut dirs = Vec::new();
        for file in dropped {
            if let Some(path) = file.path {
                let target_dir = if path.is_dir() {
                    Some(path)
                } else {
                    path.parent().map(Path::to_path_buf)
                };
                if let Some(dir) = target_dir
                    && dir.is_dir()
                {
                    dirs.push(dir);
                }
            }
        }
        if !dirs.is_empty() {
            if shift_held && !self.configured_flp_dirs().is_empty() {
                self.add_flp_dirs(dirs);
            } else {
                self.set_flp_dirs(dirs);
            }
            self.start_scan(Some(ctx));
        }
    }

    fn handle_zoom_shortcuts(&mut self, ctx: &egui::Context) {
        let (zoom_in, zoom_out, zoom_reset) = ctx.input(|i| {
            let cmd = i.modifiers.command;
            (
                cmd && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals)),
                cmd && i.key_pressed(egui::Key::Minus),
                cmd && i.key_pressed(egui::Key::Num0),
            )
        });
        if zoom_in {
            self.set_ui_scale(self.theme.ui_scale + 0.05, ctx);
        } else if zoom_out {
            self.set_ui_scale(self.theme.ui_scale - 0.05, ctx);
        } else if zoom_reset {
            self.set_ui_scale(UI_SCALE_DEFAULT, ctx);
        }
    }

    // ── Floating Tahoe Liquid Glass Sidebar (Monochrome & Clean) ────────────
    fn render_sidebar(&mut self, ctx: &egui::Context) -> bool {
        let responsive_hide = ctx.screen_rect().width() < SIDEBAR_AUTO_HIDE_W;
        let effective_open = self.prefs.sidebar_open && !responsive_hide;

        let win_focused = ctx.input(|i| i.focused);
        let sb_slide =
            ctx.animate_bool_with_time(Id::new("ek_sidebar_slide"), effective_open, 0.18);
        if sb_slide < 0.01 {
            return false;
        }

        let ease = 1.0 - (1.0 - sb_slide).powi(3);
        let cur_sb_w = (self.sidebar_width * ease).max(1.0);
        let pull_dx = -(self.sidebar_width - cur_sb_w);

        let t = self.theme.colors.clone();
        let glass_on = self.theme.liquid_glass;
        let glass_opacity = self.theme.glass_opacity;
        let canvas_bg = self.theme.main_canvas_bg(self.wallpaper_avg_srgb);
        let font_sz = (self.theme.base_font_size() - 0.5).max(13.5);
        let row_h = (self.theme.row_height_px() + 4.0).max(32.0);
        let (active_pill, active_fg, hover_pill) = tahoe_sidebar_pill_colors(&t);
        let max_slider = self.max_project_uses_in_scan();

        let mono_ic = if t.is_dark() {
            Color32::from_white_alpha(222)
        } else {
            Color32::from_black_alpha(200)
        };

        let mut counts_total: HashMap<String, usize> = HashMap::new();
        let mut counts_selected: HashMap<String, usize> = HashMap::new();
        let mut trap_total = 0usize;
        let mut edm_total = 0usize;
        if let Some(ref analysis) = self.analysis {
            for s in &analysis.samples {
                if s.is_drum && s.project_count >= self.prefs.min_uses {
                    match s.style {
                        DrumStyle::Trap => trap_total += 1,
                        DrumStyle::Edm => edm_total += 1,
                    }
                }
                if let Some(sf) = self.active_style_filter
                    && s.style != sf
                {
                    continue;
                }
                *counts_total.entry(s.category.clone()).or_insert(0) += 1;
                if s.project_count >= self.prefs.min_uses && self.selected_keys.contains(&s.key) {
                    *counts_selected.entry(s.category.clone()).or_insert(0) += 1;
                }
            }
        }

        let mut visible_cats: Vec<String> =
            DRUM_CATEGORIES.iter().map(|s| (*s).to_string()).collect();
        if self.prefs.include_other {
            visible_cats.push("Other".to_string());
        }
        if self.prefs.include_loops {
            visible_cats.push("Loops".to_string());
        }
        if self.prefs.include_melodic {
            visible_cats.push("Melodic".to_string());
        }

        let sb_outer_fill = if glass_on { canvas_bg } else { t.surface };

        egui::SidePanel::left("ek_sidebar")
            .resizable(false)
            .show_separator_line(false)
            .exact_width(cur_sb_w)
            .frame(egui::Frame::new().fill(sb_outer_fill).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                let panel_clip = ui.max_rect();
                ui.set_clip_rect(panel_clip);

                let (full_inner, child_clip) = if glass_on {
                    let glass_rect = Rect::from_min_max(
                        Pos2::new(panel_clip.left() + pull_dx + 10.0, panel_clip.top() + 10.0),
                        Pos2::new(
                            (panel_clip.left() + pull_dx + self.sidebar_width - 4.0)
                                .max(panel_clip.left() + pull_dx + 64.0),
                            (panel_clip.bottom() - 10.0).max(panel_clip.top() + 48.0),
                        ),
                    );
                    liquid_glass_gl::paint_gpu_liquid_glass_panel(
                        ui.painter(),
                        glass_rect,
                        GlassDrawParams::sidebar(14.0, t.is_dark(), glass_opacity, t.surface),
                    );
                    let inner = Rect::from_min_max(
                        Pos2::new(glass_rect.left() + 12.0, glass_rect.top() + 10.0),
                        Pos2::new(
                            (glass_rect.right() - 8.0).max(glass_rect.left() + 80.0),
                            (glass_rect.bottom() - 12.0).max(glass_rect.top() + 40.0),
                        ),
                    );
                    (inner, inner.intersect(panel_clip))
                } else {
                    let inner = Rect::from_min_size(
                        Pos2::new(panel_clip.left() + pull_dx + 12.0, panel_clip.top() + 10.0),
                        Vec2::new(
                            (self.sidebar_width - 24.0).max(160.0),
                            (panel_clip.height() - 20.0).max(40.0),
                        ),
                    );
                    (inner, panel_clip)
                };

                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(full_inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                child.set_clip_rect(child_clip);
                let ui = &mut child;

                // ── Sidebar Top Row: Traffic Lights + Drag Zone + [⚙] [◫] ──
                ui.horizontal(|ui| {
                    ui.set_height(28.0);
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(4.0);
                    ui_widgets::draw_macos_traffic_lights(
                        ui,
                        Id::new("sb_traffic_lights"),
                        t.is_dark(),
                        win_focused,
                        28.0,
                    );

                    let right_group_w = 58.0;
                    let drag_w = (ui.available_width() - right_group_w).max(0.0);
                    if drag_w > 2.0 {
                        let (_, drag_rect) = ui.allocate_space(Vec2::new(drag_w, 28.0));
                        ui_widgets::handle_window_drag_zone(
                            ui,
                            ctx,
                            drag_rect,
                            Id::new("sb_header_drag"),
                        );
                    }

                    // Options [⚙]
                    let (gear_r, gear_resp) =
                        ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
                    let g_hov = ctx.animate_bool_with_time(
                        Id::new("sb_gear_hov"),
                        self.options_open || gear_resp.hovered(),
                        0.09,
                    );
                    if g_hov > 0.01 {
                        ui_widgets::paint_squircle_filled(
                            ui.painter(),
                            gear_r,
                            7.0,
                            hover_pill.gamma_multiply(g_hov),
                        );
                    }
                    paint_sf(
                        ui.painter(),
                        SfSymbol::Gearshape,
                        Rect::from_center_size(gear_r.center(), Vec2::splat(16.5)),
                        if self.options_open {
                            t.icon_tint
                        } else if gear_resp.hovered() {
                            t.text
                        } else {
                            mono_ic
                        },
                    );
                    if gear_resp.clicked() {
                        self.options_open = !self.options_open;
                        if self.options_open {
                            self.options_opened_this_frame = true;
                            self.folders_open = false;
                            self.date_open = false;
                        }
                        self.options_anchor = Pos2::new(gear_r.right() + 10.0, gear_r.top());
                    }
                    gear_resp.on_hover_text("Settings & Kit Options");

                    ui.add_space(2.0);

                    // Collapse Sidebar [◫]
                    let (sb_r, sb_resp) =
                        ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
                    let s_hov =
                        ctx.animate_bool_with_time(Id::new("sb_tog_hov"), sb_resp.hovered(), 0.09);
                    if s_hov > 0.01 {
                        ui_widgets::paint_squircle_filled(
                            ui.painter(),
                            sb_r,
                            7.0,
                            hover_pill.gamma_multiply(s_hov),
                        );
                    }
                    paint_sf(
                        ui.painter(),
                        SfSymbol::SidebarLeft,
                        Rect::from_center_size(sb_r.center(), Vec2::splat(17.5)),
                        if sb_resp.hovered() { t.text } else { mono_ic },
                    );
                    if sb_resp.clicked() {
                        self.prefs.sidebar_open = false;
                    }
                    sb_resp.on_hover_text("Hide Sidebar");
                });

                ui.add_space(14.0);

                // ── Monochrome Segmented Style Filter (All | Trap | EDM) ────
                ui.horizontal(|ui| {
                    ui.add_space(2.0);
                    let total_w = (ui.available_width() - 8.0).max(150.0);
                    let gap = 4.0;
                    let pill_w = (total_w - gap * 2.0) / 3.0;
                    ui.spacing_mut().item_spacing.x = gap;

                    let items: &[(Option<DrumStyle>, String)] = &[
                        (None, "All".to_string()),
                        (
                            Some(DrumStyle::Trap),
                            if trap_total > 0 {
                                format!("Trap {trap_total}")
                            } else {
                                "Trap".to_string()
                            },
                        ),
                        (
                            Some(DrumStyle::Edm),
                            if edm_total > 0 {
                                format!("EDM {edm_total}")
                            } else {
                                "EDM".to_string()
                            },
                        ),
                    ];
                    for (style_opt, label) in items {
                        let active = self.active_style_filter == *style_opt;
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(pill_w, 27.0), egui::Sense::click());
                        let fill = if active {
                            active_pill
                        } else if resp.hovered() {
                            hover_pill
                        } else if t.is_dark() {
                            Color32::from_white_alpha(12)
                        } else {
                            Color32::from_black_alpha(10)
                        };
                        ui_widgets::paint_squircle_filled(ui.painter(), r, 7.0, fill);
                        ui.painter().text(
                            r.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            FontId::proportional(11.5),
                            if active { active_fg } else { t.text },
                        );
                        if resp.clicked() {
                            self.active_style_filter = *style_opt;
                        }
                    }
                });

                ui.add_space(14.0);

                // ── Minimum Projects Used Slider (replaces hard per-section cap) ──
                let mut selection_changed = false;
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Min projects")
                            .size(11.5)
                            .strong()
                            .color(t.secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        ui.label(
                            RichText::new(format!("{}+", self.prefs.min_uses))
                                .size(12.0)
                                .strong()
                                .color(t.text),
                        );
                    });
                });
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.add_space(2.0);
                    let slider_w = (ui.available_width() - 10.0).max(140.0);
                    let mut min_f = (self.prefs.min_uses.clamp(1, max_slider)) as f32;
                    let resp = ui_widgets::draw_fp_slider(
                        ui,
                        &mut min_f,
                        1.0..=(max_slider as f32),
                        slider_w,
                        t.icon_tint,
                        if t.is_dark() {
                            Color32::from_white_alpha(26)
                        } else {
                            Color32::from_black_alpha(22)
                        },
                    );
                    if resp.changed() {
                        let new_min = (min_f.round() as usize).clamp(1, max_slider);
                        if new_min != self.prefs.min_uses {
                            self.prefs.min_uses = new_min;
                            selection_changed = true;
                        }
                    }
                    resp.on_hover_text(
                        "Only include sounds used in at least this many FL Studio projects",
                    );
                });

                ui.add_space(14.0);

                // ── Categories Header ───────────────────────────────────────
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("Categories")
                            .size(11.5)
                            .strong()
                            .color(t.secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("None").size(11.0).color(t.secondary),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            self.enabled_categories.clear();
                            selection_changed = true;
                        }
                        ui.label(RichText::new("·").size(11.0).color(t.secondary));
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("All").size(11.0).color(t.secondary),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            for &c in DRUM_CATEGORIES {
                                self.enabled_categories.insert(c.to_string());
                            }
                            selection_changed = true;
                        }
                    });
                });
                ui.add_space(6.0);

                // ── Scrollable Monochrome Categories List ───────────────────
                let sb_scroll_id = Id::new("ek_sb_cat_scroll");
                let sb_area = egui::ScrollArea::vertical()
                    .id_salt(sb_scroll_id)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;

                        let is_all = self.active_category_filter.is_none();
                        let (all_r, all_resp) = ui.allocate_exact_size(
                            Vec2::new((ui.available_width() - PANEL_SB_GUTTER).max(120.0), row_h),
                            egui::Sense::click(),
                        );
                        if is_all {
                            ui_widgets::paint_squircle_filled(ui.painter(), all_r, 8.0, active_pill);
                        } else if all_resp.hovered() {
                            ui_widgets::paint_squircle_filled(ui.painter(), all_r, 8.0, hover_pill);
                        }
                        let ic_rect = Rect::from_center_size(
                            Pos2::new(all_r.left() + 16.0, all_r.center().y),
                            Vec2::splat(15.5),
                        );
                        paint_sf(
                            ui.painter(),
                            SfSymbol::SquareStack3dUp,
                            ic_rect,
                            if is_all { active_fg } else { mono_ic },
                        );
                        ui.painter().text(
                            Pos2::new(all_r.left() + 32.0, all_r.center().y),
                            egui::Align2::LEFT_CENTER,
                            "All Categories",
                            FontId::proportional(font_sz),
                            if is_all { active_fg } else { t.text },
                        );
                        let all_cnt: usize = counts_selected.values().sum();
                        ui.painter().text(
                            Pos2::new(all_r.right() - 10.0, all_r.center().y),
                            egui::Align2::RIGHT_CENTER,
                            format!("{all_cnt}"),
                            FontId::proportional(11.5),
                            if is_all {
                                active_fg.gamma_multiply(0.85)
                            } else {
                                t.secondary
                            },
                        );
                        if all_resp.clicked() {
                            self.active_category_filter = None;
                        }

                        ui.add_space(4.0);

                        for cat in &visible_cats {
                            let total = counts_total.get(cat).copied().unwrap_or(0);
                            let sel = counts_selected.get(cat).copied().unwrap_or(0);
                            let is_active =
                                self.active_category_filter.as_deref() == Some(cat.as_str());
                            let is_extra = matches!(cat.as_str(), "Other" | "Loops" | "Melodic");
                            let enabled = is_extra || self.enabled_categories.contains(cat);

                            let row_w = (ui.available_width() - PANEL_SB_GUTTER).max(120.0);
                            let (row_r, _) =
                                ui.allocate_exact_size(Vec2::new(row_w, row_h), egui::Sense::hover());

                            let cb_rect = Rect::from_center_size(
                                Pos2::new(row_r.left() + 15.0, row_r.center().y),
                                Vec2::splat(15.0),
                            );
                            let label_hit = Rect::from_min_max(
                                Pos2::new(cb_rect.right() + 4.0, row_r.top()),
                                row_r.max,
                            );

                            let cb_resp = if !is_extra {
                                Some(ui.interact(
                                    cb_rect.expand(3.0),
                                    Id::new(("sb_cat_cb", cat)),
                                    egui::Sense::click(),
                                ))
                            } else {
                                None
                            };
                            let lbl_resp = ui.interact(
                                label_hit,
                                Id::new(("sb_cat_lbl", cat)),
                                egui::Sense::click(),
                            );

                            if is_active {
                                ui_widgets::paint_squircle_filled(
                                    ui.painter(),
                                    row_r,
                                    8.0,
                                    active_pill,
                                );
                            } else if lbl_resp.hovered()
                                || cb_resp.as_ref().is_some_and(|r| r.hovered())
                            {
                                ui_widgets::paint_squircle_filled(
                                    ui.painter(),
                                    row_r,
                                    8.0,
                                    hover_pill,
                                );
                            }

                            if !is_extra {
                                ui_widgets::draw_checkbox(
                                    ui.painter(),
                                    cb_rect,
                                    enabled,
                                    if is_active {
                                        Color32::from_white_alpha(64)
                                    } else {
                                        t.icon_tint
                                    },
                                    if is_active {
                                        Color32::from_white_alpha(170)
                                    } else {
                                        t.secondary
                                    },
                                    Color32::WHITE,
                                );
                                if cb_resp.is_some_and(|r| r.clicked()) {
                                    if enabled {
                                        self.enabled_categories.remove(cat);
                                    } else {
                                        self.enabled_categories.insert(cat.clone());
                                    }
                                    selection_changed = true;
                                }
                            }

                            let text_col = if is_active {
                                active_fg
                            } else if !enabled || total == 0 {
                                t.secondary
                            } else {
                                t.text
                            };
                            ui.painter().text(
                                Pos2::new(row_r.left() + 32.0, row_r.center().y),
                                egui::Align2::LEFT_CENTER,
                                cat,
                                FontId::proportional(font_sz),
                                text_col,
                            );

                            let count_txt = if sel > 0 {
                                format!("{sel}/{total}")
                            } else {
                                format!("{total}")
                            };
                            ui.painter().text(
                                Pos2::new(row_r.right() - 10.0, row_r.center().y),
                                egui::Align2::RIGHT_CENTER,
                                count_txt,
                                FontId::proportional(11.5),
                                if is_active {
                                    active_fg.gamma_multiply(0.85)
                                } else if sel > 0 {
                                    t.text.gamma_multiply(0.85)
                                } else {
                                    t.secondary
                                },
                            );

                            if lbl_resp.clicked() {
                                if is_active {
                                    self.active_category_filter = None;
                                } else {
                                    self.active_category_filter = Some(cat.clone());
                                }
                            }
                        }

                        ui.add_space(10.0);
                    });

                ui_widgets::paint_fpilot_scrollbar(
                    ui,
                    sb_area.inner_rect,
                    sb_area.content_size.y,
                    sb_area.state.offset.y,
                    sb_area.id,
                    true,
                );

                if selection_changed {
                    self.recompute_auto_selection();
                }
            });

        true
    }

    // ── Responsive Frameless Top Bar ────────────────────────────────────────
    fn render_top_bar(&mut self, ctx: &egui::Context, sidebar_visible: bool) {
        let win_focused = ctx.input(|i| i.focused);
        let t = self.theme.colors.clone();
        let canvas_bg = self.theme.main_canvas_bg(self.wallpaper_avg_srgb);
        let font_sz = (self.theme.base_font_size() - 0.6).max(13.0);
        let (_, _, hover_pill) = tahoe_sidebar_pill_colors(&t);
        let mono_ic = if t.is_dark() {
            Color32::from_white_alpha(222)
        } else {
            Color32::from_black_alpha(200)
        };
        let pill_bg = if t.is_dark() {
            Color32::from_rgba_unmultiplied(44, 44, 46, 215)
        } else {
            Color32::from_rgba_unmultiplied(236, 236, 240, 230)
        };
        let pill_stroke = Stroke::new(1.0, self.theme.glass_border(t.border));

        let can_scan = !self.scanning && !self.building;
        let sel_cnt = self.selected_keys.len();
        let can_build = !self.scanning && !self.building && sel_cnt > 0;
        let is_update = self.output_kit_exists;

        egui::TopBottomPanel::top("ek_top_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(canvas_bg)
                    .inner_margin(Margin {
                        left: 14,
                        right: 14,
                        top: 12,
                        bottom: 10,
                    }),
            )
            .show(ctx, |ui| {
                let avail_total = ui.available_width();
                let compact_two_row = avail_total < 690.0;
                let left_chrome_w = if !sidebar_visible { 130.0 } else { 0.0 };
                let date_active = self.is_date_filter_active();
                let date_short = self.date_filter_short_label();
                let date_btn_w = if date_active && avail_total >= 460.0 {
                    (28.0 + date_short.chars().count() as f32 * 6.8 + 12.0).clamp(58.0, 112.0)
                } else {
                    34.0
                };
                let build_btn_w = if is_update { 134.0 } else { 120.0 };
                let scan_btn_w = if avail_total < 440.0 { 34.0 } else { 82.0 };
                let actions_w = date_btn_w + scan_btn_w + build_btn_w + 20.0;

                // Row 1: [Chrome if sidebar hidden] + FLP Path (+ Output Path if wide) + Date + Scan + Build/Update
                ui.horizontal(|ui| {
                    ui.set_height(34.0);
                    ui.spacing_mut().item_spacing.x = 8.0;

                    if !sidebar_visible {
                        ui_widgets::draw_macos_traffic_lights(
                            ui,
                            Id::new("top_traffic_lights"),
                            t.is_dark(),
                            win_focused,
                            28.0,
                        );

                        let (sb_r, sb_resp) =
                            ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
                        if sb_resp.hovered() {
                            ui_widgets::paint_squircle_filled(ui.painter(), sb_r, 7.0, hover_pill);
                        }
                        paint_sf(
                            ui.painter(),
                            SfSymbol::SidebarLeft,
                            Rect::from_center_size(sb_r.center(), Vec2::splat(17.0)),
                            if sb_resp.hovered() { t.text } else { mono_ic },
                        );
                        if sb_resp.clicked() {
                            self.prefs.sidebar_open = !self.prefs.sidebar_open;
                        }
                        sb_resp.on_hover_text("Toggle Sidebar");

                        let (gear_r, gear_resp) =
                            ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::click());
                        if gear_resp.hovered() || self.options_open {
                            ui_widgets::paint_squircle_filled(ui.painter(), gear_r, 7.0, hover_pill);
                        }
                        paint_sf(
                            ui.painter(),
                            SfSymbol::Gearshape,
                            Rect::from_center_size(gear_r.center(), Vec2::splat(16.0)),
                            if self.options_open { t.icon_tint } else { mono_ic },
                        );
                        if gear_resp.clicked() {
                            self.options_open = !self.options_open;
                            if self.options_open {
                                self.options_opened_this_frame = true;
                                self.folders_open = false;
                                self.date_open = false;
                            }
                            self.options_anchor = Pos2::new(gear_r.left(), gear_r.bottom() + 8.0);
                        }
                        gear_resp.on_hover_text("Settings & Kit Options");
                    }

                    let paths_budget = (avail_total - left_chrome_w - actions_w - 12.0).max(110.0);
                    let (flp_w, out_w_opt) = if compact_two_row {
                        (paths_budget, None)
                    } else {
                        let gap = 6.0;
                        let fw = ((paths_budget - gap) * 0.50).max(130.0);
                        let ow = (paths_budget - gap - fw).max(130.0);
                        (fw, Some(ow))
                    };

                    // FLP Folder(s) Pill
                    self.draw_flp_path_pill(
                        ui,
                        ctx,
                        flp_w,
                        font_sz,
                        pill_bg,
                        pill_stroke,
                        hover_pill,
                        &t,
                    );

                    // Output Kit Path Pill (inline on wide windows)
                    if let Some(ow) = out_w_opt {
                        self.draw_output_path_pill(
                            ui,
                            ow,
                            font_sz,
                            pill_bg,
                            pill_stroke,
                            hover_pill,
                            &t,
                        );
                    }

                    // Date Filter Pill
                    let (dt_r, dt_resp) =
                        ui.allocate_exact_size(Vec2::new(date_btn_w, 34.0), egui::Sense::click());
                    let dt_fill = if date_active || self.date_open {
                        Color32::from_rgba_unmultiplied(
                            t.icon_tint.r(),
                            t.icon_tint.g(),
                            t.icon_tint.b(),
                            if dt_resp.hovered() { 64 } else { 44 },
                        )
                    } else if dt_resp.hovered() {
                        t.foreground
                    } else {
                        pill_bg
                    };
                    let dt_stroke = if date_active || self.date_open {
                        Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(
                                t.icon_tint.r(),
                                t.icon_tint.g(),
                                t.icon_tint.b(),
                                155,
                            ),
                        )
                    } else {
                        pill_stroke
                    };
                    ui_widgets::paint_squircle_filled(ui.painter(), dt_r, 8.5, dt_fill);
                    ui_widgets::paint_squircle_stroke(ui.painter(), dt_r, 8.5, dt_stroke);
                    let dt_ic_col = if date_active || self.date_open {
                        t.icon_tint
                    } else if dt_resp.hovered() {
                        t.text
                    } else {
                        mono_ic
                    };
                    if date_btn_w <= 34.0 {
                        paint_sf(
                            ui.painter(),
                            SfSymbol::Clock,
                            Rect::from_center_size(dt_r.center(), Vec2::splat(14.5)),
                            dt_ic_col,
                        );
                    } else {
                        paint_sf(
                            ui.painter(),
                            SfSymbol::Clock,
                            Rect::from_center_size(
                                Pos2::new(dt_r.left() + 14.0, dt_r.center().y),
                                Vec2::splat(13.5),
                            ),
                            dt_ic_col,
                        );
                        ui.painter().text(
                            Pos2::new(dt_r.left() + 26.0, dt_r.center().y),
                            egui::Align2::LEFT_CENTER,
                            &date_short,
                            FontId::proportional(font_sz - 1.0),
                            t.text,
                        );
                    }
                    if dt_resp.clicked() {
                        self.date_open = !self.date_open;
                        if self.date_open {
                            self.date_opened_this_frame = true;
                            self.options_open = false;
                            self.folders_open = false;
                        }
                        self.date_anchor = Pos2::new(dt_r.right() - 280.0, dt_r.bottom() + 8.0);
                    }
                    let dt_tip = if date_active {
                        format!("Date filter: {} (click to change)", self.prefs.date_preset.label())
                    } else {
                        "Filter FLPs by modified date".to_string()
                    };
                    dt_resp.on_hover_text(dt_tip);

                    // Scan Pill
                    let (scan_r, scan_resp) = ui.allocate_exact_size(
                        Vec2::new(scan_btn_w, 34.0),
                        if can_scan {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        },
                    );
                    let scan_fill = if self.scan_options_dirty {
                        Color32::from_rgba_unmultiplied(
                            t.icon_tint.r(),
                            t.icon_tint.g(),
                            t.icon_tint.b(),
                            46,
                        )
                    } else if scan_resp.hovered() && can_scan {
                        t.foreground
                    } else {
                        pill_bg
                    };
                    ui_widgets::paint_squircle_filled(ui.painter(), scan_r, 8.5, scan_fill);
                    ui_widgets::paint_squircle_stroke(ui.painter(), scan_r, 8.5, pill_stroke);
                    if scan_btn_w <= 36.0 {
                        paint_sf(
                            ui.painter(),
                            SfSymbol::ArrowTrianglehead2Clockwise,
                            Rect::from_center_size(scan_r.center(), Vec2::splat(14.0)),
                            if self.scan_options_dirty {
                                t.icon_tint
                            } else {
                                t.text
                            },
                        );
                    } else {
                        paint_sf(
                            ui.painter(),
                            SfSymbol::ArrowTrianglehead2Clockwise,
                            Rect::from_center_size(
                                Pos2::new(scan_r.left() + 15.0, scan_r.center().y),
                                Vec2::splat(13.5),
                            ),
                            if self.scan_options_dirty {
                                t.icon_tint
                            } else {
                                t.text
                            },
                        );
                        let scan_lbl = if self.scanning {
                            "…"
                        } else if self.scan_options_dirty {
                            "Re-scan"
                        } else {
                            "Scan"
                        };
                        ui.painter().text(
                            Pos2::new(scan_r.left() + 27.0, scan_r.center().y),
                            egui::Align2::LEFT_CENTER,
                            scan_lbl,
                            FontId::proportional(font_sz),
                            t.text,
                        );
                    }
                    if scan_resp.clicked() && can_scan {
                        self.start_scan(Some(ctx));
                    }

                    // Primary Tahoe Blue Build / Update Kit Pill
                    let (bld_r, bld_resp) = ui.allocate_exact_size(
                        Vec2::new(build_btn_w, 34.0),
                        if can_build {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        },
                    );
                    let bld_fill = if !can_build {
                        t.surface
                    } else if bld_resp.hovered() {
                        t.outline_hover
                    } else {
                        t.icon_tint
                    };
                    ui_widgets::paint_squircle_filled(ui.painter(), bld_r, 8.5, bld_fill);
                    if !can_build {
                        ui_widgets::paint_squircle_stroke(ui.painter(), bld_r, 8.5, pill_stroke);
                    }
                    let bld_fg = if can_build { Color32::WHITE } else { t.secondary };
                    let bld_lbl = if self.building {
                        if is_update {
                            "Updating…".to_string()
                        } else {
                            "Building…".to_string()
                        }
                    } else if is_update {
                        format!("Update Kit ({sel_cnt})")
                    } else {
                        format!("Build Kit ({sel_cnt})")
                    };
                    ui.painter().text(
                        bld_r.center(),
                        egui::Align2::CENTER_CENTER,
                        bld_lbl,
                        FontId::proportional(font_sz),
                        bld_fg,
                    );
                    if bld_resp.clicked() && can_build {
                        self.start_build(Some(ctx));
                    }
                    if is_update {
                        bld_resp.on_hover_text(
                            "Existing kit detected — refreshes ranked sounds cleanly in place",
                        );
                    }
                });

                // Row 2 (compact/narrow windows): full-width Output Kit pill
                if compact_two_row {
                    ui.add_space(7.0);
                    ui.horizontal(|ui| {
                        ui.set_height(34.0);
                        let ow = (ui.available_width() - 2.0).max(120.0);
                        self.draw_output_path_pill(
                            ui,
                            ow,
                            font_sz,
                            pill_bg,
                            pill_stroke,
                            hover_pill,
                            &t,
                        );
                    });
                }
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_flp_path_pill(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        width: f32,
        font_sz: f32,
        pill_bg: Color32,
        pill_stroke: Stroke,
        hover_pill: Color32,
        t: &theme::ThemeColors,
    ) {
        let inner_w = (width - 18.0).max(76.0);
        let dir_count = self.prefs.flp_dirs.len();
        let multi = dir_count >= 2;

        let frame_resp = egui::Frame::new()
            .fill(pill_bg)
            .stroke(pill_stroke)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(9, 4))
            .show(ui, |ui| {
                ui.set_width(inner_w);
                ui.set_height(26.0);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;

                    // Left folder icon: open folder picker (single) or toggle multi-folder manager (multi)
                    let (ic_r, ic_resp) =
                        ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::click());
                    if ic_resp.hovered() {
                        ui_widgets::paint_squircle_filled(ui.painter(), ic_r, 5.0, hover_pill);
                    }
                    paint_sf(
                        ui.painter(),
                        SfSymbol::Folder,
                        Rect::from_center_size(ic_r.center(), Vec2::splat(15.5)),
                        t.icon_tint,
                    );
                    if ic_resp.clicked() {
                        if multi {
                            self.folders_open = !self.folders_open;
                            if self.folders_open {
                                self.folders_opened_this_frame = true;
                                self.options_open = false;
                                self.date_open = false;
                            }
                        } else {
                            let mut dlg =
                                rfd::FileDialog::new().set_title("Select FLP Folder(s)");
                            if Path::new(self.prefs.flp_dir.trim()).is_dir() {
                                dlg = dlg.set_directory(self.prefs.flp_dir.trim());
                            }
                            if let Some(folders) = dlg.pick_folders()
                                && !folders.is_empty()
                            {
                                self.set_flp_dirs(folders);
                                self.start_scan(Some(ctx));
                            }
                        }
                    }
                    ic_resp.on_hover_text(if multi {
                        "Manage FLP folders"
                    } else {
                        "Browse FLP folder(s)"
                    });

                    // Middle: either single-folder editable TextEdit or multi-folder clickable summary
                    let mid_w = (inner_w - 50.0).max(36.0);
                    if multi {
                        let summary = format_multi_folder_summary(&self.prefs.flp_dirs);
                        let (sum_r, sum_resp) = ui.allocate_exact_size(
                            Vec2::new(mid_w, 22.0),
                            egui::Sense::click(),
                        );
                        if sum_resp.hovered() || self.folders_open {
                            ui_widgets::paint_squircle_filled(
                                ui.painter(),
                                sum_r,
                                5.0,
                                hover_pill,
                            );
                        }
                        let galley = layout_single_line_truncated(
                            ui.painter(),
                            &summary,
                            FontId::proportional(font_sz),
                            t.text,
                            (mid_w - 6.0).max(24.0),
                        );
                        ui.painter().galley(
                            Pos2::new(sum_r.left() + 3.0, sum_r.center().y - galley.size().y * 0.5),
                            galley,
                            t.text,
                        );
                        if sum_resp.clicked() {
                            self.folders_open = !self.folders_open;
                            if self.folders_open {
                                self.folders_opened_this_frame = true;
                                self.options_open = false;
                                self.date_open = false;
                            }
                        }
                        sum_resp.on_hover_text("Click to view, add, or remove FLP folders");
                    } else {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.prefs.flp_dir)
                                .id(Id::new("ek_flp_dir_edit"))
                                .frame(false)
                                .desired_width(mid_w)
                                .font(FontId::proportional(font_sz))
                                .hint_text(RichText::new("FLP folder(s)...").color(t.secondary)),
                        );
                        if resp.changed() {
                            let trimmed = self.prefs.flp_dir.trim();
                            if trimmed.is_empty() {
                                self.prefs.flp_dirs.clear();
                            } else {
                                self.prefs.flp_dirs = vec![trimmed.to_string()];
                            }
                            if self.output_was_auto {
                                let p = PathBuf::from(trimmed);
                                if p.is_dir() {
                                    self.sync_auto_output_dir();
                                }
                            }
                        }
                        if resp.lost_focus() && ctx.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.start_scan(Some(ctx));
                        }
                    }

                    // Right "+" button: add another FLP folder (multi-folder mode)
                    let (add_r, add_resp) =
                        ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::click());
                    if add_resp.hovered() {
                        ui_widgets::paint_squircle_filled(ui.painter(), add_r, 5.0, hover_pill);
                    }
                    paint_sf(
                        ui.painter(),
                        SfSymbol::Plus,
                        Rect::from_center_size(add_r.center(), Vec2::splat(11.5)),
                        if add_resp.hovered() {
                            t.text
                        } else {
                            t.secondary
                        },
                    );
                    if add_resp.clicked() {
                        let mut dlg =
                            rfd::FileDialog::new().set_title("Add FLP Folder(s) to Scan");
                        if let Some(first) = self.prefs.flp_dirs.first()
                            && Path::new(first.trim()).is_dir()
                        {
                            dlg = dlg.set_directory(first.trim());
                        }
                        if let Some(folders) = dlg.pick_folders()
                            && !folders.is_empty()
                        {
                            self.add_flp_dirs(folders);
                            self.start_scan(Some(ctx));
                        }
                    }
                    add_resp.on_hover_text("Add another FLP folder to scan together");
                });
            });

        if self.folders_opened_this_frame {
            self.folders_anchor = Pos2::new(
                frame_resp.response.rect.left(),
                frame_resp.response.rect.bottom() + 8.0,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_output_path_pill(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        font_sz: f32,
        pill_bg: Color32,
        pill_stroke: Stroke,
        hover_pill: Color32,
        t: &theme::ThemeColors,
    ) {
        let inner_w = (width - 18.0).max(60.0);
        egui::Frame::new()
            .fill(pill_bg)
            .stroke(pill_stroke)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(9, 4))
            .show(ui, |ui| {
                ui.set_width(inner_w);
                ui.set_height(26.0);
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (ic_r, ic_resp) =
                        ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::click());
                    if ic_resp.hovered() {
                        ui_widgets::paint_squircle_filled(ui.painter(), ic_r, 5.0, hover_pill);
                    }
                    paint_sf(
                        ui.painter(),
                        SfSymbol::SquareAndArrowDown,
                        Rect::from_center_size(ic_r.center(), Vec2::splat(15.0)),
                        t.secondary,
                    );
                    if ic_resp.clicked() {
                        let mut dlg =
                            rfd::FileDialog::new().set_title("Select Output Drumkit Folder");
                        if Path::new(self.prefs.output_dir.trim()).is_dir() {
                            dlg = dlg.set_directory(self.prefs.output_dir.trim());
                        } else if let Some(parent) = Path::new(self.prefs.output_dir.trim()).parent()
                            && parent.is_dir()
                        {
                            dlg = dlg.set_directory(parent);
                        }
                        if let Some(folder) = dlg.pick_folder() {
                            self.prefs.output_dir = folder.display().to_string();
                            self.output_was_auto = false;
                            self.refresh_existing_kit_flag(true);
                        }
                    }
                    ic_resp.on_hover_text("Browse output drumkit folder");

                    let out_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.prefs.output_dir)
                            .id(Id::new("ek_out_dir_edit"))
                            .frame(false)
                            .desired_width((inner_w - 28.0).max(40.0))
                            .font(FontId::proportional(font_sz))
                            .hint_text(RichText::new("Output drumkit folder...").color(t.secondary)),
                    );
                    if out_resp.changed() {
                        self.output_was_auto = false;
                        self.refresh_existing_kit_flag(true);
                    }
                });
            });
    }

    // ── Floating Right Liquid Glass Inspector (Monochrome) ──────────────────
    fn render_inspector(&mut self, ctx: &egui::Context) {
        // Hide right side inspector automatically on narrow windows so the list never crushes
        if ctx.screen_rect().width() < 680.0 {
            return;
        }

        let Some(inspected) = self.inspected_key.as_ref().and_then(|key| {
            self.analysis
                .as_ref()
                .and_then(|a| a.samples.iter().find(|s| &s.key == key))
                .cloned()
        }) else {
            return;
        };

        let t = self.theme.colors.clone();
        let glass_on = self.theme.liquid_glass;
        let glass_opacity = self.theme.glass_opacity;
        let canvas_bg = self.theme.main_canvas_bg(self.wallpaper_avg_srgb);
        let font_sz = (self.theme.base_font_size() - 0.5).max(13.0);
        let (_, _, hover_pill) = tahoe_sidebar_pill_colors(&t);
        let playing_info = self.audio.playing_progress();
        let is_playing = playing_info
            .as_ref()
            .is_some_and(|(k, _, _)| k == &inspected.key);

        let insp_outer_fill = if glass_on { canvas_bg } else { t.surface };
        let insp_w = 282.0;

        let export_map = self.export_preview_map();
        let export_preview = export_map.get(&inspected.key).cloned();
        let mut toggle_style_key: Option<String> = None;

        egui::SidePanel::right("ek_inspector")
            .resizable(false)
            .show_separator_line(false)
            .exact_width(insp_w)
            .frame(egui::Frame::new().fill(insp_outer_fill).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                let panel_clip = ui.max_rect();
                ui.set_clip_rect(panel_clip);

                let inner = if glass_on {
                    let glass_rect = Rect::from_min_max(
                        Pos2::new(panel_clip.left() + 4.0, panel_clip.top() + 10.0),
                        Pos2::new(panel_clip.right() - 10.0, panel_clip.bottom() - 10.0),
                    );
                    liquid_glass_gl::paint_gpu_liquid_glass_panel(
                        ui.painter(),
                        glass_rect,
                        GlassDrawParams::sidebar(14.0, t.is_dark(), glass_opacity, t.surface),
                    );
                    glass_rect.shrink2(Vec2::new(16.0, 14.0))
                } else {
                    panel_clip.shrink2(Vec2::new(14.0, 12.0))
                };

                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(inner)
                        .layout(Layout::top_down(Align::Min)),
                );
                child.set_clip_rect(inner.intersect(panel_clip));
                let ui = &mut child;

                // Header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Inspector")
                            .size(12.0)
                            .strong()
                            .color(t.secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (xr, xresp) =
                            ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::click());
                        if xresp.hovered() {
                            ui_widgets::paint_squircle_filled(ui.painter(), xr, 6.0, hover_pill);
                        }
                        paint_sf(
                            ui.painter(),
                            SfSymbol::Xmark,
                            Rect::from_center_size(xr.center(), Vec2::splat(13.0)),
                            t.secondary,
                        );
                        if xresp.clicked() {
                            self.inspected_key = None;
                        }
                    });
                });

                ui.add_space(12.0);

                // Interactive monochrome Waveform preview card
                let badge_w = ui.available_width();
                let (box_r, box_resp) =
                    ui.allocate_exact_size(Vec2::new(badge_w, 94.0), egui::Sense::click());
                ui_widgets::paint_squircle_filled(
                    ui.painter(),
                    box_r,
                    11.0,
                    if box_resp.hovered() && inspected.resolved_path.is_some() {
                        hover_pill
                    } else if t.is_dark() {
                        Color32::from_white_alpha(12)
                    } else {
                        Color32::from_black_alpha(10)
                    },
                );
                if let Some(ref p) = inspected.resolved_path {
                    let wf_state = self.waveforms.get_or_request(&inspected.key, p, ctx);
                    let progress = if let Some((_, elapsed, dec_dur)) = &playing_info
                        && is_playing
                    {
                        let dur = match &wf_state {
                            WaveformState::Ready(wf) => wf.duration_secs,
                            _ => dec_dur.unwrap_or(0.5),
                        }
                        .max(0.05);
                        Some((*elapsed / dur).clamp(0.0, 1.0))
                    } else {
                        None
                    };
                    let wf_rect = box_r.shrink2(Vec2::new(14.0, 18.0));
                    let bar_col = if t.is_dark() {
                        Color32::from_white_alpha(178)
                    } else {
                        Color32::from_black_alpha(165)
                    };
                    let base_col = if t.is_dark() {
                        Color32::from_white_alpha(45)
                    } else {
                        Color32::from_black_alpha(45)
                    };
                    paint_waveform(
                        ui.painter(),
                        wf_rect,
                        Some(&wf_state),
                        bar_col,
                        t.icon_tint,
                        base_col,
                        progress,
                    );
                    if let WaveformState::Ready(ref wf) = wf_state {
                        let dur_txt = if wf.duration_secs < 10.0 {
                            format!("{:.2}s", wf.duration_secs)
                        } else {
                            format!("{:.1}s", wf.duration_secs)
                        };
                        ui.painter().text(
                            Pos2::new(box_r.right() - 10.0, box_r.bottom() - 8.0),
                            egui::Align2::RIGHT_BOTTOM,
                            dur_txt,
                            FontId::proportional(10.5),
                            t.secondary,
                        );
                    }
                    paint_sf(
                        ui.painter(),
                        if is_playing {
                            SfSymbol::PauseFill
                        } else {
                            SfSymbol::PlayFill
                        },
                        Rect::from_center_size(
                            Pos2::new(box_r.left() + 14.0, box_r.top() + 14.0),
                            Vec2::splat(10.5),
                        ),
                        if is_playing {
                            t.icon_tint
                        } else {
                            t.secondary
                        },
                    );
                } else {
                    paint_sf(
                        ui.painter(),
                        SfSymbol::ExclamationmarkTriangle,
                        Rect::from_center_size(box_r.center(), Vec2::splat(28.0)),
                        t.warning,
                    );
                }
                if box_resp.clicked()
                    && let Some(ref p) = inspected.resolved_path
                {
                    if is_playing {
                        self.audio.stop();
                    } else {
                        self.audio.play(inspected.key.clone(), p);
                    }
                }
                if inspected.resolved_path.is_some() {
                    box_resp.on_hover_text(if is_playing {
                        "Click to stop"
                    } else {
                        "Click waveform to preview"
                    });
                }

                ui.add_space(12.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(&inspected.filename)
                            .size(font_sz + 0.5)
                            .strong()
                            .color(t.text),
                    )
                    .wrap(),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "{}  ·  {}  ·  {} project(s)",
                        inspected.style.as_str(),
                        inspected.category,
                        inspected.project_count
                    ))
                    .size(12.0)
                    .color(t.secondary),
                );

                ui.add_space(8.0);
                // Flip Trap <-> EDM button
                let target_style = match inspected.style {
                    DrumStyle::Trap => DrumStyle::Edm,
                    DrumStyle::Edm => DrumStyle::Trap,
                };
                let (sr, sresp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 26.0),
                    egui::Sense::click(),
                );
                ui_widgets::paint_squircle_filled(
                    ui.painter(),
                    sr,
                    7.0,
                    if sresp.hovered() {
                        hover_pill
                    } else {
                        Color32::from_white_alpha(12)
                    },
                );
                ui.painter().text(
                    sr.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("Move to {}", target_style.as_str()),
                    FontId::proportional(12.0),
                    t.text,
                );
                if sresp.clicked() {
                    toggle_style_key = Some(inspected.key.clone());
                }

                if let Some((_, ref rel_path)) = export_preview {
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("Exports As")
                            .size(11.0)
                            .strong()
                            .color(t.secondary),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(rel_path).size(12.0).color(t.text),
                        )
                        .wrap(),
                    );
                }

                ui.add_space(10.0);
                if let Some(ref p) = inspected.resolved_path {
                    ui.horizontal(|ui| {
                        let half_w = (ui.available_width() - 6.0) * 0.5;
                        let (pr, presp) =
                            ui.allocate_exact_size(Vec2::new(half_w, 28.0), egui::Sense::click());
                        ui_widgets::paint_squircle_filled(
                            ui.painter(),
                            pr,
                            7.5,
                            if presp.hovered() {
                                t.outline_hover
                            } else {
                                t.icon_tint
                            },
                        );
                        paint_sf(
                            ui.painter(),
                            if is_playing {
                                SfSymbol::PauseFill
                            } else {
                                SfSymbol::PlayFill
                            },
                            Rect::from_center_size(
                                Pos2::new(pr.left() + 18.0, pr.center().y),
                                Vec2::splat(12.5),
                            ),
                            Color32::WHITE,
                        );
                        ui.painter().text(
                            Pos2::new(pr.left() + 31.0, pr.center().y),
                            egui::Align2::LEFT_CENTER,
                            if is_playing { "Stop" } else { "Preview" },
                            FontId::proportional(12.5),
                            Color32::WHITE,
                        );
                        if presp.clicked() {
                            if is_playing {
                                self.audio.stop();
                            } else {
                                self.audio.play(inspected.key.clone(), p);
                            }
                        }

                        let (rr, rresp) =
                            ui.allocate_exact_size(Vec2::new(half_w, 28.0), egui::Sense::click());
                        ui_widgets::paint_squircle_filled(
                            ui.painter(),
                            rr,
                            7.5,
                            if rresp.hovered() {
                                hover_pill
                            } else {
                                Color32::from_white_alpha(14)
                            },
                        );
                        paint_sf(
                            ui.painter(),
                            SfSymbol::ArrowUpRightSquare,
                            Rect::from_center_size(
                                Pos2::new(rr.left() + 16.0, rr.center().y),
                                Vec2::splat(13.5),
                            ),
                            t.text,
                        );
                        ui.painter().text(
                            Pos2::new(rr.left() + 29.0, rr.center().y),
                            egui::Align2::LEFT_CENTER,
                            "Reveal",
                            FontId::proportional(12.5),
                            t.text,
                        );
                        if rresp.clicked() {
                            reveal_in_explorer(p);
                        }
                    });
                    ui.add_space(10.0);
                }

                ui.label(
                    RichText::new("Location")
                        .size(11.0)
                        .strong()
                        .color(t.secondary),
                );
                let path_str = inspected
                    .resolved_path
                    .as_ref()
                    .map(|p| shorten_home(p))
                    .or_else(|| inspected.raw_paths.first().cloned())
                    .unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(path_str).size(11.5).color(t.text)).wrap());

                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!("Used in {} Project(s)", inspected.projects.len()))
                        .size(11.0)
                        .strong()
                        .color(t.secondary),
                );
                ui.add_space(4.0);

                let sc_area = egui::ScrollArea::vertical()
                    .id_salt(Id::new("ek_insp_proj_scroll"))
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.set_max_width((ui.available_width() - PANEL_SB_GUTTER).max(100.0));
                        for proj in &inspected.projects {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("•  {proj}")).size(12.0).color(t.text),
                                )
                                .truncate(),
                            );
                        }
                        ui.add_space(6.0);
                    });

                ui_widgets::paint_fpilot_scrollbar(
                    ui,
                    sc_area.inner_rect,
                    sc_area.content_size.y,
                    sc_area.state.offset.y,
                    sc_area.id,
                    true,
                );
            });

        if let Some(key) = toggle_style_key
            && let Some(ref mut analysis) = self.analysis
            && let Some(sample) = analysis.samples.iter_mut().find(|s| s.key == key)
        {
            sample.style = match sample.style {
                DrumStyle::Trap => DrumStyle::Edm,
                DrumStyle::Edm => DrumStyle::Trap,
            };
        }
    }

    // ── Responsive Category-Ordered Sound List ──────────────────────────────
    fn build_display_rows(
        &self,
        export_map: &HashMap<String, (String, String)>,
    ) -> Vec<DisplayRow> {
        let Some(ref analysis) = self.analysis else {
            return Vec::new();
        };

        let query = self.search_query.trim().to_lowercase();
        let allowed_cats = self.allowed_categories();

        let matches_filter = |s: &SampleStats| -> bool {
            if s.project_count < self.prefs.min_uses {
                return false;
            }
            if let Some(sf) = self.active_style_filter
                && s.style != sf
            {
                return false;
            }
            if let Some(ref active) = self.active_category_filter {
                if &s.category != active {
                    return false;
                }
            } else if !allowed_cats.contains(&s.category) {
                return false;
            }
            if self.show_selected_only && !self.selected_keys.contains(&s.key) {
                return false;
            }
            if !self.prefs.show_missing && s.resolved_path.is_none() {
                return false;
            }
            if !query.is_empty() {
                let hit_name = s.filename.to_lowercase().contains(&query);
                let hit_cat = s.category.to_lowercase().contains(&query);
                let hit_style = s.style.as_str().to_lowercase().contains(&query);
                let hit_proj = s
                    .projects
                    .iter()
                    .any(|p| p.to_lowercase().contains(&query));
                let hit_export = export_map
                    .get(&s.key)
                    .is_some_and(|(en, _)| en.to_lowercase().contains(&query));
                if !hit_name && !hit_cat && !hit_style && !hit_proj && !hit_export {
                    return false;
                }
            }
            true
        };

        let mut rows = Vec::new();

        if self.prefs.split_by_style && self.active_style_filter.is_none() {
            let grouped = analysis.by_style_and_category(
                false,
                Some(&allowed_cats),
                None,
                self.prefs.min_uses,
                false,
            );
            for (style, cat, items) in grouped {
                let filtered: Vec<SampleStats> = items
                    .into_iter()
                    .filter(|s| matches_filter(s))
                    .cloned()
                    .collect();
                if filtered.is_empty() {
                    continue;
                }
                let show_header = self.active_category_filter.is_none() || self.prefs.split_by_style;
                if show_header {
                    rows.push(DisplayRow::Header {
                        title: format!("{style}  ·  {cat}"),
                        count: filtered.len(),
                    });
                }
                for s in filtered {
                    rows.push(DisplayRow::Sample(s));
                }
            }
        } else {
            let grouped = analysis.by_category(false, Some(&allowed_cats), self.prefs.min_uses, false);
            for (cat, items) in grouped {
                let filtered: Vec<SampleStats> = items
                    .into_iter()
                    .filter(|s| matches_filter(s))
                    .cloned()
                    .collect();
                if filtered.is_empty() {
                    continue;
                }
                if self.active_category_filter.is_none() {
                    rows.push(DisplayRow::Header {
                        title: cat,
                        count: filtered.len(),
                    });
                }
                for s in filtered {
                    rows.push(DisplayRow::Sample(s));
                }
            }
        }

        rows
    }

    fn render_main_pane(&mut self, ctx: &egui::Context) {
        let t = self.theme.colors.clone();
        let canvas_bg = self.theme.main_canvas_bg(self.wallpaper_avg_srgb);
        let font_sz = self.theme.base_font_size();
        let row_h = (self.theme.row_height_px() + 10.0).max(40.0);
        let playing_info = self.audio.playing_progress();
        let export_map = self.export_preview_map();
        let show_kit_name_col = self.prefs.rename_sequential;

        let central_resp = egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(canvas_bg)
                    .inner_margin(Margin {
                        left: 14,
                        right: 10,
                        top: 2,
                        bottom: 0,
                    }),
            )
            .show(ctx, |ui| {
                if self.scanning {
                    ui.centered_and_justified(|ui| {
                        ui.vertical_centered(|ui| {
                            ui.add(egui::Spinner::new().size(32.0).color(t.icon_tint));
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("Scanning FL Studio projects & indexing drums...")
                                    .size(font_sz)
                                    .color(t.text),
                            );
                        });
                    });
                    return;
                }

                if self.analysis.is_none() {
                    self.draw_empty_state(ui, ctx, &t, font_sz);
                    return;
                }

                let rows = self.build_display_rows(&export_map);

                // Strictly non-overlapping responsive column geometry with generous breathing room
                let avail_w = ui.available_width();
                let (hdr_rect, _) =
                    ui.allocate_exact_size(Vec2::new(avail_w, 30.0), egui::Sense::hover());

                let content_right = (hdr_rect.right() - MAIN_SB_GUTTER).max(hdr_rect.left() + 190.0);
                let table_right = (content_right - 10.0).max(hdr_rect.left() + 190.0);
                let name_x = hdr_rect.left() + 76.0;
                let proj_w = 70.0;
                let proj_right = table_right;

                // Decide which optional columns fit cleanly while keeping Sound legible (>= 145px)
                let avail_mid = (proj_right - proj_w - name_x).max(0.0);
                let wf_slot_w = 136.0; // 116px waveform + 20px gap
                let style_slot_w = 68.0; // 46px pill + 22px gap
                let kit_slot_w = 148.0; // 130px name + 18px gap

                let mut rem = avail_mid;
                let show_waveform = rem >= 145.0 + wf_slot_w;
                if show_waveform {
                    rem -= wf_slot_w;
                }
                let show_style = self.active_style_filter.is_none() && rem >= 165.0 + style_slot_w;
                if show_style {
                    rem -= style_slot_w;
                }
                let show_kit_name = show_kit_name_col && rem >= 185.0 + kit_slot_w;

                // Lay out columns right-to-left so left-to-right order is:
                // [Kit]  [Sound ...]  [Waveform]  [Export Name]  [Style]  [Projects]
                let mut cursor_right = proj_right - proj_w;
                let style_x = if show_style {
                    cursor_right -= style_slot_w;
                    Some(cursor_right)
                } else {
                    None
                };
                let kit_name_x = if show_kit_name {
                    cursor_right -= kit_slot_w;
                    Some(cursor_right)
                } else {
                    None
                };
                let waveform_x = if show_waveform {
                    cursor_right -= wf_slot_w;
                    Some(cursor_right)
                } else {
                    None
                };

                let name_right_bound = (cursor_right - 16.0).max(name_x + 80.0);

                // Details Header Row
                let hdr_font = FontId::proportional(11.5);
                ui.painter().text(
                    Pos2::new(hdr_rect.left() + 14.0, hdr_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Kit",
                    hdr_font.clone(),
                    t.secondary,
                );
                ui.painter().text(
                    Pos2::new(name_x, hdr_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    "Sound",
                    hdr_font.clone(),
                    t.secondary,
                );
                if let Some(wf_x) = waveform_x {
                    ui.painter().text(
                        Pos2::new(wf_x, hdr_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Waveform",
                        hdr_font.clone(),
                        t.secondary,
                    );
                }
                if let Some(kn_x) = kit_name_x {
                    ui.painter().text(
                        Pos2::new(kn_x, hdr_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Export Name",
                        hdr_font.clone(),
                        t.secondary,
                    );
                }
                if let Some(st_x) = style_x {
                    ui.painter().text(
                        Pos2::new(st_x, hdr_rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        "Style",
                        hdr_font.clone(),
                        t.secondary,
                    );
                }
                ui.painter().text(
                    Pos2::new(proj_right, hdr_rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    "Projects",
                    hdr_font,
                    t.secondary,
                );
                ui.painter().line_segment(
                    [
                        Pos2::new(hdr_rect.left(), hdr_rect.bottom()),
                        Pos2::new(content_right, hdr_rect.bottom()),
                    ],
                    Stroke::new(1.0, t.surface_separator),
                );

                ui.add_space(6.0);

                if rows.is_empty() {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new(
                                "No drum sounds match the current filter (try lowering Min projects).",
                            )
                            .size(font_sz)
                            .color(t.secondary),
                        );
                    });
                    return;
                }

                let scroll_id = Id::new("ek_main_table_scroll");
                let alt_fill = Color32::from_rgba_unmultiplied(
                    t.alternating_row.r(),
                    t.alternating_row.g(),
                    t.alternating_row.b(),
                    72,
                );
                let sel_fill = Color32::from_rgba_unmultiplied(
                    t.icon_tint.r(),
                    t.icon_tint.g(),
                    t.icon_tint.b(),
                    42,
                );
                let hov_fill = Color32::from_rgba_unmultiplied(
                    t.foreground.r(),
                    t.foreground.g(),
                    t.foreground.b(),
                    118,
                );
                let neutral_pill = if t.is_dark() {
                    Color32::from_white_alpha(15)
                } else {
                    Color32::from_black_alpha(12)
                };
                let wf_base_col = if t.is_dark() {
                    Color32::from_white_alpha(38)
                } else {
                    Color32::from_black_alpha(36)
                };

                let total_rows = rows.len();
                // IMPORTANT: Set `item_spacing.y = 0.0` BEFORE calling `show_rows` so egui's
                // virtual spacer height (`row_h + item_spacing.y`) matches every rendered row
                // identically and never jumps or flickers during scrolling!
                let sc_out = ui
                    .scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        egui::ScrollArea::vertical()
                            .id_salt(scroll_id)
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .auto_shrink([false, false])
                            .show_rows(ui, row_h, total_rows + 3, |ui, row_range| {
                                ui.spacing_mut().item_spacing.y = 0.0;
                                let row_w = (ui.available_width() - MAIN_SB_GUTTER).max(190.0);

                                for idx in row_range {
                                    if idx >= total_rows {
                                        ui.allocate_space(Vec2::new(row_w, row_h));
                                        continue;
                                    }

                                    match &rows[idx] {
                                        DisplayRow::Header { title, count } => {
                                            let (r, _) = ui.allocate_exact_size(
                                                Vec2::new(row_w, row_h),
                                                egui::Sense::hover(),
                                            );
                                            // Anchor near bottom of slot for clean open space between categories
                                            let y = r.bottom() - 13.0;
                                            ui.painter().text(
                                                Pos2::new(r.left() + 10.0, y),
                                                egui::Align2::LEFT_CENTER,
                                                format!("{title}  ({count})"),
                                                FontId::proportional(12.5),
                                                t.secondary,
                                            );
                                            ui.painter().line_segment(
                                                [
                                                    Pos2::new(r.left() + 10.0, r.bottom() - 2.0),
                                                    Pos2::new(table_right, r.bottom() - 2.0),
                                                ],
                                                Stroke::new(
                                                    1.0,
                                                    t.surface_separator.gamma_multiply(0.55),
                                                ),
                                            );
                                        }
                                        DisplayRow::Sample(sample) => {
                                            let is_resolved = sample.resolved_path.is_some();
                                            let is_selected = self.selected_keys.contains(&sample.key);
                                            let is_inspected = self.inspected_key.as_deref()
                                                == Some(sample.key.as_str());
                                            let is_playing = playing_info
                                                .as_ref()
                                                .is_some_and(|(k, _, _)| k == &sample.key);

                                            let (row_r, _) = ui.allocate_exact_size(
                                                Vec2::new(row_w, row_h),
                                                egui::Sense::hover(),
                                            );

                                            let cb_rect = Rect::from_center_size(
                                                Pos2::new(row_r.left() + 20.0, row_r.center().y),
                                                Vec2::splat(16.0),
                                            );
                                            let play_rect = Rect::from_center_size(
                                                Pos2::new(row_r.left() + 50.0, row_r.center().y),
                                                Vec2::splat(24.0),
                                            );
                                            let wf_rect_opt = waveform_x.map(|wx| {
                                                Rect::from_min_size(
                                                    Pos2::new(wx, row_r.center().y - 12.0),
                                                    Vec2::new(116.0, 24.0),
                                                )
                                            });

                                            let body_hit = Rect::from_min_max(
                                                Pos2::new(play_rect.right() + 4.0, row_r.top()),
                                                row_r.max,
                                            );
                                            // Register `body_resp` BEFORE `wf_resp` so clicking/hovering
                                            // directly on the waveform takes hit-test priority cleanly.
                                            let body_resp = ui.interact(
                                                body_hit,
                                                Id::new(("row_body", idx, &sample.key)),
                                                egui::Sense::click(),
                                            );
                                            let cb_resp = ui.interact(
                                                cb_rect.expand(3.0),
                                                Id::new(("row_cb", idx, &sample.key)),
                                                egui::Sense::click(),
                                            );
                                            let play_resp = ui.interact(
                                                play_rect,
                                                Id::new(("row_play", idx, &sample.key)),
                                                egui::Sense::click(),
                                            );
                                            let wf_resp = wf_rect_opt.map(|wr| {
                                                ui.interact(
                                                    wr.expand2(Vec2::new(4.0, 2.0)),
                                                    Id::new(("row_wf", idx, &sample.key)),
                                                    egui::Sense::click(),
                                                )
                                            });

                                            let row_hovered = body_resp.hovered()
                                                || cb_resp.hovered()
                                                || play_resp.hovered()
                                                || wf_resp.as_ref().is_some_and(|r| r.hovered());

                                            let card_r = row_r.shrink2(Vec2::new(2.0, 2.5));
                                            let bg = if is_inspected {
                                                Some(sel_fill)
                                            } else if row_hovered {
                                                Some(hov_fill)
                                            } else if self.theme.alternating_rows && idx % 2 == 1 {
                                                Some(alt_fill)
                                            } else {
                                                None
                                            };
                                            if let Some(fill) = bg {
                                                ui_widgets::paint_squircle_filled(
                                                    ui.painter(),
                                                    card_r,
                                                    8.5,
                                                    fill,
                                                );
                                            }
                                            if is_inspected {
                                                ui_widgets::paint_squircle_stroke(
                                                    ui.painter(),
                                                    card_r,
                                                    8.5,
                                                    Stroke::new(
                                                        1.0,
                                                        Color32::from_rgba_unmultiplied(
                                                            t.outline_selection.r(),
                                                            t.outline_selection.g(),
                                                            t.outline_selection.b(),
                                                            160,
                                                        ),
                                                    ),
                                                );
                                            }

                                            // 1. Checkbox
                                            ui_widgets::draw_checkbox(
                                                ui.painter(),
                                                cb_rect,
                                                is_selected && is_resolved,
                                                t.icon_tint,
                                                if is_resolved {
                                                    t.secondary
                                                } else {
                                                    t.secondary.gamma_multiply(0.35)
                                                },
                                                Color32::WHITE,
                                            );
                                            if is_resolved && cb_resp.clicked() {
                                                if is_selected {
                                                    self.selected_keys.remove(&sample.key);
                                                } else {
                                                    self.selected_keys.insert(sample.key.clone());
                                                }
                                                self.manual_override = true;
                                            }

                                            // 2. Play / Stop SF Symbol
                                            if play_resp.hovered() && is_resolved {
                                                ui_widgets::paint_squircle_filled(
                                                    ui.painter(),
                                                    play_rect,
                                                    6.5,
                                                    Color32::from_white_alpha(20),
                                                );
                                            }
                                            paint_sf(
                                                ui.painter(),
                                                if is_playing {
                                                    SfSymbol::PauseFill
                                                } else {
                                                    SfSymbol::PlayFill
                                                },
                                                Rect::from_center_size(
                                                    play_rect.center(),
                                                    Vec2::splat(12.0),
                                                ),
                                                if is_playing {
                                                    t.icon_tint
                                                } else if is_resolved {
                                                    t.text.gamma_multiply(0.85)
                                                } else {
                                                    t.secondary.gamma_multiply(0.30)
                                                },
                                            );
                                            let wf_clicked =
                                                wf_resp.as_ref().is_some_and(|r| r.clicked());
                                            if is_resolved && (play_resp.clicked() || wf_clicked) {
                                                if is_playing {
                                                    self.audio.stop();
                                                } else if let Some(ref p) = sample.resolved_path {
                                                    self.audio.play(sample.key.clone(), p);
                                                }
                                            }

                                            // 3. Monochrome Music Note / Missing Icon + Single-Line Truncated Filename
                                            let icon_c =
                                                Pos2::new(name_x + 7.0, row_r.center().y);
                                            if is_resolved {
                                                paint_sf(
                                                    ui.painter(),
                                                    SfSymbol::MusicNote,
                                                    Rect::from_center_size(
                                                        icon_c,
                                                        Vec2::splat(14.0),
                                                    ),
                                                    if is_playing {
                                                        t.icon_tint
                                                    } else {
                                                        t.secondary
                                                    },
                                                );
                                            } else {
                                                paint_sf(
                                                    ui.painter(),
                                                    SfSymbol::ExclamationmarkTriangle,
                                                    Rect::from_center_size(
                                                        icon_c,
                                                        Vec2::splat(14.0),
                                                    ),
                                                    t.warning,
                                                );
                                            }

                                            let text_left = name_x + 24.0;
                                            let text_max_w =
                                                (name_right_bound - text_left).max(40.0);
                                            let name_color = if !is_resolved {
                                                t.secondary
                                            } else if is_selected || is_inspected {
                                                t.text
                                            } else {
                                                t.text.gamma_multiply(0.75)
                                            };
                                            let galley = layout_single_line_truncated(
                                                ui.painter(),
                                                &sample.filename,
                                                FontId::proportional(font_sz - 0.5),
                                                name_color,
                                                text_max_w,
                                            );
                                            let name_clip = Rect::from_min_max(
                                                Pos2::new(text_left, row_r.top()),
                                                Pos2::new(
                                                    text_left + text_max_w,
                                                    row_r.bottom(),
                                                ),
                                            );
                                            ui.painter().with_clip_rect(name_clip).galley(
                                                Pos2::new(
                                                    text_left,
                                                    row_r.center().y - galley.size().y * 0.5,
                                                ),
                                                galley,
                                                name_color,
                                            );

                                            // 4. Inline Monochrome Waveform (click to preview, live playhead)
                                            if let Some(wr) = wf_rect_opt {
                                                if wf_resp.as_ref().is_some_and(|r| r.hovered())
                                                    && is_resolved
                                                {
                                                    ui_widgets::paint_squircle_filled(
                                                        ui.painter(),
                                                        wr.expand2(Vec2::new(4.0, 1.5)),
                                                        5.5,
                                                        Color32::from_white_alpha(14),
                                                    );
                                                }
                                                let wf_state = sample.resolved_path.as_ref().map(
                                                    |p| {
                                                        self.waveforms.get_or_request(
                                                            &sample.key,
                                                            p,
                                                            ctx,
                                                        )
                                                    },
                                                );
                                                let progress = if let Some((_, elapsed, dec_dur)) =
                                                    &playing_info
                                                    && is_playing
                                                {
                                                    let dur = match wf_state.as_ref() {
                                                        Some(WaveformState::Ready(wf)) => {
                                                            wf.duration_secs
                                                        }
                                                        _ => dec_dur.unwrap_or(0.5),
                                                    }
                                                    .max(0.05);
                                                    Some((*elapsed / dur).clamp(0.0, 1.0))
                                                } else {
                                                    None
                                                };
                                                let bar_col = if t.is_dark() {
                                                    if is_selected || row_hovered || is_playing {
                                                        Color32::from_white_alpha(162)
                                                    } else {
                                                        Color32::from_white_alpha(96)
                                                    }
                                                } else if is_selected || row_hovered || is_playing {
                                                    Color32::from_black_alpha(162)
                                                } else {
                                                    Color32::from_black_alpha(96)
                                                };
                                                paint_waveform(
                                                    ui.painter(),
                                                    wr,
                                                    wf_state.as_ref(),
                                                    bar_col,
                                                    t.icon_tint,
                                                    wf_base_col,
                                                    progress,
                                                );
                                            }

                                            // 5. Optional Export Name (monochrome subtle preview)
                                            if let Some(kn_x) = kit_name_x
                                                && let Some((exported_name, _)) =
                                                    export_map.get(&sample.key)
                                            {
                                                let kn_w = (style_x.unwrap_or(proj_right - proj_w)
                                                    - kn_x
                                                    - 14.0)
                                                    .max(40.0);
                                                let kn_galley = layout_single_line_truncated(
                                                    ui.painter(),
                                                    exported_name,
                                                    FontId::proportional(font_sz - 1.0),
                                                    t.secondary,
                                                    kn_w,
                                                );
                                                ui.painter().galley(
                                                    Pos2::new(
                                                        kn_x,
                                                        row_r.center().y
                                                            - kn_galley.size().y * 0.5,
                                                    ),
                                                    kn_galley,
                                                    t.secondary,
                                                );
                                            }

                                            // 6. Optional monochrome Style pill
                                            if let Some(st_x) = style_x {
                                                let st_pill = Rect::from_min_size(
                                                    Pos2::new(st_x, row_r.center().y - 10.0),
                                                    Vec2::new(46.0, 20.0),
                                                );
                                                ui_widgets::paint_squircle_filled(
                                                    ui.painter(),
                                                    st_pill,
                                                    5.5,
                                                    neutral_pill,
                                                );
                                                ui.painter().text(
                                                    st_pill.center(),
                                                    egui::Align2::CENTER_CENTER,
                                                    sample.style.as_str(),
                                                    FontId::proportional(11.0),
                                                    t.secondary,
                                                );
                                            }

                                            // 7. Project count (right-aligned, clear of scrollbar gutter)
                                            ui.painter().text(
                                                Pos2::new(proj_right, row_r.center().y),
                                                egui::Align2::RIGHT_CENTER,
                                                format!("{}", sample.project_count),
                                                FontId::proportional(font_sz - 0.5),
                                                t.text,
                                            );

                                            if body_resp.clicked() && !wf_clicked {
                                                self.inspected_key = Some(sample.key.clone());
                                            }
                                            if body_resp.double_clicked()
                                                && let Some(ref p) = sample.resolved_path
                                            {
                                                self.audio.play(sample.key.clone(), p);
                                            }
                                        }
                                    }
                                }
                            })
                    })
                    .inner;

                let fade_clip = sc_out.inner_rect.expand(8.0);
                let fade_painter = ui.painter().with_clip_rect(fade_clip);
                ui_widgets::paint_scroll_edge_fades_ex(
                    &fade_painter,
                    sc_out.inner_rect,
                    canvas_bg,
                    sc_out.state.offset.y,
                    sc_out.content_size.y,
                    18.0,
                    44.0,
                );
                ui_widgets::paint_fpilot_scrollbar(
                    ui,
                    sc_out.inner_rect,
                    sc_out.content_size.y,
                    sc_out.state.offset.y,
                    sc_out.id,
                    false,
                );
            });

        self.main_pane_rect = central_resp.response.rect;
    }

    fn draw_empty_state(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        t: &theme::ThemeColors,
        font_sz: f32,
    ) {
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.22).max(20.0));
            let card_w = 420.0f32.min(ui.available_width() - 24.0).max(240.0);
            let card_origin = Pos2::new(ui.max_rect().center().x - card_w * 0.5, ui.cursor().min.y);
            let card_rect = Rect::from_min_size(card_origin, Vec2::new(card_w, 218.0));

            ui_widgets::paint_liquid_glass_panel(
                ui.painter(),
                card_rect,
                GlassDrawParams::overlay(
                    16.0,
                    t.is_dark(),
                    self.theme.glass_opacity,
                    t.surface,
                    true,
                ),
                t.border,
                self.theme.liquid_glass,
            );

            let inner = card_rect.shrink(22.0);
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::top_down(Align::Center)),
            );
            child.set_clip_rect(inner);
            let ui = &mut child;

            let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(34.0), egui::Sense::hover());
            paint_sf(ui.painter(), SfSymbol::MusicNote, ic_r, t.icon_tint);
            ui.add_space(10.0);
            ui.label(
                RichText::new("EssentialKit")
                    .size(19.0)
                    .strong()
                    .color(t.text),
            );
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Pick one or more FL Studio project folders — or drop them onto this window — \
                         to find your most-used drums and build a kit.",
                    )
                    .size(font_sz - 1.0)
                    .color(t.secondary),
                )
                .wrap(),
            );
            ui.add_space(16.0);

            let (btn_r, btn_resp) =
                ui.allocate_exact_size(Vec2::new(196.0, 32.0), egui::Sense::click());
            ui_widgets::paint_squircle_filled(
                ui.painter(),
                btn_r,
                9.0,
                if btn_resp.hovered() {
                    t.outline_hover
                } else {
                    t.icon_tint
                },
            );
            ui.painter().text(
                btn_r.center(),
                egui::Align2::CENTER_CENTER,
                "Choose FLP Folder(s)…",
                FontId::proportional(13.5),
                Color32::WHITE,
            );
            if btn_resp.clicked()
                && let Some(folders) = rfd::FileDialog::new()
                    .set_title("Select FLP Folder(s)")
                    .pick_folders()
                && !folders.is_empty()
            {
                self.set_flp_dirs(folders);
                self.start_scan(Some(ctx));
            }

            let configured = self.configured_flp_dirs();
            let valid_count = configured.iter().filter(|d| d.is_dir()).count();
            if valid_count > 0 {
                ui.add_space(8.0);
                let scan_lbl = if valid_count == 1 {
                    format!("Scan {}", shorten_home(&configured[0]))
                } else {
                    format!("Scan {} folders", valid_count)
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(scan_lbl).size(11.5).color(t.icon_tint))
                            .frame(false),
                    )
                    .clicked()
                {
                    self.start_scan(Some(ctx));
                }
            }
        });
    }

    // ── Responsive Floating Bottom Corner Liquid Glass Pills ────────────────
    fn render_floating_pills(&mut self, ctx: &egui::Context) {
        let pane_w = self.main_pane_rect.width();
        if pane_w < 200.0 || self.main_pane_rect.height() < 120.0 {
            return;
        }
        let t = self.theme.colors.clone();
        let glass_on = self.theme.liquid_glass;
        let glass_opacity = self.theme.glass_opacity;
        let font_sz = (self.theme.base_font_size() - 0.8).max(12.5);
        let pill_fill = if glass_on {
            Color32::TRANSPARENT
        } else {
            t.surface
        };
        let pill_stroke = if glass_on {
            Stroke::NONE
        } else {
            Stroke::new(1.0, t.border)
        };
        let pill_ic_col = if glass_on {
            if t.is_dark() {
                Color32::from_white_alpha(205)
            } else {
                Color32::from_black_alpha(190)
            }
        } else {
            t.secondary
        };

        let bottom_y = self.main_pane_rect.bottom() - 48.0;
        let left_x = self.main_pane_rect.left() + 14.0;
        let right_edge = self.main_pane_rect.right() - MAIN_SB_GUTTER - 10.0;

        let right_content = if let Some(BuildFeedback::Built {
            count,
            was_update,
            ref output_dir,
        }) = self.feedback
        {
            let verb = if was_update { "Updated" } else { "Built" };
            Some((
                format!("{verb} · {count} sounds"),
                Some(output_dir.clone()),
                None,
                true,
            ))
        } else if let Some(BuildFeedback::Error(ref msg)) = self.feedback {
            Some((msg.clone(), None, Some(t.warning), false))
        } else if let Some(err) = self.audio.last_error() {
            Some((format!("Audio: {err}"), None, Some(t.warning), false))
        } else if let Some(ref analysis) = self.analysis {
            let ready = analysis
                .samples
                .iter()
                .filter(|s| s.is_drum && s.resolved_path.is_some())
                .count();
            let flp_part = if analysis.skipped_by_date > 0 {
                format!(
                    "{}/{} FLPs",
                    analysis.parsed_flps, analysis.total_flps_before_date_filter
                )
            } else {
                format!("{} FLPs", analysis.parsed_flps)
            };
            let folder_part = if analysis.flp_dirs.len() > 1 {
                format!("{} folders · ", analysis.flp_dirs.len())
            } else {
                String::new()
            };
            Some((
                format!("{folder_part}{flp_part} · {ready} ready"),
                None,
                None,
                false,
            ))
        } else {
            None
        };

        let right_w = right_content
            .as_ref()
            .map(|(text, open_dir, _, _)| {
                (text.chars().count() as f32 * 6.8
                    + 42.0
                    + if open_dir.is_some() { 86.0 } else { 0.0 })
                .clamp(120.0, (pane_w * 0.56).max(140.0))
            })
            .unwrap_or(0.0);

        let show_left_pill = self.analysis.is_some() && pane_w >= 340.0;
        let left_outer_w = if show_left_pill {
            let max_left = (right_edge - left_x - right_w - 12.0).max(120.0);
            (pane_w * 0.36).clamp(140.0, 260.0).min(max_left)
        } else {
            0.0
        };

        // Bottom-Left Filter Pill (exact post-layout glass slot — zero size mismatch)
        if show_left_pill && let Some(ref analysis) = self.analysis {
            let total_drums = analysis.samples.iter().filter(|s| s.is_drum).count();
            let left_inner_w = (left_outer_w - 22.0).max(80.0);

            egui::Area::new(Id::new("ek_pill_filter"))
                .order(Order::Foreground)
                .fixed_pos(Pos2::new(left_x, bottom_y))
                .show(ctx, |ui| {
                    let bg_slot = if glass_on {
                        Some(ui.painter().add(egui::Shape::Noop))
                    } else {
                        None
                    };
                    let frame_resp = egui::Frame::new()
                        .fill(pill_fill)
                        .stroke(pill_stroke)
                        .corner_radius(CornerRadius::same(15))
                        .inner_margin(Margin::symmetric(11, 4))
                        .show(ui, |ui| {
                            ui.set_width(left_inner_w);
                            ui.set_height(24.0);
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.0;
                                let (sr, _) = ui.allocate_exact_size(
                                    Vec2::splat(16.0),
                                    egui::Sense::hover(),
                                );
                                paint_sf(ui.painter(), SfSymbol::MagnifyingGlass, sr, pill_ic_col);

                                let edit_w = (left_inner_w - 46.0).max(40.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.search_query)
                                        .id(Id::new("ek_main_filter_edit"))
                                        .frame(false)
                                        .desired_width(edit_w)
                                        .font(FontId::proportional(font_sz))
                                        .hint_text(
                                            RichText::new(format!("Filter {total_drums} drums..."))
                                                .color(pill_ic_col.gamma_multiply(0.75)),
                                        ),
                                );

                                if !self.search_query.is_empty() {
                                    let (xr, xresp) = ui.allocate_exact_size(
                                        Vec2::splat(16.0),
                                        egui::Sense::click(),
                                    );
                                    paint_sf(ui.painter(), SfSymbol::Xmark, xr, pill_ic_col);
                                    if xresp.clicked() {
                                        self.search_query.clear();
                                    }
                                } else {
                                    let (fr, fresp) = ui.allocate_exact_size(
                                        Vec2::splat(17.0),
                                        egui::Sense::click(),
                                    );
                                    paint_sf(
                                        ui.painter(),
                                        SfSymbol::SliderHorizontal3,
                                        fr,
                                        if self.show_selected_only {
                                            t.icon_tint
                                        } else if fresp.hovered() {
                                            t.text
                                        } else {
                                            pill_ic_col
                                        },
                                    );
                                    if fresp.clicked() {
                                        self.show_selected_only = !self.show_selected_only;
                                    }
                                    fresp.on_hover_text(if self.show_selected_only {
                                        "Showing selected sounds only (click to show all)"
                                    } else {
                                        "Filter to selected sounds only"
                                    });
                                }
                            });
                        });
                    if let Some(slot) = bg_slot {
                        liquid_glass_gl::paint_gpu_liquid_glass_panel_at(
                            ui.painter(),
                            slot,
                            frame_resp.response.rect,
                            GlassDrawParams::pill(15.0, t.is_dark(), glass_opacity, t.surface),
                        );
                    }
                });
        }

        // Bottom-Right Stats / Build Result Pill (exact post-layout glass slot)
        if let Some((text, open_dir, err_col, is_built)) = right_content {
            let pill_x = (right_edge - right_w).max(left_x);

            egui::Area::new(Id::new("ek_pill_stats"))
                .order(Order::Foreground)
                .fixed_pos(Pos2::new(pill_x, bottom_y))
                .show(ctx, |ui| {
                    let bg_slot = if glass_on {
                        Some(ui.painter().add(egui::Shape::Noop))
                    } else {
                        None
                    };
                    let frame_resp = egui::Frame::new()
                        .fill(pill_fill)
                        .stroke(pill_stroke)
                        .corner_radius(CornerRadius::same(15))
                        .inner_margin(Margin::symmetric(12, 4))
                        .show(ui, |ui| {
                            ui.set_width((right_w - 24.0).max(70.0));
                            ui.set_height(24.0);
                            ui.horizontal_centered(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.0;
                                let (ic_r, _) = ui.allocate_exact_size(
                                    Vec2::splat(15.5),
                                    egui::Sense::hover(),
                                );
                                if is_built {
                                    paint_sf(
                                        ui.painter(),
                                        SfSymbol::CheckmarkCircleFill,
                                        ic_r,
                                        APPLE_GREEN,
                                    );
                                } else if let Some(ec) = err_col {
                                    paint_sf(
                                        ui.painter(),
                                        SfSymbol::ExclamationmarkTriangle,
                                        ic_r,
                                        ec,
                                    );
                                } else {
                                    paint_sf(ui.painter(), SfSymbol::MusicNote, ic_r, pill_ic_col);
                                }

                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&text)
                                            .size(font_sz)
                                            .color(err_col.unwrap_or(t.text)),
                                    )
                                    .truncate(),
                                );

                                if let Some(ref dir) = open_dir {
                                    ui.with_layout(
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            let (br, bresp) = ui.allocate_exact_size(
                                                Vec2::new(72.0, 22.0),
                                                egui::Sense::click(),
                                            );
                                            ui_widgets::paint_squircle_filled(
                                                ui.painter(),
                                                br,
                                                6.0,
                                                if bresp.hovered() {
                                                    t.outline_hover
                                                } else {
                                                    t.icon_tint
                                                },
                                            );
                                            ui.painter().text(
                                                br.center(),
                                                egui::Align2::CENTER_CENTER,
                                                "Open Kit",
                                                FontId::proportional(11.5),
                                                Color32::WHITE,
                                            );
                                            if bresp.clicked() {
                                                open_folder_in_explorer(dir);
                                            }
                                        },
                                    );
                                }
                            });
                        });
                    if let Some(slot) = bg_slot {
                        liquid_glass_gl::paint_gpu_liquid_glass_panel_at(
                            ui.painter(),
                            slot,
                            frame_resp.response.rect,
                            GlassDrawParams::pill(15.0, t.is_dark(), glass_opacity, t.surface),
                        );
                    }
                });
        }
    }

    // ── Floating Liquid Glass Options Popover (UI Scale + Kit Settings) ─────
    fn render_options_popover(&mut self, ctx: &egui::Context) {
        if !self.options_open {
            return;
        }

        let t = self.theme.colors.clone();
        let glass_on = self.theme.liquid_glass;
        let glass_opacity = self.theme.glass_opacity;
        let (active_pill, active_fg, hover_pill) = tahoe_sidebar_pill_colors(&t);
        let screen = ctx.screen_rect();
        let pop_w = 360.0f32.min(screen.width() - 24.0).max(276.0);
        let max_pop_h = (screen.height() - 28.0).clamp(240.0, 680.0);
        let pos = Pos2::new(
            self.options_anchor
                .x
                .clamp(12.0, (screen.right() - pop_w - 12.0).max(12.0)),
            self.options_anchor
                .y
                .clamp(12.0, (screen.bottom() - 260.0).max(12.0)),
        );
        let avail_h = (screen.bottom() - pos.y - 12.0).clamp(220.0, max_pop_h);
        let mut open_folders_modal = false;
        let mut open_date_modal = false;

        let area_resp = egui::Area::new(Id::new("ek_options_popover"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                // Pre-allocate slot behind frame content so Liquid Glass matches exact rect with 0 lag!
                let bg_slot = ui.painter().add(egui::Shape::Noop);
                let mut scan_changed = false;
                let mut sel_changed = false;

                let frame_resp = egui::Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin {
                        left: 14,
                        right: 8,
                        top: 14,
                        bottom: 14,
                    })
                    .show(ui, |ui| {
                        let inner_w = (pop_w - 22.0).max(220.0);
                        ui.set_width(inner_w);
                        ui.set_max_height(avail_h - 28.0);

                        let sc = egui::ScrollArea::vertical()
                            .id_salt(Id::new("ek_opt_scroll"))
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .max_height(avail_h - 28.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                // Dedicated right gutter so toggles & sliders never collide with scrollbar
                                let content_w = (inner_w - PANEL_SB_GUTTER).max(180.0);
                                ui.set_width(content_w);

                                // Header
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Settings")
                                            .size(14.5)
                                            .strong()
                                            .color(t.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let (xr, xresp) = ui.allocate_exact_size(
                                            Vec2::splat(22.0),
                                            egui::Sense::click(),
                                        );
                                        paint_sf(
                                            ui.painter(),
                                            SfSymbol::Xmark,
                                            Rect::from_center_size(xr.center(), Vec2::splat(12.5)),
                                            t.secondary,
                                        );
                                        if xresp.clicked() {
                                            self.options_open = false;
                                        }
                                    });
                                });

                                ui.add_space(6.0);

                                // Quick links to FLP Folders & Date Filter
                                ui.horizontal(|ui| {
                                    let f_cnt = self.configured_flp_dirs().len();
                                    ui.label(
                                        RichText::new(format!("FLP Folders ({f_cnt})"))
                                            .size(12.5)
                                            .color(t.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Manage…")
                                                        .size(11.5)
                                                        .color(t.icon_tint),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            open_folders_modal = true;
                                        }
                                    });
                                });
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Date Filter ({})",
                                            self.prefs.date_preset.label()
                                        ))
                                        .size(12.5)
                                        .color(t.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("Configure…")
                                                        .size(11.5)
                                                        .color(t.icon_tint),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            open_date_modal = true;
                                        }
                                    });
                                });

                                ui.separator();

                                // ── UI Scale (Make UI Larger / Smaller) ─────
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "UI Scale ({}%)",
                                            (self.theme.ui_scale * 100.0).round() as i32
                                        ))
                                        .size(12.5)
                                        .color(t.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let mut sc_val = self.theme.ui_scale;
                                        if ui_widgets::draw_fp_slider(
                                            ui,
                                            &mut sc_val,
                                            UI_SCALE_MIN..=UI_SCALE_MAX,
                                            132.0,
                                            t.icon_tint,
                                            t.border,
                                        )
                                        .changed()
                                        {
                                            self.set_ui_scale(sc_val, ctx);
                                        }
                                    });
                                });
                                ui.horizontal(|ui| {
                                    let presets: &[(&str, f32)] = &[
                                        ("100%", 1.0),
                                        ("115%", 1.15),
                                        ("125%", 1.25),
                                        ("140%", 1.40),
                                        ("150%", 1.50),
                                    ];
                                    let gap = 4.0;
                                    let bw = (content_w
                                        - gap * (presets.len() as f32 - 1.0))
                                        / presets.len() as f32;
                                    ui.spacing_mut().item_spacing.x = gap;
                                    for &(lbl, val) in presets {
                                        let active = (self.theme.ui_scale - val).abs() < 0.025;
                                        let (r, resp) = ui.allocate_exact_size(
                                            Vec2::new(bw, 22.0),
                                            egui::Sense::click(),
                                        );
                                        let fill = if active {
                                            active_pill
                                        } else if resp.hovered() {
                                            hover_pill
                                        } else {
                                            Color32::from_white_alpha(12)
                                        };
                                        ui_widgets::paint_squircle_filled(
                                            ui.painter(),
                                            r,
                                            6.0,
                                            fill,
                                        );
                                        ui.painter().text(
                                            r.center(),
                                            egui::Align2::CENTER_CENTER,
                                            lbl,
                                            FontId::proportional(11.0),
                                            if active { active_fg } else { t.text },
                                        );
                                        if resp.clicked() {
                                            self.set_ui_scale(val, ctx);
                                        }
                                    }
                                });

                                ui.add_space(6.0);

                                // Liquid Glass toggle + Opacity
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Liquid Glass").size(12.5).color(t.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let mut lg = self.theme.liquid_glass;
                                        if ui_widgets::draw_pill_toggle(
                                            ui,
                                            Id::new("opt_lg"),
                                            &mut lg,
                                            t.icon_tint,
                                            t.border,
                                        )
                                        .changed()
                                        {
                                            self.theme.liquid_glass = lg;
                                            self.prefs.liquid_glass_override = Some(lg);
                                            self.sync_glass_backdrop();
                                            if lg {
                                                self.maybe_refresh_wallpaper(ctx, true);
                                            }
                                        }
                                    });
                                });

                                if self.theme.liquid_glass {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "Glass Opacity ({}%)",
                                                (self.theme.glass_opacity * 100.0).round() as i32
                                            ))
                                            .size(12.0)
                                            .color(t.secondary),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let mut op = self.theme.glass_opacity;
                                                if ui_widgets::draw_fp_slider(
                                                    ui,
                                                    &mut op,
                                                    0.20..=1.00,
                                                    132.0,
                                                    t.icon_tint,
                                                    t.border,
                                                )
                                                .changed()
                                                {
                                                    self.theme.glass_opacity = op;
                                                    self.prefs.glass_opacity_override = Some(op);
                                                }
                                            },
                                        );
                                    });
                                }

                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(format!(
                                                "Sync Theme from OpenExplorer ({})",
                                                self.theme.scheme_name
                                            ))
                                            .size(11.5)
                                            .color(t.icon_tint),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    self.reload_openexplorer_theme(ctx);
                                }

                                ui.separator();

                                // ── Kit Selection Threshold (Minimum Projects Used Slider) ──
                                let max_slider = self.max_project_uses_in_scan();
                                ui.label(
                                    RichText::new("Kit Selection")
                                        .size(11.5)
                                        .strong()
                                        .color(t.secondary),
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Min projects used")
                                            .size(12.5)
                                            .color(t.text),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("{}+ projects", self.prefs.min_uses))
                                                .size(12.0)
                                                .strong()
                                                .color(t.text),
                                        );
                                    });
                                });
                                let mut min_f = (self.prefs.min_uses.clamp(1, max_slider)) as f32;
                                if ui_widgets::draw_fp_slider(
                                    ui,
                                    &mut min_f,
                                    1.0..=(max_slider as f32),
                                    content_w,
                                    t.icon_tint,
                                    t.border,
                                )
                                .changed()
                                {
                                    let new_min = (min_f.round() as usize).clamp(1, max_slider);
                                    if new_min != self.prefs.min_uses {
                                        self.prefs.min_uses = new_min;
                                        sel_changed = true;
                                    }
                                }
                                ui.label(
                                    RichText::new(format!(
                                        "No per-category cap · {} sound(s) selected",
                                        self.selected_keys.len()
                                    ))
                                    .size(11.0)
                                    .color(t.secondary),
                                );

                                if self.manual_override
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(
                                                    "Reset manual checkboxes to threshold",
                                                )
                                                .size(11.5)
                                                    .color(t.icon_tint),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                {
                                    sel_changed = true;
                                }

                                ui.separator();

                                // Toggles
                                let toggle_row = |ui: &mut egui::Ui,
                                                  label: &str,
                                                  id: &str,
                                                  val: &mut bool|
                                 -> bool {
                                    let mut changed = false;
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(label).size(12.5).color(t.text));
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui_widgets::draw_pill_toggle(
                                                    ui,
                                                    Id::new(id),
                                                    val,
                                                    t.icon_tint,
                                                    t.border,
                                                )
                                                .changed()
                                                {
                                                    changed = true;
                                                }
                                            },
                                        );
                                    });
                                    changed
                                };

                                if toggle_row(
                                    ui,
                                    "Split EDM / Trap folders",
                                    "opt_split_style",
                                    &mut self.prefs.split_by_style,
                                ) {
                                    sel_changed = true;
                                }
                                toggle_row(
                                    ui,
                                    "Numbered names (808 (1))",
                                    "opt_rename_seq",
                                    &mut self.prefs.rename_sequential,
                                );

                                ui.separator();

                                if toggle_row(
                                    ui,
                                    "Only actively used sounds",
                                    "opt_used",
                                    &mut self.prefs.only_used,
                                ) {
                                    scan_changed = true;
                                }
                                if toggle_row(
                                    ui,
                                    "Include playlist Audio Clips",
                                    "opt_ac",
                                    &mut self.prefs.include_audio_clips,
                                ) {
                                    scan_changed = true;
                                }
                                if toggle_row(
                                    ui,
                                    "Scan subfolders",
                                    "opt_rec",
                                    &mut self.prefs.recursive,
                                ) {
                                    scan_changed = true;
                                }
                                if toggle_row(
                                    ui,
                                    "Include Backup FLPs",
                                    "opt_bak",
                                    &mut self.prefs.include_backups,
                                ) {
                                    scan_changed = true;
                                }
                                if toggle_row(
                                    ui,
                                    "Include MP3 / OGG / FLAC",
                                    "opt_all_audio",
                                    &mut self.prefs.all_audio,
                                ) {
                                    scan_changed = true;
                                }

                                ui.separator();

                                if toggle_row(
                                    ui,
                                    "Include Other / Loops / Melodic",
                                    "opt_extras",
                                    &mut self.prefs.include_other,
                                ) {
                                    self.prefs.include_loops = self.prefs.include_other;
                                    self.prefs.include_melodic = self.prefs.include_other;
                                    sel_changed = true;
                                }
                                toggle_row(
                                    ui,
                                    "Show missing files in list",
                                    "opt_miss",
                                    &mut self.prefs.show_missing,
                                );
                                toggle_row(
                                    ui,
                                    "Wipe entire output folder on build",
                                    "opt_clean",
                                    &mut self.prefs.clean_output,
                                );

                                ui.separator();

                                // Custom EDM kit keywords
                                ui.label(
                                    RichText::new("EDM Kit Keywords")
                                        .size(11.5)
                                        .strong()
                                        .color(t.secondary),
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(
                                            "Built-in: Vengeance, UK Garage, Xylarion, Snail's House, OMFG, RHYX, Lapix, KSHMR, Cymatics",
                                        )
                                        .size(10.5)
                                        .color(t.secondary),
                                    )
                                    .wrap(),
                                );
                                ui.horizontal(|ui| {
                                    let kw_resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.new_edm_keyword)
                                            .desired_width((ui.available_width() - 56.0).max(120.0))
                                            .hint_text("Add EDM kit keyword..."),
                                    );
                                    let add_clicked = ui.small_button("+ Add").clicked()
                                        || (kw_resp.lost_focus()
                                            && ctx.input(|i| i.key_pressed(egui::Key::Enter)));
                                    if add_clicked {
                                        let kw = self.new_edm_keyword.trim().to_string();
                                        if !kw.is_empty()
                                            && !self
                                                .prefs
                                                .extra_edm_keywords
                                                .iter()
                                                .any(|k| k.eq_ignore_ascii_case(&kw))
                                        {
                                            self.prefs.extra_edm_keywords.push(kw);
                                            scan_changed = true;
                                        }
                                        self.new_edm_keyword.clear();
                                    }
                                });
                                let mut remove_kw = None;
                                for (idx, kw) in self.prefs.extra_edm_keywords.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("×").size(12.0).color(t.warning),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            remove_kw = Some(idx);
                                        }
                                        ui.label(RichText::new(kw).size(11.0).color(t.text));
                                    });
                                }
                                if let Some(idx) = remove_kw {
                                    self.prefs.extra_edm_keywords.remove(idx);
                                    scan_changed = true;
                                }

                                ui.separator();

                                // Sample Search Folders
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Sample Search Folders")
                                            .size(11.5)
                                            .strong()
                                            .color(t.secondary),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("+ Add")
                                                        .size(11.5)
                                                        .color(t.icon_tint),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                            && let Some(folder) = rfd::FileDialog::new()
                                                .set_title("Add Extra Drums / Samples Folder")
                                                .pick_folder()
                                        {
                                            let s = folder.display().to_string();
                                            if !self
                                                .prefs
                                                .extra_search_dirs
                                                .iter()
                                                .any(|x| x.eq_ignore_ascii_case(&s))
                                            {
                                                self.prefs.extra_search_dirs.push(s);
                                                scan_changed = true;
                                            }
                                        }
                                    });
                                });

                                for dir in &self.auto_fl_dirs {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("FL  {}", shorten_home(dir)))
                                                .size(11.0)
                                                .color(t.secondary),
                                        )
                                        .truncate(),
                                    );
                                }

                                let mut remove_idx = None;
                                for (idx, dir) in self.prefs.extra_search_dirs.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    RichText::new("×").size(12.0).color(t.warning),
                                                )
                                                .frame(false),
                                            )
                                            .clicked()
                                        {
                                            remove_idx = Some(idx);
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(shorten_home(Path::new(dir)))
                                                    .size(11.0)
                                                    .color(t.text),
                                            )
                                            .truncate(),
                                        );
                                    });
                                }
                                if let Some(idx) = remove_idx {
                                    self.prefs.extra_search_dirs.remove(idx);
                                    scan_changed = true;
                                }

                                if scan_changed && self.analysis.is_some() {
                                    self.scan_options_dirty = true;
                                }
                                if sel_changed {
                                    self.recompute_auto_selection();
                                }
                            });

                        ui_widgets::paint_fpilot_scrollbar(
                            ui,
                            sc.inner_rect,
                            sc.content_size.y,
                            sc.state.offset.y,
                            sc.id,
                            true,
                        );
                    });

                ui_widgets::paint_liquid_glass_panel_at(
                    ui.painter(),
                    bg_slot,
                    frame_resp.response.rect,
                    GlassDrawParams::overlay(14.0, t.is_dark(), glass_opacity, t.surface, true),
                    t.border,
                    glass_on,
                );
            });

        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let outside_click = !self.options_opened_this_frame
            && ctx.input(|i| {
                i.pointer.primary_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !area_resp.response.rect.contains(p))
            });
        self.options_opened_this_frame = false;
        if esc || outside_click {
            self.options_open = false;
        }
        if open_folders_modal {
            self.options_open = false;
            self.folders_open = true;
            self.folders_opened_this_frame = true;
            self.folders_anchor = pos;
        } else if open_date_modal {
            self.options_open = false;
            self.date_open = true;
            self.date_opened_this_frame = true;
            self.date_anchor = pos;
        }
    }

    // ── Floating Liquid Glass Multi-Folder Manager Popover ──────────────────
    fn render_folders_popover(&mut self, ctx: &egui::Context) {
        if !self.folders_open {
            return;
        }

        let t = self.theme.colors.clone();
        let glass_on = self.theme.liquid_glass;
        let glass_opacity = self.theme.glass_opacity;
        let (_, _, hover_pill) = tahoe_sidebar_pill_colors(&t);
        let screen = ctx.screen_rect();
        let pop_w = 372.0f32.min(screen.width() - 24.0).max(268.0);
        let pos = Pos2::new(
            self.folders_anchor
                .x
                .clamp(12.0, (screen.right() - pop_w - 12.0).max(12.0)),
            self.folders_anchor
                .y
                .clamp(12.0, (screen.bottom() - 220.0).max(12.0)),
        );

        let mut remove_idx: Option<usize> = None;
        let mut trigger_scan = false;

        let area_resp = egui::Area::new(Id::new("ek_folders_popover"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let bg_slot = ui.painter().add(egui::Shape::Noop);
                let frame_resp = egui::Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        let inner_w = (pop_w - 28.0).max(220.0);
                        ui.set_width(inner_w);

                        // Header
                        ui.horizontal(|ui| {
                            let count = self.prefs.flp_dirs.len();
                            ui.label(
                                RichText::new(format!("FLP Folders ({count})"))
                                    .size(14.0)
                                    .strong()
                                    .color(t.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (xr, xresp) = ui.allocate_exact_size(
                                    Vec2::splat(22.0),
                                    egui::Sense::click(),
                                );
                                paint_sf(
                                    ui.painter(),
                                    SfSymbol::Xmark,
                                    Rect::from_center_size(xr.center(), Vec2::splat(12.5)),
                                    t.secondary,
                                );
                                if xresp.clicked() {
                                    self.folders_open = false;
                                }
                            });
                        });

                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "All listed folders are scanned together and deduplicated.",
                                )
                                .size(11.0)
                                .color(t.secondary),
                            )
                            .wrap(),
                        );
                        ui.add_space(8.0);

                        if self.prefs.flp_dirs.is_empty() {
                            ui.label(
                                RichText::new("No FLP folders added yet.")
                                    .size(12.0)
                                    .color(t.secondary),
                            );
                        } else {
                            let list_max_h = (screen.height() * 0.36).clamp(120.0, 260.0);
                            let sc = egui::ScrollArea::vertical()
                                .id_salt(Id::new("ek_folders_list_scroll"))
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .max_height(list_max_h)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    let row_w = (inner_w - PANEL_SB_GUTTER).max(180.0);
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    for (idx, dir) in self.prefs.flp_dirs.iter().enumerate() {
                                        let exists = Path::new(dir.trim()).is_dir();
                                        let (row_r, _) = ui.allocate_exact_size(
                                            Vec2::new(row_w, 28.0),
                                            egui::Sense::hover(),
                                        );
                                        ui_widgets::paint_squircle_filled(
                                            ui.painter(),
                                            row_r,
                                            7.0,
                                            if t.is_dark() {
                                                Color32::from_white_alpha(12)
                                            } else {
                                                Color32::from_black_alpha(10)
                                            },
                                        );
                                        let ic_r = Rect::from_center_size(
                                            Pos2::new(row_r.left() + 14.0, row_r.center().y),
                                            Vec2::splat(13.5),
                                        );
                                        paint_sf(
                                            ui.painter(),
                                            if exists {
                                                SfSymbol::Folder
                                            } else {
                                                SfSymbol::ExclamationmarkTriangle
                                            },
                                            ic_r,
                                            if exists { t.icon_tint } else { t.warning },
                                        );

                                        let rm_r = Rect::from_center_size(
                                            Pos2::new(row_r.right() - 14.0, row_r.center().y),
                                            Vec2::splat(20.0),
                                        );
                                        let rm_resp = ui.interact(
                                            rm_r,
                                            Id::new(("ek_flp_rm", idx)),
                                            egui::Sense::click(),
                                        );
                                        if rm_resp.hovered() {
                                            ui_widgets::paint_squircle_filled(
                                                ui.painter(),
                                                rm_r,
                                                5.0,
                                                hover_pill,
                                            );
                                        }
                                        paint_sf(
                                            ui.painter(),
                                            SfSymbol::Xmark,
                                            Rect::from_center_size(
                                                rm_r.center(),
                                                Vec2::splat(10.5),
                                            ),
                                            if rm_resp.hovered() {
                                                t.warning
                                            } else {
                                                t.secondary
                                            },
                                        );
                                        if rm_resp.clicked() {
                                            remove_idx = Some(idx);
                                        }

                                        let short = shorten_home(Path::new(dir));
                                        let lbl_max_w = (rm_r.left() - ic_r.right() - 10.0).max(60.0);
                                        let galley = layout_single_line_truncated(
                                            ui.painter(),
                                            &short,
                                            FontId::proportional(12.0),
                                            if exists { t.text } else { t.warning },
                                            lbl_max_w,
                                        );
                                        ui.painter().galley(
                                            Pos2::new(
                                                ic_r.right() + 6.0,
                                                row_r.center().y - galley.size().y * 0.5,
                                            ),
                                            galley,
                                            if exists { t.text } else { t.warning },
                                        );
                                        let tip_r = Rect::from_min_max(
                                            Pos2::new(row_r.left(), row_r.top()),
                                            Pos2::new(rm_r.left(), row_r.bottom()),
                                        );
                                        ui.interact(
                                            tip_r,
                                            Id::new(("ek_flp_tip", idx)),
                                            egui::Sense::hover(),
                                        )
                                        .on_hover_text(dir);
                                    }
                                });
                            ui_widgets::paint_fpilot_scrollbar(
                                ui,
                                sc.inner_rect,
                                sc.content_size.y,
                                sc.state.offset.y,
                                sc.id,
                                true,
                            );
                        }

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;

                            // + Add Folder(s)
                            let (add_r, add_resp) = ui.allocate_exact_size(
                                Vec2::new(124.0, 26.0),
                                egui::Sense::click(),
                            );
                            ui_widgets::paint_squircle_filled(
                                ui.painter(),
                                add_r,
                                7.0,
                                if add_resp.hovered() {
                                    t.outline_hover
                                } else {
                                    t.icon_tint
                                },
                            );
                            ui.painter().text(
                                add_r.center(),
                                egui::Align2::CENTER_CENTER,
                                "+ Add Folder(s)…",
                                FontId::proportional(12.0),
                                Color32::WHITE,
                            );
                            if add_resp.clicked() {
                                let mut dlg = rfd::FileDialog::new()
                                    .set_title("Add FLP Folder(s) to Scan");
                                if let Some(first) = self.prefs.flp_dirs.first()
                                    && Path::new(first.trim()).is_dir()
                                {
                                    dlg = dlg.set_directory(first.trim());
                                }
                                if let Some(folders) = dlg.pick_folders()
                                    && !folders.is_empty()
                                {
                                    self.add_flp_dirs(folders);
                                    trigger_scan = true;
                                }
                            }

                            // Replace All
                            let (rep_r, rep_resp) = ui.allocate_exact_size(
                                Vec2::new(78.0, 26.0),
                                egui::Sense::click(),
                            );
                            ui_widgets::paint_squircle_filled(
                                ui.painter(),
                                rep_r,
                                7.0,
                                if rep_resp.hovered() {
                                    hover_pill
                                } else {
                                    Color32::from_white_alpha(12)
                                },
                            );
                            ui.painter().text(
                                rep_r.center(),
                                egui::Align2::CENTER_CENTER,
                                "Replace…",
                                FontId::proportional(12.0),
                                t.text,
                            );
                            if rep_resp.clicked()
                                && let Some(folders) = rfd::FileDialog::new()
                                    .set_title("Replace FLP Folder(s)")
                                    .pick_folders()
                                && !folders.is_empty()
                            {
                                self.set_flp_dirs(folders);
                                trigger_scan = true;
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !self.prefs.flp_dirs.is_empty()
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Scan")
                                                    .size(12.0)
                                                    .color(t.icon_tint),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                {
                                    trigger_scan = true;
                                    self.folders_open = false;
                                }
                            });
                        });
                    });

                ui_widgets::paint_liquid_glass_panel_at(
                    ui.painter(),
                    bg_slot,
                    frame_resp.response.rect,
                    GlassDrawParams::overlay(14.0, t.is_dark(), glass_opacity, t.surface, true),
                    t.border,
                    glass_on,
                );
            });

        if let Some(idx) = remove_idx {
            self.remove_flp_dir(idx);
            if !self.prefs.flp_dirs.is_empty() {
                trigger_scan = true;
            }
        }
        if trigger_scan {
            self.start_scan(Some(ctx));
        }

        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let outside_click = !self.folders_opened_this_frame
            && ctx.input(|i| {
                i.pointer.primary_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !area_resp.response.rect.contains(p))
            });
        self.folders_opened_this_frame = false;
        if esc || outside_click {
            self.folders_open = false;
        }
    }

    // ── Floating Liquid Glass Date Filter Popover ───────────────────────────
    fn render_date_popover(&mut self, ctx: &egui::Context) {
        if !self.date_open {
            return;
        }

        let t = self.theme.colors.clone();
        let glass_on = self.theme.liquid_glass;
        let glass_opacity = self.theme.glass_opacity;
        let (active_pill, active_fg, hover_pill) = tahoe_sidebar_pill_colors(&t);
        let screen = ctx.screen_rect();
        let pop_w = 312.0f32.min(screen.width() - 24.0).max(256.0);
        let pos = Pos2::new(
            self.date_anchor
                .x
                .clamp(12.0, (screen.right() - pop_w - 12.0).max(12.0)),
            self.date_anchor
                .y
                .clamp(12.0, (screen.bottom() - 240.0).max(12.0)),
        );

        let mut trigger_scan = false;

        let area_resp = egui::Area::new(Id::new("ek_date_popover"))
            .order(Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let bg_slot = ui.painter().add(egui::Shape::Noop);
                let frame_resp = egui::Frame::new()
                    .fill(Color32::TRANSPARENT)
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        let inner_w = (pop_w - 28.0).max(210.0);
                        ui.set_width(inner_w);

                        // Header
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Filter FLPs by Date")
                                    .size(14.0)
                                    .strong()
                                    .color(t.text),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let (xr, xresp) = ui.allocate_exact_size(
                                    Vec2::splat(22.0),
                                    egui::Sense::click(),
                                );
                                paint_sf(
                                    ui.painter(),
                                    SfSymbol::Xmark,
                                    Rect::from_center_size(xr.center(), Vec2::splat(12.5)),
                                    t.secondary,
                                );
                                if xresp.clicked() {
                                    self.date_open = false;
                                }
                            });
                        });

                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "Only scan projects modified within the selected timeframe.",
                                )
                                .size(11.0)
                                .color(t.secondary),
                            )
                            .wrap(),
                        );

                        ui.add_space(8.0);

                        // 2-row preset squircle grid
                        let rows_presets: &[&[(DatePreset, &str)]] = &[
                            &[
                                (DatePreset::AllTime, "All Time"),
                                (DatePreset::Last30Days, "Last 30d"),
                                (DatePreset::Last90Days, "Last 90d"),
                            ],
                            &[
                                (DatePreset::Last6Months, "Last 6m"),
                                (DatePreset::LastYear, "Last Year"),
                                (DatePreset::ThisYear, "This Year"),
                            ],
                        ];
                        for row_items in rows_presets {
                            ui.horizontal(|ui| {
                                let gap = 5.0;
                                let bw = (inner_w - gap * (row_items.len() as f32 - 1.0))
                                    / row_items.len() as f32;
                                ui.spacing_mut().item_spacing.x = gap;
                                for &(preset, lbl) in *row_items {
                                    let active = self.prefs.date_preset == preset;
                                    let (r, resp) = ui.allocate_exact_size(
                                        Vec2::new(bw, 25.0),
                                        egui::Sense::click(),
                                    );
                                    let fill = if active {
                                        active_pill
                                    } else if resp.hovered() {
                                        hover_pill
                                    } else if t.is_dark() {
                                        Color32::from_white_alpha(12)
                                    } else {
                                        Color32::from_black_alpha(10)
                                    };
                                    ui_widgets::paint_squircle_filled(ui.painter(), r, 6.5, fill);
                                    ui.painter().text(
                                        r.center(),
                                        egui::Align2::CENTER_CENTER,
                                        lbl,
                                        FontId::proportional(11.5),
                                        if active { active_fg } else { t.text },
                                    );
                                    if resp.clicked() {
                                        self.prefs.date_preset = preset;
                                        if !self.configured_flp_dirs().is_empty() {
                                            trigger_scan = true;
                                        }
                                    }
                                }
                            });
                            ui.add_space(4.0);
                        }

                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);

                        // Custom date range inputs
                        ui.label(
                            RichText::new("Custom Range (YYYY-MM-DD, YYYY-MM, or YYYY)")
                                .size(11.0)
                                .strong()
                                .color(t.secondary),
                        );
                        ui.add_space(5.0);

                        let field_w = ((inner_w - 22.0) * 0.5).max(80.0);
                        let mut enter_pressed = false;
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let r1 = ui.add(
                                egui::TextEdit::singleline(&mut self.prefs.date_since)
                                    .id(Id::new("ek_date_since_edit"))
                                    .desired_width(field_w)
                                    .hint_text("From (e.g. 2026-06-01)"),
                            );
                            ui.label(RichText::new("–").size(12.0).color(t.secondary));
                            let r2 = ui.add(
                                egui::TextEdit::singleline(&mut self.prefs.date_until)
                                    .id(Id::new("ek_date_until_edit"))
                                    .desired_width(field_w)
                                    .hint_text("To (e.g. 2026-12-31)"),
                            );
                            if r1.changed() || r2.changed() {
                                if self.prefs.date_since.trim().is_empty()
                                    && self.prefs.date_until.trim().is_empty()
                                {
                                    self.prefs.date_preset = DatePreset::AllTime;
                                } else {
                                    self.prefs.date_preset = DatePreset::Custom;
                                }
                            }
                            if (r1.lost_focus() || r2.lost_focus())
                                && ctx.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                enter_pressed = true;
                            }
                        });

                        let validation = self.effective_date_bounds();
                        if let Err(ref err) = validation {
                            ui.add_space(4.0);
                            ui.label(RichText::new(err).size(11.0).color(t.warning));
                        } else if let Ok((s_opt, u_opt)) = validation
                            && (s_opt.is_some() || u_opt.is_some())
                        {
                            ui.add_space(4.0);
                            let s_txt = s_opt
                                .map(|d| d.to_string())
                                .unwrap_or_else(|| "earliest".to_string());
                            let u_txt = u_opt
                                .map(|d| d.to_string())
                                .unwrap_or_else(|| "today".to_string());
                            ui.label(
                                RichText::new(format!("Active: {s_txt} → {u_txt}"))
                                    .size(11.0)
                                    .color(t.secondary),
                            );
                        }

                        if let Some(ref analysis) = self.analysis
                            && let (Some(oldest), Some(newest)) =
                                (analysis.oldest_flp_date, analysis.newest_flp_date)
                        {
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(format!(
                                    "Folder span: {oldest} → {newest} ({}/{} FLPs)",
                                    analysis.total_flps_found,
                                    analysis.total_flps_before_date_filter
                                ))
                                .size(10.5)
                                .color(t.secondary),
                            );
                        }

                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let valid_ok = self.effective_date_bounds().is_ok();
                            let (app_r, app_resp) = ui.allocate_exact_size(
                                Vec2::new(112.0, 26.0),
                                if valid_ok {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::hover()
                                },
                            );
                            ui_widgets::paint_squircle_filled(
                                ui.painter(),
                                app_r,
                                7.0,
                                if !valid_ok {
                                    t.surface
                                } else if app_resp.hovered() {
                                    t.outline_hover
                                } else {
                                    t.icon_tint
                                },
                            );
                            ui.painter().text(
                                app_r.center(),
                                egui::Align2::CENTER_CENTER,
                                "Apply & Scan",
                                FontId::proportional(12.0),
                                if valid_ok { Color32::WHITE } else { t.secondary },
                            );
                            if (app_resp.clicked() || enter_pressed) && valid_ok {
                                if !self.configured_flp_dirs().is_empty() {
                                    trigger_scan = true;
                                }
                                self.date_open = false;
                            }

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if self.is_date_filter_active()
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Reset")
                                                    .size(12.0)
                                                    .color(t.secondary),
                                            )
                                            .frame(false),
                                        )
                                        .clicked()
                                {
                                    self.prefs.date_preset = DatePreset::AllTime;
                                    self.prefs.date_since.clear();
                                    self.prefs.date_until.clear();
                                    if !self.configured_flp_dirs().is_empty() {
                                        trigger_scan = true;
                                    }
                                    self.date_open = false;
                                }
                            });
                        });
                    });

                ui_widgets::paint_liquid_glass_panel_at(
                    ui.painter(),
                    bg_slot,
                    frame_resp.response.rect,
                    GlassDrawParams::overlay(14.0, t.is_dark(), glass_opacity, t.surface, true),
                    t.border,
                    glass_on,
                );
            });

        if trigger_scan {
            self.start_scan(Some(ctx));
        }

        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let outside_click = !self.date_opened_this_frame
            && ctx.input(|i| {
                i.pointer.primary_pressed()
                    && i.pointer
                        .interact_pos()
                        .is_some_and(|p| !area_resp.response.rect.contains(p))
            });
        self.date_opened_this_frame = false;
        if esc || outside_click {
            self.date_open = false;
        }
    }
}

impl eframe::App for EssentialKitApp {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.prefs);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let bg = self.theme.main_canvas_bg(self.wallpaper_avg_srgb);
        bg.to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let target_zoom = self.theme.ui_scale.clamp(UI_SCALE_MIN, UI_SCALE_MAX);
        if (ctx.zoom_factor() - target_zoom).abs() > 0.001 {
            ctx.set_zoom_factor(target_zoom);
        }

        #[cfg(windows)]
        if self.hwnd_raw == 0 {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(wh) = frame.window_handle()
                && let RawWindowHandle::Win32(h) = wh.as_raw()
            {
                self.hwnd_raw = h.hwnd.get();
            }
        }
        #[cfg(not(windows))]
        let _ = frame;

        if !self.glass_applied {
            self.sync_glass_backdrop();
        }
        if self.theme.liquid_glass && self.hwnd_raw != 0 {
            let geom = glass::query_window_monitor_geometry(self.hwnd_raw);
            liquid_glass_gl::set_frame_geometry(geom);
            self.maybe_refresh_wallpaper(ctx, self.wallpaper_sig.is_none());
        }

        if !self.window_revealed {
            self.startup_frames = self.startup_frames.saturating_add(1);
            if self.startup_frames >= 2 {
                self.sync_glass_backdrop();
                self.window_revealed = true;
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            } else {
                ctx.request_repaint();
            }
        }

        let focused = ctx.input(|i| i.focused);
        if !self.theme_applied || focused != self.last_focused {
            self.last_focused = focused;
            apply_openexplorer_visuals(ctx, &self.theme, focused);
            self.theme_applied = true;
        }

        ui_widgets::handle_frameless_resize(ctx);
        self.handle_zoom_shortcuts(ctx);
        self.refresh_existing_kit_flag(false);
        self.poll_background_tasks();
        self.handle_dropped_files(ctx);

        if self.audio.playing_key().is_some() {
            ctx.request_repaint_after(Duration::from_millis(25));
        } else if self.scanning || self.building {
            ctx.request_repaint_after(Duration::from_millis(80));
        }

        let is_hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());

        let sidebar_visible = self.render_sidebar(ctx);
        self.render_top_bar(ctx, sidebar_visible);
        self.render_inspector(ctx);
        self.render_main_pane(ctx);
        self.render_floating_pills(ctx);
        self.render_options_popover(ctx);
        self.render_folders_popover(ctx);
        self.render_date_popover(ctx);

        if is_hovering_files {
            let screen = ctx.screen_rect();
            let shift_held = ctx.input(|i| i.modifiers.shift);
            let has_existing = !self.configured_flp_dirs().is_empty();
            let painter = ctx.layer_painter(egui::LayerId::new(
                Order::Foreground,
                Id::new("ek_drop_overlay"),
            ));
            painter.rect_filled(screen, 0.0, Color32::from_black_alpha(165));
            ui_widgets::paint_squircle_stroke(
                &painter,
                screen.shrink(14.0),
                16.0,
                Stroke::new(2.2, self.theme.colors.icon_tint),
            );
            let headline = if shift_held && has_existing {
                "Drop to Add FLP Folder(s)"
            } else {
                "Drop FLP Folder(s) to Scan"
            };
            painter.text(
                screen.center(),
                egui::Align2::CENTER_CENTER,
                headline,
                FontId::proportional(22.0),
                self.theme.colors.text,
            );
            if has_existing && !shift_held {
                painter.text(
                    Pos2::new(screen.center().x, screen.center().y + 30.0),
                    egui::Align2::CENTER_CENTER,
                    "Hold Shift while dropping to add to existing folders",
                    FontId::proportional(13.0),
                    self.theme.colors.secondary,
                );
            }
        }
    }
}

fn format_multi_folder_summary(dirs: &[String]) -> String {
    let names: Vec<String> = dirs
        .iter()
        .map(|d| {
            let p = Path::new(d);
            let base = p.file_name().and_then(|s| s.to_str()).unwrap_or(d.as_str());
            if matches!(base.to_ascii_lowercase().as_str(), "flps" | "flp" | "projects")
                && let Some(parent) = p
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|s| s.to_str())
                && !parent.is_empty()
            {
                parent.to_string()
            } else {
                base.to_string()
            }
        })
        .collect();
    if names.len() <= 3 {
        format!("{} folders · {}", dirs.len(), names.join(", "))
    } else {
        format!(
            "{} folders · {}, {} +{}",
            dirs.len(),
            names[0],
            names[1],
            names.len() - 2
        )
    }
}

fn layout_single_line_truncated(
    painter: &egui::Painter,
    text: &str,
    font_id: FontId,
    color: Color32,
    max_width: f32,
) -> Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        TextFormat {
            font_id,
            color,
            ..Default::default()
        },
    );
    job.wrap.max_width = max_width.max(20.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    painter.layout_job(job)
}

fn shorten_home(path: &Path) -> String {
    let full = path.display().to_string();
    if let Some(home) = dirs::home_dir() {
        let home_str = home.display().to_string();
        if let Some(rest) = full.strip_prefix(&home_str) {
            return if rest.is_empty() {
                "~".to_string()
            } else {
                format!("~{rest}")
            };
        }
    }
    full
}

fn open_folder_in_explorer(dir: &Path) {
    #[cfg(windows)]
    {
        let _ = Command::new("explorer.exe").arg(dir).spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open").arg(dir).spawn();
    }
}

fn reveal_in_explorer(file: &Path) {
    #[cfg(windows)]
    {
        let _ = Command::new("explorer.exe")
            .arg("/select,")
            .arg(file)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        if let Some(parent) = file.parent() {
            let _ = Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

fn main() -> eframe::Result<()> {
    let initial_dirs: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("EssentialKit")
            .with_decorations(false)
            // Solid opaque swapchain: avoids Win11 DwmEnableBlurBehindWindow / transparent GL
            // swapchain random flicker while keeping DWMWCP_ROUND corners & GPU Liquid Glass!
            .with_transparent(false)
            .with_drag_and_drop(true)
            .with_visible(false)
            .with_inner_size([1240.0, 780.0])
            .with_min_inner_size([360.0, 420.0]),
        vsync: true,
        ..Default::default()
    };

    eframe::run_native(
        "EssentialKit",
        native_options,
        Box::new(move |cc| Ok(Box::new(EssentialKitApp::new(cc, initial_dirs)))),
    )
}
