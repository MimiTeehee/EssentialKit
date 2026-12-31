//! The editor on the audio page: how much of a sample the kit gets, and the
//! longest that the samples of its category or folder can be.
//!
//! Only the settings of the project change, never an audio file. They are stored
//! once a handle or number is let go. Times are in milliseconds here, as shown.

use eframe::egui::{
    Button, CornerRadius, CursorIcon, DragValue, EventFilter, Key, Label, Modifiers, Rect,
    Response, RichText, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo,
};

use super::{Action, theme::Palette, widgets::checkbox};
use crate::{
    core::{
        audio_trim::Trim,
        library::{Library, TrimSource},
    },
    database::models::Sample,
    utils::format,
};

/// Start and end of what is kept.
type Span = [f64; 2];

/// Closer to the end than what is shown of a number is the end.
const SAME: f64 = 0.05;
/// Around a handle, where it can be taken hold of. Less on the side that is
/// kept, where a click plays.
const REACH: (f32, f32) = (8.0, 4.0);
/// From here on, two groups fit in one row.
const SIDE_BY_SIDE: f32 = 800.0;

#[derive(Default)]
pub struct State {
    /// What is being dragged or typed, and not stored yet.
    span: Option<Span>,
    /// From the handle to where the pointer took hold of it.
    grip: f32,
    longest: Option<(TrimSource, f64)>,
    /// How many samples each group shortens, and has, at a revision.
    counts: Option<(u64, Vec<[usize; 2]>)>,
}

impl State {
    pub fn is_held(&self) -> bool {
        self.span.is_some()
    }

    /// Remembers what the controls made of a cut, or asks to store it once none
    /// of them is held any more.
    pub fn settle(
        &mut self,
        library: &Library,
        sample: &Sample,
        cut: &Cut,
        held: bool,
        edits: &mut Vec<Edit>,
    ) {
        self.span = held.then_some(cut.span);
        if !held && cut.span != cut.stored {
            edits.push(Edit::Own(cut.own(library, sample)));
        }
    }
}

/// How the sample on the page is cut, also while that is being changed.
pub struct Cut {
    span: Span,
    stored: Span,
    /// The length of the file.
    total: f64,
}

impl Cut {
    pub fn new(state: &State, library: &Library, sample: &Sample, total: f64) -> Self {
        let stored = library.trim_of(sample).map_or([0.0, total], |trim| {
            let end = (trim.end as f64 / 1000.0).min(total);
            [(trim.start as f64 / 1000.0).min(end - least(total)).max(0.0), end]
        });
        Self { span: state.span.unwrap_or(stored), stored, total }
    }

    pub fn kept(&self) -> f64 {
        self.span[1] - self.span[0]
    }

    /// Moves one end as far as it can go.
    fn move_end(&mut self, side: usize, to: f64) {
        self.span = moved(self.span, side, to, self.total);
    }

    /// The trim to store for the sample. All of it needs none, unless its folder
    /// or category would shorten it then.
    fn own(&self, library: &Library, sample: &Sample) -> Option<Trim> {
        let [start, end] = self.span;
        let file = sample.info.duration_ms.map_or(0, |ms| (ms + 1) * 1000);
        let whole = file.max((self.total * 1000.0).ceil() as u64);
        let mut trim = Trim::from_seconds(start / 1000.0, end / 1000.0);
        if end > self.total - SAME {
            trim.end = whole;
        }
        let folder = folder_of(library, sample).and_then(|folder| library.folder_length(folder));
        let rule = folder.or_else(|| library.category_length(sample.category));
        let shortens = rule.is_some_and(|length| length < whole);
        (trim.start > 0 || trim.end < whole || shortens).then_some(trim)
    }
}

pub enum Edit {
    Own(Option<Trim>),
    Longest(TrimSource, Option<u64>),
}

/// How long a sample is in the kit, if that is shorter than its file.
pub fn shortened(library: &Library, sample: &Sample) -> Option<u64> {
    let trim = library.trim_of(sample)?;
    let whole = sample.info.duration_ms?;
    let kept = (trim.end / 1000).min(whole).saturating_sub(trim.start / 1000);
    (kept < whole).then_some(kept)
}

