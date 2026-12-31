//! The color of a folder in the NFO Editor: one color, or a gradient that is
//! spread over several folders or drawn as a picture for one.
//!
//! Nothing here knows how a color is written in the file. That is up to
//! [`Nfo::set_color`].

use eframe::egui::{
    Align2, Button, Color32, CornerRadius, FontId, Margin, Mesh, Rect, RichText, Role, Sense,
    Shape, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext,
    nfo_editor::{Settings, name_of},
    project::explain,
    theme::{self, Palette},
    widgets::{choice, combo, primary_button},
};
use crate::{
    config::SavedGradient,
    core::{
        folder_engine::Structure,
        gradient::{self, Gradient},
        image_engine,
        library::Library,
        nfo_engine::{Color, Field, Nfo},
    },
    utils::format,
};

const PRESETS: [(&str, Color); 12] = [
    ("Red", Color::new(0xE5, 0x48, 0x4D)),
    ("Orange", Color::new(0xEE, 0x7A, 0x10)),
    ("Yellow", Color::new(0xF2, 0xC9, 0x4C)),
    ("Lime", Color::new(0x9B, 0xD8, 0x4A)),
    ("Green", Color::new(0x3F, 0xB9, 0x68)),
    ("Teal", Color::new(0x2E, 0xC4, 0xB6)),
    ("Sky", Color::new(0x56, 0xB4, 0xF0)),
    ("Blue", Color::new(0x4C, 0x74, 0xF0)),
    ("Purple", Color::new(0x95, 0x62, 0xE8)),
    ("Pink", Color::new(0xF0, 0x6C, 0xB4)),
    ("White", Color::new(0xFF, 0xFF, 0xFF)),
    ("Gray", Color::new(0x98, 0xA6, 0xAF)),
];

pub(super) const GRADIENTS: [(&str, Gradient); 12] = [
    ("Ember", between(0xFF_C8_57, 0xE5_38_3B)),
    ("FL Amber", between(0xFF_B0_20, 0xFF_5E_3A)),
    ("808 Crimson", between(0xFF_6B_8B, 0xFF_3B_5C)),
    ("Trap Neon", between(0x2E_F2_D0, 0xB5_6B_FF)),
    ("Acid Lime", between(0xD4_FF_4A, 0x2E_D5_73)),
    ("Gold Plate", between(0xFF_E5_7F, 0xF5_9E_0B)),
    ("Ocean", between(0x4F_E0_D0, 0x3D_6B_F2)),
    ("Phonk Violet", between(0xF4_72_B6, 0x9D_6C_FF)),
    ("PluggnB Cloud", between(0xFF_C2_E2, 0x8A_B4_FF)),
    ("Drill Chrome", between(0xE2_E8_F0, 0x7E_A1_C4)),
    ("Tape Warmth", between(0xFD_BA_74, 0xE0_7A_5F)),
    ("Sunset", between(0xFF_8A_3D, 0xC2_4B_D6)),
];

/// Seen with one theme that made every name white.
const THEMES: &str = "Some FL Studio themes hide these colors. The default theme shows them.";

pub(super) const MAX_SAVED: usize = 24;
pub(super) const MAX_SAVED_GRADIENTS: usize = 12;

const fn between(start: u32, end: u32) -> Gradient {
    const fn color(rgb: u32) -> Color {
        let [_, red, green, blue] = rgb.to_be_bytes();
        Color::new(red, green, blue)
    }
    Gradient::new(color(start), color(end))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    #[default]
    Solid,
    Gradient,
}

/// Which folders a gradient goes over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Spread {
    Selected,
    /// The folders directly inside the open one.
    Inside,
    Main,
    All,
}

pub struct State {
    mode: Mode,
    gradient: Gradient,
    /// The end that the palette sets. The first one otherwise.
    at_end: bool,
    /// Text of the first and last color while it is being typed.
    typed: [Option<String>; 2],
    /// `None` until the user picks one, which follows the selection.
    spread: Option<Spread>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            mode: Mode::Solid,
            gradient: GRADIENTS[0].1,
            at_end: false,
            typed: [None, None],
            spread: None,
        }
    }
}

/// What the form is about.
pub struct Subject<'a> {
    pub kit: &'a Structure,
    pub active: Option<i64>,
    /// Always has the active one.
    pub selected: &'a [Option<i64>],
}

