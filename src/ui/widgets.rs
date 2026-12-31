//! Building blocks shared by the pages.

use std::path::Path;

use eframe::egui::{
    Align, Button, Color32, ComboBox, CornerRadius, Frame, Id, IntoAtoms, LayerId, Layout, Margin,
    Modal, Order, Rect, Response, RichText, Role, ScrollArea, Sense, Shadow, Shape, Stroke, Ui,
    UiBuilder, WidgetInfo, vec2,
};

use super::{
    Action, PageContext, glass, motion,
    theme::{self, Palette},
};
use crate::{
    config::ImportSettings,
    core::{importer::ImportMode, library::Library, module::Module},
    utils::filesystem,
};

pub fn page_header(ui: &mut Ui, palette: Palette, module: Module) {
    page_row(ui, |ui| {
        ui.heading(module.title());
        // What is at the other end of the row keeps its place.
        let room = ui.available_width() - 170.0;
        if room > 160.0 {
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.set_max_width(room);
                let summary = RichText::new(module.summary()).color(palette.muted);
                ui.add(eframe::egui::Label::new(summary).truncate());
            });
        }
    });
}

/// The first row of a page, level with the heads of panels.
pub fn page_row(ui: &mut Ui, contents: impl FnOnce(&mut Ui)) {
    let size = vec2(ui.available_width(), glass::HEAD);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_min_size(size);
        contents(ui);
    });
}

/// The title in the head of a panel.
pub fn panel_title(text: &str, color: Color32) -> RichText {
    RichText::new(text.to_uppercase())
        .font(theme::strong(12.0))
        .extra_letter_spacing(1.6)
        .color(color)
}

/// A button in the head of a panel, which is only text.
pub fn head_button(text: &str) -> Button<'static> {
    Button::new(RichText::new(text).font(theme::strong(12.5))).frame(false)
}

/// A page that scrolls as a whole. The scroll bar is in the margin of the page,
/// so that it doesn't cover the edges of the cards.
pub fn page_scroll(ui: &mut Ui, id: &str, contents: impl FnOnce(&mut Ui)) {
    let room = ui.available_rect_before_wrap();
    let mut wide = room;
    wide.max.x += 10.0;
    ui.scope_builder(UiBuilder::new().max_rect(wide), |ui| {
        ScrollArea::vertical().id_salt(id).auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(room.width());
            contents(ui);
        });
    });
}

pub fn section_title(ui: &mut Ui, palette: Palette, text: &str) {
    ui.label(RichText::new(text).font(theme::strong(15.0)).color(palette.text));
}

pub fn card(ui: &mut Ui, palette: Palette, contents: impl FnOnce(&mut Ui)) {
    glass::show(ui, palette, Margin::same(18), |ui| {
        ui.set_width(ui.available_width());
        contents(ui);
    });
}

/// The one button on a page or window that moves the work forward.
pub fn primary_button(ui: &mut Ui, palette: Palette, text: &str) -> Response {
    let text = RichText::new(text).font(theme::strong(14.0)).color(palette.on_accent);
    let place = ui.painter().add(Shape::Noop);
    let response = ui.add(Button::new(text).fill(palette.accent));
    // Glows under the pointer.
    let light = ui.ctx().animate_bool(response.id.with("glow"), response.hovered());
    if light > 0.0 {
        let color = palette.accent.gamma_multiply(0.45 * light);
        let glow = Shadow { offset: [0, 2], blur: 18, spread: 1, color };
        ui.painter().set(place, glow.as_shape(response.rect, CornerRadius::same(10)));
    }
    response
}

/// Between the edge of a window and what is in it.
pub const DIALOG_MARGIN: f32 = 22.0;

/// What a window that covers the page looks like (used for non-modal fallback frames).
pub fn window_frame(palette: Palette) -> Frame {
    Frame::new()
        .fill(palette.window)
        .stroke(Stroke::new(1.0, palette.glass_border))
        .corner_radius(14)
        .shadow(Shadow {
            offset: [0, 12],
            blur: 40,
            spread: 0,
            color: Color32::from_black_alpha(110),
        })
        .inner_margin(DIALOG_MARGIN)
}

