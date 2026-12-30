//! The folder structure of the kit: a tree on the left, and what is in the
//! selected folder on the right. With several folders selected, the right side
//! changes all of them, see `bulk_folders.rs`.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Button, Event, Frame, Label, Layout, Margin, Modifiers, Panel, Response, RichText,
    Role, ScrollArea, Sense, TextEdit, Ui, UiBuilder, WidgetInfo, vec2,
};

use super::{
    Action, ImageUse, PageContext, bulk_folders, glass,
    image_manager::{self, Thumbnail},
    nfo_editor, player,
    project::{Report, explain},
    shortcuts,
    templates::{NameField, Names},
    theme::{self, Palette},
    widgets::{dialog, drag_label, empty_state, page_header, primary_button, section_title},
};
use crate::{
    config::Command,
    core::{
        arrange::Arrangement,
        bulk_edit::Looks,
        counting::file_by_value,
        folder_engine::{FolderError, FolderTemplate, Spot, Structure},
        library::{Library, LibraryError},
        module::Module,
        query::natural_order,
    },
    utils::format,
};

/// What the right side shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Place {
    /// The whole kit.
    #[default]
    Kit,
    Folder(i64),
    /// Everything that is in no folder.
    Outside,
}

mod panel;

pub use panel::Rows;

struct DraggedFolders(HashSet<i64>);
struct DraggedCategory(i64);
struct DraggedSamples(HashSet<i64>);

#[derive(Default)]
pub struct State {
    /// The project this state belongs to.
    project: PathBuf,
    place: Place,
    /// Every selected folder, when there are several. The one in `place` is one
    /// of them, and Shift-click starts from it.
    picked: HashSet<i64>,
    bulk: bulk_folders::State,
    /// Folders that an image file is being chosen for.
    image_for: Vec<i64>,
    collapsed: HashSet<i64>,
    search: String,
    selection: HashSet<i64>,
    anchor: Option<i64>,
    placed: Option<Placed>,
    rows: Option<(u64, Place, String, Vec<usize>)>,
    undo: VecDeque<Step>,
    redo: Vec<Step>,
    /// When the look of folders was last changed, if nothing else was since.
    looked: Option<Instant>,
    prompt: Option<Prompt>,
    templates: Names,
}

/// Which samples end up where, for one state of the project.
struct Placed {
    revision: u64,
    /// Positions in [`Library::samples`], by folder. `None` is outside the kit.
    samples: HashMap<Option<i64>, Vec<usize>>,
    /// Samples in a folder and everything inside it.
    totals: HashMap<i64, usize>,
    /// Samples of each category, wherever they are.
    categories: HashMap<i64, usize>,
}

/// What a change replaced.
enum Step {
    Folders(Structure),
    Looks(Looks),
    Order(Arrangement),
}

enum Prompt {
    New {
        parent: Option<i64>,
        field: NameField,
    },
    /// `None` is the kit itself.
    Rename {
        folder: Option<i64>,
        field: NameField,
    },
    Delete(HashSet<i64>),
    UseTemplate(String),
    UseCategories,
    SaveTemplate(NameField),
}

/// A change asked for while drawing, made once nothing borrows the library.
pub(super) type Edit = Box<dyn FnOnce(&mut Structure) -> Result<(), FolderError>>;

const MAX_UNDO: usize = 100;
/// Changes of a color that follow each other this fast are undone together.
const ONE_CHANGE: Duration = Duration::from_millis(900);

impl State {
    /// Asks to use a template, which may have been picked on another page.
    pub fn offer_template(&mut self, name: String) {
        self.prompt = Some(Prompt::UseTemplate(name));
    }

    /// Starts over when another project is open than before.
    fn enter(&mut self, library: &Library) {
        if self.project != library.folder() {
            // A template may have been picked before this page was first shown.
            let prompt = self.prompt.take();
            *self = Self { project: library.folder().to_path_buf(), prompt, ..Self::default() };
        }
    }

    /// Puts the folders of a template in place of the ones that are there.
    /// Returns whether that worked. It can be undone, unless there were none.
    pub fn use_folders(
        &mut self,
        library: &mut Library,
        cx: &mut PageContext<'_>,
        template: &FolderTemplate,
    ) -> bool {
        self.enter(library);
        let categories = library.categories().to_vec();
        if library.structure().is_none() {
            let kit = Structure::new(library.name().to_owned());
            return match kit.with_template(template, &categories) {
                Ok(kit) => store(library, cx, kit),
                Err(error) => {
                    cx.actions.push(Action::Report(explain(&error)));
                    false
                }
            };
        }
        let changed = self.change(library, cx, |kit| {
            *kit = kit.with_template(template, &categories)?;
            Ok(())
        });
        match changed {
            Ok(done) => done.is_some(),
            Err(error) => {
                cx.actions.push(Action::Report(explain(&error)));
                false
            }
        }
    }

    /// Makes a change that can be undone.
    fn change<T>(
        &mut self,
        library: &mut Library,
        cx: &mut PageContext<'_>,
        change: impl FnOnce(&mut Structure) -> Result<T, FolderError>,
    ) -> Result<Option<T>, FolderError> {
        let Some(before) = library.structure().cloned() else { return Ok(None) };
        let mut after = before.clone();
        let result = change(&mut after)?;
        if after != before {
            if !store(library, cx, after) {
                return Ok(None);
            }
            self.remember(Step::Folders(before));
        }
        Ok(Some(result))
    }

    fn remember(&mut self, step: Step) {
        self.undo.push_back(step);
        if self.undo.len() > MAX_UNDO {
            self.undo.pop_front();
        }
        self.redo.clear();
        self.looked = None;
    }

