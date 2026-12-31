//! Floating macOS 26 Tahoe Liquid Glass navigation sidebar (1:1 OpenSound & OpenExplorer).
//!
//! Organizes EssentialKit into two clear top-level studio workspaces — **`FL PROJECTS`**
//! (Scanner, Preview, Organizer, Manager) and **`KIT MAKER`** (Prep · Build · Ship) — framed by
//! `Dashboard` at top and `Settings` at bottom, with OS-DPI-locked traffic lights,
//! GPU desktop wallpaper refraction, and native Win32 `HTCAPTION` window-drag hit zones.

use eframe::egui::{
    self, Align2, CursorIcon, FontId, Frame, Id, Margin, Panel, Rect, Response, Role, Sense, Shape,
    Stroke, Ui, WidgetInfo, pos2, vec2,
};

use super::{
    glass, icons, motion,
    player::Audio,
    sf_svg::{SfSymbol, paint_sf},
    shortcuts,
    theme::{self, Palette},
    win_glass::{self, DragHitZones},
};
use crate::{
    config::{Command, Settings},
    core::module::Module,
};

const COLLAPSED_WIDTH: f32 = 66.0;
const ROW_HEIGHT: f32 = 28.0;
const HEADER_HEIGHT: f32 = 20.0;
const SUB_DIVIDER_HEIGHT: f32 = 6.0;
const SEPARATOR_HEIGHT: f32 = 12.0;

const FL_MODULES: [Module; 4] =
    [Module::FlpScanner, Module::FlpPreview, Module::FlpOrganizer, Module::FlpManager];

const KIT_PREP: [Module; 3] = [Module::Library, Module::AudioPreview, Module::BulkRenamer];
const KIT_BUILD: [Module; 3] = [Module::FolderBuilder, Module::ImageManager, Module::Kit];
const KIT_SHIP: [Module; 3] = [Module::NfoEditor, Module::Templates, Module::ExportStudio];

