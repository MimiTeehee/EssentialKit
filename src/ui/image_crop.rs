//! The window that crops and resizes the image of a folder, and the size fields
//! that the Image Manager shows as well.

use eframe::egui::{
    Align, Button, Color32, CursorIcon, DragValue, Key, Label, Layout, Mesh, Painter, Pos2, Rect,
    Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, TextureHandle, Ui, Vec2,
    WidgetInfo, pos2, vec2,
};

use super::{
    image_icons::{Icon, icon_button, lock_button},
    image_layouts,
    image_previews::Shown,
    theme::Palette,
    widgets::{DIALOG_MARGIN, dialog, primary_button, section_title},
};
use crate::core::image_fit::{Crop, Fit, FitEditor, Grip, MAX_SIDE};

const CANVAS: Vec2 = vec2(460.0, 300.0);
/// Small artwork is enlarged this much at most.
const ZOOM: f32 = 8.0;
/// Between the image and the edge of the canvas, so that the handles fit.
const MARGIN: f32 = 14.0;
/// How close to an edge the pointer has to be.
const REACH: f32 = 9.0;

/// The open window.
pub struct CropWindow {
    /// The folders that get the result. `None` is the kit itself.
    pub folders: Vec<Option<i64>>,
    pub image: i64,
    editor: FitEditor,
    /// What is being dragged, and how the crop was before.
    drag: Option<(Grip, Crop, Pos2)>,
    /// Shows the crop in numbers.
    exact: bool,
}

pub enum Outcome {
    Open,
    Cancelled,
    Done(Fit),
}

impl CropWindow {
    /// `editor` is for the first folder. The others get the same result.
    pub fn new(folders: Vec<Option<i64>>, image: i64, editor: FitEditor) -> Self {
        Self { folders, image, editor, drag: None, exact: false }
    }

