//! FLP Preview page: instant FL Studio `.flp` auditioning with OpenSound-style
//! macOS 26 Tahoe Liquid Glass UI, pure-Rust 4-timbre synth + resolved WAV playback.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use eframe::egui::{
    Align, Align2, Color32, ComboBox, Context, CornerRadius, CursorIcon, FontId, Frame, Id, Key,
    Label, Layout, Margin, Panel, Pos2, Rect, RichText, Role, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext, glass, player,
    sf_svg::{SfSymbol, paint_sf, paint_sf_rotated},
    theme,
    widgets::{checkbox, choice, empty_state, page_header, primary_button},
};
use crate::{
    config::FlpScannerSettings,
    core::{
        audio_engine::Status,
        flp_analyzer::SimpleDate,
        flp_parser::{PlaylistClipKind, find_flp_files},
        flp_synth::{ChannelSourceKind, FlpLoadJob, PreparedFlp, PreviewMode, StemMacro},
        module::Module,
    },
    utils::filesystem::{self, safe_component},
};

const BOUNCE_PREVIEW_ID: i64 = -2_000_000;
const CHANNEL_AUDITION_BASE_ID: i64 = -2_100_000;
const DRAG_THRESHOLD_PX: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortOrder {
    #[default]
    NewestFirst,
    OldestFirst,
    NameAsc,
    NameDesc,
}

impl SortOrder {
    pub const ALL: [Self; 4] =
        [Self::NewestFirst, Self::OldestFirst, Self::NameAsc, Self::NameDesc];

    pub const fn label(self) -> &'static str {
        match self {
            Self::NewestFirst => "Newest",
            Self::OldestFirst => "Oldest",
            Self::NameAsc => "Name A–Z",
            Self::NameDesc => "Name Z–A",
        }
    }
}

#[derive(Debug, Clone)]
struct FlpEntry {
    path: PathBuf,
    name: String,
    folder_hint: String,
    date_label: String,
    modified_secs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AudioSourceTab {
    #[default]
    MidiSynth,
    AudioBounce,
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
    sort_order: SortOrder,
    autoplay_on_select: bool,
    smart_start_drop: bool,
    source_tab: AudioSourceTab,
    show_unused_channels: bool,
    narrow_tab: NarrowTab,
    muted: bool,
    drag_arm: Option<(PathBuf, Pos2)>,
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
            sort_order: SortOrder::NewestFirst,
            autoplay_on_select: true,
            smart_start_drop: false,
            source_tab: AudioSourceTab::MidiSynth,
            show_unused_channels: false,
            narrow_tab: NarrowTab::List,
            muted: false,
            drag_arm: None,
        }
    }
}

impl State {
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
            self.entries.insert(0, build_entry(&path, &cfg.flp_dirs));
            self.apply_sort();
        }
        self.narrow_tab = NarrowTab::Deck;
        self.select_and_load(path, cfg, ctx, autoplay);
    }

    pub fn sort_order(&self) -> SortOrder {
        self.sort_order
    }

    pub fn set_sort_order(&mut self, order: SortOrder) {
        if self.sort_order != order {
            self.sort_order = order;
            self.apply_sort();
        }
    }

    pub fn entry_names(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.name.clone()).collect()
    }

    fn apply_sort(&mut self) {
        sort_entries(&mut self.entries, self.sort_order);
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
            let mut entries: Vec<FlpEntry> = found.iter().map(|p| build_entry(p, &dirs)).collect();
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

    pub fn poll(&mut self, audio: &mut player::Audio) {
        if let Some(rx) = &self.dir_scan_rx
            && let Ok(mut entries) = rx.try_recv()
        {
            sort_entries(&mut entries, self.sort_order);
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

/// Builds a concise, meaningful folder subtitle (e.g. `2025 · Recordings` instead of repeating `FLPS`).
fn compact_folder_hint(path: &Path, roots: &[PathBuf]) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    let rel = roots.iter().find_map(|r| parent.strip_prefix(r).ok()).unwrap_or(parent);
    let mut parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(os) => os.to_str().map(str::to_owned),
            _ => None,
        })
        .collect();
    // Drop redundant trailing "flps"/"flp" folders when there is richer context above them.
    while parts.len() > 1
        && parts
            .last()
            .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "flps" | "flp" | "projects"))
    {
        parts.pop();
    }
    let start = parts.len().saturating_sub(2);
    parts[start..].join(" · ")
}