/// Draws the floating Tahoe sidebar and returns the module the user clicked, if any.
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
    let names = ((open - 0.35) / 0.65).clamp(0.0, 1.0);

    let margin = Margin { left: 8, right: 8, top: 8, bottom: 14 };
    let frame = Frame::new()
        .outer_margin(Margin { right: 0, ..Margin::same(glass::GAP) })
        .inner_margin(margin);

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
    let mut sidebar_rect = Rect::NOTHING;
    let mut exclude_logical: Vec<Rect> = Vec::new();
    let window_focused = ui.ctx().input(|i| i.focused);

    let response = panel.show_separator_line(false).frame(frame).show(ui, |ui| {
        sidebar_rect = glass::behind_sidebar(ui, palette, margin);
        ui.spacing_mut().item_spacing.y = 2.0;

        // Top row: OS-DPI-locked macOS Tahoe traffic lights (empty right area stays draggable!).
        let tl = theme::draw_macos_traffic_lights(
            ui,
            Id::unique("tahoe_traffic_lights"),
            palette.dark,
            window_focused,
            20.0,
        );
        exclude_logical.push(tl.rect.expand(2.0));
        if tl.close_clicked {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        ui.add_space(2.0);
        brand(ui, palette, names, audio);
        ui.add_space(6.0);

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            let (toggled, btn_rect) = collapse_button(ui, palette, collapsed, names);
            toggle = toggled;
            exclude_logical.push(btn_rect);

            if !moving {
                ui.add_space(6.0);
                // Dynamic height budget matching currently visible rows & group headers so
                // the cover block expands gracefully when a workspace group is collapsed.
                let fl_rows = if settings.sidebar_fl_open { FL_MODULES.len() } else { 0 };
                let kit_rows = if settings.sidebar_kit_open {
                    KIT_PREP.len() + KIT_BUILD.len() + KIT_SHIP.len()
                } else {
                    0
                };
                let visible_rows = 2 + fl_rows + kit_rows; // Dashboard + Settings + open groups
                let sub_dividers = if settings.sidebar_kit_open { 2.0 } else { 0.0 };
                let modules_h = visible_rows as f32 * (ROW_HEIGHT + 2.0)
                    + 2.0 * (HEADER_HEIGHT + 2.0)
                    + sub_dividers * (SUB_DIVIDER_HEIGHT + 2.0)
                    + (SEPARATOR_HEIGHT + 2.0)
                    + 12.0;
                let spare = (ui.available_height() - modules_h).max(0.0);
                let width = ui.available_width();
                let id = ui.scope_id().with(("cover", collapsed));
                let height: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
                let cover_resp = ui.allocate_ui(vec2(width, height), |ui| {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        cover(ui, (!collapsed).then_some(spare));
                        ui.min_rect().height()
                    })
                    .inner
                });
                if cover_resp.inner > 1.0 {
                    exclude_logical.push(cover_resp.response.rect);
                }
                let used = cover_resp.inner;
                if (used - height).abs() > 0.5 {
                    ui.data_mut(|data| data.insert_temp(id, used));
                    ui.ctx().request_discard("the height of the cover is known");
                }
                ui.add_space(6.0);
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    let place = ui.painter().add(Shape::Noop);
                    let top = ui.cursor().top();
                    let rail_mode = collapsed || names <= 0.15;

                    let mut draw_item = |ui: &mut Ui, module: Module, excl: &mut Vec<Rect>| {
                        let response = nav_row(ui, palette, module, module == current, names);
                        excl.push(response.rect);
                        if module == current {
                            let shape = selection(ui, palette, response.rect, top);
                            ui.painter().set(place, shape);
                        }
                        if response.clicked() {
                            clicked = Some(module);
                        }
                    };

                    // Top session entry (unheaded)
                    draw_item(ui, Module::Dashboard, &mut exclude_logical);

                    // Category 1: FL PROJECTS
                    if rail_mode {
                        hairline(ui, palette, SEPARATOR_HEIGHT, true);
                        for module in FL_MODULES {
                            draw_item(ui, module, &mut exclude_logical);
                        }
                    } else {
                        let has_active = !settings.sidebar_fl_open && current.is_fl_project();
                        let (toggled_fl, hdr_rect) = collapsible_header(
                            ui,
                            palette,
                            "FL PROJECTS",
                            "Toggle FL Projects",
                            settings.sidebar_fl_open,
                            has_active,
                            names,
                        );
                        exclude_logical.push(hdr_rect);
                        if toggled_fl {
                            settings.sidebar_fl_open = !settings.sidebar_fl_open;
                        }
                        if settings.sidebar_fl_open {
                            for module in FL_MODULES {
                                draw_item(ui, module, &mut exclude_logical);
                            }
                        }
                    }

                    // Category 2: KIT MAKER (Prep · Build · Ship)
                    if rail_mode {
                        hairline(ui, palette, SEPARATOR_HEIGHT, true);
                        for module in KIT_PREP.into_iter().chain(KIT_BUILD).chain(KIT_SHIP) {
                            draw_item(ui, module, &mut exclude_logical);
                        }
                    } else {
                        let has_active = !settings.sidebar_kit_open && current.is_kit_maker();
                        let (toggled_kit, hdr_rect) = collapsible_header(
                            ui,
                            palette,
                            "KIT MAKER",
                            "Toggle Kit Maker",
                            settings.sidebar_kit_open,
                            has_active,
                            names,
                        );
                        exclude_logical.push(hdr_rect);
                        if toggled_kit {
                            settings.sidebar_kit_open = !settings.sidebar_kit_open;
                        }
                        if settings.sidebar_kit_open {
                            for module in KIT_PREP {
                                draw_item(ui, module, &mut exclude_logical);
                            }
                            sub_hairline(ui, palette);
                            for module in KIT_BUILD {
                                draw_item(ui, module, &mut exclude_logical);
                            }
                            sub_hairline(ui, palette);
                            for module in KIT_SHIP {
                                draw_item(ui, module, &mut exclude_logical);
                            }
                        }
                    }

                    // Bottom utility anchor: Settings
                    hairline(ui, palette, SEPARATOR_HEIGHT, rail_mode);
                    draw_item(ui, Module::Settings, &mut exclude_logical);
                });
            });
        });
    });

    // Publish native Win32 HTCAPTION drag hit zones across empty sidebar regions.
    let modal_open = ui.ctx().memory(|m| m.top_modal_layer().is_some());
    if modal_open || !sidebar_rect.is_positive() {
        win_glass::set_window_drag_hit_zones(DragHitZones::default());
    } else {
        let ppp = ui.ctx().pixels_per_point();
        let to_px = |r: Rect| -> [i32; 4] {
            [
                (r.min.x * ppp).floor() as i32,
                (r.min.y * ppp).floor() as i32,
                (r.max.x * ppp).ceil() as i32,
                (r.max.y * ppp).ceil() as i32,
            ]
        };
        let drag_area = sidebar_rect.shrink2(vec2(6.0, 6.0));
        let mut zones = DragHitZones {
            drag_rects: if drag_area.is_positive() { vec![to_px(drag_area)] } else { Vec::new() },
            exclude_rects: exclude_logical.into_iter().map(to_px).collect(),
        };
        let top_strip = Rect::from_min_max(
            pos2(sidebar_rect.right() + 6.0, 4.0),
            pos2((ui.ctx().content_rect().right() - 12.0).max(sidebar_rect.right() + 6.0), 14.0),
        );
        if top_strip.width() > 24.0 {
            zones.drag_rects.push(to_px(top_strip));
        }
        win_glass::set_window_drag_hit_zones(zones);
    }

    if !collapsed && !moving {
        settings.sidebar_width = response.response.rect.width().round();
    }
    if toggle {
        settings.sidebar_collapsed = !collapsed;
    }
    clicked
}

