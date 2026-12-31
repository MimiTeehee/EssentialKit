//! The NFO Editor: a form and the raw text for each folder of the kit, and a
//! rough picture of the result.
//!
//! Form and text work on the same [`Nfo`], so they are always in step.

use std::{
    collections::{BTreeSet, HashMap, VecDeque},
    path::PathBuf,
    time::{Duration, Instant},
};

use eframe::egui::{
    Align2, Button, CentralPanel, CollapsingHeader, Color32, DragValue, FontId, Frame, Image,
    Margin, Panel, Rect, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind, TextEdit,
    TextureHandle, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::{
    Action, ImageUse, PageContext, folder_colors, glass, icon_browser, icon_font, image_layouts,
    image_manager,
    nfo_preview::{self, Clicked},
    project::explain,
    shortcuts,
    templates::{NameField, Names},
    theme::{self, Palette},
    widgets::{checkbox, dialog, empty_state, page_header, primary_button, section_title},
};
use crate::{
    config::{Command, SavedIcon},
    core::{
        arrange::{Arrangement, LOWEST, folder_groups},
        folder_engine::Structure,
        library::Library,
        module::Module,
        nfo_engine::{self, Color, Field, Issue, Level, Nfo, NfoTemplate},
    },
    utils::format,
};

/// The kit in sets of folder ids.
const KIT: i64 = 0;
const MAX_UNDO: usize = 100;
/// Changes of one kind that follow each other this fast are undone together.
const ONE_CHANGE: Duration = Duration::from_millis(900);

/// The image of a folder, from the Image Manager.
pub struct Picture {
    /// What the `Bitmap=` line has to say.
    pub bitmap: String,
    /// Loaded for drawing, once that is done.
    pub texture: Option<TextureHandle>,
    /// The part of the texture that the folder shows, and its size in pixels in
    /// the finished kit.
    pub uv: Rect,
    pub size: Vec2,
    /// Whether the file is there and can be read.
    pub exists: bool,
}

/// The images of the folders that have one. `None` is the kit.
pub type Pictures = HashMap<Option<i64>, Picture>;

/// Where a change comes from. Typing or dragging makes many changes in a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Raw(Option<i64>),
    Form(Option<i64>, Option<Field>),
    /// The color of several folders at once.
    Colors,
    /// Always undone on its own.
    Command,
}

pub type Settings = Vec<(Option<i64>, Nfo)>;

/// What a change replaced.
enum Step {
    Settings(Settings),
    Order(Arrangement),
}

#[derive(Default)]
pub struct State {
    /// The project this state belongs to.
    project: PathBuf,
    /// The folder in the form. `None` is the kit.
    active: Option<i64>,
    /// Folders that a template goes to. Always has the active one.
    selection: BTreeSet<i64>,
    /// Text that is being typed. It may not be valid yet.
    hex: Option<String>,
    raw: Option<String>,
    colors: folder_colors::State,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// Where the last change came from, and when.
    changed: Option<(Source, Instant)>,
    import: Option<(Option<i64>, PathBuf)>,
    prompt: Option<Prompt>,
    templates: Names,
    icons: icon_browser::State,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Active,
    Selection,
    Kit,
}

enum Prompt {
    SaveTemplate { field: NameField, any_folder: bool },
    UseTemplate { name: String, target: Target },
    SaveIcon { field: NameField, index: i32 },
}

impl State {
    /// Asks where to use a template, which may have been picked on another page.
    pub fn offer_template(&mut self, name: String) {
        let target = if self.selection.len() > 1 { Target::Selection } else { Target::Active };
        self.prompt = Some(Prompt::UseTemplate { name, target });
    }

    pub fn offer_import(&mut self, folder: Option<i64>, file: PathBuf) {
        self.import = Some((folder, file));
    }

    /// Numbers the folders, so that FL Studio keeps the order they have here.
    pub fn keep_order(&mut self, library: &mut Library) {
        if let Some(kit) = library.structure() {
            let settings = numbered(library, kit);
            self.replace(library, settings);
        }
    }

    /// Puts other settings in the place of those of some folders. Can be undone.
    pub fn replace(&mut self, library: &mut Library, settings: Settings) {
        self.enter(library);
        self.raw = None;
        self.hex = None;
        self.change(library, Source::Command, settings);
    }

    /// Starts over when another project is open than before.
    fn enter(&mut self, library: &Library) {
        if self.project != library.folder() {
            // A template may have been picked before this page was first shown.
            let prompt = self.prompt.take();
            *self = Self { project: library.folder().to_path_buf(), prompt, ..Self::default() };
        }
    }

