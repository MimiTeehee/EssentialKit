//! The cover of the kit in the sidebar, and the window to choose it in. The
//! cover is the image of the kit itself, which FL Studio shows with it.

use eframe::egui::{
    Align, Align2, CursorIcon, FontId, Frame, Label, Layout, Margin, Popup, Response, RichText,
    Role, ScrollArea, Sense, Stroke, StrokeKind, Ui, WidgetInfo, vec2,
};

use super::{
    Action, ImageUse, PageContext, drop_spots, glass,
    image_icons::{Icon, icon_button},
    image_manager::{Edit, State, apply, key},
    image_previews::{Previews, Shown, paint, paint_broken},
    kit_edit::LiveSyncState,
    theme::{self, Palette},
    widgets::{OPEN, SAVE_KIT, dialog, panel_title, section_title},
};
use crate::{
    core::{export_kit, library::Library, module::Module},
    database::models::Image,
};

const TILE: eframe::egui::Vec2 = vec2(128.0, 104.0);

/// What [`sidebar`] needs, with a picture that is large enough to judge.
pub const SIDEBAR_HEIGHT: f32 = 240.0;
/// Without the picture: heading, name and buttons.
const REST: f32 = 128.0;
const PICTURE: std::ops::RangeInclusive<f32> = 60.0..=150.0;

/// The block at the bottom of the sidebar, in the space that `ui` has left.
pub fn sidebar(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let spare = ui.available_height();
    block(state, ui, cx.palette, library, spare, cx.live_sync, cx.actions);
}

/// The same without a page. `spare` is the height that nothing else needs.
pub fn block(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &mut Library,
    spare: f32,
    live_sync: LiveSyncState,
    actions: &mut Vec<Action>,
) {
    let height = (spare - REST).clamp(*PICTURE.start(), *PICTURE.end());
    let mut edits = Vec::new();
    state.with_previews(ui, library, |state, previews, ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        heading(state, ui, palette, library, &mut edits);
        picture(state, previews, ui, palette, library, height);
        ui.vertical_centered(|ui| {
            let name = RichText::new(export_kit::default_name(library));
            ui.add(Label::new(name.font(theme::strong(13.0))).truncate());
        });
        let frame = Frame::new()
            .stroke(Stroke::new(1.0, palette.line))
            .corner_radius(12)
            .inner_margin(Margin::same(3));
        frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let change = wide_button(ui, palette, "Change kit…", "Opens another kit or project");
            Popup::menu(&change).show(|ui| {
                // As wide as the button, with the margins and edges of the menu.
                let edge = 2.0 * ui.visuals().window_stroke.width;
                let margin = ui.style().spacing.menu_margin.sum().x + edge;
                ui.set_width(change.rect.width() - margin);
                for (text, action) in OPEN {
                    if ui.button(text).clicked() {
                        actions.push(action);
                    }
                }
                ui.separator();
                if ui.button("Backups & Restore…").clicked() {
                    actions.push(Action::OpenBackups);
                }
            });
            let line = ui.available_rect_before_wrap().x_range().shrink(14.0);
            ui.painter().hline(line, ui.cursor().top(), Stroke::new(1.0, palette.line));
            let (text, hint, action) = match (library.edited(), live_sync) {
                (Some(_), LiveSyncState::Synced) => (
                    "Live · Synced".to_owned(),
                    "Edits sync directly to the drumkit folder. Click to check or review."
                        .to_owned(),
                    Action::SyncKitNow,
                ),
                (Some(_), LiveSyncState::Syncing) => (
                    "Live · Syncing…".to_owned(),
                    "Writing live updates to the drumkit folder".to_owned(),
                    Action::SyncKitNow,
                ),
                (Some(_), LiveSyncState::Pending(count)) => (
                    format!("Sync now ({count})"),
                    "Live Sync will write shortly, or click to sync now".to_owned(),
                    Action::SyncKitNow,
                ),
                (Some(_), LiveSyncState::Conflict | LiveSyncState::NeedsReview) => (
                    "Review changes…".to_owned(),
                    "Live Sync paused so you can review changes before writing".to_owned(),
                    Action::SaveKit,
                ),
                (Some(_), _) => ("Save to kit…".to_owned(), SAVE_KIT.to_owned(), Action::SaveKit),
                (None, _) => (
                    "Export kit…".to_owned(),
                    "Opens the Export Studio".to_owned(),
                    Action::Navigate(Module::ExportStudio),
                ),
            };
            if wide_button(ui, palette, &text, &hint).clicked() {
                actions.push(action);
            }
        });
    });
    apply(edits, library, actions);
}

/// The cover alone, for a sidebar without room for more.
pub fn small(state: &mut State, ui: &mut Ui, palette: Palette, library: &Library) {
    state.with_previews(ui, library, |state, previews, ui| {
        let side = ui.available_width();
        picture(state, previews, ui, palette, library, side);
    });
}

fn heading(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    edits: &mut Vec<Edit>,
) {
    ui.horizontal(|ui| {
        ui.label(panel_title("Chosen cover", palette.muted));
        if library.image_of(None).is_none() {
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let remove = icon_button(ui, palette, Icon::Reset, "Remove cover");
            let hint = "Remove the cover. The image stays in the project.";
            if remove.on_hover_text(hint).clicked() {
                edits.push(Edit::Set(None, None));
            }
            let crop = icon_button(ui, palette, Icon::Crop, "Crop and resize the cover");
            if crop.on_hover_text("Crop and resize").clicked() {
                state.start_crop(library, &[None]);
            }
        });
    });
}

