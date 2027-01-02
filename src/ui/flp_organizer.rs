//! Organizer page: native macOS 26 Tahoe 4-step organizer with automatic folder
//! convention inference, subfolder exclusions (e.g. skip `Drums`), 3-stage recording
//! detection, diff preview, and 1-click Undo.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

use egui::{
    Align, ComboBox, Context, CornerRadius, CursorIcon, FontId, Frame, Id, Label, Layout, Margin,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, vec2,
};

use super::{
    Action, PageContext, glass,
    sf_svg::{SfSymbol, paint_sf},
    theme,
    widgets::{checkbox, checkbox_box, choice, page_header, primary_button, section_title},
};
use crate::{
    config::FlpScannerSettings,
    core::{
        flp_organizer::{
            AnalyzeEvent, AnalyzeJob, AnalyzeResult, ApplyMode, ApplyResult, ConventionConfidence,
            FolderConvention, OrganizeJournal, OrganizeOptions, PlanStatus, PlannedMove,
            ProjectBucket, RecordingClass, UndoResult, UnitKind, YearSource, build_move_plan,
            execute_plan, list_batches, list_root_subfolders, render_pattern, undo_batch,
        },
        module::Module,
    },
    utils::filesystem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Step {
    #[default]
    Folder = 0,
    Convention = 1,
    Preview = 2,
    Apply = 3,
}

impl Step {
    const LABELS: [&'static str; 4] = ["Folder", "Layout", "Preview", "Apply"];

    fn from_index(idx: usize) -> Self {
        match idx {
            0 => Self::Folder,
            1 => Self::Convention,
            2 => Self::Preview,
            _ => Self::Apply,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ScopeMode {
    #[default]
    OrganizeRoot,
    SortInboxIntoRoot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PreviewFilter {
    #[default]
    All,
    ToBeats,
    ToRecordings,
    NeedsReview,
    Conflicts,
}

impl PreviewFilter {
    const ALL: [Self; 5] =
        [Self::All, Self::ToBeats, Self::ToRecordings, Self::NeedsReview, Self::Conflicts];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::ToBeats => "Beats",
            Self::ToRecordings => "Recordings",
            Self::NeedsReview => "Review",
            Self::Conflicts => "Conflicts",
        }
    }
}

pub struct State {
    step: Step,
    show_history: bool,
    root_dir: Option<PathBuf>,
    inbox_dir: Option<PathBuf>,
    /// Immediate subfolders discovered under `root_dir`: `(path, name)`.
    root_subfolders: Vec<(PathBuf, String)>,
    subfolders_loaded_for: Option<PathBuf>,
    /// Normalized lowercase paths excluded from scanning, layout inference, and moves.
    excluded_keys: HashSet<String>,
    /// Custom excluded paths (including deeper subfolders added via folder picker).
    excluded_paths: Vec<PathBuf>,
    scope_mode: ScopeMode,
    skip_backups: bool,
    preserve_project_folders: bool,
    move_companion_demos: bool,
    year_source: YearSource,
    extra_keywords: Vec<String>,
    keyword_draft: String,

    analyze_job: Option<AnalyzeJob>,
    analyze_phase: String,
    analyze_progress: Option<(usize, usize)>,
    analysis: Option<AnalyzeResult>,
    convention: Option<FolderConvention>,

    bucket_overrides: HashMap<usize, ProjectBucket>,
    year_overrides: HashMap<usize, u16>,
    enabled_overrides: HashMap<usize, bool>,
    cached_plan: Vec<PlannedMove>,
    plan_dirty: bool,
    preview_filter: PreviewFilter,
    hide_in_place: bool,
    preview_search: String,

    apply_mode: ApplyMode,
    backup_before_move: bool,
    last_apply: Option<ApplyResult>,
    last_undo: Option<UndoResult>,
    history_cache: Vec<(PathBuf, OrganizeJournal)>,
    history_loaded: bool,
    error: Option<String>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            step: Step::Folder,
            show_history: false,
            root_dir: None,
            inbox_dir: None,
            root_subfolders: Vec::new(),
            subfolders_loaded_for: None,
            excluded_keys: HashSet::new(),
            excluded_paths: Vec::new(),
            scope_mode: ScopeMode::OrganizeRoot,
            skip_backups: true,
            preserve_project_folders: true,
            move_companion_demos: true,
            year_source: YearSource::ExistingFolderOrModified,
            extra_keywords: Vec::new(),
            keyword_draft: String::new(),
            analyze_job: None,
            analyze_phase: String::new(),
            analyze_progress: None,
            analysis: None,
            convention: None,
            bucket_overrides: HashMap::new(),
            year_overrides: HashMap::new(),
            enabled_overrides: HashMap::new(),
            cached_plan: Vec::new(),
            plan_dirty: true,
            preview_filter: PreviewFilter::All,
            hide_in_place: true,
            preview_search: String::new(),
            apply_mode: ApplyMode::Move,
            backup_before_move: true,
            last_apply: None,
            last_undo: None,
            history_cache: Vec::new(),
            history_loaded: false,
            error: None,
        }
    }
}

fn norm_key(p: &Path) -> String {
    p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

impl State {
    pub fn root_dir(&self) -> Option<&Path> {
        self.root_dir.as_deref()
    }

    pub fn set_root_dir(&mut self, dir: PathBuf) {
        self.root_dir = Some(dir);
        self.subfolders_loaded_for = None;
        self.error = None;
        self.refresh_subfolders();
    }

    pub fn set_inbox_dir(&mut self, dir: PathBuf) {
        self.inbox_dir = Some(dir);
        self.scope_mode = ScopeMode::SortInboxIntoRoot;
        self.error = None;
    }

    pub fn exclude_dir(&mut self, dir: PathBuf) {
        let key = norm_key(&dir);
        if self.excluded_keys.insert(key) {
            self.excluded_paths.push(dir);
        }
    }

    fn toggle_subfolder(&mut self, dir: &Path) {
        let key = norm_key(dir);
        if self.excluded_keys.contains(&key) {
            self.excluded_keys.remove(&key);
            self.excluded_paths.retain(|p| norm_key(p) != key);
        } else {
            self.excluded_keys.insert(key);
            self.excluded_paths.push(dir.to_path_buf());
        }
    }

    fn refresh_subfolders(&mut self) {
        let Some(root) = self.root_dir.clone() else {
            self.root_subfolders.clear();
            self.subfolders_loaded_for = None;
            return;
        };
        if self.subfolders_loaded_for.as_ref() == Some(&root) {
            return;
        }
        self.subfolders_loaded_for = Some(root.clone());
        self.root_subfolders.clear();
        self.excluded_keys.clear();
        self.excluded_paths.clear();
        for (path, name, default_excluded) in list_root_subfolders(&root) {
            if default_excluded {
                let key = norm_key(&path);
                self.excluded_keys.insert(key);
                self.excluded_paths.push(path.clone());
            }
            self.root_subfolders.push((path, name));
        }
    }

    pub fn is_analyzing(&self) -> bool {
        self.analyze_job.is_some()
    }

    pub fn stop(&mut self) {
        if let Some(mut job) = self.analyze_job.take() {
            job.cancel();
            job.join();
        }
    }

    pub fn analysis(&self) -> Option<&AnalyzeResult> {
        self.analysis.as_ref()
    }

    pub fn convention(&self) -> Option<&FolderConvention> {
        self.convention.as_ref()
    }

    pub fn last_apply(&self) -> Option<&ApplyResult> {
        self.last_apply.as_ref()
    }

    pub fn start_analysis(&mut self, scanner_cfg: &FlpScannerSettings, ctx: &Context) {
        self.error = None;
        self.last_apply = None;
        self.last_undo = None;
        let Some(root_dir) = self.root_dir.clone() else {
            self.error = Some("Choose a projects folder first.".to_owned());
            return;
        };
        if !root_dir.is_dir() {
            self.error = Some(format!("Folder not found: {}", root_dir.display()));
            return;
        }
        let inbox_dir = if self.scope_mode == ScopeMode::SortInboxIntoRoot {
            let Some(inbox) = self.inbox_dir.clone() else {
                self.error = Some("Choose an inbox folder first.".to_owned());
                return;
            };
            if !inbox.is_dir() {
                self.error = Some(format!("Folder not found: {}", inbox.display()));
                return;
            }
            Some(inbox)
        } else {
            None
        };

        let opts = OrganizeOptions {
            root_dir,
            inbox_dir,
            excluded_dirs: self.excluded_paths.clone(),
            skip_backups: self.skip_backups,
            preserve_project_folders: self.preserve_project_folders,
            move_companion_demos: self.move_companion_demos,
            year_source: self.year_source,
            search_dirs: scanner_cfg.search_dirs.clone(),
            auto_discover_fl: scanner_cfg.auto_discover_fl,
            extra_recording_keywords: self.extra_keywords.clone(),
        };

        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match AnalyzeJob::start(opts, wake) {
            Ok(job) => {
                self.stop();
                self.analyze_job = Some(job);
                self.analyze_phase = "Scanning…".to_owned();
                self.analyze_progress = None;
            }
            Err(err) => {
                self.error = Some(format!("Could not start analysis: {err}"));
            }
        }
    }

    pub fn poll(&mut self) {
        let Some(job) = &self.analyze_job else {
            return;
        };
        let mut finished = None;
        while let Ok(ev) = job.events.try_recv() {
            match ev {
                AnalyzeEvent::Discovering => {
                    self.analyze_phase = "Scanning…".to_owned();
                }
                AnalyzeEvent::Progress { done, total, current } => {
                    self.analyze_progress = Some((done, total));
                    self.analyze_phase = format!("{done} / {total} · {current}");
                }
                AnalyzeEvent::Finished(res) => {
                    finished = Some(*res);
                }
            }
        }
        if let Some(res) = finished {
            if let Some(mut job) = self.analyze_job.take() {
                job.join();
            }
            self.analyze_phase.clear();
            self.analyze_progress = None;
            if !res.cancelled {
                self.convention = Some(res.convention.clone());
                self.analysis = Some(res);
                self.bucket_overrides.clear();
                self.year_overrides.clear();
                self.enabled_overrides.clear();
                self.plan_dirty = true;
                self.step = Step::Convention;
            }
        }
    }

    fn ensure_plan(&mut self) {
        if !self.plan_dirty {
            return;
        }
        self.plan_dirty = false;
        let (Some(analysis), Some(conv)) = (&self.analysis, &self.convention) else {
            self.cached_plan.clear();
            return;
        };
        self.cached_plan = build_move_plan(
            &analysis.root_dir,
            &analysis.projects,
            conv,
            self.year_source,
            &self.bucket_overrides,
            &self.year_overrides,
            &self.enabled_overrides,
        );
    }

    fn refresh_history(&mut self, history_dir: &Path) {
        self.history_cache = list_batches(history_dir);
        self.history_loaded = true;
    }
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::FlpOrganizer);
    let palette = cx.palette;

    if !state.history_loaded {
        state.refresh_history(&cx.paths.history_dir);
    }

    if state.root_dir.is_none()
        && let Some(first) = cx.settings.flp_scanner.flp_dirs.first()
    {
        state.set_root_dir(first.clone());
    } else if state.root_dir.is_some() {
        state.refresh_subfolders();
    }

    glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
        ui.horizontal_wrapped(|ui| {
            let max_step = if state.analysis.is_some() { 3 } else { 0 };
            let tab_w = (ui.available_width() - 140.0).clamp(260.0, 420.0);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_org_stepper"),
                &Step::LABELS,
                state.step as usize,
                tab_w,
                28.0,
                palette,
            ) && clicked <= max_step
            {
                state.show_history = false;
                state.step = Step::from_index(clicked);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let hist_count = state.history_cache.iter().filter(|(_, j)| !j.undone).count();
                let hist_label = if hist_count > 0 {
                    format!("History ({hist_count})")
                } else {
                    "History".to_owned()
                };
                if theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Clock),
                    &hist_label,
                    28.0,
                    state.show_history,
                    false,
                    palette,
                )
                .clicked()
                {
                    state.show_history = !state.show_history;
                    if state.show_history {
                        state.refresh_history(&cx.paths.history_dir);
                    }
                }
            });
        });

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(8.0);

        if let Some(err) = &state.error {
            ui.label(RichText::new(err).color(palette.error));
            ui.add_space(6.0);
        }

        if state.show_history {
            history_view(state, ui, cx);
            return;
        }

        match state.step {
            Step::Folder => step_folder(state, ui, cx),
            Step::Convention => step_convention(state, ui, cx),
            Step::Preview => step_preview(state, ui, cx),
            Step::Apply => step_apply(state, ui, cx),
        }
    });
}