fn sort_entries(entries: &mut [FlpEntry], order: SortOrder) {
    match order {
        SortOrder::NewestFirst => entries.sort_by(|a, b| {
            b.modified_secs
                .cmp(&a.modified_secs)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        SortOrder::OldestFirst => entries.sort_by(|a, b| {
            a.modified_secs
                .cmp(&b.modified_secs)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        SortOrder::NameAsc => entries.sort_by_key(|a| a.name.to_lowercase()),
        SortOrder::NameDesc => entries.sort_by_key(|a| std::cmp::Reverse(a.name.to_lowercase())),
    }
}

fn short_date_label(st: SystemTime) -> String {
    const MONTHS: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let Some(d) = SimpleDate::from_system_time(st) else {
        return String::new();
    };
    let mon = MONTHS.get((d.month as usize).saturating_sub(1)).copied().unwrap_or("");
    format!("{mon} {}, {}", d.day, d.year)
}

fn build_entry(path: &Path, roots: &[PathBuf]) -> FlpEntry {
    let name = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Untitled").to_owned();
    let folder_hint = compact_folder_hint(path, roots);
    let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
    let modified_secs =
        mtime.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let date_label = mtime.map(short_date_label).unwrap_or_default();
    FlpEntry { path: path.to_path_buf(), name, folder_hint, date_label, modified_secs }
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::FlpPreview);
    let palette = cx.palette;

    if state.dir_scan_rx.is_none()
        && (state.scanned_dirs != cx.settings.flp_scanner.flp_dirs
            || state.scanned_backups != cx.settings.flp_scanner.include_backups)
    {
        state.refresh_list(&cx.settings.flp_scanner, ui.ctx());
    }

    if state.entries.is_empty() && state.selected_path.is_none() && state.dir_scan_rx.is_none() {
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
            empty_state(
                ui,
                palette,
                "No FL Studio projects",
                "Open a .flp file, drop one here, or add a projects folder.",
                |ui| {
                    if primary_button(ui, palette, "Open .flp…").clicked() {
                        cx.actions.push(Action::ChooseFlpFile);
                    }
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::Folder),
                        "Add Folder…",
                        28.0,
                        false,
                        false,
                        palette,
                    )
                    .clicked()
                    {
                        cx.actions.push(Action::ChooseFlpFolders);
                    }
                },
            );
        });
        return;
    }

    let visible_indices = filtered_indices(state);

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
            .size_range(225.0..=360.0)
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
                &["Projects", "Player"],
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
            if q.is_empty() {
                return true;
            }
            e.name.to_lowercase().contains(&q) || e.folder_hint.to_lowercase().contains(&q)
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
            RichText::new(format!("PROJECTS · {}", visible.len()))
                .font(theme::strong(11.0))
                .color(palette.muted),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::ArrowCounterclockwise,
                "Refresh projects",
                24.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Refresh")
            .clicked()
            {
                state.refresh_list(&cx.settings.flp_scanner, ui.ctx());
            }
            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::Document,
                "Open .flp file",
                24.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Open .flp file…")
            .clicked()
            {
                cx.actions.push(Action::ChooseFlpFile);
            }
            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::Plus,
                "Add FLP folder",
                24.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Add projects folder…")
            .clicked()
            {
                cx.actions.push(Action::ChooseFlpFolders);
            }
        });
    });

    ui.add_space(6.0);
    theme::draw_search_pill(
        ui,
        Id::unique("flp_preview_search"),
        &mut state.search,
        "Search projects",
        ui.available_width(),
        palette,
    );

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let mut order = state.sort_order;
        ComboBox::from_id_salt("flp_preview_sort")
            .selected_text(order.label())
            .width(96.0)
            .show_ui(ui, |ui| {
                for opt in SortOrder::ALL {
                    if choice(ui, &mut order, opt, opt.label()) {
                        state.set_sort_order(opt);
                    }
                }
            });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            theme::draw_pill_toggle(
                ui,
                Id::unique("flp_preview_autoplay"),
                "Auto-play",
                &mut state.autoplay_on_select,
                palette,
            );
        });
    });

    ui.add_space(4.0);
    ui.separator();

    if state.dir_scan_rx.is_some() {
        ui.label(RichText::new("Scanning…").small().color(palette.muted));
    }

    if !ui.input(|i| i.pointer.primary_down()) {
        state.drag_arm = None;
    }

    let row_height = 48.0;
    let mut clicked_path: Option<PathBuf> = None;
    let mut drag_launch: Option<PathBuf> = None;

    ScrollArea::vertical().id_salt("flp_preview_rows").auto_shrink(false).show_rows(
        ui,
        row_height,
        visible.len(),
        |ui, range| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for pos in range {
                let entry = &state.entries[visible[pos]];
                let selected = state.selected_path.as_ref() == Some(&entry.path);
                let (outer_rect, resp) = ui.allocate_exact_size(
                    vec2(ui.available_width(), row_height),
                    Sense::click_and_drag(),
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }

                let pill_rect = outer_rect.shrink2(vec2(1.0, 2.0));
                if selected {
                    let sel_fill = if palette.dark {
                        Color32::from_rgba_unmultiplied(
                            palette.accent.r(),
                            palette.accent.g(),
                            palette.accent.b(),
                            56,
                        )
                    } else {
                        Color32::from_rgba_unmultiplied(
                            palette.accent.r(),
                            palette.accent.g(),
                            palette.accent.b(),
                            30,
                        )
                    };
                    let sel_rim = Color32::from_rgba_unmultiplied(
                        palette.accent.r(),
                        palette.accent.g(),
                        palette.accent.b(),
                        if palette.dark { 110 } else { 85 },
                    );
                    theme::paint_squircle_filled(ui.painter(), pill_rect, 9.0, sel_fill);
                    theme::paint_squircle_stroke(
                        ui.painter(),
                        pill_rect,
                        9.0,
                        Stroke::new(0.8, sel_rim),
                    );
                } else if resp.hovered() {
                    theme::paint_squircle_filled(ui.painter(), pill_rect, 9.0, palette.hover);
                }

                if resp.drag_started()
                    && let Some(origin) = resp.interact_pointer_pos()
                {
                    state.drag_arm = Some((entry.path.clone(), origin));
                }
                if resp.dragged()
                    && let Some((ref armed_path, origin)) = state.drag_arm
                    && armed_path == &entry.path
                    && let Some(now_pos) = resp.interact_pointer_pos()
                    && now_pos.distance(origin) >= DRAG_THRESHOLD_PX
                {
                    drag_launch = Some(entry.path.clone());
                    state.drag_arm = None;
                }
                if resp.clicked() {
                    clicked_path = Some(entry.path.clone());
                }

                let inner = pill_rect.shrink2(vec2(11.0, 5.0));
                let p = ui.painter().with_clip_rect(inner.intersect(ui.clip_rect()));
                let title_font =
                    if selected { theme::strong(13.0) } else { FontId::proportional(13.0) };
                let title_col =
                    if selected && !palette.dark { palette.accent } else { palette.text };

                let subtitle = match (entry.folder_hint.is_empty(), entry.date_label.is_empty()) {
                    (false, false) => format!("{} · {}", entry.folder_hint, entry.date_label),
                    (false, true) => entry.folder_hint.clone(),
                    (true, false) => entry.date_label.clone(),
                    (true, true) => String::new(),
                };

                if subtitle.is_empty() {
                    p.text(
                        pos2(inner.left(), inner.center().y),
                        Align2::LEFT_CENTER,
                        &entry.name,
                        title_font,
                        title_col,
                    );
                } else {
                    p.text(
                        pos2(inner.left(), inner.top() + 9.0),
                        Align2::LEFT_CENTER,
                        &entry.name,
                        title_font,
                        title_col,
                    );
                    p.text(
                        pos2(inner.left(), inner.bottom() - 7.5),
                        Align2::LEFT_CENTER,
                        &subtitle,
                        FontId::proportional(11.0),
                        palette.muted,
                    );
                }
            }
        },
    );

    if let Some(path) = drag_launch {
        cx.actions.push(Action::DragFlpFile(path));
    } else if let Some(path) = clicked_path {
        state.narrow_tab = NarrowTab::Deck;
        state.select_and_load(path, &cx.settings.flp_scanner, ui.ctx(), state.autoplay_on_select);
    }
}