/// Draws the section. A color for the open folder goes into `nfo`. A change to
/// several folders is returned instead.
pub fn show(
    state: &mut State,
    hex: &mut Option<String>,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    subject: &Subject<'_>,
    nfo: &mut Nfo,
) -> Option<Settings> {
    let palette = cx.palette;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(Field::Color.key()).font(theme::strong(14.0)));
        ui.selectable_value(&mut state.mode, Mode::Solid, "Solid");
        ui.selectable_value(&mut state.mode, Mode::Gradient, "Gradient");
        let text = match (state.mode, subject.selected.len()) {
            (Mode::Gradient, _) => "Each folder gets its own step of the gradient".to_owned(),
            (Mode::Solid, 1) => "Color of the folder's name".to_owned(),
            (Mode::Solid, count) => format!("Goes to all {count} selected folders"),
        };
        ui.label(RichText::new(text).small().color(palette.muted));
    });
    ui.label(RichText::new(THEMES).small().color(palette.muted));
    match state.mode {
        Mode::Solid => {
            let before = nfo.get(Field::Color).map(str::to_owned);
            solid(hex, ui, cx, nfo);
            let changed = nfo.get(Field::Color) != before.as_deref();
            if !changed || subject.selected.len() < 2 {
                return None;
            }
            let color = nfo.color();
            Some(recolored(library, subject.selected.iter().map(|&folder| (folder, color))))
        }
        Mode::Gradient => spread(state, ui, cx, library, subject),
    }
}

fn recolored(
    library: &Library,
    colors: impl Iterator<Item = (Option<i64>, Option<Color>)>,
) -> Settings {
    let recolor = |(folder, color): (Option<i64>, Option<Color>)| {
        let mut nfo = library.nfo(folder).cloned().unwrap_or_default();
        match color {
            Some(color) => nfo.set_color(color),
            None => nfo.remove(Field::Color),
        }
        (folder, nfo)
    };
    colors.map(recolor).collect()
}

pub(super) fn solid(
    hex: &mut Option<String>,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    nfo: &mut Nfo,
) {
    let palette = cx.palette;
    let color = nfo.color();
    ui.horizontal_wrapped(|ui| {
        if let Some(picked) = color_input(ui, hex, color, "Color") {
            match picked {
                Some(color) => nfo.set_color(color),
                None => nfo.remove(Field::Color),
            }
        }
        if !typo(ui, palette, hex.as_deref())
            && let Some(value) = nfo.get(Field::Color)
        {
            let value = RichText::new(value.trim()).monospace().color(palette.muted);
            ui.label(value).on_hover_text("As in the file");
        }
        if nfo.get(Field::Color).is_some() && ui.button("Remove color").clicked() {
            nfo.remove(Field::Color);
            *hex = None;
        }
    });
    if let Some(picked) = swatches(ui, cx, color) {
        nfo.set_color(picked);
        *hex = None;
    }
}

/// The picker and a field for `#RRGGBB`. Returns a new color, or `Some(None)`
/// when the field was emptied.
fn color_input(
    ui: &mut Ui,
    typed: &mut Option<String>,
    color: Option<Color>,
    label: &str,
) -> Option<Option<Color>> {
    let mut picked = None;
    let shown = color.unwrap_or(Color::new(0x98, 0xA6, 0xAF));
    let mut channels = [shown.red, shown.green, shown.blue];
    let picker = ui.color_edit_button_srgb(&mut channels).on_hover_text("Open the color picker");
    if picker.changed() {
        let [red, green, blue] = channels;
        picked = Some(Some(Color { red, green, blue }));
        *typed = None;
    }
    let mut text = typed.clone().unwrap_or_else(|| color.map(Color::to_hex).unwrap_or_default());
    let edit = ui.add(
        TextEdit::singleline(&mut text)
            .hint_text("#RRGGBB")
            .margin(Margin::symmetric(8, 6))
            .desired_width(84.0),
    );
    edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, format!("{label} as #RRGGBB")));
    if edit.changed() {
        if let Some(color) = Color::from_hex(&text) {
            picked = Some(Some(color));
        } else if text.trim().is_empty() {
            picked = Some(None);
        }
        *typed = Some(text);
    } else if !edit.has_focus() {
        *typed = None;
    }
    picked
}

/// Says so when what is being typed is not a color.
fn typo(ui: &mut Ui, palette: Palette, typed: Option<&str>) -> bool {
    let wrong =
        typed.is_some_and(|text| !text.trim().is_empty() && Color::from_hex(text).is_none());
    if wrong {
        ui.label(RichText::new("Not a color yet").small().color(palette.warning));
    }
    wrong
}

