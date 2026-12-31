//! Building blocks shared by the pages.

use std::path::Path;

use eframe::egui::{
    Align, Align2, Button, Color32, ComboBox, CornerRadius, CursorIcon, FontId, Frame, Id, Key,
    LayerId, Layout, Margin, Modal, Order, Pos2, Rect, Response, RichText, Role, ScrollArea, Sense,
    Shadow, Shape, Stroke, Ui, UiBuilder, Vec2, WidgetInfo, vec2,
};

use super::{
    Action, PageContext, glass, motion,
    sf_svg::SfSymbol,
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

/// Authentic Apple macOS 26 Tahoe primary action button (vibrant Apple blue continuous squircle,
/// subtle elevation shadow, SF Pro Semibold white label, zero boxy egui border).
pub fn primary_button(ui: &mut Ui, palette: Palette, text: &str) -> Response {
    let enabled = ui.is_enabled();
    let font = theme::strong(13.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), palette.on_accent);
    let pad = vec2(14.0, 6.0);
    let size =
        vec2((galley.size().x + pad.x * 2.0).max(64.0), (galley.size().y + pad.y * 2.0).max(28.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, text));
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let radius = 8.0f32;
    let painter = ui.painter();
    if enabled {
        let light = ui.ctx().animate_bool(response.id.with("glow"), response.hovered());
        let sh_a = if palette.dark { 46 } else { 22 };
        theme::paint_squircle_filled(
            painter,
            rect.translate(vec2(0.0, 1.4)),
            radius,
            Color32::from_black_alpha(sh_a),
        );
        if light > 0.01 {
            let glow = Shadow {
                offset: [0, 2],
                blur: 14,
                spread: 0,
                color: palette.accent.gamma_multiply(0.32 * light),
            };
            painter.add(glow.as_shape(rect, CornerRadius::same(8)));
        }
        let fill = if response.is_pointer_button_down_on() {
            Color32::from_rgb(
                palette.accent.r().saturating_sub(14),
                palette.accent.g().saturating_sub(14),
                palette.accent.b().saturating_sub(14),
            )
        } else if response.hovered() {
            Color32::from_rgb(
                palette.accent.r().saturating_add(18),
                palette.accent.g().saturating_add(18),
                palette.accent.b().saturating_add(12),
            )
        } else {
            palette.accent
        };
        theme::paint_squircle_filled(painter, rect, radius, fill);
        if response.has_focus() {
            theme::paint_squircle_stroke(
                painter,
                rect.expand(1.5),
                radius + 1.0,
                Stroke::new(1.5, palette.text),
            );
        }
    } else {
        let fill = if palette.dark {
            Color32::from_white_alpha(18)
        } else {
            Color32::from_black_alpha(14)
        };
        theme::paint_squircle_filled(painter, rect, radius, fill);
    }

    let fg = if enabled { palette.on_accent } else { palette.muted };
    painter.text(rect.center(), Align2::CENTER_CENTER, text, font, fg);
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

fn paint_macos_check_box(
    ui: &Ui,
    box_rect: Rect,
    checked: bool,
    hovered: bool,
    focused: bool,
    enabled: bool,
    palette: Palette,
) {
    let painter = ui.painter();
    let r = 4.5f32;
    if checked {
        let fill = if !enabled {
            palette.accent.gamma_multiply(0.45)
        } else if hovered {
            Color32::from_rgb(
                palette.accent.r().saturating_add(18),
                palette.accent.g().saturating_add(18),
                palette.accent.b().saturating_add(12),
            )
        } else {
            palette.accent
        };
        theme::paint_squircle_filled(painter, box_rect, r, fill);
        theme::draw_sf(
            painter,
            SfSymbol::Checkmark,
            box_rect.shrink(2.2),
            10.5,
            if enabled { palette.on_accent } else { palette.on_accent.gamma_multiply(0.7) },
        );
    } else {
        let (fill, rim) = if palette.dark {
            (
                if hovered && enabled {
                    Color32::from_white_alpha(28)
                } else {
                    Color32::from_white_alpha(15)
                },
                if hovered && enabled {
                    Color32::from_white_alpha(70)
                } else {
                    Color32::from_white_alpha(44)
                },
            )
        } else {
            (
                if hovered && enabled {
                    Color32::from_black_alpha(14)
                } else {
                    Color32::from_black_alpha(7)
                },
                if hovered && enabled {
                    Color32::from_black_alpha(64)
                } else {
                    Color32::from_black_alpha(42)
                },
            )
        };
        theme::paint_squircle_filled(painter, box_rect, r, fill);
        theme::paint_squircle_stroke(painter, box_rect, r, Stroke::new(1.0, rim));
    }
    if focused {
        theme::paint_squircle_stroke(
            painter,
            box_rect.expand(1.5),
            r + 1.0,
            Stroke::new(1.5, palette.accent),
        );
    }
}

/// Authentic Apple macOS 26 Tahoe checkbox (16×16 continuous squircle with Apple blue fill
/// and crisp SF Symbol checkmark, full keyboard + accessibility support).
pub fn checkbox(ui: &mut Ui, on: &mut bool, text: impl AsRef<str>) -> Response {
    let label = text.as_ref();
    let palette = if ui.visuals().dark_mode { Palette::DARK } else { Palette::LIGHT };
    let enabled = ui.is_enabled();
    let box_sz = 16.0f32;
    let font = FontId::proportional(13.0);
    let text_col = if enabled { palette.text } else { palette.muted };
    let galley = if label.is_empty() {
        None
    } else {
        Some(ui.painter().layout_no_wrap(label.to_owned(), font, text_col))
    };
    let gap = if galley.is_some() { 7.0 } else { 0.0 };
    let total_w = box_sz + gap + galley.as_ref().map_or(0.0, |g| g.size().x);
    let total_h = galley.as_ref().map_or(box_sz, |g| g.size().y.max(box_sz)).max(20.0);

    let (rect, mut response) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *on, label));
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let key_toggle = enabled
        && response.has_focus()
        && ui.input(|i| i.key_pressed(Key::Space) || i.key_pressed(Key::Enter));
    if (enabled && response.clicked()) || key_toggle {
        *on = !*on;
        response.mark_changed();
    }

    let box_rect = Rect::from_center_size(
        Pos2::new(rect.left() + box_sz * 0.5, rect.center().y),
        Vec2::splat(box_sz),
    );
    paint_macos_check_box(
        ui,
        box_rect,
        *on,
        response.hovered(),
        response.has_focus(),
        enabled,
        palette,
    );

    if let Some(g) = galley {
        ui.painter().galley(
            Pos2::new(box_rect.right() + gap, rect.center().y - g.size().y * 0.5),
            g,
            text_col,
        );
    }
    response
}

