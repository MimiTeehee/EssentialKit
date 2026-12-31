//! The Style panel of the kit screen: color, icon, badge, tooltip and height of
//! whatever folders are selected, and the bar that applies or discards it all.
//!
//! The panel changes nothing itself. It returns an [`Ask`], so that the screen
//! can keep one history for the folders and their looks.

use eframe::egui::{
    Align, Align2, Button, Color32, CornerRadius, CursorIcon, DragValue, FontId, Label, Layout,
    Margin, Mesh, Popup, PopupCloseBehavior, Rect, Response, RichText, Role, ScrollArea, Sense,
    Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2, WidgetInfo,
    color_picker::{Alpha, color_picker_color32},
    pos2,
    text::{LayoutJob, TextWrapping},
    vec2,
};

use super::{
    PageContext,
    folder_colors::{
        GRADIENTS, MAX_SAVED, MAX_SAVED_GRADIENTS, add_saved, add_saved_gradient, bar_image, fade,
        is_known_gradient, rgb,
    },
    glass, icon_browser, icon_font,
    image_manager::{self, Thumbnail},
    image_previews::Shown,
    kit_edit::LiveSyncState,
    nfo_editor::Pictures,
    theme::{self, Palette},
    widgets::{SAVE_KIT, checkbox, dialog, head_button, panel_title},
};
use crate::{
    core::{
        bulk_edit::{Looks, Shared},
        gradient::{self, Gradient},
        kit_edit,
        library::{CoverRow, Library},
        nfo_engine::{Color, Field},
    },
    utils::format,
};

const PAD: f32 = 16.0;
/// Colors in a row of the palette.
const COLUMNS: usize = 6;
/// Below this, things get shorter names and smaller places.
const NARROW: f32 = 340.0;
const SIDE: f32 = 88.0;
const TILE: f32 = 92.0;
/// Room for a row in FL Studio's browser. Its limits are not known.
const HEIGHTS: std::ops::RangeInclusive<i32> = -50..=500;

/// With the tile that adds a color, these fill two rows.
const PRESETS: [(&str, Color); 11] = [
    ("White", Color::new(0xFF, 0xFF, 0xFF)),
    ("Pink", Color::new(0xF0, 0x6C, 0xB4)),
    ("Red", Color::new(0xE5, 0x48, 0x4D)),
    ("Orange", Color::new(0xEE, 0x7A, 0x10)),
    ("Yellow", Color::new(0xF2, 0xC9, 0x4C)),
    ("Lime", Color::new(0x9B, 0xD8, 0x4A)),
    ("Green", Color::new(0x3F, 0xB9, 0x68)),
    ("Teal", Color::new(0x2E, 0xC4, 0xB6)),
    ("Sky", Color::new(0x56, 0xB4, 0xF0)),
    ("Blue", Color::new(0x4C, 0x74, 0xF0)),
    ("Purple", Color::new(0x95, 0x62, 0xE8)),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Solid,
    Gradient,
}

pub struct State {
    /// The folders that the fields belong to, from top to bottom.
    folders: Vec<i64>,
    mode: Mode,
    gradient: Gradient,
    /// The end of the gradient that the palette sets. The first one otherwise.
    at_end: bool,
    /// Text that is being typed. It may not be valid yet.
    hex: Option<String>,
    tip: Option<String>,
    icons: icon_browser::State,
    choosing_badge: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            folders: Vec::new(),
            mode: Mode::Solid,
            gradient: GRADIENTS[0].1,
            at_end: false,
            hex: None,
            tip: None,
            icons: icon_browser::State::default(),
            choosing_badge: false,
        }
    }
}

/// What the screen has to do, because it needs more than the panel has.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    /// Change the look of folders, in a way that can be undone.
    Look(Looks),
    /// Choose an image file for the selected folders.
    BrowseBadge,
    /// Give the selected folders an image of this gradient. [`gradient_badge`]
    /// makes it.
    GradientBadge(Gradient),
    /// Crop and resize the image of the selected folders.
    CropBadge,
    /// Write the kit for FL Studio (or trigger immediate Live Sync).
    Apply,
    /// Toggle automatic Live Sync for the edited drumkit.
    ToggleLiveSync,
    /// Open the diff/review dialog for a paused Live Sync conflict or review.
    ReviewKit,
    Undo,
}

/// What the panel draws from.
pub struct Subject<'a> {
    pub library: &'a Library,
    /// The selected folders, in any order.
    pub selected: &'a [i64],
    /// How folders show their image.
    pub pictures: &'a Pictures,
    /// The images of the project.
    pub thumbnails: &'a [Thumbnail],
    pub can_undo: bool,
    /// Whether the kit is being written right now.
    pub applying: bool,
}

/// Fills the room it is given, on the sheet that is there. Works from 240 points
/// wide.
pub fn show(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    subject: &Subject<'_>,
) -> Option<Ask> {
    let palette = cx.palette;
    let library = subject.library;
    let folders: Vec<i64> = library.structure().map_or_else(Vec::new, |kit| {
        let order = gradient::browser_order(kit, |id| library.nfo(Some(id)));
        order.into_iter().map(|(_, id)| id).filter(|id| subject.selected.contains(id)).collect()
    });
    if state.folders != folders {
        select(state, library, folders);
    }
    let area = ui.available_rect_before_wrap();
    let mut ask = None;
    ui.scope_builder(UiBuilder::new().max_rect(area), |ui| {
        ui.set_min_size(area.size());
        let top = Rect::from_min_size(area.min, vec2(area.width(), glass::HEAD));
        let bottom = Rect::from_min_max(pos2(area.left(), area.bottom() - glass::FOOT), area.max);
        for y in [top.bottom(), bottom.top()] {
            ui.painter().hline(area.x_range(), y, Stroke::new(1.0, palette.line));
        }
        let changed = library.changed_looks();
        let shared = Shared::of(library, &state.folders);
        let live_sync = cx.live_sync;
        inside(ui, top.shrink2(vec2(PAD, 0.0)), Layout::left_to_right(Align::Center), |ui| {
            let pending = state.folders.iter().any(|&id| changed.contains(&Some(id)));
            ask = header(state, ui, palette, &shared, pending, live_sync).or(ask.take());
        });
        let middle = Rect::from_min_max(top.left_bottom(), bottom.right_top());
        if state.folders.is_empty() {
            nothing_selected(ui, palette, middle);
        } else {
            inside(ui, middle, Layout::top_down(Align::Min), |ui| {
                ScrollArea::vertical().id_salt("style").auto_shrink(false).show(ui, |ui| {
                    let frame = eframe::egui::Frame::new().inner_margin(Margin::symmetric(16, 14));
                    frame.show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let asked = [
                            color(state, ui, cx, library, &shared),
                            icon_and_badge(state, ui, palette, subject, &shared),
                            picture_row(state, ui, palette, library, &shared),
                            tooltip_and_height(state, ui, palette, library, &shared),
                        ];
                        ask = asked.into_iter().flatten().next().or(ask.take());
                    });
                });
            });
        }
        inside(ui, bottom.shrink2(vec2(PAD, 12.0)), Layout::left_to_right(Align::Center), |ui| {
            ask = footer(ui, palette, subject, changed.len(), live_sync).or(ask.take());
        });
        ask = windows(state, ui, cx, subject, &shared).or(ask.take());
    });
    ask
}

/// Draws the image for [`Ask::GradientBadge`], and returns the change that gives
/// it to the folders.
pub fn gradient_badge(
    library: &mut Library,
    folders: &[i64],
    gradient: Gradient,
) -> Result<Looks, String> {
    Ok(Looks::image(folders, Some(bar_image(library, gradient)?)))
}

fn inside(ui: &mut Ui, rect: Rect, layout: Layout, contents: impl FnOnce(&mut Ui)) {
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(layout), |ui| {
        ui.set_clip_rect(rect.expand(3.0).intersect(ui.clip_rect()));
        contents(ui);
    });
}

