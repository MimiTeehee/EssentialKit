//! 1:1 OpenSound / OpenExplorer macOS 26 Tahoe 4-Tier Material System:
//!
//! - **Tier 0 (Window Canvas):** Flat ambient wallpaper-tinted Tahoe background (`backdrop`).
//! - **Tier 1 (Workspace Surfaces & Cards):** Crisp opaque Apple continuous squircles
//!   (`#262628` dark / `#FFFFFF` light) with a hairline `1px` border (`behind`, `main_sheet`,
//!   `show`). Zero blurry GPU readbacks on static workspace panes.
//! - **Tier 2 (Floating Wallpaper Liquid Glass):** Floating sidebar refracting the
//!   hardware-mipmapped desktop wallpaper (`behind_sidebar`, `GlassBackdrop::Wallpaper`).
//! - **Tier 3 (Floating Framebuffer Liquid Glass):** Floating notice/progress bars (`bar`),
//!   modal dialogs (`overlay_shape`), and floating zoom/transport capsules (`paint_pill`)
//!   refracting live framebuffer pixels (`GlassBackdrop::Framebuffer`). Never calls `mark`.

use eframe::egui::{
    CentralPanel, Color32, CornerRadius, Frame, Id, InnerResponse, Margin, Painter, Panel, Pos2,
    Rect, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::{
    liquid_glass_gl::{self, GlassDrawParams},
    motion,
    theme::{self, Palette},
};

/// Corner radius of a Tahoe panel, card, or floating overlay.
pub const RADIUS: u8 = 14;
/// Between two sheets, and from a sheet to the edge of the window.
pub const GAP: i8 = 12;
/// Between the edge of a sheet and what is on it.
pub const SHEET: Margin = Margin::symmetric(14, 12);
/// Heads and feet of panels that stand side by side are as high as each other,
/// so that their lines meet. The row with the title of a page is as high.
pub const HEAD: f32 = 46.0;
pub const FOOT: f32 = 66.0;
/// Corner radius of a row or tile inside a panel.
pub const ROW_RADIUS: f32 = 9.0;

/// Tier 0: Flat ambient wallpaper-tinted Tahoe canvas matching OpenSound & OpenExplorer.
pub fn backdrop(ui: &Ui, palette: Palette, _page: usize, _level: f32) {
    let area = ui.ctx().content_rect();
    let base =
        palette.canvas_bg(liquid_glass_gl::glass_enabled(), liquid_glass_gl::wallpaper_avg_srgb());
    ui.painter().with_clip_rect(area).rect_filled(area, CornerRadius::ZERO, base);
}

/// The sheets of one pass over the window.
type Marks = (u64, Vec<Rect>);

/// Notes where a Tier 1/2 sheet is. Layout tests verify alignment against these marks.
pub fn mark(ui: &Ui, rect: Rect) {
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|data| {
        let marks = data.get_temp_mut_or_default::<Marks>(Id::unique("sheets"));
        if marks.0 != pass {
            *marks = (pass, Vec::new());
        }
        marks.1.push(rect);
    });
}

/// The sheets that were drawn last.
pub fn sheets(ctx: &eframe::egui::Context) -> Vec<Rect> {
    ctx.data(|data| data.get_temp::<Marks>(Id::unique("sheets"))).unwrap_or_default().1
}

/// Tier 1: Opaque Apple continuous-curvature squircle surface with a crisp hairline stroke.
pub fn surface_shape(rect: Rect, palette: Palette) -> Shape {
    if !rect.is_positive() || rect.width() < 2.0 || rect.height() < 2.0 {
        return Shape::Noop;
    }
    let radius = f32::from(RADIUS).min(rect.height() * 0.5).min(rect.width() * 0.5);
    let mut shapes = Vec::with_capacity(3);
    if !palette.dark {
        let shadow_pts = theme::squircle_points(rect.translate(vec2(0.0, 1.0)), radius);
        if shadow_pts.len() >= 3 {
            shapes.push(Shape::convex_polygon(
                shadow_pts,
                Color32::from_black_alpha(10),
                Stroke::NONE,
            ));
        }
    }
    let fill_pts = theme::squircle_points(rect, radius);
    if fill_pts.len() >= 3 {
        shapes.push(Shape::convex_polygon(fill_pts, palette.surface, Stroke::NONE));
    }
    let stroke_pts = theme::squircle_points(rect.shrink(0.5), (radius - 0.5).max(0.0));
    if stroke_pts.len() >= 3 {
        shapes.push(Shape::closed_line(stroke_pts, Stroke::new(1.0, palette.surface_border)));
    }
    Shape::Vec(shapes)
}

