//! The glass look: panels you can see a soft, coloured backdrop through, lit
//! along the edge. Everything is a handful of triangles per panel, so it costs
//! the same as flat boxes and nothing has to be blurred while the app runs.

use eframe::egui::{
    CentralPanel, Color32, CornerRadius, Frame, Id, InnerResponse, Margin, Mesh, Panel, Pos2, Rect,
    Shape, Stroke, StrokeKind, Ui,
    epaint::{PathShape, PathStroke, RectShape},
    lerp, pos2, vec2,
};

use super::{motion, theme::Palette};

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

/// Cells of the backdrop across and down.
const COLUMNS: u32 = 48;
const ROWS: u32 = 30;

/// Fills the window behind every panel.
///
/// Two dark waves under a night sky. The waves and the lights move on when another
/// page opens. They grow with the sound that is playing, but never get brighter,
/// so text stays readable on them.
pub fn backdrop(ui: &Ui, palette: Palette, page: usize, level: f32) {
    let area = ui.ctx().content_rect();
    let painter = ui.painter().with_clip_rect(area);
    let size = area.width().max(area.height());
    let turned = motion::glide(ui.ctx(), Id::unique("backdrop"), page as f32 * 0.55, 0.7);
    let mut angles = [(3.95_f32, 0.62), (5.95, 0.55), (1.55, 0.6)].into_iter();
    let lights = palette.glows.map(|color| {
        let (angle, radius) = angles.next().unwrap_or_default();
        let (sin, cos) = (angle + turned).sin_cos();
        let at = area.center() + vec2(area.width() * cos * 0.6, area.height() * sin * 0.62);
        Light { at, radius: size * (radius + level * 0.12), color }
    });
    let swell = 1.0 + level * 0.35;
    for layer in [Layer::Sky, Layer::Far, Layer::Near] {
        painter.add(scene(area, palette, &lights, layer, turned, swell));
    }
}

/// A round patch of light that fades out smoothly.
struct Light {
    at: Pos2,
    radius: f32,
    color: Color32,
}

/// The parts of the backdrop, from back to front.
#[derive(Clone, Copy, PartialEq)]
enum Layer {
    Sky,
    Far,
    Near,
}

impl Layer {
    /// Where the layer starts at `across` the window, as a part of its height.
    fn top(self, across: f32, turned: f32, swell: f32) -> f32 {
        match self {
            Self::Sky => 0.0,
            Self::Far => 0.655 - 0.085 * swell * (across * 5.0 - 2.1 + turned).sin(),
            Self::Near => 0.675 - 0.085 * swell * (across * 4.6 - 2.3 + turned * 1.2).sin(),
        }
    }
}

/// One layer with all its lights in one mesh. Adding them up before rounding to
/// colours keeps dark tones free of bands.
fn scene(
    area: Rect,
    palette: Palette,
    lights: &[Light],
    layer: Layer,
    turned: f32,
    swell: f32,
) -> Mesh {
    let mut mesh = Mesh::default();
    let part = |color: Color32| [color.r(), color.g(), color.b()].map(f32::from);
    let mix = |color: &mut [f32; 3], with: [f32; 3], strength: f32| {
        for (channel, other) in color.iter_mut().zip(with) {
            *channel += (other - *channel) * strength;
        }
    };
    for row in 0..=ROWS {
        for column in 0..=COLUMNS {
            let across = column as f32 / COLUMNS as f32;
            let top = layer.top(across, turned, swell);
            let down = row as f32 / ROWS as f32;
            let height = lerp(top..=1.0, down);
            let at = area.min + area.size() * vec2(across, height);
            let mut color = part(palette.background);
            // Light along the crest that is gone a little further down.
            let crest = (1.0 - (height - top) / 0.09).clamp(0.0, 1.0).powi(2);
            match layer {
                Layer::Sky => {}
                Layer::Far => mix(&mut color, part(palette.crest), 0.2 + crest * 0.15),
                Layer::Near => {
                    mix(&mut color, part(palette.depth), 0.1 + 0.9 * down.powf(1.2));
                    mix(&mut color, part(palette.crest), crest * 0.5);
                }
            }
            for light in lights {
                let distance = ((at - light.at).length() / light.radius.max(1.0)).min(1.0);
                let strength = (1.0 - distance * distance).powi(2);
                let [r, g, b, a] = light.color.to_srgba_unmultiplied().map(f32::from);
                mix(&mut color, [r, g, b], strength * a / 255.0);
            }
            let [r, g, b] = color.map(|channel| channel.round() as u8);
            mesh.colored_vertex(at, Color32::from_rgb(r, g, b));
        }
    }
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let first = row * (COLUMNS + 1) + column;
            let below = first + COLUMNS + 1;
            mesh.add_triangle(first, first + 1, below);
            mesh.add_triangle(first + 1, below + 1, below);
        }
    }
    mesh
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

