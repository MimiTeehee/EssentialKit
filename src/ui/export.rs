//! Export Studio: what goes in the kit on one side, and every file as it will
//! be written on the other.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

use eframe::egui::{
    Align, Align2, CentralPanel, Frame, Label, Layout as Direction, Margin, Panel, RichText, Role,
    ScrollArea, Sense, Shape, Spinner, Stroke, TextEdit, TextStyle, Ui, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext, glass,
    project::explain,
    templates::Names as TemplateNames,
    theme::{self, Palette},
    widgets::{
        checkbox, choice, combo, dialog, empty_state, import_menu, open_folder, page_row,
        primary_button,
    },
};
use crate::{
    core::{
        export_engine::{
            Check, Content, Done, ExportWork, Finding, Kit, NfoPlace, Plan, Protected, Target,
            check, plan,
        },
        export_kit::{self, ExportOptions, Layout, Names, Request},
        folder_engine::FolderTemplate,
        library::{Library, NameSource},
        module::Module,
        naming_engine::Template,
        nfo_engine::NfoTemplate,
    },
    utils::format,
};

const ROW: f32 = 24.0;
const INDENT: f32 = 18.0;
/// Lets a name be typed without reading the disk for every letter.
const CHECK_DELAY: Duration = Duration::from_millis(250);
const RELOAD: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Choices,
    Preview,
}

#[derive(Default)]
pub struct State {
    /// The project this state belongs to.
    project: PathBuf,
    /// Only on narrow windows. Otherwise both are in view.
    tab: Tab,
    naming_names: TemplateNames,
    folder_names: TemplateNames,
    nfo_names: TemplateNames,
    templates: Option<Templates>,

    /// What `plan` was made from.
    made_from: Option<Inputs>,
    plan: Arc<Plan>,
    /// Samples in each folder and everything inside it, by path.
    counts: HashMap<String, usize>,
    collapsed: HashSet<String>,
    /// Positions of the entries that are not in a closed folder.
    visible: Vec<usize>,

    /// What the disk is or was compared with.
    checked: Option<(Target, Protected)>,
    /// When to start comparing.
    check_at: Option<Instant>,
    checking: Option<Receiver<Check>>,
    check: Option<Check>,

    /// The user wants the kit in the folder that FL Studio shows.
    applying: bool,
    confirm: Option<Box<ExportWork>>,
    done: Option<Done>,
}

/// The templates that the options name, as they are on disk.
pub(super) struct Templates {
    layout: Layout,
    names: Names,
    nfo_name: Option<String>,
    with_nfo: bool,
    read: Instant,
    folders: Option<FolderTemplate>,
    naming: Option<Template>,
    nfo: Option<NfoTemplate>,
    problem: Option<String>,
}

#[derive(Clone, PartialEq)]
pub(super) struct Inputs {
    revision: u64,
    options: ExportOptions,
    source: NameSource,
    folders: Option<FolderTemplate>,
    naming: Option<Template>,
    nfo: Option<NfoTemplate>,
    problem: Option<String>,
}

impl Templates {
    /// A template can be changed on another page, or on disk.
    pub(super) fn is_current(&self, options: &ExportOptions) -> bool {
        self.layout == options.layout
            && self.names == options.names
            && self.nfo_name == options.nfo_template
            && self.with_nfo == options.nfo
            && self.read.elapsed() < RELOAD
    }

    /// Everything that [`build`](Self::build) depends on.
    pub(super) fn inputs(&self, library: &Library, options: &ExportOptions) -> Inputs {
        Inputs {
            revision: library.revision(),
            options: options.clone(),
            source: library.naming().map(|naming| naming.source).unwrap_or_default(),
            folders: self.folders.clone(),
            naming: self.naming.clone(),
            nfo: self.nfo.clone(),
            problem: self.problem.clone(),
        }
    }

    /// Never falls back to other folders or names than the user chose.
    pub(super) fn build(&self, library: &Library, options: &ExportOptions) -> Result<Kit, String> {
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        let request = Request {
            library,
            options,
            folders: self.folders.as_ref(),
            naming: self.naming.as_ref(),
            nfo: self.nfo.as_ref(),
        };
        export_kit::build(&request).map_err(|error| explain(&error))
    }
}