/// Takes over another selection. What is typed or open belongs to the last one.
fn select(state: &mut State, library: &Library, folders: Vec<i64>) {
    let color = |id: Option<&i64>| library.nfo(Some(*id?))?.color();
    let ends = (color(folders.first()), color(folders.last()));
    let gradient = match ends {
        (Some(start), Some(end)) if start != end => Gradient::new(start, end),
        _ => state.gradient,
    };
    let (mode, at_end) = (state.mode, state.at_end);
    *state = State { folders, mode, at_end, gradient, ..State::default() };
}

/// A button without a frame, for the header.
fn quiet(ui: &mut Ui, palette: Palette, text: &str) -> Response {
    ui.visuals_mut().widgets.inactive.fg_stroke.color = palette.muted;
    ui.spacing_mut().button_padding.x = 0.0;
    ui.add(head_button(text))
}

fn header(
    state: &State,
    ui: &mut Ui,
    palette: Palette,
    shared: &Shared,
    pending: bool,
    live_sync: LiveSyncState,
) -> Option<Ask> {
    let mut ask = None;
    ui.label(panel_title("Style", palette.text));
    if !state.folders.is_empty() {
        if pending {
            let (dot, response) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 3.5, palette.accent);
            response.on_hover_text("Changed since you last applied the kit");
        }
        ui.label(panel_title(&format!("{} selected", state.folders.len()), palette.accent));
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if !state.folders.is_empty() {
            let plain = shared.nfo.is_blank()
                && shared.mixed.is_empty()
                && shared.image.is_none()
                && !shared.mixed_images;
            ui.add_enabled_ui(!plain, |ui| {
                let tip = "Takes color, icon, badge, tooltip and height away";
                if quiet(ui, palette, "Reset all").on_hover_text(tip).clicked() {
                    let fields = [Field::Color, Field::IconIndex, Field::Tip, Field::HeightOfs];
                    ask = Some(Ask::Look(Looks::without(&state.folders, &fields, true)));
                }
            });
        }
        if let Some(pill_ask) = live_sync_pill(ui, palette, live_sync) {
            ask = Some(pill_ask);
        }
    });
    ask
}

fn live_sync_pill(ui: &mut Ui, palette: Palette, state: LiveSyncState) -> Option<Ask> {
    let (dot, label, tip, action) = match state {
        LiveSyncState::NotLinked => return None,
        LiveSyncState::Synced => (
            palette.live,
            "Live",
            "Live Sync is on: edits write directly to the drumkit with automatic backups. Click to pause.",
            Ask::ToggleLiveSync,
        ),
        LiveSyncState::Pending(_) => (
            palette.accent,
            "Live…",
            "Changes waiting to sync live to the drumkit. Click to pause Live Sync.",
            Ask::ToggleLiveSync,
        ),
        LiveSyncState::Syncing => (
            palette.accent,
            "Syncing…",
            "Writing live edits to the drumkit folder…",
            Ask::ToggleLiveSync,
        ),
        LiveSyncState::Off => (
            palette.muted,
            "Live: Off",
            "Live Sync is off (manual save mode). Click to enable live drumkit updates.",
            Ask::ToggleLiveSync,
        ),
        LiveSyncState::Conflict => (
            palette.warning,
            "Conflict",
            "Files changed outside EssentialKit. Click to review changes before saving.",
            Ask::ReviewKit,
        ),
        LiveSyncState::NeedsReview => (
            palette.warning,
            "Review",
            "Live Sync paused for a change that needs confirmation. Click to review.",
            Ask::ReviewKit,
        ),
    };
    let font = theme::strong(11.5);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), palette.text);
    let size = vec2(galley.size().x + 24.0, 22.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Live Sync: {label}")));
    let fill = if response.hovered() {
        palette.raised
    } else if matches!(state, LiveSyncState::Conflict | LiveSyncState::NeedsReview) {
        palette.warning.gamma_multiply(0.16)
    } else {
        palette.rail
    };
    ui.painter().rect_filled(rect, 11.0, fill);
    let stroke_color = if matches!(state, LiveSyncState::Conflict | LiveSyncState::NeedsReview) {
        palette.warning.gamma_multiply(0.65)
    } else {
        palette.line
    };
    ui.painter().rect_stroke(rect, 11.0, Stroke::new(1.0, stroke_color), StrokeKind::Inside);
    ui.painter().circle_filled(pos2(rect.left() + 10.0, rect.center().y), 3.5, dot);
    ui.painter().text(
        pos2(rect.left() + 18.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        palette.text,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(tip)
        .clicked()
        .then_some(action)
}

fn nothing_selected(ui: &mut Ui, palette: Palette, room: Rect) {
    let area = Rect::from_center_size(
        room.center(),
        vec2((room.width() - 48.0).clamp(60.0, 300.0), 150.0),
    );
    inside(ui, area, Layout::top_down(Align::Center), |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
        pointer(ui, rect, palette.muted);
        ui.add_space(8.0);
        ui.label(RichText::new("Pick a folder to style it").font(theme::strong(16.0)));
        let text = "Color, icon, badge, tooltip and height go to whichever folders you select \
                    on the left.";
        ui.add(Label::new(RichText::new(text).color(palette.muted)).wrap());
    });
}

/// A mouse pointer that clicks.
fn pointer(ui: &Ui, rect: Rect, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    let at = |x: f32, y: f32| rect.min + vec2(x, y);
    let arrow = [at(12.0, 12.0), at(31.0, 19.0), at(22.5, 22.5), at(19.0, 31.0), at(12.0, 12.0)];
    ui.painter().line(arrow.to_vec(), stroke);
    for (from, to) in
        [((11.0, 1.0), (11.0, 5.5)), ((1.0, 11.0), (5.5, 11.0)), ((3.5, 3.5), (7.0, 7.0))]
    {
        ui.painter().line_segment([at(from.0, from.1), at(to.0, to.1)], stroke);
    }
}

/// A small caption with an arrow that takes the setting away.
fn caption(
    ui: &mut Ui,
    palette: Palette,
    text: &str,
    resets: Option<&str>,
    extra: impl FnOnce(&mut Ui),
) -> bool {
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.set_min_height(24.0);
        ui.label(panel_title(text, palette.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some(name) = resets {
                reset = icon_button(ui, palette, name, |ui, rect, color| {
                    // The arrow ends where the boxes below it end.
                    let center = rect.center() + vec2(5.0, 0.0);
                    let point = |angle: f32| center + Vec2::angled(angle) * 5.5;
                    let from = -2.35_f32;
                    let arc = (0..=20).map(|i| point(from + i as f32 / 20.0 * 5.2));
                    let stroke = Stroke::new(1.5, color);
                    ui.painter().line(arc.collect(), stroke);
                    let tip = point(from);
                    let corner = vec2(-1.0, 0.6);
                    ui.painter().line(
                        vec![tip + vec2(-0.6, -4.2), tip + corner, tip + vec2(3.8, 0.4)],
                        stroke,
                    );
                })
                .clicked();
            }
            extra(ui);
        });
    });
    reset
}

fn icon_button(
    ui: &mut Ui,
    palette: Palette,
    name: &str,
    paint: impl FnOnce(&Ui, Rect, Color32),
) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let near = response.hovered() || response.has_focus();
    if near {
        ui.painter().rect_filled(rect, 7.0, palette.raised);
    }
    paint(ui, rect, if near { palette.text } else { palette.muted });
    response.on_hover_text(name)
}

fn divider(ui: &mut Ui, palette: Palette) {
    ui.add_space(14.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    let across = rect.x_range().expand(PAD);
    ui.painter().hline(across, rect.center().y, Stroke::new(1.0, palette.line));
    ui.add_space(8.0);
}

/// Two halves of one switch.
fn modes(ui: &mut Ui, palette: Palette, mode: &mut Mode) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, palette.rail);
    ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0, palette.line), StrokeKind::Inside);
    let (left, right) = rect.split_left_right_at_fraction(0.5);
    for (half, value, text) in [(left, Mode::Solid, "Solid"), (right, Mode::Gradient, "Gradient")] {
        let half = half.shrink(3.0);
        let response = ui.interact(half, ui.scope_id().with(text), Sense::click());
        let chosen = *mode == value;
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, text));
        if chosen {
            ui.painter().rect_filled(half, 8.0, palette.accent.gamma_multiply(0.24));
        } else if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(half, 8.0, palette.hover);
        }
        let color = if chosen { palette.text } else { palette.muted };
        let font = if chosen { theme::strong(14.0) } else { FontId::proportional(14.0) };
        ui.painter().text(half.center(), Align2::CENTER_CENTER, text, font, color);
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *mode = value;
        }
    }
}

