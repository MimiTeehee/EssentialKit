//! FLP Organizer page: infer the user's existing FL Studio folder convention
//! (e.g. `<year>/recordings/flps` & `<year>/beats/flps`), detect vocal/audio
//! recordings inside `.flp` files with 3-stage precision, preview every proposed
//! move with inline FLP auditioning, and execute safely with 1-click Undo.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use eframe::egui::{
    Align, Button, ComboBox, Context, CornerRadius, Frame, Id, Label, Layout, Margin, ProgressBar,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, vec2,
};

use super::{
    Action, PageContext, glass,
    sf_svg::{SfSymbol, paint_sf},
    theme,
    widgets::{checkbox, page_header, primary_button, section_title},
};
use crate::{
    config::FlpScannerSettings,
    core::{
        flp_organizer::{
            AnalyzeEvent, AnalyzeJob, AnalyzeResult, ApplyMode, ApplyResult, ConventionConfidence,
            FolderConvention, OrganizeJournal, OrganizeOptions, PlanStatus, PlannedMove,
            ProjectBucket, RecordingClass, UndoResult, UnitKind, YearSource, build_move_plan,
            execute_plan, list_batches, render_pattern, undo_batch,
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
    const LABELS: [&'static str; 4] = ["1 Folder", "2 Convention", "3 Preview", "4 Apply"];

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
            Self::ToBeats => "To Beats",
            Self::ToRecordings => "To Recordings",
            Self::NeedsReview => "Needs Review",
            Self::Conflicts => "Conflicts",
        }
    }
}

pub struct State {
    step: Step,
    show_history: bool,
    root_dir: Option<PathBuf>,
    inbox_dir: Option<PathBuf>,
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

impl State {
    pub fn set_root_dir(&mut self, dir: PathBuf) {
        self.root_dir = Some(dir);
        self.error = None;
    }

    pub fn set_inbox_dir(&mut self, dir: PathBuf) {
        self.inbox_dir = Some(dir);
        self.scope_mode = ScopeMode::SortInboxIntoRoot;
        self.error = None;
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
            self.error = Some("Choose a root FL Studio projects folder first.".to_owned());
            return;
        };
        if !root_dir.is_dir() {
            self.error = Some(format!("Folder does not exist: {}", root_dir.display()));
            return;
        }
        let inbox_dir = if self.scope_mode == ScopeMode::SortInboxIntoRoot {
            let Some(inbox) = self.inbox_dir.clone() else {
                self.error = Some("Choose an inbox folder to sort into your root.".to_owned());
                return;
            };
            if !inbox.is_dir() {
                self.error = Some(format!("Inbox folder does not exist: {}", inbox.display()));
                return;
            }
            Some(inbox)
        } else {
            None
        };

        let opts = OrganizeOptions {
            root_dir,
            inbox_dir,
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
                self.analyze_phase = "Scanning folder hierarchy & .flp files…".to_owned();
                self.analyze_progress = None;
            }
            Err(err) => {
                self.error = Some(format!("Could not start organizer analysis: {err}"));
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
                    self.analyze_phase = "Discovering .flp files and folder layout…".to_owned();
                }
                AnalyzeEvent::Progress { done, total, current } => {
                    self.analyze_progress = Some((done, total));
                    self.analyze_phase = format!("Inspecting {done} / {total}: {current}");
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
                self.step = Step::Convention;
            }
        }
    }

    fn current_plan(&self) -> Vec<PlannedMove> {
        let (Some(analysis), Some(conv)) = (&self.analysis, &self.convention) else {
            return Vec::new();
        };
        build_move_plan(
            &analysis.root_dir,
            &analysis.projects,
            conv,
            self.year_source,
            &self.bucket_overrides,
            &self.year_overrides,
            &self.enabled_overrides,
        )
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

    // Default root_dir to the first configured FLP folder if none chosen yet.
    if state.root_dir.is_none()
        && let Some(first) = cx.settings.flp_scanner.flp_dirs.first()
    {
        state.root_dir = Some(first.clone());
    }

    glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
        // Top stepper + Move History button
        ui.horizontal_wrapped(|ui| {
            let max_step = if state.analysis.is_some() { 3 } else { 0 };
            let tab_w = (ui.available_width() - 150.0).clamp(280.0, 460.0);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_org_stepper"),
                &Step::LABELS,
                state.step as usize,
                tab_w,
                30.0,
                palette,
            ) && clicked <= max_step
            {
                state.show_history = false;
                state.step = Step::from_index(clicked);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let hist_count = state.history_cache.iter().filter(|(_, j)| !j.undone).count();
                let hist_label = if hist_count > 0 {
                    format!("Move History ({hist_count})")
                } else {
                    "Move History".to_owned()
                };
                if ui.selectable_label(state.show_history, hist_label).clicked() {
                    state.show_history = !state.show_history;
                    if state.show_history {
                        state.refresh_history(&cx.paths.history_dir);
                    }
                }
            });
        });

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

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

    ScrollArea::vertical().id_salt("flp_org_step1").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        section_title(ui, palette, "Choose your FL Studio projects folder");
        ui.label(
            RichText::new(
                "EssentialKit inspects your existing subfolders (for example 2025/recordings/flps \
                 and 2025/beats/flps), checks every .flp for live vocal/audio recordings, and \
                 builds a safe preview before moving anything.",
            )
            .color(palette.muted),
        );

        // Quick chips from configured FLP Scanner folders
        if !cx.settings.flp_scanner.flp_dirs.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Known FLP folders:").small().color(palette.muted));
                for dir in &cx.settings.flp_scanner.flp_dirs {
                    let selected = state.root_dir.as_ref() == Some(dir);
                    let short = dir.file_name().and_then(|n| n.to_str()).unwrap_or("Folder");
                    if ui
                        .selectable_label(selected, short)
                        .on_hover_text(dir.display().to_string())
                        .clicked()
                        && !analyzing
                    {
                        state.root_dir = Some(dir.clone());
                    }
                }
            });
        }

        // Root folder row
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Root folder:").font(theme::strong(13.0)).color(palette.text));
            let root_txt = state
                .root_dir
                .as_ref()
                .map_or_else(|| "None chosen".to_owned(), |p| p.display().to_string());
            ui.label(RichText::new(root_txt).monospace().color(palette.accent));
            if ui.add_enabled(!analyzing, Button::new("Choose Root Folder…")).clicked() {
                cx.actions.push(Action::ChooseFlpOrganizerRoot);
            }
        });

        // Scope mode segmented tabs
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mode:").color(palette.muted));
            let idx = usize::from(state.scope_mode == ScopeMode::SortInboxIntoRoot);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_org_scope"),
                &["Organize this folder", "Sort inbox into root"],
                idx,
                310.0,
                28.0,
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
                ui.label(
                    RichText::new("Inbox folder:").font(theme::strong(13.0)).color(palette.text),
                );
                let inbox_txt = state
                    .inbox_dir
                    .as_ref()
                    .map_or_else(|| "None chosen".to_owned(), |p| p.display().to_string());
                ui.label(RichText::new(inbox_txt).monospace().color(palette.text));
                if ui.add_enabled(!analyzing, Button::new("Choose Inbox Folder…")).clicked() {
                    cx.actions.push(Action::ChooseFlpOrganizerInbox);
                }
            });
        }

        ui.separator();

        // Safety & bundling toggles
        checkbox(ui, &mut state.skip_backups, "Skip FL Studio Backup / Autosave .flp files");
        checkbox(
            ui,
            &mut state.preserve_project_folders,
            "Keep FL 21+ project folders intact (moves project folder + Audio/Recorded together)",
        );
        checkbox(
            ui,
            &mut state.move_companion_demos,
            "Move matching .mp3 / .wav bounce demos alongside their .flp",
        );

        ui.add_space(6.0);
        if analyzing {
            ui.horizontal(|ui| {
                let frac = state
                    .analyze_progress
                    .map(|(d, t)| if t == 0 { 0.0 } else { d as f32 / t as f32 })
                    .unwrap_or(0.0);
                ui.add(
                    ProgressBar::new(frac)
                        .desired_width((ui.available_width() - 95.0).max(160.0))
                        .text(&state.analyze_phase),
                );
                if ui.button("Cancel").clicked()
                    && let Some(job) = &state.analyze_job
                {
                    job.cancel();
                }
            });
        } else {
            let can_analyze = state.root_dir.is_some();
            if ui
                .add_enabled_ui(can_analyze, |ui| {
                    primary_button(ui, palette, "Analyze Folder Structure")
                })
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
    let Some(analysis) = state.analysis.clone() else {
        state.step = Step::Folder;
        return;
    };
    let Some(mut conv) = state.convention.clone() else {
        state.step = Step::Folder;
        return;
    };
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

        section_title(ui, palette, "Detected Hierarchy & Convention");
        ui.label(
            RichText::new(format!(
                "Analyzed {} project(s): {} Beat(s) · {} Recording(s) · {} Needs Review{}",
                analysis.projects.len(),
                beat_count,
                rec_count,
                review_count,
                if analysis.skipped_backups > 0 {
                    format!(" ({} backups skipped)", analysis.skipped_backups)
                } else {
                    String::new()
                }
            ))
            .color(palette.muted),
        );

        // Inference summary banner
        let badge_col = match conv.confidence {
            ConventionConfidence::High => palette.live,
            ConventionConfidence::Mirrored => palette.accent,
            ConventionConfidence::FlatStarter => palette.warning,
        };
        Frame::new()
            .fill(palette.rail)
            .stroke(Stroke::new(1.0, badge_col.gamma_multiply(0.55)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(&conv.summary).font(theme::strong(13.0)).color(badge_col));
                if !conv.observed_patterns.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new("Seen in your folder:").small().color(palette.muted),
                        );
                        for (pat, count) in &conv.observed_patterns {
                            ui.label(
                                RichText::new(format!("{pat} ({count})"))
                                    .small()
                                    .monospace()
                                    .color(palette.text),
                            );
                        }
                    });
                }
            });

        // Quick starter templates
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Presets:").small().color(palette.muted));
            for (name, beats_p, recs_p) in FolderConvention::starter_templates() {
                if ui.small_button(name).clicked() {
                    conv.beats_pattern = beats_p.to_owned();
                    conv.recordings_pattern = recs_p.to_owned();
                }
            }
        });

        ui.separator();

        // Editable patterns with live path preview
        let sample_year = 2025u16;
        ui.horizontal_wrapped(|ui| {
            ui.add_sized(
                vec2(145.0, 22.0),
                Label::new(RichText::new("Beats pattern:").font(theme::strong(13.0))),
            );
            ui.add(
                TextEdit::singleline(&mut conv.beats_pattern)
                    .hint_text("{year}/beats/flps")
                    .desired_width(240.0),
            );
            let preview = render_pattern(&conv.beats_pattern, sample_year);
            ui.label(
                RichText::new(format!("→ {}/MyBeat.flp", preview.display()))
                    .small()
                    .monospace()
                    .color(palette.muted),
            );
        });

        ui.horizontal_wrapped(|ui| {
            ui.add_sized(
                vec2(145.0, 22.0),
                Label::new(RichText::new("Recordings pattern:").font(theme::strong(13.0))),
            );
            ui.add(
                TextEdit::singleline(&mut conv.recordings_pattern)
                    .hint_text("{year}/recordings/flps")
                    .desired_width(240.0),
            );
            let preview = render_pattern(&conv.recordings_pattern, sample_year);
            ui.label(
                RichText::new(format!("→ {}/MySong.flp", preview.display()))
                    .small()
                    .monospace()
                    .color(palette.muted),
            );
        });

        ui.horizontal_wrapped(|ui| {
            ui.add_sized(
                vec2(145.0, 22.0),
                Label::new(RichText::new("Year source:").color(palette.muted)),
            );
            ComboBox::from_id_salt("flp_org_year_source")
                .selected_text(state.year_source.label())
                .width(240.0)
                .show_ui(ui, |ui| {
                    for src in YearSource::ALL {
                        ui.selectable_value(&mut state.year_source, src, src.label());
                    }
                });
        });

        // Custom recording keywords (optional)
        let mut remove_kw = None;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Extra recording keywords:").small().color(palette.muted));
            let resp = ui.add(
                TextEdit::singleline(&mut state.keyword_draft)
                    .hint_text("e.g. studio, session")
                    .desired_width(150.0),
            );
            if ui.small_button("Add").clicked()
                || (resp.lost_focus() && ui.input(|i| i.key_pressed(eframe::egui::Key::Enter)))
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
                if ui.small_button(format!("{kw} ×")).clicked() {
                    remove_kw = Some(i);
                }
            }
        });
        if let Some(i) = remove_kw {
            state.extra_keywords.remove(i);
        }

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("← Back").clicked() {
                state.step = Step::Folder;
            }
            if ui.button("Re-analyze").clicked() {
                reanalyze = true;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, palette, "Preview Proposed Moves →").clicked() {
                    state.step = Step::Preview;
                }
            });
        });
    });
    state.convention = Some(conv);
    if reanalyze {
        state.start_analysis(&cx.settings.flp_scanner, ui.ctx());
    }
}

