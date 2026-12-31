//! The Manager page: how far along every project is, whatever DAW it was made
//! with, and the notes, to-dos and deadline that belong to it. A second view browses
//! the folders, and FL Studio projects can be played. Project files are only read.

use std::{
    cmp::Reverse,
    collections::BTreeSet,
    io,
    ops::Range,
    path::{Path, PathBuf},
    sync::mpsc::TryRecvError,
    time::Duration,
};

use eframe::egui::{
    Align, Context, Frame, Id, Key, Label, Layout, Margin, Panel, ProgressBar, Rect, Response,
    RichText, Role, ScrollArea, Sense, TextEdit, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext, flp_preview, glass,
    sf_svg::SfSymbol,
    theme::{self, Palette},
    widgets::{
        checkbox, checkbox_box, choice, combo, empty_state, page_row, primary_button,
        section_title,
    },
};
use crate::{
    config::FlpManagerSettings,
    core::{
        flp_analyzer::SimpleDate,
        flp_manager::{Phase, Project, Projects, ScanEvent, ScanJob, Todo, is_in_backup_folder},
        flp_parser::is_backup_flp,
        importer::now,
        module::Module,
    },
    utils::{filesystem, format},
};

const ROW: f32 = 46.0;
/// What the phase, deadline and to-dos of a row take next to its name.
const ROW_END: f32 = 318.0;
const SCROLL_BAR: f32 = 10.0;
/// An example would look like a value that was found in the file.
const UNKNOWN: &str = "–";
/// The longest time between the clicks of a double click, in seconds.
const DOUBLE_CLICK: f64 = 0.35;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Projects,
    Folders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Sort {
    #[default]
    Changed,
    Name,
    Phase,
    Deadline,
}

impl Sort {
    const ALL: [Self; 4] = [Self::Changed, Self::Name, Self::Phase, Self::Deadline];

    const fn label(self) -> &'static str {
        match self {
            Self::Changed => "Last changed",
            Self::Name => "Name",
            Self::Phase => "Phase",
            Self::Deadline => "Deadline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Filter {
    search: String,
    daw: Option<String>,
    phase: Option<Phase>,
    hidden: bool,
    sort: Sort,
}

/// The rows for a filter, kept because there can be thousands of projects.
#[derive(Default)]
struct Rows {
    /// `None` when the projects have changed since.
    made_for: Option<Filter>,
    order: Vec<usize>,
    /// How many there are of each phase, if the phase doesn't matter.
    counts: [usize; Phase::ALL.len()],
    daws: BTreeSet<String>,
}

/// Text fields of the open project, which can hold what isn't valid yet.
#[derive(Default)]
struct Drafts {
    deadline: String,
    bpm: String,
    key: String,
    todo: String,
}

#[derive(Default)]
pub struct State {
    projects: Projects,
    job: Option<ScanJob>,
    progress: Option<(usize, usize, String)>,
    problem: Option<String>,
    filter: Filter,
    rows: Rows,
    open: Option<usize>,
    /// Selected like `open`, but not one of the projects.
    unknown: Option<PathBuf>,
    drafts: Drafts,
    view: View,
    /// Without room for both, the selected project is shown and not the view.
    details: bool,
    /// When a click on a row did that.
    details_since: f64,
    /// What the preview goes through, if it was opened over the projects. It stays the
    /// same while they are listened to, whatever is changed about them.
    playlist: Option<Vec<PathBuf>>,
    show_options: bool,
    type_draft: String,
}

impl State {
    /// Also returns what the user should know, if the notes could not be read.
    pub fn load(file: &Path) -> (Self, Option<String>) {
        let (projects, problem) = Projects::load(file);
        (Self { projects, ..Self::default() }, problem)
    }

    /// See [`Projects::store`].
    pub fn store(&mut self, right_away: bool) -> io::Result<Option<Duration>> {
        self.projects.store(right_away)
    }

    pub fn projects(&self) -> &[Project] {
        self.projects.all()
    }

    pub fn view(&self) -> View {
        self.view
    }

    pub fn set_view(&mut self, view: View) {
        self.view = view;
        self.details = false;
    }

    pub fn is_scanning(&self) -> bool {
        self.job.is_some()
    }

    pub fn stop(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.cancel();
            job.join();
        }
    }

    pub fn add_folders(
        &mut self,
        folders: Vec<PathBuf>,
        settings: &mut FlpManagerSettings,
        ctx: &Context,
    ) {
        let before = settings.folders.len();
        for folder in folders {
            if folder.is_dir() && !settings.folders.contains(&folder) {
                settings.folders.push(folder);
            }
        }
        if settings.folders.len() > before {
            self.scan(settings, ctx);
        }
    }

    fn scan(&mut self, settings: &FlpManagerSettings, ctx: &Context) {
        self.stop();
        self.problem = None;
        self.progress = None;
        let ctx = ctx.clone();
        let wake = move || ctx.request_repaint();
        let (folders, types) = (settings.folders.clone(), settings.types.clone());
        match ScanJob::start(folders, types, self.projects.known(), wake) {
            Ok(job) => self.job = Some(job),
            Err(error) => {
                tracing::error!(%error, "project scan not started");
                self.problem = Some(format!("The scan could not be started: {error}."));
            }
        }
    }