fn audition_deck(state: &mut State, visible: &[usize], ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;

    if let Some(job) = &state.load_job {
        let name = job.path.file_stem().and_then(|s| s.to_str()).unwrap_or("project");
        empty_state(ui, palette, &format!("Loading “{name}”…"), "", |_| {});
        return;
    }

    if let Some(err) = &state.load_error {
        empty_state(ui, palette, "Could not open project", err, |ui| {
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::Folder),
                "Open .flp…",
                28.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                cx.actions.push(Action::ChooseFlpFile);
            }
        });
        return;
    }

    let Some(prepared) = state.loaded.clone() else {
        empty_state(
            ui,
            palette,
            "Select a project",
            "Choose a beat on the left or press ↑ / ↓.",
            |ui| {
                if primary_button(ui, palette, "Open .flp…").clicked() {
                    cx.actions.push(Action::ChooseFlpFile);
                }
            },
        );
        return;
    };

    beat_header(&prepared, ui, cx);
    ui.add_space(6.0);

    mode_bar(state, &prepared, ui, cx);
    ui.add_space(8.0);

    if state.source_tab == AudioSourceTab::AudioBounce
        && let Some(bounce) = &prepared.sibling_bounce
    {
        player::waveform_path(ui, palette, cx.audio, bounce, BOUNCE_PREVIEW_ID, 132.0);
    } else {
        arrangement_canvas(&prepared, ui, cx);
    }
    ui.add_space(10.0);

    // OpenSound 1:1 macOS 26 Tahoe Playbar
    opensound_playbar(state, &prepared, visible, ui, cx);
    ui.add_space(10.0);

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
        ui.add_space(4.0);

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
        ui.spacing_mut().item_spacing.x = 6.0;
        if theme::draw_glass_capsule_button(
            ui,
            Some(SfSymbol::ArrowUpRightSquare),
            "Open in FL Studio",
            28.0,
            false,
            true,
            palette,
        )
        .clicked()
            && let Err(err) = filesystem::open_default(&prepared.project.path)
        {
            cx.actions.push(Action::Report(format!("Could not open .flp: {err}")));
        }
        if theme::draw_glass_capsule_button(
            ui,
            Some(SfSymbol::Folder),
            "Reveal",
            28.0,
            false,
            false,
            palette,
        )
        .clicked()
            && let Err(err) = filesystem::reveal(&prepared.project.path)
        {
            cx.actions.push(Action::Report(format!("Could not reveal .flp: {err}")));
        }

        // Draggable `.flp` chip so you can drag the loaded project straight into FL Studio or Explorer
        {
            let (dr, dresp) = ui.allocate_exact_size(vec2(88.0, 28.0), Sense::drag());
            dresp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Drag .flp"));
            if dresp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            theme::paint_tahoe_glass_capsule(
                ui.painter(),
                dr,
                dresp.hovered(),
                false,
                false,
                palette,
            );
            let fg = if dresp.hovered() { palette.text } else { palette.text.gamma_multiply(0.9) };
            let ic_r =
                Rect::from_center_size(pos2(dr.left() + 18.0, dr.center().y), Vec2::splat(13.0));
            theme::draw_sf(ui.painter(), SfSymbol::DocumentOnDocument, ic_r, 12.5, fg);
            ui.painter().text(
                pos2(dr.left() + 30.0, dr.center().y),
                Align2::LEFT_CENTER,
                "Drag .flp",
                FontId::proportional(12.5),
                fg,
            );
            if dresp.drag_started() {
                cx.actions.push(Action::DragFlpFile(prepared.project.path.clone()));
            }
            dresp.on_hover_text("Drag directly into FL Studio, Explorer, or Discord");
        }

        let has_midi = prepared.project.patterns.iter().any(|p| !p.notes.is_empty());
        if has_midi
            && theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::SquareAndArrowUp),
                "Export MIDI…",
                28.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Export project MIDI tracks and patterns as a .zip")
            .clicked()
        {
            let zip_name = format!("{} MIDI.zip", safe_component(&prepared.project.name()));
            cx.actions.push(Action::ExportFlpMidiZip {
                name: zip_name,
                flp_path: prepared.project.path.clone(),
            });
        }

        let resolved_paths = prepared.resolved_sample_paths();
        if !resolved_paths.is_empty()
            && theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::Plus),
                &format!("Add {} to Kit", resolved_paths.len()),
                28.0,
                false,
                false,
                palette,
            )
            .clicked()
        {
            cx.actions.push(Action::ImportFlpSamples(resolved_paths));
        }
    });
}