fn step_folder(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let analyzing = state.is_analyzing();

    if state.root_dir.is_none()
        && let Some(first) = cx.settings.global_project_folders.first().cloned()
    {
        state.set_root_dir(first);
    }

    ScrollArea::vertical().id_salt("flp_org_step1").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        // Folder selection card
        section_title(ui, palette, "Projects folder");

        let quick_roots = cx.settings.effective_all_project_roots();
        if !quick_roots.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for dir in &quick_roots {
                    let selected = state.root_dir.as_ref() == Some(dir);
                    let short = dir.file_name().and_then(|n| n.to_str()).unwrap_or("Folder");
                    if ui
                        .add_enabled_ui(!analyzing, |ui| {
                            theme::draw_glass_capsule_button(
                                ui,
                                Some(SfSymbol::Folder),
                                short,
                                26.0,
                                selected,
                                false,
                                palette,
                            )
                        })
                        .inner
                        .on_hover_text(dir.display().to_string())
                        .clicked()
                    {
                        state.set_root_dir(dir.clone());
                    }
                }
            });
        }

        ui.horizontal_wrapped(|ui| {
            let root_txt = state
                .root_dir
                .as_ref()
                .map_or_else(|| "No folder selected".to_owned(), |p| p.display().to_string());
            ui.label(
                RichText::new(root_txt)
                    .font(FontId::proportional(13.0))
                    .color(if state.root_dir.is_some() { palette.text } else { palette.muted }),
            );
            if ui
                .add_enabled_ui(!analyzing, |ui| {
                    theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::Folder),
                        "Choose…",
                        26.0,
                        false,
                        false,
                        palette,
                    )
                })
                .inner
                .clicked()
            {
                cx.actions.push(Action::ChooseFlpOrganizerRoot);
            }
        });

        // Mode toggle
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mode").color(palette.muted));
            let idx = usize::from(state.scope_mode == ScopeMode::SortInboxIntoRoot);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_org_scope"),
                &["Organize in place", "Sort inbox"],
                idx,
                250.0,
                26.0,
                palette,
            ) && !analyzing
            {
                state.scope_mode = if clicked == 0 {
                    ScopeMode::OrganizeRoot
                } else {
                    ScopeMode::SortInboxIntoRoot
                };
            }
        });

        if state.scope_mode == ScopeMode::SortInboxIntoRoot {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Inbox").color(palette.muted));
                let inbox_txt = state
                    .inbox_dir
                    .as_ref()
                    .map_or_else(|| "None".to_owned(), |p| p.display().to_string());
                ui.label(RichText::new(inbox_txt).color(palette.text));
                if ui
                    .add_enabled_ui(!analyzing, |ui| {
                        theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::Folder),
                            "Choose Inbox…",
                            26.0,
                            false,
                            false,
                            palette,
                        )
                    })
                    .inner
                    .clicked()
                {
                    cx.actions.push(Action::ChooseFlpOrganizerInbox);
                }
            });
        }

        // Subfolder include/exclude pills (e.g. uncheck `Drums` so it stays untouched!)
        if state.root_dir.is_some() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Subfolders").font(theme::strong(13.0)).color(palette.text));
                ui.label(
                    RichText::new("Click to skip folders like Drums or Kits")
                        .small()
                        .color(palette.muted),
                );
            });

            let mut toggle_target: Option<PathBuf> = None;
            let mut remove_custom: Option<PathBuf> = None;

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().item_spacing.y = 6.0;
                for (path, name) in &state.root_subfolders {
                    let excluded = state.excluded_keys.contains(&norm_key(path));
                    let sym = if excluded { SfSymbol::Xmark } else { SfSymbol::Checkmark };
                    if ui
                        .add_enabled_ui(!analyzing, |ui| {
                            theme::draw_glass_capsule_button(
                                ui,
                                Some(sym),
                                name,
                                26.0,
                                !excluded,
                                false,
                                palette,
                            )
                        })
                        .inner
                        .on_hover_text(if excluded {
                            "Skipped — click to include"
                        } else {
                            "Included — click to skip"
                        })
                        .clicked()
                    {
                        toggle_target = Some(path.clone());
                    }
                }

                // Show any deeper custom-excluded subfolders as removable chips
                let root_keys: HashSet<String> =
                    state.root_subfolders.iter().map(|(p, _)| norm_key(p)).collect();
                for custom in &state.excluded_paths {
                    if !root_keys.contains(&norm_key(custom)) {
                        let label = state
                            .root_dir
                            .as_deref()
                            .map_or_else(|| custom.display().to_string(), |r| short_rel(r, custom));
                        if ui
                            .add_enabled_ui(!analyzing, |ui| {
                                theme::draw_glass_capsule_button(
                                    ui,
                                    Some(SfSymbol::Xmark),
                                    &label,
                                    26.0,
                                    false,
                                    false,
                                    palette,
                                )
                            })
                            .inner
                            .on_hover_text("Skipped — click to remove")
                            .clicked()
                        {
                            remove_custom = Some(custom.clone());
                        }
                    }
                }

                if ui
                    .add_enabled_ui(!analyzing, |ui| {
                        theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::Plus),
                            "Exclude…",
                            26.0,
                            false,
                            false,
                            palette,
                        )
                    })
                    .inner
                    .on_hover_text("Exclude any nested subfolder")
                    .clicked()
                {
                    cx.actions.push(Action::ChooseFlpOrganizerExclude);
                }
            });

            if let Some(p) = toggle_target {
                state.toggle_subfolder(&p);
            }
            if let Some(p) = remove_custom {
                state.toggle_subfolder(&p);
            }
        }

        ui.separator();

        // Clean Apple pill toggles
        theme::draw_pill_toggle(
            ui,
            Id::unique("flp_org_skip_bak"),
            "Skip FL backups",
            &mut state.skip_backups,
            palette,
        );
        theme::draw_pill_toggle(
            ui,
            Id::unique("flp_org_keep_folders"),
            "Keep FL project folders together",
            &mut state.preserve_project_folders,
            palette,
        );
        theme::draw_pill_toggle(
            ui,
            Id::unique("flp_org_move_demos"),
            "Move matching audio bounces",
            &mut state.move_companion_demos,
            palette,
        );

        ui.add_space(6.0);
        if analyzing {
            ui.horizontal(|ui| {
                let frac = state
                    .analyze_progress
                    .map(|(d, t)| if t == 0 { 0.0 } else { d as f32 / t as f32 })
                    .unwrap_or(0.0);
                let w = (ui.available_width() - 95.0).max(160.0);
                theme::progress_bar(ui, palette, frac, &state.analyze_phase, w);
                if theme::draw_glass_capsule_button(ui, None, "Cancel", 26.0, false, false, palette)
                    .clicked()
                    && let Some(job) = &state.analyze_job
                {
                    job.cancel();
                }
            });
        } else {
            let can_analyze = state.root_dir.is_some();
            if ui
                .add_enabled_ui(can_analyze, |ui| primary_button(ui, palette, "Analyze"))
                .inner
                .clicked()
            {
                state.start_analysis(&cx.settings.flp_scanner, ui.ctx());
            }
        }
    });
}