    pub fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let result = loop {
            match job.events.try_recv() {
                Ok(ScanEvent::Progress { done, total, current }) => {
                    self.progress = Some((done, total, current));
                }
                Ok(ScanEvent::Finished(result)) => break Ok(result),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break Err(()),
            }
        };
        self.stop();
        match result {
            Ok(Some(scan)) => {
                if !scan.unreadable.is_empty() {
                    let folders: Vec<_> =
                        scan.unreadable.iter().map(|path| path.display().to_string()).collect();
                    let folders = folders.join(", ");
                    self.problem = Some(format!("These folders could not be opened: {folders}"));
                }
                // The places in the list change.
                let open = self.selected().map(|(_, project)| project.path);
                self.projects.merge(scan);
                self.rows.made_for = None;
                if let Some(path) = open {
                    self.open = self.place(&path);
                    self.unknown = (self.open.is_none() && path.exists()).then_some(path);
                } else if let Some(path) = self.unknown.take() {
                    self.select(path);
                }
            }
            Ok(None) => {}
            Err(()) => self.problem = Some("The scan stopped because of an error.".to_owned()),
        }
    }

    fn change(&mut self, index: usize, change: impl FnOnce(&mut Project)) {
        self.projects.change(index, change);
        self.rows.made_for = None;
    }

    fn place(&self, path: &Path) -> Option<usize> {
        let wanted = key(path);
        self.projects().iter().position(|project| key(&project.path) == wanted)
    }

    fn selected(&self) -> Option<(usize, Project)> {
        self.open.and_then(|index| Some((index, self.projects().get(index)?.clone())))
    }

    /// Selects the project of a file, whether it is known here or not.
    fn select(&mut self, path: PathBuf) {
        if let Some(index) = self.place(&path) {
            self.open(index);
        } else {
            self.keep_todo();
            self.open = None;
            self.unknown = Some(path);
        }
    }

    /// The projects in the list that can be played.
    fn playable(&mut self) -> Vec<PathBuf> {
        self.update_rows();
        let listed = self.rows.order.iter().map(|&index| &self.projects.all()[index]);
        let there = listed.filter(|project| is_flp(&project.path) && !project.missing);
        there.map(|project| project.path.clone()).collect()
    }

    /// Adds a to-do that was typed but not added yet, before another project is shown.
    fn keep_todo(&mut self) {
        let text = std::mem::take(&mut self.drafts.todo).trim().to_owned();
        if let Some(index) = self.open
            && !text.is_empty()
        {
            self.change(index, |project| project.todos.push(Todo { text, done: false }));
        }
    }

    fn open(&mut self, index: usize) {
        self.unknown = None;
        if self.open == Some(index) {
            return;
        }
        self.keep_todo();
        if let Some(project) = self.projects().get(index) {
            self.drafts = Drafts {
                deadline: project.deadline.clone().unwrap_or_default(),
                bpm: project.own_bpm.map(|bpm| bpm.to_string()).unwrap_or_default(),
                key: project.own_key.clone().unwrap_or_default(),
                todo: String::new(),
            };
            self.open = Some(index);
        }
    }

    fn update_rows(&mut self) {
        if self.rows.made_for.as_ref() == Some(&self.filter) {
            return;
        }
        let (filter, projects) = (&self.filter, self.projects.all());
        let search = filter.search.trim().to_lowercase();
        let mut counts = [0; Phase::ALL.len()];
        let mut order = Vec::new();
        for (index, project) in projects.iter().enumerate() {
            let fits = (filter.hidden || !project.hidden)
                && filter.daw.as_ref().is_none_or(|daw| *daw == project.daw)
                && (search.is_empty() || project.name().to_lowercase().contains(&search));
            if fits {
                counts[project.phase as usize] += 1;
                if filter.phase.is_none_or(|phase| phase == project.phase) {
                    order.push(index);
                }
            }
        }
        // Whatever it goes by, the newest comes first among equals.
        order.sort_by_key(|&index| Reverse(projects[index].modified));
        match filter.sort {
            Sort::Changed => {}
            Sort::Name => order.sort_by_cached_key(|&index| projects[index].name().to_lowercase()),
            Sort::Phase => order.sort_by_key(|&index| projects[index].phase),
            Sort::Deadline => order.sort_by_cached_key(|&index| {
                let deadline = projects[index].deadline.clone();
                (deadline.is_none(), deadline)
            }),
        }
        let daws = projects.iter().map(|project| project.daw.clone()).collect();
        self.rows = Rows { made_for: Some(filter.clone()), order, counts, daws };
    }
}

/// For comparing paths like Windows does, which ignores capitals.
pub(super) fn key(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

fn is_flp(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("flp"))
}

/// Dates are written so that they sort like text.
fn is_overdue(project: &Project, today: &str) -> bool {
    project.phase != Phase::Finished
        && project.deadline.as_deref().is_some_and(|deadline| deadline < today)
}

// shortcut: the day changes at midnight UTC, use the local time once the app knows it.
fn today() -> String {
    SimpleDate::today_utc().to_string()
}