    /// Makes a change that can be undone.
    fn change(&mut self, library: &mut Library, source: Source, after: Settings) {
        let before: Settings = after
            .iter()
            .map(|(folder, _)| (*folder, library.nfo(*folder).cloned().unwrap_or_default()))
            .collect();
        if before == after {
            return;
        }
        let goes_on =
            self.changed.is_some_and(|(last, when)| last == source && when.elapsed() < ONE_CHANGE)
                && source != Source::Command
                && matches!(self.undo.back(), Some(Step::Settings(last)) if {
                    last.iter().map(|(folder, _)| folder).eq(after.iter().map(|(folder, _)| folder))
                });
        if !goes_on {
            self.remember(Step::Settings(before));
        }
        self.changed = Some((source, Instant::now()));
        self.redo.clear();
        store(library, after);
    }

    fn remember(&mut self, step: Step) {
        self.undo.push_back(step);
        if self.undo.len() > MAX_UNDO {
            self.undo.pop_front();
        }
    }

    /// Puts the folders inside one folder in another order. Can be undone.
    fn arrange(&mut self, library: &mut Library, order: Arrangement, actions: &mut Vec<Action>) {
        if let Some(before) = arrange(library, order, actions) {
            self.remember(before);
            self.redo.clear();
            self.changed = None;
            self.raw = None;
        }
    }

    fn step(&mut self, library: &mut Library, back: bool, actions: &mut Vec<Action>) {
        let step = if back { self.undo.pop_back() } else { self.redo.pop() };
        let now = match step {
            Some(Step::Settings(settings)) => {
                let now = settings
                    .iter()
                    .map(|(folder, _)| (*folder, library.nfo(*folder).cloned().unwrap_or_default()))
                    .collect();
                // Show what changed.
                if let [(folder, _)] = settings[..] {
                    self.go_to(folder);
                }
                store(library, settings);
                Step::Settings(now)
            }
            Some(Step::Order(order)) => match arrange(library, order, actions) {
                Some(now) => now,
                None => return,
            },
            None => return,
        };
        if back {
            self.redo.push(now);
        } else {
            self.undo.push_back(now);
        }
        self.changed = None;
        self.hex = None;
        self.raw = None;
    }

    fn go_to(&mut self, folder: Option<i64>) {
        if self.active != folder {
            self.active = folder;
            self.selection.clear();
            self.hex = None;
            self.raw = None;
            self.changed = None;
        }
        self.selection.insert(folder.unwrap_or(KIT));
    }

    /// Drops what refers to folders that are gone.
    fn refresh(&mut self, kit: &Structure) {
        if self.active.is_some_and(|id| kit.folder(id).is_none()) {
            self.go_to(None);
        }
        self.selection.retain(|&id| id == KIT || kit.folder(id).is_some());
        self.selection.insert(self.active.unwrap_or(KIT));
    }
}

/// Returns what undoes it. If it fails, the user is told.
fn arrange(library: &mut Library, order: Arrangement, actions: &mut Vec<Action>) -> Option<Step> {
    match order.apply(library) {
        Ok(before) => Some(Step::Order(before)),
        Err(error) => {
            tracing::error!(%error, "order of folders not stored");
            actions.push(Action::Report(explain(&error)));
            None
        }
    }
}

fn store(library: &mut Library, settings: Settings) {
    for (folder, nfo) in settings {
        library.set_nfo(folder, nfo);
    }
}

pub fn name_of(kit: &Structure, folder: Option<i64>) -> &str {
    let folder = folder.and_then(|id| kit.folder(id));
    folder.map_or(kit.kit_name.as_str(), |folder| folder.name.as_str())
}

/// The kit, then every folder from top to bottom.
fn all_folders(kit: &Structure) -> Vec<(usize, Option<i64>)> {
    let folders = kit.walk().into_iter().map(|(depth, folder)| (depth + 1, Some(folder.id)));
    std::iter::once((0, None)).chain(folders).collect()
}

/// The file of a folder as it would be exported now.
pub fn exported(library: &Library, pictures: &Pictures, folder: Option<i64>) -> Nfo {
    let bitmap = pictures.get(&folder).map(|picture| picture.bitmap.as_str());
    library.nfo(folder).cloned().unwrap_or_default().with_bitmap(bitmap)
}

fn issues_of(library: &Library, pictures: &Pictures, folder: Option<i64>) -> Vec<Issue> {
    let picture = pictures.get(&folder);
    let image = picture
        .map(|picture| nfo_engine::Image { bitmap: &picture.bitmap, exists: picture.exists });
    library.nfo_issues(folder, image)
}