fn color(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    shared: &Shared,
) -> Option<Ask> {
    let palette = cx.palette;
    let folders = state.folders.clone();
    let mut ask = None;
    if caption(ui, palette, "Color", Some("Reset color"), |_| {}) {
        state.hex = None;
        ask = Some(Ask::Look(Looks::without(&folders, &[Field::Color], false)));
    }
    let before = state.mode;
    modes(ui, palette, &mut state.mode);
    if state.mode != before {
        state.hex = None;
    }
    ui.add_space(8.0);

    let gradual = state.mode == Mode::Gradient;
    let current = match (gradual, state.at_end) {
        (false, _) => shared.nfo.color(),
        (true, false) => Some(state.gradient.start),
        (true, true) => Some(state.gradient.end),
    };
    let mut picked = None;
    let mut gradient = state.gradient;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let room = (ui.available_width() - SIDE - 14.0 - 20.0).max(90.0);
        ui.allocate_ui_with_layout(vec2(room, 0.0), Layout::top_down(Align::Min), |ui| {
            picked = swatches(ui, cx, room, current);
        });
        ui.allocate_ui_with_layout(vec2(SIDE, 0.0), Layout::top_down(Align::Center), |ui| {
            if gradual {
                ends(ui, palette, &mut gradient, &mut state.at_end);
                let count = format::count(folders.len(), "folder", "folders");
                let text = RichText::new(format!("{count}\ntop to bottom")).small();
                ui.label(text.color(palette.muted));
            } else {
                let mixed = shared.mixed.contains(&Field::Color);
                // As high as two rows of swatches.
                one_color(ui, palette, current, mixed, grid(room).1 * 2.0 + GAP);
            }
        });
    });
    ui.add_space(6.0);
    if let Some(typed) = hex_field(ui, palette, &mut state.hex, current, gradual) {
        picked = Some(typed);
    } else if picked.is_some() {
        state.hex = None;
    }
    if !gradual {
        let Some(color) = picked else { return ask };
        let colors = folders.iter().map(|&id| (id, Some(color)));
        return Some(Ask::Look(Looks::colors(library, colors)));
    }

    if let Some(color) = picked {
        *(if state.at_end { &mut gradient.end } else { &mut gradient.start }) = color;
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.label(panel_title("Presets", palette.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let can_save = !is_known_gradient(cx.settings, gradient)
                && cx.settings.nfo.gradients.len() < MAX_SAVED_GRADIENTS;
            if can_save {
                let save = quiet(ui, palette, "+ Save");
                save.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Save gradient"));
                if save.on_hover_text("Save this gradient as a preset").clicked() {
                    add_saved_gradient(cx.settings, gradient);
                }
            }
        });
    });
    ui.add_space(3.0);
    let mut chosen = false;
    let mut forget_gradient = None;
    let saved_gradients = cx.settings.nfo.gradients.clone();
    let avail = ui.available_width();
    let cols = if avail < 250.0 { 4 } else { 6 };
    let gap = 6.0;
    let tile_w = ((avail - 0.5 - gap * (cols - 1) as f32) / cols as f32).max(28.0);
    let tile_size = vec2(tile_w, 22.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        for row in GRADIENTS.chunks(cols) {
            ui.horizontal(|ui| {
                for &(name, preset) in row {
                    let (rect, response) = ui.allocate_exact_size(tile_size, Sense::click());
                    let is_active = gradient == preset;
                    response.widget_info(|| {
                        WidgetInfo::selected(
                            Role::Button,
                            true,
                            state.gradient == preset,
                            format!("{name} gradient"),
                        )
                    });
                    fade(ui, rect.shrink(if is_active { 3.5 } else { 0.0 }), preset);
                    let near = response.hovered() || response.has_focus();
                    outline(ui, palette, rect, 7.0, is_active, near);
                    if response
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(name)
                        .clicked()
                    {
                        gradient = preset;
                        chosen = true;
                    }
                }
            });
        }
        if !saved_gradients.is_empty() {
            for (row_idx, row) in saved_gradients.chunks(cols).enumerate() {
                ui.horizontal(|ui| {
                    for (col_idx, saved) in row.iter().enumerate() {
                        let idx = row_idx * cols + col_idx;
                        let preset = Gradient::new(saved.start, saved.end);
                        let name =
                            format!("Saved {} → {}", saved.start.to_hex(), saved.end.to_hex());
                        let (rect, response) = ui.allocate_exact_size(tile_size, Sense::click());
                        let is_active = gradient == preset;
                        response.widget_info(|| {
                            WidgetInfo::selected(Role::Button, true, is_active, &name)
                        });
                        fade(ui, rect.shrink(if is_active { 3.5 } else { 0.0 }), preset);
                        let near = response.hovered() || response.has_focus();
                        outline(ui, palette, rect, 7.0, is_active, near);
                        let clicked = response.clicked();
                        response
                            .on_hover_cursor(CursorIcon::PointingHand)
                            .on_hover_text(format!("{name}\nRight-click to forget"))
                            .context_menu(|ui| {
                                if ui.button("Forget this gradient").clicked() {
                                    forget_gradient = Some(idx);
                                    ui.close();
                                }
                            });
                        if clicked {
                            gradient = preset;
                            chosen = true;
                        }
                    }
                });
            }
        }
    });
    if let Some(idx) = forget_gradient {
        cx.settings.nfo.gradients.remove(idx);
    }
    if folders.len() < 2 {
        let text = "FL Studio gives a folder one color. Select more folders to run the gradient \
                    over them, or use the gradient as a badge below.";
        ui.label(RichText::new(text).small().color(palette.muted));
    }
    let changed = gradient != state.gradient;
    state.gradient = gradient;
    if changed || chosen {
        state.hex = state.hex.take().filter(|_| !chosen);
        let colors = gradient.steps(folders.len()).into_iter().map(Some);
        let colors = folders.iter().copied().zip(colors);
        ask = Some(Ask::Look(Looks::colors(library, colors)));
    }
    ask
}

fn outline(ui: &Ui, palette: Palette, rect: Rect, radius: f32, chosen: bool, near: bool) {
    if chosen || near {
        let stroke = Stroke::new(2.0, if chosen { palette.accent } else { palette.muted });
        ui.painter().rect_stroke(rect, radius, stroke, StrokeKind::Inside);
    }
}

/// Between two swatches.
const GAP: f32 = 7.0;

/// How many swatches are in a row of this width, and how large they are.
fn grid(room: f32) -> (usize, f32) {
    let columns = if room < 180.0 { 4 } else { COLUMNS };
    let side = (room - GAP * (columns - 1) as f32) / columns as f32;
    (columns, side.clamp(16.0, 52.0).floor())
}

