//! Playback controls and waveforms, shared by the library and the audio page.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use egui::{
    Align2, Color32, Context, CursorIcon, FontId, Mesh, Painter, Rect, Response, RichText, Role,
    Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

use super::{
    sf_svg::{SfSymbol, paint_sf_rotated},
    theme::{self, Palette},
};
use crate::{
    core::{
        audio_engine::{Output, Player, Status},
        audio_trim::Trim,
        flp_synth::FlpPlayer,
        library::Library,
        waveform::{Loaded, Waveform, Waveforms},
    },
    database::models::Sample,
    utils::format,
};

/// Everything about sound that outlives a page.
pub struct Audio {
    pub player: Player,
    pub flp_player: FlpPlayer,
    pub waveforms: Waveforms,
    volume: u8,
    /// How loud the sample is that plays: now and at two moments just before.
    /// They rise at once and fall smoothly.
    levels: [f32; 3],
    /// Of the samples that have one, for the clock. From this project at this
    /// revision.
    trims: HashMap<i64, Trim>,
    trims_from: Option<(PathBuf, u64)>,
}

impl Audio {
    pub fn new(ctx: &Context, output: Output, waveforms: &Path, volume: u8) -> Self {
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        let mut player = Player::new(output, wake.clone());
        player.set_volume(volume);
        let flp_player = FlpPlayer::new(output, volume, wake.clone());
        Self {
            player,
            flp_player,
            waveforms: Waveforms::new(waveforms.to_path_buf(), wake),
            volume,
            levels: [0.0; 3],
            trims: HashMap::new(),
            trims_from: None,
        }
    }

    /// Call once in every frame.
    pub fn poll(&mut self, ctx: &Context, library: Option<&Library>) {
        self.waveforms.poll();
        self.read_trims(library);
        let peaks = library.and_then(|library| self.peaks(library)).unwrap_or_default();
        let seconds = ctx.input(|input| input.stable_dt).min(0.1);
        for ((level, peak), fall) in self.levels.iter_mut().zip(peaks).zip([5.0, 9.0, 7.0]) {
            *level = peak.max(*level * (-fall * seconds).exp());
            if *level < 0.01 {
                *level = 0.0;
            } else {
                ctx.request_repaint();
            }
        }
        if self.player.status() == Status::Playing || self.flp_player.status() == Status::Playing {
            // The position moves, and the end has to be noticed (~30 FPS for smooth playhead/meter).
            ctx.request_repaint_after(std::time::Duration::from_millis(33));
        }
    }

    fn read_trims(&mut self, library: Option<&Library>) {
        let from = library.map(|library| (library.folder(), library.revision()));
        let known = self.trims_from.as_ref().map(|(folder, revision)| (&**folder, *revision));
        if from == known {
            return;
        }
        let samples = library.into_iter().flat_map(|library| {
            let trim = |sample: &Sample| Some((sample.id, library.trim_of(sample)?));
            library.samples().iter().filter_map(trim)
        });
        self.trims = samples.collect();
        self.trims_from = from.map(|(folder, revision)| (folder.to_path_buf(), revision));
    }

    /// The peaks of the few milliseconds that are playing now, and of two
    /// moments just before.
    fn peaks(&mut self, library: &Library) -> Option<[f32; 3]> {
        if self.player.status() != Status::Playing {
            return None;
        }
        let sample = library.sample(self.player.sample()?)?;
        let Loaded::Ready(waveform) = self.waveforms.get(&library.path_of(sample)) else {
            return None;
        };
        let (now, length) = (self.player.position(), waveform.seconds());
        Some([0.0, 0.05, 0.1].map(|before| {
            let at = now - before;
            if at < 0.0 || length <= 0.0 {
                return 0.0;
            }
            let (low, high) = waveform.range(at / length, ((at + 0.03) / length).min(1.0));
            let peak = high.max(-low);
            if peak.is_finite() { peak.clamp(0.0, 1.0) } else { 0.0 }
        }))
    }

