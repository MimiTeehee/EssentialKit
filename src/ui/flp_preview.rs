//! FLP Preview page: audition FL Studio `.flp` projects in seconds without opening FL Studio.
//!
//! Plays back full MIDI patterns & playlist arrangements using the built-in pure-Rust
//! 4-timbre synth (`Keys` / `Pluck` / `Bass` / `Bell`) sample-locked with real resolved
//! `.wav`/`.mp3`/`.flac` drums & audio clips, plus automatic sibling audio bounce toggling.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::UNIX_EPOCH,
};

use eframe::egui::{
    Align, Align2, Button, Color32, ComboBox, Context, CornerRadius, CursorIcon, FontId, Frame, Id,
    Key, Label, Layout, Margin, Panel, Rect, RichText, ScrollArea, Sense, Slider, Stroke,
    StrokeKind, TextEdit, Ui, pos2, vec2,
};

use super::{
    Action, PageContext, glass, player,
    sf_svg::{SfSymbol, paint_sf},
    theme,
    widgets::{empty_state, page_header, primary_button},
};
use crate::{
    config::FlpScannerSettings,
    core::{
        audio_engine::Status,
        flp_parser::{PlaylistClipKind, find_flp_files},
        flp_synth::{
            ChannelSourceKind, FlpLoadJob, PreparedFlp, PreviewMode, StemMacro, find_sibling_bounce,
        },
        module::Module,
    },
    utils::filesystem,
};

const BOUNCE_PREVIEW_ID: i64 = -2_000_000;
const CHANNEL_AUDITION_BASE_ID: i64 = -2_100_000;

#[derive(Debug, Clone)]
struct FlpEntry {
    path: PathBuf,
    name: String,
    folder_hint: String,
    modified_secs: u64,
    has_bounce: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AudioSourceTab {
    #[default]
    MidiSynth,
    AudioBounce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ListFilter {
    #[default]
    All,
    HasBounce,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum NarrowTab {
    #[default]
    List,
    Deck,
}

pub struct State {
    entries: Vec<FlpEntry>,
    pinned_files: Vec<PathBuf>,
    scanned_dirs: Vec<PathBuf>,
    scanned_backups: bool,
    dir_scan_rx: Option<Receiver<Vec<FlpEntry>>>,
    selected_path: Option<PathBuf>,
    load_job: Option<FlpLoadJob>,
    loaded: Option<Arc<PreparedFlp>>,
    load_error: Option<String>,
    pending_autoplay: bool,
    search: String,
    list_filter: ListFilter,
    autoplay_on_select: bool,
    smart_start_drop: bool,
    source_tab: AudioSourceTab,
    show_unused_channels: bool,
    narrow_tab: NarrowTab,
}

impl Default for State {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            pinned_files: Vec::new(),
            scanned_dirs: Vec::new(),
            scanned_backups: false,
            dir_scan_rx: None,
            selected_path: None,
            load_job: None,
            loaded: None,
            load_error: None,
            pending_autoplay: false,
            search: String::new(),
            list_filter: ListFilter::All,
            autoplay_on_select: true,
            smart_start_drop: false,
            source_tab: AudioSourceTab::MidiSynth,
            show_unused_channels: false,
            narrow_tab: NarrowTab::List,
        }
    }
}

impl State {
    /// Open and immediately audition a specific `.flp` file (e.g. from drag-and-drop,
    /// file picker, or FLP Organizer's inline preview button).
    pub fn open_file(
        &mut self,
        path: PathBuf,
        cfg: &FlpScannerSettings,
        ctx: &Context,
        autoplay: bool,
    ) {
        if !self.pinned_files.iter().any(|p| p == &path) {
            self.pinned_files.insert(0, path.clone());
        }
        if !self.entries.iter().any(|e| e.path == path) {
            self.entries.insert(0, build_entry(&path));
        }
        self.narrow_tab = NarrowTab::Deck;
        self.select_and_load(path, cfg, ctx, autoplay);
    }

    pub fn refresh_list(&mut self, cfg: &FlpScannerSettings, ctx: &Context) {
        self.scanned_dirs = cfg.flp_dirs.clone();
        self.scanned_backups = cfg.include_backups;
        let dirs = cfg.flp_dirs.clone();
        let recursive = cfg.recursive;
        let include_backups = cfg.include_backups;
        let pinned = self.pinned_files.clone();
        let (tx, rx) = channel();
        let wake_ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("flp-preview-index".to_owned()).spawn(move || {
            let mut found = Vec::new();
            for dir in &dirs {
                for p in find_flp_files(dir, recursive, include_backups) {
                    if !found.iter().any(|existing| existing == &p) {
                        found.push(p);
                    }
                }
            }
            for p in pinned {
                if p.is_file() && !found.iter().any(|existing| existing == &p) {
                    found.push(p);
                }
            }
            let mut entries: Vec<FlpEntry> = found.iter().map(|p| build_entry(p)).collect();
            entries.sort_by(|a, b| {
                b.modified_secs.cmp(&a.modified_secs).then_with(|| a.name.cmp(&b.name))
            });
            let _ = tx.send(entries);
            wake_ctx.request_repaint();
        });
        self.dir_scan_rx = Some(rx);
    }