/// Software fallback matching OpenSound's Tahoe squircle glass panel (2-layer shadow,
/// translucent tint fill, border stroke, and delicate top rim highlight).
fn software_glass_shape(rect: Rect, palette: Palette, radius: f32, elevated: bool) -> Shape {
    if !rect.is_positive() || rect.width() < 2.0 || rect.height() < 2.0 {
        return Shape::Noop;
    }
    let r = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    let mut shapes = Vec::with_capacity(6);
    if elevated {
        let (a1, a2) = if palette.dark { (56, 32) } else { (24, 14) };
        for (dy, expand, alpha) in [(5.0, 3.0, a2), (2.0, 0.5, a1)] {
            let sr = rect.expand(expand).translate(vec2(0.0, dy));
            let pts = theme::squircle_points(sr, r + expand * 0.5);
            if pts.len() >= 3 {
                shapes.push(Shape::convex_polygon(
                    pts,
                    Color32::from_black_alpha(alpha),
                    Stroke::NONE,
                ));
            }
        }
    }
    let fill_alpha = if palette.dark { 236 } else { 242 };
    let fill = Color32::from_rgba_unmultiplied(
        palette.glass_tint.r(),
        palette.glass_tint.g(),
        palette.glass_tint.b(),
        fill_alpha,
    );
    let fill_pts = theme::squircle_points(rect, r);
    if fill_pts.len() >= 3 {
        shapes.push(Shape::convex_polygon(fill_pts, fill, Stroke::NONE));
    }
    let border_pts = theme::squircle_points(rect.shrink(0.5), (r - 0.5).max(0.0));
    if border_pts.len() >= 3 {
        shapes.push(Shape::closed_line(border_pts, Stroke::new(1.0, palette.glass_border)));
    }
    if rect.height() >= 48.0 {
        let inset = theme::safe_glass_top_inset(rect.width(), r);
        if rect.left() + inset < rect.right() - inset {
            let hi = if palette.dark {
                Color32::from_white_alpha(26)
            } else {
                Color32::from_white_alpha(175)
            };
            shapes.push(Shape::line_segment(
                [
                    pos2(rect.left() + inset, rect.top() + 1.0),
                    pos2(rect.right() - inset, rect.top() + 1.0),
                ],
                Stroke::new(1.0, hi),
            ));
        }
    }
    Shape::Vec(shapes)
}

/// Tier 3: Floating GPU Liquid Glass overlay shape for modals & floating bars. Never calls `mark`.
pub fn overlay_shape(rect: Rect, palette: Palette, radius: f32) -> Shape {
    if !rect.is_positive() || rect.width() < 4.0 || rect.height() < 4.0 {
        return Shape::Noop;
    }
    let r = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    if liquid_glass_gl::is_gpu_enabled() {
        let opacity = liquid_glass_gl::glass_opacity().max(0.76);
        let params = GlassDrawParams::overlay(r, palette.dark, opacity, palette.glass_tint, true);
        liquid_glass_gl::gpu_liquid_glass_shape(rect, params)
    } else {
        software_glass_shape(rect, palette, r, true)
    }
}

/// Tier 3: Floating GPU Liquid Glass pill/capsule (zoom controls, transport pills, badges).
/// Never calls `mark`.
pub fn paint_pill(painter: &Painter, rect: Rect, palette: Palette, radius: f32) {
    if !rect.is_positive() || rect.width() < 4.0 || rect.height() < 4.0 {
        return;
    }
    let r = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    let expanded = rect.expand(18.0).intersect(painter.ctx().content_rect());
    let p = painter.with_clip_rect(expanded);
    if liquid_glass_gl::is_gpu_enabled() {
        let opacity = liquid_glass_gl::glass_opacity();
        let params = GlassDrawParams::pill(r, palette.dark, opacity, palette.glass_tint);
        liquid_glass_gl::paint_gpu_liquid_glass_panel(&p, rect, params);
    } else {
        p.add(software_glass_shape(rect, palette, r, true));
    }
}

/// Tier 1: Puts contents on a Tahoe content card as tall as its contents.
pub fn show<R>(
    ui: &mut Ui,
    palette: Palette,
    margin: impl Into<Margin>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    let place = ui.painter().add(Shape::Noop);
    let shown = Frame::new().inner_margin(margin).show(ui, contents);
    let rect = shown.response.rect;
    mark(ui, rect);
    ui.painter().set(place, surface_shape(rect, palette));
    shown
}

/// Tier 3: A floating Tahoe Liquid Glass bar across the page (notices, progress bars).
/// Does not call `mark` so it never interferes with workspace sheet alignment checks.
pub fn bar(ui: &mut Ui, palette: Palette, panel: Panel, contents: impl FnOnce(&mut Ui)) {
    let around = Frame::new().outer_margin(Margin::same(GAP));
    panel.resizable(false).show_separator_line(false).frame(around).show(ui, |ui| {
        let id = ui.scope_id().with("bar");
        ui.multiply_opacity(motion::appear(ui.ctx(), id, 0.25));
        let bg = ui.painter().with_clip_rect(ui.ctx().content_rect());
        let slot = bg.add(Shape::Noop);
        let shown = Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
        let rect = shown.response.rect;
        let r = f32::from(RADIUS).min(rect.height() * 0.5);
        bg.set(slot, overlay_shape(rect, palette, r));
    });
}