impl Inputs {
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
}

impl State {
    pub fn finished(&mut self, done: Option<Done>) {
        self.done = done;
        // The kit is there now.
        self.check_again();
    }

    fn check_again(&mut self) {
        self.check = None;
        self.checking = None;
        self.check_at = Some(Instant::now());
    }

    fn findings(&self) -> impl Iterator<Item = &Finding> {
        let checked = self.check.iter().flat_map(|check| &check.findings);
        self.plan.findings.iter().chain(checked)
    }

    fn show_open_folders(&mut self) {
        let mut hidden: Option<String> = None;
        self.visible.clear();
        for (index, entry) in self.plan.entries.iter().enumerate() {
            if hidden.as_ref().is_some_and(|folder| entry.path.starts_with(folder.as_str())) {
                continue;
            }
            hidden = (entry.content == Content::Folder && self.collapsed.contains(&entry.path))
                .then(|| format!("{}/", entry.path));
            self.visible.push(index);
        }
    }
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let Some(library) = cx.library.take() else {
        *state = State::default();
        page_row(ui, |ui| drop(ui.heading("Export Studio")));
        let text = "A kit is made from the samples of a project.";
        empty_state(ui, cx.palette, "No project is open", text, |ui| {
            if primary_button(ui, cx.palette, "New project…").clicked() {
                cx.actions.push(Action::NewProject);
            }
            if ui.button("Open project…").clicked() {
                cx.actions.push(Action::ChooseProject);
            }
        });
        return;
    };
    if state.project != library.folder() {
        *state = State { project: library.folder().to_path_buf(), ..State::default() };
    }
    if library.samples().is_empty() {
        page_row(ui, |ui| drop(ui.heading("Export Studio")));
        let text = "Import some first. Drop files, folders or ZIP kits anywhere in this window.";
        empty_state(ui, cx.palette, "No samples to export", text, |ui| import_menu(ui, cx));
        return;
    }

    let mut options = library.export_options().clone();
    refresh(state, ui, cx, library, &options);

    let wide = ui.available_width() > 700.0;
    header(state, ui, cx, library, &options, wide);
    result(state, ui, cx);
    if wide {
        let margin = Margin { right: 6, ..glass::SHEET };
        let side = Frame::new().inner_margin(margin);
        Panel::left("export_choices")
            .default_size(320.0)
            .size_range(270.0..=460.0)
            .show_separator_line(false)
            .frame(side)
            .show(ui, |ui| {
                glass::behind(ui, cx.palette, margin);
                choices(state, ui, cx, library, &mut options);
            });
        let gap = Margin { left: 12, ..Margin::ZERO };
        glass::main_sheet(ui, cx.palette, gap, |ui| preview(state, ui, cx));
    } else if state.tab == Tab::Choices {
        glass::main_sheet(ui, cx.palette, Margin::ZERO, |ui| {
            choices(state, ui, cx, library, &mut options)
        });
    } else {
        glass::main_sheet(ui, cx.palette, Margin::ZERO, |ui| preview(state, ui, cx));
    }
    confirm(state, ui, cx, &mut options);
    if options != *library.export_options() {
        library.set_export_options(options);
        // The preview follows in the next frame.
        ui.ctx().request_repaint();
    }
}

fn destination(cx: &PageContext<'_>, options: &ExportOptions) -> PathBuf {
    let own = options.destination.as_ref();
    own.or(cx.settings.export_folder.as_ref()).unwrap_or(&cx.paths.exports_dir).clone()
}

pub(super) fn load_templates(cx: &PageContext<'_>, options: &ExportOptions) -> Templates {
    let mut templates = Templates {
        layout: options.layout.clone(),
        names: options.names.clone(),
        nfo_name: options.nfo_template.clone(),
        with_nfo: options.nfo,
        read: Instant::now(),
        folders: None,
        naming: None,
        nfo: None,
        problem: None,
    };
    if let Layout::Template(name) = &options.layout {
        match cx.folder_templates.load_or_built_in(name) {
            Ok(template) => templates.folders = Some(template),
            Err(error) => templates.problem = Some(explain(&error)),
        }
    }
    if let Names::Template(name) = &options.names {
        match cx.templates.load_or_built_in(name) {
            Ok(template) => templates.naming = Some(template),
            Err(error) => templates.problem = Some(explain(&error)),
        }
    }
    if let Some(name) = options.nfo_template.as_ref().filter(|_| options.nfo) {
        match cx.nfo_templates.load(name) {
            Ok(template) => templates.nfo = Some(template),
            Err(error) => templates.problem = Some(explain(&error)),
        }
    }
    templates
}

