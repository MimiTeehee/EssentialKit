//! The player: a large waveform, transport, and the samples the library shows.

use eframe::egui::{
    Align, Align2, FontId, Label, Layout, Margin, Rect, RichText, Role, ScrollArea, Sense, Stroke,
    Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext, glass, library,
    player::{self, Glyph},
    shortcuts, theme,
    widgets::{checkbox, empty_state, import_menu, page_header, primary_button},
};
use crate::{
    config::Command,
    core::{library::Library, module::Module, waveform::Waveform},
    database::models::Sample,
    utils::format,
};

pub struct State {
    sample: Option<i64>,
    /// The visible part of the waveform, from 0 to 1.
    view: (f64, f64),
    /// Part that was played at the last frame.
    played: Option<f64>,
}

impl Default for State {
    fn default() -> Self {
        Self { sample: None, view: (0.0, 1.0), played: None }
    }
}

pub fn show(
    state: &mut State,
    samples: &mut library::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    page_header(ui, cx.palette, Module::AudioPreview);
    let Some(library) = cx.library.take() else {
        let text = "Open a project to listen to its samples.";
        empty_state(ui, cx.palette, "No project is open", text, |ui| {
            if primary_button(ui, cx.palette, "New project…").clicked() {
                cx.actions.push(Action::NewProject);
            }
            if ui.button("Open project…").clicked() {
                cx.actions.push(Action::ChooseProject);
            }
        });
        return;
    };
    let library: &Library = library;
    samples.prepare(library);
    if library.samples().is_empty() {
        let text = "Import samples to listen to them here.";
        return empty_state(ui, cx.palette, "No samples yet", text, |ui| import_menu(ui, cx));
    }
    if samples.view().is_empty() {
        let text = "The search and filters in the Library hide every sample.";
        return empty_state(ui, cx.palette, "Nothing to play", text, |ui| {
            if ui.button("Go to the Library").clicked() {
                cx.actions.push(Action::Navigate(Module::Library));
            }
        });
    }
    let auto = cx.settings.audio.play_on_select;
    samples.playback_keys(ui, library, cx.audio, auto);
    let row = samples.focused(library).unwrap_or(0);
    let sample = &library.samples()[samples.view()[row]];
    if state.sample != Some(sample.id) {
        *state = State { sample: Some(sample.id), ..State::default() };
    }

    glass::show(ui, cx.palette, Margin::same(16), |ui| {
        title(ui, cx, library, sample);
        if library.is_missing(sample.id) {
            ui.colored_label(cx.palette.warning, "This file is missing. It was moved or deleted.");
        }
        let room = ui.available_height();
        // The controls and a few rows of the list need the rest.
        let height = (room * 0.4).min(room - 310.0).round().clamp(80.0, 340.0);
        wave(state, ui, cx, library, sample, height);
        transport(samples, ui, cx, library, sample, row);
    });
    ui.add_space(6.0);
    list(samples, ui, cx, library, sample.id);
}

fn title(ui: &mut Ui, cx: &PageContext<'_>, library: &Library, sample: &Sample) {
    let category = library.category(sample.category).map_or("", |category| &category.name);
    let facts =
        format!("{category} · {} · {}", sample.info.format.label(), format::size(sample.info.size));
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(facts).color(cx.palette.muted));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let name = RichText::new(&sample.info.name).font(theme::strong(18.0));
                ui.add(Label::new(name).truncate());
            });
        });
    });
}

fn wave(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    sample: &Sample,
    height: f32,
) {
    let (response, waveform) =
        player::waveform(ui, cx.palette, cx.audio, library, sample, height, state.view);
    let Some(waveform) = waveform else {
        ui.add_space(38.0);
        return;
    };
    let rect = response.rect;
    if response.hovered() {
        let (zoom, scroll, pointer) = ui.input(|input| {
            (input.zoom_delta(), input.smooth_scroll_delta(), input.pointer.hover_pos())
        });
        let around = pointer.map_or(0.5, |p| f64::from((p.x - rect.left()) / rect.width()));
        // The wheel zooms at the pointer. Sideways, or with Shift, it moves.
        let zoom = zoom * (scroll.y / 200.0).exp();
        if zoom != 1.0 {
            state.zoom(f64::from(zoom), around, &waveform);
        }
        if scroll.x != 0.0 {
            state.shift(-f64::from(scroll.x / rect.width()));
        }
    }
    if response.dragged() {
        state.shift(-f64::from(response.drag_delta().x / rect.width()));
    }
    let played = cx.audio.position(sample.id).map(|now| now / waveform.seconds());
    state.follow(played);

    let (from, to) = state.view;
    ruler(ui, cx, rect, from * waveform.seconds(), to * waveform.seconds());
    ui.horizontal(|ui| {
        let whole = to - from >= 1.0;
        let closest = to - from <= waveform.closest_zoom() * 1.001;
        ui.add_enabled_ui(!closest, |ui| {
            if ui.button("Zoom in").clicked() {
                state.zoom(2.0, 0.5, &waveform);
            }
        });
        ui.add_enabled_ui(!whole, |ui| {
            if ui.button("Zoom out").clicked() {
                state.zoom(0.5, 0.5, &waveform);
            }
            if ui.button("Show all").clicked() {
                state.view = (0.0, 1.0);
            }
        });
        let hint = if whole {
            "Click to play from there. Scroll to zoom."
        } else {
            "Click to play from there. Drag to move."
        };
        ui.add(Label::new(RichText::new(hint).small().color(cx.palette.muted)).truncate());
    });
}

