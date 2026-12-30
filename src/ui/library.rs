//! The sample library: categories, a searchable table, and details.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use eframe::egui::{
    self, Align, Align2, Button, ComboBox, DragAndDrop, Event, FontId, Frame, Grid, Id, Key, Label,
    Layout, Margin, Modifiers, Panel, Rect, Response, RichText, Role, ScrollArea, Sense, Stroke,
    StrokeKind, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use egui_extras::{Column, TableBuilder};

use super::{
    Action, PageContext, duplicates, glass,
    player::{self, Audio, Glyph},
    shortcuts,
    theme::{self, Palette},
    widgets::{
        choice, combo, dialog, drag_label, empty_state, import_menu, page_row, primary_button,
        project_menu, section_title,
    },
};
use crate::{
    config::Command,
    core::{
        library::{Library, LibraryError},
        query::{Query, SortBy},
        rename_plan::{self, DiskNames, Plan, Scope, Status},
        same_name::{self, Numbering},
    },
    database::models::{AudioFormat, Location, Sample},
    utils::{filesystem, format},
};

/// What is being dragged from the table.
struct DraggedSamples(HashSet<i64>);

#[derive(Default)]
pub struct State {
    /// The project this state belongs to.
    project: PathBuf,
    query: Query,
    /// Result of `query`, and what it was computed from.
    view: Vec<usize>,
    computed: Option<(u64, Query)>,
    counts: HashMap<i64, usize>,
    /// Samples whose name repeats a numbered one.
    repeats: HashSet<i64>,
    selection: HashSet<i64>,
    /// Where a Shift+click range starts.
    anchor: Option<i64>,
    prompt: Option<Prompt>,
    /// The window with samples that sound the same.
    duplicates: Option<duplicates::Window>,
    /// How samples were numbered the last time.
    numbering: Numbering,
    /// A row to bring into view.
    scroll_to: Option<usize>,
}

impl State {
    /// Brings the visible rows up to date with the project.
    pub fn prepare(&mut self, library: &Library) {
        if self.project != library.folder() {
            *self = Self { project: library.folder().to_path_buf(), ..Self::default() };
        }
        refresh(self, library);
    }

    /// Positions of the visible samples in [`Library::samples`].
    pub fn view(&self) -> &[usize] {
        &self.view
    }

    /// Row of the sample that playback commands are about.
    pub fn focused(&self, library: &Library) -> Option<usize> {
        let id_at = |&row: &usize| library.samples()[self.view[row]].id;
        let selected = |row: &usize| self.selection.contains(&id_at(row));
        let rows = 0..self.view.len();
        let anchor = rows.clone().find(|row| Some(id_at(row)) == self.anchor && selected(row));
        anchor.or_else(|| rows.clone().find(selected))
    }

    /// Selects one row and plays it, if the user likes that.
    pub fn go_to(&mut self, row: usize, library: &Library, audio: &mut Audio, play: bool) {
        select(self, library, row, Modifiers::NONE);
        self.scroll_to = Some(row);
        if play {
            audio.play(library, library.samples()[self.view[row]].id, 0.0);
        }
    }

    pub fn take_scroll(&mut self) -> Option<usize> {
        self.scroll_to.take()
    }

    /// Playback shortcuts, which the library and the audio page share.
    pub fn playback_keys(&mut self, ui: &Ui, library: &Library, audio: &mut Audio, auto: bool) {
        let ctx = ui.ctx();
        // A focused control uses the same keys.
        let taken = ctx.memory(|m| m.focused().is_some() || m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ctx);
        if taken || self.view.is_empty() {
            return;
        }
        let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
        let focused = self.focused(library);
        let last = self.view.len() - 1;
        if shortcuts::pressed(ctx, Command::Stop) {
            audio.player.stop();
        } else if shortcuts::pressed(ctx, Command::PlayPause) {
            let row = focused.unwrap_or(0);
            if focused.is_none() {
                self.go_to(row, library, audio, false);
            }
            audio.toggle(library, library.samples()[self.view[row]].id);
        }
        let target = if pressed(Modifiers::NONE, Key::ArrowDown) {
            focused.map_or(0, |row| (row + 1).min(last))
        } else if pressed(Modifiers::NONE, Key::ArrowUp) {
            focused.map_or(last, |row| row.saturating_sub(1))
        } else if pressed(Modifiers::NONE, Key::Home) {
            0
        } else if pressed(Modifiers::NONE, Key::End) {
            last
        } else {
            return;
        };
        if focused != Some(target) {
            self.go_to(target, library, audio, auto);
        }
    }
}

enum Prompt {
    /// Naming a new category (`None`) or an existing one.
    Name {
        category: Option<i64>,
        /// Samples to file under the new category.
        then_move: HashSet<i64>,
        text: String,
        error: Option<String>,
        opened: bool,
    },
    /// A new filename for one sample.
    RenameSample {
        sample: i64,
        text: String,
        error: Option<String>,
        opened: bool,
    },
    /// One name for many samples, with a number each.
    RenameAll(Box<RenameAll>),
    DeleteCategory(i64),
    RemoveSamples(HashSet<i64>),
}

struct RenameAll {
    scope: Scope,
    /// Only gives repeated names the next numbers. Nothing is typed then.
    repeats: bool,
    text: String,
    numbering: Numbering,
    disk: DiskNames,
    plan: Result<Plan, String>,
    /// What `plan` was made from.
    made_from: Option<(u64, String, Numbering)>,
    opened: bool,
}

