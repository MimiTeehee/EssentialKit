//! Dedicated Scanner page: scan FL Studio `.flp` projects across one or more
//! folders, rank your most-used drum samples, filter by date & style (EDM vs. Trap),
//! resolve moved or ambiguous paths, audition inline waveforms, and import selected
//! samples safely into your open project.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{
    Align, ComboBox, Frame, Label, Layout, Margin, Panel, RichText, ScrollArea, Sense, TextEdit,
    Ui, vec2,
};

use super::{
    Action, PageContext, glass, player,
    sf_svg::{SfSymbol, paint_sf},
    theme,
    widgets::{checkbox, choice, empty_state, page_header, primary_button, section_title},
};
use crate::{
    config::FlpScannerSettings,
    core::{
        audio_engine::Status,
        flp_analyzer::{
            AnalysisResult, AnalyzeOptions, DatePreset, DrumStyle, SampleStats, ScanEvent, ScanJob,
        },
        flp_resolver::Resolved,
        module::Module,
    },
    utils::filesystem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum StatusFilter {
    #[default]
    All,
    Found,
    Ambiguous,
    Missing,
}

impl StatusFilter {
    const ALL: [Self; 4] = [Self::All, Self::Found, Self::Ambiguous, Self::Missing];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Found => "Found",
            Self::Ambiguous => "Ambiguous",
            Self::Missing => "Missing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FilterCacheKey {
    result_rev: u64,
    override_rev: u64,
    min_projects: usize,
    drums_only: bool,
    split_edm_trap: bool,
    style_filter: Option<DrumStyle>,
    status_filter: StatusFilter,
    category_filter: Option<String>,
    query: String,
}

pub struct State {
    job: Option<ScanJob>,
    phase: String,
    progress: Option<(usize, usize)>,
    result: Option<AnalysisResult>,
    result_rev: u64,
    override_rev: u64,
    cached_categories: BTreeSet<String>,
    cached_summary_text: String,
    cached_filter_key: Option<FilterCacheKey>,
    cached_visible_indices: Vec<usize>,
    selected: HashSet<String>,
    focused: Option<String>,
    style_overrides: HashMap<String, DrumStyle>,
    ambiguity_picks: HashMap<String, PathBuf>,
    search: String,
    style_filter: Option<DrumStyle>,
    status_filter: StatusFilter,
    category_filter: Option<String>,
    drums_only: bool,
    show_options: bool,
    edm_keyword_draft: String,
    error: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            job: None,
            phase: String::new(),
            progress: None,
            result: None,
            result_rev: 0,
            override_rev: 0,
            cached_categories: BTreeSet::new(),
            cached_summary_text: String::new(),
            cached_filter_key: None,
            cached_visible_indices: Vec::new(),
            selected: HashSet::new(),
            focused: None,
            style_overrides: HashMap::new(),
            ambiguity_picks: HashMap::new(),
            search: String::new(),
            style_filter: None,
            status_filter: StatusFilter::All,
            category_filter: None,
            drums_only: true,
            show_options: false,
            edm_keyword_draft: String::new(),
            error: None,
        }
    }
}

impl State {
    pub fn is_scanning(&self) -> bool {
        self.job.is_some()
    }

    pub fn result(&self) -> Option<&AnalysisResult> {
        self.result.as_ref()
    }

    pub fn phase(&self) -> &str {
        &self.phase
    }

    pub fn progress(&self) -> Option<(usize, usize)> {
        self.progress
    }

