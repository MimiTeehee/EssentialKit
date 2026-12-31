//! The kit as FL Studio's browser will show it. It stands beside the pages that
//! change the kit and follows every change. It is drawn by RUMBLE from what is
//! known about FL Studio.
//!
//! Folders and images can be dragged above or below each other. That numbers
//! them, see `core/arrange.rs`.
//!
//! [`State::panel`] fills the room it is given and changes nothing itself: it
//! returns an [`Clicked`]. The images of selected folders have handles that resize
//! them (`ui/preview_handles.rs`).
//!
//! `core/browser.rs` decides what is listed and in which order. How a row looks
//! is decided here, with one place for each assumption about FL Studio:
//! [`line_height`], [`picture_of`], [`paint_picture`] and [`icon`].

use std::{collections::HashSet, path::PathBuf};

use eframe::egui::{
    self, Align, Align2, Button, Color32, CursorIcon, FontId, Frame, Id, Key, Label, Layout,
    Margin, Painter, Panel, Rect, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2, WidgetInfo, containers::menu::MenuButton, pos2, vec2,
};

use super::{
    Action, PageContext, PageState,
    export::{Inputs, Templates, load_templates},
    glass, icon_font,
    image_manager::{self, Edit},
    nfo_editor::{Picture, Pictures},
    preview_handles::{self, Drag, Resizable},
    shortcuts, theme,
    widgets::{checkbox, drag_label, head_button, page_row, panel_title},
};
use crate::{
    config::Command,
    core::{
        arrange::{Arrangement, Siblings},
        browser::{self, Item, Listing, Row, Sort},
        export_kit::{ExportOptions, Layout as KitLayout},
        image_fit::Fit,
        library::Library,
        module::Module,
        nfo_engine::Field,
    },
};

/// The kit in lists of folder ids.
const KIT: i64 = 0;

const LINE: f32 = 22.0;
const INDENT: f32 = 16.0;
/// From the left edge to the middle of the first icon, and from there to a name.
const ICON_AT: f32 = 18.0;
const NAME_AT: f32 = 15.0;
/// More than this would push everything else out of view.
const HEIGHTS: std::ops::RangeInclusive<f32> = -8.0..=80.0;
/// Text can't be read when everything is smaller than this.
const SMALLEST: f32 = 0.4;
/// Room beside an image for its handles.
const GAP: f32 = 12.0;
/// A page and the preview need this much room to stand side by side.
const BESIDE: f32 = 760.0;
/// This close to the top or the bottom, dragging a row scrolls.
const EDGE: f32 = 24.0;

/// FL Studio stays dark (Tahoe always-dark graphite), whatever theme EssentialKit has.
const NAME: Color32 = Color32::from_rgb(0xE5, 0xE5, 0xEA);
const FAINT: Color32 = Color32::from_rgb(0x98, 0x98, 0x9D);
const BACK: Color32 = Color32::from_rgb(0x18, 0x18, 0x1A);
const SELECTED: Color32 = Color32::from_rgb(0x2E, 0x32, 0x3D);
const HOVERED: Color32 = Color32::from_rgb(0x24, 0x24, 0x28);

/// What the user asked for in the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clicked {
    /// Select this folder, or the kit for `None`, and nothing else.
    Folder(Option<i64>),
    /// Put it in or out of the selection. For a click with Ctrl.
    Toggle(Option<i64>),
    /// Click on a sample row to audition it immediately.
    Sample(i64),
    /// Click on the active sample's stop glyph to stop playback.
    StopAudio,
    /// Number the folders, so that their order stays.
    KeepOrder,
    /// New sizes for the images of these folders. Comes once, after a drag.
    Resize(Vec<(Option<i64>, Fit)>),
    /// Crop the image of this folder.
    Crop(Option<i64>),
    /// Another order inside one folder.
    Arrange(Arrangement),
    Hide,
}

#[derive(Default)]
pub struct State {
    /// The project this state belongs to.
    project: PathBuf,
    templates: Option<Templates>,
    /// What `listing` was made from.
    made_from: Option<(Inputs, Sort, bool)>,
    listing: Option<Result<Listing, String>>,
    open: HashSet<Item>,
    /// The folders that were selected on the page in the last frame.
    selected: Vec<Option<i64>>,
    /// Images that are being resized.
    drag: Option<Drag>,
    /// Rows that are being moved. The first is the one under the pointer.
    moving: Vec<Item>,
    /// Bring the selected folder into view.
    reveal: bool,
    /// Whether the user last interacted with sample rows in the preview (for Up/Down auditioning).
    focused_samples: bool,
    /// Last auditioned sample in the preview, and whether to scroll it into view.
    active_sample: Option<i64>,
    reveal_sample: bool,
    /// The window is too narrow for a page and the preview.
    narrow: bool,
    /// In a narrow window, the preview is there instead of the page.
    instead: bool,
    /// It was drawn since the last call of [`is_behind`](Self::is_behind).
    drawn: bool,
}

/// The pages that the preview stands beside. The NFO Editor has its own place
/// for it.
pub const fn is_beside(module: Module) -> bool {
    matches!(module, Module::FolderBuilder | Module::ImageManager)
}

fn sheets_top() -> Id {
    Id::unique("top_of_sheets_beside_preview")
}