/// What a text field holds: nothing, or a value. `None` if it can't be understood.
fn typed<T>(text: &str, read: impl FnOnce(&str) -> Option<T>) -> Option<Option<T>> {
    let text = text.trim();
    if text.is_empty() { Some(None) } else { read(text).map(Some) }
}

/// Only whole dates, so that none is stored halfway through typing it.
fn read_date(text: &str) -> Option<String> {
    let date = SimpleDate::parse(text).ok()?.to_string();
    (date == text).then_some(date)
}

fn read_bpm(text: &str) -> Option<f64> {
    let bpm = text.replace(',', ".").parse().ok()?;
    (1.0..=999.0).contains(&bpm).then_some(bpm)
}

/// Turns “c#m” or “Bb Maj” into “C# minor” and “Bb major”.
fn read_key(text: &str) -> Option<String> {
    let note = text.chars().next()?.to_ascii_uppercase();
    if !('A'..='G').contains(&note) {
        return None;
    }
    let rest = &text[1..];
    let (sign, mode) = if let Some(mode) = rest.strip_prefix(['#', '♯']) {
        ("#", mode)
    } else if let Some(mode) = rest.strip_prefix(['b', '♭']) {
        ("b", mode)
    } else {
        ("", rest)
    };
    let mode = match mode.trim() {
        "" | "M" => "major",
        "m" => "minor",
        mode => match mode.to_lowercase().as_str() {
            "maj" | "major" => "major",
            "min" | "minor" => "minor",
            _ => return None,
        },
    };
    Some(format!("{note}{sign} {mode}"))
}

fn bpm_text(bpm: f64) -> String {
    format!("{} BPM", (bpm * 100.0).round() / 100.0)
}

pub fn show(
    state: &mut State,
    preview: &mut flp_preview::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    if let Some(path) = preview.take_opened() {
        state.select(path);
    }
    if preview.is_preview_open() {
        ui.disable();
    }
    head_row(state, ui, cx.palette);
    page(state, preview, ui, cx);

    if !preview.is_preview_open() {
        state.playlist = None;
        return;
    }
    if state.view == View::Projects && state.playlist.is_none() {
        let listed = state.playable();
        // A project from elsewhere goes on with those beside it.
        let backups = cx.settings.flp_scanner.include_backups;
        let is_listed = preview.is_one_of(&listed);
        state.playlist = Some(if is_listed { listed } else { preview.neighbours(backups) });
    }
    flp_preview::window(preview, state, ui.ctx(), cx);
    if preview.wants_step() {
        let playlist = state.playlist.clone().unwrap_or_else(|| preview.playlist());
        preview.step(&playlist, cx.settings, ui.ctx());
    }
}

/// The title of the page, with the choice between its views.
fn head_row(state: &mut State, ui: &mut Ui, palette: Palette) {
    page_row(ui, |ui| {
        ui.heading(Module::FlpManager.title());
        ui.add_space(8.0);
        let (id, names) = (Id::unique("flp_manager_views"), ["Projects", "Folders"]);
        let active = usize::from(state.view == View::Folders);
        let clicked =
            theme::draw_segmented_glass_tabs(ui, id, &names, active, 168.0, 30.0, palette);
        if let Some(tab) = clicked {
            state.set_view(if tab == 1 { View::Folders } else { View::Projects });
        }
        ui.add_space(8.0);
        let summary = RichText::new(Module::FlpManager.summary()).color(palette.muted);
        ui.add(Label::new(summary).truncate());
    });
}

fn page(
    state: &mut State,
    preview: &mut flp_preview::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    Panel::top("flp_manager_controls")
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().outer_margin(Margin { bottom: glass::GAP, ..Margin::ZERO }))
        .show(ui, |ui| {
            glass::show(ui, palette, glass::SHEET, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                controls(state, ui, cx);
            });
        });

    if state.view == View::Projects && state.projects().is_empty() {
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| nothing_here(state, ui, cx));
        return;
    }
    let is_selected = state.open.is_some() || state.unknown.is_some();
    let narrow = ui.available_width() <= 760.0;
    if !narrow {
        // The scroll bar is in the margin.
        let margin = Margin { left: 10, right: 4, ..glass::SHEET };
        let frame = Frame::new()
            .outer_margin(Margin { left: glass::GAP, ..Margin::ZERO })
            .inner_margin(margin);
        Panel::right("flp_manager_inspector")
            .default_size(310.0)
            .size_range(260.0..=440.0)
            .show_separator_line(false)
            .frame(frame)
            .show(ui, |ui| {
                glass::behind(ui, palette, margin);
                inspector(state, ui, cx);
            });
    } else if state.details && is_selected {
        // There is no room for both, so the project takes the place of the list.
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
            let back = match state.view {
                View::Projects => "All projects",
                View::Folders => "Back to the folders",
            };
            if capsule(ui, palette, Some(SfSymbol::ArrowLeft), back, false).clicked() {
                state.details = false;
            }
            ui.add_space(6.0);
            inspector(state, ui, cx);
            second_click(state, ui, cx);
        });
        return;
    }
    glass::main_sheet(ui, palette, Margin::ZERO, |ui| match state.view {
        View::Projects => list(state, ui, cx),
        View::Folders => {
            if narrow && is_selected {
                let symbol = Some(SfSymbol::CheckmarkCircle);
                if capsule(ui, palette, symbol, "Notes on the selected project", false).clicked() {
                    state.details = true;
                }
                ui.add_space(6.0);
            }
            let open = state.open.and_then(|index| state.projects().get(index));
            let selected = open.map(|project| project.path.as_path()).or(state.unknown.as_deref());
            flp_preview::browser(preview, selected, ui, cx);
        }
    });
}