/// The palette, with the user's own colors after it. Returns the one clicked.
fn swatches(ui: &mut Ui, cx: &mut PageContext<'_>, color: Option<Color>) -> Option<Color> {
    let palette = cx.palette;
    let mut picked = None;
    let mut forget = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        let mut swatch = |ui: &mut Ui, name: &str, preset: Color| {
            let (rect, response) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::click());
            let chosen = color == Some(preset);
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, name));
            ui.painter().rect_filled(rect.shrink(2.0), 6.0, rgb(preset));
            outline(ui, palette, rect, chosen, response.hovered() || response.has_focus());
            if response.clicked() {
                picked = Some(preset);
            }
            response
        };
        for (name, preset) in PRESETS {
            swatch(ui, name, preset).on_hover_text(name);
        }
        for (at, saved) in cx.settings.nfo.colors.iter().enumerate() {
            let name = format!("Saved {}", saved.to_hex());
            let tip = format!("{}. Right-click to forget it", saved.to_hex());
            swatch(ui, &name, *saved).on_hover_text(tip).context_menu(|ui| {
                if ui.button("Forget this color").clicked() {
                    forget = Some(at);
                    ui.close();
                }
            });
        }
        let saved = &mut cx.settings.nfo.colors;
        if let Some(color) = color
            && saved.len() < MAX_SAVED
            && !saved.contains(&color)
            && !PRESETS.iter().any(|(_, preset)| *preset == color)
        {
            let add = ui.add(Button::new("+").min_size(vec2(26.0, 26.0)));
            add.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Save this color"));
            if add.on_hover_text("Keep this color in the palette").clicked() {
                saved.push(color);
            }
        }
    });
    if let Some(at) = forget {
        cx.settings.nfo.colors.remove(at);
    }
    picked
}

fn outline(ui: &Ui, palette: Palette, rect: Rect, chosen: bool, near: bool) {
    if chosen || near {
        let stroke = Stroke::new(1.5, if chosen { palette.text } else { palette.muted });
        ui.painter().rect_stroke(rect, 7.0, stroke, StrokeKind::Inside);
    }
}