fn step_convention(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let Some(analysis) = state.analysis.as_ref() else {
        state.step = Step::Folder;
        return;
    };
    let Some(conv) = state.convention.as_mut() else {
        state.step = Step::Folder;
        return;
    };
    let prev_beats = conv.beats_pattern.clone();
    let prev_recs = conv.recordings_pattern.clone();
    let prev_year_source = state.year_source;
    let mut reanalyze = false;

    ScrollArea::vertical().id_salt("flp_org_step2").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        let rec_count = analysis
            .projects
            .iter()
            .filter(|p| p.classification == RecordingClass::ConfirmedRecording)
            .count();
        let review_count = analysis
            .projects
            .iter()
            .filter(|p| p.classification == RecordingClass::NeedsReview)
            .count();
        let beat_count = analysis.projects.len().saturating_sub(rec_count + review_count);

        // Clean macOS header row: Title + quiet status pill + counts
        ui.horizontal_wrapped(|ui| {
            section_title(ui, palette, "Folder layout");
            let badge_col = match conv.confidence {
                ConventionConfidence::High => palette.live,
                ConventionConfidence::Mirrored => palette.accent,
                ConventionConfidence::FlatStarter => palette.warning,
            };
            Frame::new()
                .fill(badge_col.gamma_multiply(0.14))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(8, 2))
                .show(ui, |ui| {
                    ui.label(RichText::new(&conv.summary).small().color(badge_col));
                });

            let mut stats = format!("{beat_count} beats · {rec_count} recordings");
            if review_count > 0 {
                stats.push_str(&format!(" · {review_count} review"));
            }
            ui.label(RichText::new(stats).small().color(palette.muted));
        });

        // Grouped macOS form card for Beats / Recordings / Year
        Frame::new()
            .fill(palette.rail)
            .stroke(Stroke::new(0.85, palette.surface_border))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 10.0;
                let sample_year = 2025u16;

                ui.horizontal_wrapped(|ui| {
                    ui.add_sized(
                        vec2(96.0, 22.0),
                        Label::new(RichText::new("Beats").font(theme::strong(13.0))),
                    );
                    ui.add(
                        TextEdit::singleline(&mut conv.beats_pattern)
                            .hint_text("{year}/beats/flps")
                            .desired_width(220.0),
                    );
                    let preview = render_pattern(&conv.beats_pattern, sample_year);
                    ui.label(
                        RichText::new(format!("{}/Beat.flp", preview.display()))
                            .small()
                            .color(palette.muted),
                    );
                });

                ui.horizontal_wrapped(|ui| {
                    ui.add_sized(
                        vec2(96.0, 22.0),
                        Label::new(RichText::new("Recordings").font(theme::strong(13.0))),
                    );
                    ui.add(
                        TextEdit::singleline(&mut conv.recordings_pattern)
                            .hint_text("{year}/recordings/flps")
                            .desired_width(220.0),
                    );
                    let preview = render_pattern(&conv.recordings_pattern, sample_year);
                    ui.label(
                        RichText::new(format!("{}/Song.flp", preview.display()))
                            .small()
                            .color(palette.muted),
                    );
                });

                ui.horizontal_wrapped(|ui| {
                    ui.add_sized(
                        vec2(96.0, 22.0),
                        Label::new(RichText::new("Year").color(palette.muted)),
                    );
                    ComboBox::from_id_salt("flp_org_year_source")
                        .selected_text(state.year_source.label())
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for src in YearSource::ALL {
                                choice(ui, &mut state.year_source, src, src.label());
                            }
                        });
                });
            });

        // Presets row
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Presets").small().color(palette.muted));
            for (name, beats_p, recs_p) in FolderConvention::starter_templates() {
                let is_cur = conv.beats_pattern == beats_p && conv.recordings_pattern == recs_p;
                if theme::draw_glass_capsule_button(ui, None, name, 24.0, is_cur, false, palette)
                    .clicked()
                {
                    conv.beats_pattern = beats_p.to_owned();
                    conv.recordings_pattern = recs_p.to_owned();
                }
            }
        });

        // Optional recording keywords
        let mut remove_kw = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Keywords").small().color(palette.muted));
            let resp = ui.add(
                TextEdit::singleline(&mut state.keyword_draft)
                    .hint_text("studio, freestyle…")
                    .desired_width(140.0),
            );
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::Plus),
                "",
                24.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Add keyword")
            .clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)))
            {
                let kw = state.keyword_draft.trim().to_owned();
                if !kw.is_empty()
                    && !state.extra_keywords.iter().any(|k| k.eq_ignore_ascii_case(&kw))
                {
                    state.extra_keywords.push(kw);
                }
                state.keyword_draft.clear();
            }
            for (i, kw) in state.extra_keywords.iter().enumerate() {
                if theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Xmark),
                    kw,
                    24.0,
                    false,
                    false,
                    palette,
                )
                .clicked()
                {
                    remove_kw = Some(i);
                }
            }
        });
        if let Some(i) = remove_kw {
            state.extra_keywords.remove(i);
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::ArrowLeft),
                "Back",
                28.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                state.step = Step::Folder;
            }
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::ArrowCounterclockwise),
                "Re-analyze",
                28.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                reanalyze = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, palette, "Continue").clicked() {
                    state.step = Step::Preview;
                }
            });
        });
    });

    if conv.beats_pattern != prev_beats
        || conv.recordings_pattern != prev_recs
        || state.year_source != prev_year_source
    {
        state.plan_dirty = true;
    }
    if reanalyze {
        state.start_analysis(&cx.settings.flp_scanner, ui.ctx());
    }
}