    fn select_and_load(
        &mut self,
        path: PathBuf,
        cfg: &FlpScannerSettings,
        ctx: &Context,
        autoplay: bool,
    ) {
        self.selected_path = Some(path.clone());
        self.load_error = None;
        self.pending_autoplay = autoplay;
        self.source_tab = AudioSourceTab::MidiSynth;
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match FlpLoadJob::start(path, cfg.search_dirs.clone(), cfg.auto_discover_fl, wake) {
            Ok(job) => self.load_job = Some(job),
            Err(err) => self.load_error = Some(format!("Could not read project: {err}")),
        }
    }

    /// Poll background directory scan and `.flp` project load jobs.
    pub fn poll(&mut self, audio: &mut player::Audio) {
        if let Some(rx) = &self.dir_scan_rx
            && let Ok(entries) = rx.try_recv()
        {
            self.entries = entries;
            self.dir_scan_rx = None;
        }
        if let Some(job) = &mut self.load_job
            && let Some(outcome) = job.poll()
        {
            self.load_job = None;
            match outcome {
                Ok(prepared) => {
                    let start_tick =
                        if self.smart_start_drop && prepared.default_mode == PreviewMode::Song {
                            prepared.drop_tick
                        } else {
                            0
                        };
                    let mode = prepared.default_mode;
                    if self.pending_autoplay {
                        audio.player.stop();
                    }
                    audio.flp_player.load(
                        Arc::clone(&prepared),
                        mode,
                        start_tick,
                        self.pending_autoplay,
                    );
                    self.loaded = Some(prepared);
                    self.load_error = None;
                }
                Err(err) => {
                    self.loaded = None;
                    self.load_error = Some(err);
                }
            }
        }
    }

    pub fn loaded_project(&self) -> Option<&Arc<PreparedFlp>> {
        self.loaded.as_ref()
    }
}

fn build_entry(path: &Path) -> FlpEntry {
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Untitled").to_owned();
    let folder_hint =
        path.parent().and_then(|p| p.file_name()).and_then(|s| s.to_str()).unwrap_or("").to_owned();
    let modified_secs = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let has_bounce = find_sibling_bounce(path).is_some();
    FlpEntry { path: path.to_path_buf(), name, folder_hint, modified_secs, has_bounce }
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::FlpPreview);
    let palette = cx.palette;

    // Auto-refresh list whenever watched FLP folders change.
    if state.dir_scan_rx.is_none()
        && (state.scanned_dirs != cx.settings.flp_scanner.flp_dirs
            || state.scanned_backups != cx.settings.flp_scanner.include_backups)
    {
        state.refresh_list(&cx.settings.flp_scanner, ui.ctx());
    }

    // Show clean empty state when no folders or files are loaded yet.
    if state.entries.is_empty() && state.selected_path.is_none() && state.dir_scan_rx.is_none() {
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
            empty_state(
                ui,
                palette,
                "Instant FLP Audition — no 2-minute FL Studio load",
                "Open any .flp file, drop one onto the window, or add your FL Studio project \
                 folders to browse and hear melodies + real drums immediately.",
                |ui| {
                    if primary_button(ui, palette, "Open .flp file…").clicked() {
                        cx.actions.push(Action::ChooseFlpFile);
                    }
                    if ui.button("Add FLP folders…").clicked() {
                        cx.actions.push(Action::ChooseFlpFolders);
                    }
                },
            );
        });
        return;
    }

    let visible_indices = filtered_indices(state);

    // Keyboard shortcuts: Up/Down step through projects, Space toggles play/pause.
    if !ui.ctx().text_edit_focused() && ui.ctx().memory(|m| m.top_modal_layer().is_none()) {
        if ui.input(|i| i.key_pressed(Key::Space)) {
            toggle_active_playback(state, cx.audio);
        }
        if !visible_indices.is_empty() {
            if ui.input(|i| i.key_pressed(Key::ArrowDown)) {
                step_selection(state, &visible_indices, 1, &cx.settings.flp_scanner, ui.ctx());
            } else if ui.input(|i| i.key_pressed(Key::ArrowUp)) {
                step_selection(state, &visible_indices, -1, &cx.settings.flp_scanner, ui.ctx());
            }
        }
    }

    let wide = ui.available_width() > 740.0;
    if wide {
        let list_frame = Frame::new()
            .outer_margin(Margin { right: glass::GAP, ..Margin::ZERO })
            .inner_margin(glass::SHEET);
        Panel::left("flp_preview_list")
            .default_size(270.0)
            .size_range(220.0..=360.0)
            .show_separator_line(false)
            .frame(list_frame)
            .show(ui, |ui| {
                glass::behind(ui, palette, glass::SHEET);
                project_list_pane(state, &visible_indices, ui, cx);
            });

        glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
            audition_deck(state, &visible_indices, ui, cx);
        });
    } else {
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
            let active = usize::from(state.narrow_tab == NarrowTab::Deck);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_preview_narrow_tabs"),
                &["Projects", "Deck"],
                active,
                210.0,
                28.0,
                palette,
            ) {
                state.narrow_tab = if clicked == 0 { NarrowTab::List } else { NarrowTab::Deck };
            }
            ui.add_space(8.0);
            match state.narrow_tab {
                NarrowTab::List => project_list_pane(state, &visible_indices, ui, cx),
                NarrowTab::Deck => audition_deck(state, &visible_indices, ui, cx),
            }
        });
    }
}