/// The tile for another color, the palette, and then the user's own colors.
fn swatches(
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    room: f32,
    current: Option<Color>,
) -> Option<Color> {
    let palette = cx.palette;
    let (columns, side) = grid(room);
    let saved = cx.settings.nfo.colors.clone();
    let presets = PRESETS.iter().map(|(name, color)| ((*name).to_owned(), *color, false));
    let own = saved.iter().map(|color| (format!("Saved {}", color.to_hex()), *color, true));
    let colors: Vec<_> = presets.chain(own).collect();
    let rows = (colors.len() + 1).div_ceil(columns);
    let size = vec2(room, rows as f32 * (side + GAP) - GAP);
    let (area, _) = ui.allocate_exact_size(size, Sense::hover());
    let place = |at: usize| {
        let step = vec2((at % columns) as f32, (at / columns) as f32) * (side + GAP);
        Rect::from_min_size(area.min + step, Vec2::splat(side))
    };
    let mut picked = None;

    let add = ui.interact(place(0), ui.scope_id().with("other_color"), Sense::click());
    add.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Another color"));
    let near = add.hovered() || add.has_focus();
    ui.painter().rect_filled(add.rect, 9.0, if near { palette.raised } else { palette.rail });
    dashes(ui, add.rect.shrink(0.5), palette.muted);
    let plus = Stroke::new(1.5, palette.text);
    let middle = add.rect.center();
    ui.painter().hline(middle.x - 5.0..=middle.x + 5.0, middle.y, plus);
    ui.painter().vline(middle.x, middle.y - 5.0..=middle.y + 5.0, plus);
    Popup::menu(&add).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let start = current.unwrap_or(Color::new(0xA3, 0xAD, 0xF7));
        let mut color = rgb(start);
        ui.spacing_mut().slider_width = 200.0;
        if color_picker_color32(ui, &mut color, Alpha::Opaque) {
            picked = Some(Color::new(color.r(), color.g(), color.b()));
        }
        let known = current.is_none_or(|color| colors.iter().any(|(_, other, _)| *other == color));
        let full = saved.len() >= MAX_SAVED;
        let keep = ui.add_enabled(!known && !full, Button::new("Keep in the palette"));
        if keep.clicked()
            && let Some(color) = current
        {
            add_saved(cx.settings, color);
            ui.close();
        }
    });
    add.on_hover_text("Pick any other color");

    let mut forget = None;
    for (at, (name, color, own)) in colors.into_iter().enumerate() {
        let rect = place(at + 1);
        let response = ui.interact(rect, ui.scope_id().with(("swatch", &name)), Sense::click());
        let chosen = current == Some(color);
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, &name));
        let near = response.hovered() || response.has_focus();
        ui.painter().rect_filled(rect.shrink(if chosen { 4.0 } else { 0.0 }), 8.0, rgb(color));
        outline(ui, palette, rect, 10.0, chosen, near);
        if response.clicked() {
            picked = Some(color);
        }
        if own {
            response.on_hover_text("Right-click to forget it").context_menu(|ui| {
                if ui.button("Forget this color").clicked() {
                    forget = Some(color);
                    ui.close();
                }
            });
        } else {
            response.on_hover_text(name);
        }
    }
    if let Some(color) = forget {
        cx.settings.nfo.colors.retain(|other| *other != color);
    }
    picked
}

fn dashes(ui: &Ui, rect: Rect, color: Color32) {
    let corners = [rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    let around = [corners[0], corners[1], corners[2], corners[3], corners[0]];
    let line = Stroke::new(1.0, color.gamma_multiply(0.7));
    ui.painter().extend(Shape::dashed_line(&around, line, 4.0, 3.0));
}

/// The color that all have, large.
fn one_color(ui: &mut Ui, palette: Palette, color: Option<Color>, mixed: bool, height: f32) {
    let (rect, response) = ui.allocate_exact_size(vec2(SIDE, height), Sense::hover());
    let text = match color {
        Some(color) => {
            ui.painter().rect_filled(rect, 14.0, rgb(color));
            color.to_hex()
        }
        None => {
            ui.painter().rect_filled(rect, 14.0, palette.rail);
            if mixed { "Different colors".to_owned() } else { "No color".to_owned() }
        }
    };
    ui.painter().rect_stroke(rect, 14.0, Stroke::new(1.0, palette.line), StrokeKind::Inside);
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    if color.is_none() {
        words(ui, palette, rect, &text);
    }
}

/// The gradient from top to bottom, its two ends, and what turns it around.
fn ends(ui: &mut Ui, palette: Palette, gradient: &mut Gradient, at_end: &mut bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(SIDE, 124.0), Sense::hover());
    fade_down(ui, rect, *gradient);
    let chip = |y: f32| Rect::from_center_size(pos2(rect.center().x, y), vec2(40.0, 22.0));
    for (last, name, y, color) in [
        (false, "First color", rect.top() + 21.0, gradient.start),
        (true, "Last color", rect.bottom() - 21.0, gradient.end),
    ] {
        let place = chip(y);
        let response = ui.interact(place, ui.scope_id().with(name), Sense::click());
        let chosen = *at_end == last;
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, name));
        // Dark and light, to be seen on any color.
        ui.painter().rect_filled(place.expand(2.0), 8.0, Color32::from_black_alpha(110));
        ui.painter().rect_filled(place, 6.0, rgb(color));
        let width = if chosen { 2.5 } else { 1.0 };
        let light = Color32::from_white_alpha(if chosen { 255 } else { 130 });
        ui.painter().rect_stroke(place, 6.0, Stroke::new(width, light), StrokeKind::Inside);
        let tip = "Click, then pick a color from the palette";
        if response.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *at_end = last;
        }
    }
    let place = chip(rect.center().y);
    let swap = ui.interact(place, ui.scope_id().with("swap"), Sense::click());
    swap.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Swap colors"));
    let fill = if swap.hovered() || swap.has_focus() { palette.accent } else { palette.background };
    let color = if swap.hovered() || swap.has_focus() { palette.on_accent } else { palette.text };
    ui.painter().rect_filled(place, 6.0, fill);
    for (x, way) in [(-3.5, -1.0_f32), (3.5, 1.0)] {
        let tip = place.center() + vec2(x, 5.0 * way);
        let stroke = Stroke::new(1.4, color);
        ui.painter().line_segment([tip, tip - vec2(0.0, 10.0 * way)], stroke);
        for side in [-2.5, 2.5] {
            ui.painter().line_segment([tip, tip + vec2(side, -2.5 * way)], stroke);
        }
    }
    if swap.on_hover_text("Swap the first and last color").clicked() {
        *gradient = gradient.reversed();
    }
}

fn fade_down(ui: &Ui, rect: Rect, gradient: Gradient) {
    const PARTS: usize = 32;
    const RADIUS: u8 = 14;
    let round = f32::from(RADIUS);
    // Twice the radius high, or the corners get flatter. The rest lies on top.
    let top = Rect::from_min_size(rect.min, vec2(rect.width(), round * 2.0));
    let bottom = Rect::from_min_max(pos2(rect.left(), rect.bottom() - round * 2.0), rect.max);
    let up = CornerRadius { nw: RADIUS, ne: RADIUS, sw: 0, se: 0 };
    let down = CornerRadius { nw: 0, ne: 0, sw: RADIUS, se: RADIUS };
    ui.painter().rect_filled(top, up, rgb(gradient.start));
    ui.painter().rect_filled(bottom, down, rgb(gradient.end));
    let mut mesh = Mesh::default();
    for (at, color) in gradient.steps(PARTS + 1).into_iter().enumerate() {
        let along = at as f32 / PARTS as f32;
        let y = eframe::egui::lerp(rect.top() + round..=rect.bottom() - round, along);
        mesh.colored_vertex(pos2(rect.left(), y), rgb(color));
        mesh.colored_vertex(pos2(rect.right(), y), rgb(color));
        if at > 0 {
            let next = at as u32 * 2;
            mesh.add_triangle(next - 2, next - 1, next);
            mesh.add_triangle(next - 1, next, next + 1);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
}

fn hex_field(
    ui: &mut Ui,
    palette: Palette,
    typed: &mut Option<String>,
    color: Option<Color>,
    gradual: bool,
) -> Option<Color> {
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        let mut text =
            typed.clone().unwrap_or_else(|| color.map(Color::to_hex).unwrap_or_default());
        let edit = TextEdit::singleline(&mut text)
            .hint_text("#RRGGBB")
            .margin(Margin::symmetric(8, 5))
            .desired_width(88.0);
        let edit = ui.add(edit);
        edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Color as #RRGGBB"));
        if edit.changed() {
            picked = Color::from_hex(&text);
            *typed = Some(text);
        } else if !edit.has_focus() {
            *typed = None;
        }
        let wrong = |text: &String| !text.trim().is_empty() && Color::from_hex(text).is_none();
        if typed.as_ref().is_some_and(wrong) {
            ui.label(RichText::new("Not a color yet").small().color(palette.warning));
        } else if gradual {
            let text = "Sets the end picked on the right.";
            ui.label(RichText::new(text).small().color(palette.muted));
        }
    });
    picked
}