/// The cover itself. A click chooses another one.
fn picture(
    state: &mut State,
    previews: &mut Previews,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    height: f32,
) {
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Kit cover"));
    drop_spots::mark(ui, rect, None);
    ui.painter().rect_filled(rect, 12.0, palette.rail);
    if response.hovered() || response.has_focus() {
        let stroke = Stroke::new(1.5, palette.accent);
        ui.painter().rect_stroke(rect, 12.0, stroke, StrokeKind::Inside);
    }
    let slot = rect.shrink(6.0);
    let mut hint =
        "Choose a cover, or drop a PNG or JPG here. FL Studio shows it with the kit.".to_owned();
    if let Some((image, cut)) = library.placed(None) {
        if let Some(problem) = previews.problem(&key(image)) {
            hint = format!("This image can't be used: {problem}.");
            paint_broken(ui, slot, palette);
        } else {
            let [width, height] = cut.size;
            hint = format!("{}, {width} × {height} pixels. Click to change it.", image.info.name);
            let path = library.image_path(image);
            if let Some(texture) = previews.get(&key(image), path, true) {
                paint(ui, texture, Shown::of(&cut, image.info.dimensions()), slot);
            }
        }
    } else {
        let text = if rect.width() > 100.0 { "Add a cover" } else { "+" };
        let font = FontId::proportional(13.0);
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, palette.muted);
    }
    if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint).clicked() {
        state.choose_cover();
    }
}

fn wide_button(ui: &mut Ui, palette: Palette, text: &str, hint: &str) -> Response {
    let size = vec2(ui.available_width(), 29.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, text));
    glass::row(ui.painter(), palette, rect, &response, false);
    let font = FontId::proportional(13.0);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, font, palette.text);
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(hint)
}

/// Every image of the project, those that the kit uses first.
fn choices(library: &Library) -> [(&'static str, Vec<&Image>); 2] {
    let current = library.image_of(None).map(|image| image.id);
    let (mut used, other): (Vec<_>, Vec<_>) =
        library.images().iter().partition(|image| !library.folders_with(image.id).is_empty());
    used.sort_by_key(|image| Some(image.id) != current);
    [("Used in this kit", used), ("Other images in this project", other)]
}

pub(super) fn choose(
    state: &mut State,
    previews: &mut Previews,
    ui: &Ui,
    palette: Palette,
    library: &Library,
    edits: &mut Vec<Edit>,
    actions: &mut Vec<Action>,
) {
    if !state.choosing_cover {
        return;
    }
    let current = library.image_of(None).map(|image| image.id);
    let modal = dialog("choose_cover", palette).show(ui.ctx(), |ui| {
        let room = ui.ctx().content_rect().size();
        ui.set_width((TILE.x * 4.0 + 24.0).min(room.x - 90.0));
        section_title(ui, palette, "Choose a cover");
        ui.add_space(4.0);
        let area = ScrollArea::vertical().max_height((room.y - 230.0).max(140.0));
        area.show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            for (index, (title, images)) in choices(library).into_iter().enumerate() {
                if index > 0 && images.is_empty() {
                    continue;
                }
                if !images.is_empty() {
                    ui.label(RichText::new(title).small().color(palette.muted));
                }
                ui.horizontal_wrapped(|ui| {
                    if index == 0 {
                        ui.add_enabled_ui(!state.is_importing(), |ui| {
                            if tile(ui, palette, "Browse…", false, |ui, rect| {
                                let font = theme::strong(14.0);
                                let middle = rect.center();
                                let text = "Browse…";
                                ui.painter().text(
                                    middle,
                                    Align2::CENTER_CENTER,
                                    text,
                                    font,
                                    palette.text,
                                );
                            }) {
                                actions.push(Action::ChooseImages(ImageUse::Folder(None)));
                                state.choosing_cover = false;
                            }
                        });
                    }
                    for image in images {
                        let is_current = Some(image.id) == current;
                        let name = format!("Cover {}", image.info.name);
                        let clicked = tile(ui, palette, &name, is_current, |ui, rect| {
                            let slot = rect.shrink2(vec2(8.0, 6.0));
                            let slot = slot.with_max_y(rect.bottom() - 24.0);
                            if previews.problem(&key(image)).is_some() {
                                paint_broken(ui, slot, palette);
                            } else if let Some(texture) =
                                previews.get(&key(image), library.image_path(image), false)
                            {
                                paint(ui, texture, Shown::whole(image.info.dimensions()), slot);
                            }
                            let text = if is_current { "Current" } else { &image.info.name };
                            let at = rect.center_bottom() - vec2(0.0, 6.0);
                            let clip = rect.shrink(6.0).intersect(ui.clip_rect());
                            let painter = ui.painter().with_clip_rect(clip);
                            let color = if is_current { palette.text } else { palette.muted };
                            let font = FontId::proportional(11.5);
                            painter.text(at, Align2::CENTER_BOTTOM, text, font, color);
                        });
                        if clicked {
                            edits.push(Edit::Set(None, Some(image.id)));
                            state.choosing_cover = false;
                        }
                    }
                });
            }
        });
        ui.add_space(8.0);
        if ui.button("Cancel").clicked() {
            state.choosing_cover = false;
        }
    });
    if modal.should_close() {
        state.choosing_cover = false;
    }
}

fn tile(
    ui: &mut Ui,
    palette: Palette,
    name: &str,
    selected: bool,
    paint: impl FnOnce(&mut Ui, eframe::egui::Rect),
) -> bool {
    let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, name));
    let fill = if response.hovered() || selected { palette.raised } else { palette.hover };
    ui.painter().rect_filled(rect, 12.0, fill);
    if selected || response.has_focus() {
        let stroke = Stroke::new(1.5, palette.accent);
        ui.painter().rect_stroke(rect, 12.0, stroke, StrokeKind::Inside);
    }
    paint(ui, rect);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