impl RenameAll {
    fn refresh(&mut self, library: &Library) {
        let current = (library.revision(), self.text.clone(), self.numbering);
        if self.made_from.as_ref() != Some(&current) {
            self.plan = if self.repeats {
                same_name::plan_repeats(library, &self.scope, &self.disk)
            } else {
                same_name::plan(library, &self.scope, &self.text, self.numbering, &self.disk)
            };
            self.made_from = Some(current);
        }
    }
}

impl Prompt {
    fn name(category: Option<i64>, text: &str, then_move: HashSet<i64>) -> Self {
        Self::Name { category, then_move, text: text.to_owned(), error: None, opened: false }
    }

    fn rename(sample: &Sample) -> Self {
        let text = sample.info.name.clone();
        Self::RenameSample { sample: sample.id, text, error: None, opened: false }
    }

    /// Starts from the name of the category, when all samples are in one.
    fn rename_all(library: &Library, scope: Scope) -> Self {
        let mut samples = library.samples().iter().filter(|sample| scope.includes(sample));
        let first = samples.next().map(|sample| sample.category);
        let shared = first.filter(|first| samples.all(|sample| sample.category == *first));
        let text = shared.and_then(|id| library.category(id)).map(|c| c.name.clone());
        // Only folders of the project itself, and once, so not worth a thread.
        let disk = DiskNames::read(&rename_plan::folders(library, &scope, false));
        Self::RenameAll(Box::new(RenameAll {
            scope,
            repeats: false,
            text: text.unwrap_or_default(),
            numbering: Numbering::default(),
            disk,
            plan: Ok(Plan::default()),
            made_from: None,
            opened: false,
        }))
    }

    fn number_repeats(library: &Library, samples: HashSet<i64>) -> Self {
        let mut prompt = Self::rename_all(library, Scope::Samples(samples));
        if let Self::RenameAll(form) = &mut prompt {
            form.repeats = true;
        }
        prompt
    }
}

/// A change asked for while drawing, made once nothing borrows the library.
enum Edit {
    Move(HashSet<i64>, i64),
    Suggest(HashSet<i64>),
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let Some(library) = cx.library.take() else {
        header(ui, cx, None);
        empty_state(
            ui,
            cx.palette,
            "No project is open",
            "A project holds your samples and how you've organized them.",
            |ui| {
                if primary_button(ui, cx.palette, "New project…").clicked() {
                    cx.actions.push(Action::NewProject);
                }
                if ui.button("Edit a drumkit…").on_hover_text(super::widgets::EDIT_KIT).clicked()
                {
                    cx.actions.push(Action::ChooseKit);
                }
                if ui.button("Open project…").clicked() {
                    cx.actions.push(Action::ChooseProject);
                }
            },
        );
        return;
    };
    state.prepare(library);
    header(ui, cx, Some(library));

    if library.samples().is_empty() {
        empty_state(
            ui,
            cx.palette,
            "No samples yet",
            "Drop files, folders or ZIP kits here, paste them with Ctrl+V, or choose them.",
            |ui| import_menu(ui, cx),
        );
    } else {
        let mut edits = Vec::new();
        shortcuts(state, ui, library, cx.actions);
        if let Some(category) = state.query.category
            && let Some(samples) = cx.pasted.take()
        {
            edits.push(Edit::Move(samples, category));
        }
        if state.prompt.is_none() {
            state.playback_keys(ui, library, cx.audio, cx.settings.audio.play_on_select);
        }
        let wide = ui.available_width() > 720.0;
        let margin = glass::SHEET;
        let side = Frame::new().inner_margin(margin);
        Panel::left("categories")
            .default_size(180.0)
            .size_range(150.0..=300.0)
            .show_separator_line(false)
            .frame(side)
            .show(ui, |ui| {
                glass::behind(ui, cx.palette, margin);
                categories(state, ui, cx.palette, library, cx.busy, &mut edits, cx.actions);
            });
        if wide {
            Panel::right("details")
                .default_size(240.0)
                .size_range(200.0..=360.0)
                .show_separator_line(false)
                .frame(side)
                .show(ui, |ui| {
                    glass::behind(ui, cx.palette, margin);
                    ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| details(state, ui, cx, library, &mut edits));
                });
        }
        let gap = Margin { left: 12, right: if wide { 12 } else { 0 }, ..Margin::ZERO };
        glass::main_sheet(ui, cx.palette, gap, |ui| {
            filters(state, ui, cx.palette, library, cx.busy);
            table(state, ui, cx, library, &mut edits);
        });
        if let Some(dragged) = DragAndDrop::payload::<DraggedSamples>(ui.ctx()) {
            let text = format::count(dragged.0.len(), "sample", "samples");
            drag_label(ui, cx.palette, text);
        }
        for edit in edits {
            let result = match edit {
                Edit::Move(ids, category) => library.move_samples(&ids, category),
                Edit::Suggest(ids) => library.suggest_categories(&ids).map(|matched| {
                    if matched < ids.len() {
                        cx.actions.push(Action::Report(format!(
                            "{} had a name RUMBLE could match to a category. The rest stayed where they were.",
                            format::count(matched, "sample", "samples"),
                        )));
                    }
                }),
            };
            if let Err(error) = result {
                failed(cx, "The change was not saved", &error);
            }
        }
    }
    prompts(state, ui, cx, library);
    if let Some(mut window) = state.duplicates.take()
        && window.show(ui.ctx(), cx, library)
    {
        state.duplicates = Some(window);
    }
}