/// Notes how far down the sheets of a page start, for the preview beside them.
/// `page` is the top of the page. Call it after the page was drawn.
pub fn level(module: Module, ui: &Ui, page: f32) {
    let Some(sheet) = glass::sheets(ui.ctx()).last().copied().filter(|_| is_beside(module)) else {
        return;
    };
    let top = (sheet.top() - page).round().clamp(0.0, 120.0) as i8;
    if ui.data(|data| data.get_temp::<i8>(sheets_top())) != Some(top) {
        ui.data_mut(|data| data.insert_temp(sheets_top(), top));
        ui.ctx().request_discard("the sheets beside the preview have moved");
    }
}

/// Puts the preview next to a page. Returns whether it is there instead of it.
pub fn dock(module: Module, state: &mut PageState, ui: &mut Ui, cx: &mut PageContext<'_>) -> bool {
    // Before that there is nothing to see.
    if !is_beside(module) || cx.library.as_ref().is_none_or(|library| library.structure().is_none())
    {
        return false;
    }
    let preview = &mut state.preview;
    preview.narrow = ui.available_width() < BESIDE;
    let instead = preview.narrow && preview.instead;
    if !instead && (preview.narrow || !cx.settings.preview.open) {
        // Beside the title of the page, where nothing else is.
        let corner =
            Rect::from_min_size(ui.max_rect().min, vec2(ui.available_width(), glass::HEAD));
        let layout = Layout::right_to_left(Align::Center);
        let mut corner = ui.new_child(UiBuilder::new().max_rect(corner).layout(layout));
        let button = corner.button("FL Studio preview");
        if button.on_hover_text(shortcuts::text(ui.ctx(), Command::Preview)).clicked() {
            preview.toggle(cx);
            ui.ctx().request_repaint();
        }
        return false;
    }

    let Some(library) = cx.library.take() else { return false };
    let pictures = state.images.pictures(library, ui.ctx());
    let selected = match module {
        Module::FolderBuilder => state.folders.opened(),
        _ => Some(state.images.selected()),
    };
    let mut event = None;
    let mut contents = |ui: &mut Ui| {
        event = state.preview.fill(ui, cx, library, &pictures, selected.as_slice(), true);
    };
    if instead {
        contents(ui);
    } else {
        let room = ui.available_width();
        // Level with the sheets beside it, which are drawn later.
        let top = ui.data(|data| data.get_temp::<i8>(sheets_top())).unwrap_or(0);
        Panel::right("fl_preview")
            .default_size((room * 0.3).clamp(250.0, 460.0))
            .size_range(220.0..=(room * 0.6))
            .show_separator_line(false)
            .frame(Frame::new().outer_margin(Margin { left: glass::GAP, top, ..Margin::ZERO }))
            .show(ui, contents);
    }
    if event.is_some() {
        ui.ctx().request_repaint();
    }
    match event {
        Some(Clicked::Folder(folder) | Clicked::Toggle(folder)) => match module {
            Module::FolderBuilder => state.folders.open_folder(folder),
            _ => state.images.select(library, folder),
        },
        Some(Clicked::Sample(id)) => cx.audio.play(library, id, 0.0),
        Some(Clicked::StopAudio) => cx.audio.player.stop(),
        Some(Clicked::KeepOrder) => state.nfo.keep_order(library),
        Some(Clicked::Resize(fits)) => resize(library, fits, cx.actions),
        Some(Clicked::Crop(folder)) => cx.actions.push(Action::CropImage(vec![folder])),
        Some(Clicked::Arrange(order)) => state.folders.arrange(library, cx, order),
        Some(Clicked::Hide) => state.preview.toggle(cx),
        None => {}
    }
    cx.library = Some(library);
    instead
}

/// Stores the sizes that [`Clicked::Resize`] asks for.
pub fn resize(library: &mut Library, fits: Vec<(Option<i64>, Fit)>, actions: &mut Vec<Action>) {
    let edits = fits.into_iter().map(|(folder, fit)| Edit::Fit(folder, fit)).collect();
    image_manager::apply(edits, library, actions);
}

impl PageState {
    /// Shows or hides the preview on a page that has it.
    pub fn toggle_preview(&mut self, open: &mut bool) {
        self.preview.flip(open);
    }

    /// Whether the project has changed since the preview was drawn.
    pub fn preview_is_behind(&mut self, library: &Library) -> bool {
        self.preview.is_behind(library)
    }
}

impl State {
    pub fn clear_sample_focus(&mut self) {
        self.focused_samples = false;
    }

    fn toggle(&mut self, cx: &mut PageContext<'_>) {
        self.flip(&mut cx.settings.preview.open);
    }

    fn flip(&mut self, open: &mut bool) {
        if self.narrow {
            self.instead = !self.instead;
        } else {
            *open = !*open;
        }
    }

    fn is_behind(&mut self, library: &Library) -> bool {
        let made = self.made_from.as_ref().map(|(inputs, ..)| inputs.revision());
        std::mem::take(&mut self.drawn) && made != Some(library.revision())
    }

    /// Lists the kit again, but only after a change.
    fn refresh(&mut self, cx: &PageContext<'_>, library: &Library) {
        if self.project != library.folder() {
            *self = Self {
                project: library.folder().to_path_buf(),
                open: HashSet::from([Item::Folder(None)]),
                narrow: self.narrow,
                instead: self.instead,
                ..Self::default()
            };
        }
        let keeps_empty = library.export_options().empty_folders;
        let options = ExportOptions { empty_folders: true, ..library.export_options().clone() };
        if !self.templates.as_ref().is_some_and(|loaded| loaded.is_current(&options)) {
            self.templates = Some(load_templates(cx, &options));
        }
        let Some(templates) = &self.templates else { return };
        let sort = if cx.settings.preview.by_name { Sort::Name } else { Sort::Group };
        let made_from = Some((templates.inputs(library, &options), sort, keeps_empty));
        if self.made_from != made_from {
            let kit = templates.build(library, &options);
            self.listing = Some(kit.map(|kit| browser::list(&kit, sort, keeps_empty)));
            self.made_from = made_from;
        }
    }