    /// How loud it is now, from 0 to 1. Falls smoothly after the sound.
    pub fn level(&self) -> f32 {
        self.levels[0]
    }

    /// The three bars of a meter, or nothing when it is quiet.
    pub fn meter(&self) -> Option<[f32; 3]> {
        self.levels.iter().any(|level| *level > 0.0).then_some(self.levels)
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn set_volume(&mut self, percent: u8) {
        self.volume = percent;
        self.player.set_volume(percent);
        self.flp_player.set_volume(percent);
    }

    /// Plays the part of a sample that its trim keeps, from `start` seconds of the
    /// whole file on. Any time that was cut off is the start of that part.
    pub fn play(&mut self, library: &Library, sample: i64, start: f64) {
        if let Some(found) = library.sample(sample) {
            self.flp_player.pause();
            let trim = library.trim_of(found);
            self.player.play_part(sample, &library.path_of(found), start, trim);
        }
    }

    /// Plays a sample, or pauses it if it is playing.
    pub fn toggle(&mut self, library: &Library, sample: i64) {
        match self.status(sample) {
            Status::Stopped => self.play(library, sample, 0.0),
            status => self.player.set_paused(status != Status::Paused),
        }
    }

    /// Status of one sample. Every other one is stopped.
    pub fn status(&self, sample: i64) -> Status {
        if self.player.sample() == Some(sample) { self.player.status() } else { Status::Stopped }
    }

    pub fn is_playing(&self, sample: i64) -> bool {
        matches!(self.status(sample), Status::Playing | Status::Loading)
    }

    /// Where the sample is at, in seconds, unless it is stopped.
    pub fn position(&self, sample: i64) -> Option<f64> {
        matches!(self.status(sample), Status::Playing | Status::Paused)
            .then(|| self.player.position())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    Play,
    Pause,
    Stop,
    Previous,
    Next,
}

/// Authentic Apple macOS 26 Tahoe circular SF Symbol transport button (matching OpenSound 1:1).
pub fn button(ui: &mut Ui, palette: Palette, glyph: Glyph, name: &str, keys: &str) -> Response {
    let main = matches!(glyph, Glyph::Play | Glyph::Pause);
    let size = if main { 32.0 } else { 28.0 };
    let enabled = ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    theme::paint_tahoe_glass_capsule(
        ui.painter(),
        rect,
        enabled && response.hovered(),
        false,
        main && enabled,
        palette,
    );
    if response.has_focus() {
        ui.painter().circle_stroke(
            rect.center(),
            size * 0.5 + 1.0,
            Stroke::new(1.5, palette.accent),
        );
    }

    let color = if !enabled {
        palette.muted
    } else if main {
        palette.on_accent
    } else if response.hovered() {
        palette.text
    } else {
        palette.text.gamma_multiply(0.88)
    };

    let painter = ui.painter();
    match glyph {
        Glyph::Play => theme::draw_sf(painter, SfSymbol::PlayFill, rect, 13.5, color),
        Glyph::Pause => theme::draw_sf(painter, SfSymbol::PauseFill, rect, 13.5, color),
        Glyph::Stop => {
            let sq = Rect::from_center_size(rect.center(), vec2(9.0, 9.0));
            theme::paint_squircle_filled(painter, sq, 2.2, color);
        }
        Glyph::Previous => theme::draw_sf(painter, SfSymbol::BackwardEndFill, rect, 13.0, color),
        Glyph::Next => {
            let ic_r = Rect::from_center_size(rect.center(), vec2(13.0, 13.0));
            paint_sf_rotated(painter, SfSymbol::BackwardEndFill, ic_r, color, std::f32::consts::PI);
        }
    }
    response.on_hover_text(format!("{name} ({keys})"))
}

/// Time played and total length (SF Pro), of the part that its trim keeps.
pub fn clock(ui: &mut Ui, palette: Palette, audio: &Audio, sample: &Sample) {
    let trim = audio.trims.get(&sample.id);
    let start = trim.map_or(0, |trim| trim.start / 1000);
    let end = trim.map(|trim| trim.end / 1000);
    let end = [sample.info.duration_ms, end].into_iter().flatten().min();
    let total = end.map(|end| end.saturating_sub(start));
    let now = audio.position(sample.id).unwrap_or(0.0) * 1000.0 - start as f64;
    let now = total.map_or(now as u64, |total| (now as u64).min(total));
    let end = format::duration(total);
    let now = if total.is_some_and(|total| total >= 60_000) {
        format!("{}:{:02}", now / 60_000, now / 1000 % 60)
    } else {
        format::duration(Some(now))
    };
    let text = format!("{now} / {end}");
    ui.label(RichText::new(text).font(FontId::proportional(12.5)).color(palette.muted));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct BinCacheKey {
    waveform_ptr: usize,
    count: usize,
    view_start_bits: u64,
    view_end_bits: u64,
}

#[derive(Clone, Default)]
struct WaveformBinCache(
    std::sync::Arc<std::sync::Mutex<HashMap<BinCacheKey, std::sync::Arc<[(f32, f32)]>>>>,
);

/// One pixel wide bars from the lowest to the highest point. What was played
/// already has another color. Column bins are cached in egui context temp data.
fn paint(
    painter: &Painter,
    rect: Rect,
    waveform: &Waveform,
    view: (f64, f64),
    played: Option<f64>,
    colors: (Color32, Color32),
) {
    let pixel = 1.0 / painter.pixels_per_point();
    let count = (rect.width() / pixel).floor().max(1.0) as usize;
    let key = BinCacheKey {
        waveform_ptr: waveform as *const Waveform as usize,
        count,
        view_start_bits: view.0.to_bits(),
        view_end_bits: view.1.to_bits(),
    };
    let cache_id = egui::Id::unique("essentialkit_waveform_bin_cache");
    let cache = painter
        .ctx()
        .data_mut(|d| d.get_temp_mut_or_default::<WaveformBinCache>(cache_id).clone());
    let bins = {
        let mut guard = cache.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = guard.get(&key) {
            std::sync::Arc::clone(hit)
        } else {
            let mut computed = Vec::with_capacity(count);
            for index in 0..count {
                let f0 = view.0 + (view.1 - view.0) * index as f64 / count as f64;
                let f1 = view.0 + (view.1 - view.0) * (index + 1) as f64 / count as f64;
                computed.push(waveform.range(f0, f1));
            }
            let arc: std::sync::Arc<[(f32, f32)]> = computed.into();
            if guard.len() >= 256 {
                guard.clear();
            }
            guard.insert(key, std::sync::Arc::clone(&arc));
            arc
        }
    };

    let half = rect.height() / 2.0;
    let cy = rect.center().y;
    let mut mesh = Mesh::default();
    for (index, &(low, high)) in bins.iter().enumerate() {
        let part = view.0 + (view.1 - view.0) * index as f64 / count as f64;
        let x = rect.left() + index as f32 * pixel;
        // Silence is still a line.
        let top = (cy - high * half).min(cy - pixel / 2.0);
        let bottom = (cy - low * half).max(cy + pixel / 2.0);
        let color = if played.is_some_and(|to| part < to) { colors.1 } else { colors.0 };
        mesh.add_colored_rect(Rect::from_min_max(pos2(x, top), pos2(x + pixel, bottom)), color);
    }
    painter.add(Shape::mesh(mesh));
}

/// The waveform in a table row.
pub fn thumbnail(
    ui: &mut Ui,
    palette: Palette,
    audio: &mut Audio,
    library: &Library,
    sample: &Sample,
) {
    thumbnail_path(ui, palette, audio, &library.path_of(sample), sample.id);
}

/// Inline waveform thumbnail for any audio file on disk (used by Library & Scanner).
pub fn thumbnail_path(
    ui: &mut Ui,
    palette: Palette,
    audio: &mut Audio,
    path: &Path,
    sample_id: i64,
) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    if let Loaded::Ready(waveform) = audio.waveforms.get(path) {
        let played = audio.position(sample_id).map(|now| now / waveform.seconds());
        let colors = (palette.muted, palette.accent);
        paint(ui.painter(), rect, &waveform, (0.0, 1.0), played, colors);
    }
}

/// Click-to-audition/seek waveform for any audio file on disk (used by Scanner Inspector).
pub fn waveform_path(
    ui: &mut Ui,
    palette: Palette,
    audio: &mut Audio,
    path: &Path,
    sample_id: i64,
    height: f32,
) {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width().max(80.0), height), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, palette.rail);
    painter.rect_stroke(rect, 8.0, Stroke::new(1.0, palette.line), StrokeKind::Inside);