/// Brings the preview up to date, but only after a change.
fn refresh(
    state: &mut State,
    ui: &Ui,
    cx: &PageContext<'_>,
    library: &Library,
    options: &ExportOptions,
) {
    if !state.templates.as_ref().is_some_and(|loaded| loaded.is_current(options)) {
        state.templates = Some(load_templates(cx, options));
    }
    let Some(templates) = &state.templates else { return };
    let inputs = templates.inputs(library, options);
    if state.made_from.as_ref() != Some(&inputs) {
        let made = match templates.build(library, options) {
            Ok(kit) => plan(&kit),
            Err(problem) => Plan { findings: vec![Finding::error("", problem)], ..Plan::default() },
        };
        if *state.plan != made {
            state.counts = count_samples(&made);
            state.plan = Arc::new(made);
            state.show_open_folders();
        }
        // Also with the same plan: files it must not touch can have moved.
        state.check = None;
        state.checking = None;
        state.check_at = Some(Instant::now() + CHECK_DELAY);
        state.made_from = Some(inputs);
    }

    let target =
        Target { destination: destination(cx, options), folder: options.folder, zip: options.zip };
    let same_place = state.checked.as_ref().is_some_and(|(checked, _)| *checked == target);
    if !same_place {
        state.checked = None;
        state.check_again();
    }
    if let Some(at) = state.check_at {
        if let Some(wait) = at.checked_duration_since(Instant::now()).filter(|wait| !wait.is_zero())
        {
            ui.ctx().request_repaint_after(wait);
        } else {
            state.check_at = None;
            start_check(state, ui, library, target);
        }
    }
    if let Some(checking) = &state.checking {
        match checking.try_recv() {
            Ok(check) => {
                state.check = Some(check);
                state.checking = None;
            }
            Err(TryRecvError::Disconnected) => state.checking = None,
            Err(TryRecvError::Empty) => {}
        }
    }
}

fn start_check(state: &mut State, ui: &Ui, library: &Library, target: Target) {
    let samples = library.samples().iter().map(|sample| library.path_of(sample));
    let images = library.images().iter().map(|image| library.image_path(image));
    let protected = Protected {
        files: samples.chain(images).chain([library.file()]).collect(),
        project_folder: library.folder().to_path_buf(),
    };
    state.checked = Some((target.clone(), protected.clone()));
    let (sender, receiver) = channel();
    let (plan, ctx) = (state.plan.clone(), ui.ctx().clone());
    let work = move || {
        // Fails only when the answer is not needed any more.
        let _ = sender.send(check(&plan, &target, &protected));
        ctx.request_repaint();
    };
    match std::thread::Builder::new().name("export check".to_owned()).spawn(work) {
        Ok(_) => state.checking = Some(receiver),
        Err(error) => tracing::error!(%error, "the destination was not checked"),
    }
}

fn count_samples(plan: &Plan) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for entry in plan.entries.iter().filter(|entry| entry.content.is_sample()) {
        let mut path = entry.path.as_str();
        while let Some((folder, _)) = path.rsplit_once('/') {
            *counts.entry(folder.to_owned()).or_default() += 1;
            path = folder;
        }
    }
    counts
}

fn header(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    options: &ExportOptions,
    wide: bool,
) {
    page_row(ui, |ui| {
        ui.heading("Export Studio");
        if !wide {
            ui.add_space(8.0);
            ui.selectable_value(&mut state.tab, Tab::Choices, "Choices");
            ui.selectable_value(&mut state.tab, Tab::Preview, "Preview");
        }
        ui.with_layout(Direction::right_to_left(Align::Center), |ui| {
            let blocked = state.findings().any(|finding| finding.blocks);
            let up_to_date = options == library.export_options();
            let ready = state.check.is_some() && state.check_at.is_none() && up_to_date;
            let enabled = ready && !blocked && !cx.busy;
            let button =
                ui.add_enabled_ui(enabled, |ui| primary_button(ui, cx.palette, "Export kit"));
            let reason = if cx.busy {
                "Wait for what is running now."
            } else if blocked {
                "Something has to be solved first. See the list of checks."
            } else {
                "The destination is still being checked."
            };
            if button.inner.on_disabled_hover_text(reason).clicked() {
                ask_or_export(state, cx);
            }
            if !ready && !cx.busy {
                ui.add(Spinner::new().size(16.0));
            }
        });
    });
}

