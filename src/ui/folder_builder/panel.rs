//! The panel with the folders of the kit: a header with what can be done to
//! them, and the tree. Each folder has a tile that shows its icon, color and
//! image.

use std::{collections::HashSet, sync::Arc};

use eframe::egui::{
    self, Align, Align2, Button, Color32, FontId, Layout, Pos2, Rect, Response, Role, ScrollArea,
    Sense, Shape, Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use super::{
    super::{
        Action, PageContext, bulk_folders, drop_spots, glass, icon_font, icons, image_manager,
        image_previews::Shown,
        nfo_editor::{self, Picture, Pictures},
        shortcuts,
        theme::{self, Palette},
        widgets::{head_button, panel_title},
    },
    DraggedCategory, DraggedFolders, DraggedSamples, Edit, Place, Placed, Prompt, State, assign,
    move_to, place,
};
use crate::{
    config::Command,
    core::{
        folder_engine::{Spot, Structure},
        library::Library,
        module::Module,
        nfo_engine::Field,
    },
    utils::format,
};

const ROW: f32 = 36.0;
const INDENT: f32 = 20.0;
const TILE: f32 = 24.0;
/// Below this width the header leaves out what matters least.
const NARROW: f32 = 330.0;

/// Which rows there are besides the folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rows {
    Folders,
    /// Also the kit, and what is in no folder, to see and to place samples.
    WithSamples,
}

pub fn tree(
    state: &mut State,
    pictures: &Pictures,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    rows: Rows,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    let Some(structure) = library.structure() else { return };
    header(state, ui, palette, structure);
    let with_samples = rows == Rows::WithSamples;
    let outside = state.placed.as_ref().map_or(0, Placed::outside);
    let total = library.samples().len();
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
        foot(ui, palette, |ui, center| {
            if with_samples {
                let size = vec2(ui.available_width(), ROW);
                let place = Rect::from_center_size(center, size);
                ui.scope_builder(UiBuilder::new().max_rect(place), |ui| {
                    outside_row(state, ui, palette, outside, edits);
                });
            } else {
                hints(ui, palette, center, HINTS);
            }
        });
        ui.with_layout(Layout::top_down(Align::Min), |ui| {
            ScrollArea::vertical().id_salt("folders").auto_shrink(false).show(ui, |ui| {
                if with_samples {
                    kit_row(state, pictures, ui, palette, library, total - outside, edits);
                    ui.add_space(4.0);
                }
                // Folders inside a collapsed one are deeper than it.
                let mut hidden_below = usize::MAX;
                let mut shown = Vec::new();
                let mut clicked = None;
                for (depth, folder) in structure.walk() {
                    if depth > hidden_below {
                        continue;
                    }
                    let closed = state.collapsed.contains(&folder.id);
                    hidden_below = if closed { depth } else { usize::MAX };
                    let place = (folder.id, depth);
                    let top = ui.cursor().top();
                    if folder_row(state, pictures, ui, cx, library, place, edits) {
                        clicked = Some(folder.id);
                    }
                    shown.push((folder.id, top));
                }
                let ids: Vec<i64> = shown.iter().map(|(id, _)| *id).collect();
                if let Some(id) = clicked {
                    state.click_folder(id, ui.input(|input| input.modifiers), &ids);
                }
                below(state, ui, palette, &shown, with_samples, edits);
            });
        });
    });
}

/// A button that is only text, for the header.
fn link(ui: &mut Ui, text: &str, label: &str, color: Color32, hover: Color32) -> bool {
    let response = ui
        .scope(|ui| {
            let widgets = &mut ui.visuals_mut().widgets;
            widgets.inactive.fg_stroke.color = color;
            widgets.hovered.fg_stroke.color = hover;
            widgets.active.fg_stroke.color = hover;
            ui.spacing_mut().button_padding.x = 0.0;
            ui.add(head_button(text))
        })
        .inner;
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    response.clicked()
}