/// Compact Apple macOS 26 Tahoe checkbox without label text (for tables & row lists).
pub fn checkbox_box(ui: &mut Ui, on: &mut bool) -> Response {
    checkbox(ui, on, "")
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

/// One value of a drop-down menu, styled like a native macOS Tahoe menu row with an SF checkmark.
pub fn choice<T: PartialEq>(ui: &mut Ui, current: &mut T, value: T, text: &str) -> bool {
    let palette = if ui.visuals().dark_mode { Palette::DARK } else { Palette::LIGHT };
    let selected = *current == value;
    let font = FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, palette.text);
    let w = ui.available_width().max(galley.size().x + 34.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 25.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, text));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        ui.painter().rect_filled(rect, CornerRadius::same(6), palette.accent);
    }
    let fg = if resp.hovered() { palette.on_accent } else { palette.text };
    if selected {
        let chk_r = Rect::from_center_size(
            Pos2::new(rect.left() + 12.0, rect.center().y),
            Vec2::splat(11.0),
        );
        theme::draw_sf(ui.painter(), SfSymbol::Checkmark, chk_r, 10.5, fg);
    }
    ui.painter().text(
        Pos2::new(rect.left() + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(13.0),
        fg,
    );
    if resp.clicked() {
        *current = value;
        ui.close();
        return true;
    }
    false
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