    /// Opens the folders around those that are newly selected on the page.
    fn follow(&mut self, selected: &[Option<i64>]) {
        if self.selected == selected {
            return;
        }
        let before = std::mem::replace(&mut self.selected, selected.to_vec());
        self.reveal = true;
        let Some(Ok(listing)) = &self.listing else { return };
        for folder in selected.iter().filter(|folder| !before.contains(folder)) {
            let item = Item::Folder(*folder);
            let Some(at) = listing.rows.iter().position(|row| row.item == item) else { continue };
            let mut depth = listing.rows[at].depth;
            if listing.rows.iter().any(|row| row.item == Item::Cover(*folder)) {
                // Its image is inside.
                self.open.insert(item);
            }
            for row in listing.rows[..at].iter().rev() {
                if row.depth < depth {
                    depth = row.depth;
                    self.open.insert(row.item.clone());
                }
            }
        }
    }

    /// Positions of the rows that are not in a closed folder.
    fn visible(&self, rows: &[Row]) -> Vec<usize> {
        let mut closed = None;
        let mut visible = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if closed.is_some_and(|depth| row.depth > depth) {
                continue;
            }
            closed = (!self.open.contains(&row.item)).then_some(row.depth);
            visible.push(index);
        }
        visible
    }

    /// Draws the preview in all the room that `ui` has. `selected` are the folders
    /// that are selected on the page, the main one first, and 0 is the kit.
    pub fn panel(
        &mut self,
        ui: &mut Ui,
        cx: &mut PageContext<'_>,
        library: &Library,
        pictures: &Pictures,
        selected: &[i64],
    ) -> Option<Clicked> {
        let selected: Vec<_> = selected.iter().map(|&id| (id != KIT).then_some(id)).collect();
        self.fill(ui, cx, library, pictures, &selected, false)
    }

    fn fill(
        &mut self,
        ui: &mut Ui,
        cx: &mut PageContext<'_>,
        library: &Library,
        pictures: &Pictures,
        selected: &[Option<i64>],
        can_hide: bool,
    ) -> Option<Clicked> {
        self.drawn = true;
        self.refresh(cx, library);
        self.follow(selected);
        let area = ui.available_rect_before_wrap();
        let radius = f32::from(glass::RADIUS).min(area.height() * 0.5);
        glass::mark(ui, area);
        theme::paint_squircle_filled(ui.painter(), area, radius, BACK);
        let mut panel = ui.new_child(UiBuilder::new().max_rect(area));
        // Dark in the light theme too.
        theme::darken(&mut panel);
        let event = self.contents(&mut panel, cx, library, pictures, selected, can_hide);
        if matches!(event, Some(Clicked::Arrange(_))) {
            // By name, it would not show.
            cx.settings.preview.by_name = false;
        }
        let edge = Stroke::new(1.0, theme::Palette::DARK.surface_border);
        theme::paint_squircle_stroke(ui.painter(), area, radius, edge);
        ui.advance_cursor_after_rect(area);
        event
    }

    fn contents(
        &mut self,
        ui: &mut Ui,
        cx: &mut PageContext<'_>,
        library: &Library,
        pictures: &Pictures,
        selected: &[Option<i64>],
        can_hide: bool,
    ) -> Option<Clicked> {
        let mut event = None;
        let head = Frame::new().inner_margin(Margin::symmetric(16, 0));
        let head =
            Panel::top("preview_head").resizable(false).show_separator_line(false).frame(head);
        let head = head.show(ui, |ui| {
            page_row(ui, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.visuals_mut().widgets.inactive.fg_stroke.color = FAINT;
                    ui.spacing_mut().button_padding.x = 0.0;
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if can_hide {
                        let keys = shortcuts::text(ui.ctx(), Command::Preview);
                        let hide = ui.add(head_button("Hide"));
                        if hide.on_hover_text(keys).clicked() {
                            event = Some(Clicked::Hide);
                        }
                    }
                    let view = head_button("View");
                    MenuButton::from_button(view).ui(ui, |ui| self.view_menu(ui, cx));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let title = panel_title("FL Studio preview", NAME);
                        ui.add(Label::new(title).truncate());
                    });
                });
            });
        });
        let line = Stroke::new(1.0, theme::Palette::DARK.line);
        let across = head.response.rect.x_range();
        ui.painter().hline(across, head.response.rect.bottom(), line);
        // Taken out, because opening folders changes the rest of the state.
        let listing = self.listing.take();
        match &listing {
            Some(Ok(listing)) => {
                let foot = Frame::new().inner_margin(Margin::symmetric(16, 0));
                let hint = Panel::bottom("preview_foot")
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(foot);
                let hint = hint.show(ui, |ui| {
                    ui.set_min_height(glass::FOOT);
                    ui.spacing_mut().item_spacing.y = 4.0;
                    let top = ui.cursor().top();
                    ui.add_space(12.0);
                    let before = ui.cursor().top();
                    if notices(ui, library, listing, cx.settings.preview.by_name) {
                        event = Some(Clicked::KeepOrder);
                    }
                    // Two lines fill the foot, and one is in the middle.
                    let below = if ui.cursor().top() == before { 25.0 } else { 12.0 };
                    let hint = ui.cursor().top().max(top + glass::FOOT - below - 16.0);
                    ui.add_space(hint - ui.cursor().top());
                    let size = vec2(ui.available_width(), 16.0);
                    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
                    ui.advance_cursor_after_rect(Rect::from_min_max(
                        rect.min,
                        rect.max + vec2(0.0, below),
                    ));
                    rect
                });
                ui.painter().hline(across, hint.response.rect.top(), line);
                let (pointed, asked) = self.browser(ui, cx, library, listing, pictures, selected);
                event = event.or(asked);
                let pointed_playing = pointed.is_some_and(
                    |row| matches!(row.item, Item::Sample(id) if cx.audio.is_playing(id)),
                );
                paint_hint(ui.painter(), hint.inner, pointed, pointed_playing);
            }
            Some(Err(problem)) => {
                let text = RichText::new(problem).color(theme::Palette::DARK.error);
                Frame::new().inner_margin(14).show(ui, |ui| ui.label(text));
            }
            None => {}
        }
        self.listing = listing;
        event
    }

    fn view_menu(&mut self, ui: &mut Ui, cx: &mut PageContext<'_>) {
        let view = &mut cx.settings.preview;
        ui.label(RichText::new("Sort files by, as in FL Studio's View menu").small());
        ui.radio_value(&mut view.by_name, false, "Group");
        ui.radio_value(&mut view.by_name, true, "Name");
        ui.separator();
        checkbox(ui, &mut view.fit, "Shrink to fit wide images")
            .on_hover_text("When off, one pixel of an image is one pixel here");
        ui.separator();
        if ui.button("Open all folders").clicked() {
            if let Some(Ok(listing)) = &self.listing {
                let folders = listing.rows.iter().filter(|row| row.opens);
                self.open.extend(folders.map(|row| row.item.clone()));
            }
            ui.close();
        }
        if ui.button("Close all folders").clicked() {
            self.open = HashSet::from([Item::Folder(None)]);
            ui.close();
        }
        ui.separator();
        ui.label(RichText::new("Drawn by RUMBLE, so details can differ.").small());
    }

    /// Draws the browser itself. Returns the row to describe, and what was asked.
    fn browser<'a>(
        &mut self,
        ui: &mut Ui,
        cx: &PageContext<'_>,
        library: &Library,
        listing: &'a Listing,
        pictures: &Pictures,
        selected: &[Option<i64>],
    ) -> (Option<&'a Row>, Option<Clicked>) {
        let rows = &listing.rows;
        let area = ui.available_rect_before_wrap();
        let is_selected =
            |row: &Row| matches!(row.item, Item::Folder(id) if selected.contains(&id));
        if self.drag.is_some() && ui.input(|input| input.key_pressed(Key::Escape)) {
            self.drag = None;
        }
        if ui.input(|input| input.key_pressed(Key::Escape)) {
            self.moving.clear();
        }
        let zoom = match &self.drag {
            // It must not change under the pointer.
            Some(drag) => drag.zoom,
            None if cx.settings.preview.fit => {
                // Over all rows, so that the size stays when a folder is opened.
                let widths = rows
                    .iter()
                    .filter_map(|row| Some(name_x(row.depth) + picture_of(row, pictures)?.size.x));
                let widest = widths.fold(1.0, f32::max);
                ((area.width() - 2.0 * GAP) / widest).clamp(SMALLEST, 1.0)
            }
            None => 1.0,
        };
        let mut at = 4.0;
        let mut widest: f32 = 0.0;
        let places: Vec<Place> = self
            .visible(rows)
            .into_iter()
            .map(|index| {
                let row = &rows[index];
                let image = picture_of(row, pictures).map(|picture| {
                    let (Item::Folder(folder) | Item::Cover(folder)) = row.item else {
                        return picture.size;
                    };
                    self.drag.as_ref().and_then(|drag| drag.size(folder)).unwrap_or(picture.size)
                });
                let line = line_height(row) * zoom;
                let top = at;
                at += line + image.map_or(0.0, |size| size.y * zoom);
                widest = widest
                    .max(image.map_or(0.0, |size| (name_x(row.depth) + size.x) * zoom + 2.0 * GAP));
                Place { index, top, line, bottom: at, image }
            })
            .collect();
        // Room for the handles of the last image.
        let size = vec2(widest.max(area.width()), at + 2.0 * GAP);

        let mut pointed = None;
        let mut event = None;
        let fixed = fixed_order(library);
        let modal_or_typing =
            ui.ctx().memory(|m| m.top_modal_layer().is_some()) || ui.ctx().text_edit_focused();
        // Up/Down steps through visible samples when the user is auditioning in the preview.
        if self.focused_samples && !modal_or_typing {
            let step = ui.input(|i| {
                if i.modifiers.is_none() && i.key_pressed(Key::ArrowDown) {
                    1_isize
                } else if i.modifiers.is_none() && i.key_pressed(Key::ArrowUp) {
                    -1_isize
                } else {
                    0
                }
            });
            if step != 0 {
                let sample_ids: Vec<i64> = places
                    .iter()
                    .filter_map(|p| match rows[p.index].item {
                        Item::Sample(id) => Some(id),
                        _ => None,
                    })
                    .collect();
                if !sample_ids.is_empty() {
                    let current_pos = self
                        .active_sample
                        .and_then(|id| sample_ids.iter().position(|&other| other == id));
                    let next_idx = match current_pos {
                        Some(pos) => {
                            (pos as isize + step).clamp(0, (sample_ids.len() - 1) as isize) as usize
                        }
                        None => 0,
                    };
                    let next_id = sample_ids[next_idx];
                    self.active_sample = Some(next_id);
                    self.reveal_sample = true;
                    event = Some(Clicked::Sample(next_id));
                }
            }
        }
        let mut inside = ui.new_child(UiBuilder::new().max_rect(area));
        ScrollArea::both().id_salt("fl_browser").auto_shrink(false).show_viewport(
            &mut inside,
            |ui, viewport| {
                ui.set_min_size(size);
                let origin = ui.min_rect().min;
                let mut images = Vec::new();
                for place in &places {
                    let row = &rows[place.index];
                    let main =
                        matches!(row.item, Item::Folder(id) if selected.first() == Some(&id));
                    let rect = Rect::from_min_max(
                        origin + vec2(0.0, place.top),
                        origin + vec2(size.x, place.bottom),
                    );
                    if main && self.reveal {
                        // The name counts, not all of a large image.
                        let line = Rect::from_min_size(
                            pos2(origin.x + viewport.left(), rect.top()),
                            vec2(1.0, rect.height().min(120.0)),
                        );
                        ui.scroll_to_rect(line, None);
                    }
                    if self.reveal_sample
                        && matches!(row.item, Item::Sample(id) if Some(id) == self.active_sample)
                    {
                        ui.scroll_to_rect(rect, None);
                    }
                    if let (Item::Folder(folder) | Item::Cover(folder), Some(image)) =
                        (&row.item, place.image)
                        && selected.contains(folder)
                    {
                        let at = rect.min + vec2(name_x(row.depth) * zoom, place.line);
                        images.push(Resizable {
                            folder: *folder,
                            name: name_of(rows, *folder),
                            rect: Rect::from_min_size(at, image * zoom),
                        });
                    }
                    if place.bottom < viewport.top() || place.top > viewport.bottom() {
                        continue;
                    }
                    let id = ui.scope_id().with(&row.item);
                    let is_open = self.open.contains(&row.item);
                    let response = self.row(ui, id, rect, row, is_open);
                    if response.hovered() {
                        pointed = Some(row);
                    }
                    let (playing, progress, stop_rect) = match row.item {
                        Item::Sample(sample_id) => {
                            let is_playing = cx.audio.is_playing(sample_id);
                            let progress = if is_playing {
                                let total = library
                                    .sample(sample_id)
                                    .and_then(|s| s.info.duration_ms)
                                    .map(|ms| ms as f64 / 1000.0)
                                    .filter(|&secs| secs > 0.0);
                                cx.audio
                                    .position(sample_id)
                                    .zip(total)
                                    .map(|(now, secs)| (now / secs).clamp(0.0, 1.0) as f32)
                            } else {
                                None
                            };
                            let stop = is_playing.then(|| {
                                let right = (origin.x + viewport.right()).min(rect.right()) - 6.0;
                                Rect::from_min_size(
                                    pos2(right - 18.0, rect.top() + (place.line - 18.0) * 0.5),
                                    vec2(18.0, 18.0),
                                )
                            });
                            (is_playing, progress, stop)
                        }
                        _ => (false, None, None),
                    };
                    let stop_hovered = stop_rect
                        .is_some_and(|sr| response.hover_pos().is_some_and(|pos| sr.contains(pos)));
                    let look = Look {
                        selected: is_selected(row),
                        hovered: response.hovered() || response.has_focus(),
                        open: is_open,
                        playing,
                        progress,
                        stop_rect,
                        stop_hovered,
                    };
                    paint_row(ui, rect, row, pictures, zoom, place, look);
                    if let Item::Sample(sample_id) = row.item {
                        if response.hovered() {
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        if response.clicked() {
                            let hit_stop = stop_rect.is_some_and(|sr| {
                                response.interact_pointer_pos().is_some_and(|p| sr.contains(p))
                            });
                            if hit_stop {
                                event = Some(Clicked::StopAudio);
                            } else {
                                self.focused_samples = true;
                                self.active_sample = Some(sample_id);
                                event = Some(Clicked::Sample(sample_id));
                            }
                        }
                        continue;
                    }
                    let (Item::Folder(folder) | Item::Cover(folder)) = row.item else { continue };
                    if response.drag_started()
                        && let Some(beside) = Siblings::of(rows, place.index)
                    {
                        self.moving = moving_with(rows, &beside, row, selected);
                    }
                    if let Some(beside) = Siblings::of(rows, place.index) {
                        response.context_menu(|ui| {
                            let moving = moving_with(rows, &beside, row, selected);
                            if let Some(order) = move_menu(ui, rows, &beside, &moving, fixed) {
                                event = Some(Clicked::Arrange(order));
                            }
                        });
                    }
                    let on_image = response
                        .interact_pointer_pos()
                        .is_some_and(|at| place.image.is_some() && at.y > rect.top() + place.line);
                    if response.double_clicked() && on_image {
                        event = Some(Clicked::Crop(folder));
                    } else if response.clicked() {
                        self.focused_samples = false;
                        let add = ui.input(|input| input.modifiers.command);
                        // The image is for selecting and resizing.
                        let opens = matches!(row.item, Item::Folder(_));
                        if opens && !add && !on_image && !self.open.remove(&row.item) {
                            self.open.insert(row.item.clone());
                        }
                        event = Some(if add {
                            Clicked::Toggle(folder)
                        } else {
                            Clicked::Folder(folder)
                        });
                    }
                }
                if let Some(order) = self.arrange(ui, rows, &places, zoom, fixed) {
                    event = Some(Clicked::Arrange(order));
                }
                // On top of the rows below them.
                let fits = preview_handles::show(ui, &mut self.drag, &images, zoom, library);
                event = event.take().or(fits.map(Clicked::Resize));
            },
        );
        self.reveal = false;
        self.reveal_sample = false;
        let main = selected.first().map(|folder| Item::Folder(*folder));
        let shown = pointed.or_else(|| rows.iter().find(|row| Some(&row.item) == main.as_ref()));
        (shown, event)
    }

    fn row(&self, ui: &Ui, id: Id, rect: Rect, row: &Row, open: bool) -> egui::Response {
        let folder = matches!(row.item, Item::Folder(_));
        let sample = matches!(row.item, Item::Sample(_));
        let sense = match row.item {
            Item::Folder(None) | Item::Sample(_) => Sense::click(),
            Item::Folder(Some(_)) | Item::Cover(_) => Sense::click_and_drag(),
            Item::Images(_) => Sense::hover(),
        };
        let response = ui.interact(rect, id, sense);
        response.widget_info(|| {
            let state = match (folder && row.opens, open) {
                (true, true) => ", open",
                (true, false) => ", closed",
                _ => "",
            };
            let role = if folder || sample { Role::Button } else { Role::Label };
            // Its name may be one that can't be seen.
            let name = if matches!(row.item, Item::Cover(_)) { "Cover" } else { &row.name };
            WidgetInfo::labeled(role, true, format!("Preview of {name}{state}"))
        });
        response
    }

    /// Shows where the rows that are being dragged would go. Returns the new order
    /// once they are let go.
    fn arrange(
        &mut self,
        ui: &Ui,
        rows: &[Row],
        places: &[Place],
        zoom: f32,
        fixed: Option<&str>,
    ) -> Option<Arrangement> {
        let held = self.moving.first()?;
        let at = rows.iter().position(|row| row.item == *held);
        let pointer = ui.input(|input| input.pointer.latest_pos());
        let beside = at.and_then(|at| Siblings::of(rows, at));
        let (Some(at), Some(beside), Some(pointer)) = (at, beside, pointer) else {
            self.moving.clear();
            return None;
        };
        let origin = ui.min_rect().min;
        let depth = rows[at].depth;
        // Each with everything that is open inside it.
        let blocks: Vec<(f32, f32)> = beside
            .rows
            .iter()
            .filter_map(|&index| {
                let from = places.iter().position(|place| place.index == index)?;
                let inside = places[from + 1..]
                    .iter()
                    .take_while(|place| rows[place.index].depth > depth)
                    .last();
                let end = inside.unwrap_or(&places[from]).bottom;
                Some((origin.y + places[from].top, origin.y + end))
            })
            .collect();
        let gap = blocks.iter().filter(|(top, end)| (top + end) / 2.0 < pointer.y).count();
        let order = beside.moved(rows, &self.moving, gap).filter(|_| fixed.is_none());

        let view = ui.clip_rect();
        if ui.input(|input| !input.pointer.any_down()) {
            self.moving.clear();
            return order.filter(|_| view.contains(pointer));
        }
        ui.ctx().set_cursor_icon(if fixed.is_some() {
            CursorIcon::NotAllowed
        } else {
            CursorIcon::Grabbing
        });
        let palette = theme::Palette::DARK;
        if order.is_some()
            && let Some(y) = blocks.get(gap).map(|block| block.0).or(blocks.last().map(|b| b.1))
        {
            let from = origin.x + (name_x(depth) - NAME_AT - 8.0) * zoom;
            ui.painter().hline(from..=view.right(), y, Stroke::new(2.0, palette.accent));
        }
        let text = match (fixed, self.moving.len()) {
            (Some(reason), _) => reason.to_owned(),
            (None, 1) if matches!(held, Item::Cover(_)) => "Image".to_owned(),
            (None, 1) => rows[at].name.clone(),
            (None, count) => format!("{count} folders"),
        };
        drag_label(ui, palette, text);
        // Goes on to rows that are out of view.
        let over = (pointer.y - (view.bottom() - EDGE)).max(0.0)
            - ((view.top() + EDGE) - pointer.y).max(0.0);
        if over != 0.0 {
            let step = over.clamp(-EDGE, EDGE) * 16.0 * ui.input(|input| input.stable_dt.min(0.1));
            ui.scroll_with_delta_animation(vec2(0.0, -step), egui::style::ScrollAnimation::none());
            ui.ctx().request_repaint();
        }
        None
    }
}

