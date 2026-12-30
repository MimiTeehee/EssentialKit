//! The window for choosing an icon: groups on the left, a search field, and the
//! icons as they look in FL Studio.

use eframe::egui::{
    Align, Align2, Button, Context, FontId, Key, Layout, Margin, Rect, RichText, Role, ScrollArea,
    Sense, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::{
    PageContext, glass, icon_font,
    theme::{self, Palette},
    widgets::{dialog, open_folder, window_frame},
};
use crate::core::icon_catalog::{Catalog, Group, Icon};

const TILE: f32 = 52.0;
const GAP: f32 = 7.0;
/// The column of groups, and one of its rows.
const GROUPS: f32 = 200.0;
const ROW: f32 = 28.0;
const HEAD: f32 = 58.0;

#[derive(Default)]
pub struct State {
    open: bool,
    /// Puts the cursor in the search field once.
    focus: bool,
    search: String,
    group: Option<Group>,
}

impl State {
    /// Shows the window from the next frame on.
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
        self.search.clear();
    }

    /// Draws the window while it is open. `folders` says who the icon is for,
    /// such as “Kicks” or “3 folders”. Returns the number that was chosen, or
    /// `Some(None)` to go back to the ordinary folder.
    pub fn show(
        &mut self,
        ctx: &Context,
        cx: &mut PageContext<'_>,
        folders: &str,
        current: Option<i32>,
    ) -> Option<Option<i32>> {
        if !self.open {
            return None;
        }
        let palette = cx.palette;
        let catalog = icon_font::catalog(ctx);
        let mut chosen = None;
        let mut close = false;
        let room = ctx.content_rect().size() - vec2(60.0, 60.0);
        let size = vec2(room.x.clamp(320.0, 840.0), room.y.clamp(240.0, 610.0));
        let frame = window_frame(palette).inner_margin(Margin::ZERO);
        let modal = dialog("icon_browser", palette).frame(frame).show(ctx, |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let area = Rect::from_min_size(ui.min_rect().min, size);
            let (head, body) = area.split_top_bottom_at_y(area.top() + HEAD);
            let (left, right) = body.split_left_right_at_x(body.left() + GROUPS);
            let line = Stroke::new(1.0, palette.line);
            ui.painter().hline(area.x_range(), head.bottom(), line);
            ui.painter().vline(left.right(), body.y_range(), line);

            let mut enter = false;
            place(ui, head.shrink2(vec2(20.0, 12.0)), Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("Choose icon").font(theme::strong(17.0)));
                ui.add_space(10.0);
                ui.label(RichText::new(format!("for {folders}")).color(palette.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = close_button(ui, palette);
                    ui.add_space(12.0);
                    enter = self.search_field(ui);
                });
            });

            let found = catalog.find(&self.search);
            let searching = !self.search.trim().is_empty();
            let group = self.group.or_else(|| (!searching).then(|| start(&catalog, current)));
            place(ui, left.shrink(10.0), Layout::top_down(Align::Min), |ui| {
                let rest = if current.is_some() { ROW + 8.0 } else { 0.0 };
                let height = ui.available_height() - rest;
                ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                    self.groups(ui, palette, &found, group, searching);
                });
                if current.is_some() {
                    ui.add_space(8.0);
                    let button =
                        Button::new("Remove icon").min_size(vec2(ui.available_width(), ROW));
                    if ui.add(button).clicked() {
                        chosen = Some(None);
                    }
                }
            });

            let shown: Vec<&Icon> = found
                .iter()
                .copied()
                .filter(|icon| group.is_none_or(|group| icon.is_in(group)))
                .collect();
            if enter
                && searching
                && let Some(first) = shown.first()
            {
                chosen = Some(Some(first.index));
            }
            let mut inside = right.shrink2(vec2(14.0, 0.0));
            // The scroll bar stands in the margin.
            inside.max.x += 6.0;
            place(ui, inside, Layout::top_down(Align::Min), |ui| {
                if !icon_font::has_fl_studio(ctx) {
                    ui.add_space(12.0);
                    missing(ui, cx);
                }
                let salt = (group.map(Group::title), &self.search);
                if let Some(index) = tiles(ui, palette, &shown, current, &salt) {
                    chosen = Some(Some(index));
                }
            });
        });
        if chosen.is_some() || close || modal.should_close() {
            self.open = false;
        }
        chosen
    }

    /// Returns whether Enter was pressed in it.
    fn search_field(&mut self, ui: &mut Ui) -> bool {
        let width = (ui.available_width() - 12.0).clamp(80.0, 300.0);
        let edit = TextEdit::singleline(&mut self.search)
            .hint_text("Search: kick, star, arrow, 773…")
            .margin(Margin::symmetric(10, 7))
            .desired_width(width);
        let edit = ui.add(edit);
        edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search icons"));
        if std::mem::take(&mut self.focus) {
            edit.request_focus();
        }
        if edit.changed() {
            self.group = None;
        }
        edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
    }

    fn groups(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        found: &[&Icon],
        active: Option<Group>,
        searching: bool,
    ) {
        ScrollArea::vertical().id_salt("icon_groups").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            // Everything that was found, when searching.
            let all = searching.then_some(None);
            for group in all.into_iter().chain(Group::ALL.map(Some)) {
                let count = group.map_or(found.len(), |group| {
                    found.iter().filter(|icon| icon.is_in(group)).count()
                });
                if count == 0 && group != active {
                    continue;
                }
                let title = group.map_or("All results", Group::title);
                let size = vec2(ui.available_width(), ROW);
                let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                let selected = active == group;
                response.widget_info(|| {
                    WidgetInfo::selected(Role::Button, true, selected, format!("{title} {count}"))
                });
                let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                let (text, muted) = if selected {
                    painter.rect_filled(rect, 9.0, palette.accent);
                    (palette.on_accent, palette.on_accent)
                } else {
                    glass::row(&painter, palette, rect, &response, false);
                    (palette.text, palette.muted)
                };
                let font = if selected { theme::strong(14.0) } else { FontId::proportional(14.0) };
                let middle = rect.center().y;
                let at = pos2(rect.left() + 14.0, middle);
                painter.text(at, Align2::LEFT_CENTER, title, font, text);
                let at = pos2(rect.right() - 14.0, middle);
                painter.text(at, Align2::RIGHT_CENTER, count, FontId::proportional(12.0), muted);
                if response.clicked() {
                    self.group = group;
                }
            }
        });
    }
}