fn filtered_indices(state: &State) -> Vec<usize> {
    let q = state.search.trim().to_lowercase();
    state
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            if state.list_filter == ListFilter::HasBounce && !e.has_bounce {
                return false;
            }
            if !q.is_empty() {
                let hit_name = e.name.to_lowercase().contains(&q);
                let hit_folder = e.folder_hint.to_lowercase().contains(&q);
                if !hit_name && !hit_folder {
                    return false;
                }
            }
            true
        })
        .map(|(i, _)| i)
        .collect()
}

fn step_selection(
    state: &mut State,
    visible: &[usize],
    delta: isize,
    cfg: &FlpScannerSettings,
    ctx: &Context,
) {
    if visible.is_empty() {
        return;
    }
    let cur_pos = state
        .selected_path
        .as_ref()
        .and_then(|sel| visible.iter().position(|&idx| &state.entries[idx].path == sel));
    let next_pos = match cur_pos {
        Some(pos) => {
            let len = visible.len() as isize;
            ((pos as isize + delta).rem_euclid(len)) as usize
        }
        None => 0,
    };
    let next_path = state.entries[visible[next_pos]].path.clone();
    state.select_and_load(next_path, cfg, ctx, state.autoplay_on_select);
}

fn toggle_active_playback(state: &State, audio: &mut player::Audio) {
    match state.source_tab {
        AudioSourceTab::MidiSynth => {
            audio.player.stop();
            audio.flp_player.toggle_play();
        }
        AudioSourceTab::AudioBounce => {
            if let Some(bounce) = state.loaded.as_ref().and_then(|p| p.sibling_bounce.as_ref()) {
                audio.flp_player.pause();
                let playing = audio.player.sample() == Some(BOUNCE_PREVIEW_ID)
                    && audio.player.status() == Status::Playing;
                if playing {
                    audio.player.set_paused(true);
                } else if audio.player.sample() == Some(BOUNCE_PREVIEW_ID)
                    && audio.player.status() == Status::Paused
                {
                    audio.player.set_paused(false);
                } else {
                    audio.player.play(BOUNCE_PREVIEW_ID, bounce, 0.0);
                }
            }
        }
    }
}

fn project_list_pane(state: &mut State, visible: &[usize], ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("PROJECTS ({})", visible.len()))
                .font(theme::strong(11.0))
                .color(palette.muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.small_button("↻").on_hover_text("Refresh FLP folders").clicked() {
                state.refresh_list(&cx.settings.flp_scanner, ui.ctx());
            }
            if ui.small_button("Open…").on_hover_text("Open a single .flp file").clicked() {
                cx.actions.push(Action::ChooseFlpFile);
            }
            if ui.small_button("+ Folder").on_hover_text("Add FLP project folder").clicked() {
                cx.actions.push(Action::ChooseFlpFolders);
            }
        });
    });

    ui.add_space(6.0);
    ui.add(
        TextEdit::singleline(&mut state.search)
            .hint_text("Search beats…")
            .desired_width(ui.available_width()),
    );

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.list_filter, ListFilter::All, "All");
        ui.selectable_value(&mut state.list_filter, ListFilter::HasBounce, "Has Bounce");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.checkbox(&mut state.autoplay_on_select, "Auto")
                .on_hover_text("Auto-play as soon as you click or arrow-step to a beat");
        });
    });

    ui.separator();

    if state.dir_scan_rx.is_some() {
        ui.label(RichText::new("Scanning FLP folders…").small().color(palette.muted));
    }

    let row_height = 42.0;
    let mut clicked_path: Option<PathBuf> = None;

    ScrollArea::vertical().id_salt("flp_preview_rows").auto_shrink(false).show_rows(
        ui,
        row_height,
        visible.len(),
        |ui, range| {
            for pos in range {
                let entry = &state.entries[visible[pos]];
                let selected = state.selected_path.as_ref() == Some(&entry.path);
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
                glass::row(ui.painter(), palette, rect, &resp, selected);
                if selected {
                    glass::marker(ui.painter(), palette, rect);
                }
                if resp.clicked() {
                    clicked_path = Some(entry.path.clone());
                }

                ui.scope_builder(
                    eframe::egui::UiBuilder::new().max_rect(rect.shrink2(vec2(10.0, 4.0))),
                    |ui| {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.horizontal(|ui| {
                                ui.add(
                                    Label::new(
                                        RichText::new(&entry.name)
                                            .font(if selected {
                                                theme::strong(12.5)
                                            } else {
                                                FontId::proportional(12.5)
                                            })
                                            .color(palette.text),
                                    )
                                    .truncate(),
                                );
                                if entry.has_bounce {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new("WAV/MP3").small().color(palette.live),
                                        );
                                    });
                                }
                            });
                            if !entry.folder_hint.is_empty() {
                                ui.add(
                                    Label::new(
                                        RichText::new(&entry.folder_hint)
                                            .small()
                                            .color(palette.muted),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                    },
                );
            }
        },
    );

    if let Some(path) = clicked_path {
        state.narrow_tab = NarrowTab::Deck;
        state.select_and_load(path, &cx.settings.flp_scanner, ui.ctx(), state.autoplay_on_select);
    }
}