/// A square that shows something and opens a window when it is clicked.
fn tile(ui: &mut Ui, palette: Palette, name: &str) -> Response {
    let side = TILE.min(ui.available_width());
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
    let near = response.hovered() || response.has_focus();
    ui.painter().rect_filled(rect, 12.0, if near { palette.raised } else { palette.rail });
    let stroke = Stroke::new(1.0, if near { palette.accent } else { palette.line });
    ui.painter().rect_stroke(rect, 12.0, stroke, StrokeKind::Inside);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

fn words(ui: &Ui, palette: Palette, rect: Rect, text: &str) {
    let font = FontId::proportional(12.0);
    let mut job = LayoutJob::simple(text.to_owned(), font, palette.muted, rect.width() - 12.0);
    job.halign = Align::Center;
    let galley = ui.painter().layout_job(job);
    let at = rect.center() - vec2(0.0, galley.size().y / 2.0);
    ui.painter().galley(at, galley, palette.muted);
}

fn icon_and_badge(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    subject: &Subject<'_>,
    shared: &Shared,
) -> Option<Ask> {
    divider(ui, palette);
    let mut ask = None;
    let folders = &state.folders;
    let top = ui.cursor().top();
    let (left, across) = (ui.max_rect().left(), ui.available_width());
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 26.0);
    ui.columns(2, |columns| {
        for column in columns.iter_mut() {
            column.spacing_mut().item_spacing.x = gap;
        }
        let [icon, badge] = columns else { return };
        if caption(icon, palette, "Icon", Some("Reset icon"), |_| {}) {
            ask = Some(Ask::Look(Looks::without(folders, &[Field::IconIndex], false)));
        }
        icon.vertical_centered(|ui| {
            let response = tile(ui, palette, "Choose icon");
            let index = shared.nfo.number(Field::IconIndex);
            match index {
                Some(index) => {
                    let glyph = Rect::from_center_size(response.rect.center(), Vec2::splat(38.0));
                    if !icon_font::paint(ui.painter(), glyph, index, palette.text) {
                        words(ui, palette, response.rect, &format!("#{index}"));
                    }
                    let corner = response.rect.right_top() + vec2(-8.0, 7.0);
                    let font = FontId::proportional(11.0);
                    let number = format!("#{index}");
                    ui.painter().text(corner, Align2::RIGHT_TOP, number, font, palette.muted);
                }
                None if shared.mixed.contains(&Field::IconIndex) => {
                    words(ui, palette, response.rect, "Different icons");
                }
                None => words(ui, palette, response.rect, "Choose icon"),
            }
            if response.clicked() {
                state.icons.open();
            }
        });

        let shown = shared.image.and_then(|id| subject.thumbnails.iter().find(|t| t.id == id));
        let mut crop = false;
        let reset = caption(badge, palette, "Badge", Some("Remove badge"), |ui| {
            if shown.is_some_and(|image| !image.broken) {
                let name = "Crop and resize";
                crop = icon_button(ui, palette, name, |ui, rect, color| {
                    let stroke = Stroke::new(1.5, color);
                    let area = Rect::from_center_size(rect.center(), Vec2::splat(12.0));
                    for (corner, x, y) in [
                        (area.left_top(), 1.0, 1.0),
                        (area.right_top(), -1.0, 1.0),
                        (area.left_bottom(), 1.0, -1.0),
                        (area.right_bottom(), -1.0, -1.0),
                    ] {
                        let ends =
                            [corner + vec2(3.5 * x, 0.0), corner, corner + vec2(0.0, 3.5 * y)];
                        ui.painter().line(ends.to_vec(), stroke);
                    }
                    let inner = Rect::from_center_size(rect.center(), Vec2::splat(5.0));
                    ui.painter().rect_stroke(inner, 1.0, stroke, StrokeKind::Middle);
                })
                .clicked();
            }
        });
        if reset {
            ask = Some(Ask::Look(Looks::image(folders, None)));
        }
        if crop {
            ask = Some(Ask::CropBadge);
        }
        badge.vertical_centered(|ui| {
            let response = tile(ui, palette, "Choose badge");
            match shown {
                Some(image) => {
                    let broken = image.broken.then_some(palette);
                    let slot = response.rect.shrink(9.0);
                    // As the first folder crops it.
                    let shown = folders.first().and_then(|&id| subject.pictures.get(&Some(id)));
                    let shown = shown.map(|picture| Shown { uv: picture.uv, size: picture.size });
                    let shown = shown.unwrap_or_else(|| Shown::whole(image.size));
                    image_manager::paint(ui, image.texture.as_ref(), shown, slot, broken);
                }
                None if shared.mixed_images => {
                    words(ui, palette, response.rect, "Different badges");
                }
                None => words(ui, palette, response.rect, "Choose badge"),
            }
            if response.clicked() {
                state.choosing_badge = true;
            }
            if folders.len() > 1 {
                let text = format!("Goes to all {} selected", folders.len());
                ui.label(RichText::new(text).small().color(palette.muted));
            }
        });
    });
    ui.spacing_mut().item_spacing.x = gap;
    let line = top..=ui.cursor().top();
    ui.painter().vline(left + across / 2.0, line, Stroke::new(1.0, palette.line));
    ask
}

/// The row that FL Studio has above a picture that shows once its folder is open.
fn picture_row(
    state: &State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    shared: &Shared,
) -> Option<Ask> {
    let folders = &state.folders;
    let options = library.export_options();
    let there = folders.iter().any(|&id| library.image_of(Some(id)).is_some());
    if !there || !(options.images && options.images_inside && options.nfo) {
        return None;
    }
    divider(ui, palette);
    let change = |change: &dyn Fn(CoverRow) -> CoverRow| {
        Some(Ask::Look(Looks::cover_rows(library, folders, change)))
    };
    if caption(ui, palette, "Picture row", Some("Reset picture row"), |_| {}) {
        return change(&|row| CoverRow { group: row.group, ..CoverRow::default() });
    }
    let mut ask = None;
    let row = shared.cover;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let own = row.and_then(|row| row.color);
        let text = match (row, own) {
            (None, _) => "Different".to_owned(),
            (_, Some(color)) => color.to_hex(),
            (_, None) => "Folder's color".to_owned(),
        };
        let size = vec2((ui.available_width() - SIDE - 14.0).max(90.0), 34.0);
        let (rect, button) = ui.allocate_exact_size(size, Sense::click());
        button.widget_info(|| {
            WidgetInfo::labeled(Role::Button, true, format!("Picture row color: {text}"))
        });
        let near = button.hovered() || button.has_focus();
        ui.painter().rect_filled(rect, 10.0, if near { palette.raised } else { palette.rail });
        ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0, palette.line), StrokeKind::Inside);
        let chip = Rect::from_center_size(rect.left_center() + vec2(20.0, 0.0), Vec2::splat(18.0));
        match own.or_else(|| row.and(shared.nfo.color())) {
            Some(color) => drop(ui.painter().rect_filled(chip, 6.0, rgb(color))),
            None => dashes(ui, chip, palette.muted),
        }
        ui.painter().with_clip_rect(rect.shrink(4.0).intersect(ui.clip_rect())).text(
            chip.right_center() + vec2(9.0, 0.0),
            Align2::LEFT_CENTER,
            &text,
            FontId::proportional(13.5),
            palette.text,
        );
        let mut picked = None;
        Popup::menu(&button).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            const SWATCH: f32 = 26.0;
            ui.spacing_mut().slider_width = 200.0;
            if ui.selectable_label(row.is_some() && own.is_none(), "Same as the folder").clicked() {
                picked = Some(None);
                ui.close();
            }
            let (area, _) = ui.allocate_exact_size(
                vec2(6.0 * (SWATCH + GAP) - GAP, 2.0 * (SWATCH + GAP) - GAP),
                Sense::hover(),
            );
            for (at, (name, color)) in PRESETS.into_iter().enumerate() {
                let step = vec2((at % 6) as f32, (at / 6) as f32) * (SWATCH + GAP);
                let rect = Rect::from_min_size(area.min + step, Vec2::splat(SWATCH));
                let name = format!("{name} picture row");
                let response = ui.interact(rect, ui.scope_id().with(&name), Sense::click());
                let chosen = own == Some(color);
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, &name));
                let inner = rect.shrink(if chosen { 4.0 } else { 0.0 });
                ui.painter().rect_filled(inner, 7.0, rgb(color));
                let near = response.hovered() || response.has_focus();
                outline(ui, palette, rect, 8.0, chosen, near);
                if response.clicked() {
                    picked = Some(Some(color));
                }
            }
            let start = own.or(shared.nfo.color()).unwrap_or(PRESETS[0].1);
            let mut color = rgb(start);
            if color_picker_color32(ui, &mut color, Alpha::Opaque) {
                picked = Some(Some(Color::new(color.r(), color.g(), color.b())));
            }
        });
        if let Some(color) = picked {
            ask = change(&|row| CoverRow { color, ..row });
        }
        button.on_hover_text("Color of the small row above the picture in FL Studio");

        let mut named = row.is_some_and(|row| row.named);
        let show = checkbox(ui, &mut named, "Name")
            .on_hover_text("Shows the name Cover. FL Studio always keeps the folder icon.");
        if show.changed() {
            ask = change(&|row| CoverRow { named, ..row });
        }
    });
    ask
}

