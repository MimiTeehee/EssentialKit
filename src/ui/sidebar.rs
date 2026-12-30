//! Navigation. Works expanded (icon and name) or collapsed to icons.

use eframe::egui::{
    self, Align2, FontId, Frame, Id, Margin, Panel, Rect, Response, Role, Sense, Shape, Stroke, Ui,
    WidgetInfo, pos2, vec2,
};

use super::{
    glass, icons, motion,
    player::Audio,
    shortcuts,
    theme::{self, Palette},
};
use crate::{
    config::{Command, Settings},
    core::module::Module,
};

const COLLAPSED_WIDTH: f32 = 66.0;
const ROW_HEIGHT: f32 = 31.0;

/// Draws the sidebar and returns the module the user clicked, if any. `cover`
/// draws the kit's cover above the last button. It is told how much height there
/// is besides the modules, or `None` when the sidebar is collapsed.
pub fn show(
    ui: &mut Ui,
    palette: Palette,
    settings: &mut Settings,
    current: Module,
    audio: &Audio,
    cover: impl FnOnce(&mut Ui, Option<f32>),
) -> Option<Module> {
    let collapsed = settings.sidebar_collapsed;
    let id = Id::unique("sidebar_width");
    let open = motion::glide(ui.ctx(), id, if collapsed { 0.0 } else { 1.0 }, 0.28);
    let moving = open > 0.0 && open < 1.0;
    // Names come and go with the room there is for them.
    let names = ((open - 0.35) / 0.65).clamp(0.0, 1.0);
    // The sheet floats: the backdrop shows all around it.
    // The logo is level with the titles beside it.
    let margin = Margin { left: 8, right: 8, top: 8, bottom: 17 };
    let frame = Frame::new()
        .outer_margin(Margin { right: 0, ..Margin::same(glass::GAP) })
        .inner_margin(margin);
    // Separate ids, so the dragged width survives collapsing.
    let panel = if moving {
        let width = egui::lerp(COLLAPSED_WIDTH..=settings.sidebar_width, open);
        Panel::left("sidebar_moving").resizable(false).exact_size(width)
    } else if collapsed {
        Panel::left("sidebar_collapsed").resizable(false).exact_size(COLLAPSED_WIDTH)
    } else {
        Panel::left("sidebar")
            .resizable(true)
            .default_size(settings.sidebar_width)
            .size_range(Settings::SIDEBAR_MIN..=Settings::SIDEBAR_MAX)
    };

    let mut clicked = None;
    let mut toggle = false;
    let response = panel.show_separator_line(false).frame(frame).show(ui, |ui| {
        glass::behind(ui, palette, margin);
        ui.spacing_mut().item_spacing.y = 2.0;
        brand(ui, palette, names, audio);
        ui.add_space(12.0);
        // Placed first so that it keeps its space; the list scrolls when a short
        // window (a tiled one, for example) cannot show every module.
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            toggle = collapse_button(ui, palette, collapsed, names);
            if !moving {
                ui.add_space(8.0);
                let modules = Module::ALL.len() as f32 * (ROW_HEIGHT + 2.0) + 24.0;
                let spare = (ui.available_height() - modules).max(0.0);
                // Laid out from the top, inside a layout that goes up.
                let width = ui.available_width();
                let id = ui.scope_id().with(("cover", collapsed));
                let height: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
                let used = ui
                    .allocate_ui(vec2(width, height), |ui| {
                        ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                            cover(ui, (!collapsed).then_some(spare));
                            ui.min_rect().height()
                        })
                        .inner
                    })
                    .inner;
                if (used - height).abs() > 0.5 {
                    ui.data_mut(|data| data.insert_temp(id, used));
                    ui.ctx().request_discard("the height of the cover is known");
                }
                ui.add_space(8.0);
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    let place = ui.painter().add(Shape::Noop);
                    let top = ui.cursor().top();
                    for module in Module::ALL {
                        if module == Module::Settings {
                            ui.add_space(12.0);
                        }
                        let response = nav_row(ui, palette, module, module == current, names);
                        if module == current {
                            let shape = selection(ui, palette, response.rect, top);
                            ui.painter().set(place, shape);
                        }
                        if response.clicked() {
                            clicked = Some(module);
                        }
                    }
                });
            });
        });
    });

    if !collapsed && !moving {
        settings.sidebar_width = response.response.rect.width().round();
    }
    if toggle {
        settings.sidebar_collapsed = !collapsed;
    }
    clicked
}