fn failed(cx: &mut PageContext<'_>, what: &str, error: &LibraryError) {
    tracing::error!(%error, what);
    cx.actions.push(Action::Report(format!("{what}: {error}.")));
}

fn header(ui: &mut Ui, cx: &mut PageContext<'_>, library: Option<&Library>) {
    page_row(ui, |ui| {
        ui.heading("Library");
        if let Some(library) = library {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                import_menu(ui, cx);
                project_menu(ui, cx, library);
                let mut summary = format!(
                    "{} · {}",
                    library.name(),
                    format::count(library.samples().len(), "sample", "samples")
                );
                if library.missing_count() > 0 {
                    summary.push_str(&format!(" · {} missing", library.missing_count()));
                }
                ui.add(Label::new(RichText::new(summary).color(cx.palette.muted)).truncate());
            });
        }
    });
}

/// Recomputes the visible rows and category counts, but only after a change.
fn refresh(state: &mut State, library: &Library) {
    if state.query.category.is_some_and(|id| library.category(id).is_none()) {
        state.query.category = None;
    }
    let current = (library.revision(), state.query.clone());
    if state.computed.as_ref() == Some(&current) {
        return;
    }
    state.view = state.query.run(library);
    state.counts.clear();
    for sample in library.samples() {
        *state.counts.entry(sample.category).or_default() += 1;
    }
    if state.computed.as_ref().is_none_or(|(revision, _)| *revision != library.revision()) {
        state.repeats = same_name::repeats(library).into_iter().collect();
    }
    // Something hidden must never be changed by a command on the selection.
    let visible: HashSet<i64> = state.view.iter().map(|&i| library.samples()[i].id).collect();
    state.selection.retain(|id| visible.contains(id));
    state.computed = Some(current);
}

fn shortcuts(state: &mut State, ui: &Ui, library: &Library, actions: &mut Vec<Action>) {
    let ctx = ui.ctx();
    if state.prompt.is_some() || ctx.memory(|memory| memory.top_modal_layer().is_some()) {
        return;
    }
    if shortcuts::pressed(ctx, Command::Search) {
        ctx.memory_mut(|memory| memory.request_focus(search_id()));
    }
    if ctx.text_edit_focused() {
        return;
    }
    if !state.selection.is_empty() && ctx.input(|input| input.events.contains(&Event::Copy)) {
        actions.push(Action::Copy(state.selection.clone()));
    }
    let rename = shortcuts::pressed(ctx, Command::Rename);
    let all = shortcuts::pressed(ctx, Command::SelectAll);
    let remove = shortcuts::pressed(ctx, Command::Remove);
    let none = ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape));
    if rename && let Some(first) = state.selection.iter().next() {
        if state.selection.len() > 1 {
            actions.push(Action::OpenRenamer(Scope::Samples(state.selection.clone())));
        } else if let Some(sample) = library.sample(*first) {
            state.prompt = Some(Prompt::rename(sample));
        }
    }
    if all {
        state.selection = state.view.iter().map(|&i| library.samples()[i].id).collect();
    }
    if none {
        state.selection.clear();
    }
    if remove && !state.selection.is_empty() {
        state.prompt = Some(Prompt::RemoveSamples(state.selection.clone()));
    }
}

fn search_id() -> Id {
    Id::unique("library_search")
}

fn categories(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    busy: bool,
    edits: &mut Vec<Edit>,
    actions: &mut Vec<Action>,
) {
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        let button = Button::new("New category…").min_size(vec2(ui.available_width(), 28.0));
        if ui.add(button).clicked() {
            state.prompt = Some(Prompt::name(None, "", HashSet::new()));
        }
        let button = Button::new("Find duplicates").min_size(vec2(ui.available_width(), 28.0));
        if ui
            .add_enabled(!busy, button)
            .on_hover_text("Listens to all samples and shows the ones that sound the same")
            .on_disabled_hover_text("Wait until the work that is running is done.")
            .clicked()
        {
            state.duplicates = Some(duplicates::Window::open(library, None, ui.ctx()));
        }
        ui.add_space(6.0);
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let all = library.samples().len();
                if category_row(ui, palette, "All samples", all, state.query.category.is_none())
                    .clicked()
                {
                    state.query.category = None;
                }
                ui.add_space(6.0);
                for category in library.categories() {
                    let count = state.counts.get(&category.id).copied().unwrap_or(0);
                    let selected = state.query.category == Some(category.id);
                    let row = category_row(ui, palette, &category.name, count, selected);
                    if row.dnd_hover_payload::<DraggedSamples>().is_some() {
                        let stroke = Stroke::new(1.5, palette.accent);
                        ui.painter().rect_stroke(row.rect, 4.0, stroke, StrokeKind::Inside);
                    }
                    if let Some(dropped) = row.dnd_release_payload::<DraggedSamples>() {
                        edits.push(Edit::Move(dropped.0.clone(), category.id));
                    }
                    if row.clicked() {
                        state.query.category = Some(category.id);
                    }
                    row.context_menu(|ui| {
                        if ui.button("Rename…").clicked() {
                            let name = &category.name;
                            state.prompt =
                                Some(Prompt::name(Some(category.id), name, HashSet::new()));
                            ui.close();
                        }
                        let rename = Button::new("Rename all samples in it…");
                        if ui.add_enabled(count > 0 && !busy, rename).clicked() {
                            let scope = Scope::Category(category.id);
                            state.prompt = Some(Prompt::rename_all(library, scope));
                            ui.close();
                        }
                        if ui.add(Button::new("Paste").shortcut_text("Ctrl+V")).clicked() {
                            state.query.category = Some(category.id);
                            actions.push(Action::Paste);
                            ui.close();
                        }
                        let find = Button::new("Find duplicates in it");
                        if ui.add_enabled(count > 1 && !busy, find).clicked() {
                            let window =
                                duplicates::Window::open(library, Some(category.id), ui.ctx());
                            state.duplicates = Some(window);
                            ui.close();
                        }
                        let keeps = category.id == library.fallback();
                        let delete = ui.add_enabled(!keeps, Button::new("Delete…"));
                        if delete
                            .on_disabled_hover_text("Samples without a category go here.")
                            .clicked()
                        {
                            state.prompt = Some(Prompt::DeleteCategory(category.id));
                            ui.close();
                        }
                    });
                }
            });
        });
    });
}