fn header(state: &mut State, ui: &mut Ui, palette: Palette, structure: &Structure) {
    let narrow = ui.available_width() < NARROW;
    let margin = glass::SHEET;
    let size = vec2(ui.available_width(), glass::HEAD - 2.0 * f32::from(margin.top));
    ui.spacing_mut().item_spacing.y = 0.0;
    let targets = state.targets();
    let folders = structure.folders();
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let layout = Layout::right_to_left(Align::Center);
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.with_layout(layout, |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            // Or the row gets higher than its place.
            ui.spacing_mut().interact_size.y = 0.0;
            ui.spacing_mut().button_padding.y = 0.0;
            let (quiet, bright) = (palette.muted, palette.text);
            if !targets.is_empty() {
                let text = format!("Delete {}", targets.len());
                if link(ui, &text, &text, palette.accent, bright) {
                    state.prompt = Some(Prompt::Delete(targets.clone()));
                }
            }
            if link(ui, "+ New", "New folder…", quiet, bright) {
                // Goes inside the selected folder. Of several, none is meant.
                let one = targets.iter().next().copied().filter(|_| targets.len() == 1);
                state.ask_new(one);
            }
            if !folders.is_empty() {
                if targets.len() < folders.len() {
                    if link(
                        ui,
                        if narrow { "All" } else { "Select all" },
                        "Select all",
                        quiet,
                        bright,
                    ) {
                        state.select_all_folders(structure);
                    }
                } else if link(
                    ui,
                    if narrow { "None" } else { "Deselect all" },
                    "Deselect all",
                    quiet,
                    bright,
                ) {
                    state.go_to(Place::Kit);
                }
            }
            let parents: HashSet<i64> = folders.iter().filter_map(|folder| folder.parent).collect();
            if !parents.is_empty() && (!narrow || targets.is_empty()) {
                if parents.is_subset(&state.collapsed) {
                    if link(ui, "Expand", "Expand all", quiet, bright) {
                        state.collapsed.clear();
                    }
                } else if link(ui, "Collapse", "Collapse all", quiet, bright) {
                    // The outer ones last, so that the selection ends up in sight.
                    for (_, folder) in structure.walk().into_iter().rev() {
                        if parents.contains(&folder.id) {
                            state.collapse(folder.id, structure);
                        }
                    }
                }
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(egui::Label::new(panel_title("Folders", palette.text)).truncate());
            });
        });
    });
    ui.add_space(f32::from(margin.top));
    let across = rect.x_range().expand(f32::from(margin.left));
    ui.painter().hline(across, ui.cursor().top(), Stroke::new(1.0, palette.line));
    ui.add_space(8.0);
}

const HINTS: [&str; 2] = ["Ctrl-click or drag to select several", "Right-click for folder options"];

fn hints(ui: &Ui, palette: Palette, center: Pos2, lines: [&str; 2]) {
    let color = palette.muted.gamma_multiply(0.75);
    for (line, y) in lines.into_iter().zip([-9.0, 9.0]) {
        let at = center + vec2(0.0, y);
        ui.painter().text(at, Align2::CENTER_CENTER, line, FontId::proportional(12.0), color);
    }
}

/// The foot of the sheet, with a line above from edge to edge.
fn foot(ui: &mut Ui, palette: Palette, contents: impl FnOnce(&mut Ui, Pos2)) {
    let margin = glass::SHEET;
    let size = vec2(ui.available_width(), glass::FOOT - f32::from(margin.bottom));
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let across = rect.x_range().expand(f32::from(margin.left));
    ui.painter().hline(across, rect.top(), Stroke::new(1.0, palette.line));
    contents(ui, pos2(rect.center().x, rect.top() + glass::FOOT / 2.0));
}