    match audio.waveforms.get(path) {
        Loaded::Ready(waveform) => {
            let played = audio.position(sample_id).map(|now| now / waveform.seconds());
            let inner = rect.shrink2(vec2(6.0, 4.0));
            paint(painter, inner, &waveform, (0.0, 1.0), played, (palette.muted, palette.accent));
            if let Some(pos) = played {
                let x = inner.left() + inner.width() * (pos.clamp(0.0, 1.0) as f32);
                painter.line_segment(
                    [pos2(x, inner.top()), pos2(x, inner.bottom())],
                    Stroke::new(1.5, palette.accent),
                );
            }
            if response.clicked()
                && let Some(click) = response.interact_pointer_pos()
            {
                let frac = ((click.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
                audio.player.play(sample_id, path, f64::from(frac) * waveform.seconds());
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
        }
        Loaded::Pending => {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Loading waveform…",
                FontId::proportional(12.0),
                palette.muted,
            );
        }
        Loaded::Failed(_) => {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Waveform unavailable",
                FontId::proportional(12.0),
                palette.muted,
            );
        }
    }
}

/// A large waveform. A click plays from there. `view` is the visible part.
pub fn waveform(
    ui: &mut Ui,
    palette: Palette,
    audio: &mut Audio,
    library: &Library,
    sample: &Sample,
    height: f32,
    view: (f64, f64),
) -> (Response, Option<std::sync::Arc<Waveform>>) {
    let size = vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| {
        WidgetInfo::labeled(Role::Button, true, format!("Waveform of {}", sample.info.name))
    });
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 10.0, palette.rail);
    let say = |text: &str| {
        let font = FontId::proportional(12.0);
        painter.text(rect.center(), Align2::CENTER_CENTER, text, font, palette.muted);
    };
    let waveform = match audio.waveforms.get(&library.path_of(sample)) {
        Loaded::Pending => {
            say("Reading…");
            return (response, None);
        }
        Loaded::Failed(_) => {
            say("This file can't be read");
            return (response, None);
        }
        Loaded::Ready(waveform) if waveform.frames == 0 => {
            say("There is no audio in this file");
            return (response, None);
        }
        Loaded::Ready(waveform) => waveform,
    };
    let seconds = waveform.seconds();
    let played = audio.position(sample.id).map(|now| now / seconds);
    let colors = (palette.muted, palette.accent);
    paint(&painter, rect.shrink2(vec2(0.0, 6.0)), &waveform, view, played, colors);
    if let Some(now) = played {
        let x = rect.left() + ((now - view.0) / (view.1 - view.0)) as f32 * rect.width();
        painter.vline(x, rect.y_range(), Stroke::new(1.5, palette.text));
    }
    if response.has_focus() {
        painter.rect_stroke(rect, 10.0, Stroke::new(1.0, palette.accent), StrokeKind::Inside);
    }
    if response.clicked() {
        // Without a pointer it was the keyboard, which starts at the beginning.
        let part = response.interact_pointer_pos().map_or(0.0, |pointer| {
            f64::from((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0)
        });
        let at = (view.0 + (view.1 - view.0) * part) * seconds;
        if audio.position(sample.id).is_some() {
            audio.player.seek(at);
        } else {
            audio.play(library, sample.id, at);
        }
    }
    (response.on_hover_cursor(CursorIcon::PointingHand), Some(waveform))
}
