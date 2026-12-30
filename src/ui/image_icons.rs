//! Small icons for working with images, drawn as vectors, and the button that
//! holds one.

use eframe::egui::{
    Color32, CursorIcon, Painter, Pos2, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};

use super::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Close,
    /// Four corners around a square.
    Crop,
    Lock,
    Unlocked,
    /// An arrow that goes back around.
    Reset,
}

/// Paints an icon on a 16 x 16 grid stretched over `rect`.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let unit = rect.width() / 16.0;
    let stroke = Stroke::new(1.4 * unit, color);
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * unit;
    let line = |points: &[(f32, f32)]| {
        let points: Vec<Pos2> = points.iter().map(|&(x, y)| at(x, y)).collect();
        painter.add(Shape::line(points, stroke));
    };
    // Part of a circle, in degrees from the right, clockwise.
    let arc = |x: f32, y: f32, radius: f32, from: f32, to: f32| {
        let points = (0..=20).map(|step| {
            let angle = (from + (to - from) * step as f32 / 20.0).to_radians();
            at(x + radius * angle.cos(), y + radius * angle.sin())
        });
        painter.add(Shape::line(points.collect(), stroke));
    };
    match icon {
        Icon::Close => {
            line(&[(4.0, 4.0), (12.0, 12.0)]);
            line(&[(12.0, 4.0), (4.0, 12.0)]);
        }
        Icon::Crop => {
            for (x, y) in [(2.0, 2.0), (14.0, 2.0), (2.0, 14.0), (14.0, 14.0)] {
                let inward = |side: f32| if side < 8.0 { side + 3.0 } else { side - 3.0 };
                line(&[(inward(x), y), (x, y), (x, inward(y))]);
            }
            let middle = Rect::from_min_max(at(5.5, 5.5), at(10.5, 10.5));
            painter.rect_stroke(middle, unit, stroke, StrokeKind::Middle);
        }
        Icon::Lock | Icon::Unlocked => {
            let body = Rect::from_min_max(at(3.0, 7.5), at(13.0, 14.0));
            painter.rect_stroke(body, unit * 1.5, stroke, StrokeKind::Middle);
            arc(8.0, 5.0, 2.8, 180.0, 360.0);
            line(&[(5.2, 5.0), (5.2, 7.5)]);
            if icon == Icon::Lock {
                line(&[(10.8, 5.0), (10.8, 7.5)]);
            }
        }
        Icon::Reset => {
            arc(8.0, 8.5, 5.2, -140.0, 160.0);
            line(&[(3.6, 2.2), (3.8, 5.4), (7.0, 5.2)]);
        }
    }
}

/// A button without a frame. `name` is what screen readers say.
pub fn icon_button(ui: &mut Ui, palette: Palette, icon: Icon, name: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
    let lit = response.hovered() || response.has_focus();
    if lit {
        ui.painter().rect_filled(rect, 7.0, palette.raised);
    }
    let color = if lit { palette.text } else { palette.muted };
    paint(ui.painter(), rect.shrink(5.0), icon, color);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// The padlock that keeps width and height in proportion.
pub fn lock_button(ui: &mut Ui, palette: Palette, locked: bool) -> Response {
    let side = ui.spacing().interact_size.y.max(26.0);
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), locked, "Lock ratio")
    });
    let lit = response.hovered() || response.has_focus();
    let (fill, line, icon, color) = if locked {
        let fill = palette.accent.gamma_multiply(if lit { 0.3 } else { 0.18 });
        (fill, palette.accent, Icon::Lock, palette.accent)
    } else {
        let fill = if lit { palette.raised } else { palette.hover };
        (fill, palette.line, Icon::Unlocked, palette.muted)
    };
    ui.painter().rect_filled(rect, 8.0, fill);
    ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0, line), StrokeKind::Inside);
    let place = Rect::from_center_size(pos2(rect.center().x, rect.center().y), vec2(14.0, 14.0));
    paint(ui.painter(), place, icon, color);
    let hint = if locked {
        "Width and height change together. Click to stretch freely."
    } else {
        "Width and height change on their own. Click to keep the shape."
    };
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint)
}