/// The space under the last folder. A click there selects nothing, and dragging
/// from there selects the folders it goes over.
fn below(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    shown: &[(i64, f32)],
    with_hints: bool,
    edits: &mut Vec<Edit>,
) {
    let size = vec2(ui.available_width(), ui.available_height().max(72.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let center = pos2(rect.center().x, rect.top() + 31.0);
    if shown.is_empty() {
        hints(
            ui,
            palette,
            center,
            ["No folders yet.", "Add one with New, or drag a category here."],
        );
    } else if with_hints {
        hints(ui, palette, center, HINTS);
    }
    if let Some(dropped) = dropped::<DraggedFolders>(&response) {
        edits.push(move_to(dropped.0.clone(), Spot::Inside(None)));
    } else if response.dnd_hover_payload::<DraggedFolders>().is_some() {
        let line = Stroke::new(2.0, palette.accent);
        ui.painter().hline(rect.x_range(), rect.top() + 1.0, line);
    }
    if response.clicked() {
        state.go_to(Place::Kit);
    }
    if response.dragged()
        && let Some((from, to)) =
            ui.input(|input| input.pointer.press_origin().zip(input.pointer.latest_pos()))
    {
        let band = Rect::from_two_pos(from, to);
        let touched = |top: f32| top < band.bottom() && top + ROW > band.top();
        state.picked.clear();
        state.pick(shown.iter().filter(|(_, top)| touched(*top)).map(|(id, _)| *id));
        let clip = ui.clip_rect();
        let painter = ui.painter().with_clip_rect(clip);
        painter.rect_filled(band, 4.0, palette.accent.gamma_multiply(0.12));
        painter.rect_stroke(band, 4.0, Stroke::new(1.0, palette.accent), StrokeKind::Inside);
    }
    response.context_menu(|ui| {
        if ui.button("New folder…").clicked() {
            state.ask_new(None);
            ui.close();
        }
    });
}

/// How a folder looks in FL Studio, in a small square.
struct Tile<'a> {
    color: Option<Color32>,
    icon: Option<i32>,
    image: Option<&'a Picture>,
}

impl<'a> Tile<'a> {
    fn of(library: &Library, pictures: &'a Pictures, folder: Option<i64>) -> Self {
        let nfo = library.nfo(folder);
        Self {
            color: nfo.and_then(|nfo| nfo.color()).map(nfo_editor::rgb),
            icon: nfo.and_then(|nfo| nfo.number(Field::IconIndex)),
            image: pictures.get(&folder),
        }
    }

    fn paint(&self, ui: &Ui, palette: Palette, rect: Rect) {
        let painter = ui.painter();
        let color = match self.color {
            Some(fill) => {
                painter.rect_filled(rect, 7.0, fill);
                on(fill)
            }
            None => {
                painter.rect_filled(rect, 7.0, palette.hover);
                let line = Stroke::new(1.0, palette.line);
                painter.rect_stroke(rect, 7.0, line, StrokeKind::Inside);
                palette.text
            }
        };
        let inside = rect.shrink(5.0);
        match self.icon {
            Some(index) if icon_font::paint(painter, inside, index, color) => {}
            // It is there, but only FL Studio can show it.
            Some(index) => {
                let font = FontId::proportional(9.0);
                let number = index.to_string();
                // The numbers of symbols are too long for the tile.
                let text = if number.len() > 4 { "#" } else { &number };
                painter.text(rect.center(), Align2::CENTER_CENTER, text, font, color);
            }
            None => icons::paint(painter, inside, Module::FolderBuilder, color),
        }
        if let Some(image) = self.image {
            let corner = rect.max + vec2(3.0, 3.0);
            let badge = Rect::from_min_max(corner - vec2(15.0, 11.0), corner);
            painter.rect_filled(badge, 3.0, palette.window);
            let shown = Shown { uv: image.uv, size: image.size };
            let broken = (!image.exists).then_some(palette);
            image_manager::paint(ui, image.texture.as_ref(), shown, badge.shrink(1.5), broken);
            let line = Stroke::new(1.0, palette.line);
            painter.rect_stroke(badge, 3.0, line, StrokeKind::Outside);
        }
    }
}

/// Black or white, whichever is easier to see on a color.
fn on(fill: Color32) -> Color32 {
    let [red, green, blue, _] = fill.to_array().map(f32::from);
    let light = 0.299 * red + 0.587 * green + 0.114 * blue;
    if light > 140.0 { Color32::from_rgb(0x0C, 0x13, 0x1A) } else { Color32::WHITE }
}

struct TreeRow<'a> {
    name: &'a str,
    count: usize,
    depth: usize,
    selected: bool,
    /// `None` when there is nothing to fold.
    open: Option<bool>,
    tile: Option<Tile<'a>>,
}