/// The rows that move together: all selected ones beside this one if it is
/// selected too, or else only this one.
fn moving_with(rows: &[Row], beside: &Siblings, held: &Row, selected: &[Option<i64>]) -> Vec<Item> {
    let is_selected = |item: &Item| matches!(item, Item::Folder(id) if selected.contains(id));
    let mut moving = vec![held.item.clone()];
    if is_selected(&held.item) {
        let others = beside.rows.iter().map(|&index| &rows[index].item);
        moving.extend(others.filter(|item| **item != held.item && is_selected(item)).cloned());
    }
    moving
}

/// Moves without dragging.
fn move_menu(
    ui: &mut Ui,
    rows: &[Row],
    beside: &Siblings,
    moving: &[Item],
    fixed: Option<&str>,
) -> Option<Arrangement> {
    if let Some(reason) = fixed {
        ui.label(reason);
        return None;
    }
    let is_moving = |index: &usize| moving.contains(&rows[*index].item);
    let first = beside.rows.iter().position(is_moving)?;
    let last = beside.rows.iter().rposition(is_moving)?;
    let gaps = [
        ("Move up", first.saturating_sub(1)),
        ("Move down", last + 2),
        ("Move to the top", 0),
        ("Move to the bottom", beside.rows.len()),
    ];
    let mut picked = None;
    for (text, gap) in gaps {
        let order = beside.moved(rows, moving, gap);
        if ui.add_enabled(order.is_some(), Button::new(text)).clicked() {
            picked = order;
            ui.close();
        }
    }
    picked
}