    /// Changes the look of folders. This can be undone too.
    pub fn change_looks(
        &mut self,
        library: &mut Library,
        looks: Looks,
    ) -> Result<(), LibraryError> {
        let Some(before) = looks.apply(library)? else { return Ok(()) };
        let goes_on = self.looked.is_some_and(|when| when.elapsed() < ONE_CHANGE)
            && matches!(self.undo.back(), Some(Step::Looks(last)) if last.continues(&before));
        if !goes_on {
            self.remember(Step::Looks(before));
        }
        self.looked = Some(Instant::now());
        Ok(())
    }

    /// Puts the folders inside one folder in another order. This can be undone too.
    pub fn arrange(&mut self, library: &mut Library, cx: &mut PageContext<'_>, order: Arrangement) {
        self.enter(library);
        if let Some(before) = self.take(library, cx, Step::Order(order)) {
            self.remember(before);
        }
    }

    /// The next image that comes in is for these folders.
    pub fn choose_image_for(&mut self, folders: Vec<i64>) {
        self.image_for = folders;
    }

    /// Gives an image that was just added to the folders it was chosen for.
    /// Returns a report if that did not work.
    pub fn give_image(&mut self, library: &mut Library, image: i64) -> Option<Report> {
        let folders = std::mem::take(&mut self.image_for);
        if self.project != library.folder() {
            return None;
        }
        let error = self.change_looks(library, Looks::image(&folders, Some(image))).err()?;
        tracing::error!(%error, "image change not stored");
        let summary = format!("The folders did not get the image: {error}.");
        Some(Report { title: "Image report", summary, rows: Vec::new() })
    }

    /// Puts back what a step holds. Returns the step that undoes this.
    fn take(
        &mut self,
        library: &mut Library,
        cx: &mut PageContext<'_>,
        step: Step,
    ) -> Option<Step> {
        self.looked = None;
        match step {
            Step::Folders(structure) => {
                let now = library.structure().cloned()?;
                store(library, cx, structure).then_some(Step::Folders(now))
            }
            Step::Order(order) => match order.apply(library) {
                Ok(now) => Some(Step::Order(now)),
                Err(error) => {
                    tracing::error!(%error, "order of folders not stored");
                    cx.actions.push(Action::Report(explain(&error)));
                    None
                }
            },
            Step::Looks(looks) => match looks.clone().apply(library) {
                Ok(now) => Some(Step::Looks(now.unwrap_or(looks))),
                Err(error) => {
                    tracing::error!(%error, "folder looks not stored");
                    cx.actions.push(Action::Report(explain(&error)));
                    None
                }
            },
        }
    }

    /// Undoes the last change of folders or their looks.
    pub fn undo(&mut self, library: &mut Library, cx: &mut PageContext<'_>) {
        if let Some(before) = self.undo.pop_back()
            && let Some(now) = self.take(library, cx, before)
        {
            self.redo.push(now);
        }
    }

    /// Makes the last undone change again.
    pub fn redo(&mut self, library: &mut Library, cx: &mut PageContext<'_>) {
        if let Some(after) = self.redo.pop()
            && let Some(now) = self.take(library, cx, after)
        {
            self.undo.push_back(now);
        }
    }

    /// The folder that is open, or `None` within for the kit.
    pub fn opened(&self) -> Option<Option<i64>> {
        match self.place {
            Place::Kit => Some(None),
            Place::Folder(id) => Some(Some(id)),
            Place::Outside => None,
        }
    }

    pub fn open_folder(&mut self, folder: Option<i64>) {
        self.go_to(folder.map_or(Place::Kit, Place::Folder));
    }

    /// Selects this and nothing else.
    fn go_to(&mut self, place: Place) {
        self.picked.clear();
        self.open(place);
    }