fn left_of(row: Rect, depth: usize) -> f32 {
    row.left() + 10.0 + depth as f32 * INDENT
}

/// Draws one row. Returns it, and whether its arrow was clicked.
fn row(ui: &mut Ui, palette: Palette, look: &TreeRow<'_>, sense: Sense) -> (Response, bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
    let count = format::count(look.count, "sample", "samples");
    response.widget_info(|| {
        let name = format!("{}, {count}", look.name);
        WidgetInfo::selected(Role::Button, true, look.selected, name)
    });
    let left = left_of(rect, look.depth);
    let middle = rect.center().y;
    let arrow = Rect::from_center_size(pos2(left + 5.0, middle), vec2(20.0, ROW));
    let on_arrow = look.open.is_some()
        && response.clicked()
        && response.interact_pointer_pos().is_some_and(|at| arrow.contains(at));
    if !ui.is_rect_visible(rect) {
        return (response, on_arrow);
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let body = rect.shrink2(vec2(0.0, 1.0));
    glass::row(&painter, palette, body, &response, false);
    if look.selected {
        painter.rect_filled(body, glass::ROW_RADIUS, palette.accent.gamma_multiply(0.18));
        glass::marker(&painter, palette, body);
    }
    // One line under the arrow of each folder that this one is in.
    for depth in 0..look.depth {
        let x = left_of(rect, depth) + 5.0;
        painter.vline(x, rect.y_range(), Stroke::new(1.0, palette.line));
    }
    if let Some(open) = look.open {
        let at = arrow.center();
        let points = if open {
            vec![at + vec2(-4.0, -2.0), at + vec2(0.0, 2.0), at + vec2(4.0, -2.0)]
        } else {
            vec![at + vec2(-2.0, -4.0), at + vec2(2.0, 0.0), at + vec2(-2.0, 4.0)]
        };
        painter.add(Shape::line(points, Stroke::new(1.5, palette.muted)));
    }
    let mut right = rect.right() - 12.0;
    if let Some(tile) = &look.tile {
        let square = pos2(right - TILE / 2.0, middle);
        tile.paint(ui, palette, Rect::from_center_size(square, vec2(TILE, TILE)));
        right -= TILE + 10.0;
    }
    if look.count > 0 || look.tile.is_none() {
        let font = FontId::proportional(12.0);
        let at = pos2(right, middle);
        right =
            painter.text(at, Align2::RIGHT_CENTER, look.count, font, palette.muted).left() - 8.0;
    }
    let room = Rect::from_min_max(rect.min, pos2(right, rect.bottom()));
    painter.with_clip_rect(room.intersect(painter.clip_rect())).text(
        pos2(left + 20.0, middle),
        Align2::LEFT_CENTER,
        look.name,
        theme::strong(14.0),
        if look.selected || look.depth == 0 { palette.text } else { palette.muted },
    );
    (response, on_arrow)
}

/// What was just dropped here. Checks the type first, because asking for another
/// one makes egui forget what was dragged.
fn dropped<T: Send + Sync + 'static>(response: &Response) -> Option<Arc<T>> {
    egui::DragAndDrop::has_payload_of_type::<T>(&response.ctx)
        .then(|| response.dnd_release_payload())
        .flatten()
}

fn drop_frame(ui: &Ui, palette: Palette, rect: Rect) {
    ui.painter().rect_stroke(
        rect,
        glass::ROW_RADIUS,
        Stroke::new(1.5, palette.accent),
        StrokeKind::Inside,
    );
}