    pub fn stop(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.cancel();
            job.join();
        }
    }

    pub fn start_scan_with_settings(
        &mut self,
        settings: &crate::config::Settings,
        ctx: &egui::Context,
    ) {
        let mut merged = settings.flp_scanner.clone();
        merged.flp_dirs = settings.effective_scanner_flp_dirs();
        merged.search_dirs = settings.effective_scanner_search_dirs();
        self.start_scan(&merged, ctx);
    }

    pub fn start_scan(&mut self, cfg: &FlpScannerSettings, ctx: &egui::Context) {
        self.error = None;
        if cfg.flp_dirs.is_empty() {
            self.error = Some("Add at least one folder containing .flp projects first.".to_owned());
            return;
        }
        let (date_since, date_until) =
            match cfg.date_preset.bounds(&cfg.custom_since, &cfg.custom_until) {
                Ok(bounds) => bounds,
                Err(err) => {
                    self.error = Some(err);
                    return;
                }
            };

        let extensions = if cfg.wav_only {
            vec!["wav".to_owned()]
        } else {
            AnalyzeOptions::default().extensions
        };

        let options = AnalyzeOptions {
            search_dirs: cfg.search_dirs.clone(),
            auto_discover_fl: cfg.auto_discover_fl,
            recursive: cfg.recursive,
            include_backups: cfg.include_backups,
            only_used: cfg.only_used,
            sampler_only: cfg.sampler_only,
            extensions,
            extra_edm_keywords: cfg.extra_edm_keywords.clone(),
            date_since,
            date_until,
        };

        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match ScanJob::start(cfg.flp_dirs.clone(), options, wake) {
            Ok(job) => {
                self.stop();
                self.job = Some(job);
                self.phase = "Discovering .flp files…".to_owned();
                self.progress = None;
            }
            Err(err) => {
                self.error = Some(format!("Could not start the scanner: {err}"));
            }
        }
    }

    /// Returns `true` when a non-cancelled scan just finished and updated the fallback sample bank.
    pub fn poll(&mut self, min_projects: usize) -> bool {
        let Some(job) = &self.job else {
            return false;
        };
        let mut finished = None;
        while let Ok(event) = job.events.try_recv() {
            match event {
                ScanEvent::Discovering => {
                    self.phase = "Discovering .flp files…".to_owned();
                }
                ScanEvent::Indexing { search_dirs } => {
                    self.phase = if search_dirs > 0 {
                        format!("Indexing {search_dirs} search folder(s) & FL Studio paths…")
                    } else {
                        "Indexing FL Studio search paths…".to_owned()
                    };
                }
                ScanEvent::Progress { done, total, current } => {
                    self.progress = Some((done, total));
                    self.phase = format!("Scanning {done} / {total}: {current}");
                }
                ScanEvent::Finished(result) => {
                    finished = Some(*result);
                }
            }
        }

        if let Some(result) = finished {
            if let Some(mut job) = self.job.take() {
                job.join();
            }
            self.progress = None;
            self.phase.clear();
            if !result.cancelled {
                let bank = crate::core::flp_synth::build_fallback_bank(&result);
                crate::core::flp_synth::set_fallback_sample_bank(bank);
                self.selected.clear();
                for s in &result.samples {
                    if s.project_count >= min_projects && s.is_drum && s.resolved_path().is_some() {
                        self.selected.insert(s.key.clone());
                    }
                }
                if self.focused.as_ref().is_none_or(|k| !result.samples.iter().any(|s| &s.key == k))
                {
                    self.focused = result.samples.first().map(|s| s.key.clone());
                }
                let mut cats: BTreeSet<String> = BTreeSet::new();
                for s in &result.samples {
                    cats.insert(s.category.clone());
                }
                let date_span = match (result.oldest_flp_date, result.newest_flp_date) {
                    (Some(a), Some(b)) => format!(" · {a} – {b}"),
                    _ => String::new(),
                };
                let skipped = if result.skipped_by_date > 0 {
                    format!(" ({} outside date range)", result.skipped_by_date)
                } else {
                    String::new()
                };
                self.cached_summary_text = format!(
                    "{}/{} projects parsed{skipped}{date_span} · {} indexed audio files",
                    result.parsed_flps, result.total_flps_found, result.indexed_audio_files
                );
                self.cached_categories = cats;
                self.result_rev = self.result_rev.wrapping_add(1);
                self.cached_filter_key = None;
                self.result = Some(result);
                return true;
            }
        }
        false
    }

    fn effective_style(&self, sample: &SampleStats) -> DrumStyle {
        self.style_overrides.get(&sample.key).copied().unwrap_or(sample.style)
    }

    fn effective_path<'a>(&'a self, sample: &'a SampleStats) -> Option<&'a Path> {
        match &sample.resolved {
            Resolved::Found(path) => Some(path.as_path()),
            Resolved::Ambiguous(_) => self.ambiguity_picks.get(&sample.key).map(PathBuf::as_path),
            Resolved::Missing => None,
        }
    }

    /// Returns the paths of currently selected samples that have a concrete file on disk.
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        let Some(result) = &self.result else {
            return Vec::new();
        };
        result
            .samples
            .iter()
            .filter(|s| self.selected.contains(&s.key))
            .filter_map(|s| self.effective_path(s).map(Path::to_path_buf))
            .collect()
    }
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::FlpScanner);
    let palette = cx.palette;

    // Top configuration card in its own Panel::top so the gap below it is always an exact 12px.
    Panel::top("flp_controls")
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().outer_margin(Margin { bottom: glass::GAP, ..Margin::ZERO }))
        .show(ui, |ui| {
            glass::show(ui, palette, glass::SHEET, |ui| {
                let width = ui.available_width();
                ui.set_width(width);
                ui.set_max_width(width);
                ui.spacing_mut().item_spacing.y = 8.0;
                top_controls(state, ui, cx);
                if state.show_options {
                    ui.separator();
                    advanced_options(state, ui, cx);
                }
                if let Some(error) = &state.error {
                    ui.label(RichText::new(error).color(palette.error));
                }
                if state.is_scanning() {
                    ui.horizontal(|ui| {
                        let frac = state
                            .progress
                            .map(|(d, t)| if t == 0 { 0.0 } else { d as f32 / t as f32 })
                            .unwrap_or(0.0);
                        let w = (ui.available_width() - 90.0).max(120.0);
                        theme::progress_bar(ui, palette, frac, &state.phase, w);
                        if ui.button("Cancel").clicked()
                            && let Some(job) = &state.job
                        {
                            job.cancel();
                        }
                    });
                }
            });
        });

    if state.result.is_none() {
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
            empty_state(
                ui,
                palette,
                "Scan FL Studio projects to build your essentials",
                "Add one or more folders containing .flp files (or drop folders here), then \
                 click Scan projects. Everything is read-only — your projects and samples are \
                 never changed.",
                |ui| {
                    if primary_button(ui, palette, "Add FLP folders…").clicked() {
                        cx.actions.push(Action::ChooseFlpFolders);
                    }
                    if !cx.settings.effective_scanner_flp_dirs().is_empty()
                        && ui.button("Scan now").clicked()
                    {
                        state.start_scan_with_settings(cx.settings, ui.ctx());
                    }
                },
            );
        });
        return;
    }

    // Bottom action bar reserved first so main table & inspector take remaining height cleanly.
    let selected_paths = state.selected_paths();
    let selected_count = selected_paths.len();
    let split_edm_trap = cx.settings.flp_scanner.split_edm_trap;

    Panel::bottom("flp_import_bar")
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().outer_margin(Margin { top: glass::GAP, ..Margin::ZERO }))
        .show(ui, |ui| {
            glass::show(ui, palette, Margin::symmetric(14, 10), |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let msg = if selected_count == 0 {
                        "Tick resolved samples above to import them into your kit.".to_owned()
                    } else if cx.library.is_some() {
                        format!("{selected_count} sample(s) ready to import into the open project")
                    } else {
                        format!("{selected_count} sample(s) selected — opens New Project on import")
                    };
                    ui.label(RichText::new(msg).color(palette.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let label = if selected_count == 0 {
                            "Import selected".to_owned()
                        } else {
                            format!("Import {selected_count} selected…")
                        };
                        let enabled = selected_count > 0 && !cx.busy;
                        if ui
                            .add_enabled_ui(enabled, |ui| primary_button(ui, palette, &label))
                            .inner
                            .clicked()
                        {
                            cx.actions.push(Action::ImportFlpSamples(selected_paths));
                        }
                    });
                });
            });
        });

    // Main split view: ranked table on left, Tahoe inspector on right.
    let wide = ui.available_width() > 760.0;
    if wide {
        let margin = Margin { left: 10, ..glass::SHEET };
        let inspector_frame = Frame::new()
            .outer_margin(Margin { left: glass::GAP, ..Margin::ZERO })
            .inner_margin(margin);
        Panel::right("flp_inspector")
            .default_size(310.0)
            .size_range(260.0..=440.0)
            .show_separator_line(false)
            .frame(inspector_frame)
            .show(ui, |ui| {
                glass::behind(ui, palette, margin);
                inspector_panel(state, ui, cx, split_edm_trap);
            });
    }

    glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
        results_panel(state, ui, cx, split_edm_trap);
    });
}