fn audition_deck(state: &mut State, visible: &[usize], ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;

    if let Some(job) = &state.load_job {
        let name = job.path.file_stem().and_then(|s| s.to_str()).unwrap_or("project");
        empty_state(
            ui,
            palette,
            &format!("Loading “{name}”…"),
            "Parsing MIDI patterns, playlist arrangement, and resolving drums…",
            |_| {},
        );
        return;
    }

    if let Some(err) = &state.load_error {
        empty_state(ui, palette, "Could not preview this .flp", err, |ui| {
            if ui.button("Open another .flp…").clicked() {
                cx.actions.push(Action::ChooseFlpFile);
            }
        });
        return;
    }

    let Some(prepared) = state.loaded.clone() else {
        empty_state(
            ui,
            palette,
            "Select a beat to audition",
            "Click any project on the left (or use ↑ / ↓ arrows) to hear its MIDI melody \
             and resolved drums in under 50ms.",
            |ui| {
                if primary_button(ui, palette, "Open .flp file…").clicked() {
                    cx.actions.push(Action::ChooseFlpFile);
                }
            },
        );
        return;
    };

    // 1. Beat identity header + action buttons
    beat_header(&prepared, ui, cx);
    ui.add_space(6.0);

    // 2. Mode & Source selector bar
    mode_bar(state, &prepared, ui, cx);
    ui.add_space(8.0);

    // 3. Arrangement / Piano-Roll / Bounce Waveform Hero
    if state.source_tab == AudioSourceTab::AudioBounce
        && let Some(bounce) = &prepared.sibling_bounce
    {
        ui.label(
            RichText::new(format!(
                "Playing rendered bounce: {}",
                bounce.file_name().and_then(|n| n.to_str()).unwrap_or("")
            ))
            .small()
            .color(palette.live),
        );
        ui.add_space(4.0);
        player::waveform_path(ui, palette, cx.audio, bounce, BOUNCE_PREVIEW_ID, 128.0);
    } else {
        arrangement_canvas(&prepared, ui, cx);
    }
    ui.add_space(10.0);

    // 4. Tier 3 Floating Tahoe Liquid Glass Transport Capsule
    transport_capsule(state, &prepared, visible, ui, cx);
    ui.add_space(10.0);

    // 5. Channel Strip Mixer (Stem Macros + per-channel Mute/Solo/Timbre/Sample grab)
    channel_mixer(state, &prepared, ui, cx);
}

fn beat_header(prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let mode = cx.audio.flp_player.mode();
    let total_secs = prepared.duration_seconds(mode);
    let total_bars = (prepared.length_ticks(mode) / prepared.project.bar_ticks().max(1)).max(1);
    let bpm = prepared.project.bpm();

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(prepared.project.name()).font(theme::strong(18.0)).color(palette.text),
        );
        ui.add_space(6.0);

        badge_pill(ui, palette, &format!("{bpm:.0} BPM"), palette.accent);
        if let Some(key) = &prepared.inferred_key {
            badge_pill(ui, palette, key, palette.text);
        }
        badge_pill(
            ui,
            palette,
            &format!("{total_bars} bars · {}", fmt_mmss(total_secs)),
            palette.muted,
        );
        if !prepared.project.fl_version.is_empty() {
            badge_pill(ui, palette, &format!("FL {}", prepared.project.fl_version), palette.muted);
        }
        let sample_total = prepared.resolved_sample_count + prepared.missing_sample_count;
        if sample_total > 0 {
            let (lbl, col) = if prepared.missing_sample_count == 0 {
                (
                    format!("{}/{} samples", prepared.resolved_sample_count, sample_total),
                    palette.live,
                )
            } else {
                (
                    format!(
                        "{}/{} samples ({} missing)",
                        prepared.resolved_sample_count, sample_total, prepared.missing_sample_count
                    ),
                    palette.warning,
                )
            };
            badge_pill(ui, palette, &lbl, col);
        }
    });

    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        if primary_button(ui, palette, "Open in FL Studio").clicked()
            && let Err(err) = filesystem::open_default(&prepared.project.path)
        {
            cx.actions.push(Action::Report(format!("Could not open .flp: {err}")));
        }
        if ui.button("Reveal in Explorer").clicked()
            && let Err(err) = filesystem::reveal(&prepared.project.path)
        {
            cx.actions.push(Action::Report(format!("Could not reveal .flp: {err}")));
        }
        let resolved_paths = prepared.resolved_sample_paths();
        if !resolved_paths.is_empty()
            && ui.button(format!("+ Send {} sample(s) to Kit", resolved_paths.len())).clicked()
        {
            cx.actions.push(Action::ImportFlpSamples(resolved_paths));
        }
    });
}