fn kit_row(
    state: &mut State,
    pictures: &Pictures,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    count: usize,
    edits: &mut Vec<Edit>,
) {
    let Some(structure) = library.structure() else { return };
    let look = TreeRow {
        name: &structure.kit_name,
        count,
        depth: 0,
        selected: state.place == Place::Kit,
        open: None,
        tile: Some(Tile::of(library, pictures, None)),
    };
    let (response, _) = row(ui, palette, &look, Sense::click());
    drop_spots::mark(ui, response.rect, None);
    if response.dnd_hover_payload::<DraggedFolders>().is_some()
        || response.dnd_hover_payload::<DraggedCategory>().is_some()
    {
        drop_frame(ui, palette, response.rect);
    }
    if let Some(dropped) = dropped::<DraggedFolders>(&response) {
        edits.push(move_to(dropped.0.clone(), Spot::Inside(None)));
    }
    if let Some(dropped) = dropped::<DraggedCategory>(&response)
        && let Some(category) = library.category(dropped.0)
    {
        // A category needs a folder, so it brings its own.
        let (id, name) = (category.id, crate::utils::filesystem::safe_component(&category.name));
        edits.push(Box::new(move |kit| {
            let folder = kit.add_numbered(None, &name)?;
            kit.assign(id, Some(folder));
            Ok(())
        }));
    }
    if response.clicked() {
        state.go_to(Place::Kit);
    }
    if response.double_clicked() {
        state.ask_rename(structure);
    }
    response.context_menu(|ui| {
        state.go_to(Place::Kit);
        if ui.button("New folder…").clicked() {
            state.ask_new(None);
            ui.close();
        }
        if ui.button("Rename kit…").clicked() {
            state.ask_rename(structure);
            ui.close();
        }
        if ui
            .add_enabled(structure.folders().len() > 1, Button::new("Select all folders"))
            .clicked()
        {
            state.select_all_folders(structure);
            ui.close();
        }
    });
}