    fn open(&mut self, place: Place) {
        if self.place != place {
            self.place = place;
            self.search.clear();
            self.selection.clear();
            self.anchor = None;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The selected folders in the order of the tree. Empty for the kit.
    pub fn selected(&self, library: &Library) -> Vec<i64> {
        let Some(structure) = library.structure() else { return Vec::new() };
        let targets = self.targets();
        let ids = structure.walk().into_iter().map(|(_, folder)| folder.id);
        ids.filter(|id| targets.contains(id)).collect()
    }

    fn apply(&mut self, library: &mut Library, cx: &mut PageContext<'_>, edits: Vec<Edit>) {
        for edit in edits {
            if let Err(error) = self.change(library, cx, edit) {
                cx.actions.push(Action::Report(explain(&error)));
            }
        }
    }

    fn has_several(&self) -> bool {
        self.picked.len() > 1
    }

    /// The folders that a command is for.
    fn targets(&self) -> HashSet<i64> {
        match self.place {
            _ if self.has_several() => self.picked.clone(),
            Place::Folder(id) => HashSet::from([id]),
            _ => HashSet::new(),
        }
    }

    /// Selects like a list in Windows. `shown` are the folders in the tree now.
    fn click_folder(&mut self, id: i64, modifiers: Modifiers, shown: &[i64]) {
        let active = match self.place {
            Place::Folder(active) => Some(active),
            _ => None,
        };
        if modifiers.shift {
            let position = |id| shown.iter().position(|&other| other == id);
            let from = active.and_then(position).unwrap_or(0);
            let to = position(id).unwrap_or(from);
            if !modifiers.command {
                self.picked.clear();
            }
            self.picked.extend(&shown[from.min(to)..=from.max(to)]);
            if active.is_none() {
                self.open(Place::Folder(shown[from]));
            }
        } else if modifiers.command {
            self.picked.extend(active);
            if self.picked.len() > 1 && self.picked.remove(&id) {
                if active == Some(id)
                    && let Some(&other) = shown.iter().find(|other| self.picked.contains(other))
                {
                    self.open(Place::Folder(other));
                }
            } else {
                self.picked.insert(id);
                self.open(Place::Folder(id));
            }
        } else {
            self.go_to(Place::Folder(id));
        }
    }

    /// Like a click on it while Ctrl is held.
    pub fn toggle_folder(&mut self, library: &Library, folder: Option<i64>) {
        match (folder, library.structure()) {
            (Some(id), Some(structure)) => {
                let shown: Vec<i64> = structure.walk().iter().map(|(_, f)| f.id).collect();
                self.click_folder(id, Modifiers::COMMAND, &shown);
            }
            _ => self.open_folder(folder),
        }
    }

    fn select_all_folders(&mut self, structure: &Structure) {
        self.collapsed.clear();
        self.pick(structure.walk().iter().map(|(_, folder)| folder.id));
    }

    /// Selects these folders, which are in the order of the tree.
    fn pick(&mut self, folders: impl IntoIterator<Item = i64>) {
        let folders: Vec<i64> = folders.into_iter().collect();
        match self.place {
            Place::Folder(active) if folders.contains(&active) => {}
            _ => self.open(folders.first().map_or(Place::Kit, |&id| Place::Folder(id))),
        }
        self.picked = folders.into_iter().collect();
    }

    /// Hides what is inside a folder. Hidden folders are not selected, so that
    /// no command changes them unseen.
    fn collapse(&mut self, id: i64, structure: &Structure) {
        self.collapsed.insert(id);
        let hidden = |other: i64| other != id && structure.is_within(other, id);
        self.picked.retain(|&other| !hidden(other));
        if self.picked.is_empty() && matches!(self.place, Place::Folder(open) if hidden(open)) {
            self.open(Place::Folder(id));
        }
    }

    /// Drops folders that are gone from the selection.
    fn settle(&mut self, structure: &Structure) {
        self.picked.retain(|&id| structure.folder(id).is_some());
        let inside = matches!(self.place, Place::Folder(id) if self.picked.contains(&id));
        if !self.picked.is_empty()
            && !inside
            && let Some((_, first)) =
                structure.walk().iter().find(|(_, folder)| self.picked.contains(&folder.id))
        {
            self.open(Place::Folder(first.id));
        }
    }

    /// Brings everything that is derived from the project up to date.
    fn refresh(&mut self, library: &Library, structure: &Structure) {
        self.settle(structure);
        if let Place::Folder(id) = self.place
            && structure.folder(id).is_none()
        {
            self.go_to(Place::Kit);
        }
        let revision = library.revision();
        if self.placed.as_ref().is_none_or(|placed| placed.revision != revision) {
            self.placed = Some(Placed::new(library, structure));
        }
        let Some(placed) = &self.placed else { return };
        let current = |(seen, place, text, _): &(u64, Place, String, _)| {
            *seen == revision && *place == self.place && *text == self.search
        };
        if self.rows.as_ref().is_some_and(current) {
            return;
        }
        let wanted: Vec<String> =
            self.search.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let samples = library.samples();
        let here: Vec<usize> = match self.place {
            Place::Kit => (0..samples.len()).collect(),
            Place::Folder(id) => placed.samples.get(&Some(id)).cloned().unwrap_or_default(),
            Place::Outside => placed.samples.get(&None).cloned().unwrap_or_default(),
        };
        let mut rows: Vec<(String, usize)> = here
            .into_iter()
            .map(|index| (samples[index].info.name.to_lowercase(), index))
            .filter(|(name, _)| wanted.iter().all(|word| name.contains(word)))
            .map(|(_, index)| (file_by_value(&samples[index].info.name), index))
            .collect();
        rows.sort_by(|a, b| natural_order(&a.0, &b.0));
        let rows: Vec<usize> = rows.into_iter().map(|(_, index)| index).collect();
        // Something hidden must never be changed by a command on the selection.
        let shown: HashSet<i64> = rows.iter().map(|&index| samples[index].id).collect();
        self.selection.retain(|id| shown.contains(id));
        self.rows = Some((revision, self.place, self.search.clone(), rows));
    }
}

impl Placed {
    fn new(library: &Library, structure: &Structure) -> Self {
        let mut samples: HashMap<Option<i64>, Vec<usize>> = HashMap::new();
        let mut categories = HashMap::new();
        for (index, sample) in library.samples().iter().enumerate() {
            samples.entry(structure.folder_of(sample)).or_default().push(index);
            *categories.entry(sample.category).or_default() += 1;
        }
        let mut totals: HashMap<i64, usize> = HashMap::new();
        // Children come after their parents, so going backwards adds them up.
        for (_, folder) in structure.walk().into_iter().rev() {
            let own = samples.get(&Some(folder.id)).map_or(0, Vec::len);
            let total = totals.entry(folder.id).or_default();
            *total += own;
            let total = *total;
            if let Some(parent) = folder.parent {
                *totals.entry(parent).or_default() += total;
            }
        }
        Self { revision: library.revision(), samples, totals, categories }
    }

    fn outside(&self) -> usize {
        self.samples.get(&None).map_or(0, Vec::len)
    }

    fn in_category(&self, category: i64) -> usize {
        self.categories.get(&category).copied().unwrap_or(0)
    }
}

/// Returns whether it worked. If not, the user is told.
fn store(library: &mut Library, cx: &mut PageContext<'_>, structure: Structure) -> bool {
    library
        .set_structure(structure)
        .inspect_err(|error| {
            tracing::error!(%error, "folder structure not stored");
            cx.actions.push(Action::Report(format!("The folders were not saved: {error}.")));
        })
        .is_ok()
}

pub fn show(
    state: &mut State,
    images: &mut image_manager::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    page_header(ui, cx.palette, Module::FolderBuilder);
    let Some(library) = cx.library.take() else {
        state.prompt = None;
        let text = "The folders of a kit are kept in its project.";
        empty_state(ui, cx.palette, "No project is open", text, |ui| {
            if primary_button(ui, cx.palette, "New project…").clicked() {
                cx.actions.push(Action::NewProject);
            }
            if ui.button("Edit a drumkit…").on_hover_text(super::widgets::EDIT_KIT).clicked() {
                cx.actions.push(Action::ChooseKit);
            }
            if ui.button("Open project…").clicked() {
                cx.actions.push(Action::ChooseProject);
            }
        });
        return;
    };
    state.enter(library);
    if library.structure().is_none() {
        start(state, ui, cx, library);
    } else {
        edit(state, images, ui, cx, library);
    }
    prompts(state, ui, cx, library);
}

/// The first choice: what to begin with.
fn start(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let kit = || Structure::new(library.name().to_owned());
    let mut chosen = None;
    let text = "Begin with one of these. You can change everything afterwards.";
    empty_state(ui, cx.palette, "Build the folders of your kit", text, |ui| {
        if primary_button(ui, cx.palette, "One folder for each category").clicked() {
            let name = library.name().to_owned();
            chosen = Some(Structure::from_categories(name, library.categories()));
        }
        ui.menu_button("Use a template", |ui| {
            if let Some(name) = template_menu(state, ui, cx) {
                state.prompt = Some(Prompt::UseTemplate(name));
            }
        });
        if ui.button("Start empty").clicked() {
            chosen = Some(kit());
        }
    });
    if let Some(structure) = chosen {
        store(library, cx, structure);
    }
}

fn template_menu(state: &mut State, ui: &mut Ui, cx: &PageContext<'_>) -> Option<String> {
    let mut picked = None;
    let store = cx.folder_templates;
    for name in store.built_in() {
        if ui.button(*name).clicked() {
            picked = Some((*name).to_owned());
        }
    }
    let saved = state.templates.get(store);
    if !saved.is_empty() {
        ui.separator();
        ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for name in saved {
                if ui.button(name).clicked() {
                    picked = Some(name.clone());
                }
            }
        });
    }
    if picked.is_some() {
        ui.close();
    }
    picked
}