fn ask_or_export(state: &mut State, cx: &mut PageContext<'_>) {
    let (Some(check), Some((target, protected))) = (&state.check, &state.checked) else { return };
    let work = Box::new(ExportWork {
        plan: Plan::clone(&state.plan),
        target: target.clone(),
        protected: protected.clone(),
        into_existing: check.folder_exists,
        replace: check.existing.clone(),
        remove: check.outdated.clone(),
    });
    if work.into_existing || !work.replace.is_empty() {
        state.confirm = Some(work);
    } else {
        cx.actions.push(Action::Export(work));
    }
}

/// Asks before anything is added to or replaced in an existing kit.
fn confirm(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, options: &mut ExportOptions) {
    let Some(work) = state.confirm.take() else { return };
    let free_name = state.check.as_ref().and_then(|check| check.free_name.clone());
    let palette = cx.palette;
    let mut close = false;
    let modal = dialog("export_confirm", palette).show(ui.ctx(), |ui| {
        ui.set_width(440.0_f32.min(ui.ctx().content_rect().width() - 60.0));
        let title = format!("“{}” is already there", work.plan.kit_name);
        super::widgets::section_title(ui, palette, &title);
        ui.add(Label::new(work.target.destination.display().to_string()).wrap());
        match work.replace.len() {
            0 => drop(ui.label("The new files are added to it. No file is replaced.")),
            count => {
                let files = format::count(count, "file", "files");
                let text = format!("{files} will be replaced for good:");
                ui.label(RichText::new(text).color(palette.warning));
                let height = ui.text_style_height(&TextStyle::Small);
                ScrollArea::vertical().max_height(140.0).show_rows(
                    ui,
                    height,
                    count,
                    |ui, rows| {
                        for path in &work.replace[rows] {
                            let text = RichText::new(path).small().color(palette.muted);
                            ui.add(Label::new(text).truncate());
                        }
                    },
                );
            }
        }
        let old = work.remove.iter().filter(|path| !path.ends_with(".nfo")).count();
        if old > 0 {
            let text = format!(
                "{} that RUMBLE made for a picture before will be removed, because it has another name now.",
                format::count(old, "empty folder", "empty folders")
            );
            ui.label(RichText::new(text).color(palette.warning));
        }
        if work.into_existing {
            ui.label("Other files in that folder stay as they are.");
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if let Some(name) = free_name
                && primary_button(ui, palette, &format!("Name it “{name}”"))
                    .on_hover_text("Changes the kit name, so that you can export next to it.")
                    .clicked()
            {
                options.kit_name = Some(name);
                close = true;
            }
            let existing_dir = work.target.destination.join(&work.plan.kit_name);
            if work.target.folder
                && existing_dir.is_dir()
                && ui
                    .button("Back up existing kit first")
                    .on_hover_text(
                        "Saves a full .zip backup of the existing kit folder before you replace anything.",
                    )
                    .clicked()
            {
                cx.actions.push(Action::BackupKit(existing_dir));
                close = true;
            }
            let text = if work.replace.is_empty() {
                "Add to the folder".to_owned()
            } else {
                format!("Replace {}", format::count(work.replace.len(), "file", "files"))
            };
            if ui.button(text).clicked() {
                cx.actions.push(Action::Export(work.clone()));
                close = true;
            }
            close |= ui.button("Cancel").clicked();
        });
    });
    if !close && !modal.should_close() {
        state.confirm = Some(work);
    }
}

/// Asks for the kit to be written where FL Studio shows it.
pub fn start_apply(state: &mut State) {
    state.applying = true;
    // Files can have changed since the last look at the disk.
    state.checked = None;
}