/// The Tahoe continuous-squircle pill behind the active page. Glides smoothly across pages.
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
    let (lead, follow) = (0.14, 0.28);
    let (top_time, bottom_time) = if down { (follow, lead) } else { (lead, follow) };
    let mut rect = row;
    rect.min.y = list_top + motion::glide(ctx, top_id, top, top_time);
    rect.max.y = list_top + motion::glide(ctx, bottom_id, bottom, bottom_time);
    let (active_fill, _, _) = palette.sidebar_pill_colors();
    let pts = theme::squircle_points(rect, 8.0);
    if pts.len() >= 3 {
        Shape::convex_polygon(pts, active_fill, Stroke::NONE)
    } else {
        Shape::rect_filled(rect, 8.0, active_fill)
    }
}

fn brand(ui: &mut Ui, palette: Palette, names: f32, audio: &Audio) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    let mark = Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(17.0, 17.0));
    icons::paint_logo(ui.painter(), mark, palette.accent, audio.meter());
    if names > 0.0 {
        ui.painter().text(
            pos2(rect.left() + 38.0, rect.center().y),
            Align2::LEFT_CENTER,
            "EssentialKit",
            theme::strong(15.5),
            palette.text.gamma_multiply(names),
        );
    }
}

fn collapsible_header(
    ui: &mut Ui,
    palette: Palette,
    title: &str,
    a11y_label: &str,
    is_open: bool,
    has_active_inside: bool,
    names: f32,
) -> (bool, Rect) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEADER_HEIGHT), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_open, a11y_label));
    let hovered = response.hovered() || response.has_focus();
    let fg = if hovered {
        palette.text.gamma_multiply(names * 0.9)
    } else {
        palette.muted.gamma_multiply(names * 0.85)
    };
    let text_pos = pos2(rect.left() + 10.0, rect.center().y + 1.0);
    let text_rect =
        ui.painter().text(text_pos, Align2::LEFT_CENTER, title, theme::strong(10.0), fg);
    if has_active_inside {
        ui.painter().circle_filled(
            pos2(text_rect.right() + 7.0, rect.center().y + 1.0),
            2.5,
            palette.accent,
        );
    }
    let chev =
        Rect::from_center_size(pos2(rect.right() - 12.0, rect.center().y + 1.0), vec2(9.0, 9.0));
    let sym = if is_open { SfSymbol::ChevronDown } else { SfSymbol::ChevronRight };
    paint_sf(ui.painter(), sym, chev, fg);
    let clicked = response.on_hover_cursor(CursorIcon::PointingHand).clicked();
    (clicked, rect)
}