/// Puts copied samples into the selected folder.
fn paste(state: &mut State, cx: &mut PageContext<'_>, library: &mut Library) {
    let into = match state.place {
        Place::Kit => None,
        Place::Folder(id) => Some(Some(id)),
        Place::Outside => Some(None),
    };
    if let Some(folder) = into
        && let Some(samples) = cx.pasted.take()
        && let Ok(Some(())) = state.change(library, cx, |kit| {
            kit.place(samples.iter().copied(), folder);
            Ok(())
        })
    {
        // Shows which ones they are, also when several folders were selected.
        state.picked.clear();
        state.search.clear();
        state.selection = samples;
    }
}

fn edit(
    state: &mut State,
    images: &mut image_manager::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
) {
    keys(state, ui, cx, library);
    paste(state, cx, library);
    toolbar(state, ui, cx, library);
    ui.add_space(4.0);
    let pictures = images.pictures(library, ui.ctx());
    let mut edits: Vec<Edit> = Vec::new();
    let mut looks = None;
    {
        let library: &Library = library;
        let Some(structure) = library.structure() else { return };
        state.refresh(library, structure);
        let margin = glass::SHEET;
        let room = ui.available_width();
        Panel::left("folder_tree")
            .default_size((room * 0.42).clamp(280.0, 420.0))
            .size_range(240.0..=(room * 0.6).max(240.0))
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(margin))
            .show(ui, |ui| {
                glass::behind(ui, cx.palette, margin);
                panel::tree(state, &pictures, ui, cx, library, Rows::WithSamples, &mut edits);
            });
        let gap = Margin { left: 12, ..Margin::ZERO };
        glass::main_sheet(ui, cx.palette, gap, |ui| {
            if state.has_several() {
                let thumbnails = images.thumbnails(library, ui.ctx());
                looks = several(state, ui, cx, library, structure, &thumbnails, &mut edits);
            } else {
                contents(state, ui, cx, library, structure, &mut edits);
            }
        });
        dragging(ui, cx.palette, library, structure);
    }
    state.apply(library, cx, edits);
    if let Some(looks) = looks
        && let Err(error) = state.change_looks(library, looks)
    {
        tracing::error!(%error, "folder looks not stored");
        cx.actions.push(Action::Report(explain(&error)));
    }
    nfo_editor::icon_prompt(state.bulk.editor(), ui, cx, library);
}

/// The folders alone, for a column of another page. Fills the space it is given,
/// and brings its own header, dialogs, shortcuts and undo.
pub fn panel(
    state: &mut State,
    images: &mut image_manager::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    rows: Rows,
) {
    state.enter(library);
    if library.structure().is_none() {
        start(state, ui, cx, library);
    } else {
        keys(state, ui, cx, library);
        paste(state, cx, library);
        let pictures = images.pictures(library, ui.ctx());
        let mut edits = Vec::new();
        if let Some(structure) = library.structure() {
            if can_use_keys(state, ui) && shortcuts::pressed(ui.ctx(), Command::SelectAll) {
                state.select_all_folders(structure);
            }
            state.refresh(library, structure);
            panel::tree(state, &pictures, ui, cx, library, rows, &mut edits);
            dragging(ui, cx.palette, library, structure);
        }
        state.apply(library, cx, edits);
    }
    prompts(state, ui, cx, library);
}