/// Stores what was asked for while the page was drawn.
pub fn apply(edits: Vec<Edit>, library: &mut Library, sample: i64, actions: &mut Vec<Action>) {
    for edit in edits {
        let result = match edit {
            Edit::Own(trim) => library.set_trim(sample, trim),
            Edit::Longest(TrimSource::Folder(id), length) => library.set_folder_length(id, length),
            Edit::Longest(TrimSource::Category(id), length) => {
                library.set_category_length(id, length)
            }
            // That is `Own`.
            Edit::Longest(TrimSource::Sample, _) => Ok(()),
        };
        if let Err(error) = result {
            tracing::error!(%error, "could not store a trim");
            actions.push(Action::Report(format!("The trim was not saved: {error}.")));
        }
    }
}

fn folder_of(library: &Library, sample: &Sample) -> Option<i64> {
    library.structure()?.folder_of(sample)
}

/// The shortest part that can be kept of a file of this length.
fn least(total: f64) -> f64 {
    (Trim::SHORTEST as f64 / 1000.0).min(total)
}

/// Moves one end, but not past the other or out of the file.
fn moved([start, end]: Span, side: usize, to: f64, total: f64) -> Span {
    if side == 0 {
        [to.min(end - least(total)).max(0.0), end]
    } else {
        [start, to.max(start + least(total)).min(total)]
    }
}

/// Dims what is cut off on the waveform in `rect`, and lets both ends be dragged.
/// `view` is the visible part. Returns whether one of them is held.
pub fn handles(
    state: &mut State,
    ui: &Ui,
    palette: Palette,
    rect: Rect,
    view: (f64, f64),
    sample: i64,
    cut: &mut Cut,
) -> bool {
    let total = cut.total;
    let width = f64::from(rect.width());
    let visible = (view.1 - view.0) * total;
    let place = |ms: f64| rect.left() + ((ms - view.0 * total) / visible * width) as f32;
    let time = |x: f32| view.0 * total + f64::from(x - rect.left()) / width * visible;
    let mut held = false;
    let mut shown = Vec::new();
    for (side, name) in ["Trim start", "Trim end"].into_iter().enumerate() {
        let x = place(cut.span[side]);
        // Being a little off is only rounding.
        if !rect.x_range().expand(0.5).contains(x) {
            continue;
        }
        // Two that are close to each other share what is between them.
        let between = (place(cut.span[1]) - place(cut.span[0])) / 2.0;
        let inside = REACH.1.min(between);
        let (before, after) = if side == 0 { (REACH.0, inside) } else { (inside, REACH.0) };
        let area = Rect::from_x_y_ranges(x - before..=x + after, rect.y_range());
        // Another sample must not get the drag.
        let id = ui.scope_id().with((name, sample));
        let response = ui.interact(area, id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Splitter, true, name));
        if response.drag_started()
            && let Some(origin) = ui.input(|input| input.pointer.press_origin())
        {
            state.grip = origin.x - x;
        }
        if (response.dragged() || response.drag_stopped())
            && let Some(pointer) = response.interact_pointer_pos()
        {
            let to = (pointer.x - state.grip).clamp(rect.left(), rect.right());
            cut.move_end(side, time(to));
        }
        held |= response.dragged();
        if response.has_focus() {
            // Otherwise they go to the next control.
            let filter = EventFilter { horizontal_arrows: true, ..EventFilter::default() };
            ui.memory_mut(|memory| memory.set_focus_lock_filter(id, filter));
            let (steps, down) = ui.input_mut(|input| {
                let mut count = |key| input.count_and_consume_key(Modifiers::NONE, key) as f64;
                let steps = count(Key::ArrowRight) - count(Key::ArrowLeft);
                (steps, input.key_down(Key::ArrowRight) || input.key_down(Key::ArrowLeft))
            });
            if steps != 0.0 {
                let step = (visible / width).max(1.0);
                cut.move_end(side, cut.span[side] + steps * step);
            }
            held |= down;
        }
        let active = response.hovered() || response.dragged() || response.has_focus();
        shown.push((side, active));
        let hint = if side == 0 { "Drag to trim the start" } else { "Drag to trim the end" };
        response.on_hover_cursor(CursorIcon::ResizeHorizontal).on_hover_text(hint);
    }

    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let [from, to] = cut.span.map(|ms| place(ms).clamp(rect.left(), rect.right()));
    let dim = palette.surface.gamma_multiply(0.72);
    let round = CornerRadius::same(10);
    let left = Rect::from_x_y_ranges(rect.left()..=from, rect.y_range());
    painter.rect_filled(left, CornerRadius { ne: 0, se: 0, ..round }, dim);
    let right = Rect::from_x_y_ranges(to..=rect.right(), rect.y_range());
    painter.rect_filled(right, CornerRadius { nw: 0, sw: 0, ..round }, dim);
    for (side, active) in shown {
        let trims = if side == 0 { cut.span[0] > 0.0 } else { cut.span[1] < total - SAME };
        let color = match (active, trims) {
            (true, _) => palette.text,
            (false, true) => palette.accent,
            (false, false) => palette.muted.gamma_multiply(0.45),
        };
        // On the side that is kept, so that it is also seen at the very ends.
        let x = place(cut.span[side]);
        let inside = |width: f32| if side == 0 { x..=x + width } else { x - width..=x };
        painter.rect_filled(Rect::from_x_y_ranges(inside(1.5), rect.y_range()), 0.0, color);
        let center = rect.center().y;
        let grip = Rect::from_x_y_ranges(inside(5.0), center - 11.0..=center + 11.0);
        painter.rect_filled(grip, 2.5, color);
        if active {
            let edge = Stroke::new(1.0, palette.accent);
            painter.rect_stroke(grip, 2.5, edge, StrokeKind::Inside);
        }
    }
    held
}