/// The light behind the open page. It flows to its new place: the edge that
/// leads is faster than the one that follows.
fn selection(ui: &Ui, palette: Palette, row: Rect, list_top: f32) -> Shape {
    let ctx = ui.ctx();
    let (top_id, bottom_id) = (Id::unique("selection_top"), Id::unique("selection_bottom"));
    let (top, bottom) = (row.top() - list_top, row.bottom() - list_top);
    let last = ctx.data(|data| data.get_temp::<f32>(top_id.with("goal"))).unwrap_or(top);
    let down_id = top_id.with("down");
    let mut down = ctx.data(|data| data.get_temp::<bool>(down_id)).unwrap_or(false);
    if last != top {
        down = top > last;
        ctx.data_mut(|data| data.insert_temp(down_id, down));
    }
    ctx.data_mut(|data| data.insert_temp(top_id.with("goal"), top));
    let (lead, follow) = (0.16, 0.34);
    let (top_time, bottom_time) = if down { (follow, lead) } else { (lead, follow) };
    let mut rect = row;
    rect.min.y = list_top + motion::glide(ctx, top_id, top, top_time);
    rect.max.y = list_top + motion::glide(ctx, bottom_id, bottom, bottom_time);
    let marker = Rect::from_center_size(
        pos2(rect.left() + 3.0, rect.center().y),
        vec2(3.0, (rect.height() - 14.0).max(8.0)),
    );
    Shape::Vec(vec![
        Shape::rect_filled(rect, glass::ROW_RADIUS, palette.raised),
        Shape::rect_filled(marker, 1.5, palette.accent),
    ])
}

fn brand(ui: &mut Ui, palette: Palette, names: f32, audio: &Audio) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let mark = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(20.0, 20.0));
    icons::paint_logo(ui.painter(), mark, palette.accent, audio.meter());
    if names > 0.0 {
        ui.painter().text(
            pos2(rect.left() + 42.0, rect.center().y),
            Align2::LEFT_CENTER,
            "RUMBLE",
            theme::strong(17.0),
            palette.text.gamma_multiply(names),
        );
    }
}

fn nav_row(ui: &mut Ui, palette: Palette, module: Module, selected: bool, names: f32) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let painter = ui.painter();

    // The light behind the selected row is drawn by `selection`.
    if !selected || response.has_focus() {
        glass::row(painter, palette, rect, &response, false);
    }

    let bright = selected || response.hovered();
    let color = if bright { palette.text } else { palette.muted };
    let icon = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(16.0, 16.0));
    icons::paint(painter, icon, module, if selected { palette.accent } else { color });

    if names > 0.0 {
        let font = if selected { theme::strong(14.0) } else { FontId::proportional(14.0) };
        painter.text(
            pos2(rect.left() + 42.0, rect.center().y),
            Align2::LEFT_CENTER,
            module.title(),
            font,
            color.gamma_multiply(names),
        );
    }

    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, module.title()));
    let hint = format!(
        "{}{}
{}",
        module.title(),
        keys(ui, Command::page(module)),
        module.summary()
    );
    response.on_hover_text(hint)
}

fn collapse_button(ui: &mut Ui, palette: Palette, collapsed: bool, names: f32) -> bool {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let label = if collapsed { "Expand sidebar" } else { "Collapse sidebar" };
    glass::row(ui.painter(), palette, rect, &response, false);
    let color = if response.hovered() { palette.text } else { palette.muted };
    let center = pos2(rect.left() + 20.0, rect.center().y);
    let direction = if collapsed { 1.0 } else { -1.0 };
    ui.painter().line(
        vec![
            center + vec2(-2.5 * direction, -5.0),
            center + vec2(2.5 * direction, 0.0),
            center + vec2(-2.5 * direction, 5.0),
        ],
        Stroke::new(1.4, color),
    );
    if names > 0.0 {
        ui.painter().text(
            pos2(rect.left() + 42.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Collapse",
            FontId::proportional(13.0),
            color.gamma_multiply(names),
        );
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    response.on_hover_text(format!("{label}{}", keys(ui, Command::Sidebar))).clicked()
}

/// The keys of a command in brackets, for the end of a hint.
fn keys(ui: &Ui, command: Command) -> String {
    let keys = shortcuts::text(ui.ctx(), command);
    if keys.is_empty() { keys } else { format!(" ({keys})") }
}