fn spread(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &mut Library,
    subject: &Subject<'_>,
) -> Option<Settings> {
    let palette = cx.palette;
    ui.horizontal_wrapped(|ui| {
        for (at, label) in ["First", "Last"].into_iter().enumerate() {
            let chosen = state.at_end == (at == 1);
            let tip = "The palette below sets the end that is picked here";
            if ui.selectable_label(chosen, label).on_hover_text(tip).clicked() {
                state.at_end = at == 1;
            }
            let end = if at == 0 { &mut state.gradient.start } else { &mut state.gradient.end };
            if let Some(Some(color)) =
                color_input(ui, &mut state.typed[at], Some(*end), &format!("{label} color"))
            {
                *end = color;
                state.at_end = at == 1;
            }
            typo(ui, palette, state.typed[at].as_deref());
        }
        if ui.button("Swap").on_hover_text("Turns the gradient around").clicked() {
            state.gradient = state.gradient.reversed();
            state.typed = [None, None];
        }
    });
    let end = if state.at_end { state.gradient.end } else { state.gradient.start };
    if let Some(picked) = swatches(ui, cx, Some(end)) {
        let end = if state.at_end { &mut state.gradient.end } else { &mut state.gradient.start };
        *end = picked;
        state.typed = [None, None];
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("Presets").small().color(palette.muted));
        if !is_known_gradient(cx.settings, state.gradient)
            && cx.settings.nfo.gradients.len() < MAX_SAVED_GRADIENTS
            && ui
                .add(Button::new(RichText::new("+ Save").small()).frame(false))
                .on_hover_text("Save this gradient as a preset")
                .clicked()
        {
            add_saved_gradient(cx.settings, state.gradient);
        }
    });
    let mut forget_gradient = None;
    let saved_gradients = cx.settings.nfo.gradients.clone();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for (name, preset) in GRADIENTS {
            let (rect, response) = ui.allocate_exact_size(vec2(54.0, 22.0), Sense::click());
            let chosen = state.gradient == preset;
            response.widget_info(|| {
                WidgetInfo::selected(Role::Button, true, chosen, format!("{name} gradient"))
            });
            fade(ui, rect.shrink(3.0), preset);
            outline(ui, palette, rect, chosen, response.hovered() || response.has_focus());
            if response.on_hover_text(name).clicked() {
                state.gradient = preset;
                state.typed = [None, None];
            }
        }
        for (idx, saved) in saved_gradients.iter().enumerate() {
            let preset = Gradient::new(saved.start, saved.end);
            let name = format!("Saved {} → {}", saved.start.to_hex(), saved.end.to_hex());
            let (rect, response) = ui.allocate_exact_size(vec2(54.0, 22.0), Sense::click());
            let chosen = state.gradient == preset;
            response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, &name));
            fade(ui, rect.shrink(3.0), preset);
            outline(ui, palette, rect, chosen, response.hovered() || response.has_focus());
            let clicked = response.clicked();
            response.on_hover_text(format!("{name}\nRight-click to forget")).context_menu(|ui| {
                if ui.button("Forget this gradient").clicked() {
                    forget_gradient = Some(idx);
                    ui.close();
                }
            });
            if clicked {
                state.gradient = preset;
                state.typed = [None, None];
            }
        }
    });
    if let Some(idx) = forget_gradient {
        cx.settings.nfo.gradients.remove(idx);
    }

    ui.add_space(4.0);
    let (kit, active) = (subject.kit, subject.active);
    let order = gradient::browser_order(kit, |id| library.nfo(Some(id)));
    let folders = |spread: Spread| -> Vec<Option<i64>> {
        let is_in = |depth: usize, id: i64| match spread {
            Spread::Selected => subject.selected.contains(&Some(id)),
            Spread::Inside => kit.folder(id).is_some_and(|folder| folder.parent == active),
            Spread::Main => depth == 0,
            Spread::All => true,
        };
        let kit_too = spread == Spread::Selected && subject.selected.contains(&None);
        let found = order.iter().filter(|(depth, id)| is_in(*depth, *id)).map(|(_, id)| Some(*id));
        kit_too.then_some(None).into_iter().chain(found).collect()
    };
    let name = name_of(kit, active);
    let title = |spread| match spread {
        Spread::Selected => "Selected folders".to_owned(),
        Spread::Inside => format!("Folders inside {name}"),
        Spread::Main => "Main folders".to_owned(),
        Spread::All => "All folders".to_owned(),
    };
    // The kit's own folders are the main ones already.
    let offered: Vec<Spread> = [Spread::Selected, Spread::Inside, Spread::Main, Spread::All]
        .into_iter()
        .filter(|&spread| !(spread == Spread::Inside && active.is_none()))
        .filter(|&spread| folders(spread).len() > 1)
        .collect();
    let chosen = state.spread.filter(|spread| offered.contains(spread));
    let current = chosen.or_else(|| offered.first().copied());
    let over = current.map(&folders).unwrap_or_default();
    preview(ui, palette, kit, state.gradient, &over);
    let mut change = None;
    ui.horizontal_wrapped(|ui| {
        if let Some(current) = current {
            combo(ui, "gradient_over", "Spread over", &title(current), 170.0, |ui| {
                let mut value = current;
                for &spread in &offered {
                    if choice(ui, &mut value, spread, &title(spread)) {
                        state.spread = Some(spread);
                    }
                }
            });
            let count = format::count(over.len(), "folder", "folders");
            if primary_button(ui, palette, &format!("Color {count}")).clicked() {
                let steps = state.gradient.steps(over.len());
                let colors = over.iter().copied().zip(steps.into_iter().map(Some));
                change = Some(recolored(library, colors));
            }
        } else {
            let text = "A gradient needs at least two folders in the kit.";
            ui.label(RichText::new(text).color(palette.muted));
        }
        let has_image = library.image_of(active).is_some();
        let text = if has_image { "Swap image for gradient bar" } else { "Add gradient bar" };
        let tip = format!("Gives {name} a small picture that really fades from color to color");
        if ui.button(text).on_hover_text(tip).clicked()
            && let Err(text) = add_bar(library, active, state.gradient)
        {
            cx.actions.push(Action::Report(text));
        }
    });
    let text = "An NFO file holds one color for a folder, so the gradient runs from folder to \
                folder. A gradient bar is an image, for a fade on a single folder. Hold Ctrl or \
                Shift in the list to select folders.";
    ui.label(RichText::new(text).small().color(palette.muted));
    change
}

/// Gives a folder a picture of the gradient. The project keeps one image for
/// each gradient, and none that was only tried.
fn add_bar(library: &mut Library, folder: Option<i64>, gradient: Gradient) -> Result<(), String> {
    let old = library
        .image_of(folder)
        .filter(|image| gradient::is_bar(&image.info.name))
        .map(|image| image.id);
    let image = bar_image(library, gradient)?;
    library.set_image(folder, Some(image)).map_err(|error| explain(&error))?;
    if let Some(old) = old
        && old != image
        && library.folders_with(old).is_empty()
    {
        library.delete_image(old).map_err(|error| explain(&error))?;
    }
    Ok(())
}