/// The first click of a double click on a row has put the project in place of the list.
/// The second one still plays it, and must not press what is there now.
fn second_click(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    if ui.input(|input| input.time) - state.details_since > DOUBLE_CLICK {
        return;
    }
    let id = Id::unique("flp_manager_second_click");
    let cover = ui.interact(ui.max_rect(), id, Sense::click());
    ui.ctx().request_repaint_after(Duration::from_secs_f64(DOUBLE_CLICK));
    if cover.double_clicked()
        && let Some((index, project)) = state.selected()
    {
        play(state, cx, index, &project.path);
        state.details = !is_flp(&project.path);
    }
}

/// Opens the preview of an FL Studio project.
fn play(state: &mut State, cx: &mut PageContext<'_>, index: usize, path: &Path) {
    if is_flp(path) && is_there(state, cx, index, path) {
        cx.actions.push(Action::PreviewFlp(path.to_path_buf()));
    }
}

fn capsule(
    ui: &mut Ui,
    palette: Palette,
    symbol: Option<SfSymbol>,
    text: &str,
    active: bool,
) -> Response {
    theme::draw_glass_capsule_button(ui, symbol, text, 28.0, active, false, palette)
}

/// Things that can be taken out of a list. Returns the one that was clicked.
fn removable(ui: &mut Ui, palette: Palette, items: &[(String, String)]) -> Option<usize> {
    let mut remove = None;
    for (index, (text, hover)) in items.iter().enumerate() {
        let symbol = Some(SfSymbol::Xmark);
        let button =
            theme::draw_glass_capsule_button(ui, symbol, text, 24.0, false, false, palette);
        if button.on_hover_text(format!("{hover} (click to remove)")).clicked() {
            remove = Some(index);
        }
    }
    remove
}

fn controls(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if capsule(ui, palette, Some(SfSymbol::Plus), "Add project folders…", false).clicked() {
            cx.actions.push(Action::ChooseProjectFolders);
        }
        let from_scanner = &cx.settings.flp_scanner.flp_dirs;
        if cx.settings.flp_manager.folders.is_empty()
            && !from_scanner.is_empty()
            && capsule(ui, palette, Some(SfSymbol::Folder), "Use my Scanner folders", false)
                .clicked()
        {
            let folders = from_scanner.clone();
            state.add_folders(folders, &mut cx.settings.flp_manager, ui.ctx());
        }
        let ready = !state.is_scanning() && !cx.settings.flp_manager.folders.is_empty();
        let scan = ui.add_enabled_ui(ready, |ui| primary_button(ui, palette, "Scan projects"));
        if scan.inner.clicked() {
            state.scan(&cx.settings.flp_manager, ui.ctx());
        }
        let symbol = Some(SfSymbol::SliderHorizontal3);
        if capsule(ui, palette, symbol, "Options", state.show_options).clicked() {
            state.show_options = !state.show_options;
        }
        let note = "Your project files are only read.";
        ui.label(RichText::new(note).small().color(palette.muted));
    });

    let settings = &mut cx.settings.flp_manager;
    let mut changed = false;
    if !settings.folders.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Folders").small().color(palette.muted));
            let folders: Vec<_> = settings
                .folders
                .iter()
                .map(|folder| {
                    let path = folder.display().to_string();
                    let name = folder.file_name().map(|name| name.to_string_lossy().into_owned());
                    (name.unwrap_or_else(|| path.clone()), path)
                })
                .collect();
            if let Some(index) = removable(ui, palette, &folders) {
                settings.folders.remove(index);
                changed = true;
            }
        });
    }
    if state.show_options {
        ui.separator();
        changed |= options(state, ui, palette, settings);
    }
    if changed {
        state.scan(settings, ui.ctx());
    }
    if !state.projects.is_stored() {
        let text = "Notes and changes made here are not saved. Close other windows of the app, and start it again.";
        ui.label(RichText::new(text).color(palette.error));
    }
    if let Some(problem) = &state.problem {
        ui.label(RichText::new(problem).color(palette.error));
    }
    if let Some(job) = &state.job {
        ui.horizontal(|ui| {
            let (along, text) = match &state.progress {
                Some((done, total, current)) => (
                    *done as f32 / (*total).max(1) as f32,
                    format!("Reading {done} / {total}: {current}"),
                ),
                None => (0.0, "Looking for projects…".to_owned()),
            };
            let width = (ui.available_width() - 90.0).max(120.0);
            ui.add(ProgressBar::new(along).desired_width(width).text(text));
            if ui.button("Cancel").clicked() {
                job.cancel();
            }
        });
    }
}