/// Whether nothing else is waiting for keys.
fn can_use_keys(state: &State, ui: &Ui) -> bool {
    let ctx = ui.ctx();
    state.prompt.is_none()
        && !ctx.text_edit_focused()
        && ctx.memory(|memory| memory.top_modal_layer().is_none())
}

/// The right side when several folders are selected.
fn several(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    thumbnails: &[Thumbnail],
    edits: &mut Vec<Edit>,
) -> Option<Looks> {
    if can_use_keys(state, ui) && shortcuts::pressed(ui.ctx(), Command::SelectAll) {
        state.select_all_folders(structure);
    }
    let folders = state.selected(library);
    match bulk_folders::show(&mut state.bulk, ui, cx, library, &folders, thumbnails, edits)? {
        bulk_folders::Ask::Look(looks) => return Some(looks),
        bulk_folders::Ask::ChooseImage => {
            state.image_for = folders;
            cx.actions.push(Action::ChooseImages(ImageUse::Selection));
        }
    }
    None
}

fn keys(state: &mut State, ui: &Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let ctx = ui.ctx();
    if !can_use_keys(state, ui) {
        return;
    }
    if shortcuts::pressed(ctx, Command::Redo) {
        state.redo(library, cx);
    } else if shortcuts::pressed(ctx, Command::Undo) {
        state.undo(library, cx);
    }
    if !state.selection.is_empty() && ctx.input(|input| input.events.contains(&Event::Copy)) {
        cx.actions.push(Action::Copy(state.selection.clone()));
    }
    let Some(structure) = library.structure() else { return };
    if shortcuts::pressed(ctx, Command::Rename) {
        state.ask_rename(structure);
    }
    let targets = state.targets();
    if targets.is_empty() {
        return;
    }
    if shortcuts::pressed(ctx, Command::Remove) {
        state.prompt = Some(Prompt::Delete(targets.clone()));
    }
    for (command, down) in [(Command::MoveUp, false), (Command::MoveDown, true)] {
        if shortcuts::pressed(ctx, command) {
            let _ = state.change(library, cx, |kit| {
                kit.nudge_folders(&targets, down);
                Ok(())
            });
        }
    }
}

impl State {
    fn ask_new(&mut self, parent: Option<i64>) {
        self.prompt = Some(Prompt::New { parent, field: NameField::default() });
    }

    fn ask_rename(&mut self, structure: &Structure) {
        if self.has_several() {
            return;
        }
        let (folder, name) = match self.place {
            Place::Kit => (None, Some(structure.kit_name.as_str())),
            Place::Folder(id) => (Some(id), structure.folder(id).map(|f| f.name.as_str())),
            Place::Outside => return,
        };
        if let Some(name) = name {
            self.prompt = Some(Prompt::Rename { folder, field: NameField::new(name) });
        }
    }
}

fn toolbar(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    ui.horizontal_wrapped(|ui| {
        let several = state.has_several();
        if ui
            .add_enabled(state.place != Place::Outside && !several, Button::new("Rename…"))
            .on_hover_text(shortcuts::text(ui.ctx(), Command::Rename))
            .clicked()
            && let Some(structure) = library.structure()
        {
            state.ask_rename(structure);
        }
        if ui
            .add_enabled(state.can_undo(), Button::new("Undo"))
            .on_hover_text(shortcuts::text(ui.ctx(), Command::Undo))
            .clicked()
        {
            state.undo(library, cx);
        }
        if ui
            .add_enabled(state.can_redo(), Button::new("Redo"))
            .on_hover_text(shortcuts::text(ui.ctx(), Command::Redo))
            .clicked()
        {
            state.redo(library, cx);
        }
        ui.menu_button("Templates", |ui| {
            ui.menu_button("Use a template", |ui| {
                if let Some(name) = template_menu(state, ui, cx) {
                    state.prompt = Some(Prompt::UseTemplate(name));
                }
            });
            if ui.button("One folder for each category").clicked() {
                state.prompt = Some(Prompt::UseCategories);
                ui.close();
            }
            ui.separator();
            if ui.button("Save these folders as a template…").clicked() {
                state.prompt = Some(Prompt::SaveTemplate(NameField::default()));
                ui.close();
            }
        });
    });
}

const SAMPLE_ROW: f32 = 26.0;

pub(super) fn move_to(folders: HashSet<i64>, spot: Spot) -> Edit {
    Box::new(move |kit| kit.move_folders(&folders, spot))
}

fn assign(category: i64, folder: Option<i64>) -> Edit {
    Box::new(move |kit| {
        kit.assign(category, folder);
        Ok(())
    })
}

fn place(samples: HashSet<i64>, folder: Option<i64>) -> Edit {
    Box::new(move |kit| {
        kit.place(samples, folder);
        Ok(())
    })
}

fn contents(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    let title = match state.place {
        Place::Kit => structure.kit_name.clone(),
        Place::Folder(id) => structure.path(id).join(" / "),
        Place::Outside => "Not in the kit".to_owned(),
    };
    ui.add(Label::new(RichText::new(title).font(theme::strong(18.0))).truncate());
    if let Some(placed) = &state.placed {
        categories(state.place, placed, ui, palette, library, structure, edits);
    }
    ui.add_space(6.0);
    samples(state, ui, cx, library, structure, edits);
}