pub fn show(
    state: &mut State,
    preview: &mut nfo_preview::State,
    pictures: &Pictures,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    page_header(ui, cx.palette, Module::NfoEditor);
    let Some(library) = cx.library.take() else {
        *state = State::default();
        let text = "NFO settings are kept with the folders of a project.";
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
    state.enter(library);
    let Some(kit) = library.structure().cloned() else {
        state.prompt = None;
        let text = "Each folder of the kit gets its own look, so the folders come first.";
        empty_state(ui, cx.palette, "The kit has no folders yet", text, |ui| {
            if primary_button(ui, cx.palette, "Open the Folder Builder").clicked() {
                cx.actions.push(Action::Navigate(Module::FolderBuilder));
            }
        });
        return;
    };
    state.refresh(&kit);
    read_import(state, cx, library, &kit);
    keys(state, ui, library, cx.actions);
    toolbar(state, ui, cx, library, pictures, &kit);
    ui.add_space(4.0);

    let palette = cx.palette;
    let room = ui.available_width();
    let margin = glass::SHEET;
    let side = Frame::new().inner_margin(margin);
    Panel::left("nfo_folders")
        .default_size((room * 0.22).clamp(170.0, 260.0))
        .size_range(150.0..=(room * 0.4).max(150.0))
        .show_separator_line(false)
        .frame(side)
        .show(ui, |ui| {
            glass::behind(ui, palette, margin);
            folders(state, ui, palette, library, pictures, &kit);
        });
    let mut event = None;
    let active = state.active.unwrap_or(KIT);
    let mut selected = vec![active];
    selected.extend(state.selection.iter().filter(|&&id| id != active));
    let wide = room >= 860.0;
    if wide {
        Panel::right("nfo_result")
            .default_size((room * 0.36).clamp(280.0, 460.0))
            .size_range(240.0..=(room * 0.5).max(240.0))
            .show_separator_line(false)
            .frame(Frame::new())
            .show(ui, |ui| {
                let height = ui.available_height();
                Panel::bottom("nfo_raw")
                    .default_size(height * 0.32)
                    .size_range(130.0..=(height * 0.7).max(130.0))
                    .show_separator_line(false)
                    .frame(side)
                    .show(ui, |ui| {
                        glass::behind(ui, palette, margin);
                        raw(state, ui, palette, library, pictures);
                    });
                let gap = Margin { bottom: 12, ..Margin::ZERO };
                CentralPanel::default().frame(Frame::new().outer_margin(gap)).show(ui, |ui| {
                    event = preview.panel(ui, cx, library, pictures, &selected);
                });
            });
    }
    let gap = Margin { left: 12, right: if wide { 12 } else { 0 }, ..Margin::ZERO };
    glass::main_sheet(ui, palette, gap, |ui| {
        ScrollArea::vertical().id_salt(state.active).auto_shrink(false).show(ui, |ui| {
            // Room for the scroll bar.
            ui.set_max_width(ui.available_width() - 10.0);
            form(state, ui, cx, library, pictures, &kit);
            if !wide {
                ui.add_space(10.0);
                glass::show(ui, palette, margin, |ui| {
                    ui.set_height(240.0);
                    raw(state, ui, palette, library, pictures);
                });
                ui.add_space(10.0);
                ui.allocate_ui(vec2(ui.available_width(), 320.0), |ui| {
                    ui.set_height(320.0);
                    event = preview.panel(ui, cx, library, pictures, &selected);
                });
            }
        });
    });
    match event {
        Some(Clicked::Folder(folder) | Clicked::Toggle(folder)) => state.go_to(folder),
        Some(Clicked::Sample(id)) => cx.audio.play(library, id, 0.0),
        Some(Clicked::StopAudio) => cx.audio.player.stop(),
        Some(Clicked::Resize(fits)) => nfo_preview::resize(library, fits, cx.actions),
        Some(Clicked::Crop(folder)) => cx.actions.push(Action::OpenImages(folder)),
        Some(Clicked::KeepOrder) => {
            let after = numbered(library, &kit);
            state.change(library, Source::Command, after);
        }
        Some(Clicked::Arrange(order)) => state.arrange(library, order, cx.actions),
        Some(Clicked::Hide) | None => {}
    }
    prompts(state, ui, cx, library, pictures, &kit);
}

fn read_import(
    state: &mut State,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    kit: &Structure,
) {
    let Some((folder, file)) = state.import.take() else { return };
    if folder.is_some_and(|id| kit.folder(id).is_none()) {
        return;
    }
    let read = std::fs::metadata(&file).and_then(|info| {
        if info.len() > nfo_engine::MAX_BYTES {
            return Err(std::io::Error::other("it is too large to be an NFO file"));
        }
        std::fs::read(&file)
    });
    match read {
        Ok(bytes) => {
            state.go_to(folder);
            state.raw = None;
            state.hex = None;
            state.change(library, Source::Command, vec![(folder, Nfo::from_bytes(&bytes))]);
        }
        Err(error) => {
            tracing::warn!(%error, file = %file.display(), "NFO file not read");
            cx.actions.push(Action::Report(format!("The NFO file was not imported: {error}.")));
        }
    }
}

fn keys(state: &mut State, ui: &Ui, library: &mut Library, actions: &mut Vec<Action>) {
    let ctx = ui.ctx();
    if state.prompt.is_some()
        || ctx.memory(|memory| memory.top_modal_layer().is_some())
        || ctx.text_edit_focused()
    {
        return;
    }
    if shortcuts::pressed(ctx, Command::Redo) {
        state.step(library, false, actions);
    } else if shortcuts::pressed(ctx, Command::Undo) {
        state.step(library, true, actions);
    }
}

fn toolbar(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    pictures: &Pictures,
    kit: &Structure,
) {
    let active = state.active;
    let current = exported(library, pictures, active);
    ui.horizontal_wrapped(|ui| {
        let import = ui.button("Import NFO…");
        if import.on_hover_text("Replaces the settings of the open folder").clicked() {
            cx.actions.push(Action::ChooseNfo(active));
        }
        if ui.add_enabled(!current.is_blank(), Button::new("Save a copy…")).clicked() {
            let name = nfo_engine::file_name(name_of(kit, active));
            cx.actions.push(Action::SaveNfo { name, text: current.to_file_text() });
        }
        ui.menu_button("Templates", |ui| {
            let names = state.templates.get(cx.nfo_templates).to_vec();
            ui.add_enabled_ui(!names.is_empty(), |ui| {
                ui.menu_button("Use a template", |ui| {
                    ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                        for name in names {
                            if ui.button(&name).clicked() {
                                state.offer_template(name);
                                ui.close();
                            }
                        }
                    });
                });
            });
            ui.add_enabled_ui(!current.is_blank(), |ui| {
                if ui.button("Save these settings as a template…").clicked() {
                    let any_folder = current.tip_names(name_of(kit, active));
                    state.prompt =
                        Some(Prompt::SaveTemplate { field: NameField::default(), any_folder });
                    ui.close();
                }
            });
        });
        ui.menu_button("Sorting", |ui| {
            ui.set_max_width(280.0);
            ui.add_enabled_ui(!kit.folders().is_empty(), |ui| {
                let text = "Number every folder in the order of the list";
                let tip = "Sets SortGroup, with the highest number for the first folder and 1 for the last one inside each folder";
                if ui.button(text).on_hover_text(tip).clicked() {
                    let after = numbered(library, kit);
                    state.change(library, Source::Command, after);
                    ui.close();
                }
                if ui.button("Remove SortGroup from every folder").clicked() {
                    let after = without_groups(library, kit);
                    state.change(library, Source::Command, after);
                    ui.close();
                }
            });
        });
        if ui
            .add_enabled(library.nfo(active).is_some(), Button::new("Clear"))
            .on_hover_text("Removes all settings of this folder")
            .clicked()
        {
            state.raw = None;
            state.change(library, Source::Command, vec![(active, Nfo::default())]);
        }
        if ui
            .add_enabled(!state.undo.is_empty(), Button::new("Undo"))
            .on_hover_text(shortcuts::text(ui.ctx(), Command::Undo))
            .clicked()
        {
            state.step(library, true, cx.actions);
        }
        if ui
            .add_enabled(!state.redo.is_empty(), Button::new("Redo"))
            .on_hover_text(shortcuts::text(ui.ctx(), Command::Redo))
            .clicked()
        {
            state.step(library, false, cx.actions);
        }
    });
}