/// Returns whether the file types changed.
fn options(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    settings: &mut FlpManagerSettings,
) -> bool {
    let before = settings.types.len();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let label = ui.label(RichText::new("Other file types").small().color(palette.muted));
        let edit = TextEdit::singleline(&mut state.type_draft).hint_text(".xyz");
        let edit = ui
            .add(edit.desired_width(90.0))
            .labelled_by(label.id)
            .on_hover_text("What your DAW's project files end with, if the scan misses them");
        let entered = edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if ui.button("Add file type").clicked() || entered {
            for word in state.type_draft.split([',', ';', ' ']) {
                let ending = word.rsplit('.').next().unwrap_or_default().to_lowercase();
                if !ending.is_empty() && !settings.types.contains(&ending) {
                    settings.types.push(ending);
                }
            }
            state.type_draft.clear();
        }
        let types: Vec<_> = settings
            .types
            .iter()
            .map(|ending| (format!(".{ending}"), format!("Files that end with .{ending}")))
            .collect();
        if let Some(index) = removable(ui, palette, &types) {
            settings.types.remove(index);
        }
    });
    settings.types.len() != before
}

fn nothing_here(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    if state.is_scanning() {
        ui.label(RichText::new("Looking for projects…").color(palette.muted));
    } else if cx.settings.flp_manager.folders.is_empty() {
        let text = "Add the folders with your projects (or drop them here), from FL Studio, \
                    Ableton Live, Logic, Cubase or any other DAW. Then set how far along each \
                    one is, with notes, to-dos and a deadline.";
        empty_state(ui, palette, "Keep track of your music projects", text, |ui| {
            if primary_button(ui, palette, "Choose folders…").clicked() {
                cx.actions.push(Action::ChooseProjectFolders);
            }
        });
    } else {
        let text = "There are no projects in your folders that the scan knows. If your DAW uses \
                    another file type, add it under Options.";
        empty_state(ui, palette, "No projects found", text, |ui| {
            if primary_button(ui, palette, "Add a file type").clicked() {
                state.show_options = true;
            }
        });
    }
}

fn list(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    // Twice: first for the counts in the filters, then for what they were set to.
    state.update_rows();
    filters(state, ui, palette);
    state.update_rows();
    let (shown, all) = (state.rows.order.len(), state.projects().len());
    if shown == 0 {
        let text = "Your search and filters leave no project over.";
        empty_state(ui, palette, "Nothing to show", text, |ui| {
            if primary_button(ui, palette, "Show all projects").clicked() {
                state.filter =
                    Filter { hidden: true, sort: state.filter.sort, ..Filter::default() };
            }
        });
        return;
    }
    ui.horizontal(|ui| {
        let text = format!("Showing {shown} of {}", format::count(all, "project", "projects"));
        ui.label(RichText::new(text).small().color(palette.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let hint = "Double-click an FL Studio project to preview it";
            ui.add(Label::new(RichText::new(hint).small().color(palette.muted)).truncate());
        });
    });
    ui.separator();
    ScrollArea::vertical().id_salt("flp_manager_rows").auto_shrink(false).show_rows(
        ui,
        ROW,
        shown,
        |ui, range| rows(state, ui, cx, range),
    );
}

fn filters(state: &mut State, ui: &mut Ui, palette: Palette) {
    let State { filter, rows, .. } = state;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let id = Id::unique("flp_manager_search");
        let search =
            theme::draw_search_pill(ui, id, &mut filter.search, "Search by name", 185.0, palette);
        search.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search projects"));
        let shown = filter.daw.clone().unwrap_or_else(|| "All DAWs".to_owned());
        combo(ui, "flp_manager_daw", "DAW", &shown, 120.0, |ui| {
            choice(ui, &mut filter.daw, None, "All DAWs");
            for daw in &rows.daws {
                choice(ui, &mut filter.daw, Some(daw.clone()), daw);
            }
        });
        let shown = format!("Sort: {}", filter.sort.label());
        combo(ui, "flp_manager_sort", "Order", &shown, 140.0, |ui| {
            for sort in Sort::ALL {
                choice(ui, &mut filter.sort, sort, sort.label());
            }
        });
        checkbox(ui, &mut filter.hidden, "Show hidden");
    });
    let mut labels = vec![format!("All {}", rows.counts.iter().sum::<usize>())];
    let phases = Phase::ALL.into_iter().zip(rows.counts);
    labels.extend(phases.map(|(phase, count)| format!("{} {count}", phase.label())));
    let labels: Vec<_> = labels.iter().map(String::as_str).collect();
    let active = filter.phase.map_or(0, |phase| phase as usize + 1);
    let (id, width) = (Id::unique("flp_manager_phases"), ui.available_width().min(620.0));
    let clicked = theme::draw_segmented_glass_tabs(ui, id, &labels, active, width, 26.0, palette);
    if let Some(tab) = clicked {
        filter.phase = tab.checked_sub(1).map(|phase| Phase::ALL[phase]);
    }
}