/// The group that the present icon is in, else FL Studio's own.
fn start(catalog: &Catalog, current: Option<i32>) -> Group {
    let icon = current.and_then(|index| catalog.get(index));
    icon.map_or(Group::FlStudio, |icon| icon.group)
}

/// Puts a part of the window in its place.
fn place(ui: &mut Ui, rect: Rect, layout: Layout, contents: impl FnOnce(&mut Ui)) {
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(layout), contents);
}

fn close_button(ui: &mut Ui, palette: Palette) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Close"));
    let painter = ui.painter();
    glass::row(painter, palette, rect, &response, false);
    let cross = Rect::from_center_size(rect.center(), vec2(10.0, 10.0));
    let color = if response.hovered() { palette.text } else { palette.muted };
    let stroke = Stroke::new(1.5, color);
    painter.line_segment([cross.left_top(), cross.right_bottom()], stroke);
    painter.line_segment([cross.right_top(), cross.left_bottom()], stroke);
    response.clicked()
}

fn missing(ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    ui.horizontal_wrapped(|ui| {
        let text = "FL Studio wasn't found, so its icons show as numbers.";
        ui.label(RichText::new(text).small().color(palette.warning));
        let hint = "Copy ILGlyphsEx.ttf from the folder Help\\fonts of FL Studio to this folder, \
                    and start RUMBLE again. The font belongs to Image-Line, so RUMBLE may not \
                    contain it.";
        if ui.button("Open font folder").on_hover_text(hint).clicked() {
            open_folder(cx, &cx.paths.fonts_dir.clone());
        }
    });
}

/// Draws the icons, but only the rows in view. Returns the one that is clicked.
fn tiles(
    ui: &mut Ui,
    palette: Palette,
    icons: &[&Icon],
    current: Option<i32>,
    salt: &(Option<&str>, &String),
) -> Option<i32> {
    if icons.is_empty() {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.label(RichText::new("No icon found").font(theme::strong(16.0)));
            ui.label(RichText::new("Try another word, or a number.").color(palette.muted));
        });
        return None;
    }
    let mut clicked = None;
    // Room for the scroll bar.
    let width = ui.available_width() - 12.0;
    let columns = (((width + GAP) / (TILE + GAP)).floor() as usize).max(1);
    let rows = icons.len().div_ceil(columns);
    // The columns fill the width, unless there is only a short one.
    let gap = (width - TILE * columns as f32) / (columns.max(2) - 1) as f32;
    ui.spacing_mut().item_spacing = vec2(gap.max(GAP), GAP);
    let area = ScrollArea::vertical().id_salt(salt).auto_shrink(false);
    area.content_margin(Margin::symmetric(0, 14)).show_rows(ui, TILE, rows, |ui, visible| {
        for row in visible {
            ui.horizontal(|ui| {
                for icon in icons.iter().skip(row * columns).take(columns) {
                    let (rect, response) = ui.allocate_exact_size(vec2(TILE, TILE), Sense::click());
                    let selected = current == Some(icon.index);
                    response.widget_info(|| {
                        WidgetInfo::selected(Role::Button, true, selected, &icon.name)
                    });
                    let painter = ui.painter();
                    let lit = response.hovered() || response.has_focus();
                    let fill = if lit || selected { palette.raised } else { palette.hover };
                    painter.rect_filled(rect, 10.0, fill);
                    let color = if selected || lit { palette.accent } else { palette.line };
                    let stroke = Stroke::new(if selected { 2.0 } else { 1.0 }, color);
                    painter.rect_stroke(rect, 10.0, stroke, StrokeKind::Inside);
                    if !icon_font::paint(painter, rect.shrink(14.0), icon.index, palette.text) {
                        let font = FontId::proportional(12.0);
                        let at = rect.center();
                        painter.text(at, Align2::CENTER_CENTER, icon.index, font, palette.muted);
                    }
                    if response.clicked() {
                        clicked = Some(icon.index);
                    }
                    response.on_hover_ui(|ui| about(ui, palette, icon));
                }
            });
        }
    });
    clicked
}

fn about(ui: &mut Ui, palette: Palette, icon: &Icon) {
    ui.label(RichText::new(&icon.name).font(theme::strong(14.0)));
    ui.label(RichText::new(format!("IconIndex {}", icon.index)).small().color(palette.muted));
}