/// A number of milliseconds, which only counts once it is typed completely.
/// Returns whether it is being changed right now.
fn number(ui: &mut Ui, value: &mut f64, from: f64, to: f64) -> (Response, bool) {
    let drag = DragValue::new(value)
        .range(from..=to)
        // What is stored must not change by looking at it.
        .clamp_existing_to_range(false)
        .max_decimals(1)
        .suffix(" ms")
        .update_while_editing(false);
    let response = ui.add(drag);
    let held = response.dragged() || response.has_focus();
    (response, held)
}

/// The same ends as numbers, and what else is to say about the trim. Returns
/// whether one of them is held.
pub fn row(
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    sample: &Sample,
    cut: &mut Cut,
    edits: &mut Vec<Edit>,
) -> bool {
    let mut held = false;
    ui.horizontal(|ui| {
        let quiet = |text: String| RichText::new(text).small().color(palette.muted);
        ui.label("Trim");
        for (side, name) in ["Start", "End"].into_iter().enumerate() {
            ui.label(quiet(name.to_owned()));
            let limit = |to| moved(cut.span, side, to, cut.total)[side];
            let (from, to) = (limit(0.0), limit(cut.total));
            let (response, busy) = number(ui, &mut cut.span[side], from, to);
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.set_label(format!("{name} in milliseconds"));
            });
            held |= busy;
        }
        let kept = format::duration(Some(cut.kept().round() as u64));
        ui.label(kept).on_hover_text("What is kept");
        let source = library.trim_and_source(sample).map(|(_, source)| source);
        let own = source == Some(TrimSource::Sample);
        let reset = ui.add_enabled(own, Button::new("Reset"));
        if reset.on_hover_text("Takes away the trim of this sample").clicked() {
            edits.push(Edit::Own(None));
        }
        let source = source.filter(|_| shortened(library, sample).is_some());
        // None of them is the sample itself.
        let group = groups(library, sample).into_iter().find(|group| Some(group.rule) == source);
        let mut text = group.map_or_else(String::new, |group| format!("From the {}. ", group.name));
        text.push_str("Your audio files stay as they are. Trims are used when the kit is written.");
        ui.add(Label::new(quiet(text)).truncate());
    });
    held
}

/// Samples that can share a longest length.
struct Group {
    rule: TrimSource,
    name: String,
    length: Option<u64>,
}

/// The category of a sample, and its folder in the kit.
fn groups(library: &Library, sample: &Sample) -> Vec<Group> {
    let category = library.category(sample.category).map(|category| Group {
        rule: TrimSource::Category(category.id),
        name: format!("category “{}”", short(&category.name)),
        length: library.category_length(category.id),
    });
    let folder = folder_of(library, sample)
        .and_then(|folder| library.structure()?.folder(folder))
        .map(|folder| Group {
            rule: TrimSource::Folder(folder.id),
            name: format!("folder “{}”", short(&folder.name)),
            length: library.folder_length(folder.id),
        });
    category.into_iter().chain(folder).collect()
}

/// A name that leaves room for what is next to it.
fn short(name: &str) -> String {
    const LONGEST: usize = 20;
    if name.chars().count() <= LONGEST {
        return name.to_owned();
    }
    name.chars().take(LONGEST - 1).chain(['…']).collect()
}

fn count(library: &Library, rule: TrimSource) -> [usize; 2] {
    let mut counts = [0, 0];
    for sample in library.samples() {
        let member = match rule {
            TrimSource::Folder(folder) => folder_of(library, sample) == Some(folder),
            TrimSource::Category(category) => sample.category == category,
            TrimSource::Sample => false,
        };
        if member {
            counts[1] += 1;
            // Some follow another rule.
            let follows = library.trim_and_source(sample).is_some_and(|(_, by)| by == rule);
            counts[0] += usize::from(follows && shortened(library, sample).is_some());
        }
    }
    counts
}