fn step_preview(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    if state.analysis.is_none() {
        state.step = Step::Folder;
        return;
    }
    state.ensure_plan();
    let Some(analysis) = state.analysis.as_ref() else {
        return;
    };
    let plan = &state.cached_plan;

    let ready_enabled = plan.iter().filter(|m| m.enabled && m.status == PlanStatus::Ready).count();
    let to_beats = plan
        .iter()
        .filter(|m| m.status == PlanStatus::Ready && m.bucket == ProjectBucket::Beats)
        .count();
    let to_recs = plan
        .iter()
        .filter(|m| m.status == PlanStatus::Ready && m.bucket == ProjectBucket::Recordings)
        .count();
    let conflicts = plan.iter().filter(|m| matches!(m.status, PlanStatus::Conflict(_))).count();
    let in_place = plan.iter().filter(|m| m.status == PlanStatus::AlreadyInPlace).count();

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        theme::draw_search_pill(
            ui,
            Id::unique("flp_org_preview_search"),
            &mut state.preview_search,
            "Filter",
            165.0,
            palette,
        );
        for f in PreviewFilter::ALL {
            if theme::draw_glass_capsule_button(
                ui,
                None,
                f.label(),
                26.0,
                state.preview_filter == f,
                false,
                palette,
            )
            .clicked()
            {
                state.preview_filter = f;
            }
        }
        checkbox(ui, &mut state.hide_in_place, "Hide in place");
    });

    let query = state.preview_search.trim().to_lowercase();
    let visible: Vec<usize> = plan
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            let proj = &analysis.projects[m.project_idx];
            if state.hide_in_place && m.status == PlanStatus::AlreadyInPlace {
                return false;
            }
            let filter_ok = match state.preview_filter {
                PreviewFilter::All => true,
                PreviewFilter::ToBeats => m.bucket == ProjectBucket::Beats,
                PreviewFilter::ToRecordings => m.bucket == ProjectBucket::Recordings,
                PreviewFilter::NeedsReview => proj.classification == RecordingClass::NeedsReview,
                PreviewFilter::Conflicts => matches!(m.status, PlanStatus::Conflict(_)),
            };
            if !filter_ok {
                return false;
            }
            if !query.is_empty() && !proj.display_name.to_lowercase().contains(&query) {
                return false;
            }
            true
        })
        .map(|(i, _)| i)
        .collect();

    ui.add_space(2.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let mut counts = format!("{ready_enabled} ready · {to_beats} beats · {to_recs} recordings");
        if conflicts > 0 {
            counts.push_str(&format!(" · {conflicts} conflicts"));
        }
        ui.label(RichText::new(counts).small().color(palette.muted));

        if theme::draw_glass_capsule_button(ui, None, "Select all", 24.0, false, false, palette)
            .clicked()
        {
            for &idx in &visible {
                if plan[idx].status == PlanStatus::Ready {
                    state.enabled_overrides.insert(plan[idx].project_idx, true);
                }
            }
            state.plan_dirty = true;
        }
        if theme::draw_glass_capsule_button(ui, None, "Clear", 24.0, false, false, palette)
            .clicked()
        {
            for &idx in &visible {
                state.enabled_overrides.insert(plan[idx].project_idx, false);
            }
            state.plan_dirty = true;
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled_ui(ready_enabled > 0, |ui| {
                    primary_button(ui, palette, &format!("Apply ({ready_enabled})"))
                })
                .inner
                .clicked()
            {
                state.step = Step::Apply;
            }
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::ArrowLeft),
                "Layout",
                28.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                state.step = Step::Convention;
            }
        });
    });

    ui.add_space(2.0);
    ui.separator();

    if visible.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("Everything is in place.").color(palette.muted));
            if state.hide_in_place
                && in_place > 0
                && theme::draw_glass_capsule_button(
                    ui,
                    None,
                    "Show in place",
                    26.0,
                    false,
                    false,
                    palette,
                )
                .clicked()
            {
                state.hide_in_place = false;
            }
        });
        return;
    }

    let row_height = 48.0;
    ScrollArea::vertical().id_salt("flp_org_preview_rows").auto_shrink(false).show_rows(
        ui,
        row_height,
        visible.len(),
        |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for pos in range {
                let m = &plan[visible[pos]];
                let proj = &analysis.projects[m.project_idx];
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::hover());
                glass::row(ui.painter(), palette, rect.shrink2(vec2(0.0, 1.5)), &resp, false);

                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 4.0))),
                    |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 7.0;
                            let mut enabled = m.enabled;
                            let can_enable = m.status == PlanStatus::Ready;
                            if ui
                                .add_enabled_ui(can_enable, |ui| checkbox_box(ui, &mut enabled))
                                .inner
                                .changed()
                            {
                                state.enabled_overrides.insert(m.project_idx, enabled);
                                state.plan_dirty = true;
                            }

                            let (play_rect, play_resp) =
                                ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            if play_resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                ui.painter().circle_filled(play_rect.center(), 10.0, palette.hover);
                            }
                            paint_sf(
                                ui.painter(),
                                SfSymbol::PlayFill,
                                play_rect.shrink(4.0),
                                if play_resp.hovered() { palette.accent } else { palette.muted },
                            );
                            if play_resp.on_hover_text("Preview").clicked() {
                                cx.actions.push(Action::PreviewFlp(proj.flp_path.clone()));
                            }

                            let name_w = (ui.available_width() - 255.0).clamp(130.0, 480.0);
                            ui.allocate_ui(vec2(name_w, 38.0), |ui| {
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    ui.horizontal(|ui| {
                                        ui.add(
                                            Label::new(
                                                RichText::new(&proj.display_name)
                                                    .font(theme::strong(12.5))
                                                    .color(palette.text),
                                            )
                                            .truncate(),
                                        );
                                        if proj.unit_kind == UnitKind::ProjectFolder {
                                            ui.label(
                                                RichText::new("Folder")
                                                    .small()
                                                    .color(palette.accent),
                                            );
                                        }
                                        if !m.companion_moves.is_empty() {
                                            ui.label(
                                                RichText::new(format!(
                                                    "+{} audio",
                                                    m.companion_moves.len()
                                                ))
                                                .small()
                                                .color(palette.muted),
                                            );
                                        }
                                    });
                                    let from_rel = short_rel(&analysis.root_dir, &m.source_unit);
                                    let to_rel = short_rel(&analysis.root_dir, &m.destination_unit);
                                    let path_txt = match &m.status {
                                        PlanStatus::AlreadyInPlace => from_rel,
                                        PlanStatus::Conflict(_) => {
                                            format!("{from_rel} · Name exists")
                                        }
                                        PlanStatus::Ready => format!("{from_rel}  →  {to_rel}"),
                                    };
                                    let path_col = if matches!(m.status, PlanStatus::Conflict(_)) {
                                        palette.error
                                    } else {
                                        palette.muted
                                    };
                                    ui.add(
                                        Label::new(RichText::new(path_txt).small().color(path_col))
                                            .truncate(),
                                    );
                                });
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if theme::draw_glass_icon_circle(
                                    ui,
                                    SfSymbol::ArrowUp,
                                    "Next year",
                                    20.0,
                                    false,
                                    false,
                                    palette,
                                )
                                .clicked()
                                {
                                    state
                                        .year_overrides
                                        .insert(m.project_idx, m.year.saturating_add(1).min(2099));
                                    state.plan_dirty = true;
                                }
                                ui.label(
                                    RichText::new(format!("{}", m.year))
                                        .font(FontId::proportional(12.0))
                                        .color(palette.text),
                                );
                                if theme::draw_glass_icon_circle(
                                    ui,
                                    SfSymbol::ArrowDown,
                                    "Previous year",
                                    20.0,
                                    false,
                                    false,
                                    palette,
                                )
                                .clicked()
                                {
                                    state
                                        .year_overrides
                                        .insert(m.project_idx, m.year.saturating_sub(1).max(2000));
                                    state.plan_dirty = true;
                                }

                                ui.add_space(4.0);
                                let is_rec = m.bucket == ProjectBucket::Recordings;
                                let is_review = proj.classification == RecordingClass::NeedsReview
                                    && !state.bucket_overrides.contains_key(&m.project_idx);
                                let badge_txt = if is_review {
                                    "Review"
                                } else if is_rec {
                                    "Recording"
                                } else {
                                    "Beat"
                                };
                                let evidence_tip = proj.evidence.join("\n");
                                if theme::draw_glass_capsule_button(
                                    ui,
                                    None,
                                    badge_txt,
                                    23.0,
                                    is_rec && !is_review,
                                    false,
                                    palette,
                                )
                                .on_hover_text(evidence_tip)
                                .clicked()
                                {
                                    let next = m.bucket.toggled();
                                    state.bucket_overrides.insert(m.project_idx, next);
                                    if m.status == PlanStatus::Ready {
                                        state.enabled_overrides.insert(m.project_idx, true);
                                    }
                                    state.plan_dirty = true;
                                }
                            });
                        });
                    },
                );
            }
        },
    );
}