    pub fn show(
        &mut self,
        ui: &Ui,
        palette: Palette,
        name: &str,
        texture: Option<&TextureHandle>,
    ) -> Outcome {
        let mut outcome = Outcome::Open;
        let modal = dialog("crop_image", palette).show(ui.ctx(), |ui| {
            let room = ui.ctx().content_rect().size() - vec2(90.0, 330.0);
            let canvas = CANVAS.min(room.max(vec2(320.0, 120.0)));
            ui.set_width(canvas.x);
            ui.horizontal(|ui| {
                section_title(ui, palette, "Crop & Resize");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, palette, Icon::Close, "Close").clicked() {
                        outcome = Outcome::Cancelled;
                    }
                    let mut about = name.to_owned();
                    if self.folders.len() > 1 {
                        about = format!("{name}, {} folders", self.folders.len());
                    }
                    let about = RichText::new(about).small().color(palette.muted);
                    ui.add(Label::new(about).truncate());
                });
            });
            divider(ui, palette);
            self.canvas(ui, palette, canvas, texture);
            ui.add_space(4.0);
            if let Some(layout) = image_layouts::tiles(ui, palette, self.editor.layout()) {
                self.editor.set_layout(layout);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                size_fields(ui, palette, &mut self.editor);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let [width, height] = self.editor.cut().crop.size();
                    let text = format!("crop {width} × {height}");
                    let text = RichText::new(text).small().color(palette.muted);
                    let button = ui.add(Button::new(text).frame(false));
                    if button.on_hover_text("Type the exact part of the image").clicked() {
                        self.exact = !self.exact;
                    }
                });
            });
            if self.exact {
                self.crop_fields(ui);
            }
            divider(ui, palette);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if primary_button(ui, palette, "Done").clicked() {
                    outcome = Outcome::Done(self.editor.fit());
                }
                if ui.button("Cancel").clicked() {
                    outcome = Outcome::Cancelled;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let hint = "Shows the whole image, at the size that the project sets.";
                    ui.add_enabled_ui(!self.editor.fit().is_default(), |ui| {
                        if ui.button("Start over").on_hover_text(hint).clicked() {
                            self.editor.set_crop(Crop::whole(self.editor.image()));
                            self.editor.set_automatic();
                        }
                    });
                });
            });
        });
        // Escape during a drag would close it by surprise otherwise.
        if modal.should_close() && self.drag.is_none() && matches!(outcome, Outcome::Open) {
            outcome = Outcome::Cancelled;
        }
        outcome
    }

    fn canvas(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        size: Vec2,
        texture: Option<&TextureHandle>,
    ) {
        let (well, response) = ui.allocate_exact_size(size, Sense::drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Crop area"));
        ui.painter().rect_filled(well, 12.0, palette.rail);
        let [width, height] = self.editor.image().map(|side| side.max(1) as f32);
        let inner = well.shrink(MARGIN).size();
        let zoom = (inner.x / width).min(inner.y / height).min(ZOOM);
        let shown = Rect::from_center_size(well.center(), vec2(width, height) * zoom);
        let on_screen = |crop: Crop| {
            let min = shown.min + vec2(crop.x as f32, crop.y as f32) * zoom;
            Rect::from_min_size(min, vec2(crop.width as f32, crop.height as f32) * zoom)
        };

        let current = self.editor.cut().crop;
        let space_or_middle = ui.input(|i| i.key_down(Key::Space) || i.pointer.middle_down());
        let grip_at = |at: Pos2| {
            if space_or_middle { Grip::Inside } else { grip(on_screen(current), at, shown, zoom) }
        };
        if response.hovered() {
            let scroll_y = ui.input_mut(|i| {
                let delta = i.smooth_scroll_delta.y;
                if delta.abs() > 0.01 {
                    i.smooth_scroll_delta.y = 0.0;
                }
                delta
            });
            if scroll_y.abs() > 0.01 {
                let [iw, ih] = self.editor.image();
                let factor = (1.0 - scroll_y * 0.0025).clamp(0.75, 1.35);
                let new_w = ((current.width as f32 * factor).round() as u32).clamp(16.min(iw), iw);
                let new_h = ((current.height as f32 * factor).round() as u32).clamp(16.min(ih), ih);
                let cx = current.x as f32 + current.width as f32 * 0.5;
                let cy = current.y as f32 + current.height as f32 * 0.5;
                let nx = (cx - new_w as f32 * 0.5)
                    .round()
                    .clamp(0.0, iw.saturating_sub(new_w) as f32) as u32;
                let ny = (cy - new_h as f32 * 0.5)
                    .round()
                    .clamp(0.0, ih.saturating_sub(new_h) as f32) as u32;
                self.editor.set_crop(Crop { x: nx, y: ny, width: new_w, height: new_h });
            }
        }
        if response.drag_started()
            && let Some(at) = ui.input(|input| input.pointer.press_origin())
        {
            self.drag = Some((grip_at(at), current, at));
        }
        if let (Some((grip, before, from)), Some(at)) = (self.drag, response.interact_pointer_pos())
        {
            let by = (at - from) / zoom;
            let by = [by.x.round() as i64, by.y.round() as i64];
            self.editor.set_crop(before.dragged(grip, by, self.editor.image()));
        }
        let held = self.drag.map(|(grip, ..)| grip);
        if !response.dragged() {
            self.drag = None;
        }
        if let Some(grip) = held.or_else(|| response.hover_pos().map(grip_at)) {
            ui.ctx().set_cursor_icon(cursor(grip));
        }

        let Some(texture) = texture else {
            let middle = Rect::from_center_size(well.center(), vec2(24.0, 24.0));
            eframe::egui::Spinner::new().paint_at(ui, middle);
            return;
        };
        let painter = ui.painter();
        checkerboard(painter, palette, shown);
        painter.image(texture.id(), shown, Shown::FULL, Color32::WHITE);
        let crop = on_screen(self.editor.cut().crop);
        let shade = Color32::from_black_alpha(150);
        for rect in [
            Rect::from_min_max(shown.min, pos2(shown.right(), crop.top())),
            Rect::from_min_max(pos2(shown.left(), crop.bottom()), shown.max),
            Rect::from_min_max(pos2(shown.left(), crop.top()), crop.left_bottom()),
            Rect::from_min_max(crop.right_top(), pos2(shown.right(), crop.bottom())),
        ] {
            painter.rect_filled(rect, 0.0, shade);
        }
        painter.rect_stroke(crop, 0.0, Stroke::new(1.5, palette.accent), StrokeKind::Middle);
        for (x, y) in [(0, 0), (1, 0), (2, 0), (0, 1), (2, 1), (0, 2), (1, 2), (2, 2)] {
            let at = crop.min + crop.size() * vec2(x as f32, y as f32) * 0.5;
            let handle = Rect::from_center_size(at, vec2(8.0, 8.0));
            painter.rect_filled(handle, 2.0, palette.accent);
            let edge = Stroke::new(1.0, palette.on_accent);
            painter.rect_stroke(handle, 2.0, edge, StrokeKind::Inside);
        }
    }

    /// The crop in numbers, for exact work and for the keyboard.
    fn crop_fields(&mut self, ui: &mut Ui) {
        let [width, height] = self.editor.image();
        let mut crop = self.editor.cut().crop;
        let before = crop;
        ui.horizontal(|ui| {
            field(ui, "Left", &mut crop.x, 0, crop.width.abs_diff(width));
            field(ui, "Top", &mut crop.y, 0, crop.height.abs_diff(height));
            field(ui, "Width of the crop", &mut crop.width, 1, width - before.x);
            field(ui, "Height of the crop", &mut crop.height, 1, height - before.y);
        });
        if crop != before {
            self.editor.set_crop(crop);
        }
    }
}

