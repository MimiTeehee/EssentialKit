//! Module icons, drawn as vectors so they stay sharp at every display scale.

use eframe::egui::{Color32, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};

use crate::core::module::Module;

/// Paints an icon on a 16 x 16 grid stretched over `rect`.
pub fn paint(painter: &Painter, rect: Rect, module: Module, color: Color32) {
    let unit = rect.width() / 16.0;
    let stroke = Stroke::new(1.4 * unit, color);
    let at = |x: f32, y: f32| rect.min + vec2(x, y) * unit;
    let area = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(at(x, y), vec2(w, h) * unit);
    let line = |points: &[(f32, f32)]| {
        let points: Vec<Pos2> = points.iter().map(|&(x, y)| at(x, y)).collect();
        painter.line(points, stroke);
    };
    let outline = |r: Rect| {
        painter.rect_stroke(r, unit, stroke, StrokeKind::Middle);
    };
    let fill = |r: Rect| {
        painter.rect_filled(r, unit * 0.6, color);
    };

    match module {
        Module::Dashboard => {
            // Four drum pads, one of them hit.
            fill(area(2.0, 2.0, 5.2, 5.2));
            outline(area(9.2, 2.4, 4.4, 4.4));
            outline(area(2.4, 9.2, 4.4, 4.4));
            outline(area(9.2, 9.2, 4.4, 4.4));
        }
        Module::Kit => {
            // Three columns.
            for x in [2.0, 6.4, 10.8] {
                outline(area(x, 3.0, 3.2, 10.0));
            }
        }
        Module::Library => {
            line(&[(3.0, 2.5), (3.0, 13.5)]);
            line(&[(6.5, 2.5), (6.5, 13.5)]);
            line(&[(9.5, 3.0), (13.0, 13.2)]);
        }
        Module::BulkRenamer => {
            // Text cursor beside lines of text.
            line(&[(2.0, 5.0), (8.0, 5.0)]);
            line(&[(2.0, 11.0), (8.0, 11.0)]);
            line(&[(12.0, 2.5), (12.0, 13.5)]);
            line(&[(10.4, 2.5), (13.6, 2.5)]);
            line(&[(10.4, 13.5), (13.6, 13.5)]);
        }
        Module::AudioPreview => {
            for (x, half) in [(2.0, 1.5), (5.0, 4.0), (8.0, 6.0), (11.0, 3.0), (14.0, 1.2)] {
                line(&[(x, 8.0 - half), (x, 8.0 + half)]);
            }
        }
        Module::FolderBuilder => {
            line(&[
                (2.0, 13.0),
                (2.0, 3.0),
                (6.5, 3.0),
                (8.0, 5.0),
                (14.0, 5.0),
                (14.0, 13.0),
                (2.0, 13.0),
            ]);
        }
        Module::ImageManager => {
            outline(area(2.0, 3.0, 12.0, 10.0));
            line(&[(3.0, 12.0), (6.5, 7.5), (9.0, 10.5), (10.8, 8.8), (13.2, 12.0)]);
            painter.circle_filled(at(10.8, 5.8), 1.1 * unit, color);
        }
        Module::NfoEditor => {
            for (y, knob) in [(4.0, 10.5), (8.0, 5.0), (12.0, 8.5)] {
                line(&[(2.0, y), (14.0, y)]);
                painter.circle_filled(at(knob, y), 1.8 * unit, color);
            }
        }
        Module::Templates => {
            outline(area(2.4, 5.4, 8.2, 8.2));
            line(&[(5.4, 2.4), (13.6, 2.4), (13.6, 10.6)]);
        }
        Module::ExportStudio => {
            line(&[(8.0, 10.0), (8.0, 2.0)]);
            line(&[(4.8, 5.2), (8.0, 2.0), (11.2, 5.2)]);
            line(&[(2.5, 9.5), (2.5, 13.5), (13.5, 13.5), (13.5, 9.5)]);
        }
        Module::Settings => {
            // A mixer knob.
            painter.circle_stroke(at(8.0, 8.0), 5.6 * unit, stroke);
            line(&[(8.0, 8.0), (11.2, 4.6)]);
        }
    }
}

/// The app mark: three level bars. While something plays they are a real meter:
/// `levels` holds how loud it is, from 0 to 1, or nothing for the mark at rest.
pub fn paint_logo(painter: &Painter, rect: Rect, color: Color32, levels: Option<[f32; 3]>) {
    let unit = rect.width() / 16.0;
    for (bar, (x, top)) in [(1.0, 8.0), (6.0, 2.0), (11.0, 5.5)].into_iter().enumerate() {
        let top = levels.map_or(top, |levels| 12.0 - 11.5 * levels[bar].clamp(0.0, 1.0));
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + x * unit, rect.top() + top * unit),
                pos2(rect.left() + (x + 3.6) * unit, rect.top() + 14.0 * unit),
            ),
            unit * 0.8,
            color,
        );
    }
}