/// Tier 2: Floating Tahoe sidebar refracting the hardware-mipmapped desktop wallpaper.
pub fn behind_sidebar(ui: &Ui, palette: Palette, margin: impl Into<Margin>) -> Rect {
    let rect = ui.max_rect() + margin.into();
    mark(ui, rect);
    let clip = rect.expand(20.0).intersect(ui.ctx().content_rect());
    let painter = ui.painter().with_clip_rect(clip);
    let r = f32::from(RADIUS).min(rect.height() * 0.5);
    if liquid_glass_gl::is_gpu_enabled() {
        let opacity = liquid_glass_gl::glass_opacity();
        let params = GlassDrawParams::sidebar(r, palette.dark, opacity, palette.glass_tint);
        liquid_glass_gl::paint_gpu_liquid_glass_panel(&painter, rect, params);
    } else {
        painter.add(software_glass_shape(rect, palette, r, true));
    }
    rect
}

/// Tier 1: Solid Tahoe squircle surface behind a side or central workspace panel.
pub fn behind(ui: &Ui, palette: Palette, margin: impl Into<Margin>) {
    let rect = ui.max_rect() + margin.into();
    mark(ui, rect);
    let painter = ui.painter().with_clip_rect(rect.expand(2.0));
    painter.add(surface_shape(rect, palette));
}

/// Tier 1: Central workspace sheet filling the remaining area with a standard gap.
pub fn main_sheet<R>(
    ui: &mut Ui,
    palette: Palette,
    gap: Margin,
    contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let frame = Frame::new().outer_margin(gap).inner_margin(SHEET);
    CentralPanel::default()
        .frame(frame)
        .show(ui, |ui| {
            behind(ui, palette, SHEET);
            contents(ui)
        })
        .inner
}

/// Sixteen steps of a beat, the little picture on empty pages. `along` runs
/// from 0 to 1 and lights the steps from left to right.
pub fn steps(painter: &Painter, palette: Palette, center: Pos2, along: f32) {
    const BEAT: [bool; 16] = [
        true, false, false, true, false, false, true, false, false, false, true, false, true,
        false, false, false,
    ];
    let (size, gap) = (vec2(11.0, 22.0), 5.0);
    let width = 16.0 * size.x + 15.0 * gap;
    for (step, hit) in BEAT.into_iter().enumerate() {
        let x = center.x - width / 2.0 + size.x / 2.0 + step as f32 * (size.x + gap);
        let here = (along * 17.0 - step as f32).clamp(0.0, 1.0);
        let jump = if along < 1.0 {
            (here * (1.0 - (along * 17.0 - step as f32 - 1.0) / 2.0)).clamp(0.0, 1.0) * 4.0
        } else {
            0.0
        };
        let rect = Rect::from_center_size(pos2(x, center.y - jump), size);
        let rest = if step / 4 % 2 == 0 { palette.raised } else { palette.hover };
        painter.rect_filled(rect, 3.5, rest);
        if hit {
            painter.rect_filled(rect, 3.5, palette.accent.gamma_multiply(here));
        }
    }
}

/// How a row in a list looks when it is selected, pointed at or focused.
pub fn row(
    painter: &Painter,
    palette: Palette,
    rect: Rect,
    response: &eframe::egui::Response,
    selected: bool,
) {
    if selected {
        painter.rect_filled(rect, ROW_RADIUS, palette.raised);
    } else {
        let id = response.id.with("hover");
        let light = response.ctx.animate_bool(id, response.hovered());
        if light > 0.0 {
            painter.rect_filled(rect, ROW_RADIUS, palette.hover.gamma_multiply(light));
        }
    }
    if response.has_focus() {
        let stroke = Stroke::new(1.0, palette.accent);
        painter.rect_stroke(rect, ROW_RADIUS, stroke, StrokeKind::Inside);
    }
}

/// The bar in the accent colour at the start of the row that is open.
pub fn marker(painter: &Painter, palette: Palette, rect: Rect) {
    let height = (rect.height() - 14.0).max(8.0);
    let center = pos2(rect.left() + 3.0, rect.center().y);
    painter.rect_filled(Rect::from_center_size(center, vec2(3.0, height)), 1.5, palette.accent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tahoe_shapes_handle_degenerate_and_normal_rects() {
        for palette in [Palette::DARK, Palette::LIGHT] {
            for (width, height) in [(600.0, 400.0), (40.0, 20.0), (3.0, 3.0), (0.0, 0.0)] {
                let rect = Rect::from_min_size(pos2(5.0, 5.0), vec2(width, height));
                let _ = surface_shape(rect, palette);
                let _ = overlay_shape(rect, palette, f32::from(RADIUS));
                let inset = theme::safe_glass_top_inset(width, f32::from(RADIUS));
                assert!(inset.is_finite() && inset >= 0.0);
            }
        }
    }
}