fn badge_pill(ui: &mut Ui, palette: theme::Palette, text: &str, color: Color32) {
    let bg =
        if palette.dark { Color32::from_white_alpha(14) } else { Color32::from_black_alpha(9) };
    Frame::new()
        .fill(bg)
        .stroke(Stroke::new(0.75, palette.surface_border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(text).font(FontId::proportional(11.5)).color(color));
        });
}

fn mode_bar(state: &mut State, prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let cur_mode = cx.audio.flp_player.mode();
    let is_pattern = matches!(cur_mode, PreviewMode::Pattern(_));

    ui.horizontal_wrapped(|ui| {
        if let Some(clicked) = theme::draw_segmented_glass_tabs(
            ui,
            Id::unique("flp_mode_tabs"),
            &["Song", "Pattern"],
            usize::from(is_pattern),
            156.0,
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

        if let PreviewMode::Pattern(mut cur_pat) = cx.audio.flp_player.mode()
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
                        let label = format!("{} ({})", pat.display_name(), pat.notes.len());
                        if choice(ui, &mut cur_pat, pat.id, &label) {
                            cx.audio.flp_player.set_mode(PreviewMode::Pattern(pat.id), 0);
                        }
                    }
                });
        }

        if prepared.drop_tick > 0 && cur_mode == PreviewMode::Song {
            let drop_bar = prepared.bar_of_tick(prepared.drop_tick);
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::PlayFill),
                &format!("Drop · Bar {drop_bar}"),
                28.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                state.source_tab = AudioSourceTab::MidiSynth;
                cx.audio.player.stop();
                cx.audio.flp_player.play_from(prepared.drop_tick);
            }
            checkbox(ui, &mut state.smart_start_drop, "Start at drop");
        }

        if prepared.sibling_bounce.is_some() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let active = usize::from(state.source_tab == AudioSourceTab::AudioBounce);
                if let Some(clicked) = theme::draw_segmented_glass_tabs(
                    ui,
                    Id::unique("flp_source_tabs"),
                    &["MIDI Preview", "Audio Bounce"],
                    active,
                    206.0,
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
        Stroke::new(0.85, palette.surface_border),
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
    let grid_col = palette.line.gamma_multiply(0.5);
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
                FontId::proportional(10.5),
                palette.muted,
            );
        }
    }

    let draw_playlist = mode == PreviewMode::Song
        && prepared.has_active_playlist
        && prepared.project.primary_arrangement().is_some();

    if draw_playlist {
        if let Some(arr) = prepared.project.primary_arrangement() {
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
                        .unwrap_or_else(|| indexed_accent(usize::from(pat_id))),
                    PlaylistClipKind::Channel(iid) => prepared
                        .channel_info(iid)
                        .and_then(|ch| ch.color)
                        .map(|[r, g, b]| Color32::from_rgb(r, g, b))
                        .unwrap_or(palette.live),
                };
                let fill = if clip.muted {
                    base_color.gamma_multiply(0.22)
                } else {
                    base_color.gamma_multiply(0.78)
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
                "No MIDI notes",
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
                    .unwrap_or_else(|| indexed_accent(usize::from(note.channel_iid)));
                let nrect =
                    Rect::from_min_max(pos2(x0, cy - note_h * 0.5), pos2(x1, cy + note_h * 0.5));
                painter.rect_filled(nrect, CornerRadius::same(2), color.gamma_multiply(0.88));
            }
        }
    }

    if mode == PreviewMode::Song && prepared.drop_tick > 0 && prepared.drop_tick < total_ticks {
        let dx = tick_to_x(prepared.drop_tick);
        painter.line_segment(
            [pos2(dx, inner.top()), pos2(dx, inner.bottom())],
            Stroke::new(1.5, palette.warning.gamma_multiply(0.8)),
        );
    }

    let px = tick_to_x(playhead);
    painter.line_segment(
        [pos2(px, rect.top() + 2.0), pos2(px, rect.bottom() - 2.0)],
        Stroke::new(2.0, palette.accent),
    );
    painter.circle_filled(pos2(px, rect.top() + 5.0), 3.5, palette.accent);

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