fn categories(
    here: Place,
    placed: &Placed,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    structure: &Structure,
    edits: &mut Vec<Edit>,
) {
    let folder = match here {
        Place::Kit => {
            let text = "Every sample of the project and the folder it goes to.";
            ui.label(RichText::new(text).color(palette.muted));
            return;
        }
        Place::Folder(id) => Some(id),
        Place::Outside => None,
    };
    let home = |category: i64| structure.categories().get(&category).copied();
    let inside: Vec<_> =
        library.categories().iter().filter(|category| home(category.id) == folder).collect();
    let text = match (folder, inside.is_empty()) {
        (Some(_), true) => "No category goes here yet.",
        (Some(_), false) => "Categories that go here. Drag one to move it to another folder.",
        (None, true) => "Every category has a folder.",
        (None, false) => "Categories without a folder. Drag one into the tree to add it.",
    };
    ui.label(RichText::new(text).color(palette.muted));
    ui.horizontal_wrapped(|ui| {
        for category in inside {
            let count = placed.in_category(category.id);
            let text = format!("{}  {count}", category.name);
            let chip = ui.add(Button::new(text).sense(Sense::click_and_drag()));
            chip.dnd_set_drag_payload(DraggedCategory(category.id));
            let name = &category.name;
            chip.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Category {name}"))
            });
            chip.context_menu(|ui| {
                if let Some(to) = folder_menu(ui, structure, |id| Some(id) == folder) {
                    edits.push(assign(category.id, Some(to)));
                }
                if folder.is_some() {
                    ui.separator();
                    if ui.button("Take out of the kit").clicked() {
                        edits.push(assign(category.id, None));
                        ui.close();
                    }
                }
            });
        }
        let Some(folder) = folder else { return };
        ui.menu_button("Add category", |ui| {
            for category in library.categories() {
                let home = home(category.id);
                if home == Some(folder) {
                    continue;
                }
                let button = Button::new(&category.name);
                let button = match home {
                    Some(home) => {
                        button.shortcut_text(format!("now in {}", structure.path(home).join("/")))
                    }
                    None => button,
                };
                if ui.add(button).clicked() {
                    edits.push(assign(category.id, Some(folder)));
                    ui.close();
                }
            }
        });
    });
}

/// Every folder as a menu entry. Those in `off` can't be picked.
pub(super) fn folder_menu(
    ui: &mut Ui,
    structure: &Structure,
    off: impl Fn(i64) -> bool,
) -> Option<i64> {
    let mut picked = None;
    ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
        for (depth, folder) in structure.walk() {
            let button = Button::new(format!("{}{}", "    ".repeat(depth), folder.name));
            if ui.add_enabled(!off(folder.id), button).clicked() {
                picked = Some(folder.id);
                ui.close();
            }
        }
        if structure.folders().is_empty() {
            ui.label("There are no folders yet.");
        }
    });
    picked
}

fn samples(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    // Taken out while the rest of the state changes, and put back below.
    let Some(cached) = state.rows.take() else { return };
    let rows = &cached.3;
    let selection = &state.selection;
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_enabled_ui(!selection.is_empty(), |ui| {
                ui.menu_button("Move to folder", |ui| {
                    sample_menu(ui, structure, selection, edits, cx.actions);
                });
            });
            let search = TextEdit::singleline(&mut state.search)
                .hint_text("Search these samples")
                .margin(Margin::symmetric(8, 6))
                .desired_width(ui.available_width());
            ui.add(search);
        });
    });
    let mut text = format::count(rows.len(), "sample", "samples");
    if !state.selection.is_empty() {
        text.push_str(&format!(", {} selected", state.selection.len()));
    }
    ui.label(RichText::new(text).small().color(palette.muted));
    let ctx = ui.ctx();
    if state.prompt.is_none()
        && !ctx.text_edit_focused()
        && shortcuts::pressed(ctx, Command::SelectAll)
    {
        state.selection = rows.iter().map(|&index| library.samples()[index].id).collect();
    }

    if rows.is_empty() {
        let text = match state.place {
            _ if !state.search.is_empty() => "Nothing matches the search.",
            Place::Kit => "Import samples in the Library first.",
            Place::Folder(_) => {
                "Nothing goes here yet. Add a category, drag samples here, or copy them in the Library and paste them here."
            }
            Place::Outside => "Every sample has a folder.",
        };
        ui.add_space(8.0);
        ui.label(RichText::new(text).color(palette.muted));
    }
    let mut clicked = None;
    ui.spacing_mut().item_spacing.y = 0.0;
    ScrollArea::vertical().id_salt(("samples", state.place_key())).auto_shrink(false).show_rows(
        ui,
        SAMPLE_ROW,
        rows.len(),
        |ui, visible| {
            for at in visible {
                let sample = &library.samples()[rows[at]];
                let response = sample_row(state, ui, cx, library, structure, sample);
                if response.clicked() {
                    clicked = Some(at);
                }
                if (response.drag_started() || response.secondary_clicked())
                    && !state.selection.contains(&sample.id)
                {
                    state.selection = HashSet::from([sample.id]);
                    state.anchor = Some(sample.id);
                }
                if response.drag_started() {
                    response.dnd_set_drag_payload(DraggedSamples(state.selection.clone()));
                }
                response.context_menu(|ui| {
                    sample_menu(ui, structure, &state.selection, edits, cx.actions)
                });
            }
        },
    );
    if let Some(at) = clicked {
        let modifiers = ui.input(|input| input.modifiers);
        let ids: Vec<i64> = rows.iter().map(|&index| library.samples()[index].id).collect();
        state.select(&ids, at, modifiers);
        if modifiers.is_none() && cx.settings.audio.play_on_select {
            cx.audio.play(library, ids[at], 0.0);
        }
    }
    state.rows = Some(cached);
}