/// Writes the kit as a folder to where it goes. Draws a window only if the user
/// has to choose or solve something first, or files would be replaced.
pub fn apply(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    if state.project != library.folder() {
        let project = library.folder().to_path_buf();
        *state = State { project, applying: state.applying, ..State::default() };
    }
    let mut changed = library.export_options().clone();
    if state.confirm.is_some() {
        confirm(state, ui, cx, &mut changed);
    }
    if state.applying {
        let options = ExportOptions { folder: true, zip: false, ..changed.clone() };
        refresh(state, ui, cx, library, &options);
        let chosen = options.destination.is_some() || cx.settings.export_folder.is_some();
        let blocked = state.findings().any(|finding| finding.blocks);
        let ready = state.check.is_some() && state.check_at.is_none();
        if !chosen || blocked {
            apply_window(state, ui, cx, &options, chosen);
        } else if ready && !cx.busy {
            state.applying = false;
            // Another name would make a second kit.
            if let Some(check) = &mut state.check {
                check.free_name = None;
            }
            ask_or_export(state, cx);
            ui.ctx().request_repaint();
        }
    }
    if changed != *library.export_options() {
        library.set_export_options(changed);
        ui.ctx().request_repaint();
    }
}

fn apply_window(
    state: &mut State,
    ui: &Ui,
    cx: &mut PageContext<'_>,
    options: &ExportOptions,
    chosen: bool,
) {
    let palette = cx.palette;
    let mut close = false;
    let modal = dialog("apply_kit", palette).show(ui.ctx(), |ui| {
        ui.set_width(440.0_f32.min(ui.ctx().content_rect().width() - 60.0));
        super::widgets::section_title(ui, palette, "Apply to FL Studio");
        if chosen {
            let place = destination(cx, options).display().to_string();
            ui.add(Label::new(RichText::new(place).color(palette.muted)).wrap());
            ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                for finding in state.findings().filter(|finding| finding.blocks) {
                    let text = match finding.about.as_str() {
                        "" => finding.text.clone(),
                        about => format!("{about}: {}", finding.text),
                    };
                    ui.add(Label::new(RichText::new(text).color(palette.error)).wrap());
                }
            });
        } else {
            ui.add(
                Label::new(
                    "Choose the folder with your drumkits that FL Studio's browser shows. RUMBLE \
                     writes the finished kit into it as a new folder, and your samples stay where \
                     they are.",
                )
                .wrap(),
            );
        }
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if primary_button(ui, palette, "Choose folder…").clicked() {
                cx.actions.push(Action::ChooseExportFolder);
            }
            if chosen && ui.button("Open Export Studio").clicked() {
                cx.actions.push(Action::Navigate(Module::ExportStudio));
                close = true;
            }
            close |= ui.button("Cancel").clicked();
        });
    });
    state.applying = !close && !modal.should_close();
}

/// Where the last export went.
fn result(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let Some(done) = state.done.take() else { return };
    let palette = cx.palette;
    let mut keep = true;
    glass::show(ui, palette, Margin::symmetric(14, 8), |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Exported").color(palette.live));
            for path in [&done.folder, &done.zip].into_iter().flatten() {
                ui.label(path.display().to_string());
            }
            if ui.button("Show exported kit").clicked() {
                let place = done
                    .folder
                    .clone()
                    .or_else(|| done.zip.as_ref().and_then(|zip| zip.parent()).map(PathBuf::from));
                // Opening would make the folder again if it was deleted.
                match place.filter(|place| place.is_dir()) {
                    Some(place) => open_folder(cx, &place),
                    None => {
                        let text = "The exported kit is not there any more.".to_owned();
                        cx.actions.push(Action::Report(text));
                    }
                }
            }
            keep = !ui.button("Hide").clicked();
        });
    });
    ui.add_space(8.0);
    if keep {
        state.done = Some(done);
    }
}

fn title(ui: &mut Ui, palette: Palette, text: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(text).font(theme::strong(14.0)).color(palette.text));
}