impl State {
    /// Zooms by a factor. `around` is the place on screen that stays put.
    fn zoom(&mut self, factor: f64, around: f64, waveform: &Waveform) {
        let (from, to) = self.view;
        let width = ((to - from) / factor).clamp(waveform.closest_zoom(), 1.0);
        let start = from + (to - from - width) * around;
        self.view = (start, start + width);
        self.shift(0.0);
    }

    /// Moves by a part of what is visible, but not past the ends.
    fn shift(&mut self, by: f64) {
        let width = self.view.1 - self.view.0;
        let start = (self.view.0 + by * width).clamp(0.0, 1.0 - width);
        self.view = (start, start + width);
    }

    /// Turns the page when playback runs out of view. Leaves the user alone who
    /// has moved elsewhere.
    fn follow(&mut self, played: Option<f64>) {
        let visible = |at: f64| (self.view.0..=self.view.1).contains(&at);
        if let (Some(before), Some(now)) = (self.played, played)
            && visible(before)
            && now > self.view.1
            && now > before
        {
            let width = self.view.1 - self.view.0;
            self.shift((now - self.view.0) / width);
        }
        self.played = played;
    }
}

/// Times along the bottom of the waveform, `from` and `to` in seconds.
fn ruler(ui: &mut Ui, cx: &PageContext<'_>, wave: Rect, from: f64, to: f64) {
    let (rect, _) = ui.allocate_exact_size(vec2(wave.width(), 14.0), Sense::hover());
    let Some((step, decimals)) = ruler_step(to - from, wave.width()) else { return };
    let mut mark = (from / step).ceil();
    while mark * step < to {
        let time = mark * step;
        let x = rect.left() + ((time - from) / (to - from)) as f32 * rect.width();
        ui.painter().vline(x, rect.top()..=rect.top() + 4.0, Stroke::new(1.0, cx.palette.line));
        // Would be cut off at the edge.
        if x < rect.right() - 40.0 {
            let whole = time.round() as u64;
            let text = if to >= 60.0 && step >= 1.0 {
                format!("{}:{:02}", whole / 60, whole % 60)
            } else {
                format!("{time:.decimals$} s")
            };
            let at = pos2(x + 3.0, rect.top());
            let font = FontId::proportional(11.0);
            ui.painter().text(at, Align2::LEFT_TOP, text, font, cx.palette.muted);
        }
        mark += 1.0;
    }
}

/// A round number of seconds between marks, and the decimals it needs.
fn ruler_step(seconds: f64, width: f32) -> Option<(f64, usize)> {
    const SPACING: f64 = 70.0;
    let least = seconds * SPACING / f64::from(width);
    if !least.is_finite() || least <= 0.0 {
        return None;
    }
    let scale = 10_f64.powf(least.log10().floor());
    let step = [1.0, 2.0, 5.0, 10.0].map(|n| n * scale).into_iter().find(|step| *step >= least)?;
    Some((step, (-step.log10().floor()).max(0.0) as usize))
}