impl State {
    fn place_key(&self) -> i64 {
        match self.place {
            Place::Kit => 0,
            Place::Outside => -1,
            Place::Folder(id) => id,
        }
    }

    fn select(&mut self, ids: &[i64], at: usize, modifiers: Modifiers) {
        let anchor = self.anchor.and_then(|anchor| ids.iter().position(|&id| id == anchor));
        if let (true, Some(anchor)) = (modifiers.shift, anchor) {
            if !modifiers.command {
                self.selection.clear();
            }
            self.selection.extend(&ids[anchor.min(at)..=anchor.max(at)]);
            return;
        }
        if !modifiers.command {
            self.selection = HashSet::from([ids[at]]);
        } else if !self.selection.remove(&ids[at]) {
            self.selection.insert(ids[at]);
        }
        self.anchor = Some(ids[at]);
    }
}

fn sample_menu(
    ui: &mut Ui,
    structure: &Structure,
    selection: &HashSet<i64>,
    edits: &mut Vec<Edit>,
    actions: &mut Vec<Action>,
) {
    if ui.add(Button::new("Copy").shortcut_text("Ctrl+C")).clicked() {
        actions.push(Action::Copy(selection.clone()));
        ui.close();
    }
    if let Some(folder) = folder_menu(ui, structure, |_| false) {
        edits.push(place(selection.clone(), Some(folder)));
    }
    ui.separator();
    if selection.iter().any(|id| structure.placed().contains_key(id))
        && ui.button("Put back with its category").clicked()
    {
        let samples = selection.clone();
        edits.push(Box::new(move |kit| {
            kit.release(&samples);
            Ok(())
        }));
        ui.close();
    }
    if ui.button("Leave out of the kit").clicked() {
        edits.push(place(selection.clone(), None));
        ui.close();
    }
}

fn sample_row(
    state: &State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    sample: &crate::database::models::Sample,
) -> Response {
    let palette = cx.palette;
    let size = vec2(ui.available_width(), SAMPLE_ROW);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let selected = state.selection.contains(&sample.id);
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, selected, sample.info.name.as_str())
    });
    glass::row(ui.painter(), palette, rect, &response, selected);
    let note = match state.place {
        // Here the question is where it goes.
        Place::Kit => structure
            .folder_of(sample)
            .map_or_else(|| "Not in the kit".to_owned(), |id| structure.path(id).join(" / ")),
        // Here it is why it is here.
        _ if structure.placed().contains_key(&sample.id) => "Placed by hand".to_owned(),
        _ => library.category(sample.category).map_or_else(String::new, |c| c.name.clone()),
    };
    let missing = library.is_missing(sample.id);
    let inner = rect.shrink2(vec2(8.0, 0.0));
    let layout = Layout::right_to_left(Align::Center);
    ui.scope_builder(UiBuilder::new().max_rect(inner).layout(layout), |ui| {
        if inner.width() > 380.0 {
            ui.allocate_ui(vec2(90.0, rect.height()), |ui| {
                if !missing {
                    player::thumbnail(ui, palette, cx.audio, library, sample);
                }
            });
        }
        ui.allocate_ui_with_layout(
            vec2((inner.width() * 0.34).min(200.0), rect.height()),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_min_width(ui.available_width());
                let note = RichText::new(note).small().color(palette.muted);
                ui.add(Label::new(note).selectable(false).truncate());
            },
        );
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let color = if missing { palette.warning } else { palette.text };
            let name = RichText::new(&sample.info.name).color(color);
            ui.add(Label::new(name).selectable(false).truncate());
        });
    });
    response
}

/// Says what is being dragged, next to the pointer.
fn dragging(ui: &Ui, palette: Palette, library: &Library, structure: &Structure) {
    let ctx = ui.ctx();
    let text = if let Some(dragged) = egui::DragAndDrop::payload::<DraggedFolders>(ctx) {
        match dragged.0.iter().next() {
            Some(&only) if dragged.0.len() == 1 => {
                structure.folder(only).map(|folder| folder.name.clone())
            }
            _ => Some(format::count(dragged.0.len(), "folder", "folders")),
        }
    } else if let Some(dragged) = egui::DragAndDrop::payload::<DraggedCategory>(ctx) {
        library.category(dragged.0).map(|category| category.name.clone())
    } else {
        egui::DragAndDrop::payload::<DraggedSamples>(ctx)
            .map(|dragged| format::count(dragged.0.len(), "sample", "samples"))
    };
    if let Some(text) = text {
        drag_label(ui, palette, text);
    }
}