fn choices(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    options: &mut ExportOptions,
) {
    let palette = cx.palette;
    ScrollArea::vertical().id_salt("export_choices").auto_shrink(false).show(ui, |ui| {
        ui.set_max_width(ui.available_width().min(460.0) - 10.0);

        let default = export_kit::default_name(library);
        let mut name = options.kit_name.clone().unwrap_or_else(|| default.to_owned());
        let label = ui.label(RichText::new("Kit name").font(theme::strong(14.0)));
        let edit = TextEdit::singleline(&mut name)
            .margin(Margin::symmetric(8, 6))
            .desired_width(f32::INFINITY);
        if ui.add(edit).labelled_by(label.id).changed() {
            options.kit_name = (name != default).then_some(name);
        }

        title(ui, palette, "Export to");
        let place = destination(cx, options).display().to_string();
        ui.add(Label::new(RichText::new(place).color(palette.muted)).wrap());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose folder…").clicked() {
                cx.actions.push(Action::ChooseExportFolder);
            }
            if options.destination.is_some()
                && ui
                    .button("Use default")
                    .on_hover_text("The export folder from the settings.")
                    .clicked()
            {
                options.destination = None;
            }
        });
        checkbox(ui, &mut options.folder, "As a normal folder");
        checkbox(ui, &mut options.zip, "As a ZIP file");

        title(ui, palette, "Folders");
        let shown = match &options.layout {
            Layout::Project if library.structure().is_none() => "One folder per category",
            Layout::Project => "From the Folder Builder",
            Layout::Categories => "One folder per category",
            Layout::Template(name) => name,
        }
        .to_owned();
        let saved = state.folder_names.get(cx.folder_templates).to_vec();
        let width = ui.available_width();
        combo(ui, "export_folders", "Folders", &shown, width, |ui| {
            let layout = &mut options.layout;
            if library.structure().is_some() {
                choice(ui, layout, Layout::Project, "From the Folder Builder");
                choice(ui, layout, Layout::Categories, "One folder per category");
            } else {
                choice(ui, layout, Layout::Project, "One folder per category");
            }
            ui.separator();
            let built_in = cx.folder_templates.built_in().iter().map(|name| (*name).to_owned());
            for name in built_in.chain(saved) {
                choice(ui, layout, Layout::Template(name.clone()), &name);
            }
        });
        checkbox(ui, &mut options.empty_folders, "Include empty folders");

        title(ui, palette, "Names");
        let shown = match &options.names {
            Names::Current => "As in the project",
            Names::Template(name) => name,
        }
        .to_owned();
        let saved = state.naming_names.get(cx.templates).to_vec();
        combo(ui, "export_names", "Names", &shown, width, |ui| {
            choice(ui, &mut options.names, Names::Current, "As in the project");
            ui.separator();
            let built_in = cx.templates.built_in().iter().map(|name| (*name).to_owned());
            for name in built_in.chain(saved) {
                choice(ui, &mut options.names, Names::Template(name.clone()), &name);
            }
        })
        .on_hover_text("A naming template changes names only in the exported kit.");
        checkbox(ui, &mut options.number_repeats, "Number names that repeat")
            .on_hover_text("When off, you have to rename samples that share a name in a folder.");

        title(ui, palette, "Look in FL Studio");
        checkbox(ui, &mut options.images, "Include images");
        checkbox(ui, &mut options.nfo, "Include NFO files");
        if options.images && options.nfo {
            checkbox(ui, &mut options.images_inside, "Show images only after opening the folder")
                .on_hover_text(super::image_manager::INSIDE);
        }
        if options.nfo {
            let as_is = "As in the NFO Editor";
            let shown = options.nfo_template.clone().unwrap_or_else(|| as_is.to_owned());
            let saved = state.nfo_names.get(cx.nfo_templates).to_vec();
            combo(ui, "export_nfo", "NFO settings", &shown, width, |ui| {
                choice(ui, &mut options.nfo_template, None, as_is);
                for name in saved {
                    choice(ui, &mut options.nfo_template, Some(name.clone()), &name);
                }
            })
            .on_hover_text(
                "A template goes over the settings of every folder, only in the exported kit.",
            );
            let label = |place| match place {
                NfoPlace::Beside => "Next to each folder",
                NfoPlace::Inside => "Inside each folder",
            };
            let shown = label(options.nfo_place);
            combo(ui, "export_nfo_place", "Place of NFO files", shown, width, |ui| {
                for place in [NfoPlace::Beside, NfoPlace::Inside] {
                    choice(ui, &mut options.nfo_place, place, label(place));
                }
            })
            .on_hover_text(
                "Other kit tools put them next to the folder. Try a kit in FL Studio before you share it.",
            );
        }

        title(ui, palette, "Categories");
        ui.horizontal(|ui| {
            if ui.button("All").clicked() {
                options.skipped_categories.clear();
            }
            if ui.button("None").clicked() {
                options.skipped_categories =
                    library.categories().iter().map(|category| category.id).collect();
            }
        });
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for sample in library.samples() {
            *counts.entry(sample.category).or_default() += 1;
        }
        for category in library.categories() {
            let Some(count) = counts.get(&category.id) else { continue };
            let mut included = !options.skipped_categories.contains(&category.id);
            if checkbox(ui, &mut included, format!("{} ({count})", category.name)).changed() {
                if included {
                    options.skipped_categories.remove(&category.id);
                } else {
                    options.skipped_categories.insert(category.id);
                }
            }
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new("Samples are copied as they are. Your files are never changed.")
                .small()
                .color(palette.muted),
        );
    });
}