/// Tier 3 macOS 26 Tahoe Liquid Glass modal dialog (matching OpenSound `modals.rs`).
pub struct GlassModal {
    id: &'static str,
    palette: Palette,
    margin: Margin,
}

impl GlassModal {
    pub fn margin(mut self, margin: Margin) -> Self {
        self.margin = margin;
        self
    }

    pub fn show<R>(
        self,
        ctx: &eframe::egui::Context,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> eframe::egui::ModalResponse<R> {
        let scrim = if self.palette.dark {
            Color32::from_black_alpha(96)
        } else {
            Color32::from_black_alpha(58)
        };
        Modal::new(Id::unique(self.id)).backdrop_color(scrim).frame(Frame::NONE).show(ctx, |ui| {
            let bg = ui.painter().with_clip_rect(ui.ctx().content_rect());
            let slot = bg.add(Shape::Noop);
            let shown = Frame::new().inner_margin(self.margin).show(ui, contents);
            let rect = shown.response.rect;
            bg.set(slot, glass::overlay_shape(rect, self.palette, f32::from(glass::RADIUS)));
            shown.inner
        })
    }
}

/// A window that has to be answered before anything else.
pub fn dialog(id: &'static str, palette: Palette) -> GlassModal {
    GlassModal { id, palette, margin: Margin::same(DIALOG_MARGIN as i8) }
}

/// Follows the pointer while something is dragged.
pub fn drag_label(ui: &Ui, palette: Palette, text: String) {
    let ctx = ui.ctx();
    let Some(pointer) = ctx.pointer_latest_pos() else { return };
    let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("drag_label")));
    let galley = painter.layout_no_wrap(text, theme::strong(13.0), palette.on_accent);
    let rect = Rect::from_min_size(pointer + vec2(14.0, 6.0), galley.size() + vec2(16.0, 8.0));
    painter.rect_filled(rect, 11.0, palette.accent);
    painter.galley(rect.min + vec2(8.0, 4.0), galley, palette.on_accent);
}

/// A checkbox. Its corners are tighter than those of a button, which would turn
/// something this small into a circle.
pub fn checkbox<'a>(ui: &mut Ui, on: &'a mut bool, text: impl IntoAtoms<'a>) -> Response {
    // Not in a scope of its own, which would not move to the next line of a
    // toolbar that wraps.
    let before = ui.style().clone();
    let widgets = &mut ui.visuals_mut().widgets;
    for look in [
        &mut widgets.noninteractive,
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
    ] {
        look.corner_radius = CornerRadius::same(5);
    }
    let response = ui.checkbox(on, text);
    ui.set_style(before);
    response
}

/// A drop-down that screen readers can name.
pub fn combo(
    ui: &mut Ui,
    id: &str,
    label: &str,
    shown: &str,
    width: f32,
    contents: impl FnOnce(&mut Ui),
) -> Response {
    let response = ComboBox::from_id_salt(id)
        .width(width)
        .truncate()
        .selected_text(shown)
        .show_ui(ui, contents)
        .response;
    response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("{label}: {shown}")));
    response
}

/// One value of a drop-down. Returns whether the user picked it.
pub fn choice<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: &str) -> bool {
    ui.selectable_value(current, value, text).clicked()
}

/// Says why a place is empty and offers the way out of it.
pub fn empty_state(
    ui: &mut Ui,
    palette: Palette,
    title: &str,
    text: &str,
    actions: impl FnOnce(&mut Ui),
) {
    ui.add_space((ui.available_height() * 0.22).max(8.0));
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(260.0, 34.0), Sense::hover());
        let along = motion::since_page(ui.ctx(), 0.7);
        glass::steps(ui.painter(), palette, rect.center(), along);
        ui.add_space(6.0);
        ui.label(RichText::new(title).font(theme::strong(18.0)));
        ui.label(RichText::new(text).color(palette.muted));
        ui.add_space(6.0);
        // Centering a row needs its width, which is known from the last frame.
        let id = ui.scope_id().with(title);
        let width: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
        let size = vec2(ui.available_width(), 30.0);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
            let used = ui.scope(|ui| ui.horizontal(actions)).response.rect.width();
            if (used - width).abs() > 0.5 {
                ui.data_mut(|data| data.insert_temp(id, used));
                ui.ctx().request_repaint();
            }
        });
    });
}