fn tooltip_and_height(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    shared: &Shared,
) -> Option<Ask> {
    divider(ui, palette);
    let folders = &state.folders;
    let fields = [Field::Tip, Field::HeightOfs];
    if caption(ui, palette, "Tooltip and height", Some("Reset tooltip and height"), |_| {}) {
        state.tip = None;
        return Some(Ask::Look(Looks::without(folders, &fields, false)));
    }
    let mut ask = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        let mut tip = state
            .tip
            .clone()
            .unwrap_or_else(|| shared.nfo.get(Field::Tip).unwrap_or_default().to_owned());
        let mixed = shared.mixed.contains(&Field::Tip);
        let edit = TextEdit::singleline(&mut tip)
            .hint_text(if mixed { "Different tooltips" } else { "No tooltip" })
            .margin(Margin::symmetric(10, 8))
            .desired_width(ui.available_width() - SIDE - 14.0);
        let edit = ui.add(edit);
        edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Tooltip"));
        if edit.changed() {
            let value = Some(tip.as_str()).filter(|tip| !tip.is_empty());
            ask = Some(Ask::Look(Looks::line(library, folders, Field::Tip, value)));
            state.tip = Some(tip);
        } else if !edit.has_focus() {
            state.tip = None;
        }

        let there = shared.nfo.number(Field::HeightOfs);
        let mixed = shared.mixed.contains(&Field::HeightOfs);
        let mut height = there.unwrap_or(0);
        let drag = DragValue::new(&mut height)
            .range(HEIGHTS)
            .speed(0.3)
            .update_while_editing(false)
            .custom_formatter(
                move |value, _| {
                    if mixed { "mixed".to_owned() } else { format!("{value}") }
                },
            );
        let size = vec2(ui.available_width(), edit.rect.height());
        let drag = ui.add_sized(size, drag);
        drag.widget_info(|| WidgetInfo::labeled(Role::SpinButton, true, "Extra row height"));
        let drag = drag.on_hover_text("Extra height of the row in FL Studio. Drag or type.");
        if drag.changed() && Some(height) != there {
            let value = height.to_string();
            ask = Some(Ask::Look(Looks::line(library, folders, Field::HeightOfs, Some(&value))));
        }
    });
    ask
}

fn footer(
    ui: &mut Ui,
    palette: Palette,
    subject: &Subject<'_>,
    changed: usize,
    live_sync: LiveSyncState,
) -> Option<Ask> {
    let mut ask = None;
    let library = subject.library;
    let height = ui.available_height();
    ui.spacing_mut().button_padding.x = 6.0;
    let gap = ui.spacing().item_spacing.x;
    let narrow = ui.available_width() < NARROW;
    let side = if narrow { 62.0 } else { 82.0 };
    let wide = (ui.available_width() - 2.0 * (side + gap)).max(60.0);
    // Also without new looks, because samples and names may have changed.
    let can = !subject.applying && library.structure().is_some();
    let edited = library.edited().is_some();
    let live = edited && live_sync.is_active();
    let changed = if edited { kit_edit::pending(library) } else { changed };
    let text = if live {
        match (subject.applying || live_sync == LiveSyncState::Syncing, changed) {
            (true, _) => "Syncing…".to_owned(),
            (false, 0) => "Synced".to_owned(),
            (false, count) => format!("Sync now ({count})"),
        }
    } else {
        match (subject.applying, changed) {
            (true, _) if edited => "Please wait…".to_owned(),
            (false, 0) if edited => "Save to kit".to_owned(),
            (false, count) if edited => format!("Save to kit ({count})"),
            (true, _) => "Applying…".to_owned(),
            (false, 0) if narrow => "Apply".to_owned(),
            (false, count) if narrow => format!("Apply ({count})"),
            (false, 0) => "Apply to FL Studio".to_owned(),
            (false, count) => format!("Apply to FL Studio ({count})"),
        }
    };
    let (color, fill) = if live {
        (if can { palette.text } else { palette.muted }, palette.raised)
    } else if can {
        (palette.on_accent, palette.accent)
    } else {
        (palette.muted, palette.raised)
    };
    let button = Button::new(RichText::new(text).font(theme::strong(14.0)).color(color))
        .fill(fill)
        .corner_radius(10)
        .truncate();
    let apply = ui.add_enabled_ui(can, |ui| ui.add_sized(vec2(wide, height), button)).inner;
    let tip = if live {
        "Live Sync writes edits automatically. Click to sync immediately."
    } else if edited {
        SAVE_KIT
    } else {
        "Writes the kit where FL Studio's browser shows it"
    };
    if apply.on_hover_text(tip).clicked() {
        ask = Some(Ask::Apply);
    }
    let mut small = |on: bool, text: &str, tip: &str| {
        let button = Button::new(text).corner_radius(10);
        let button = ui.add_enabled_ui(on, |ui| ui.add_sized(vec2(side, height), button)).inner;
        button.on_hover_text(tip).clicked()
    };
    if small(subject.can_undo, "Undo", "Takes back the last change") {
        ask = Some(Ask::Undo);
    }
    let discard = library.discarded_looks();
    let tip = "Goes back to the looks you applied last. You can undo it";
    if small(discard.is_some(), "Discard", tip)
        && let Some(looks) = discard
    {
        ask = Some(Ask::Look(looks));
    }
    ask
}

fn windows(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    subject: &Subject<'_>,
    shared: &Shared,
) -> Option<Ask> {
    let library = subject.library;
    let name = match state.folders[..] {
        [] => return None,
        [id] => {
            library.structure().and_then(|kit| kit.folder(id)).map(|folder| folder.name.clone())
        }
        _ => None,
    };
    let name = name.unwrap_or_else(|| format::count(state.folders.len(), "folder", "folders"));
    let current = shared.nfo.number(Field::IconIndex);
    if let Some(chosen) = state.icons.show(ui.ctx(), cx, &name, current) {
        let value = chosen.map(|index: i32| index.to_string());
        let looks = Looks::line(library, &state.folders, Field::IconIndex, value.as_deref());
        return Some(Ask::Look(looks));
    }
    state.choosing_badge.then(|| choose_badge(state, ui, cx, subject, shared, &name)).flatten()
}