fn preview(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let (mut errors, mut warnings) = (0, 0);
    for finding in state.findings() {
        if finding.blocks { errors += 1 } else { warnings += 1 }
    }
    let frame = Frame::new().inner_margin(Margin { top: 8, ..Margin::ZERO });
    let mut again = false;
    Panel::bottom("export_checks")
        .resizable(errors + warnings > 0)
        .default_size(if errors + warnings > 0 { 150.0 } else { 30.0 })
        .size_range(30.0..=(ui.available_height() * 0.6).max(31.0))
        .frame(frame)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (text, color) = match (errors, warnings, &state.check) {
                    (0, 0, None) => ("Checking the destination…".to_owned(), palette.muted),
                    (0, 0, Some(_)) => ("Ready to export".to_owned(), palette.live),
                    (0, _, _) => (
                        format::count(warnings, "thing to know", "things to know"),
                        palette.warning,
                    ),
                    _ => (
                        format::count(errors, "problem to solve first", "problems to solve first"),
                        palette.error,
                    ),
                };
                ui.label(RichText::new(text).font(theme::strong(14.0)).color(color));
                ui.with_layout(Direction::right_to_left(Align::Center), |ui| {
                    again = ui
                        .button("Check again")
                        .on_hover_text("Looks at your files and the destination again.")
                        .clicked();
                });
            });
            if errors + warnings > 0 {
                findings(state, ui, palette, errors + warnings);
            }
        });
    CentralPanel::default().frame(Frame::new()).show(ui, |ui| {
        ui.horizontal(|ui| {
            let missing = state.check.as_ref().map_or(0, |check| check.missing.len());
            let mut text = format::count(state.plan.samples() - missing, "sample", "samples");
            if let Some(check) = &state.check {
                text.push_str(&format!(", {}", format::size(check.bytes())));
            }
            ui.label(RichText::new(text).color(palette.muted));
        });
        tree(state, ui, palette);
    });
    if again {
        state.check_again();
        ui.ctx().request_repaint();
    }
}

fn findings(state: &State, ui: &mut Ui, palette: Palette, count: usize) {
    // What has to be solved goes first.
    let blocking = state.findings().filter(|finding| finding.blocks);
    let ordered: Vec<&Finding> =
        blocking.chain(state.findings().filter(|finding| !finding.blocks)).collect();
    let height = 22.0;
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.spacing_mut().interact_size.y = height;
    ScrollArea::vertical().id_salt("findings").auto_shrink(false).show_rows(
        ui,
        height,
        count,
        |ui, rows| {
            for finding in &ordered[rows] {
                let color = if finding.blocks { palette.error } else { palette.warning };
                let text = match finding.about.as_str() {
                    "" => finding.text.clone(),
                    about => format!("{about}: {}", finding.text),
                };
                ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                    ui.horizontal(|ui| {
                        ui.set_min_height(height);
                        let (dot, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                        ui.painter().circle_filled(dot.center(), 3.5, color);
                        ui.add(Label::new(&text).truncate()).on_hover_text(&text);
                    });
                });
            }
        },
    );
}