fn category_row(
    ui: &mut Ui,
    palette: Palette,
    name: &str,
    count: usize,
    selected: bool,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    glass::row(&painter, palette, rect, &response, selected);
    if selected {
        glass::marker(&painter, palette, rect);
    }
    let count_rect = painter.text(
        pos2(rect.right() - 8.0, rect.center().y),
        Align2::RIGHT_CENTER,
        count,
        FontId::proportional(12.0),
        palette.muted,
    );
    let name_area = Rect::from_min_max(rect.min, pos2(count_rect.left() - 6.0, rect.bottom()));
    painter.with_clip_rect(name_area.intersect(painter.clip_rect())).text(
        pos2(rect.left() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        name,
        if selected { theme::strong(14.0) } else { FontId::proportional(14.0) },
        palette.text,
    );
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, selected, format!("{name}, {count}"))
    });
    response
}

/// What "Rename all" is about: the selected samples, or else all that are shown.
fn rename_target(state: &State, library: &Library) -> Option<(Scope, String)> {
    if state.selection.len() > 1 {
        let text = format!("Rename {} selected…", state.selection.len());
        return Some((Scope::Samples(state.selection.clone()), text));
    }
    let category = state.query.category?;
    let shown = state.view.len();
    let all = state.counts.get(&category).copied().unwrap_or(0);
    if shown == 0 {
        None
    } else if shown == all {
        Some((Scope::Category(category), format!("Rename all {shown}…")))
    } else {
        // A search hides some, and hidden samples are never changed.
        let ids = state.view.iter().map(|&i| library.samples()[i].id).collect();
        Some((Scope::Samples(ids), format!("Rename these {shown}…")))
    }
}

fn filters(state: &mut State, ui: &mut Ui, palette: Palette, library: &Library, busy: bool) {
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let shown = state.query.format.map_or("All formats", AudioFormat::label);
            ComboBox::from_id_salt("format")
                .width(110.0)
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut state.query.format, None, "All formats");
                    for format in AudioFormat::ALL {
                        ui.selectable_value(&mut state.query.format, Some(format), format.label());
                    }
                })
                .response
                .on_hover_text("Show one format")
                .widget_info(|| {
                    WidgetInfo::labeled(Role::ComboBox, true, format!("Format: {shown}"))
                });
            let shown = state.view.iter().map(|&i| library.samples()[i].id);
            let repeats: HashSet<i64> = shown.filter(|id| state.repeats.contains(id)).collect();
            if !repeats.is_empty() {
                let text = format::count(repeats.len(), "repeat", "repeats");
                let button = ui.add_enabled(!busy, Button::new(format!("Number {text}…")));
                if button
                    .on_hover_text(
                        "Some names repeat, like “ONE” and “ONE (TWO)”. \
                         Gives them the next numbers after the highest one.",
                    )
                    .on_disabled_hover_text("Wait for the import or rename that is running.")
                    .clicked()
                {
                    state.prompt = Some(Prompt::number_repeats(library, repeats));
                }
            }
            if let Some((scope, text)) = rename_target(state, library) {
                let button = ui.add_enabled(!busy, Button::new(text));
                if button
                    .on_hover_text("Give all of them one name, with a number each")
                    .on_disabled_hover_text("Wait for the import or rename that is running.")
                    .clicked()
                {
                    state.prompt = Some(Prompt::rename_all(library, scope));
                }
            }
            let search = TextEdit::singleline(&mut state.query.text)
                .id(search_id())
                .hint_text("Search names and folders")
                .margin(Margin::symmetric(8, 6))
                .desired_width(ui.available_width());
            ui.add(search).on_hover_text(shortcuts::text(ui.ctx(), Command::Search));
        });
    });
    let found = format::count(state.view.len(), "sample", "samples");
    let text = if state.selection.is_empty() {
        found
    } else {
        format!("{found}, {} selected", state.selection.len())
    };
    ui.label(RichText::new(text).small().color(palette.muted));
}