fn hairline(ui: &mut Ui, palette: Palette, height: f32, compact: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let half = if compact { 9.0 } else { (rect.width() * 0.5 - 10.0).max(8.0) };
    let cx = rect.center().x;
    ui.painter().hline((cx - half)..=(cx + half), rect.center().y, Stroke::new(1.0, palette.line));
}

fn sub_hairline(ui: &mut Ui, palette: Palette) {
    let (rect, _) =
        ui.allocate_exact_size(vec2(ui.available_width(), SUB_DIVIDER_HEIGHT), Sense::hover());
    let x0 = rect.left() + 12.0;
    let x1 = (rect.right() - 12.0).max(x0);
    ui.painter().hline(
        x0..=x1,
        rect.center().y,
        Stroke::new(1.0, palette.line.gamma_multiply(0.45)),
    );
}

fn nav_row(ui: &mut Ui, palette: Palette, module: Module, selected: bool, names: f32) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let painter = ui.painter();

    if !selected || response.has_focus() {
        let (_, _, hover_fill) = palette.sidebar_pill_colors();
        let light = response.ctx.animate_bool(response.id.with("hover"), response.hovered());
        if light > 0.0 && !selected {
            theme::paint_squircle_filled(painter, rect, 8.0, hover_fill.gamma_multiply(light));
        }
        if response.has_focus() {
            theme::paint_squircle_stroke(painter, rect, 8.0, Stroke::new(1.0, palette.accent));
        }
    }

    let (_, active_fg, _) = palette.sidebar_pill_colors();
    let bright = selected || response.hovered();
    let (icon_color, text_color) = if selected {
        (active_fg, active_fg)
    } else if bright {
        (palette.text, palette.text)
    } else {
        (palette.muted, palette.muted)
    };
    let icon = Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(15.5, 15.5));
    icons::paint(painter, icon, module, icon_color);

    if names > 0.0 {
        let font = if selected { theme::strong(13.0) } else { FontId::proportional(13.0) };
        painter.text(
            pos2(rect.left() + 38.0, rect.center().y),
            Align2::LEFT_CENTER,
            module.title(),
            font,
            text_color.gamma_multiply(names),
        );
    }

    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, module.title()));
    let hint =
        format!("{}{}\n{}", module.title(), keys(ui, Command::page(module)), module.summary());
    response.on_hover_text(hint)
}

fn collapse_button(ui: &mut Ui, palette: Palette, collapsed: bool, names: f32) -> (bool, Rect) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let label = if collapsed { "Expand sidebar" } else { "Collapse sidebar" };
    glass::row(ui.painter(), palette, rect, &response, false);
    let color = if response.hovered() { palette.text } else { palette.muted };
    let icon = Rect::from_center_size(pos2(rect.left() + 19.0, rect.center().y), vec2(15.5, 15.5));
    paint_sf(ui.painter(), SfSymbol::SidebarLeft, icon, color);
    if names > 0.0 {
        ui.painter().text(
            pos2(rect.left() + 38.0, rect.center().y),
            Align2::LEFT_CENTER,
            "Collapse",
            FontId::proportional(13.0),
            color.gamma_multiply(names),
        );
    }
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    let clicked =
        response.on_hover_text(format!("{label}{}", keys(ui, Command::Sidebar))).clicked();
    (clicked, rect)
}

fn keys(ui: &Ui, command: Command) -> String {
    let keys = shortcuts::text(ui.ctx(), command);
    if keys.is_empty() { keys } else { format!(" ({keys})") }
}