/// Why numbers in the project would not change the order in the kit.
fn fixed_order(library: &Library) -> Option<&'static str> {
    let options = library.export_options();
    if !options.nfo {
        Some("NFO files are off in the Export Studio, so the order can't change")
    } else if options.nfo_template.is_some() {
        Some("The NFO template in the Export Studio sets the order")
    } else if options.layout != KitLayout::Project || library.structure().is_none() {
        Some("The Export Studio doesn't use the folders of the project")
    } else {
        None
    }
}

/// Says what may surprise the user. Returns whether to number the folders.
fn notices(ui: &mut Ui, library: &Library, listing: &Listing, by_name: bool) -> bool {
    let palette = theme::Palette::DARK;
    let mut number = false;
    let options = library.export_options();
    let note = |ui: &mut Ui, text: &str| {
        ui.label(RichText::new(text).small().color(palette.warning));
    };
    if !options.nfo {
        note(
            ui,
            "NFO files are off in the Export Studio, so there are no colors, icons or images.",
        );
    }
    if options.nfo && listing.rows.iter().any(|row| row.nfo.color().is_some()) {
        // Seen in FL Studio: one theme showed them, on name and icon, and one did not.
        let text = "Some FL Studio themes hide folder colors.";
        ui.label(RichText::new(text).small().color(palette.muted));
    }
    if listing.reordered && by_name {
        note(ui, "Sorted by name, FL Studio does not keep the order of your folders.");
    } else if listing.reordered {
        note(ui, "FL Studio will show the folders in another order than yours.");
        // Numbers in the project only help if the export uses them as they are.
        if fixed_order(library).is_none() {
            let tip = "Numbers every folder with SortGroup. The browser in FL Studio has to sort by group. The NFO Editor can undo it.";
            number = ui.add(Button::new("Keep my order")).on_hover_text(tip).clicked();
        }
    }
    let is_numbered = |row: &Row| {
        matches!(row.item, Item::Folder(Some(_))) && row.nfo.get(Field::SortGroup).is_some()
    };
    if !by_name && !listing.reordered && listing.rows.iter().any(is_numbered) {
        let text = "For this order, FL Studio has to sort by group.";
        let tip = "In FL Studio, right-click the tab of the browser and choose View, Sort files by, Group.";
        let note = ui.label(RichText::new(text).small().color(palette.muted));
        note.on_hover_text(tip);
    }
    if listing.left_out > 0 {
        let text = match listing.left_out {
            1 => "The faded folder is empty, so it is not exported.".to_owned(),
            count => format!("The {count} faded folders are empty, so they are not exported."),
        };
        ui.label(RichText::new(text).small().color(palette.muted));
    }
    number
}