fn table(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    edits: &mut Vec<Edit>,
) {
    if state.view.is_empty() {
        empty_state(
            ui,
            cx.palette,
            "Nothing matches",
            "No sample in this category fits the search and format.",
            |ui| {
                if ui.button("Clear search and filters").clicked() {
                    let Query { sort, descending, .. } = state.query;
                    state.query = Query { sort, descending, ..Query::default() };
                }
            },
        );
        return;
    }
    let palette = cx.palette;
    let mut clicked = None;
    ui.visuals_mut().selection.bg_fill = palette.raised;
    ui.visuals_mut().selection.stroke.color = palette.text;
    ui.visuals_mut().widgets.hovered.bg_fill = palette.hover;
    // The list of categories is right beside it, so this can go first.
    let roomy = ui.available_width() > 450.0;
    let mut table = TableBuilder::new(ui);
    if let Some(row) = state.scroll_to.take() {
        table = table.scroll_to_row(row, None);
    }
    table = table
        .id_salt(("samples", roomy))
        .striped(false)
        .resizable(true)
        .sense(Sense::click_and_drag())
        .cell_layout(Layout::left_to_right(Align::Center))
        .auto_shrink(false)
        .column(Column::remainder().at_least(120.0).clip(true))
        .column(Column::exact(if roomy { 88.0 } else { 66.0 }));
    if roomy {
        table = table.column(Column::initial(100.0).at_least(60.0).clip(true));
    }
    table
        .column(Column::exact(72.0))
        .column(Column::exact(68.0))
        .header(28.0, |mut row| {
            for (title, sort) in [
                ("Name", Some(SortBy::Name)),
                ("Waveform", None),
                ("Category", Some(SortBy::Category)),
                ("Length", Some(SortBy::Duration)),
                ("Size", Some(SortBy::Size)),
            ] {
                if !roomy && sort == Some(SortBy::Category) {
                    continue;
                }
                row.col(|ui| header_cell(ui, palette, &mut state.query, title, sort));
            }
        })
        .body(|body| {
            body.rows(26.0, state.view.len(), |mut row| {
                let position = row.index();
                let sample = &library.samples()[state.view[position]];
                row.set_selected(state.selection.contains(&sample.id));
                let missing = library.is_missing(sample.id);
                let cell = |ui: &mut Ui, text: String, color| {
                    let text = RichText::new(text).color(color);
                    ui.add(Label::new(text).selectable(false).truncate());
                };
                row.col(|ui| {
                    ui.add_space(6.0);
                    let color = if missing { palette.warning } else { palette.text };
                    cell(ui, sample.info.name.clone(), color);
                });
                row.col(|ui| {
                    if !missing {
                        player::thumbnail(ui, palette, cx.audio, library, sample);
                    }
                });
                if roomy {
                    row.col(|ui| {
                        let name = library.category(sample.category).map(|c| c.name.clone());
                        cell(ui, name.unwrap_or_default(), palette.muted);
                    });
                }
                row.col(|ui| cell(ui, format::duration(sample.info.duration_ms), palette.muted));
                row.col(|ui| cell(ui, format::size(sample.info.size), palette.muted));

                let mut response = row.response();
                if missing {
                    response =
                        response.on_hover_text("This file is not where it was imported from.");
                }
                if response.clicked() {
                    clicked = Some(position);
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
                    sample_menu(
                        &mut state.prompt,
                        &state.selection,
                        ui,
                        cx,
                        library,
                        sample,
                        edits,
                    );
                });
            });
        });
    if let Some(position) = clicked {
        let modifiers = ui.input(|input| input.modifiers);
        select(state, library, position, modifiers);
        // Not while a selection is being put together.
        if modifiers.is_none() && cx.settings.audio.play_on_select {
            cx.audio.play(library, library.samples()[state.view[position]].id, 0.0);
        }
    }
}

fn header_cell(
    ui: &mut Ui,
    palette: Palette,
    query: &mut Query,
    title: &str,
    sort: Option<SortBy>,
) {
    let text = RichText::new(title).small().color(palette.muted);
    let Some(sort) = sort else {
        ui.add(Label::new(text).selectable(false));
        return;
    };
    let active = query.sort == sort;
    let text = if active { text.color(palette.text) } else { text };
    let response = ui.add(Button::new(text).frame(false));
    if active {
        // Drawn, because not every font has arrow characters.
        let tip = if query.descending { 2.5 } else { -2.5 };
        let center = response.rect.right_center() + vec2(5.0, 0.0);
        let points =
            vec![center + vec2(-3.5, -tip), center + vec2(3.5, -tip), center + vec2(0.0, tip)];
        ui.painter().add(egui::Shape::convex_polygon(points, palette.accent, Stroke::NONE));
    }
    if response.on_hover_text(format!("Sort by {}", title.to_lowercase())).clicked() {
        query.descending = active && !query.descending;
        query.sort = sort;
    }
}

fn select(state: &mut State, library: &Library, position: usize, modifiers: Modifiers) {
    let id_at = |position: usize| library.samples()[state.view[position]].id;
    let id = id_at(position);
    let anchor =
        state.anchor.and_then(|anchor| (0..state.view.len()).find(|&p| id_at(p) == anchor));
    if let (true, Some(anchor)) = (modifiers.shift, anchor) {
        let range = anchor.min(position)..=anchor.max(position);
        let range: Vec<i64> = range.map(id_at).collect();
        if !modifiers.command {
            state.selection.clear();
        }
        state.selection.extend(range);
        return;
    }
    if modifiers.command {
        if !state.selection.remove(&id) {
            state.selection.insert(id);
        }
    } else {
        state.selection = HashSet::from([id]);
    }
    state.anchor = Some(id);
}