/// SortGroup down to 1 for the folders inside each folder, because FL Studio shows the
/// highest first.
fn numbered(library: &Library, kit: &Structure) -> Settings {
    let mut counts = HashMap::new();
    kit.walk()
        .into_iter()
        .map(|(_, folder)| {
            let numbers = counts.entry(folder.parent).or_insert_with(|| {
                let count = kit.children(folder.parent).count();
                folder_groups(count, library.cover_row(folder.parent).group).into_iter()
            });
            let count = numbers.next().unwrap_or(LOWEST);
            let mut nfo = library.nfo(Some(folder.id)).cloned().unwrap_or_default();
            nfo.set(Field::SortGroup, &count.to_string());
            (Some(folder.id), nfo)
        })
        .collect()
}

fn without_groups(library: &Library, kit: &Structure) -> Settings {
    let folders = kit.folders().iter().filter_map(|folder| {
        let mut nfo = library.nfo(Some(folder.id))?.clone();
        nfo.remove(Field::SortGroup);
        Some((Some(folder.id), nfo))
    });
    folders.collect()
}

pub(super) fn rgb(color: Color) -> Color32 {
    Color32::from_rgb(color.red, color.green, color.blue)
}

fn level_color(palette: Palette, level: Level) -> Color32 {
    match level {
        Level::Error => palette.error,
        Level::Warning => palette.warning,
        Level::Note => palette.muted,
    }
}