/// The image of a folder can be on a row of another name.
fn name_of(rows: &[Row], folder: Option<i64>) -> &str {
    let row = rows.iter().find(|row| row.item == Item::Folder(folder));
    row.map_or("", |row| row.name.as_str())
}

/// Where a row is, from the top of the list.
struct Place {
    /// In the listing.
    index: usize,
    top: f32,
    /// Height of the line with the name.
    line: f32,
    bottom: f32,
    /// Size of the image in pixels.
    image: Option<Vec2>,
}

#[derive(Clone, Copy)]
struct Look {
    selected: bool,
    hovered: bool,
    open: bool,
    playing: bool,
    progress: Option<f32>,
    stop_rect: Option<Rect>,
    stop_hovered: bool,
}

/// Where the name of a row starts, which is where its image starts too.
fn name_x(depth: usize) -> f32 {
    ICON_AT + NAME_AT + depth as f32 * INDENT
}

/// Height of the line with the name. `HeightOfs` is said to add to it.
fn line_height(row: &Row) -> f32 {
    let extra = row.nfo.number(Field::HeightOfs).unwrap_or(0) as f32;
    LINE + extra.clamp(*HEIGHTS.start(), *HEIGHTS.end())
}

/// The image that FL Studio finds for a row. It is below the name, one pixel for
/// each of its own, whether or not the folder is open.
fn picture_of<'a>(row: &Row, pictures: &'a Pictures) -> Option<&'a Picture> {
    let (Item::Folder(folder) | Item::Cover(folder)) = row.item else { return None };
    row.nfo.get(Field::Bitmap).filter(|path| !path.trim().is_empty())?;
    pictures.get(&folder).filter(|picture| picture.exists)
}