fn badge_pill(ui: &mut Ui, palette: theme::Palette, text: &str, color: Color32) {
    Frame::new()
        .fill(palette.rail)
        .stroke(Stroke::new(1.0, palette.line))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(color));
        });
}

fn mode_bar(state: &mut State, prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let cur_mode = cx.audio.flp_player.mode();
    let is_pattern = matches!(cur_mode, PreviewMode::Pattern(_));

    ui.horizontal_wrapped(|ui| {
        // Song vs Pattern segmented glass toggle
        if let Some(clicked) = theme::draw_segmented_glass_tabs(
            ui,
            Id::unique("flp_mode_tabs"),
            &["Song", "Pattern"],
            usize::from(is_pattern),
            160.0,
            28.0,
            palette,
        ) {
            if clicked == 0 {
                cx.audio.flp_player.set_mode(PreviewMode::Song, 0);
            } else {
                let pat_id = prepared
                    .project
                    .patterns
                    .iter()
                    .find(|p| !p.notes.is_empty())
                    .or_else(|| prepared.project.patterns.first())
                    .map_or(1, |p| p.id);
                cx.audio.flp_player.set_mode(PreviewMode::Pattern(pat_id), 0);
            }
        }

        if let PreviewMode::Pattern(cur_pat) = cx.audio.flp_player.mode()
            && !prepared.project.patterns.is_empty()
        {
            let selected_label = prepared
                .project
                .pattern(cur_pat)
                .map_or_else(|| format!("Pattern {cur_pat}"), |p| p.display_name());
            ComboBox::from_id_salt("flp_pattern_select")
                .selected_text(selected_label)
                .width(150.0)
                .show_ui(ui, |ui| {
                    for pat in &prepared.project.patterns {
                        let label = format!("{} ({} notes)", pat.display_name(), pat.notes.len());
                        if ui.selectable_label(pat.id == cur_pat, label).clicked() {
                            cx.audio.flp_player.set_mode(PreviewMode::Pattern(pat.id), 0);
                        }
                    }
                });
        }

        // Smart-Start Drop button
        if prepared.drop_tick > 0 && cur_mode == PreviewMode::Song {
            let drop_bar = prepared.bar_of_tick(prepared.drop_tick);
            if ui
                .button(format!("⚡ Drop (Bar {drop_bar})"))
                .on_hover_text("Jump directly to the drop where drums & melody hit together")
                .clicked()
            {
                state.source_tab = AudioSourceTab::MidiSynth;
                cx.audio.player.stop();
                cx.audio.flp_player.play_from(prepared.drop_tick);
            }
            ui.checkbox(&mut state.smart_start_drop, "Start at drop")
                .on_hover_text("Auto-start new beats at their detected drop bar");
        }

        // Optional sibling Audio Bounce toggle
        if prepared.sibling_bounce.is_some() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let active = usize::from(state.source_tab == AudioSourceTab::AudioBounce);
                if let Some(clicked) = theme::draw_segmented_glass_tabs(
                    ui,
                    Id::unique("flp_source_tabs"),
                    &["MIDI Preview", "Audio Bounce"],
                    active,
                    210.0,
                    28.0,
                    palette,
                ) {
                    if clicked == 0 {
                        state.source_tab = AudioSourceTab::MidiSynth;
                        cx.audio.player.stop();
                    } else {
                        state.source_tab = AudioSourceTab::AudioBounce;
                        cx.audio.flp_player.pause();
                        if let Some(bounce) = &prepared.sibling_bounce {
                            cx.audio.player.play(BOUNCE_PREVIEW_ID, bounce, 0.0);
                        }
                    }
                }
            });
        }
    });
}