fn folders(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    pictures: &Pictures,
    kit: &Structure,
) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let rows = all_folders(kit);
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        for (at, &(depth, folder)) in rows.iter().enumerate() {
            let id = folder.unwrap_or(KIT);
            let nfo = exported(library, pictures, folder);
            let worst = issues_of(library, pictures, folder).first().map(|issue| issue.level);
            let worst = worst.filter(|level| *level > Level::Note);
            let selected = state.selection.contains(&id);
            let name = name_of(kit, folder);

            let size = vec2(ui.available_width(), 28.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::click());
            response.widget_info(|| {
                let problem = if worst.is_some() { ", has problems" } else { "" };
                let empty = if nfo.is_blank() { ", no settings" } else { "" };
                let label = format!("{name}{empty}{problem}");
                WidgetInfo::selected(Role::Button, true, selected, label)
            });
            let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            glass::row(&painter, palette, rect, &response, selected);
            if state.active == folder {
                glass::marker(&painter, palette, rect);
            }
            let left = rect.left() + 10.0 + depth as f32 * 14.0;
            let swatch =
                Rect::from_center_size(pos2(left + 6.0, rect.center().y), vec2(12.0, 12.0));
            match nfo.color() {
                Some(color) => drop(painter.rect_filled(swatch, 3.0, rgb(color))),
                None => {
                    let stroke = Stroke::new(1.0, palette.line);
                    painter.rect_stroke(swatch, 3.0, stroke, StrokeKind::Inside);
                }
            }
            let mut room = rect;
            if let Some(level) = worst {
                let at = pos2(rect.right() - 10.0, rect.center().y);
                painter.circle_filled(at, 4.0, level_color(palette, level));
                room.max.x -= 20.0;
            }
            let strong = state.active == folder || depth == 0;
            let font = if strong { theme::strong(14.0) } else { FontId::proportional(14.0) };
            let color = if nfo.is_blank() { palette.muted } else { palette.text };
            painter.with_clip_rect(room.intersect(painter.clip_rect())).text(
                pos2(swatch.right() + 8.0, rect.center().y),
                Align2::LEFT_CENTER,
                name,
                font,
                color,
            );
            if response.clicked() {
                let modifiers = ui.input(|input| input.modifiers);
                if modifiers.command {
                    // The open folder stays part of it.
                    if state.active != folder && !state.selection.remove(&id) {
                        state.selection.insert(id);
                    }
                } else if modifiers.shift {
                    let from = rows.iter().position(|row| row.1 == state.active).unwrap_or(0);
                    let range = from.min(at)..=from.max(at);
                    state.selection =
                        rows[range].iter().map(|(_, folder)| folder.unwrap_or(KIT)).collect();
                } else {
                    state.selection.clear();
                    state.go_to(folder);
                }
            }
        }
        if state.selection.len() > 1 {
            ui.add_space(8.0);
            let text = format::count(state.selection.len(), "folder", "folders");
            ui.label(
                RichText::new(format!("{text} selected. A template can go to all of them."))
                    .small()
                    .color(palette.muted),
            );
        }
    });
}

fn form(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    pictures: &Pictures,
    kit: &Structure,
) {
    let palette = cx.palette;
    let folder = state.active;
    let name = name_of(kit, folder);
    let picture = pictures.get(&folder);
    let bitmap = picture.map(|picture| picture.bitmap.as_str());
    let before = exported(library, pictures, folder);
    let mut nfo = before.clone();

    section_title(ui, palette, name);
    let place = match folder {
        None => format!("{} goes next to the kit's folder", nfo_engine::file_name(name)),
        Some(_) => format!("{} goes next to the {name} folder", nfo_engine::file_name(name)),
    };
    ui.label(RichText::new(place).small().color(palette.muted));
    let default = cx.settings.nfo.template.clone();
    if nfo.is_blank()
        && !default.is_empty()
        && state.templates.get(cx.nfo_templates).contains(&default)
        && ui.button(format!("Start with “{default}”")).clicked()
    {
        match cx.nfo_templates.load(&default) {
            Ok(template) => nfo.apply(&template.text, name),
            Err(error) => cx.actions.push(Action::Report(explain(&error))),
        }
    }
    ui.add_space(6.0);

    let selected: Vec<Option<i64>> =
        state.selection.iter().map(|&id| (id != KIT).then_some(id)).collect();
    let subject = folder_colors::Subject { kit, active: folder, selected: &selected };
    let (colors, hex) = (&mut state.colors, &mut state.hex);
    if let Some(after) = folder_colors::show(colors, hex, ui, cx, library, &subject, &mut nfo) {
        // The open folder is one of them, or stays as it was.
        nfo.clone_from(&before);
        state.raw = None;
        state.change(library, Source::Colors, after);
    }
    ui.add_space(8.0);
    let folders = match selected.len() {
        0 | 1 => name.to_owned(),
        count => format::count(count, "folder", "folders"),
    };
    if icon_field(state, ui, cx, &mut nfo, &folders) {
        // For every selected folder, and undone on its own.
        let icon = nfo.get(Field::IconIndex).map(str::to_owned);
        let after = selected
            .iter()
            .map(|&folder| {
                let mut nfo = library.nfo(folder).cloned().unwrap_or_default();
                match &icon {
                    Some(icon) => nfo.set(Field::IconIndex, icon),
                    None => nfo.remove(Field::IconIndex),
                }
                (folder, nfo)
            })
            .collect();
        nfo.clone_from(&before);
        state.raw = None;
        state.change(library, Source::Command, after);
    }
    ui.add_space(8.0);
    number_field(ui, palette, &mut nfo, Field::HeightOfs, "Extra height of the row", 0);
    ui.add_space(8.0);
    let text =
        "Place in the list. The highest group comes first, folders without a group come last";
    number_field(ui, palette, &mut nfo, Field::SortGroup, text, 1);
    ui.add_space(8.0);
    field_label(ui, palette, Field::Tip, "Shown when the mouse is over the folder");
    let mut tip = nfo.get(Field::Tip).unwrap_or_default().to_owned();
    let edit = TextEdit::singleline(&mut tip)
        .hint_text("No tooltip")
        .margin(Margin::symmetric(8, 6))
        .desired_width(f32::INFINITY);
    let edit = ui.add(edit);
    edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Tip"));
    if edit.changed() {
        if tip.is_empty() {
            nfo.remove(Field::Tip);
        } else {
            nfo.set(Field::Tip, &tip);
        }
    }
    ui.add_space(8.0);
    bitmap_field(ui, cx, library, folder, &mut nfo, picture);

    if nfo != before {
        // The text editor shows the new state, unless that is where it came from.
        state.raw = None;
        let field = Field::ALL.into_iter().find(|&field| nfo.get(field) != before.get(field));
        let after = vec![(folder, nfo.without_bitmap(bitmap))];
        state.change(library, Source::Form(folder, field), after);
    }
    problems(ui, palette, &issues_of(library, pictures, folder));
    ui.add_space(10.0);
    CollapsingHeader::new("How sure is this format?").show(ui, |ui| {
        for text in FORMAT {
            ui.label(RichText::new(text).color(palette.muted));
        }
    });
}