fn step_preview(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let Some(analysis) = state.analysis.clone() else {
        state.step = Step::Folder;
        return;
    };
    let plan = state.current_plan();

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

    // Summary & filter toolbar
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                "{ready_enabled} selected to organize · {to_beats} → Beats · {to_recs} → Recordings · \
                 {in_place} already in place{}",
                if conflicts > 0 { format!(" · {conflicts} conflict(s)") } else { String::new() }
            ))
            .small()
            .color(palette.muted),
        );
    });

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.add(
            TextEdit::singleline(&mut state.preview_search)
                .hint_text("Filter projects…")
                .desired_width(170.0),
        );
        for f in PreviewFilter::ALL {
            ui.selectable_value(&mut state.preview_filter, f, f.label());
        }
        checkbox(ui, &mut state.hide_in_place, "Hide already in place");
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

    // Bulk selection controls
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("Select all ready").clicked() {
            for &idx in &visible {
                if plan[idx].status == PlanStatus::Ready {
                    state.enabled_overrides.insert(plan[idx].project_idx, true);
                }
            }
        }
        if ui.small_button("Unselect visible").clicked() {
            for &idx in &visible {
                state.enabled_overrides.insert(plan[idx].project_idx, false);
            }
        }
        if ui.small_button("Mark visible as Beat").clicked() {
            for &idx in &visible {
                state.bucket_overrides.insert(plan[idx].project_idx, ProjectBucket::Beats);
            }
        }
        if ui.small_button("Mark visible as Recording").clicked() {
            for &idx in &visible {
                state.bucket_overrides.insert(plan[idx].project_idx, ProjectBucket::Recordings);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add_enabled_ui(ready_enabled > 0, |ui| {
                    primary_button(ui, palette, &format!("Continue to Apply ({ready_enabled}) →"))
                })
                .inner
                .clicked()
            {
                state.step = Step::Apply;
            }
            if ui.button("← Convention").clicked() {
                state.step = Step::Convention;
            }
        });
    });

    ui.separator();

    if visible.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Everything matching this filter is already organized in place!")
                    .color(palette.live),
            );
            if state.hide_in_place && in_place > 0 && ui.button("Show already in place").clicked() {
                state.hide_in_place = false;
            }
        });
        return;
    }

    let row_height = 46.0;
    ScrollArea::vertical().id_salt("flp_org_preview_rows").auto_shrink(false).show_rows(
        ui,
        row_height,
        visible.len(),
        |ui, range| {
            for pos in range {
                let m = &plan[visible[pos]];
                let proj = &analysis.projects[m.project_idx];
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::hover());
                glass::row(ui.painter(), palette, rect, &resp, false);

                ui.scope_builder(
                    eframe::egui::UiBuilder::new().max_rect(rect.shrink2(vec2(8.0, 3.0))),
                    |ui| {
                        ui.horizontal_centered(|ui| {
                            // Enable toggle
                            let mut enabled = m.enabled;
                            let can_enable = m.status == PlanStatus::Ready;
                            if ui
                                .add_enabled(
                                    can_enable,
                                    eframe::egui::Checkbox::without_text(&mut enabled),
                                )
                                .changed()
                            {
                                state.enabled_overrides.insert(m.project_idx, enabled);
                            }

                            // Inline FLP Preview audition button
                            let (play_rect, play_resp) =
                                ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            paint_sf(
                                ui.painter(),
                                SfSymbol::PlayFill,
                                play_rect.shrink(3.0),
                                if play_resp.hovered() { palette.accent } else { palette.text },
                            );
                            if play_resp
                                .on_hover_text("Audition this .flp in FLP Preview")
                                .clicked()
                            {
                                cx.actions.push(Action::PreviewFlp(proj.flp_path.clone()));
                            }

                            // Name + current → destination path
                            let name_w = (ui.available_width() - 290.0).clamp(140.0, 480.0);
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
                                                RichText::new("FL Folder")
                                                    .small()
                                                    .color(palette.accent),
                                            );
                                        }
                                        if !m.companion_moves.is_empty() {
                                            ui.label(
                                                RichText::new(format!(
                                                    "+{} demo",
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
                                        PlanStatus::AlreadyInPlace => {
                                            format!("{from_rel} (already in place)")
                                        }
                                        PlanStatus::Conflict(reason) => {
                                            format!("{from_rel} — Conflict: {reason}")
                                        }
                                        PlanStatus::Ready => format!("{from_rel}  →  {to_rel}"),
                                    };
                                    let path_col = match &m.status {
                                        PlanStatus::Conflict(_) => palette.error,
                                        PlanStatus::AlreadyInPlace => palette.muted,
                                        PlanStatus::Ready => palette.muted,
                                    };
                                    ui.add(
                                        Label::new(RichText::new(path_txt).small().color(path_col))
                                            .truncate(),
                                    );
                                });
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Year stepper
                                if ui.small_button("+").on_hover_text("Next year").clicked() {
                                    state
                                        .year_overrides
                                        .insert(m.project_idx, m.year.saturating_add(1).min(2099));
                                }
                                ui.label(RichText::new(format!("{}", m.year)).monospace().small());
                                if ui.small_button("-").on_hover_text("Previous year").clicked() {
                                    state
                                        .year_overrides
                                        .insert(m.project_idx, m.year.saturating_sub(1).max(2000));
                                }

                                // Clickable Beat ↔ Recording badge with detection evidence tooltip
                                let (badge_txt, badge_col) = match (proj.classification, m.bucket) {
                                    (RecordingClass::NeedsReview, _)
                                        if !state.bucket_overrides.contains_key(&m.project_idx) =>
                                    {
                                        ("Review ?", palette.warning)
                                    }
                                    (_, ProjectBucket::Recordings) => ("Recording", palette.accent),
                                    (_, ProjectBucket::Beats) => ("Beat", palette.live),
                                };
                                let evidence_tip = format!(
                                    "{} (score {})\n{}\n\nClick to switch between Beat & Recording",
                                    proj.classification.label(),
                                    proj.score,
                                    proj.evidence.join("\n• ")
                                );
                                let badge_btn =
                                    Button::new(RichText::new(badge_txt).small().color(badge_col))
                                        .fill(palette.rail);
                                if ui.add(badge_btn).on_hover_text(evidence_tip).clicked() {
                                    let next = m.bucket.toggled();
                                    state.bucket_overrides.insert(m.project_idx, next);
                                    if m.status == PlanStatus::Ready {
                                        state.enabled_overrides.insert(m.project_idx, true);
                                    }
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
    let Some(analysis) = state.analysis.clone() else {
        state.step = Step::Folder;
        return;
    };
    let plan = state.current_plan();
    let ready_count = plan.iter().filter(|m| m.enabled && m.status == PlanStatus::Ready).count();

    ScrollArea::vertical().id_salt("flp_org_step4").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 10.0;

        section_title(ui, palette, "Apply Organization Safely");

        if let Some(applied) = state.last_apply.clone() {
            let undone = state.last_undo.is_some() || applied.journal.undone;
            Frame::new()
                .fill(palette.rail)
                .stroke(Stroke::new(1.0, palette.live.gamma_multiply(0.6)))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(format!(
                            "Organized {} project(s) safely!",
                            applied.succeeded
                        ))
                        .font(theme::strong(15.0))
                        .color(palette.live),
                    );
                    if let Some(zip) = &applied.journal.backup_zip {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!("Backup ZIP saved: {}", zip.display()))
                                    .small()
                                    .color(palette.muted),
                            );
                            if ui.small_button("Reveal ZIP").clicked() {
                                let _ = filesystem::reveal(zip);
                            }
                        });
                    }
                    for err in &applied.errors {
                        ui.label(RichText::new(err).small().color(palette.warning));
                    }
                    if let Some(undo_res) = &state.last_undo {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(format!(
                                "Undone: restored {} project(s) and cleaned up {} empty folder(s).",
                                undo_res.restored, undo_res.pruned_dirs
                            ))
                            .color(palette.accent),
                        );
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if !undone && ui.button("Undo All Moves").clicked() {
                            match undo_batch(&applied.journal_path) {
                                Ok(res) => {
                                    state.last_undo = Some(res);
                                    state.refresh_history(&cx.paths.history_dir);
                                }
                                Err(err) => {
                                    state.error = Some(format!("Undo failed: {err}"));
                                }
                            }
                        }
                        if ui.button("Open Root Folder").clicked() {
                            let _ = filesystem::open_folder(&analysis.root_dir);
                        }
                        if ui.button("Analyze Again").clicked() {
                            state.start_analysis(&cx.settings.flp_scanner, ui.ctx());
                        }
                    });
                });
            return;
        }

        ui.horizontal(|ui| {
            ui.label(RichText::new("Action:").color(palette.muted));
            let idx = usize::from(state.apply_mode == ApplyMode::Copy);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_org_apply_mode"),
                &["Move files", "Copy files"],
                idx,
                220.0,
                28.0,
                palette,
            ) {
                state.apply_mode = if clicked == 0 { ApplyMode::Move } else { ApplyMode::Copy };
            }
        });

        checkbox(
            ui,
            &mut state.backup_before_move,
            "Back up affected .flp files to a ZIP archive before organizing",
        );

        Frame::new()
            .fill(palette.rail)
            .stroke(Stroke::new(1.0, palette.line))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Safety Guarantees").font(theme::strong(13.0)));
                ui.label(RichText::new("• .flp project bytes are never modified.").small().color(palette.muted));
                ui.label(RichText::new("• Existing files at destination paths are never overwritten.").small().color(palette.muted));
                ui.label(RichText::new("• FL 21+ project folders stay bundled with their Audio/Recorded folders.").small().color(palette.muted));
                ui.label(RichText::new("• A persistent Undo Journal is written so you can revert with 1 click anytime.").small().color(palette.muted));
            });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("← Back to Preview").clicked() {
                state.step = Step::Preview;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let verb = if state.apply_mode == ApplyMode::Move { "Move" } else { "Copy" };
                let label = format!("{verb} {ready_count} Project(s)");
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
                        &plan,
                        state.apply_mode,
                        &cx.paths.history_dir,
                        backup_dir.as_deref(),
                    ) {
                        Ok(res) => {
                            state.last_apply = Some(res);
                            state.last_undo = None;
                            state.error = None;
                            state.refresh_history(&cx.paths.history_dir);
                        }
                        Err(err) => {
                            state.error = Some(format!("Organize failed: {err}"));
                        }
                    }
                }
            });
        });
    });
}