fn step_apply(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    if state.analysis.is_none() {
        state.step = Step::Folder;
        return;
    }
    state.ensure_plan();
    let Some(analysis) = state.analysis.as_ref() else {
        return;
    };
    let plan = &state.cached_plan;
    let ready_count = plan.iter().filter(|m| m.enabled && m.status == PlanStatus::Ready).count();
    let mut do_reanalyze = false;
    let mut do_refresh_history = false;
    let mut scroll_done = false;

    ScrollArea::vertical().id_salt("flp_org_step4").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        if let Some(applied) = state.last_apply.clone() {
            let undone = state.last_undo.is_some() || applied.journal.undone;
            Frame::new()
                .fill(palette.rail)
                .stroke(Stroke::new(0.85, palette.surface_border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 8.0;
                    let verb =
                        if applied.journal.mode == ApplyMode::Move { "Moved" } else { "Copied" };
                    ui.label(
                        RichText::new(format!("{verb} {} projects.", applied.succeeded))
                            .font(theme::strong(15.0))
                            .color(palette.live),
                    );
                    if let Some(zip) = &applied.journal.backup_zip {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(
                                    zip.file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("Backup ZIP"),
                                )
                                .small()
                                .color(palette.muted),
                            );
                            if theme::draw_glass_capsule_button(
                                ui,
                                Some(SfSymbol::Folder),
                                "Reveal Backup",
                                24.0,
                                false,
                                false,
                                palette,
                            )
                            .clicked()
                            {
                                let _ = filesystem::reveal(zip);
                            }
                        });
                    }
                    for err in &applied.errors {
                        ui.label(RichText::new(err).small().color(palette.warning));
                    }
                    if let Some(undo_res) = &state.last_undo {
                        ui.label(
                            RichText::new(format!("Restored {} projects.", undo_res.restored))
                                .color(palette.accent),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        if !undone
                            && theme::draw_glass_capsule_button(
                                ui,
                                Some(SfSymbol::ArrowUturnBackward),
                                "Undo",
                                28.0,
                                false,
                                false,
                                palette,
                            )
                            .clicked()
                        {
                            match undo_batch(&applied.journal_path) {
                                Ok(res) => {
                                    state.last_undo = Some(res);
                                    do_refresh_history = true;
                                }
                                Err(err) => {
                                    state.error = Some(format!("Undo failed: {err}"));
                                }
                            }
                        }
                        if theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::Folder),
                            "Reveal Folder",
                            28.0,
                            false,
                            false,
                            palette,
                        )
                        .clicked()
                        {
                            let _ = filesystem::open_folder(&analysis.root_dir);
                        }
                        if theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::ArrowCounterclockwise),
                            "Re-analyze",
                            28.0,
                            false,
                            false,
                            palette,
                        )
                        .clicked()
                        {
                            do_reanalyze = true;
                        }
                    });
                });
            scroll_done = true;
            return;
        }

        section_title(ui, palette, "Apply changes");

        ui.horizontal(|ui| {
            ui.label(RichText::new("Action").color(palette.muted));
            let idx = usize::from(state.apply_mode == ApplyMode::Copy);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_org_apply_mode"),
                &["Move", "Copy"],
                idx,
                160.0,
                28.0,
                palette,
            ) {
                state.apply_mode = if clicked == 0 { ApplyMode::Move } else { ApplyMode::Copy };
            }
        });

        theme::draw_pill_toggle(
            ui,
            Id::unique("flp_org_backup_zip"),
            "Back up .flp files to ZIP first",
            &mut state.backup_before_move,
            palette,
        );

        ui.label(
            RichText::new(
                "Existing files are never overwritten. Moves can be undone from History.",
            )
            .small()
            .color(palette.muted),
        );

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::ArrowLeft),
                "Preview",
                28.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                state.step = Step::Preview;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let verb = if state.apply_mode == ApplyMode::Move { "Move" } else { "Copy" };
                let noun = if ready_count == 1 { "Project" } else { "Projects" };
                let label = format!("{verb} {ready_count} {noun}");
                if ui
                    .add_enabled_ui(ready_count > 0, |ui| primary_button(ui, palette, &label))
                    .inner
                    .clicked()
                {
                    let backup_dir = state.backup_before_move.then(|| {
                        cx.settings
                            .backup_folder
                            .clone()
                            .unwrap_or_else(|| cx.paths.backups_dir.clone())
                    });
                    match execute_plan(
                        &analysis.root_dir,
                        &analysis.projects,
                        plan,
                        state.apply_mode,
                        &cx.paths.history_dir,
                        backup_dir.as_deref(),
                    ) {
                        Ok(res) => {
                            state.last_apply = Some(res);
                            state.last_undo = None;
                            state.error = None;
                            do_refresh_history = true;
                        }
                        Err(err) => {
                            state.error = Some(format!("Organize failed: {err}"));
                        }
                    }
                }
            });
        });
    });
    if scroll_done {
        if do_refresh_history {
            state.refresh_history(&cx.paths.history_dir);
        }
        if do_reanalyze {
            state.start_analysis(&cx.settings.flp_scanner, ui.ctx());
        }
        return;
    }
    if do_refresh_history {
        state.refresh_history(&cx.paths.history_dir);
    }
}