/// The part of the image that is exported.
fn paint_picture(painter: &Painter, rect: Rect, picture: &Picture) {
    if let Some(texture) = &picture.texture {
        painter.image(texture.id(), rect, picture.uv, Color32::WHITE);
    }
}

fn paint_row(
    ui: &Ui,
    rect: Rect,
    row: &Row,
    pictures: &Pictures,
    zoom: f32,
    place: &Place,
    look: Look,
) {
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let line = Rect::from_min_size(rect.min, vec2(rect.width(), place.line));
    if look.selected || look.playing {
        painter.rect_filled(line, 0.0, SELECTED);
    } else if look.hovered {
        painter.rect_filled(line, 0.0, HOVERED);
    }
    let live = theme::Palette::DARK.live;
    if look.playing
        && let Some(progress) = look.progress
    {
        let bar = Rect::from_min_size(
            pos2(line.left(), line.bottom() - 2.0),
            vec2(line.width() * progress, 2.0),
        );
        painter.rect_filled(bar, 0.0, live);
    }
    let mut color = match row.item {
        Item::Folder(_) | Item::Cover(_) => NAME,
        Item::Sample(_) if look.playing => Color32::from_rgb(0xF5, 0xF5, 0xF7),
        Item::Images(_) | Item::Sample(_) => FAINT,
    };
    if let Some(own) = row.nfo.color() {
        color = Color32::from_rgb(own.red, own.green, own.blue);
    }
    if row.left_out {
        color = color.gamma_multiply(0.45);
    }
    let name = pos2(rect.left() + name_x(row.depth) * zoom, line.center().y);
    let center = pos2(name.x - NAME_AT * zoom, name.y);
    let spot = Rect::from_center_size(center, Vec2::splat(14.0 * zoom));
    match row.item {
        Item::Sample(_) => sample_icon(&painter, spot, if look.playing { live } else { color }),
        _ => icon(&painter, spot, row.nfo.number(Field::IconIndex), row.opens && !look.open, color),
    }
    let font = FontId::proportional(13.5 * zoom);
    let text = painter.text(name, Align2::LEFT_CENTER, &row.name, font, color);
    if let Some(stop_rect) = look.stop_rect {
        if look.stop_hovered {
            painter.rect_filled(stop_rect, 4.0, HOVERED);
        }
        let sq = Rect::from_center_size(stop_rect.center(), vec2(7.5, 7.5));
        painter.rect_filled(
            sq,
            1.5,
            if look.stop_hovered { Color32::from_rgb(0xFF, 0x45, 0x3A) } else { live },
        );
    }
    if let (Some(picture), Some(size)) = (picture_of(row, pictures), place.image) {
        let image = Rect::from_min_size(pos2(name.x, line.bottom()), size * zoom);
        paint_picture(&painter, image, picture);
    } else if let Item::Folder(folder) = row.item
        && row.nfo.get(Field::Bitmap).is_some()
        && pictures.get(&folder).is_some()
    {
        let at = text.right_center() + vec2(8.0, 0.0);
        let font = FontId::proportional(11.0 * zoom);
        painter.text(at, Align2::LEFT_CENTER, "image missing", font, FAINT);
    }
}