fn sample_menu(
    prompt: &mut Option<Prompt>,
    selection: &HashSet<i64>,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    sample: &Sample,
    edits: &mut Vec<Edit>,
) {
    if selection.len() == 1 && ui.button("Play").clicked() {
        cx.audio.play(library, sample.id, 0.0);
        ui.close();
    }
    if ui.add(Button::new("Copy").shortcut_text("Ctrl+C")).clicked() {
        cx.actions.push(Action::Copy(selection.clone()));
        ui.close();
    }
    ui.menu_button("Move to", |ui| {
        for category in library.categories() {
            if ui.button(&category.name).clicked() {
                edits.push(Edit::Move(selection.clone(), category.id));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("New category…").clicked() {
            *prompt = Some(Prompt::name(None, "", selection.clone()));
            ui.close();
        }
    });
    if selection.len() == 1 && ui.button("Rename…").clicked() {
        *prompt = Some(Prompt::rename(sample));
        ui.close();
    }
    if selection.len() > 1 && ui.add_enabled(!cx.busy, Button::new("Rename to one name…")).clicked()
    {
        let scope = Scope::Samples(selection.clone());
        *prompt = Some(Prompt::rename_all(library, scope));
        ui.close();
    }
    if ui.button("Rename with rules").clicked() {
        cx.actions.push(Action::OpenRenamer(Scope::Samples(selection.clone())));
        ui.close();
    }
    if ui.button("Suggest category from name").clicked() {
        edits.push(Edit::Suggest(selection.clone()));
        ui.close();
    }
    if ui.button("Show in folder").clicked() {
        reveal(cx, library, sample);
        ui.close();
    }
    ui.separator();
    if ui.button("Remove from project…").clicked() {
        *prompt = Some(Prompt::RemoveSamples(selection.clone()));
        ui.close();
    }
}

fn reveal(cx: &mut PageContext<'_>, library: &Library, sample: &Sample) {
    let path = library.path_of(sample);
    if !path.exists() {
        cx.actions.push(Action::Report(format!("{} is not there any more.", path.display())));
    } else if let Err(error) = filesystem::reveal(&path) {
        tracing::error!(%error, path = %path.display(), "could not show file");
        cx.actions.push(Action::Report(format!("The folder could not be opened: {error}")));
    }
}

fn details(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    let selected =
        || library.samples().iter().filter(|sample| state.selection.contains(&sample.id));
    let Some(first) = selected().next() else {
        section_title(ui, palette, "Details");
        ui.label(
            RichText::new("Select a sample to see where it is and change its category.")
                .color(palette.muted),
        );
        return;
    };
    let single = state.selection.len() == 1;
    if single {
        ui.add(Label::new(RichText::new(&first.info.name).font(theme::strong(15.0))).wrap());
    } else {
        let count = format::count(state.selection.len(), "sample", "samples");
        section_title(ui, palette, &format!("{count} selected"));
        let size = selected().map(|sample| sample.info.size).sum();
        ui.label(RichText::new(format::size(size)).color(palette.muted));
    }
    ui.add_space(6.0);
    if single && !library.is_missing(first.id) {
        player::waveform(ui, palette, cx.audio, library, first, 64.0, (0.0, 1.0));
        ui.horizontal(|ui| {
            let playing = cx.audio.is_playing(first.id);
            let (glyph, name) =
                if playing { (Glyph::Pause, "Pause") } else { (Glyph::Play, "Play") };
            if player::button(
                ui,
                palette,
                glyph,
                name,
                &shortcuts::text(ui.ctx(), Command::PlayPause),
            )
            .clicked()
            {
                cx.audio.toggle(library, first.id);
            }
            if player::button(
                ui,
                palette,
                Glyph::Stop,
                "Stop",
                &shortcuts::text(ui.ctx(), Command::Stop),
            )
            .clicked()
            {
                cx.audio.player.stop();
            }
            player::clock(ui, palette, cx.audio, first);
        });
        ui.add_space(6.0);
    }

    ui.label(RichText::new("Category").small().color(palette.muted));
    let shared = selected().all(|sample| sample.category == first.category);
    let shown = shared.then(|| library.category(first.category)).flatten();
    let shown = shown.map_or("Several", |category| category.name.as_str());
    ComboBox::from_id_salt("category")
        .width(ui.available_width())
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for category in library.categories() {
                let current = shared && category.id == first.category;
                if ui.selectable_label(current, &category.name).clicked() {
                    edits.push(Edit::Move(state.selection.clone(), category.id));
                }
            }
        })
        .response
        .widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("Category: {shown}")));
    let suggested = selected().filter(|sample| sample.suggested).count();
    if suggested > 0 {
        let text = if single {
            "Suggested from the name. Pick another if it's wrong.".to_owned()
        } else {
            format!("{suggested} of these were suggested from their names.")
        };
        ui.label(RichText::new(text).small().color(palette.muted));
    }

    if single {
        ui.add_space(6.0);
        Grid::new("facts").num_columns(2).min_row_height(18.0).spacing([12.0, 4.0]).show(
            ui,
            |ui| {
                for (label, value) in [
                    ("Format", first.info.format.label().to_owned()),
                    ("Length", format::duration(first.info.duration_ms)),
                    ("Size", format::size(first.info.size)),
                ] {
                    ui.label(RichText::new(label).color(palette.muted));
                    ui.label(value);
                    ui.end_row();
                }
            },
        );
        if first.original_name != first.info.name {
            ui.label(RichText::new("Original filename").small().color(palette.muted));
            ui.add(Label::new(&first.original_name).wrap());
        }
        if !first.info.folder.is_empty() {
            ui.label(RichText::new("Original folder").small().color(palette.muted));
            ui.add(Label::new(&first.info.folder).wrap());
        }
        let (label, path) = match &first.info.location {
            Location::Reference(path) => ("Original file, not copied", path.display().to_string()),
            Location::Managed(_) => ("Copied into the project from", first.info.origin.clone()),
        };
        ui.label(RichText::new(label).small().color(palette.muted));
        ui.add(Label::new(RichText::new(path).small()).wrap());
        if library.is_missing(first.id) {
            ui.colored_label(palette.warning, "This file is missing. It was moved or deleted.");
        }
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        if single && ui.button("Rename…").clicked() {
            state.prompt = Some(Prompt::rename(first));
        }
        if ui.button("Rename with rules").clicked() {
            cx.actions.push(Action::OpenRenamer(Scope::Samples(state.selection.clone())));
        }
    });
    if single && ui.button("Show in folder").clicked() {
        reveal(cx, library, first);
    }
    if ui.button("Remove from project…").clicked() {
        state.prompt = Some(Prompt::RemoveSamples(state.selection.clone()));
    }
}