fn rows(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, range: Range<usize>) {
    let palette = cx.palette;
    let (now, today) = (now(), today());
    for at in range {
        let index = state.rows.order[at];
        let project = &state.projects()[index];
        let mut phase = project.phase;
        let size = vec2(ui.available_width(), ROW);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let is_open = state.open == Some(index);
        glass::row(ui.painter(), palette, rect, &response, is_open);
        let name = project.name();
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_open, &name));
        let inside = UiBuilder::new().id_salt(index).max_rect(rect.shrink2(vec2(8.0, 4.0)));
        ui.scope_builder(inside, |ui| {
            ui.horizontal_centered(|ui| {
                let size = vec2((ui.available_width() - ROW_END).max(90.0), ui.available_height());
                ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                    ui.set_min_size(size);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let color = if project.hidden { palette.muted } else { palette.text };
                    let name = RichText::new(&name).color(color);
                    ui.add(Label::new(name).selectable(false).truncate());
                    ui.horizontal(|ui| {
                        if project.missing {
                            let text = RichText::new("File missing").small().color(palette.error);
                            ui.add(Label::new(text).selectable(false));
                        }
                        let text = RichText::new(about(project, now)).small().color(palette.muted);
                        ui.add(Label::new(text).selectable(false).truncate());
                    });
                });
                let label = format!("Phase of {name}");
                combo(ui, "phase", &label, phase.label(), 106.0, |ui| {
                    for one in Phase::ALL {
                        choice(ui, &mut phase, one, one.label());
                    }
                });
                steps(ui, palette, project.phase);
                let rest = Layout::top_down(Align::Max);
                ui.allocate_ui_with_layout(ui.available_size(), rest, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if let Some(deadline) = &project.deadline {
                        let (text, color) = if is_overdue(project, &today) {
                            ("Overdue", palette.warning)
                        } else {
                            ("Due", palette.muted)
                        };
                        let text = RichText::new(format!("{text} {deadline}")).small().color(color);
                        ui.add(Label::new(text).selectable(false));
                    }
                    if !project.todos.is_empty() {
                        let done = project.todos.iter().filter(|todo| todo.done).count();
                        let text = format!("{done}/{} to-dos", project.todos.len());
                        let text = RichText::new(text).small().color(palette.muted);
                        ui.add(Label::new(text).selectable(false));
                    }
                });
            });
        });
        let mut wants_preview = response.double_clicked();
        if is_flp(&project.path) {
            response.context_menu(|ui| {
                if ui.button("Preview").clicked() {
                    wants_preview = true;
                    ui.close();
                }
            });
        }
        let path = wants_preview.then(|| project.path.clone());
        if phase != project.phase {
            state.change(index, |project| project.set_phase(phase));
        }
        if response.clicked() {
            state.open(index);
            state.details = true;
            state.details_since = ui.input(|input| input.time);
        }
        if let Some(path) = path {
            play(state, cx, index, &path);
        }
    }
}

/// The line below the name of a project.
fn about(project: &Project, now: i64) -> String {
    let hidden = project.hidden.then(|| "Hidden".to_owned());
    let changed = format!("changed {}", format::ago(project.modified, now));
    let parts = [
        hidden,
        Some(project.daw.clone()),
        project.bpm().map(bpm_text),
        project.key().map(str::to_owned),
        Some(changed),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// A short bar for each phase, lit up to the one the project is in.
fn steps(ui: &mut Ui, palette: Palette, phase: Phase) {
    let (rect, _) = ui.allocate_exact_size(vec2(54.0, 4.0), Sense::hover());
    let lit = if phase == Phase::Finished { palette.live } else { palette.accent };
    for step in Phase::ALL {
        let left = rect.left() + 11.0 * f32::from(step as u8);
        let bar = Rect::from_min_size(pos2(left, rect.top()), vec2(10.0, rect.height()));
        let color = if step <= phase { lit } else { palette.muted.gamma_multiply(0.3) };
        ui.painter().rect_filled(bar, 2.0, color);
    }
}

fn inspector(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let Some((index, project)) = state.selected() else {
        if let Some(path) = state.unknown.clone() {
            not_listed(state, &path, ui, cx);
        } else {
            let text = "Select a project to see its notes, to-dos and deadline.";
            ui.label(RichText::new(text).color(palette.muted));
        }
        return;
    };
    // An id for each project, or undoing text in one would bring back that of another.
    ui.push_id(&project.path, |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Or the scroll bar covers the buttons at the end of the to-dos.
            ui.set_max_width(ui.available_width() - SCROLL_BAR);
            ui.spacing_mut().item_spacing.y = 10.0;
            head(state, ui, cx, index, &project);
            ui.separator();
            progress(state, ui, palette, index, &project);
            ui.separator();
            todos(state, ui, palette, index, &project);
            ui.separator();
            notes(state, ui, palette, index, &project);
        });
    });
}

/// The same for the project that the preview window plays, without what is about its
/// file. `path` is that of the project.
pub(super) fn notes_on(state: &mut State, path: &Path, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let Some((index, project)) = state.selected() else {
        ui.add_space(4.0);
        return not_listed(state, path, ui, cx);
    };
    ui.push_id(("preview", &project.path), |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - SCROLL_BAR);
            ui.spacing_mut().item_spacing = vec2(20.0, 10.0);
            ui.columns_const(|[left, right]| {
                for side in [&mut *left, &mut *right] {
                    side.spacing_mut().item_spacing.x = 8.0;
                }
                progress(state, left, palette, index, &project);
                left.separator();
                todos(state, left, palette, index, &project);
                notes(state, right, palette, index, &project);
            });
        });
    });
}

