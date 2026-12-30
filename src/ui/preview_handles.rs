//! The handles on the images of the FL Studio preview. They change how large an
//! image is in FL Studio: the one on the right its width, the one below its
//! height, and the one at the corner both, in the same shape.
//!
//! The size itself belongs to [`FitEditor`], as everywhere else.

use eframe::egui::{
    Align2, Color32, CursorIcon, FontId, Pos2, Rect, Role, Sense, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};

use super::theme::Palette;
use crate::core::{
    image_fit::{Fit, FitEditor, MAX_SIDE},
    library::Library,
};

const HANDLE: f32 = 9.0;
/// Around a handle, where it can be taken hold of.
const REACH: f32 = 3.0;
/// From the image to the middle of a handle.
const APART: f32 = 3.0;
/// An image can't be dragged smaller than this, or it would be hard to find.
const SMALLEST: f32 = 8.0;

/// The image of a selected folder, where it is drawn.
pub struct Resizable<'a> {
    pub folder: Option<i64>,
    pub name: &'a str,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Handle {
    Width,
    Height,
    Both,
}

impl Handle {
    const ALL: [Self; 3] = [Self::Width, Self::Height, Self::Both];

    fn place(self, image: Rect) -> Pos2 {
        let (right, bottom) = (image.right() + APART, image.bottom() + APART);
        match self {
            Self::Width => pos2(right, image.center().y),
            Self::Height => pos2(image.center().x, bottom),
            Self::Both => pos2(right, bottom),
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Width => "width",
            Self::Height => "height",
            Self::Both => "size",
        }
    }

    const fn cursor(self) -> CursorIcon {
        match self {
            Self::Width => CursorIcon::ResizeHorizontal,
            Self::Height => CursorIcon::ResizeVertical,
            Self::Both => CursorIcon::ResizeNwSe,
        }
    }

    /// How many times wider and higher an image of this size gets when the
    /// pointer has moved by `by` pixels.
    fn factors(self, size: Vec2, by: Vec2) -> Vec2 {
        match self {
            Self::Width => vec2(1.0 + by.x / size.x, 1.0),
            Self::Height => vec2(1.0, 1.0 + by.y / size.y),
            // As far as the pointer went along the diagonal.
            Self::Both => Vec2::splat(1.0 + size.dot(by) / size.length_sq()),
        }
    }
}

/// Images that are being resized.
pub struct Drag {
    handle: Handle,
    /// Whose handle it is.
    folder: Option<i64>,
    /// The scale of the preview, which stays until the end.
    pub zoom: f32,
    from: Pos2,
    /// How every selected image was before.
    before: Vec<(Option<i64>, FitEditor)>,
    now: Vec<(Option<i64>, FitEditor)>,
}

impl Drag {
    /// The size of the image of a folder, if it is one of those.
    pub fn size(&self, folder: Option<i64>) -> Option<Vec2> {
        let (_, editor) = self.now.iter().find(|(id, _)| *id == folder)?;
        Some(size_of(editor))
    }

    fn follow(&mut self, pointer: Pos2) {
        let by = (pointer - self.from) / self.zoom;
        let Some((_, held)) = self.before.iter().find(|(id, _)| *id == self.folder) else { return };
        let factors = self.handle.factors(size_of(held), by);
        self.now = self
            .before
            .iter()
            .map(|(folder, before)| (*folder, scaled(*before, self.handle, factors)))
            .collect();
    }
}

fn size_of(editor: &FitEditor) -> Vec2 {
    let [width, height] = editor.cut().size;
    vec2(width as f32, height as f32)
}

/// The same image, this many times wider and higher.
fn scaled(mut editor: FitEditor, handle: Handle, factors: Vec2) -> FitEditor {
    let size = size_of(&editor);
    // Already small ones may stay as they are.
    let smallest = SMALLEST / size.min_elem().max(1.0);
    let factors = factors.max(Vec2::splat(smallest.min(1.0)));
    let side = |length: f32| (length.round() as u32).clamp(1, MAX_SIDE);
    let (width, height) = (side(size.x * factors.x), side(size.y * factors.y));
    if (width, height) == (side(size.x), side(size.y)) {
        return editor;
    }
    match handle {
        // Keeps to the shape of the image by itself.
        Handle::Both if editor.is_locked() => {
            if size.x > size.y {
                editor.set_width(width);
            } else {
                editor.set_height(height);
            }
        }
        _ => {
            editor.set_locked(false);
            editor.set_width(width);
            editor.set_height(height);
        }
    }
    editor
}

fn editor(library: &Library, folder: Option<i64>) -> Option<FitEditor> {
    let image = library.image_of(folder)?.info.dimensions();
    Some(FitEditor::new(library.image_fit(folder), image, library.image_height()))
}