pub fn import_menu(ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let text = RichText::new("Import").font(theme::strong(14.0)).color(palette.on_accent);
    ui.add_enabled_ui(!cx.busy, |ui| {
        let button = Button::new(text).fill(palette.accent);
        eframe::egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
            if ui.button("Files or ZIPs…").clicked() {
                cx.actions.push(Action::ChooseFiles);
                ui.close();
            }
            if ui.button("Folders…").clicked() {
                cx.actions.push(Action::ChooseFolders);
                ui.close();
            }
            let paste = Button::new("Paste copied files").shortcut_text("Ctrl+V");
            if ui.add(paste).clicked() {
                cx.actions.push(Action::Paste);
                ui.close();
            }
        });
    });
}

pub const EDIT_KIT: &str = "Opens a drumkit folder from your PC, also one that was not made in \
                            RUMBLE. The folder only changes when you save";

pub const SAVE_KIT: &str = "Shows what changes in the drumkit folder, and asks before it does";

/// What can be opened instead of the current project.
pub const OPEN: [(&str, Action); 3] = [
    ("Edit a drumkit…", Action::ChooseKit),
    ("New project…", Action::NewProject),
    ("Open project…", Action::ChooseProject),
];

pub fn project_menu(ui: &mut Ui, cx: &mut PageContext<'_>, library: &Library) {
    ui.menu_button("Project", |ui| {
        for (text, action) in OPEN.into_iter().chain([("Close project", Action::CloseProject)]) {
            if ui.button(text).clicked() {
                cx.actions.push(action);
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Show project folder").clicked() {
            open_folder(cx, library.folder());
            ui.close();
        }
        if let Some(kit) = library.edited()
            && ui.button("Show drumkit folder").clicked()
        {
            show_folder(cx, &kit.folder, "The drumkit folder is not there any more.");
            ui.close();
        }
    });
}

/// Opens a folder without making it if it is gone.
pub fn show_folder(cx: &mut PageContext<'_>, folder: &Path, gone: &str) {
    if folder.is_dir() {
        open_folder(cx, folder);
    } else {
        cx.actions.push(Action::Report(gone.to_owned()));
    }
}

pub fn open_folder(cx: &mut PageContext<'_>, folder: &Path) {
    if let Err(error) = filesystem::open_folder(folder) {
        tracing::error!(%error, path = %folder.display(), "could not open folder");
        cx.actions.push(Action::Report(format!("The folder could not be opened: {error}")));
    }
}

/// The choices an import offers. Also used for their defaults in Settings.
pub fn import_options(ui: &mut Ui, palette: Palette, options: &mut ImportSettings) {
    for (mode, title, text) in [
        (
            ImportMode::Reference,
            "Use the files where they are",
            "Nothing is copied. If you move or delete a file, the project can't find it.",
        ),
        (
            ImportMode::Copy,
            "Copy the files into the project",
            "Takes more disk space, but the project keeps working if the originals move.",
        ),
    ] {
        ui.radio_value(&mut options.mode, mode, title);
        ui.add_space(-8.0);
        let indent = Margin { left: 24, ..Margin::ZERO };
        Frame::new().inner_margin(indent).show(ui, |ui| {
            ui.label(RichText::new(text).small().color(palette.muted));
        });
    }
    ui.label("Your original files are never changed.");
    ui.add_space(4.0);
    checkbox(ui, &mut options.keep_folders, "Keep the original folder structure")
        .on_hover_text("Remembers each sample's folder. Copies are put in matching folders.");
    checkbox(ui, &mut options.suggest_categories, "Suggest categories from file and folder names")
        .on_hover_text("When off, everything goes to the category for uncategorized samples.");
}