fn top_controls(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let scanning = state.is_scanning();

    // Row 1: Primary scan actions & options toggle.
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ui
            .add_enabled_ui(!scanning, |ui| {
                theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Plus),
                    "Add FLP folders…",
                    28.0,
                    false,
                    false,
                    palette,
                )
            })
            .inner
            .clicked()
        {
            cx.actions.push(Action::ChooseFlpFolders);
        }
        let effective_flp_dirs = cx.settings.effective_scanner_flp_dirs();
        let can_scan = !scanning && !effective_flp_dirs.is_empty();
        if ui
            .add_enabled_ui(can_scan, |ui| primary_button(ui, palette, "Scan projects"))
            .inner
            .clicked()
        {
            state.start_scan_with_settings(cx.settings, ui.ctx());
        }
        if theme::draw_glass_capsule_button(
            ui,
            Some(SfSymbol::SliderHorizontal3),
            "Options",
            28.0,
            state.show_options,
            false,
            palette,
        )
        .clicked()
        {
            state.show_options = !state.show_options;
        }
    });

    // Row 2: Date range & minimum project count threshold.
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Date").color(palette.muted));
        let preset = &mut cx.settings.flp_scanner.date_preset;
        ComboBox::from_id_salt("flp_date_preset")
            .selected_text(preset.label())
            .width(120.0)
            .show_ui(ui, |ui| {
                for opt in DatePreset::ALL {
                    choice(ui, preset, opt, opt.label());
                }
            });
        if *preset == DatePreset::Custom {
            ui.add(
                TextEdit::singleline(&mut cx.settings.flp_scanner.custom_since)
                    .hint_text("YYYY-MM-DD")
                    .desired_width(88.0),
            );
            ui.label("to");
            ui.add(
                TextEdit::singleline(&mut cx.settings.flp_scanner.custom_until)
                    .hint_text("YYYY-MM-DD")
                    .desired_width(88.0),
            );
        }

        let max_proj = state
            .result
            .as_ref()
            .and_then(|r| r.samples.iter().map(|s| s.project_count).max())
            .unwrap_or(10)
            .clamp(2, 100);
        ui.label(RichText::new("Min projects").color(palette.muted));
        let mut min_f = cx.settings.flp_scanner.min_projects as f32;
        if theme::draw_tahoe_slider(ui, &mut min_f, 1.0..=(max_proj as f32), 92.0, palette)
            .changed()
        {
            cx.settings.flp_scanner.min_projects = min_f.round().max(1.0) as usize;
        }
        ui.label(
            RichText::new(format!("{}", cx.settings.flp_scanner.min_projects))
                .small()
                .color(palette.text),
        );
    });

    // Row 3: FLP folder chips (global + local).
    if !cx.settings.global_project_folders.is_empty()
        || !cx.settings.flp_scanner.flp_dirs.is_empty()
    {
        let mut remove_idx = None;
        let mut remove_global_idx = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Folders").small().color(palette.muted));
            for (idx, dir) in cx.settings.global_project_folders.iter().enumerate() {
                let short = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| dir.display().to_string());
                if ui
                    .add_enabled_ui(!scanning, |ui| {
                        theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::Globe),
                            &short,
                            24.0,
                            false,
                            false,
                            palette,
                        )
                    })
                    .inner
                    .on_hover_text(format!("Global folder: {} (click to remove from Global Folders)", dir.display()))
                    .clicked()
                {
                    remove_global_idx = Some(idx);
                }
            }
            for (idx, dir) in cx.settings.flp_scanner.flp_dirs.iter().enumerate() {
                if cx.settings.global_project_folders.iter().any(|g| g == dir) {
                    continue;
                }
                let short = dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_owned)
                    .unwrap_or_else(|| dir.display().to_string());
                if ui
                    .add_enabled_ui(!scanning, |ui| {
                        theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::Xmark),
                            &short,
                            24.0,
                            false,
                            false,
                            palette,
                        )
                    })
                    .inner
                    .on_hover_text(format!("{} (click to remove)", dir.display()))
                    .clicked()
                {
                    remove_idx = Some(idx);
                }
            }
            if cx.settings.flp_scanner.flp_dirs.len() > 1
                && ui
                    .add_enabled_ui(!scanning, |ui| {
                        theme::draw_glass_capsule_button(
                            ui,
                            None,
                            "Clear local",
                            24.0,
                            false,
                            false,
                            palette,
                        )
                    })
                    .inner
                    .clicked()
            {
                cx.settings.flp_scanner.flp_dirs.clear();
            }
        });
        if let Some(idx) = remove_global_idx {
            cx.settings.global_project_folders.remove(idx);
        }
        if let Some(idx) = remove_idx {
            cx.settings.flp_scanner.flp_dirs.remove(idx);
        }
    }
}