/// Seekable visual arrangement timeline (Song mode) or Piano-Roll matrix (Pattern mode).
fn arrangement_canvas(prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let mode = cx.audio.flp_player.mode();
    let total_ticks = prepared.length_ticks(mode).max(1);
    let bar_ticks = prepared.project.bar_ticks().max(1);
    let playhead = cx.audio.flp_player.playhead_tick();

    let height = 148.0;
    let width = ui.available_width().max(160.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));

    painter.rect_filled(rect, CornerRadius::same(10), palette.rail);
    painter.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, palette.line),
        StrokeKind::Inside,
    );

    let header_h = 20.0;
    let inner = Rect::from_min_max(
        pos2(rect.left() + 6.0, rect.top() + header_h),
        pos2(rect.right() - 6.0, rect.bottom() - 6.0),
    );
    let tick_to_x = |t: u32| -> f32 {
        inner.left() + (t as f32 / total_ticks as f32).clamp(0.0, 1.0) * inner.width()
    };

    // Bar gridlines and bar numbers
    let num_bars = total_ticks.div_ceil(bar_ticks).max(1);
    let label_step = if num_bars > 64 {
        8
    } else if num_bars > 32 {
        4
    } else if num_bars > 16 {
        2
    } else {
        1
    };
    let grid_col = palette.line.gamma_multiply(0.55);
    for b in 0..=num_bars {
        let x = tick_to_x(b.saturating_mul(bar_ticks));
        painter.line_segment(
            [pos2(x, inner.top()), pos2(x, inner.bottom())],
            Stroke::new(1.0, grid_col),
        );
        if b < num_bars && b % label_step == 0 {
            painter.text(
                pos2(x + 3.0, rect.top() + 10.0),
                Align2::LEFT_CENTER,
                format!("{}", b + 1),
                FontId::monospace(10.0),
                palette.muted,
            );
        }
    }

    let draw_playlist = mode == PreviewMode::Song
        && prepared.has_active_playlist
        && prepared.project.primary_arrangement().is_some();

    if draw_playlist {
        if let Some(arr) = prepared.project.primary_arrangement() {
            // Compact visible tracks vertically to the tracks that actually hold clips.
            let mut lanes: BTreeMap<u32, usize> = BTreeMap::new();
            for c in &arr.clips {
                let next = lanes.len();
                lanes.entry(c.track_index).or_insert(next);
            }
            let lane_count = lanes.len().max(1);
            let lane_h = (inner.height() / lane_count as f32).clamp(6.0, 24.0);

            for clip in &arr.clips {
                let Some(&lane_idx) = lanes.get(&clip.track_index) else {
                    continue;
                };
                let y0 = inner.top() + lane_idx as f32 * lane_h + 1.5;
                let y1 = (y0 + lane_h - 3.0).min(inner.bottom());
                if y0 >= inner.bottom() {
                    continue;
                }
                let x0 = tick_to_x(clip.pos);
                let x1 = tick_to_x(clip.pos.saturating_add(clip.length.max(bar_ticks / 4)))
                    .max(x0 + 3.0);
                let base_color = match clip.kind {
                    PlaylistClipKind::Pattern(pat_id) => prepared
                        .project
                        .pattern(pat_id)
                        .and_then(|p| p.color)
                        .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                        .unwrap_or_else(|| indexed_accent(usize::from(pat_id), palette.accent)),
                    PlaylistClipKind::Channel(iid) => prepared
                        .channel_info(iid)
                        .and_then(|ch| ch.color)
                        .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                        .unwrap_or(palette.live),
                };
                let fill = if clip.muted {
                    base_color.gamma_multiply(0.22)
                } else {
                    base_color.gamma_multiply(0.75)
                };
                let clip_rect = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
                painter.rect_filled(clip_rect, CornerRadius::same(4), fill);
                if clip_rect.width() > 34.0 && clip_rect.height() >= 12.0 {
                    let label = match clip.kind {
                        PlaylistClipKind::Pattern(id) => prepared
                            .project
                            .pattern(id)
                            .map_or_else(|| format!("Pat {id}"), |p| p.display_name()),
                        PlaylistClipKind::Channel(iid) => prepared
                            .channel_info(iid)
                            .map_or_else(|| format!("Ch {iid}"), |ch| ch.display_name.clone()),
                    };
                    painter.with_clip_rect(clip_rect.shrink2(vec2(3.0, 0.0))).text(
                        pos2(clip_rect.left() + 4.0, clip_rect.center().y),
                        Align2::LEFT_CENTER,
                        label,
                        FontId::proportional(10.0),
                        Color32::WHITE,
                    );
                }
            }
        }
    } else {
        // Piano-Roll note visualization
        let notes = match mode {
            PreviewMode::Pattern(id) => {
                prepared.project.pattern(id).map(|p| p.notes.as_slice()).unwrap_or(&[])
            }
            PreviewMode::Song => prepared
                .project
                .patterns
                .iter()
                .find(|p| !p.notes.is_empty())
                .map(|p| p.notes.as_slice())
                .unwrap_or(&[]),
        };
        if notes.is_empty() {
            painter.text(
                inner.center(),
                Align2::CENTER_CENTER,
                "No MIDI notes in this pattern",
                FontId::proportional(12.0),
                palette.muted,
            );
        } else {
            let min_k = notes.iter().map(|n| n.key).min().unwrap_or(48).saturating_sub(2);
            let max_k = notes.iter().map(|n| n.key).max().unwrap_or(72).saturating_add(2);
            let span = f32::from((max_k.saturating_sub(min_k)).max(12));
            let note_h = (inner.height() / span).clamp(3.0, 10.0);
            let ppq = u32::from(prepared.project.ppq.max(24));

            for note in notes {
                let x0 = tick_to_x(note.pos);
                let dur = if note.duration == 0 { ppq / 4 } else { note.duration };
                let x1 = tick_to_x(note.pos.saturating_add(dur)).max(x0 + 3.0);
                let norm_y = 1.0 - f32::from(note.key.saturating_sub(min_k)) / span;
                let cy = inner.top() + norm_y * (inner.height() - note_h) + note_h * 0.5;
                let color = prepared
                    .channel_info(note.channel_iid)
                    .and_then(|ch| ch.color)
                    .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                    .unwrap_or_else(|| {
                        indexed_accent(usize::from(note.channel_iid), palette.accent)
                    });
                let nrect =
                    Rect::from_min_max(pos2(x0, cy - note_h * 0.5), pos2(x1, cy + note_h * 0.5));
                painter.rect_filled(nrect, CornerRadius::same(2), color.gamma_multiply(0.85));
            }
        }
    }

    // Highlight Drop marker if inside Song view
    if mode == PreviewMode::Song && prepared.drop_tick > 0 && prepared.drop_tick < total_ticks {
        let dx = tick_to_x(prepared.drop_tick);
        painter.line_segment(
            [pos2(dx, inner.top()), pos2(dx, inner.bottom())],
            Stroke::new(1.5, palette.warning.gamma_multiply(0.85)),
        );
    }

    // Live Playhead cursor
    let px = tick_to_x(playhead);
    painter.line_segment(
        [pos2(px, rect.top() + 2.0), pos2(px, rect.bottom() - 2.0)],
        Stroke::new(2.0, palette.accent),
    );
    painter.circle_filled(pos2(px, rect.top() + 5.0), 4.0, palette.accent);

    if response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if (response.clicked() || response.dragged())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let frac = ((pos.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
        let target_tick = (f64::from(frac) * f64::from(total_ticks)) as u32;
        cx.audio.player.stop();
        cx.audio.flp_player.seek_tick(target_tick);
    }
}

