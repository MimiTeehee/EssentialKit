//! The row of ready-made layouts for a folder's image, on every page that shows
//! one and in the crop window.

use eframe::egui::{
    Align2, CursorIcon, FontId, Rect, RichText, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, vec2,
};

use super::{
    image_icons::{Icon, icon_button},
    image_manager::Edit,
    theme::{self, Palette},
};
use crate::core::{
    gradient,
    image_layout::{Layout, WIDTH},
    library::Library,
};

const GAP: f32 = 6.0;
const NARROWEST: f32 = 48.0;
const WIDEST: f32 = 78.0;
const HEIGHT: f32 = 58.0;
/// Width of the widest layout in its tile.
const DRAWN: f32 = 38.0;

/// A tile for each layout. Returns the one that was clicked.
pub fn tiles(ui: &mut Ui, palette: Palette, current: Option<Layout>) -> Option<Layout> {
    let room = ui.available_width();
    let columns = (((room + GAP) / (NARROWEST + GAP)) as usize).clamp(1, Layout::ALL.len());
    let width = ((room + GAP) / columns as f32 - GAP).floor().clamp(20.0, WIDEST);
    let mut clicked = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        for row in Layout::ALL.chunks(columns) {
            ui.horizontal(|ui| {
                for &layout in row {
                    if tile(ui, palette, layout, current == Some(layout), width) {
                        clicked = Some(layout);
                    }
                }
            });
        }
    });
    clicked
}

fn tile(ui: &mut Ui, palette: Palette, layout: Layout, selected: bool, width: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click());
    let name = format!("Layout {}", layout.name());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &name));
    let near = response.hovered() || response.has_focus();
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, if near || selected { palette.raised } else { palette.rail });
    let edge = if near || selected { palette.accent } else { palette.line };
    let stroke = Stroke::new(if selected { 1.5 } else { 1.0 }, edge);
    painter.rect_stroke(rect, 10.0, stroke, StrokeKind::Inside);

    let color = if selected { palette.accent } else { palette.muted };
    let [across, down] = layout.size().map(|side| side as f32 * DRAWN / WIDTH as f32);
    let shape = Rect::from_center_size(rect.center_top() + vec2(0.0, 22.0), vec2(across, down));
    if layout == Layout::Whole {
        // The room there is, and an image of another shape inside it.
        painter.rect_stroke(shape, 2.0, Stroke::new(1.0, color), StrokeKind::Inside);
        let inside = Rect::from_center_size(shape.center(), Vec2::splat(down - 7.0));
        painter.rect_filled(inside, 1.0, color);
    } else {
        painter.rect_filled(shape, 2.0, color);
    }
    let text = if selected { palette.text } else { palette.muted };
    let at = rect.center_bottom() - vec2(0.0, 5.0);
    painter.text(at, Align2::CENTER_BOTTOM, layout.name(), FontId::proportional(11.5), text);

    let [across, down] = layout.size();
    let size = match layout {
        Layout::Whole => format!("At most {across} × {down} pixels in FL Studio."),
        _ => format!("{across} × {down} pixels in FL Studio."),
    };
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("{size}\n{}", layout.hint()))
        .clicked()
}

/// The layout of a folder's image, or of the one it will get.
pub(super) fn section(
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    folder: Option<i64>,
    edits: &mut Vec<Edit>,
) {
    let quiet = |text: String| RichText::new(text).small().color(palette.muted);
    let heading = |ui: &mut Ui, text: String| {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Layout").font(theme::strong(14.0)));
            ui.label(quiet(text));
        });
    };
    let new = library.image_layout();
    let Some((image, cut)) = library.placed(folder) else {
        heading(ui, "For the images that you add from now on".to_owned());
        if let Some(layout) = tiles(ui, palette, new) {
            // The same one again is back to the automatic size.
            edits.push(Edit::NewLayout((new != Some(layout)).then_some(layout)));
        }
        return;
    };
    if gradient::is_bar(&image.info.name) {
        return;
    }
    let [width, height] = cut.size;
    heading(ui, format!("{width} × {height} pixels in FL Studio"));
    let (size, fit) = (image.info.dimensions(), library.image_fit(folder));
    let current = Layout::of(fit, size);
    if let Some(layout) = tiles(ui, palette, current) {
        edits.push(Edit::Fit(folder, layout.fit(size, fit.crop)));
    }
    if width > cut.crop.width || height > cut.crop.height {
        let [width, height] = cut.crop.size();
        let text = format!(
            "Only {width} × {height} pixels of the image are used, so it is enlarged and can \
             look soft."
        );
        ui.label(quiet(text));
    }
    let folders = library.folders_for_layout();
    if let Some(layout) = current {
        let has = |folder: &Option<i64>| {
            library.placed(*folder).is_some_and(|(image, _)| {
                Layout::of(library.image_fit(*folder), image.info.dimensions()) == current
            })
        };
        if new != current || !folders.iter().all(has) {
            let text = match folders.len() {
                0 | 1 => format!("Use {} for new images too", layout.name()),
                count => format!("Use {} for all {count} images", layout.name()),
            };
            let hint = "For the kit and every folder, and for images that you add later. \
                        Sizes that you set by hand are replaced.";
            if ui.button(text).on_hover_text(hint).clicked() {
                edits.push(Edit::LayoutForAll(layout));
            }
        }
    }
    if let Some(new) = new {
        ui.horizontal(|ui| {
            ui.label(quiet(format!("New images get the layout {}.", new.name())));
            let reset = icon_button(ui, palette, Icon::Reset, "Automatic size for new images");
            if reset.on_hover_text("Automatic size for new images").clicked() {
                edits.push(Edit::NewLayout(None));
            }
        });
    }
}