fn history_view(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    ui.horizontal(|ui| {
        section_title(ui, palette, "History");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::ArrowLeft),
                "Back",
                26.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                state.show_history = false;
            }
        });
    });

    if state.history_cache.is_empty() {
        ui.add_space(16.0);
        ui.label(RichText::new("No moves yet.").color(palette.muted));
        return;
    }

    let mut undo_target: Option<PathBuf> = None;
    ScrollArea::vertical().id_salt("flp_org_history_rows").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        for (path, journal) in &state.history_cache {
            Frame::new()
                .fill(palette.rail)
                .stroke(Stroke::new(0.85, palette.surface_border))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(12, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            let verb =
                                if journal.mode == ApplyMode::Move { "Moved" } else { "Copied" };
                            ui.label(
                                RichText::new(format!(
                                    "{verb} {} projects · {}",
                                    journal.entries.len(),
                                    journal
                                        .root_dir
                                        .file_name()
                                        .and_then(|n| n.to_str())
                                        .unwrap_or("Folder")
                                ))
                                .font(theme::strong(13.0)),
                            );
                            if let Some(zip) = &journal.backup_zip {
                                ui.label(
                                    RichText::new(
                                        zip.file_name().and_then(|n| n.to_str()).unwrap_or(""),
                                    )
                                    .small()
                                    .color(palette.muted),
                                );
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if journal.undone {
                                ui.label(RichText::new("Undone").small().color(palette.muted));
                            } else if theme::draw_glass_capsule_button(
                                ui,
                                Some(SfSymbol::ArrowUturnBackward),
                                "Undo",
                                26.0,
                                false,
                                false,
                                palette,
                            )
                            .clicked()
                            {
                                undo_target = Some(path.clone());
                            }
                        });
                    });
                });
        }
    });

    if let Some(journal_path) = undo_target {
        match undo_batch(&journal_path) {
            Ok(res) => {
                cx.actions.push(Action::Report(format!("Restored {} projects.", res.restored)));
                state.refresh_history(&cx.paths.history_dir);
            }
            Err(err) => {
                state.error = Some(format!("Undo failed: {err}"));
            }
        }
    }
}

fn short_rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.display().to_string())
}