fn prompts(state: &mut State, ui: &Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let Some(mut prompt) = state.prompt.take() else { return };
    let palette = cx.palette;
    // Nothing would be lost, so there is nothing to ask.
    let blank = library.structure().is_none_or(|kit| kit.folders().is_empty());
    let mut confirmed = blank && matches!(prompt, Prompt::UseTemplate(_) | Prompt::UseCategories);
    let mut cancelled = false;
    if !confirmed {
        let modal = dialog("folder_prompt", palette).show(ui.ctx(), |ui| {
            ui.set_width(360.0);
            let confirm = match &mut prompt {
                Prompt::New { parent, field } => {
                    section_title(ui, palette, "New folder");
                    if let Some(parent) = *parent
                        && let Some(structure) = library.structure()
                    {
                        let inside = format!("Inside {}", structure.path(parent).join(" / "));
                        ui.add(Label::new(RichText::new(inside).color(palette.muted)).truncate());
                    }
                    confirmed = field.show_as(ui, palette, "Folder name");
                    "Create"
                }
                Prompt::Rename { folder, field } => {
                    let title = if folder.is_some() { "Rename folder" } else { "Rename kit" };
                    section_title(ui, palette, title);
                    confirmed = field.show_as(ui, palette, "Folder name");
                    "Rename"
                }
                Prompt::Delete(ids) if ids.len() > 1 => {
                    let count = format::count(ids.len(), "folder", "folders");
                    section_title(ui, palette, &format!("Delete {count}?"));
                    ui.label(
                        "This takes them and the folders inside them out of the kit. No audio file is deleted, and you can undo it.",
                    );
                    "Delete folders"
                }
                Prompt::Delete(ids) => {
                    let id = ids.iter().next().copied().unwrap_or_default();
                    let name = library.structure().and_then(|kit| kit.folder(id));
                    let name = name.map_or("", |folder| folder.name.as_str());
                    section_title(ui, palette, &format!("Delete “{name}”?"));
                    ui.label(
                        "This takes it and the folders inside it out of the kit. No audio file is deleted, and you can undo it.",
                    );
                    "Delete folder"
                }
                Prompt::UseTemplate(name) => {
                    section_title(ui, palette, &format!("Use “{name}”?"));
                    ui.label("It replaces the folders you have now. You can undo it.");
                    "Use template"
                }
                Prompt::UseCategories => {
                    section_title(ui, palette, "One folder for each category?");
                    ui.label("This replaces the folders you have now. You can undo it.");
                    "Replace folders"
                }
                Prompt::SaveTemplate(field) => {
                    section_title(ui, palette, "Save folder template");
                    ui.label(
                        RichText::new("Keeps the folders and their categories, without samples.")
                            .color(palette.muted),
                    );
                    confirmed = field.show(ui, palette);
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
    }
    if !confirmed {
        state.prompt = Some(prompt);
        return;
    }
    let result = match &mut prompt {
        Prompt::New { parent, field } => {
            let (parent, name) = (*parent, field.text.clone());
            state.change(library, cx, |kit| kit.add(parent, &name)).map(|added| {
                if let Some(id) = added {
                    state.collapsed.retain(|folder| Some(*folder) != parent);
                    state.go_to(Place::Folder(id));
                }
            })
        }
        Prompt::Rename { folder, field } => {
            let (folder, name) = (*folder, field.text.clone());
            let rename = |kit: &mut Structure| match folder {
                Some(id) => kit.rename(id, &name),
                None => kit.rename_kit(&name),
            };
            state.change(library, cx, rename).map(drop)
        }
        Prompt::Delete(ids) => {
            let ids = std::mem::take(ids);
            // Shows where they were, if that is one place.
            let parents: HashSet<Option<i64>> = library
                .structure()
                .into_iter()
                .flat_map(|kit| kit.outermost(&ids).into_iter().map(|id| kit.folder(id)?.parent))
                .collect();
            let parent = parents.iter().next().copied().flatten().filter(|_| parents.len() == 1);
            state.go_to(parent.map_or(Place::Kit, Place::Folder));
            let remove = |kit: &mut Structure| {
                kit.remove_folders(&ids);
                Ok(())
            };
            state.change(library, cx, remove).map(drop)
        }
        Prompt::UseTemplate(name) => match cx.folder_templates.load_or_built_in(name) {
            Ok(template) => use_template(state, cx, library, &template),
            Err(error) => {
                cx.actions.push(Action::Report(explain(&error)));
                return;
            }
        },
        Prompt::UseCategories => {
            let categories = library.categories().to_vec();
            begin(library, cx);
            let replace = |kit: &mut Structure| {
                *kit = kit.with_categories(&categories)?;
                Ok(())
            };
            state.change(library, cx, replace).map(drop)
        }
        Prompt::SaveTemplate(field) => {
            let Some(structure) = library.structure() else { return };
            let template = structure.to_template(library.categories());
            match cx.folder_templates.create(&field.text, &template) {
                Ok(name) => {
                    state.templates.forget();
                    cx.actions.push(Action::Report(format!("Saved the folder template “{name}”.")));
                }
                Err(error) => {
                    field.fail(&error);
                    state.prompt = Some(prompt);
                }
            }
            return;
        }
    };
    if let Err(error) = result {
        match &mut prompt {
            Prompt::New { field, .. } | Prompt::Rename { field, .. } => {
                field.fail(&error);
                state.prompt = Some(prompt);
            }
            _ => cx.actions.push(Action::Report(explain(&error))),
        }
    }
}

/// Makes sure that there is a structure to change.
fn begin(library: &mut Library, cx: &mut PageContext<'_>) {
    if library.structure().is_none() {
        let empty = Structure::new(library.name().to_owned());
        store(library, cx, empty);
    }
}

fn use_template(
    state: &mut State,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    template: &FolderTemplate,
) -> Result<(), FolderError> {
    begin(library, cx);
    let categories = library.categories().to_vec();
    state.change(library, cx, |kit| {
        *kit = kit.with_template(template, &categories)?;
        Ok(())
    })?;
    state.collapsed.clear();
    state.go_to(Place::Kit);
    // Otherwise samples would be missing from the kit without a word.
    let outside: Vec<&str> = library
        .structure()
        .map(|kit| {
            library
                .categories()
                .iter()
                .filter(|category| !kit.categories().contains_key(&category.id))
                .filter(|c| library.samples().iter().any(|sample| sample.category == c.id))
                .map(|category| category.name.as_str())
                .collect()
        })
        .unwrap_or_default();
    if !outside.is_empty() {
        cx.actions.push(Action::Report(format!(
            "The template has no folder for {}. Those samples are under “Not in the kit”.",
            outside.join(", ")
        )));
    }
    Ok(())
}