fn advanced_options(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let cfg = &mut cx.settings.flp_scanner;
    ui.horizontal_wrapped(|ui| {
        checkbox(ui, &mut cfg.auto_discover_fl, "Auto-discover FL Studio search paths");
        checkbox(ui, &mut cfg.recursive, "Include subfolders");
        checkbox(ui, &mut cfg.include_backups, "Include FL backup .flp files");
        checkbox(ui, &mut cfg.only_used, "Used channels only (notes / playlist)");
        checkbox(ui, &mut cfg.sampler_only, "Sampler channels only");
        checkbox(ui, &mut cfg.wav_only, "WAV only");
        checkbox(ui, &mut cfg.split_edm_trap, "Tag EDM vs. Trap");
    });

    // Extra search folders
    let mut remove_search = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button("+ Add sample search folder…").clicked() {
            cx.actions.push(Action::ChooseFlpSearchFolder);
        }
        for (idx, dir) in cfg.search_dirs.iter().enumerate() {
            let short = dir
                .file_name()
                .and_then(|n| n.to_str())
                .map(str::to_owned)
                .unwrap_or_else(|| dir.display().to_string());
            if ui
                .button(format!("{short}  ×"))
                .on_hover_text(format!("{} (click to remove)", dir.display()))
                .clicked()
            {
                remove_search = Some(idx);
            }
        }
    });
    if let Some(idx) = remove_search {
        cfg.search_dirs.remove(idx);
    }

    // Extra EDM keywords
    if cfg.split_edm_trap {
        let mut remove_kw = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Extra EDM kit keywords:").small().color(palette.muted));
            let resp = ui.add(
                TextEdit::singleline(&mut state.edm_keyword_draft)
                    .hint_text("e.g. Dylan Brady")
                    .desired_width(150.0),
            );
            let add_clicked = ui.button("Add").clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
            if add_clicked {
                let kw = state.edm_keyword_draft.trim().to_owned();
                if !kw.is_empty()
                    && !cfg.extra_edm_keywords.iter().any(|k| k.eq_ignore_ascii_case(&kw))
                {
                    cfg.extra_edm_keywords.push(kw);
                }
                state.edm_keyword_draft.clear();
            }
            for (idx, kw) in cfg.extra_edm_keywords.iter().enumerate() {
                if ui.button(format!("{kw} ×")).clicked() {
                    remove_kw = Some(idx);
                }
            }
        });
        if let Some(idx) = remove_kw {
            cfg.extra_edm_keywords.remove(idx);
        }
    }
}