fn prompts(state: &mut State, ui: &Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let Some(mut prompt) = state.prompt.take() else { return };
    let palette = cx.palette;
    let mut confirmed = false;
    let mut cancelled = false;
    let mut possible = true;
    let modal = dialog("library_prompt", palette).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        let confirm = match &mut prompt {
            Prompt::Name { category, text, error, opened, .. } => {
                let title = if category.is_some() { "Rename category" } else { "New category" };
                section_title(ui, palette, title);
                let edit = TextEdit::singleline(text)
                    .hint_text("Category name")
                    .margin(Margin::symmetric(8, 6))
                    .desired_width(f32::INFINITY);
                let edit = ui.add(edit);
                if !*opened {
                    edit.request_focus();
                    *opened = true;
                }
                if edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                    confirmed = true;
                }
                if let Some(error) = error {
                    ui.colored_label(palette.warning, error.as_str());
                }
                if category.is_some() { "Rename" } else { "Create" }
            }
            Prompt::RenameSample { sample, text, error, opened } => {
                section_title(ui, palette, "Rename sample");
                let edit = TextEdit::singleline(text)
                    .hint_text("Filename")
                    .margin(Margin::symmetric(8, 6))
                    .desired_width(f32::INFINITY);
                let edit = ui.add(edit);
                if !*opened {
                    edit.request_focus();
                    *opened = true;
                }
                if edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                    confirmed = true;
                }
                if let Some(error) = error {
                    ui.colored_label(palette.warning, error.as_str());
                }
                let reference = library
                    .sample(*sample)
                    .is_some_and(|s| matches!(s.info.location, Location::Reference(_)));
                if reference {
                    ui.label(
                        RichText::new("Your original file keeps its name.").color(palette.muted),
                    );
                }
                "Rename"
            }
            Prompt::RenameAll(form) => {
                if !form.opened && !form.repeats {
                    form.numbering = state.numbering;
                }
                form.refresh(library);
                rename_all_form(form, ui, palette, library, &mut confirmed);
                possible = !cx.busy
                    && form.plan.as_ref().is_ok_and(|p| p.rows.iter().any(|r| r.change.is_some()));
                if form.repeats { "Rename" } else { "Rename all" }
            }
            Prompt::DeleteCategory(id) => {
                let name = library.category(*id).map_or("", |category| &category.name);
                let other = library.category(library.fallback()).map_or("", |c| &c.name);
                section_title(ui, palette, &format!("Delete “{name}”?"));
                let count = state.counts.get(id).copied().unwrap_or(0);
                let what = format::count(count, "sample", "samples");
                ui.label(if count == 0 {
                    "The category is empty.".to_owned()
                } else {
                    format!("{what} in it will move to “{other}”. No files are deleted.")
                });
                "Delete category"
            }
            Prompt::RemoveSamples(ids) => {
                let what = format::count(ids.len(), "sample", "samples");
                section_title(ui, palette, &format!("Remove {what} from this project?"));
                ui.label("The audio files stay on your disk. Category choices for them are lost.");
                "Remove"
            }
        };
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let button = ui.add_enabled_ui(possible, |ui| primary_button(ui, palette, confirm));
            confirmed = possible && (confirmed || button.inner.clicked());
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
    if let Prompt::RenameSample { sample, text, error, opened } = &mut prompt {
        match rename_plan::one(library, *sample, text.trim()) {
            Ok(change) => cx.actions.extend(change.map(|change| Action::Rename(vec![change]))),
            Err(problem) => {
                *error = Some(problem);
                *opened = false;
                state.prompt = Some(prompt);
            }
        }
        return;
    }
    if let Prompt::RenameAll(form) = &prompt {
        if !form.repeats {
            state.numbering = form.numbering;
        }
        if let Ok(plan) = &form.plan {
            cx.actions.push(Action::Rename(plan.changes()));
        }
        return;
    }
    let result = match &mut prompt {
        Prompt::RenameSample { .. } | Prompt::RenameAll(_) => Ok(()),
        Prompt::Name { category: Some(id), text, .. } => library.rename_category(*id, text),
        Prompt::Name { category: None, then_move, text, .. } => {
            library.add_category(text).and_then(|id| {
                if then_move.is_empty() { Ok(()) } else { library.move_samples(then_move, id) }
            })
        }
        Prompt::DeleteCategory(id) => library.delete_category(*id),
        Prompt::RemoveSamples(ids) => library.remove_samples(ids),
    };
    if let Err(problem) = result {
        if let Prompt::Name { error, opened, .. } = &mut prompt {
            *error = Some(format!("{}.", capitalized(&problem.to_string())));
            *opened = false;
            state.prompt = Some(prompt);
        } else {
            failed(cx, "The change was not saved", &problem);
        }
    }
}