/// Floating Tier 3 Liquid Glass transport bar (`glass::paint_pill` — never calls `glass::mark`).
fn transport_capsule(
    state: &mut State,
    prepared: &PreparedFlp,
    visible: &[usize],
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    let is_bounce =
        state.source_tab == AudioSourceTab::AudioBounce && prepared.sibling_bounce.is_some();
    let playing = if is_bounce {
        cx.audio.player.sample() == Some(BOUNCE_PREVIEW_ID)
            && cx.audio.player.status() == Status::Playing
    } else {
        cx.audio.flp_player.status() == Status::Playing
    };

    let bg_slot = ui.painter().add(eframe::egui::Shape::Noop);
    let shown = Frame::new().inner_margin(Margin::symmetric(14, 7)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            if player::button(ui, palette, player::Glyph::Previous, "Previous beat", "Up").clicked()
            {
                step_selection(state, visible, -1, &cx.settings.flp_scanner, ui.ctx());
            }
            let glyph = if playing { player::Glyph::Pause } else { player::Glyph::Play };
            if player::button(ui, palette, glyph, if playing { "Pause" } else { "Play" }, "Space")
                .clicked()
            {
                toggle_active_playback(state, cx.audio);
            }
            if player::button(ui, palette, player::Glyph::Stop, "Stop", "Esc").clicked() {
                cx.audio.flp_player.stop();
                cx.audio.player.stop();
            }
            if player::button(ui, palette, player::Glyph::Next, "Next beat", "Down").clicked() {
                step_selection(state, visible, 1, &cx.settings.flp_scanner, ui.ctx());
            }

            let mut looping = cx.audio.flp_player.looping();
            if ui
                .selectable_label(looping, "Loop")
                .on_hover_text("Loop playback at the end")
                .clicked()
            {
                looping = !looping;
                cx.audio.flp_player.set_looping(looping);
            }

            ui.add_space(6.0);
            let mode = cx.audio.flp_player.mode();
            let tick = cx.audio.flp_player.playhead_tick();
            let cur_bar = prepared.bar_of_tick(tick);
            let tps = prepared.project.ticks_per_second().max(1.0);
            let cur_secs = f64::from(tick) / tps;
            let tot_secs = prepared.duration_seconds(mode);
            ui.label(
                RichText::new(format!(
                    "Bar {cur_bar}  ·  {} / {}",
                    fmt_mmss(cur_secs),
                    fmt_mmss(tot_secs)
                ))
                .monospace()
                .color(palette.text),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut vol = cx.audio.volume();
                ui.spacing_mut().slider_width = 80.0;
                if ui.add(Slider::new(&mut vol, 0..=100).suffix("%")).changed() {
                    cx.audio.set_volume(vol);
                    cx.settings.audio.volume = vol;
                }
                ui.label(RichText::new("Vol").small().color(palette.muted));
            });
        });
    });
    let capsule_rect = shown.response.rect;
    let r = (capsule_rect.height() * 0.5).min(18.0);
    ui.painter().set(bg_slot, glass::overlay_shape(capsule_rect, palette, r));
}