fn results_panel(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, split_edm_trap: bool) {
    let palette = cx.palette;
    let min_projects = cx.settings.flp_scanner.min_projects;

    // Cached summary line & categories
    let failed_count = match &state.result {
        Some(result) => result.failed_flps.len(),
        None => return,
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(&state.cached_summary_text).small().color(palette.muted));
        if failed_count > 0 {
            ui.label(
                RichText::new(format!("· {failed_count} unreadable .flp skipped"))
                    .small()
                    .color(palette.warning),
            );
        }
    });

    ui.add_space(6.0);

    // Filter toolbar
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        theme::draw_search_pill(
            ui,
            egui::Id::unique("flp_scanner_search"),
            &mut state.search,
            "Filter samples or projects",
            185.0,
            palette,
        );

        checkbox(ui, &mut state.drums_only, "Drums only");

        if split_edm_trap {
            let st_idx = match state.style_filter {
                None => 0,
                Some(DrumStyle::Trap) => 1,
                Some(DrumStyle::Edm) => 2,
            };
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                egui::Id::unique("flp_scanner_style_tabs"),
                &["All", "Trap", "EDM"],
                st_idx,
                160.0,
                26.0,
                palette,
            ) {
                state.style_filter = match clicked {
                    1 => Some(DrumStyle::Trap),
                    2 => Some(DrumStyle::Edm),
                    _ => None,
                };
            }
        }

        ComboBox::from_id_salt("flp_status_filter")
            .selected_text(format!("Status: {}", state.status_filter.label()))
            .width(120.0)
            .show_ui(ui, |ui| {
                for st in StatusFilter::ALL {
                    choice(ui, &mut state.status_filter, st, st.label());
                }
            });

        let cat_label = state.category_filter.as_deref().unwrap_or("All categories");
        ComboBox::from_id_salt("flp_cat_filter").selected_text(cat_label).width(130.0).show_ui(
            ui,
            |ui| {
                choice(ui, &mut state.category_filter, None, "All categories");
                for cat in &state.cached_categories {
                    choice(ui, &mut state.category_filter, Some(cat.clone()), cat);
                }
            },
        );
    });

    // Compute visible indices only when result, overrides, or filters change
    let query = state.search.trim().to_lowercase();
    let filter_key = FilterCacheKey {
        result_rev: state.result_rev,
        override_rev: state.override_rev,
        min_projects,
        drums_only: state.drums_only,
        split_edm_trap,
        style_filter: state.style_filter,
        status_filter: state.status_filter,
        category_filter: state.category_filter.clone(),
        query,
    };
    if state.cached_filter_key.as_ref() != Some(&filter_key) {
        let Some(result) = &state.result else {
            return;
        };
        let q = filter_key.query.as_str();
        let next_visible: Vec<usize> = result
            .samples
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                if s.project_count < min_projects {
                    return false;
                }
                if state.drums_only && !s.is_drum {
                    return false;
                }
                if split_edm_trap
                    && let Some(sf) = state.style_filter
                    && state.effective_style(s) != sf
                {
                    return false;
                }
                if let Some(cat) = &state.category_filter
                    && &s.category != cat
                {
                    return false;
                }
                let status_ok = match state.status_filter {
                    StatusFilter::All => true,
                    StatusFilter::Found => state.effective_path(s).is_some(),
                    StatusFilter::Ambiguous => matches!(s.resolved, Resolved::Ambiguous(_)),
                    StatusFilter::Missing => matches!(s.resolved, Resolved::Missing),
                };
                if !status_ok {
                    return false;
                }
                if !q.is_empty() {
                    let hit_name = s.filename.to_lowercase().contains(q);
                    let hit_cat = s.category.to_lowercase().contains(q);
                    let hit_proj = s.projects.iter().any(|p| p.to_lowercase().contains(q));
                    if !hit_name && !hit_cat && !hit_proj {
                        return false;
                    }
                }
                true
            })
            .map(|(i, _)| i)
            .collect();
        state.cached_visible_indices = next_visible;
        state.cached_filter_key = Some(filter_key);
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Showing {} sample(s)", state.cached_visible_indices.len()))
                .small()
                .color(palette.muted),
        );
        if ui.small_button("Select all found").clicked()
            && let Some(result) = &state.result
        {
            for &idx in &state.cached_visible_indices {
                let s = &result.samples[idx];
                if state.effective_path(s).is_some() {
                    state.selected.insert(s.key.clone());
                }
            }
        }
        if ui.small_button("Clear selection").clicked() {
            state.selected.clear();
        }
    });

    ui.separator();

    let row_height = 36.0;
    let total_rows = state.cached_visible_indices.len();
    ScrollArea::vertical().id_salt("flp_ranked_rows").auto_shrink(false).show_rows(
        ui,
        row_height,
        total_rows,
        |ui, range| {
            let Some(result) = &state.result else {
                return;
            };
            for row_pos in range {
                let sample_idx = state.cached_visible_indices[row_pos];
                let sample = &result.samples[sample_idx];
                let preview_id = -(sample_idx as i64 + 1);
                let focused = state.focused.as_deref() == Some(sample.key.as_str());
                let resolved_path = state.effective_path(sample).map(Path::to_path_buf);
                let style = state.effective_style(sample);

                let (row_rect, row_resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                glass::row(ui.painter(), palette, row_rect, &row_resp, focused);
                if row_resp.clicked() {
                    state.focused = Some(sample.key.clone());
                }
                if row_resp.double_clicked()
                    && let Some(ref p) = resolved_path
                {
                    cx.audio.player.play(preview_id, p, 0.0);
                }

                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(row_rect.shrink2(vec2(8.0, 2.0))),
                    |ui| {
                        ui.horizontal_centered(|ui| {
                            // Selection checkbox
                            let mut checked = state.selected.contains(&sample.key);
                            if ui
                                .add_enabled_ui(resolved_path.is_some(), |ui| {
                                    super::widgets::checkbox_box(ui, &mut checked)
                                })
                                .inner
                                .changed()
                            {
                                if checked {
                                    state.selected.insert(sample.key.clone());
                                } else {
                                    state.selected.remove(&sample.key);
                                }
                            }

                            // Play / Pause button
                            let is_playing = cx.audio.player.sample() == Some(preview_id)
                                && cx.audio.player.status() == Status::Playing;
                            let (btn_rect, play_resp) =
                                ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            let sym =
                                if is_playing { SfSymbol::PauseFill } else { SfSymbol::PlayFill };
                            let col = if resolved_path.is_some() {
                                if is_playing || play_resp.hovered() {
                                    palette.accent
                                } else {
                                    palette.text
                                }
                            } else {
                                palette.muted.gamma_multiply(0.4)
                            };
                            paint_sf(ui.painter(), sym, btn_rect.shrink(3.0), col);
                            if play_resp.clicked()
                                && let Some(ref p) = resolved_path
                            {
                                state.focused = Some(sample.key.clone());
                                if is_playing {
                                    cx.audio.player.set_paused(true);
                                } else {
                                    cx.audio.player.play(preview_id, p, 0.0);
                                }
                            }

                            // Rank & project count
                            ui.add_sized(
                                vec2(32.0, 20.0),
                                Label::new(
                                    RichText::new(format!("#{}", row_pos + 1))
                                        .small()
                                        .monospace()
                                        .color(palette.muted),
                                ),
                            );
                            ui.add_sized(
                                vec2(52.0, 20.0),
                                Label::new(
                                    RichText::new(format!("{} proj", sample.project_count))
                                        .font(theme::strong(12.5))
                                        .color(palette.accent),
                                ),
                            );

                            // Filename
                            let name_w = (ui.available_width() - 250.0).clamp(110.0, 320.0);
                            ui.add_sized(
                                vec2(name_w, 20.0),
                                Label::new(RichText::new(&sample.filename).color(palette.text))
                                    .truncate(),
                            );

                            // Inline waveform thumbnail
                            if let Some(ref p) = resolved_path {
                                ui.allocate_ui(vec2(72.0, 22.0), |ui| {
                                    player::thumbnail_path(ui, palette, cx.audio, p, preview_id);
                                });
                            } else {
                                ui.add_space(72.0);
                            }

                            // Category + Style + Status badges
                            ui.label(RichText::new(&sample.category).small().color(palette.muted));
                            if split_edm_trap {
                                let st_col = if style == DrumStyle::Edm {
                                    palette.accent
                                } else {
                                    palette.muted
                                };
                                ui.label(RichText::new(style.as_str()).small().color(st_col));
                            }

                            let (status_txt, status_col) = match &sample.resolved {
                                Resolved::Found(_) => ("Found", palette.live),
                                Resolved::Ambiguous(cands) => {
                                    if state.ambiguity_picks.contains_key(&sample.key) {
                                        ("Chosen", palette.live)
                                    } else {
                                        let _ = cands;
                                        ("Ambiguous", palette.warning)
                                    }
                                }
                                Resolved::Missing => ("Missing", palette.error),
                            };
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(status_txt).small().color(status_col));
                            });
                        });
                    },
                );
            }
        },
    );
}