fn choose_badge(
    state: &mut State,
    ui: &Ui,
    cx: &PageContext<'_>,
    subject: &Subject<'_>,
    shared: &Shared,
    name: &str,
) -> Option<Ask> {
    const SIZE: Vec2 = vec2(112.0, 92.0);
    let palette = cx.palette;
    let mut ask = None;
    let mut close = false;
    let modal = dialog("choose_badge", palette).show(ui.ctx(), |ui| {
        let room = ui.ctx().content_rect().size();
        ui.set_width((SIZE.x * 4.0 + 26.0).min(room.x - 90.0));
        ui.horizontal(|ui| {
            ui.label(RichText::new("Choose badge").font(theme::strong(16.0)));
            ui.label(RichText::new(name).color(palette.muted));
        });
        ui.add_space(6.0);
        ScrollArea::vertical().max_height((room.y - 230.0).max(120.0)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(8.0);
                if choice(ui, palette, SIZE, "Browse…", false, |ui, rect| {
                    words(ui, palette, rect, "Browse…");
                }) {
                    ask = Some(Ask::BrowseBadge);
                }
                if choice(ui, palette, SIZE, "Gradient badge", false, |ui, rect| {
                    let bar = Rect::from_center_size(rect.center(), vec2(SIZE.x - 24.0, 14.0));
                    fade(ui, bar.translate(vec2(0.0, -8.0)), state.gradient);
                    ui.painter().text(
                        rect.center_bottom() - vec2(0.0, 6.0),
                        Align2::CENTER_BOTTOM,
                        "Gradient",
                        FontId::proportional(11.5),
                        palette.muted,
                    );
                }) {
                    ask = Some(Ask::GradientBadge(state.gradient));
                }
                for image in subject.thumbnails {
                    let current = shared.image == Some(image.id);
                    let label = format!("Badge {}", image.name);
                    if choice(ui, palette, SIZE, &label, current, |ui, rect| {
                        let slot = rect.shrink2(vec2(8.0, 6.0)).with_max_y(rect.bottom() - 24.0);
                        let broken = image.broken.then_some(palette);
                        let shown = Shown::whole(image.size);
                        image_manager::paint(ui, image.texture.as_ref(), shown, slot, broken);
                        let font = FontId::proportional(11.5);
                        let mut job =
                            LayoutJob::simple(image.name.clone(), font, palette.muted, 0.0);
                        job.wrap = TextWrapping::truncate_at_width(rect.width() - 14.0);
                        let name = ui.painter().layout_job(job);
                        let at = rect.center_bottom() - vec2(name.size().x / 2.0, 20.0);
                        ui.painter().galley(at, name, palette.muted);
                    }) {
                        ask = Some(Ask::Look(Looks::image(&state.folders, Some(image.id))));
                    }
                }
            });
        });
        ui.add_space(8.0);
        close = ui.button("Cancel").clicked();
    });
    if ask.is_some() || close || modal.should_close() {
        state.choosing_badge = false;
    }
    ask
}