/// The kit as it will be on disk.
fn tree(state: &mut State, ui: &mut Ui, palette: Palette) {
    let mut toggled = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    let area = ScrollArea::vertical().id_salt("export_tree").auto_shrink(false);
    area.show_rows(ui, ROW, state.visible.len(), |ui, rows| {
        for &index in &state.visible[rows] {
            let entry = &state.plan.entries[index];
            let folder = entry.content == Content::Folder;
            let missing = state.check.as_ref().is_some_and(|check| check.missing.contains(&index));
            let detail = match &entry.content {
                Content::Folder => {
                    let count = state.counts.get(&entry.path).copied().unwrap_or(0);
                    // The folder of the images is not short of samples.
                    let holds_files = || {
                        state.plan.entries.iter().any(|other| {
                            other.content != Content::Folder && other.path.starts_with(&entry.path)
                        })
                    };
                    if count == 0 && holds_files() {
                        String::new()
                    } else {
                        format::count(count, "sample", "samples")
                    }
                }
                Content::Nfo(contents) => format::size(contents.len() as u64),
                _ if missing => "file is gone".to_owned(),
                _ => {
                    let size = state.check.as_ref().and_then(|check| check.sizes.get(&index));
                    size.map(|size| format::size(*size)).unwrap_or_default()
                }
            };
            let sense = if folder { Sense::click() } else { Sense::hover() };
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
            // A name that can't be seen would look like a mistake here.
            let name = match entry.name().trim() {
                "" => "Picture, no name".to_owned(),
                ".nfo" => "Picture, no name.nfo".to_owned(),
                _ => entry.name().to_owned(),
            };
            let role = if folder { Role::Button } else { Role::Label };
            response.widget_info(|| WidgetInfo::labeled(role, true, &name));
            if folder && response.hovered() {
                ui.painter().rect_filled(rect, glass::ROW_RADIUS, palette.hover);
            }
            let left = rect.left() + 6.0 + entry.depth() as f32 * INDENT;
            let middle = rect.center().y;
            if folder {
                let at = pos2(left + 5.0, middle);
                let points = if state.collapsed.contains(&entry.path) {
                    vec![at + vec2(-2.5, -4.0), at + vec2(3.0, 0.0), at + vec2(-2.5, 4.0)]
                } else {
                    vec![at + vec2(-4.0, -2.5), at + vec2(4.0, -2.5), at + vec2(0.0, 3.0)]
                };
                ui.painter().add(Shape::convex_polygon(points, palette.muted, Stroke::NONE));
            }
            let font =
                if folder { theme::strong(14.0) } else { TextStyle::Body.resolve(ui.style()) };
            let color = if missing { palette.muted } else { palette.text };
            let small = TextStyle::Small.resolve(ui.style());
            let right = pos2(rect.right() - 10.0, middle);
            let used = ui.painter().text(right, Align2::RIGHT_CENTER, detail, small, palette.muted);
            let room = rect.with_max_x(used.left() - 8.0);
            ui.painter().with_clip_rect(room.intersect(ui.clip_rect())).text(
                pos2(left + 16.0, middle),
                Align2::LEFT_CENTER,
                &name,
                font,
                color,
            );
            if response.clicked() {
                toggled = Some(entry.path.clone());
            }
            match &entry.content {
                Content::Sample(source) | Content::Image(source) => {
                    response.on_hover_text(format!("Copied from {}", source.display()));
                }
                Content::TrimmedSample(source, trim, _) => {
                    let (start, end) = (trim.start_seconds(), trim.end_seconds());
                    let source = source.display();
                    let text = format!("Made from {source}, from {start:.3} s up to {end:.3} s");
                    response.on_hover_text(text);
                }
                Content::CutImage(source, cut) => {
                    let [width, height] = cut.size;
                    let source = source.display();
                    let text = format!("Made from {source}, at {width} × {height} pixels");
                    response.on_hover_text(text);
                }
                Content::Folder | Content::Nfo(_) => {}
            }
        }
    });
    if let Some(path) = toggled {
        if !state.collapsed.remove(&path) {
            state.collapsed.insert(path);
        }
        state.show_open_folders();
    }
}