/// The short form of `docs/nfo-format.md`.
const FORMAT: [&str; 5] = [
    "Seen in FL Studio: Color, IconIndex, SortGroup and Bitmap work, in a file next to the folder.",
    "Color has blue first. Some themes hide it, and FL Studio's default theme shows it.",
    "Images are drawn in their full size, all the time, also when the folder is closed.",
    "Not checked: how much space HeightOfs adds, and letters outside plain English in Tip.",
    "FL Studio's icons, letters, arrows and symbols were seen too. Icons that are so large that \
     they cover the name are left out.",
];

fn field_label(ui: &mut Ui, palette: Palette, field: Field, what: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(field.key()).font(theme::strong(14.0)));
        ui.label(RichText::new(what).small().color(palette.muted));
    });
}

/// One color, for a form that is about several folders.
pub(super) fn color_field(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, nfo: &mut Nfo) {
    field_label(ui, cx.palette, Field::Color, "Color of the folder's name");
    folder_colors::solid(&mut state.hex, ui, cx, nfo);
}

/// A checkbox for whether the line is there, and its number.
fn number(ui: &mut Ui, nfo: &mut Nfo, field: Field, start: i32) {
    let mut there = nfo.get(field).is_some();
    let label = checkbox(ui, &mut there, field.key());
    if label.changed() {
        if there {
            nfo.set(field, &start.to_string());
        } else {
            nfo.remove(field);
        }
    }
    if there {
        let old = nfo.number(field).unwrap_or(start);
        let mut value = old;
        let edit = ui.add(DragValue::new(&mut value).speed(0.2).update_while_editing(false));
        edit.widget_info(|| {
            WidgetInfo::labeled(Role::SpinButton, true, format!("{} value", field.key()))
        });
        if value != old {
            nfo.set(field, &value.to_string());
        }
    }
}

pub(super) fn number_field(
    ui: &mut Ui,
    palette: Palette,
    nfo: &mut Nfo,
    field: Field,
    what: &str,
    start: i32,
) {
    ui.horizontal_wrapped(|ui| {
        number(ui, nfo, field, start);
        ui.label(RichText::new(what).small().color(palette.muted));
    });
}