/// Says why there is nothing to note about a file, and offers the way to change that.
fn not_listed(state: &mut State, path: &Path, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let settings = &mut cx.settings.flp_manager;
    let file = key(path);
    let mut inside =
        settings.folders.iter().filter_map(|folder| file.strip_prefix(key(folder)).ok()).peekable();
    let is_inside = inside.peek().is_some();
    let is_backup = is_backup_flp(path) || (is_inside && inside.all(is_in_backup_folder));
    let text = if is_backup {
        format!("“{name}” is a backup. The Manager leaves those out.")
    } else if !is_inside {
        format!("“{name}” is not in the Manager yet.")
    } else if state.is_scanning() {
        format!("The scan is still looking for “{name}”.")
    } else {
        format!("“{name}” is not in the list yet.")
    };
    ui.add(Label::new(RichText::new(text).color(palette.muted)).wrap());
    if is_backup || (is_inside && state.is_scanning()) {
        return;
    }
    ui.add_space(4.0);
    if is_inside {
        if capsule(ui, palette, Some(SfSymbol::MagnifyingGlass), "Scan again", false).clicked() {
            state.scan(settings, ui.ctx());
        }
    } else if let Some(folder) = path.parent()
        && capsule(ui, palette, Some(SfSymbol::Plus), "Add its folder", false)
            .on_hover_text(folder.display().to_string())
            .clicked()
    {
        state.add_folders(vec![folder.to_path_buf()], settings, ui.ctx());
    }
}

fn notes(state: &mut State, ui: &mut Ui, palette: Palette, index: usize, project: &Project) {
    let label = ui.label(RichText::new("Notes").color(palette.muted));
    let mut notes = project.notes.clone();
    let edit = TextEdit::multiline(&mut notes)
        .id_salt("notes")
        .hint_text("Lyrics, ideas, what is missing…")
        .desired_rows(6)
        .desired_width(f32::INFINITY)
        .margin(Margin::symmetric(8, 6));
    if ui.add(edit).labelled_by(label.id).changed() {
        state.change(index, |project| project.notes = notes);
    }
}

/// What the project is, and what can be done with its file.
fn head(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, index: usize, project: &Project) {
    let palette = cx.palette;
    let path = &project.path;
    section_title(ui, palette, &project.name());
    let version = project.metadata.version.as_deref().unwrap_or_default();
    let made_with = format!("{} {version}", project.daw);
    ui.label(RichText::new(made_with.trim_end()).small().color(palette.muted));
    ui.add(Label::new(RichText::new(path.display().to_string()).small()).wrap());
    if project.missing {
        let text = "The file is not there any more. If you moved it into one of your folders, scan \
                    again. Your notes are kept.";
        ui.label(RichText::new(text).color(palette.error));
    }
    ui.horizontal_wrapped(|ui| {
        if primary_button(ui, palette, &format!("Open in {}", project.daw)).clicked()
            && is_there(state, cx, index, path)
            && let Err(error) = filesystem::open_default(path)
        {
            cx.actions.push(Action::Report(format!("The project could not be opened: {error}")));
        }
        if ui.button("Show in folder").clicked()
            && is_there(state, cx, index, path)
            && let Err(error) = filesystem::reveal(path)
        {
            cx.actions.push(Action::Report(format!("The folder could not be opened: {error}")));
        }
        if is_flp(path)
            && ui.button("Preview").on_hover_text("Listen to it without FL Studio").clicked()
        {
            play(state, cx, index, path);
        }
        let (text, hover) = if project.hidden {
            ("Show again", "Puts the project back in the list")
        } else {
            ("Hide", "Takes the project out of the list. “Show hidden” brings it back")
        };
        if ui.button(text).on_hover_text(hover).clicked() {
            state.change(index, |project| project.hidden = !project.hidden);
        }
        let hover = "Takes the project off the list for good. Its notes and to-dos go too";
        // The next scan would find any other again.
        let folders = &cx.settings.flp_manager.folders;
        let can_go = project.missing || !folders.iter().any(|folder| path.starts_with(folder));
        if can_go && ui.button("Remove from list").on_hover_text(hover).clicked() {
            state.projects.forget(index);
            state.rows.made_for = None;
            state.open = None;
        }
    });
}

/// Whether a project file is there. If not, the user is told.
fn is_there(state: &mut State, cx: &mut PageContext<'_>, index: usize, path: &Path) -> bool {
    let there = path.exists();
    if !there {
        state.change(index, |project| project.missing = true);
        let text = format!("The project file is not there any more: {}", path.display());
        cx.actions.push(Action::Report(text));
    }
    there
}