fn channel_mixer(state: &mut State, prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("CHANNELS").font(theme::strong(11.0)).color(palette.muted));
        ui.add_space(6.0);
        for (label, m) in [
            ("All", StemMacro::All),
            ("Drums Only", StemMacro::DrumsOnly),
            ("Melody Only", StemMacro::MelodyOnly),
            ("Mute Vocals", StemMacro::MuteVocals),
        ] {
            if ui.small_button(label).clicked() {
                cx.audio.flp_player.apply_stem_macro(m);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.checkbox(&mut state.show_unused_channels, "Show unused");
        });
    });

    ui.separator();

    let visible_channels: Vec<usize> = prepared
        .channels
        .iter()
        .enumerate()
        .filter(|(_, ch)| {
            if ch.source == ChannelSourceKind::Automation {
                return false;
            }
            if !state.show_unused_channels && ch.note_count == 0 && ch.playlist_count == 0 {
                return false;
            }
            true
        })
        .map(|(i, _)| i)
        .collect();

    if visible_channels.is_empty() {
        ui.label(
            RichText::new("No active instrument or sample channels found.").color(palette.muted),
        );
        return;
    }

    ScrollArea::vertical().id_salt("flp_preview_channels").auto_shrink(false).show(ui, |ui| {
        for &idx in &visible_channels {
            let ch = &prepared.channels[idx];
            let muted = cx.audio.flp_player.is_channel_muted(ch.iid);
            let soloed = cx.audio.flp_player.is_channel_soloed(ch.iid);
            let triggered = cx.audio.flp_player.channel_triggered_recently(ch.iid);

            ui.horizontal(|ui| {
                // Live trigger LED
                let (led_rect, _) = ui.allocate_exact_size(vec2(10.0, 20.0), Sense::hover());
                let led_col = if triggered && !muted { palette.accent } else { palette.line };
                ui.painter().circle_filled(led_rect.center(), 4.0, led_col);

                // Mute / Solo pills
                let m_btn = Button::new(RichText::new("M").small().color(if muted {
                    palette.on_accent
                } else {
                    palette.muted
                }))
                .fill(if muted { palette.error } else { palette.rail });
                if ui.add_sized(vec2(24.0, 22.0), m_btn).on_hover_text("Mute channel").clicked() {
                    cx.audio.flp_player.toggle_mute(ch.iid);
                }

                let s_btn = Button::new(RichText::new("S").small().color(if soloed {
                    palette.on_accent
                } else {
                    palette.muted
                }))
                .fill(if soloed { palette.accent } else { palette.rail });
                if ui.add_sized(vec2(24.0, 22.0), s_btn).on_hover_text("Solo channel").clicked() {
                    cx.audio.flp_player.toggle_solo(ch.iid);
                }

                // Channel color swatch
                if let Some([r, g, b]) = ch.color {
                    let (sw, _) = ui.allocate_exact_size(vec2(6.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(sw, CornerRadius::same(2), Color32::from_rgb(r, g, b));
                }

                // Name + plugin subtitle
                let name_w = (ui.available_width() - 185.0).clamp(90.0, 280.0);
                ui.add_sized(
                    vec2(name_w, 20.0),
                    Label::new(RichText::new(&ch.display_name).color(if muted {
                        palette.muted
                    } else {
                        palette.text
                    }))
                    .truncate(),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Quick "+ Kit" grab on resolved samples / audio clips
                    match &ch.source {
                        ChannelSourceKind::Sample(path) | ChannelSourceKind::AudioClip(path) => {
                            if ui
                                .small_button("+ Kit")
                                .on_hover_text("Import this sample into your open kit")
                                .clicked()
                            {
                                cx.actions.push(Action::ImportFlpSamples(vec![path.clone()]));
                            }
                            let sample_id = CHANNEL_AUDITION_BASE_ID - i64::from(ch.iid);
                            let (btn_r, resp) =
                                ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
                            paint_sf(
                                ui.painter(),
                                SfSymbol::PlayFill,
                                btn_r.shrink(3.0),
                                palette.accent,
                            );
                            if resp.on_hover_text("Audition raw sample").clicked() {
                                cx.audio.flp_player.pause();
                                cx.audio.player.play(sample_id, path, 0.0);
                            }
                            ui.label(RichText::new(ch.source.badge()).small().color(palette.live));
                        }
                        ChannelSourceKind::Synth(_) => {
                            let timbre = cx.audio.flp_player.timbre_for(ch.iid);
                            if ui
                                .small_button(format!("Synth: {}", timbre.label()))
                                .on_hover_text(
                                    "Click to cycle built-in timbre (Keys / Pluck / Bass / Bell)",
                                )
                                .clicked()
                            {
                                cx.audio.flp_player.cycle_timbre(ch.iid);
                            }
                        }
                        ChannelSourceKind::MissingSample => {
                            ui.label(RichText::new("Missing").small().color(palette.warning))
                                .on_hover_text(format!("Original path: {}", ch.raw_sample_path));
                        }
                        ChannelSourceKind::Automation => {}
                    }
                });
            });
        }
    });
}

fn indexed_accent(index: usize, fallback: Color32) -> Color32 {
    const PALETTE: [[u8; 3]; 6] = [
        [78, 154, 255],
        [52, 199, 89],
        [255, 159, 10],
        [191, 90, 242],
        [100, 210, 255],
        [255, 95, 126],
    ];
    let [r, g, b] = PALETTE[index % PALETTE.len()];
    let _ = fallback;
    Color32::from_rgb(r, g, b)
}

fn fmt_mmss(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}