/// OpenSound 1:1 macOS 26 Tahoe Playbar:
/// - Grouped Liquid Glass transport capsule (`Prev | Play/Pause | Stop | Next`) with SF Symbols
/// - Subtle Liquid Glass Loop capsule (`ArrowTrianglehead2Clockwise` + `Loop`)
/// - Crisp SF Pro position readout (`Bar 12 · 0:21 / 0:30`)
/// - Authentic macOS Tahoe thick white capsule volume pill (dynamic speaker + scroll ±5%)
fn opensound_playbar(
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

    let hov_chip =
        if palette.dark { Color32::from_white_alpha(20) } else { Color32::from_black_alpha(14) };

    let mut step_delta = 0isize;
    let mut toggle_play = false;
    let mut stop_now = false;

    ui.horizontal(|ui| {
        ui.set_height(32.0);
        ui.spacing_mut().item_spacing.x = 8.0;

        // 1. Grouped Apple Liquid Glass Transport Capsule (`[ Prev | Play/Pause | Stop | Next ]`)
        let (tr_rect, _) = ui.allocate_exact_size(vec2(124.0, 32.0), Sense::hover());
        theme::paint_grouped_glass_pill(ui.painter(), tr_rect, palette);

        let mut g = ui.new_child(
            eframe::egui::UiBuilder::new()
                .max_rect(tr_rect.shrink2(vec2(5.0, 2.0)))
                .layout(Layout::left_to_right(Align::Center)),
        );
        g.spacing_mut().item_spacing.x = 3.0;

        // Previous
        {
            let (r, resp) = g.allocate_exact_size(Vec2::splat(26.0), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Previous beat"));
            if resp.hovered() {
                g.ctx().set_cursor_icon(CursorIcon::PointingHand);
                g.painter().circle_filled(r.center(), 12.0, hov_chip);
            }
            theme::draw_sf(
                g.painter(),
                SfSymbol::BackwardEndFill,
                r,
                13.0,
                if resp.hovered() { palette.text } else { palette.text.gamma_multiply(0.88) },
            );
            if resp.on_hover_text("Previous (Up)").clicked() {
                step_delta = -1;
            }
        }

        // Play / Pause (only primary accent circle when playing)
        {
            let (r, resp) = g.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            let name = if playing { "Pause" } else { "Play" };
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            if resp.hovered() {
                g.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if playing {
                let col = if resp.hovered() {
                    Color32::from_rgb(
                        palette.accent.r().saturating_add(18),
                        palette.accent.g().saturating_add(18),
                        palette.accent.b().saturating_add(12),
                    )
                } else {
                    palette.accent
                };
                g.painter().circle_filled(r.center(), 12.5, col);
            } else if resp.hovered() {
                g.painter().circle_filled(r.center(), 12.5, hov_chip);
            }
            let sym = if playing { SfSymbol::PauseFill } else { SfSymbol::PlayFill };
            theme::draw_sf(
                g.painter(),
                sym,
                r,
                13.0,
                if playing {
                    palette.on_accent
                } else if resp.hovered() {
                    palette.text
                } else {
                    palette.text.gamma_multiply(0.92)
                },
            );
            if resp.on_hover_text("Play / Pause (Space)").clicked() {
                toggle_play = true;
            }
        }

        // Stop
        {
            let (r, resp) = g.allocate_exact_size(Vec2::splat(26.0), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Stop"));
            if resp.hovered() {
                g.ctx().set_cursor_icon(CursorIcon::PointingHand);
                g.painter().circle_filled(r.center(), 12.0, hov_chip);
            }
            let sq = Rect::from_center_size(r.center(), Vec2::splat(8.5));
            theme::paint_squircle_filled(
                g.painter(),
                sq,
                2.2,
                if resp.hovered() { palette.text } else { palette.text.gamma_multiply(0.86) },
            );
            if resp.on_hover_text("Stop").clicked() {
                stop_now = true;
            }
        }

        // Next
        {
            let (r, resp) = g.allocate_exact_size(Vec2::splat(26.0), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Next beat"));
            if resp.hovered() {
                g.ctx().set_cursor_icon(CursorIcon::PointingHand);
                g.painter().circle_filled(r.center(), 12.0, hov_chip);
            }
            let ic_r = Rect::from_center_size(r.center(), Vec2::splat(13.0));
            paint_sf_rotated(
                g.painter(),
                SfSymbol::BackwardEndFill,
                ic_r,
                if resp.hovered() { palette.text } else { palette.text.gamma_multiply(0.88) },
                std::f32::consts::PI,
            );
            if resp.on_hover_text("Next (Down)").clicked() {
                step_delta = 1;
            }
        }

        // 2. Subtle Liquid Glass Loop Pill (translucent accent tint when on — never a loud solid box)
        let looping = cx.audio.flp_player.looping();
        if theme::draw_glass_capsule_button(
            ui,
            Some(SfSymbol::ArrowTrianglehead2Clockwise),
            "Loop",
            30.0,
            looping,
            false,
            palette,
        )
        .on_hover_text("Loop playback")
        .clicked()
        {
            cx.audio.flp_player.set_looping(!looping);
        }

        // 3. Clean SF Pro position readout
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
            .font(FontId::proportional(12.5))
            .color(palette.muted),
        );

        // 4. Right: OpenSound's Authentic macOS Tahoe Thick White Capsule Volume Pill
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut vol = cx.audio.volume();
            let show_pct = ui.available_width() >= 156.0;
            let vol_w = if show_pct { 150.0 } else { 104.0 };
            let vr = theme::draw_tahoe_volume_pill(
                ui,
                Id::unique("flp_preview_vol_pill"),
                &mut vol,
                &mut state.muted,
                vol_w,
                show_pct,
                palette,
            );
            if vr.volume_changed || vr.mute_toggled {
                let eff = if state.muted { 0 } else { vol };
                cx.audio.set_volume(eff);
                if !state.muted {
                    cx.settings.audio.volume = vol;
                }
            }
        });
    });

    if step_delta != 0 {
        step_selection(state, visible, step_delta, &cx.settings.flp_scanner, ui.ctx());
    }
    if toggle_play {
        toggle_active_playback(state, cx.audio);
    }
    if stop_now {
        cx.audio.flp_player.stop();
        cx.audio.player.stop();
    }
}

fn channel_mixer(state: &mut State, prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(RichText::new("CHANNELS").font(theme::strong(11.0)).color(palette.muted));
        ui.add_space(4.0);
        for (label, m) in [
            ("All", StemMacro::All),
            ("Drums Only", StemMacro::DrumsOnly),
            ("Melody Only", StemMacro::MelodyOnly),
            ("Mute Vocals", StemMacro::MuteVocals),
        ] {
            if theme::draw_glass_capsule_button(ui, None, label, 24.0, false, false, palette)
                .clicked()
            {
                cx.audio.flp_player.apply_stem_macro(m);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            checkbox(ui, &mut state.show_unused_channels, "Show unused");
        });
    });

    ui.add_space(2.0);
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
        ui.label(RichText::new("No active channels.").color(palette.muted));
        return;
    }

    ScrollArea::vertical().id_salt("flp_preview_channels").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for &idx in &visible_channels {
            let ch = &prepared.channels[idx];
            let muted = cx.audio.flp_player.is_channel_muted(ch.iid);
            let soloed = cx.audio.flp_player.is_channel_soloed(ch.iid);
            let triggered = cx.audio.flp_player.channel_triggered_recently(ch.iid);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // Live trigger LED
                let (led_rect, _) = ui.allocate_exact_size(vec2(10.0, 22.0), Sense::hover());
                let led_col = if triggered && !muted { palette.accent } else { palette.line };
                ui.painter().circle_filled(led_rect.center(), 3.8, led_col);

                // Clean circular Mute / Solo pills
                if draw_ms_pill(ui, "M", muted, palette.error, palette)
                    .on_hover_text("Mute")
                    .clicked()
                {
                    cx.audio.flp_player.toggle_mute(ch.iid);
                }
                if draw_ms_pill(ui, "S", soloed, palette.accent, palette)
                    .on_hover_text("Solo")
                    .clicked()
                {
                    cx.audio.flp_player.toggle_solo(ch.iid);
                }

                if let Some([r, g, b]) = ch.color {
                    let (sw, _) = ui.allocate_exact_size(vec2(5.0, 15.0), Sense::hover());
                    ui.painter().rect_filled(sw, CornerRadius::same(2), Color32::from_rgb(r, g, b));
                }

                let name_w = (ui.available_width() - 185.0).clamp(90.0, 280.0);
                ui.add_sized(
                    vec2(name_w, 22.0),
                    Label::new(RichText::new(&ch.display_name).color(if muted {
                        palette.muted
                    } else {
                        palette.text
                    }))
                    .truncate(),
                );

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    match &ch.source {
                        ChannelSourceKind::Sample(path) | ChannelSourceKind::AudioClip(path) => {
                            if theme::draw_glass_capsule_button(
                                ui,
                                Some(SfSymbol::Plus),
                                "Kit",
                                22.0,
                                false,
                                false,
                                palette,
                            )
                            .on_hover_text("Add sample to open kit")
                            .clicked()
                            {
                                cx.actions.push(Action::ImportFlpSamples(vec![path.clone()]));
                            }
                            let sample_id = CHANNEL_AUDITION_BASE_ID - i64::from(ch.iid);
                            let (btn_r, resp) =
                                ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                ui.painter().circle_filled(btn_r.center(), 10.0, palette.hover);
                            }
                            paint_sf(
                                ui.painter(),
                                SfSymbol::PlayFill,
                                btn_r.shrink(4.0),
                                palette.accent,
                            );
                            if resp.on_hover_text("Audition sample").clicked() {
                                cx.audio.flp_player.pause();
                                cx.audio.player.play(sample_id, path, 0.0);
                            }
                            ui.label(
                                RichText::new(ch.source.badge())
                                    .font(FontId::proportional(11.5))
                                    .color(palette.live),
                            );
                        }
                        ChannelSourceKind::Synth(_) => {
                            let timbre = cx.audio.flp_player.timbre_for(ch.iid);
                            if theme::draw_glass_capsule_button(
                                ui,
                                Some(SfSymbol::MusicNote),
                                &format!("Synth: {}", timbre.label()),
                                22.0,
                                false,
                                false,
                                palette,
                            )
                            .on_hover_text("Switch synth timbre")
                            .clicked()
                            {
                                cx.audio.flp_player.cycle_timbre(ch.iid);
                            }
                        }
                        ChannelSourceKind::MissingSample => {
                            ui.label(
                                RichText::new("Missing")
                                    .font(FontId::proportional(11.5))
                                    .color(palette.warning),
                            )
                            .on_hover_text(&ch.raw_sample_path);
                        }
                        ChannelSourceKind::Automation => {}
                    }
                });
            });
        }
    });
}

fn draw_ms_pill(
    ui: &mut Ui,
    label: &str,
    active: bool,
    active_col: Color32,
    palette: theme::Palette,
) -> eframe::egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, active, label));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let bg = if active {
        active_col
    } else if resp.hovered() {
        palette.raised
    } else if palette.dark {
        Color32::from_white_alpha(14)
    } else {
        Color32::from_black_alpha(10)
    };
    theme::paint_squircle_filled(ui.painter(), rect, 6.0, bg);
    let fg = if active { palette.on_accent } else { palette.muted };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, label, theme::strong(11.0), fg);
    resp
}

fn indexed_accent(index: usize) -> Color32 {
    const PALETTE: [[u8; 3]; 6] = [
        [78, 154, 255],
        [52, 199, 89],
        [255, 159, 10],
        [191, 90, 242],
        [100, 210, 255],
        [255, 95, 126],
    ];
    let [r, g, b] = PALETTE[index % PALETTE.len()];
    Color32::from_rgb(r, g, b)
}

fn fmt_mmss(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}