fn choice(
    ui: &mut Ui,
    palette: Palette,
    size: Vec2,
    name: &str,
    chosen: bool,
    paint: impl FnOnce(&Ui, Rect),
) -> bool {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, name));
    let near = response.hovered() || response.has_focus();
    ui.painter().rect_filled(rect, 12.0, if near { palette.raised } else { palette.hover });
    outline(ui, palette, rect, 12.0, chosen, near);
    paint(ui, rect);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use eframe::egui::Key;
    use egui_kittest::{Harness, kittest::Queryable};

    use super::*;
    use crate::{
        config::{AppPaths, Settings},
        core::{
            audio_engine::Output, folder_engine::Structure, nfo_engine::Nfo,
            template_engine::TemplateStore,
        },
        ui::{fonts, player::Audio},
    };

    /// A screen with nothing but the panel, that does what the panel asks.
    struct Host {
        library: Library,
        panel: State,
        settings: Settings,
        selected: Vec<i64>,
        undo: Vec<Looks>,
        /// What the host leaves to the real screen.
        asks: Vec<Ask>,
        audio: Option<Audio>,
    }

    fn draw(host: &mut Host, ui: &mut Ui, root: &Path) {
        let paths = AppPaths::rooted_at(root.join("data"));
        let templates = TemplateStore::naming(&paths.templates_dir);
        let folder_templates = TemplateStore::folders(&paths.templates_dir);
        let nfo_templates = TemplateStore::nfo(&paths.templates_dir);
        let kit_templates = TemplateStore::kits(&paths.templates_dir);
        let found = fonts::Found { text: None, strong: None };
        let audio = host
            .audio
            .get_or_insert_with(|| Audio::new(ui.ctx(), Output::Silent, &paths.waveforms_dir, 50));
        let (mut actions, mut pasted) = (Vec::new(), None);
        let mut cx = PageContext {
            palette: Palette::DARK,
            paths: &paths,
            font: &found,
            settings: &mut host.settings,
            library: None,
            busy: false,
            live_sync: LiveSyncState::NotLinked,
            templates: &templates,
            folder_templates: &folder_templates,
            nfo_templates: &nfo_templates,
            kit_templates: &kit_templates,
            audio,
            actions: &mut actions,
            pasted: &mut pasted,
        };
        let thumbnail = |image: &crate::database::models::Image| Thumbnail {
            id: image.id,
            name: image.info.name.clone(),
            size: image.info.dimensions(),
            texture: None,
            broken: false,
        };
        let thumbnails: Vec<_> = host.library.images().iter().map(thumbnail).collect();
        let subject = Subject {
            library: &host.library,
            selected: &host.selected,
            pictures: &Pictures::new(),
            thumbnails: &thumbnails,
            can_undo: !host.undo.is_empty(),
            applying: false,
        };
        let looks = match show(&mut host.panel, ui, &mut cx, &subject) {
            None => return,
            Some(Ask::Look(looks)) => looks,
            Some(Ask::GradientBadge(gradient)) => {
                gradient_badge(&mut host.library, &host.selected, gradient).unwrap()
            }
            Some(Ask::Undo) => {
                host.undo.pop().unwrap().apply(&mut host.library).unwrap();
                return;
            }
            Some(other) => return host.asks.push(other),
        };
        host.undo.extend(looks.apply(&mut host.library).unwrap());
    }

    /// Kicks, Hats and Snares, which FL Studio shows as Hats, Kicks, Snares.
    fn launch(root: &Path, width: f32) -> (Harness<'static, Host>, [i64; 3]) {
        let mut library = Library::create(root, "Kit", &["Kicks".to_owned()]).unwrap();
        let mut kit = Structure::new("Kit".to_owned());
        let ids = ["Kicks", "Hats", "Snares"].map(|name| kit.add(None, name).unwrap());
        library.set_structure(kit).unwrap();
        let host = Host {
            library,
            panel: State::default(),
            settings: Settings::default(),
            selected: Vec::new(),
            undo: Vec::new(),
            asks: Vec::new(),
            audio: None,
        };
        let root = root.to_path_buf();
        let mut ready = false;
        let mut harness = Harness::builder().with_size([width, 720.0]).build_ui_state(
            move |ui, host| {
                if !std::mem::replace(&mut ready, true) {
                    fonts::install(ui.ctx(), &[]);
                    ui.ctx().request_discard("fonts installed");
                    return;
                }
                draw(host, ui, &root);
            },
            host,
        );
        harness.run_steps(4);
        (harness, ids)
    }

    fn choose(app: &mut Harness<'static, Host>, folders: &[i64]) {
        app.state_mut().selected = folders.to_vec();
        app.run_steps(3);
    }

    fn click(app: &mut Harness<'static, Host>, label: &str) {
        app.get_by_role_and_label(Role::Button, label).click();
        app.run_steps(4);
    }

    fn color(app: &Harness<'static, Host>, id: i64) -> Option<String> {
        app.state().library.nfo(Some(id)).and_then(Nfo::color).map(Color::to_hex)
    }

    #[test]
    fn a_style_goes_to_the_selected_folders() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [kicks, hats, snares]) = launch(dir.path(), 420.0);
        assert!(app.query_by_label("Pick a folder to style it").is_some());
        assert!(app.query_by_label("Teal").is_none());

        choose(&mut app, &[kicks, hats]);
        assert!(app.query_by_label("2 SELECTED").is_some());
        click(&mut app, "Teal");
        for (id, wanted) in [(kicks, Some("#2EC4B6")), (hats, Some("#2EC4B6")), (snares, None)] {
            assert_eq!(color(&app, id).as_deref(), wanted);
        }
        assert!(app.query_by_label("Apply to FL Studio (2)").is_some());

        app.get_by_role_and_label(Role::TextInput, "Tooltip").click();
        app.run_steps(2);
        app.event(eframe::egui::Event::Text("by me".to_owned()));
        app.run_steps(2);
        let tip = |app: &Harness<'static, Host>, id| {
            app.state().library.nfo(Some(id))?.get(Field::Tip).map(str::to_owned)
        };
        assert_eq!(tip(&app, hats).as_deref(), Some("by me"));
        assert_eq!(tip(&app, snares), None);

        // Each arrow resets its own part, and "Reset all" the rest.
        click(&mut app, "Reset color");
        assert_eq!(color(&app, kicks), None);
        assert_eq!(tip(&app, kicks).as_deref(), Some("by me"));
        click(&mut app, "Undo");
        assert_eq!(color(&app, kicks).as_deref(), Some("#2EC4B6"));
        click(&mut app, "Reset all");
        assert!(app.state().library.changed_looks().is_empty());
        click(&mut app, "Undo");
        assert_eq!(app.state().library.changed_looks().len(), 2);
    }

    #[test]
    fn a_gradient_runs_from_the_first_folder_to_the_last() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [kicks, hats, snares]) = launch(dir.path(), 420.0);
        choose(&mut app, &[snares, kicks, hats]);
        click(&mut app, "Gradient");
        assert_eq!(color(&app, hats), None, "looking at it changes nothing");
        click(&mut app, "Ocean gradient");
        assert_eq!(color(&app, hats).as_deref(), Some("#4FE0D0"));
        assert_eq!(color(&app, snares).as_deref(), Some("#3D6BF2"));
        click(&mut app, "Last color");
        click(&mut app, "White");
        assert_eq!(color(&app, hats).as_deref(), Some("#4FE0D0"));
        assert_eq!(color(&app, snares).as_deref(), Some("#FFFFFF"));
        click(&mut app, "Swap colors");
        assert_eq!(color(&app, hats).as_deref(), Some("#FFFFFF"));
        assert_eq!(color(&app, snares).as_deref(), Some("#4FE0D0"));

        // It is found again in the folders after something else was selected.
        choose(&mut app, &[]);
        choose(&mut app, &[hats, snares]);
        let gradient = app.state().panel.gradient;
        assert_eq!(
            (gradient.start.to_hex(), gradient.end.to_hex()),
            ("#FFFFFF".into(), "#4FE0D0".into())
        );

        click(&mut app, "Choose badge");
        click(&mut app, "Gradient badge");
        let library = &app.state().library;
        let image = library.image_of(Some(hats)).unwrap();
        assert!(library.image_path(image).is_file());
        assert_eq!(library.image_of(Some(snares)), Some(image));
        assert_eq!(library.image_of(Some(kicks)), None);
        click(&mut app, "Crop and resize");
        assert_eq!(app.state().asks, [Ask::CropBadge]);
        click(&mut app, "Remove badge");
        assert!(app.state().library.image_of(Some(hats)).is_none());
    }

    #[test]
    fn the_row_above_a_picture_has_a_color_and_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [kicks, hats, _]) = launch(dir.path(), 420.0);
        choose(&mut app, &[kicks, hats]);
        assert!(app.query_by_label("PICTURE ROW").is_none(), "there is no picture yet");
        click(&mut app, "Choose badge");
        click(&mut app, "Gradient badge");
        app.state_mut().library.mark_applied().unwrap();
        app.run_steps(3);

        // Only Windows has a font with the sign on the picker's copy button.
        app.ctx.set_missing_glyph_policy(eframe::egui::MissingGlyphPolicy::Tofu);
        let row = |app: &Harness<'static, Host>, id| app.state().library.cover_row(Some(id));
        click(&mut app, "Picture row color: Folder's color");
        click(&mut app, "Teal picture row");
        app.key_press(Key::Escape);
        app.run_steps(4);
        let teal = Some(Color::new(0x2E, 0xC4, 0xB6));
        assert_eq!(row(&app, hats), CoverRow { color: teal, named: false, group: None });
        app.get_by_label("Name").click();
        app.run_steps(4);
        assert_eq!(row(&app, kicks), CoverRow { color: teal, named: true, group: None });
        assert!(app.query_by_label("Apply to FL Studio (2)").is_some());

        click(&mut app, "Undo");
        assert_eq!(row(&app, kicks), CoverRow { color: teal, named: false, group: None });
        app.get_by_label("Name").click();
        app.run_steps(4);
        click(&mut app, "Reset picture row");
        assert_eq!(row(&app, kicks), CoverRow::default());
        click(&mut app, "Undo");
        click(&mut app, "Discard");
        assert_eq!(row(&app, hats), CoverRow::default());
        assert!(app.state().library.changed_looks().is_empty());

        // It is stored at once.
        click(&mut app, "Undo");
        let file = app.state().library.file();
        drop(app);
        let stored = Library::open(&file).unwrap();
        assert_eq!(
            stored.cover_row(Some(kicks)),
            CoverRow { color: teal, named: true, group: None }
        );
        assert_eq!(stored.changed_looks().len(), 2);
    }

    #[test]
    fn discarding_goes_back_to_what_was_applied() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [kicks, hats, _]) = launch(dir.path(), 420.0);
        choose(&mut app, &[kicks]);
        click(&mut app, "Red");
        click(&mut app, "Apply to FL Studio (1)");
        assert_eq!(app.state_mut().asks.pop(), Some(Ask::Apply));
        // The kit has been written.
        app.state_mut().library.mark_applied().unwrap();
        app.run_steps(3);
        assert!(app.query_by_label("Apply to FL Studio").is_some());

        click(&mut app, "Blue");
        choose(&mut app, &[hats]);
        click(&mut app, "Teal");
        assert!(app.query_by_label("Apply to FL Studio (2)").is_some());
        click(&mut app, "Discard");
        assert_eq!(color(&app, kicks).as_deref(), Some("#E5484D"));
        assert_eq!(color(&app, hats), None);
        click(&mut app, "Undo");
        assert_eq!(color(&app, hats).as_deref(), Some("#2EC4B6"));

        // It is still known after the project was closed.
        app.state_mut().library.store_nfos(true).unwrap();
        let file = app.state().library.file();
        drop(app);
        let library = Library::open(&file).unwrap();
        let changed: Vec<_> = library.changed_looks().into_iter().collect();
        assert_eq!(changed, [Some(kicks), Some(hats)]);
    }

    #[test]
    fn icons_and_heights_are_shared() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [kicks, hats, _]) = launch(dir.path(), 420.0);
        app.state_mut().library.set_nfo(Some(kicks), "IconIndex=7\nHeightOfs=4".into());
        choose(&mut app, &[kicks, hats]);
        click(&mut app, "Choose icon");
        assert!(app.query_by_label("Search icons").is_some());
        app.key_press(Key::Escape);
        app.run_steps(4);
        assert!(app.query_by_label("Search icons").is_none());
        click(&mut app, "Reset icon");
        click(&mut app, "Reset tooltip and height");
        assert!(app.state().library.nfo(Some(kicks)).is_none());
    }

    #[test]
    fn everything_fits_in_a_narrow_column() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, [kicks, hats, _]) = launch(dir.path(), 240.0);
        choose(&mut app, &[kicks, hats]);
        for mode in ["Solid", "Gradient"] {
            click(&mut app, mode);
            for label in [
                "Another color",
                "Purple",
                "Choose icon",
                "Choose badge",
                "Reset all",
                "Discard",
                "Undo",
            ] {
                let rect = app.get_by_role_and_label(Role::Button, label).rect();
                assert!(rect.left() >= 0.0 && rect.right() <= 240.0, "{mode} {label}: {rect:?}");
            }
        }
        let last = app.get_by_role_and_label(Role::SpinButton, "Extra row height").rect();
        assert!(last.right() <= 240.0, "{last:?}");
    }
}