/// Returns whether it was clicked to select it.
fn folder_row(
    state: &mut State,
    pictures: &Pictures,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    (id, depth): (i64, usize),
    edits: &mut Vec<Edit>,
) -> bool {
    let palette = cx.palette;
    let Some(structure) = library.structure() else { return false };
    let Some(folder) = structure.folder(id) else { return false };
    let has_children = structure.children(Some(id)).next().is_some();
    let open = !state.collapsed.contains(&id);
    let totals = state.placed.as_ref().map(|placed| &placed.totals);
    let look = TreeRow {
        name: &folder.name,
        count: totals.and_then(|totals| totals.get(&id)).copied().unwrap_or(0),
        depth,
        selected: state.place == Place::Folder(id) || state.picked.contains(&id),
        open: has_children.then_some(open),
        tile: Some(Tile::of(library, pictures, Some(id))),
    };
    let (response, folded) = row(ui, palette, &look, Sense::click_and_drag());
    let rect = response.rect;
    drop_spots::mark(ui, rect, Some(id));
    if response.drag_started() {
        // One that is not selected is dragged on its own.
        let one = !state.picked.contains(&id);
        let dragged = if one { HashSet::from([id]) } else { state.picked.clone() };
        response.dnd_set_drag_payload(DraggedFolders(dragged));
    }
    if folded {
        if open {
            state.collapse(id, structure);
        } else {
            state.collapsed.remove(&id);
        }
    }

    let pointer = ui.ctx().pointer_latest_pos().map_or(0.5, |at| (at.y - rect.top()) / ROW);
    let spot = match pointer {
        ..0.28 => Spot::Before(id),
        // Below an open folder is its first child, so "after" would mislead.
        0.72.. if !(has_children && open) => Spot::After(id),
        _ => Spot::Inside(Some(id)),
    };
    if let Some(dragged) = response.dnd_hover_payload::<DraggedFolders>()
        && !dragged.0.iter().any(|&moved| structure.is_within(id, moved))
    {
        let line = |y: f32| {
            let from = left_of(rect, depth);
            ui.painter().hline(from..=rect.right(), y, Stroke::new(2.0, palette.accent));
        };
        match spot {
            Spot::Before(_) => line(rect.top() + 1.0),
            Spot::After(_) => line(rect.bottom() - 1.0),
            Spot::Inside(_) => drop_frame(ui, palette, rect),
        }
    }
    if response.dnd_hover_payload::<DraggedCategory>().is_some()
        || response.dnd_hover_payload::<DraggedSamples>().is_some()
    {
        drop_frame(ui, palette, rect);
    }
    if let Some(dropped) = dropped::<DraggedFolders>(&response)
        && !dropped.0.contains(&id)
    {
        edits.push(move_to(dropped.0.clone(), spot));
    }
    if let Some(dropped) = dropped::<DraggedCategory>(&response) {
        let category = dropped.0;
        edits.push(assign(category, Some(id)));
    }
    if let Some(dropped) = dropped::<DraggedSamples>(&response) {
        edits.push(place(dropped.0.clone(), Some(id)));
    }

    if response.double_clicked() && !folded && ui.input(|input| input.modifiers.is_none()) {
        state.ask_rename(structure);
    }
    response.context_menu(|ui| {
        if state.has_several() && state.picked.contains(&id) {
            if bulk_folders::menu(ui, structure, &state.picked, edits) {
                state.prompt = Some(Prompt::Delete(state.picked.clone()));
            }
            return;
        }
        state.go_to(Place::Folder(id));
        if ui.button("New folder inside…").clicked() {
            state.collapsed.remove(&id);
            state.ask_new(Some(id));
            ui.close();
        }
        if ui.button("Rename…").clicked() {
            state.ask_rename(structure);
            ui.close();
        }
        if ui.add(Button::new("Paste").shortcut_text("Ctrl+V")).clicked() {
            cx.actions.push(Action::Paste);
            ui.close();
        }
        for (text, down) in [("Move up", false), ("Move down", true)] {
            let button = Button::new(text).shortcut_text(shortcuts::text(
                ui.ctx(),
                if down { Command::MoveDown } else { Command::MoveUp },
            ));
            if ui.add(button).clicked() {
                edits.push(Box::new(move |kit| {
                    kit.nudge(id, down);
                    Ok(())
                }));
                ui.close();
            }
        }
        if folder.parent.is_some() && ui.button("Move out of its folder").clicked() {
            if let Some(parent) = folder.parent {
                edits.push(Box::new(move |kit| kit.move_folder(id, Spot::After(parent))));
            }
            ui.close();
        }
        if has_children && ui.button("Select what is inside").clicked() {
            state.collapsed.retain(|&other| !structure.is_within(other, id));
            let inside = structure.walk().into_iter().map(|(_, folder)| folder.id);
            state.pick(inside.filter(|&other| other != id && structure.is_within(other, id)));
            ui.close();
        }
        ui.separator();
        if ui.button("Delete…").clicked() {
            state.prompt = Some(Prompt::Delete(HashSet::from([id])));
            ui.close();
        }
    });
    response.clicked() && !folded
}

fn outside_row(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    count: usize,
    edits: &mut Vec<Edit>,
) {
    let selected = state.place == Place::Outside;
    let look =
        TreeRow { name: "Not in the kit", count, depth: 0, selected, open: None, tile: None };
    let (response, _) = row(ui, palette, &look, Sense::click());
    if response.dnd_hover_payload::<DraggedCategory>().is_some()
        || response.dnd_hover_payload::<DraggedSamples>().is_some()
    {
        drop_frame(ui, palette, response.rect);
    }
    if let Some(dropped) = dropped::<DraggedCategory>(&response) {
        edits.push(assign(dropped.0, None));
    }
    if let Some(dropped) = dropped::<DraggedSamples>(&response) {
        edits.push(place(dropped.0.clone(), None));
    }
    if response.on_hover_text("Samples that are in no folder, so they won't be exported").clicked()
    {
        state.go_to(Place::Outside);
    }
}