/// `folders` says whose icon it is, such as “Kicks” or “3 folders”. Returns
/// whether an icon was picked in the browser.
pub(super) fn icon_field(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    nfo: &mut Nfo,
    folders: &str,
) -> bool {
    let palette = cx.palette;
    let current = nfo.number(Field::IconIndex);
    let picked = state.icons.show(ui.ctx(), cx, folders, current);
    match picked {
        Some(Some(index)) => nfo.set(Field::IconIndex, &index.to_string()),
        Some(None) => nfo.remove(Field::IconIndex),
        None => {}
    }
    ui.horizontal_wrapped(|ui| {
        number(ui, nfo, Field::IconIndex, 0);
        let index = nfo.number(Field::IconIndex);
        if let Some(index) = index {
            let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            icon_font::paint(ui.painter(), rect.shrink(3.0), index, palette.text);
        }
        if ui.button("Browse icons…").clicked() {
            state.icons.open();
        }
        let catalog = icon_font::catalog(ui.ctx());
        let (text, color) = match index.map(|index| catalog.get(index)) {
            Some(Some(icon)) if icon.too_large => {
                let text = format!("{}. Too large: it covers names in FL Studio", icon.name);
                (text, palette.warning)
            }
            Some(Some(icon)) => (icon.name.clone(), palette.muted),
            Some(None) => ("RUMBLE has no picture for this number".to_owned(), palette.muted),
            None => ("FL Studio's folder icon".to_owned(), palette.muted),
        };
        ui.label(RichText::new(text).small().color(color));
        let saved = &cx.settings.nfo.icons;
        if let Some(index) = index
            && !saved.iter().any(|icon| icon.index == index)
            && ui.button("Save this number…").clicked()
        {
            state.prompt = Some(Prompt::SaveIcon { field: NameField::default(), index });
        }
    });
    if cx.settings.nfo.icons.is_empty() {
        return picked.is_some();
    }
    let mut forget = None;
    ui.horizontal_wrapped(|ui| {
        for (at, icon) in cx.settings.nfo.icons.iter().enumerate() {
            let chosen = nfo.number(Field::IconIndex) == Some(icon.index);
            let button = ui.selectable_label(chosen, format!("{} {}", icon.name, icon.index));
            if button.clicked() {
                nfo.set(Field::IconIndex, &icon.index.to_string());
            }
            button.on_hover_text("Right-click to forget it").context_menu(|ui| {
                if ui.button("Forget this number").clicked() {
                    forget = Some(at);
                    ui.close();
                }
            });
        }
    });
    if let Some(at) = forget {
        cx.settings.nfo.icons.remove(at);
    }
    picked.is_some()
}

fn bitmap_field(
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    folder: Option<i64>,
    nfo: &mut Nfo,
    picture: Option<&Picture>,
) {
    let palette = cx.palette;
    field_label(ui, palette, Field::Bitmap, "Picture for the folder");
    if let Some(picture) = picture
        && let Some(texture) = &picture.texture
    {
        let room = vec2(ui.available_width().min(280.0), 90.0);
        let scale = (room / picture.size).min_elem().min(1.0);
        let image = Image::new((texture.id(), picture.size * scale)).uv(picture.uv);
        ui.add(image.fit_to_exact_size(picture.size * scale));
    }
    if picture.is_some() && library.export_options().images_inside {
        let text = "Exported on a small folder inside, so it shows once the folder is opened.";
        ui.label(RichText::new(text).small().color(palette.muted));
    }
    ui.horizontal_wrapped(|ui| {
        match nfo.get(Field::Bitmap) {
            Some(path) => drop(ui.monospace(path)),
            None => drop(ui.label(RichText::new("No image").color(palette.muted))),
        }
        let text = if picture.is_some() { "Change image…" } else { "Choose image…" };
        if ui.button(text).on_hover_text("A PNG or JPG file").clicked() {
            cx.actions.push(Action::ChooseImages(ImageUse::Folder(folder)));
        }
        if picture.is_some() {
            let remove = ui.button("Remove image");
            if remove.on_hover_text("The image stays in the project.").clicked()
                && let Err(error) = library.set_image(folder, None)
            {
                tracing::error!(%error, "image change not stored");
                cx.actions.push(Action::Report(explain(&error)));
            }
        }
        if picture.is_some_and(|picture| picture.exists)
            && ui.button("Crop and resize…").on_hover_text("Moves the part that shows").clicked()
        {
            cx.actions.push(Action::CropImage(vec![folder]));
        }
        if ui.button("Show all images").on_hover_text("Opens the Image Manager").clicked() {
            cx.actions.push(Action::OpenImages(folder));
        }
        // Without an image in the project, the line leads nowhere.
        if picture.is_none()
            && nfo.get(Field::Bitmap).is_some()
            && ui.button("Remove this line").clicked()
        {
            nfo.remove(Field::Bitmap);
        }
    });
    ui.add_space(6.0);
    let mut edits = Vec::new();
    image_layouts::section(ui, palette, library, folder, &mut edits);
    image_manager::apply(edits, library, cx.actions);
}

fn problems(ui: &mut Ui, palette: Palette, issues: &[Issue]) {
    if issues.is_empty() {
        return;
    }
    ui.add_space(10.0);
    let serious = issues.iter().any(|issue| issue.level > Level::Note);
    section_title(ui, palette, if serious { "Check before exporting" } else { "Good to know" });
    for issue in issues {
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, level_color(palette, issue.level));
            ui.label(issue.to_string());
        });
    }
}