/// Draws the handles of all selected images, which are resized together.
/// Returns the new sizes once a drag is over.
pub fn show(
    ui: &Ui,
    drag: &mut Option<Drag>,
    images: &[Resizable<'_>],
    zoom: f32,
    library: &Library,
) -> Option<Vec<(Option<i64>, Fit)>> {
    let origin = ui.min_rect().min;
    let mut done = None;
    let mut held = false;
    for image in images {
        let mut shown = false;
        for handle in Handle::ALL {
            let place = Rect::from_center_size(handle.place(image.rect), Vec2::splat(HANDLE));
            let id = ui.scope_id().with(("handle", image.folder, handle.label()));
            let sense = Sense::click_and_drag();
            let response = ui.interact(place.expand(REACH), id, sense);
            response.widget_info(|| {
                let name = format!("Image {} of {}", handle.label(), image.name);
                WidgetInfo::labeled(Role::Splitter, true, name)
            });
            if response.drag_started()
                && let Some(pointer) = ui.input(|input| input.pointer.press_origin())
            {
                let before: Vec<_> = images
                    .iter()
                    .filter_map(|image| Some((image.folder, editor(library, image.folder)?)))
                    .collect();
                // Within the list, so that scrolling doesn't change the size.
                let from = pointer - origin.to_vec2();
                let now = before.clone();
                *drag = Some(Drag { handle, folder: image.folder, zoom, from, before, now });
            }
            let mine = drag
                .as_ref()
                .is_some_and(|drag| (drag.folder, drag.handle) == (image.folder, handle));
            if mine {
                held = true;
                if response.dragged()
                    && let (Some(drag), Some(pointer)) =
                        (drag.as_mut(), response.interact_pointer_pos())
                {
                    drag.follow(pointer - origin.to_vec2());
                    // The rows are placed before the handles.
                    ui.ctx().request_repaint();
                }
                if response.drag_stopped()
                    && let Some(drag) = drag.take()
                {
                    let pairs = drag.now.iter().zip(&drag.before);
                    let changed = pairs.filter(|((_, now), (_, before))| now.cut() != before.cut());
                    let fits: Vec<_> =
                        changed.map(|((folder, now), _)| (*folder, now.fit())).collect();
                    done = (!fits.is_empty()).then_some(fits);
                }
            }
            if response.double_clicked() {
                // Back to the size that the project gives it.
                let automatic = images.iter().filter_map(|image| {
                    let mut editor = editor(library, image.folder)?;
                    editor.set_automatic();
                    Some((image.folder, editor.fit()))
                });
                done = Some(automatic.collect());
            }
            let active = mine || response.hovered();
            if active {
                ui.ctx().set_cursor_icon(handle.cursor());
            }
            shown |= active;
            paint(ui, place, active);
            response.on_hover_text("Drag to resize. Double-click for the automatic size.");
        }
        if shown {
            label(ui, image.rect, zoom);
        }
    }
    // The folder is no longer selected, or its image is gone.
    if !held {
        *drag = None;
    }
    done
}

fn paint(ui: &Ui, place: Rect, active: bool) {
    let palette = Palette::DARK;
    let fill = if active { palette.text } else { palette.accent };
    ui.painter().rect_filled(place, 2.0, fill);
    let edge = Stroke::new(1.0, if active { palette.accent } else { palette.text });
    ui.painter().rect_stroke(place, 2.0, edge, StrokeKind::Inside);
}

/// The size in pixels, on the image.
fn label(ui: &Ui, image: Rect, zoom: f32) {
    let size = image.size() / zoom;
    let text = format!("{} × {}", size.x.round(), size.y.round());
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(text, FontId::proportional(11.0), Palette::DARK.text);
    let back = Align2::LEFT_TOP
        .anchor_size(image.right_top() + vec2(14.0, -2.0), galley.size() + vec2(10.0, 4.0));
    // Stays in view beside a wide image.
    let limit = ui.clip_rect().right() - back.width() - 4.0;
    let back = back.translate(vec2((limit - back.left()).min(0.0), 0.0));
    painter.rect_filled(back, 5.0, Color32::from_black_alpha(200));
    painter.galley(back.min + vec2(5.0, 2.0), galley, Palette::DARK.text);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dragged(handle: Handle, size: [u32; 2], by: Vec2) -> [u32; 2] {
        let editor = FitEditor::new(Fit::default(), size, None);
        scaled(editor, handle, handle.factors(size_of(&editor), by)).cut().size
    }

    #[test]
    fn each_handle_changes_its_own_sides() {
        assert_eq!(dragged(Handle::Width, [100, 50], vec2(20.0, 99.0)), [120, 50]);
        assert_eq!(dragged(Handle::Height, [100, 50], vec2(99.0, -10.0)), [100, 40]);
        assert_eq!(dragged(Handle::Both, [100, 50], vec2(100.0, 50.0)), [200, 100]);
        // Mostly sideways still keeps the shape.
        let [width, height] = dragged(Handle::Both, [100, 50], vec2(50.0, 0.0));
        assert_eq!((width, height), (140, 70));
    }

    #[test]
    fn sizes_have_limits() {
        assert_eq!(dragged(Handle::Both, [100, 50], vec2(-500.0, -500.0)), [16, 8]);
        assert_eq!(dragged(Handle::Height, [100, 50], vec2(0.0, 90_000.0)), [100, MAX_SIDE]);
        assert_eq!(dragged(Handle::Both, [100, 4], vec2(-90.0, 0.0)), [100, 4]);
        assert_eq!(dragged(Handle::Both, [100, 50], vec2(0.1, 0.1)), [100, 50]);
    }

    #[test]
    fn a_stretched_image_keeps_its_shape_at_the_corner() {
        let fit = Fit { size: Some([200, 20]), crop: None };
        let editor = FitEditor::new(fit, [100, 50], None);
        let bigger = scaled(editor, Handle::Both, Vec2::splat(1.5));
        assert_eq!(bigger.cut().size, [300, 30]);
        assert_eq!(bigger.fit().size, Some([300, 30]));
    }
}