fn history_view(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    ui.horizontal(|ui| {
        section_title(ui, palette, "Organize Move History & 1-Click Undo");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Back to Organizer").clicked() {
                state.show_history = false;
            }
        });
    });

    if state.history_cache.is_empty() {
        ui.add_space(16.0);
        ui.label(
            RichText::new("No organize batches have been run yet. Every applied run is saved here for 1-click Undo.")
                .color(palette.muted),
        );
        return;
    }

    let mut undo_target: Option<PathBuf> = None;
    ScrollArea::vertical().id_salt("flp_org_history_rows").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        for (path, journal) in &state.history_cache {
            Frame::new()
                .fill(palette.rail)
                .stroke(Stroke::new(1.0, palette.line))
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
                                    "{verb} {} project(s) in {}",
                                    journal.entries.len(),
                                    journal.root_dir.display()
                                ))
                                .font(theme::strong(13.0)),
                            );
                            if let Some(zip) = &journal.backup_zip {
                                ui.label(
                                    RichText::new(format!("Backup ZIP: {}", zip.display()))
                                        .small()
                                        .color(palette.muted),
                                );
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if journal.undone {
                                ui.label(RichText::new("Undone").small().color(palette.muted));
                            } else if ui.button("Undo Batch").clicked() {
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
                cx.actions.push(Action::Report(format!(
                    "Undo complete: restored {} project(s) and pruned {} empty folder(s).",
                    res.restored, res.pruned_dirs
                )));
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