fn raw(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &mut Library,
    pictures: &Pictures,
) {
    let folder = state.active;
    let bitmap = pictures.get(&folder).map(|picture| picture.bitmap.as_str());
    let mut text =
        state.raw.clone().unwrap_or_else(|| exported(library, pictures, folder).text().to_owned());
    section_title(ui, palette, "Raw NFO");
    let lines = (ui.available_height() / 16.0 - 1.0).max(4.0) as usize;
    ScrollArea::both().id_salt(("raw", folder)).auto_shrink(false).show(ui, |ui| {
        let edit = TextEdit::multiline(&mut text)
            .code_editor()
            .lock_focus(false)
            .hint_text("The file is empty, so it won't be exported.")
            .desired_width(f32::INFINITY)
            .desired_rows(lines);
        let edit = ui.add(edit);
        edit.widget_info(|| WidgetInfo::labeled(Role::MultilineTextInput, true, "Raw NFO"));
        if edit.changed() {
            let nfo = Nfo::from(text.as_str()).without_bitmap(bitmap);
            state.change(library, Source::Raw(folder), vec![(folder, nfo)]);
            state.hex = None;
            state.raw = Some(text);
        } else if !edit.has_focus() {
            state.raw = None;
        }
    });
}

/// Asks for the name of an icon number, on another page that has the icon field.
pub(super) fn icon_prompt(
    state: &mut State,
    ui: &Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
) {
    if state.prompt.is_some()
        && let Some(kit) = library.structure().cloned()
    {
        prompts(state, ui, cx, library, &Pictures::new(), &kit);
    }
}

fn prompts(
    state: &mut State,
    ui: &Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    pictures: &Pictures,
    kit: &Structure,
) {
    let Some(mut prompt) = state.prompt.take() else { return };
    let palette = cx.palette;
    let active = name_of(kit, state.active);
    let mut confirmed = false;
    let mut cancelled = false;
    let modal = dialog("nfo_prompt", palette).show(ui.ctx(), |ui| {
        ui.set_width(380.0);
        let confirm = match &mut prompt {
            Prompt::SaveTemplate { field, any_folder } => {
                section_title(ui, palette, "Save NFO template");
                confirmed = field.show(ui, palette);
                if exported(library, pictures, state.active).tip_names(active) {
                    checkbox(ui, any_folder, "Use each folder's own name in the tooltip");
                }
                ui.label(RichText::new("The image is not part of it.").color(palette.muted));
                "Save"
            }
            Prompt::UseTemplate { name, target } => {
                section_title(ui, palette, &format!("Use “{name}”"));
                ui.radio_value(target, Target::Active, format!("For {active}"));
                let count = state.selection.len();
                if count > 1 {
                    let text = format::count(count, "selected folder", "selected folders");
                    ui.radio_value(target, Target::Selection, format!("For {text}"));
                }
                ui.radio_value(target, Target::Kit, "For the kit and all its folders");
                let text = "Settings in the template replace the ones that are there. \
                            Other lines and images stay. You can undo this.";
                ui.label(RichText::new(text).color(palette.muted));
                "Use template"
            }
            Prompt::SaveIcon { field, index } => {
                section_title(ui, palette, &format!("Save icon number {index}"));
                confirmed = field.show_as(ui, palette, "Name, such as Kick");
                "Save"
            }
        };
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            confirmed |= primary_button(ui, palette, confirm).clicked();
            cancelled = ui.button("Cancel").clicked();
        });
    });
    if cancelled || (modal.should_close() && !confirmed) {
        return;
    }
    if !confirmed {
        state.prompt = Some(prompt);
        return;
    }
    match &mut prompt {
        Prompt::SaveTemplate { field, any_folder } => {
            let general = any_folder.then_some(active);
            let text = exported(library, pictures, state.active).to_template(general);
            match cx.nfo_templates.create(&field.text, &NfoTemplate { text }) {
                Ok(_) => state.templates.forget(),
                Err(error) => {
                    field.fail(&error);
                    state.prompt = Some(prompt);
                }
            }
        }
        Prompt::UseTemplate { name, target } => match cx.nfo_templates.load(name) {
            Ok(template) => {
                let folders: Vec<Option<i64>> = match target {
                    Target::Active => vec![state.active],
                    Target::Selection => {
                        state.selection.iter().map(|&id| (id != KIT).then_some(id)).collect()
                    }
                    Target::Kit => all_folders(kit).into_iter().map(|(_, folder)| folder).collect(),
                };
                let after = folders
                    .into_iter()
                    .map(|folder| {
                        let mut nfo = library.nfo(folder).cloned().unwrap_or_default();
                        nfo.apply(&template.text, name_of(kit, folder));
                        (folder, nfo)
                    })
                    .collect();
                state.raw = None;
                state.change(library, Source::Command, after);
            }
            Err(error) => cx.actions.push(Action::Report(explain(&error))),
        },
        Prompt::SaveIcon { field, index } => {
            let name = field.text.trim();
            if name.is_empty() {
                field.fail(&"a name can't be empty");
                state.prompt = Some(prompt);
            } else {
                cx.settings.nfo.icons.push(SavedIcon { index: *index, name: name.to_owned() });
            }
        }
    }
}