fn rename_all_form(
    form: &mut RenameAll,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    confirmed: &mut bool,
) {
    let samples = || library.samples().iter().filter(|sample| form.scope.includes(sample));
    let total = samples().count();
    let what = format::count(total, "sample", "samples");
    let title = match &form.scope {
        Scope::Category(id) => {
            let name = library.category(*id).map_or("", |category| &category.name);
            format!("Rename {what} in “{name}”")
        }
        _ if form.repeats => format!("Number {}", format::count(total, "repeat", "repeats")),
        _ => format!("Rename {what}"),
    };
    let references = samples().any(|sample| matches!(sample.info.location, Location::Reference(_)));
    ui.add(Label::new(RichText::new(title).font(theme::strong(15.0))).wrap());
    let mut entered = None;
    if form.repeats {
        let text = "They get the next numbers after the highest one in their category.";
        ui.add(Label::new(RichText::new(text).color(palette.muted)).wrap());
        *confirmed = ui.input(|input| input.key_pressed(Key::Enter));
    } else {
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let example = |style: Numbering| style.apply("Name", 1, 1);
                let shown = example(form.numbering);
                combo(ui, "numbering", "Numbers", &shown, 110.0, |ui| {
                    for style in Numbering::ALL {
                        choice(ui, &mut form.numbering, style, &example(style));
                    }
                });
                let mut output = TextEdit::singleline(&mut form.text)
                    .hint_text("New name")
                    .margin(Margin::symmetric(8, 6))
                    .desired_width(ui.available_width())
                    .show(ui);
                let edit = &output.response.response;
                if !form.opened {
                    form.opened = true;
                    edit.request_focus();
                    // Selected, so that typing replaces it.
                    let end = egui::text::CCursor::new(form.text.chars().count());
                    let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), end);
                    output.state.cursor.set_char_range(Some(all));
                    let id = edit.id;
                    output.state.store(ui.ctx(), id);
                } else if edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
                    *confirmed = true;
                    entered = Some(edit.id);
                }
            });
        });
    }
    // What was just typed counts, also when Enter came in the same frame.
    form.refresh(library);
    ui.add_space(4.0);
    let plan = match &form.plan {
        Ok(plan) => plan,
        Err(problem) => {
            ui.colored_label(palette.warning, problem.as_str());
            // Ready for another try.
            if let Some(field) = entered {
                ui.memory_mut(|memory| memory.request_focus(field));
            }
            return;
        }
    };
    ScrollArea::vertical()
        .id_salt("new_names")
        .max_height(180.0)
        .auto_shrink([false, true])
        .show_rows(ui, 18.0, plan.rows.len(), |ui, rows| {
            for row in &plan.rows[rows] {
                let half = (ui.available_width() - 20.0) / 2.0;
                ui.horizontal(|ui| {
                    for (text, color) in
                        [(&row.source, palette.muted), (&row.new_name, palette.text)]
                    {
                        ui.allocate_ui_with_layout(
                            vec2(half, 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_width(half);
                                ui.add(Label::new(RichText::new(text).color(color)).truncate());
                            },
                        );
                    }
                });
            }
        });
    let unchanged = plan.count(Status::Unchanged);
    let stuck = plan.rows.iter().filter(|row| row.change.is_none()).count() - unchanged;
    if unchanged == plan.rows.len() {
        ui.label(RichText::new("They all have these names already.").color(palette.muted));
    }
    if stuck > 0 {
        let note = plan.rows.iter().find(|row| row.status == Status::Invalid);
        let note = note.map_or("", |row| row.note.as_str());
        let stuck = format::count(stuck, "sample keeps its name", "samples keep their names");
        ui.colored_label(palette.warning, format!("{stuck}. {note}"));
    }
    let gone = total - plan.rows.len();
    if gone > 0 {
        let gone =
            format::count(gone, "sample is missing its file", "samples are missing their files");
        ui.colored_label(palette.warning, format!("{gone} and can't be renamed."));
    }
    if references {
        ui.label(RichText::new("Your original files keep their names.").color(palette.muted));
    }
}

pub fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}