/// A sheet of glass: the tinted pane, a shine from above, and a bright edge
/// that catches the light at two corners.
fn sheet(rect: Rect, palette: Palette) -> Shape {
    let radius = f32::from(RADIUS).min(rect.height() / 2.0);
    Shape::Vec(vec![
        RectShape::filled(rect, CornerRadius::same(RADIUS), palette.surface).into(),
        Shape::mesh(shine(rect.shrink(0.5), radius, palette.shine)),
        // The thick, faint inner line reads as the rounded side of the glass.
        edge(rect.shrink(2.0), radius - 2.0, 3.0, palette.edge.gamma_multiply(0.22)),
        edge(rect.shrink(0.5), radius - 0.5, 1.0, palette.edge),
    ])
}

/// Light that falls on the upper part of a rounded rectangle.
fn shine(rect: Rect, radius: f32, color: Color32) -> Mesh {
    const STEPS: u32 = 10;
    let depth = (rect.height() * 0.5).clamp(radius, 90.0).min(rect.height() - radius).max(1.0);
    let mut mesh = Mesh::default();
    for step in 0..=STEPS {
        // More steps near the top, where the corners curve.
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

/// The outline of a rounded rectangle, bright at the top left and, less so, at
/// the bottom right.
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
    // Colours belong to the points, so long sides need some in between.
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
        // Points that fall together would give the line a kink.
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
    mark(ui, shown.response.rect);
    ui.painter().set(place, sheet(shown.response.rect, palette));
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

/// Puts glass behind a whole side panel. Call it first inside a panel whose
/// frame has this inner margin and no fill.
pub fn behind(ui: &Ui, palette: Palette, margin: impl Into<Margin>) {
    let rect = ui.max_rect() + margin.into();
    mark(ui, rect);
    ui.painter().with_clip_rect(rect.expand(1.0)).add(sheet(rect, palette));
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
        // The step that is just reached jumps a little.
        let jump = if along < 1.0 {
            (here * (1.0 - (along * 17.0 - step as f32 - 1.0) / 2.0)).clamp(0.0, 1.0) * 4.0
        } else {
            0.0
        };
        let rect = Rect::from_center_size(pos2(x, center.y - jump), size);
        // As in a step sequencer, every other beat has another shade.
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
        let light = [Light { at: pos2(0.0, 0.0), radius: 50.0, color: Color32::WHITE }];
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(100.0, 100.0));
        let palette = Palette::DARK;
        for turned in [0.0, 2.0, 5.5] {
            let [sky, far, near] = [Layer::Sky, Layer::Far, Layer::Near]
                .map(|layer| scene(area, palette, &light, layer, turned, 1.35));
            assert_eq!(sky.vertices[0].color, Color32::WHITE);
            assert_eq!(sky.vertices[sky.vertices.len() - 1].color, palette.background);
            assert_eq!(near.vertices[near.vertices.len() - 1].color, palette.depth);
            for mesh in [sky, far, near] {
                assert!(mesh.is_valid());
                assert!(mesh.vertices.iter().all(|vertex| area.contains(vertex.pos)));
            }
        }
    }
}