/// How many rows [`longest`] needs.
pub fn rows(library: &Library, sample: &Sample, width: f32) -> usize {
    if width >= SIDE_BY_SIDE { 1 } else { 1 + usize::from(folder_of(library, sample).is_some()) }
}

/// The longest length for the category and folder of a sample. `kept` is what a
/// new one starts with, and is not known of a file that can't be read.
pub fn longest(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    sample: &Sample,
    kept: Option<f64>,
    edits: &mut Vec<Edit>,
) {
    let groups = groups(library, sample);
    let revision = library.revision();
    let counts = match state.counts.take() {
        Some((at, counts)) if at == revision => counts,
        _ => groups.iter().map(|group| count(library, group.rule)).collect(),
    };
    let mut held = None;
    let mut draw = |ui: &mut Ui, group: &Group, counts: [usize; 2]| {
        ui.horizontal(|ui| {
            held = held.or(limit(state.longest, ui, palette, group, counts, kept, edits));
        });
    };
    if groups.len() > 1 && ui.available_width() >= SIDE_BY_SIDE {
        ui.columns(groups.len(), |columns| {
            for ((ui, group), counts) in columns.iter_mut().zip(&groups).zip(&counts) {
                draw(ui, group, *counts);
            }
        });
    } else {
        for (group, counts) in groups.iter().zip(&counts) {
            draw(ui, group, *counts);
        }
    }
    state.longest = held;
    state.counts = Some((revision, counts));
}

/// The controls of one group. Returns the length while it is being changed.
fn limit(
    state: Option<(TrimSource, f64)>,
    ui: &mut Ui,
    palette: Palette,
    group: &Group,
    [shortened, all]: [usize; 2],
    kept: Option<f64>,
    edits: &mut Vec<Edit>,
) -> Option<(TrimSource, f64)> {
    let mut on = group.length.is_some();
    let possible = on || kept.is_some();
    let text = format!("Longest in {}", group.name);
    let switch = ui.add_enabled_ui(possible, |ui| checkbox(ui, &mut on, text)).inner;
    let hint = "Longer samples are cut off there. One with a trim of its own keeps that, and a \
                folder goes before a category. Folders inside a folder have their own.";
    let switch = switch.on_hover_text(hint);
    if switch.changed() {
        let length = kept.filter(|_| on).map(|ms| ms.ceil().max(1.0) as u64 * 1000);
        edits.push(Edit::Longest(group.rule, length));
        return None;
    }
    let mut held = None;
    let mut text = format::count(all, "sample", "samples");
    if let Some(length) = group.length {
        let length = length as f64 / 1000.0;
        let pending = state.filter(|(rule, _)| *rule == group.rule).map(|(_, value)| value);
        let mut value = pending.unwrap_or(length);
        // An hour is longer than any sample.
        let (field, busy) = number(ui, &mut value, 1.0, 3_600_000.0);
        field.labelled_by(switch.id).on_hover_text(hint);
        if busy {
            held = Some((group.rule, value));
        } else if value != length {
            let length = (value * 1000.0).round() as u64;
            edits.push(Edit::Longest(group.rule, Some(length)));
        }
        text = format!("shortens {shortened} of {all}");
    }
    ui.add(Label::new(RichText::new(text).small().color(palette.muted)).truncate());
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ends_stay_in_the_file_and_apart() {
        assert_eq!(moved([0.0, 500.0], 1, 9000.0, 500.0), [0.0, 500.0]);
        assert_eq!(moved([100.0, 500.0], 1, 20.0, 500.0), [100.0, 101.0]);
        assert_eq!(moved([100.0, 300.0], 0, 400.0, 500.0), [299.0, 300.0]);
        assert_eq!(moved([100.0, 300.0], 0, -4.0, 500.0), [0.0, 300.0]);
        // A file that is shorter than the shortest trim.
        assert_eq!(moved([0.0, 0.4], 0, 0.3, 0.4), [0.0, 0.4]);
        assert_eq!(moved([0.0, 0.4], 1, 0.1, 0.4), [0.0, 0.4]);
    }

    #[test]
    fn long_names_leave_room() {
        assert_eq!(short("Kicks"), "Kicks");
        assert_eq!(short("Äxtremely long name of a folder"), "Äxtremely long name…");
    }
}