/// The icon of a folder. `more` is for a closed folder with something inside.
fn icon(painter: &Painter, rect: Rect, index: Option<i32>, more: bool, color: Color32) {
    let unit = rect.width() / 14.0;
    let stroke = Stroke::new(1.2 * unit, color);
    if let Some(index) = index {
        if icon_font::paint(painter, rect, index, color) {
            return;
        }
        // Its number stands in for an icon that only FL Studio has.
        painter.rect_stroke(rect, 3.0 * unit, stroke, StrokeKind::Inside);
        let size = if index.to_string().len() > 2 { 6.5 } else { 9.0 };
        let font = FontId::proportional(size * unit);
        painter.text(rect.center(), Align2::CENTER_CENTER, index, font, color);
        return;
    }
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * unit;
    let outline =
        [(1.0, 12.0), (1.0, 2.5), (5.5, 2.5), (7.0, 4.5), (13.0, 4.5), (13.0, 12.0), (1.0, 12.0)];
    painter.line(outline.map(|(x, y)| at(x, y)).to_vec(), stroke);
    if more {
        painter.line_segment([at(7.0, 6.2), at(7.0, 10.4)], stroke);
        painter.line_segment([at(4.9, 8.3), at(9.1, 8.3)], stroke);
    }
}

fn sample_icon(painter: &Painter, rect: Rect, color: Color32) {
    let unit = rect.width() / 14.0;
    for (x, half) in [(3.0, 1.5), (5.5, 4.0), (8.0, 2.5), (10.5, 1.2)] {
        let x = rect.left() + x * unit;
        let y = rect.center().y;
        let stroke = Stroke::new(1.2 * unit, color);
        painter.line_segment([pos2(x, y - half * unit), pos2(x, y + half * unit)], stroke);
    }
}

/// FL Studio's hint bar, with the tooltip of a folder.
fn paint_hint(painter: &Painter, rect: Rect, row: Option<&Row>, playing: bool) {
    let tip = row.and_then(|row| row.nfo.get(Field::Tip)).filter(|tip| !tip.trim().is_empty());
    let (text, color) = match (tip, row) {
        (Some(tip), _) => (tip, NAME),
        (None, Some(Row { item: Item::Cover(_), .. })) => {
            ("Shows the image. Drag it to move it.", FAINT)
        }
        (None, Some(Row { item: Item::Images(_), .. })) => ("Holds the images of the kit", FAINT),
        (None, Some(Row { item: Item::Sample(_), .. })) if playing => {
            ("Playing · Click to replay, Space to pause, ■ to stop", NAME)
        }
        (None, Some(Row { item: Item::Sample(_), .. })) => ("Click to audition sample", FAINT),
        (None, Some(Row { item: Item::Folder(Some(_)), .. })) => {
            ("No tooltip. Drag to change the order.", FAINT)
        }
        _ => ("No tooltip", FAINT),
    };
    let at = rect.left_center();
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    painter.text(at, Align2::LEFT_CENTER, text, FontId::proportional(12.0), color);
}