/// The project's image of a gradient, which is drawn if there is none yet.
pub(super) fn bar_image(library: &mut Library, gradient: Gradient) -> Result<i64, String> {
    let name = gradient.bar_name();
    let usable = |image: &&crate::database::models::Image| {
        image.info.name == name && image_engine::check(&library.image_path(image)).is_ok()
    };
    if let Some(image) = library.images().iter().find(usable) {
        return Ok(image.id);
    }
    let made = image_engine::store_drawn(gradient.bar(), &name, library.folder());
    let made = made.map_err(|error| format!("The gradient bar was not made: {error}."))?;
    library.add_image(made).map_err(|error| explain(&error))
}

/// The gradient, and under it the color and name that each folder gets.
fn preview(
    ui: &mut Ui,
    palette: Palette,
    kit: &Structure,
    gradient: Gradient,
    folders: &[Option<i64>],
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 14.0), Sense::hover());
    fade(ui, rect, gradient);
    if folders.is_empty() {
        return;
    }
    // Names need room. With many folders there are only their colors.
    let cell = width / folders.len() as f32;
    let named = cell >= 44.0;
    let height = if named { 34.0 } else { 14.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    for (at, (folder, color)) in folders.iter().zip(gradient.steps(folders.len())).enumerate() {
        let left = rect.left() + cell * at as f32;
        let gap = if cell > 8.0 { 2.0 } else { 0.0 };
        let block = Rect::from_min_size(pos2(left, rect.top()), vec2(cell - gap, 14.0));
        ui.painter().rect_filled(block, if gap > 0.0 { 3.0 } else { 0.0 }, rgb(color));
        if named {
            let room =
                Rect::from_min_max(pos2(left, block.bottom()), pos2(block.right(), rect.bottom()));
            ui.painter().with_clip_rect(room.intersect(ui.clip_rect())).text(
                room.left_center(),
                Align2::LEFT_CENTER,
                name_of(kit, *folder),
                FontId::proportional(12.0),
                palette.muted,
            );
        }
    }
}

/// Paints a gradient with the same colors that the folders get.
pub(super) fn fade(ui: &Ui, rect: Rect, gradient: Gradient) {
    const PARTS: usize = 24;
    let radius = 4.0_f32.min(rect.height() / 2.0);
    let ends = CornerRadius::same(radius as u8);
    // Round ends, and a mesh for the part between them.
    let left = Rect::from_min_size(rect.min, vec2(radius * 2.0, rect.height()));
    let right = Rect::from_min_max(pos2(rect.right() - radius * 2.0, rect.top()), rect.max);
    ui.painter().rect_filled(left, ends, rgb(gradient.start));
    ui.painter().rect_filled(right, ends, rgb(gradient.end));
    let middle = rect.shrink2(vec2(radius, 0.0));
    let mut mesh = Mesh::default();
    for (at, color) in gradient.steps(PARTS + 1).into_iter().enumerate() {
        let x = middle.left() + middle.width() * at as f32 / PARTS as f32;
        mesh.colored_vertex(pos2(x, rect.top()), rgb(color));
        mesh.colored_vertex(pos2(x, rect.bottom()), rgb(color));
        if at > 0 {
            let next = at as u32 * 2;
            mesh.add_triangle(next - 2, next - 1, next);
            mesh.add_triangle(next - 1, next, next + 1);
        }
    }
    ui.painter().add(Shape::mesh(mesh));
}

pub(super) fn rgb(color: Color) -> Color32 {
    Color32::from_rgb(color.red, color.green, color.blue)
}

/// Keeps a color in the palette.
pub(super) fn add_saved(settings: &mut crate::config::Settings, color: Color) {
    let saved = &mut settings.nfo.colors;
    if saved.len() < MAX_SAVED && !saved.contains(&color) {
        saved.push(color);
    }
}

/// Whether a gradient already appears in built-in presets or saved custom presets.
pub(super) fn is_known_gradient(settings: &crate::config::Settings, gradient: Gradient) -> bool {
    GRADIENTS.iter().any(|(_, preset)| *preset == gradient)
        || settings.nfo.gradients.iter().any(|g| g.start == gradient.start && g.end == gradient.end)
}

/// Saves a custom gradient preset in settings.
pub(super) fn add_saved_gradient(settings: &mut crate::config::Settings, gradient: Gradient) {
    if !is_known_gradient(settings, gradient) && settings.nfo.gradients.len() < MAX_SAVED_GRADIENTS
    {
        settings.nfo.gradients.push(SavedGradient { start: gradient.start, end: gradient.end });
    }
}