fn inspector_panel(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, split_edm_trap: bool) {
    let palette = cx.palette;
    let Some(focused_key) = state.focused.clone() else {
        ui.label(RichText::new("Select a sample to inspect it.").color(palette.muted));
        return;
    };
    let Some((sample_idx, sample)) = state
        .result
        .as_ref()
        .and_then(|r| r.samples.iter().enumerate().find(|(_, s)| s.key == focused_key))
        .map(|(i, s)| (i, s.clone()))
    else {
        return;
    };

    let preview_id = -(sample_idx as i64 + 1);
    let resolved_path = state.effective_path(&sample).map(Path::to_path_buf);
    let style = state.effective_style(&sample);

    ScrollArea::vertical().id_salt("flp_inspector_scroll").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;
        section_title(ui, palette, &sample.filename);
        ui.label(
            RichText::new(format!(
                "{} · Used in {} project(s) · {} total hits",
                sample.category, sample.project_count, sample.total_hits
            ))
            .small()
            .color(palette.muted),
        );

        // Waveform & auditioning
        if let Some(ref p) = resolved_path {
            player::waveform_path(ui, palette, cx.audio, p, preview_id, 62.0);
            ui.horizontal(|ui| {
                let is_playing = cx.audio.player.sample() == Some(preview_id)
                    && cx.audio.player.status() == Status::Playing;
                if ui.button(if is_playing { "Pause" } else { "Play" }).clicked() {
                    if is_playing {
                        cx.audio.player.set_paused(true);
                    } else {
                        cx.audio.player.play(preview_id, p, 0.0);
                    }
                }
                if ui.button("Reveal in Explorer").clicked()
                    && let Err(err) = filesystem::reveal(p)
                {
                    cx.actions.push(Action::Report(format!("Could not open folder: {err}")));
                }
            });
        }

        // EDM vs. Trap toggle
        if split_edm_trap {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Style: {}", style.as_str())).color(palette.text));
                let target = style.toggled();
                if ui.button(format!("Move to {}", target.as_str())).clicked() {
                    state.style_overrides.insert(sample.key.clone(), target);
                    state.override_rev = state.override_rev.wrapping_add(1);
                }
            });
        }

        // Explicit Ambiguous candidate chooser (never silently guesses!)
        if let Resolved::Ambiguous(candidates) = &sample.resolved {
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "Ambiguous match ({} files share this name). Choose the right one:",
                    candidates.len()
                ))
                .color(palette.warning),
            );
            let chosen = state.ambiguity_picks.get(&sample.key).cloned();
            for (ci, cand) in candidates.iter().enumerate() {
                let is_chosen = chosen.as_ref() == Some(cand);
                let cand_preview_id = -(100_000 + (sample_idx as i64) * 100 + ci as i64);
                ui.horizontal(|ui| {
                    if ui.small_button("Play").clicked() {
                        cx.audio.player.play(cand_preview_id, cand, 0.0);
                    }
                    if ui.radio(is_chosen, cand.display().to_string()).clicked() {
                        state.ambiguity_picks.insert(sample.key.clone(), cand.clone());
                        state.selected.insert(sample.key.clone());
                        state.override_rev = state.override_rev.wrapping_add(1);
                    }
                });
            }
        } else if matches!(sample.resolved, Resolved::Missing) {
            ui.separator();
            ui.label(
                RichText::new(
                    "Not found on disk. Add the folder where these drums moved under Options \
                     and scan again.",
                )
                .color(palette.error),
            );
        } else if let Some(ref p) = resolved_path {
            ui.separator();
            ui.label(RichText::new("Resolved path").small().color(palette.muted));
            ui.add(Label::new(RichText::new(p.display().to_string()).small()).wrap());
        }

        // Projects list
        ui.separator();
        ui.label(
            RichText::new(format!("Used in {} project(s)", sample.projects.len()))
                .font(theme::strong(13.0))
                .color(palette.text),
        );
        for proj in &sample.projects {
            ui.label(RichText::new(format!("• {proj}")).small().color(palette.muted));
        }

        if !sample.raw_paths.is_empty() {
            ui.separator();
            ui.label(RichText::new("FLP reference path(s)").small().color(palette.muted));
            for raw in &sample.raw_paths {
                ui.add(Label::new(RichText::new(raw).small().color(palette.muted)).wrap());
            }
        }
    });
}