fn transport(
    samples: &mut library::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    sample: &Sample,
    row: usize,
) {
    let palette = cx.palette;
    let auto = cx.settings.audio.play_on_select;
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(row > 0, |ui| {
            if player::button(ui, palette, Glyph::Previous, "Previous", "Up").clicked() {
                samples.go_to(row - 1, library, cx.audio, auto);
            }
        });
        let playing = cx.audio.is_playing(sample.id);
        let (glyph, name) = if playing { (Glyph::Pause, "Pause") } else { (Glyph::Play, "Play") };
        if player::button(ui, palette, glyph, name, &shortcuts::text(ui.ctx(), Command::PlayPause))
            .clicked()
        {
            cx.audio.toggle(library, sample.id);
        }
        if player::button(
            ui,
            palette,
            Glyph::Stop,
            "Stop",
            &shortcuts::text(ui.ctx(), Command::Stop),
        )
        .clicked()
        {
            cx.audio.player.stop();
        }
        ui.add_enabled_ui(row + 1 < samples.view().len(), |ui| {
            if player::button(ui, palette, Glyph::Next, "Next", "Down").clicked() {
                samples.go_to(row + 1, library, cx.audio, auto);
            }
        });
        player::clock(ui, palette, cx.audio, sample);
        ui.add_space(10.0);
        let mut volume = cx.audio.volume();
        let mut muted = volume == 0;
        let vol_w = if ui.max_rect().width() < 560.0 { 104.0 } else { 142.0 };
        let vr = theme::draw_tahoe_volume_pill(
            ui,
            eframe::egui::Id::unique("audio_preview_vol"),
            &mut volume,
            &mut muted,
            vol_w,
            ui.max_rect().width() >= 560.0,
            palette,
        );
        if vr.volume_changed || vr.mute_toggled {
            let eff = if muted { 0 } else { volume.max(if vr.mute_toggled { 75 } else { 0 }) };
            cx.audio.set_volume(eff);
            cx.settings.audio.volume = eff;
        }
        ui.add_space(10.0);
        checkbox(ui, &mut cx.settings.audio.play_on_select, "Play when selected");
    });
}

const ROW: f32 = 26.0;

fn list(
    samples: &mut library::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    current: i64,
) {
    let palette = cx.palette;
    let shown = format::count(samples.view().len(), "sample", "samples");
    let text = format!("{shown} from the Library, with its search and filters");
    ui.label(RichText::new(text).small().color(palette.muted));
    let mut clicked = None;
    glass::show(ui, palette, Margin::same(8), |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = ScrollArea::vertical().id_salt("up_next").auto_shrink(false);
        if let Some(row) = samples.take_scroll() {
            // Centered, so that what comes next is visible as well.
            let offset = (row as f32 + 0.5) * ROW - ui.available_height() / 2.0;
            area = area.vertical_scroll_offset(offset.max(0.0));
        }
        area.show_rows(ui, ROW, samples.view().len(), |ui, rows| {
            for row in rows {
                let sample = &library.samples()[samples.view()[row]];
                if entry(ui, cx, library, sample, sample.id == current) {
                    clicked = Some(row);
                }
            }
        });
    });
    if let Some(row) = clicked {
        samples.go_to(row, library, cx.audio, cx.settings.audio.play_on_select);
        // It is where the user clicked, so it should stay there.
        samples.take_scroll();
    }
}

/// One sample of the list. Returns whether it was clicked.
fn entry(
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    sample: &Sample,
    current: bool,
) -> bool {
    let palette = cx.palette;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, current, sample.info.name.as_str())
    });
    glass::row(ui.painter(), palette, rect, &response, current);
    let inner = rect.shrink2(vec2(10.0, 0.0));
    let layout = Layout::right_to_left(Align::Center);
    ui.scope_builder(UiBuilder::new().max_rect(inner).layout(layout), |ui| {
        let quiet = |text: String| {
            Label::new(RichText::new(text).color(palette.muted)).selectable(false).truncate()
        };
        ui.add_sized([64.0, ROW], quiet(format::duration(sample.info.duration_ms)));
        let missing = library.is_missing(sample.id);
        ui.allocate_ui(vec2(110.0, ROW), |ui| {
            if !missing {
                player::thumbnail(ui, palette, cx.audio, library, sample);
            }
        });
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let color = if missing { palette.warning } else { palette.text };
            let name = RichText::new(&sample.info.name).color(color);
            ui.add(Label::new(name).selectable(false).truncate());
        });
    });
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruler_marks_are_round_and_far_enough_apart() {
        assert_eq!(ruler_step(0.5, 700.0), Some((0.05, 2)));
        assert_eq!(ruler_step(10.0, 700.0), Some((1.0, 0)));
        assert_eq!(ruler_step(0.0, 700.0), None);
        for seconds in [0.003, 0.7, 42.0, 5000.0] {
            let (step, _) = ruler_step(seconds, 640.0).unwrap();
            let apart = step / seconds * 640.0;
            assert!((69.9..=180.0).contains(&apart), "{seconds}: {apart}");
        }
    }

    #[test]
    fn the_view_stays_inside_and_follows_playback() {
        let mut state = State { view: (0.0, 0.25), ..State::default() };
        state.shift(-3.0);
        assert_eq!(state.view, (0.0, 0.25));
        state.follow(Some(0.2));
        state.follow(Some(0.26));
        assert!((state.view.0 - 0.26).abs() < 1e-9, "{:?}", state.view);
        state.shift(100.0);
        assert_eq!(state.view, (0.75, 1.0));
        // The user looks elsewhere.
        state.follow(Some(0.3));
        assert_eq!(state.view, (0.75, 1.0));
    }
}