/// A line across the whole window.
fn divider(ui: &mut Ui, palette: Palette) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
    let across = rect.expand2(vec2(DIALOG_MARGIN, 0.0)).x_range();
    let painter = ui.painter().with_clip_rect(rect.expand2(vec2(DIALOG_MARGIN, 0.0)));
    painter.hline(across, rect.center().y, Stroke::new(1.0, palette.line));
}

/// Shows where an image is see-through.
fn checkerboard(painter: &Painter, palette: Palette, rect: Rect) {
    const CELL: f32 = 7.0;
    let mut mesh = Mesh::default();
    let columns = (rect.width() / CELL).ceil() as u32;
    let rows = (rect.height() / CELL).ceil() as u32;
    for (column, row) in (0..rows).flat_map(|row| (0..columns).map(move |column| (column, row))) {
        if (column + row) % 2 == 0 {
            let min = rect.min + vec2(column as f32, row as f32) * CELL;
            let cell = Rect::from_min_size(min, vec2(CELL, CELL)).intersect(rect);
            mesh.add_colored_rect(cell, palette.raised);
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn grip(crop: Rect, at: Pos2, image: Rect, zoom: f32) -> Grip {
    // Leaves some of a small crop to move it by.
    let reach = vec2(REACH, REACH).min(crop.size() / 3.0);
    let side = |at: f32, low: f32, high: f32, reach: f32| -> i8 {
        if at < low - REACH || at > high + REACH {
            0
        } else if at <= low + reach {
            -1
        } else {
            i8::from(at >= high - reach)
        }
    };
    if !crop.expand(REACH).contains(at) {
        let pixel = (at.clamp(image.min, image.max) - image.min) / zoom;
        return Grip::New(pixel.x as u32, pixel.y as u32);
    }
    let across = side(at.x, crop.left(), crop.right(), reach.x);
    let down = side(at.y, crop.top(), crop.bottom(), reach.y);
    if (across, down) == (0, 0) { Grip::Inside } else { Grip::Edges(across, down) }
}

fn cursor(grip: Grip) -> CursorIcon {
    match grip {
        Grip::Inside => CursorIcon::Move,
        Grip::Edges(_, 0) => CursorIcon::ResizeHorizontal,
        Grip::Edges(0, _) => CursorIcon::ResizeVertical,
        Grip::Edges(across, down) if across == down => CursorIcon::ResizeNwSe,
        Grip::Edges(..) => CursorIcon::ResizeNeSw,
        Grip::New(..) => CursorIcon::Crosshair,
    }
}

/// A number. The label is next to it, or only for screen readers.
fn number(ui: &mut Ui, name: &str, value: &mut u32, from: u32, to: u32) -> Response {
    let response = ui.add(DragValue::new(value).range(from..=to.max(from)));
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_label(name));
    response
}

fn field(ui: &mut Ui, name: &str, value: &mut u32, from: u32, to: u32) {
    // The heading of the pair is enough for the eye.
    ui.label(RichText::new(name.split(' ').next().unwrap_or(name)).small());
    number(ui, name, value, from, to);
}

/// Width and height in FL Studio. Returns whether one of them is being changed
/// right now.
pub fn size_fields(ui: &mut Ui, palette: Palette, editor: &mut FitEditor) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        let quiet = |text: &str| RichText::new(text).color(palette.muted);
        let [mut width, mut height] = editor.cut().size;
        let across = number(ui, "Width", &mut width, 1, MAX_SIDE).on_hover_text("Width");
        if across.changed() {
            editor.set_width(width);
        }
        ui.label(quiet("×"));
        let down = number(ui, "Height", &mut height, 1, MAX_SIDE).on_hover_text("Height");
        if down.changed() {
            editor.set_height(height);
        }
        ui.label(quiet("px"));
        if lock_button(ui, palette, editor.is_locked()).clicked() {
            editor.set_locked(!editor.is_locked());
        }
        if !editor.is_automatic() {
            let hint = "Automatic size: the height that is set for all images of the project.";
            let reset = icon_button(ui, palette, Icon::Reset, "Automatic size");
            if reset.on_hover_text(hint).clicked() {
                editor.set_automatic();
            }
        }
        [across, down].iter().any(|field| field.dragged() || field.has_focus())
    })
    .inner
}
