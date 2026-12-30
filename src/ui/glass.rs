//! macOS 26 Tahoe Liquid Glass surfaces & canvas backdrop (matching OpenSound & OpenExplorer).
//!
//! When running inside a native OpenGL `eframe` window, floating sidebars refract the
//! hardware-mipmapped desktop/behind-window scene (`GlassBackdrop::Wallpaper`) and in-window
//! cards/bars refract the live framebuffer (`GlassBackdrop::Framebuffer`) using NyanWM v4.1
//! GLSL 330 Core optics (`liquid_glass_gl`). In software or headless test runs, panels fall
//! back seamlessly to Apple continuous-curvature squircles (`theme::paint_squircle_*`).

use eframe::egui::{
    CentralPanel, Color32, CornerRadius, Frame, Id, InnerResponse, Margin, Mesh, Panel, Pos2, Rect,
    Shape, Stroke, StrokeKind, Ui,
    epaint::{PathShape, PathStroke, RectShape},
    lerp, pos2, vec2,
};

use super::{
    liquid_glass_gl::{self, GlassDrawParams},
    motion,
    theme::{self, Palette},
};

/// Corner radius of a panel or card.
pub const RADIUS: u8 = 16;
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

/// Fills the window behind every panel with OpenExplorer's subtle wallpaper-tinted
/// macOS 26 Tahoe canvas background and a soft audio-reactive ambient glow.
pub fn backdrop(ui: &Ui, palette: Palette, _page: usize, level: f32) {
    let area = ui.ctx().content_rect();
    let painter = ui.painter().with_clip_rect(area);
    let base =
        palette.canvas_bg(liquid_glass_gl::glass_enabled(), liquid_glass_gl::wallpaper_avg_srgb());
    painter.rect_filled(area, CornerRadius::ZERO, base);

    // Subtle top ambient sheen that breathes softly with audio playback.
    let strength = (0.04 + level * 0.05).clamp(0.0, 0.14);
    let glow_col = if palette.dark {
        palette.accent.gamma_multiply(strength)
    } else {
        Color32::from_white_alpha((strength * 255.0) as u8)
    };
    let top_h = (area.height() * 0.35).max(80.0);
    let mut mesh = Mesh::default();
    let r = Rect::from_min_size(area.min, vec2(area.width(), top_h));
    mesh.colored_vertex(r.left_top(), glow_col);
    mesh.colored_vertex(r.right_top(), glow_col);
    mesh.colored_vertex(r.right_bottom(), Color32::TRANSPARENT);
    mesh.colored_vertex(r.left_bottom(), Color32::TRANSPARENT);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(mesh));
}

/// The sheets of one pass over the window.
type Marks = (u64, Vec<Rect>);

/// Notes where a sheet is. Tests check that they line up.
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

/// A software Apple-squircle glass sheet (used when GPU Liquid Glass is off or headless).
fn sheet(rect: Rect, palette: Palette) -> Shape {
    let radius = f32::from(RADIUS).min(rect.height() / 2.0);
    Shape::Vec(vec![
        RectShape::filled(rect, CornerRadius::same(RADIUS), palette.surface).into(),
        Shape::mesh(shine(rect.shrink(0.5), radius, palette.shine)),
        edge(rect.shrink(0.5), radius - 0.5, 1.0, palette.edge),
    ])
}

/// Paints a macOS 26 Tahoe panel using GPU Liquid Glass when active, otherwise squircle glass.
fn paint_tahoe_panel(painter: &eframe::egui::Painter, rect: Rect, palette: Palette, sidebar: bool) {
    if !rect.is_positive() {
        return;
    }
    let radius = f32::from(RADIUS).min(rect.height() * 0.5);
    if liquid_glass_gl::is_gpu_enabled() {
        let opacity = liquid_glass_gl::glass_opacity();
        let tint = if palette.dark {
            Color32::from_rgb(0x28, 0x28, 0x2A)
        } else {
            Color32::from_rgb(0xFA, 0xFA, 0xFC)
        };
        let params = if sidebar {
            GlassDrawParams::sidebar(radius, palette.dark, opacity, tint)
        } else {
            GlassDrawParams::overlay(radius, palette.dark, (opacity + 0.08).min(0.95), tint, false)
        };
        liquid_glass_gl::paint_gpu_liquid_glass_panel(painter, rect, params);
    } else {
        theme::paint_squircle_filled(painter, rect, radius, palette.surface);
        painter.add(Shape::mesh(shine(rect.shrink(0.5), radius, palette.shine)));
        theme::paint_squircle_stroke(painter, rect, radius, Stroke::new(1.0, palette.edge));
    }
}

/// Light that falls on the upper part of a rounded rectangle.
fn shine(rect: Rect, radius: f32, color: Color32) -> Mesh {
    const STEPS: u32 = 10;
    let depth = (rect.height() * 0.5).clamp(radius, 90.0).min(rect.height() - radius).max(1.0);
    let mut mesh = Mesh::default();
    for step in 0..=STEPS {
        let share = (step as f32 / STEPS as f32).powi(2);
        let y = depth * share;
        let inset = if y < radius {
            radius - (radius * radius - (radius - y) * (radius - y)).max(0.0).sqrt()
        } else {
            0.0
        };
        let color = color.gamma_multiply((1.0 - share).powi(2));
        mesh.colored_vertex(pos2(rect.left() + inset, rect.top() + y), color);
        mesh.colored_vertex(pos2(rect.right() - inset, rect.top() + y), color);
        if step > 0 {
            let last = step * 2;
            mesh.add_triangle(last - 2, last - 1, last);
            mesh.add_triangle(last - 1, last + 1, last);
        }
    }
    mesh
}