/// Phase, deadline, tempo and key.
fn progress(state: &mut State, ui: &mut Ui, palette: Palette, index: usize, project: &Project) {
    let since = project.phase_changed.map(|then| format!(" · since {}", format::ago(then, now())));
    let text = format!("Phase{}", since.unwrap_or_default());
    ui.label(RichText::new(text).color(palette.muted));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for phase in Phase::ALL {
            if capsule(ui, palette, None, phase.label(), phase == project.phase).clicked() {
                state.change(index, |project| project.set_phase(phase));
            }
        }
    });

    ui.horizontal(|ui| {
        let edit = field(ui, palette, "Deadline", "YYYY-MM-DD", &mut state.drafts.deadline, 100.0);
        let deadline = typed(&state.drafts.deadline, read_date);
        if deadline.is_none() && !edit.has_focus() {
            ui.label(RichText::new("Not saved: write YYYY-MM-DD").color(palette.warning));
        } else if is_overdue(project, &today()) {
            ui.label(RichText::new("Overdue").color(palette.warning));
        }
        if let Some(deadline) = deadline.filter(|_| edit.changed()) {
            state.change(index, |project| project.deadline = deadline);
        }
    });

    let found = &project.metadata;
    let (bad_bpm, bad_key) = ui
        .horizontal(|ui| {
            let hint = found.bpm.map(|bpm| bpm_text(bpm).replace(" BPM", ""));
            let hint = hint.as_deref().unwrap_or(UNKNOWN);
            let edit = field(ui, palette, "BPM", hint, &mut state.drafts.bpm, 52.0);
            let bpm = typed(&state.drafts.bpm, read_bpm);
            let bad_bpm = bpm.is_none() && !edit.has_focus();
            if let Some(bpm) = bpm.filter(|_| edit.changed()) {
                state.change(index, |project| project.own_bpm = bpm);
            }
            let hint = found.key.as_deref().unwrap_or(UNKNOWN);
            let edit = field(ui, palette, "Key", hint, &mut state.drafts.key, 90.0);
            let key = typed(&state.drafts.key, read_key);
            let bad_key = key.is_none() && !edit.has_focus();
            if let Some(key) = key.filter(|_| edit.changed()) {
                state.change(index, |project| project.own_key = key);
            }
            (bad_bpm, bad_key)
        })
        .inner;
    for (bad, text) in [
        (bad_bpm, "The BPM is not saved: write a number, such as 140."),
        (bad_key, "The key is not saved: write it like C# minor or Bb major."),
    ] {
        if bad {
            ui.label(RichText::new(text).color(palette.warning));
        }
    }
}

/// A short text field with its name in front.
fn field(
    ui: &mut Ui,
    palette: Palette,
    name: &str,
    hint: &str,
    text: &mut String,
    width: f32,
) -> Response {
    let label = ui.label(RichText::new(name).color(palette.muted));
    let edit = TextEdit::singleline(text).id_salt(name).hint_text(hint).desired_width(width);
    ui.add(edit).labelled_by(label.id)
}

fn todos(state: &mut State, ui: &mut Ui, palette: Palette, index: usize, project: &Project) {
    ui.label(RichText::new("To-dos").color(palette.muted));
    for (at, todo) in project.todos.iter().enumerate() {
        ui.horizontal_top(|ui| {
            let mut done = todo.done;
            let tick = checkbox_box(ui, &mut done);
            tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, done, &todo.text));
            if tick.changed() {
                state.change(index, |project| project.todos[at].done = done);
            }
            let width = ui.available_width() - 28.0;
            ui.vertical(|ui| {
                ui.set_width(width);
                let color = if todo.done { palette.muted } else { palette.text };
                ui.add(Label::new(RichText::new(&todo.text).color(color)).wrap());
            });
            let name = format!("Remove to-do {}", todo.text);
            let symbol = SfSymbol::Xmark;
            if theme::draw_glass_icon_circle(ui, symbol, &name, 20.0, false, false, palette)
                .on_hover_text("Remove")
                .clicked()
            {
                state.change(index, |project| {
                    project.todos.remove(at);
                });
            }
        });
    }
    ui.horizontal(|ui| {
        let edit = TextEdit::singleline(&mut state.drafts.todo)
            .id_salt("todo")
            .hint_text("Add a to-do")
            .desired_width(ui.available_width() - 80.0);
        let edit = ui.add(edit);
        edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "New to-do"));
        let entered = edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if (ui.button("Add").clicked() || entered) && !state.drafts.todo.trim().is_empty() {
            let text = std::mem::take(&mut state.drafts.todo).trim().to_owned();
            state.change(index, |project| project.todos.push(Todo { text, done: false }));
            // Ready for the next one.
            edit.request_focus();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_take_only_what_they_understand() {
        for (text, key) in [
            ("c#m", Some("C# minor")),
            ("Bb Maj", Some("Bb major")),
            ("F♯ minor", Some("F# minor")),
            ("b", Some("B major")),
            ("GM", Some("G major")),
            ("H minor", None),
            ("C# mi", None),
            ("é", None),
        ] {
            assert_eq!(read_key(text).as_deref(), key, "{text}");
        }
        assert_eq!(read_bpm("141,5"), Some(141.5));
        for bad in ["fast", "0", "-3", "NaN", "inf", "1e9"] {
            assert_eq!(read_bpm(bad), None, "{bad}");
        }
        assert_eq!(read_date("2027-02-28").as_deref(), Some("2027-02-28"));
        for bad in ["2027", "2027-2-8", "2027-02-30", "soon"] {
            assert_eq!(read_date(bad), None, "{bad}");
        }
        assert_eq!(typed("  ", read_bpm), Some(None));
    }
}