fn edge(rect: Rect, radius: f32, width: f32, color: Color32) -> Shape {
    const STEPS: usize = 8;
    let radius = radius.max(0.0);
    let mut points = Vec::with_capacity(4 * (STEPS + 1));
    for (corner, center) in [
        rect.right_bottom() + vec2(-radius, -radius),
        rect.left_bottom() + vec2(radius, -radius),
        rect.left_top() + vec2(radius, radius),
        rect.right_top() + vec2(-radius, radius),
    ]
    .into_iter()
    .enumerate()
    {
        for step in 0..=STEPS {
            let quarter = corner as f32 + step as f32 / STEPS as f32;
            let angle = quarter * std::f32::consts::FRAC_PI_2;
            points.push(center + vec2(angle.cos(), angle.sin()) * radius);
        }
    }
    let points = subdivided(&points, 60.0);
    let stroke = PathStroke::new_uv(width, move |_, at| {
        let x = (at.x - rect.left()) / rect.width().max(1.0);
        let y = (at.y - rect.top()) / rect.height().max(1.0);
        let diagonal = (x + y) / 2.0;
        let lit = (1.0 - diagonal / 0.55).max((diagonal - 0.7) / 0.3 * 0.55).clamp(0.0, 1.0);
        color.gamma_multiply(lerp(0.28..=1.0, lit))
    });
    PathShape::closed_line(points, stroke).into()
}

fn subdivided(points: &[Pos2], longest: f32) -> Vec<Pos2> {
    let mut all = Vec::with_capacity(points.len() * 2);
    for (index, &from) in points.iter().enumerate() {
        let to = points[(index + 1) % points.len()];
        let parts = ((to - from).length() / longest).ceil().clamp(1.0, 64.0) as usize;
        if (to - from).length() < 0.01 {
            continue;
        }
        all.extend((0..parts).map(|part| from + (to - from) * (part as f32 / parts as f32)));
    }
    all
}

/// Puts contents on a sheet of glass that is as tall as they are.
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
    ui.painter().set(place, sheet(rect, palette));
    shown
}

/// A bar across the page, for a notice or the progress of some work.
pub fn bar(ui: &mut Ui, palette: Palette, panel: Panel, contents: impl FnOnce(&mut Ui)) {
    let around = Frame::new().outer_margin(Margin::same(GAP));
    panel.resizable(false).show_separator_line(false).frame(around).show(ui, |ui| {
        let id = ui.scope_id().with("bar");
        ui.multiply_opacity(motion::appear(ui.ctx(), id, 0.25));
        show(ui, palette, Margin::symmetric(14, 8), |ui| {
            ui.set_width(ui.available_width());
            contents(ui);
        });
    });
}

/// Puts Tahoe Liquid Glass behind the floating sidebar (refract desktop wallpaper/windows).
pub fn behind_sidebar(ui: &Ui, palette: Palette, margin: impl Into<Margin>) -> Rect {
    let rect = ui.max_rect() + margin.into();
    mark(ui, rect);
    let painter = ui.painter().with_clip_rect(rect.expand(4.0));
    paint_tahoe_panel(&painter, rect, palette, true);
    rect
}

/// Puts glass behind a whole side or central panel. Call it first inside a panel whose
/// frame has this inner margin and no fill.
pub fn behind(ui: &Ui, palette: Palette, margin: impl Into<Margin>) {
    let rect = ui.max_rect() + margin.into();
    mark(ui, rect);
    let painter = ui.painter().with_clip_rect(rect.expand(2.0));
    paint_tahoe_panel(&painter, rect, palette, false);
}

/// The sheet that takes the room the side panels leave, with a gap around it.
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
pub fn steps(painter: &eframe::egui::Painter, palette: Palette, center: Pos2, along: f32) {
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
    painter: &eframe::egui::Painter,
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
pub fn marker(painter: &eframe::egui::Painter, palette: Palette, rect: Rect) {
    let height = (rect.height() - 14.0).max(8.0);
    let center = pos2(rect.left() + 3.0, rect.center().y);
    painter.rect_filled(Rect::from_center_size(center, vec2(3.0, height)), 1.5, palette.accent);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meshes_are_whole_at_any_size() {
        for (width, height) in [(600.0, 400.0), (40.0, 20.0), (3.0, 3.0), (0.0, 0.0)] {
            let rect = Rect::from_min_size(pos2(5.0, 5.0), vec2(width, height));
            let mesh = shine(rect, f32::from(RADIUS).min(height / 2.0), Color32::WHITE);
            assert!(mesh.is_valid());
            assert!(mesh.vertices.iter().all(|v| v.pos.x.is_finite() && v.pos.y.is_finite()));
        }
    }
}
