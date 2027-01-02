//! Two parts of the Manager page: the OpenExplorer-style `.flp` file browser of its
//! “Folders” view, and the floating macOS 26 Tahoe Liquid Glass window that plays a
//! project over either view.

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, channel},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use egui::{
    Align, Align2, Color32, ComboBox, Context, CornerRadius, CursorIcon, FontId, Frame, Id, Key,
    Label, Layout, Margin, Modal, Modifiers, Pos2, Rect, RichText, Role, ScrollArea, Sense, Shape,
    Stroke, StrokeKind, Ui, UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext, flp_manager, glass, player,
    sf_svg::{SfSymbol, paint_sf_rotated},
    theme,
    widgets::{choice, empty_state, primary_button},
};
use crate::{
    config::Settings,
    core::{
        audio_engine::Status,
        flp_analyzer::SimpleDate,
        flp_parser::{PlaylistClipKind, find_flp_files},
        flp_synth::{
            ChannelSourceKind, FlpLoadJob, PreparedFlp, PreviewMode, StemMacro, SynthTimbre,
        },
    },
    utils::filesystem::{self, safe_component},
};

pub const PROJECT_AUDIO_ID: i64 = -2_000_000;
const CHANNEL_AUDITION_BASE_ID: i64 = -2_100_000;
const SEARCH: &str = "flp_preview_search";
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

#[derive(Debug, Clone)]
struct SubDirItem {
    path: PathBuf,
    name: String,
    date_label: String,
    modified_secs: u64,
}

#[derive(Debug, Clone)]
enum BrowserRow {
    ParentDir(PathBuf),
    SubDir(SubDirItem),
    Flp(FlpEntry),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AudioSourceTab {
    #[default]
    MidiSynth,
    AudioBounce,
}

pub struct State {
    entries: Vec<FlpEntry>,
    pinned_files: Vec<PathBuf>,
    scanned_dirs: Vec<PathBuf>,
    scanned_backups: bool,
    dir_scan_rx: Option<Receiver<Vec<FlpEntry>>>,

    // OpenExplorer-style directory browser state
    current_dir: Option<PathBuf>,
    dir_back: Vec<PathBuf>,
    dir_forward: Vec<PathBuf>,
    cached_dir_path: Option<PathBuf>,
    cached_dir_backups: bool,
    dir_subdirs: Vec<SubDirItem>,
    dir_flps: Vec<FlpEntry>,
    search: String,
    sort_order: SortOrder,
    drag_arm: Option<(PathBuf, Pos2)>,
    /// What the browser lists, kept because there can be thousands of files.
    rows: Vec<BrowserRow>,
    /// The search that the rows are for. `None` when the files have changed since.
    rows_for: Option<String>,

    // Floating preview window state
    preview_open: bool,
    selected_path: Option<PathBuf>,
    load_job: Option<FlpLoadJob>,
    loaded: Option<Arc<PreparedFlp>>,
    load_error: Option<String>,
    pending_autoplay: bool,
    source_tab: AudioSourceTab,
    external_audio: Option<PathBuf>,
    prefer_audio_bounce: bool,
    /// When opening Preview while inline Audio is already playing, keep Audio untouched
    /// when the background MIDI `FlpLoadJob` completes.
    preserve_active_audio: bool,
    /// Optional seek target (in seconds) applied when a pending `FlpLoadJob` completes.
    pending_seek_secs: Option<f64>,
    /// Signals `App::poll_background` to mirror Preview's active project/mode into the global playbar.
    sync_dirty: bool,
    muted: bool,
    /// The window shows the notes on the project instead of its channels.
    show_notes: bool,
    /// A text field had the focus in the last frame.
    /// A text field other than the search had the focus.
    was_typing: bool,
    /// Brief guard so releasing an external OLE drag never closes the modal preview.
    just_dragged_frames: u8,
    header_drag_arm: Option<(PathBuf, Pos2)>,
    /// The project to go on to: 1 for the next, -1 for the previous one.
    step: isize,
    /// Opened since the Manager last asked.
    opened: Option<PathBuf>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            pinned_files: Vec::new(),
            scanned_dirs: Vec::new(),
            scanned_backups: false,
            dir_scan_rx: None,
            current_dir: None,
            dir_back: Vec::new(),
            dir_forward: Vec::new(),
            cached_dir_path: None,
            cached_dir_backups: false,
            dir_subdirs: Vec::new(),
            dir_flps: Vec::new(),
            search: String::new(),
            sort_order: SortOrder::NewestFirst,
            drag_arm: None,
            rows: Vec::new(),
            rows_for: None,
            preview_open: false,
            selected_path: None,
            load_job: None,
            loaded: None,
            load_error: None,
            pending_autoplay: false,
            source_tab: AudioSourceTab::MidiSynth,
            external_audio: None,
            prefer_audio_bounce: false,
            preserve_active_audio: false,
            pending_seek_secs: None,
            sync_dirty: false,
            muted: false,
            show_notes: false,
            was_typing: false,
            just_dragged_frames: 0,
            header_drag_arm: None,
            step: 0,
            opened: None,
        }
    }
}

impl State {
    pub fn open_file(
        &mut self,
        path: PathBuf,
        audio_engine: &mut player::Audio,
        settings: &Settings,
        ctx: &Context,
        autoplay: bool,
    ) {
        self.open_file_preserving(path, None, false, None, audio_engine, settings, ctx, autoplay);
    }

    /// Opens an FL Studio project in the preview window, reusing any already-loaded
    /// project and preserving active MIDI or Audio playback position when opening the
    /// project that is already playing.
    #[allow(clippy::too_many_arguments)]
    pub fn open_file_preserving(
        &mut self,
        path: PathBuf,
        audio: Option<PathBuf>,
        prefer_audio: bool,
        existing_loaded: Option<Arc<PreparedFlp>>,
        audio_engine: &mut player::Audio,
        settings: &Settings,
        ctx: &Context,
        autoplay: bool,
    ) {
        let wanted = flp_manager::key(&path);
        self.external_audio = audio.filter(|p| p.is_file());
        self.prefer_audio_bounce = prefer_audio;
        if !self.pinned_files.iter().any(|p| p == &path) {
            self.pinned_files.insert(0, path.clone());
        }
        if !self.entries.iter().any(|e| e.path == path) {
            self.entries.insert(0, build_entry(&path, &roots(settings)));
            self.apply_sort();
        }
        if self.current_dir.is_none()
            && let Some(parent) = path.parent()
            && parent.is_dir()
        {
            self.current_dir = Some(parent.to_path_buf());
            self.cached_dir_path = None;
        }

        let same_as_loaded = self.loaded.as_ref().is_some_and(|p| flp_manager::key(&p.project.path) == wanted);
        let matching_loaded = if same_as_loaded {
            self.loaded.clone()
        } else {
            existing_loaded.filter(|p| flp_manager::key(&p.project.path) == wanted)
        };
        let same_selected = self.selected_path.as_deref().is_some_and(|p| flp_manager::key(p) == wanted);
        let already_audio_active = audio_engine.player.sample() == Some(PROJECT_AUDIO_ID)
            && audio_engine.player.status() != Status::Stopped
            && (same_selected || matching_loaded.is_some());
        let already_midi_active = audio_engine
            .flp_player
            .prepared()
            .is_some_and(|p| flp_manager::key(&p.project.path) == wanted)
            && audio_engine.flp_player.status() != Status::Stopped;

        self.preview_open = true;
        self.selected_path = Some(path.clone());
        self.opened = Some(path.clone());
        self.load_error = None;
        self.sync_dirty = true;

        // Case 1: Same project already has PreparedFlp in memory.
        if let Some(prepared) = matching_loaded {
            self.load_job = None;
            self.preserve_active_audio = false;
            self.pending_seek_secs = None;
            self.loaded = Some(prepared.clone());
            if already_audio_active && self.effective_audio().is_some() {
                self.source_tab = AudioSourceTab::AudioBounce;
                if autoplay && audio_engine.player.status() == Status::Paused {
                    audio_engine.player.set_paused(false);
                }
                return;
            }
            if already_midi_active {
                self.source_tab = AudioSourceTab::MidiSynth;
                if autoplay && audio_engine.flp_player.status() == Status::Paused {
                    audio_engine.flp_player.play();
                }
                return;
            }
            let mode = prepared.default_mode;
            let bounce = self.effective_audio().map(Path::to_path_buf);
            if prefer_audio
                && let Some(ref b) = bounce
            {
                self.source_tab = AudioSourceTab::AudioBounce;
                audio_engine.flp_player.load(prepared, mode, 0, false);
                if autoplay {
                    audio_engine.player.play(PROJECT_AUDIO_ID, b, 0.0);
                }
            } else {
                self.source_tab = AudioSourceTab::MidiSynth;
                if autoplay && audio_engine.player.sample() == Some(PROJECT_AUDIO_ID) {
                    audio_engine.player.stop();
                }
                audio_engine.flp_player.load(prepared, mode, 0, autoplay);
            }
            return;
        }

        // Case 2: Same project is currently playing inline Audio, load MIDI silently in background.
        if already_audio_active && self.effective_audio().is_some() {
            self.source_tab = AudioSourceTab::AudioBounce;
            self.preserve_active_audio = true;
            self.pending_autoplay = false;
            self.pending_seek_secs = None;
            self.start_load_job(path, settings, ctx);
            return;
        }

        // Case 3: Different project (or stopped without cached PreparedFlp) — stop stale audio/MIDI first.
        audio_engine.flp_player.stop();
        if audio_engine.player.sample() == Some(PROJECT_AUDIO_ID) {
            audio_engine.player.stop();
        }
        self.loaded = None;
        self.preserve_active_audio = false;
        self.pending_seek_secs = None;
        self.pending_autoplay = autoplay;
        self.source_tab = if prefer_audio && self.external_audio.is_some() {
            AudioSourceTab::AudioBounce
        } else {
            AudioSourceTab::MidiSynth
        };
        self.start_load_job(path, settings, ctx);
    }

    fn effective_audio(&self) -> Option<&Path> {
        self.external_audio
            .as_deref()
            .or_else(|| self.loaded.as_ref().and_then(|p| p.sibling_bounce.as_deref()))
    }

    pub fn effective_audio_path(&self) -> Option<PathBuf> {
        self.effective_audio().map(Path::to_path_buf)
    }

    pub fn selected_path(&self) -> Option<&Path> {
        self.selected_path.as_deref()
    }

    pub fn is_audio_mode(&self) -> bool {
        self.source_tab == AudioSourceTab::AudioBounce && self.effective_audio().is_some()
    }

    pub fn take_sync_dirty(&mut self) -> bool {
        std::mem::take(&mut self.sync_dirty)
    }

    pub fn request_step(&mut self, delta: isize) {
        self.step = delta;
    }

    pub fn set_active_playing(&mut self, play: bool, audio: &mut player::Audio) {
        if self.is_audio_mode() {
            if let Some(bounce) = self.effective_audio().map(Path::to_path_buf) {
                if play {
                    audio.flp_player.pause();
                    if audio.player.sample() == Some(PROJECT_AUDIO_ID)
                        && audio.player.status() == Status::Paused
                    {
                        audio.player.set_paused(false);
                    } else if audio.player.sample() != Some(PROJECT_AUDIO_ID)
                        || audio.player.status() == Status::Stopped
                    {
                        audio.player.play(PROJECT_AUDIO_ID, &bounce, 0.0);
                    }
                } else if audio.player.sample() == Some(PROJECT_AUDIO_ID) {
                    audio.player.set_paused(true);
                }
            }
        } else if play {
            if audio.player.sample() == Some(PROJECT_AUDIO_ID) {
                audio.player.stop();
            }
            audio.flp_player.play();
        } else {
            audio.flp_player.pause();
        }
    }

    /// The project that was opened since the last call, for the Manager to select.
    pub fn take_opened(&mut self) -> Option<PathBuf> {
        self.opened.take()
    }

    /// Closes the floating Preview modal without interrupting ongoing playback.
    pub fn close_preview(&mut self) {
        self.preview_open = false;
        self.sync_dirty = true;
    }

    pub fn is_preview_open(&self) -> bool {
        self.preview_open
    }

    pub fn mark_drag_finished(&mut self) {
        self.just_dragged_frames = 4;
        self.header_drag_arm = None;
        self.drag_arm = None;
    }

    pub fn current_dir(&self) -> Option<&Path> {
        self.current_dir.as_deref()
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
        sort_entries(&mut self.dir_flps, self.sort_order);
        sort_subdirs(&mut self.dir_subdirs, self.sort_order);
        self.rows_for = None;
    }

    pub fn refresh_list(&mut self, settings: &Settings, ctx: &Context) {
        let (dirs, cfg) = (roots(settings), &settings.flp_scanner);
        self.scanned_dirs = dirs.clone();
        self.scanned_backups = cfg.include_backups;
        self.cached_dir_path = None;
        if self.current_dir.as_ref().is_none_or(|d| !d.is_dir()) {
            self.current_dir = dirs.iter().find(|d| d.is_dir()).cloned();
        }

        let recursive = cfg.recursive;
        let include_backups = cfg.include_backups;
        let pinned = self.pinned_files.clone();
        let (tx, rx) = channel();
        let wake_ctx = ctx.clone();
        let _ = std::thread::Builder::new().name("flp-preview-index".to_owned()).spawn(move || {
            let mut found = Vec::new();
            // Folders in the list can be inside each other.
            let mut seen = HashSet::new();
            let in_folders =
                dirs.iter().flat_map(|dir| find_flp_files(dir, recursive, include_backups));
            for p in in_folders.chain(pinned.into_iter().filter(|p| p.is_file())) {
                if seen.insert(flp_manager::key(&p)) {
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

    fn navigate_to(&mut self, target: PathBuf, record_history: bool) {
        if !target.is_dir() {
            return;
        }
        if record_history
            && let Some(prev) = self.current_dir.clone()
            && prev != target
        {
            self.dir_back.push(prev);
            self.dir_forward.clear();
        }
        self.current_dir = Some(target);
        self.cached_dir_path = None;
        self.search.clear();
    }

    fn navigate_back(&mut self) {
        if let Some(prev) = self.dir_back.pop() {
            if let Some(cur) = self.current_dir.clone() {
                self.dir_forward.push(cur);
            }
            self.current_dir = Some(prev);
            self.cached_dir_path = None;
            self.search.clear();
        }
    }

    fn navigate_forward(&mut self) {
        if let Some(next) = self.dir_forward.pop() {
            if let Some(cur) = self.current_dir.clone() {
                self.dir_back.push(cur);
            }
            self.current_dir = Some(next);
            self.cached_dir_path = None;
            self.search.clear();
        }
    }

    fn navigate_up(&mut self) {
        if let Some(parent) = self.current_dir.as_ref().and_then(|d| d.parent())
            && parent.is_dir()
        {
            self.navigate_to(parent.to_path_buf(), true);
        }
    }

    fn ensure_dir_loaded(&mut self, roots: &[PathBuf], include_backups: bool) {
        if self.current_dir.as_ref().is_none_or(|d| !d.is_dir()) {
            self.current_dir = roots.iter().find(|d| d.is_dir()).cloned().or_else(|| {
                self.selected_path.as_ref().and_then(|p| p.parent()).map(Path::to_path_buf)
            });
        }
        let Some(dir) = self.current_dir.clone() else {
            self.dir_subdirs.clear();
            self.dir_flps.clear();
            self.cached_dir_path = None;
            self.rows_for = None;
            return;
        };
        if self.cached_dir_path.as_ref() == Some(&dir) && self.cached_dir_backups == include_backups
        {
            return;
        }
        let (mut subdirs, mut flps) = read_directory_contents(&dir, roots, include_backups);
        sort_subdirs(&mut subdirs, self.sort_order);
        sort_entries(&mut flps, self.sort_order);
        self.dir_subdirs = subdirs;
        self.dir_flps = flps;
        self.cached_dir_path = Some(dir);
        self.cached_dir_backups = include_backups;
        self.rows_for = None;
    }

    fn update_rows(&mut self) {
        let query = self.search.trim().to_lowercase();
        if self.rows_for.as_ref() == Some(&query) {
            return;
        }
        self.rows.clear();
        if query.is_empty() {
            if let Some(par) = self.current_dir.as_ref().and_then(|d| d.parent())
                && par.is_dir()
            {
                self.rows.push(BrowserRow::ParentDir(par.to_path_buf()));
            }
            self.rows.extend(self.dir_subdirs.iter().cloned().map(BrowserRow::SubDir));
            self.rows.extend(self.dir_flps.iter().cloned().map(BrowserRow::Flp));
        } else {
            let fits = |e: &&FlpEntry| {
                e.name.to_lowercase().contains(&query)
                    || e.folder_hint.to_lowercase().contains(&query)
            };
            self.rows.extend(self.entries.iter().filter(fits).cloned().map(BrowserRow::Flp));
        }
        self.rows_for = Some(query);
    }

    /// The projects that the browser lists.
    pub fn playlist(&mut self) -> Vec<PathBuf> {
        self.update_rows();
        let listed = self.rows.iter().filter_map(|row| match row {
            BrowserRow::Flp(entry) => Some(entry.path.clone()),
            _ => None,
        });
        let listed: Vec<_> = listed.collect();
        if listed.is_empty() && self.search.trim().is_empty() {
            return self.entries.iter().map(|e| e.path.clone()).collect();
        }
        listed
    }

    /// The projects in the folder of the one that is open.
    pub fn neighbours(&self, include_backups: bool) -> Vec<PathBuf> {
        let Some(folder) = self.selected_path.as_ref().and_then(|path| path.parent()) else {
            return Vec::new();
        };
        let (_, mut flps) = read_directory_contents(folder, &[], include_backups);
        sort_entries(&mut flps, self.sort_order);
        flps.into_iter().map(|entry| entry.path).collect()
    }

    /// Whether the project that is open is one of these.
    pub fn is_one_of(&self, playlist: &[PathBuf]) -> bool {
        let open = self.selected_path.as_deref().map(flp_manager::key);
        open.is_some_and(|open| playlist.iter().any(|path| flp_manager::key(path) == open))
    }

    /// Whether the user asked for the previous or next project. See [`step`](Self::step).
    pub fn wants_step(&self) -> bool {
        self.step != 0
    }

    pub fn step(
        &mut self,
        playlist: &[PathBuf],
        manager: &flp_manager::State,
        audio: &mut player::Audio,
        settings: &Settings,
        ctx: &Context,
    ) {
        let delta = std::mem::take(&mut self.step);
        if playlist.is_empty() {
            return;
        }
        let selected = self.selected_path.as_deref().map(flp_manager::key);
        let cur_pos =
            selected.and_then(|sel| playlist.iter().position(|p| flp_manager::key(p) == sel));
        let next_pos = match cur_pos {
            Some(pos) => ((pos as isize + delta).rem_euclid(playlist.len() as isize)) as usize,
            None => 0,
        };
        let next_path = playlist[next_pos].clone();
        let (next_audio, next_prefer) = manager.audio_for(&next_path);
        // Always stop the previous project before switching tracks.
        audio.flp_player.stop();
        if audio.player.sample() == Some(PROJECT_AUDIO_ID) {
            audio.player.stop();
        }
        self.open_file_preserving(next_path, next_audio, next_prefer, None, audio, settings, ctx, true);
    }

    fn start_load_job(&mut self, path: PathBuf, settings: &Settings, ctx: &Context) {
        let cfg = &settings.flp_scanner;
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match FlpLoadJob::start(
            path,
            settings.effective_scanner_search_dirs(),
            cfg.auto_discover_fl,
            wake,
        ) {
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
            self.rows_for = None;
            self.dir_scan_rx = None;
        }
        if let Some(job) = &mut self.load_job
            && let Some(outcome) = job.poll()
        {
            self.load_job = None;
            match outcome {
                Ok(prepared) => {
                    let mode = prepared.default_mode;
                    let bounce = self
                        .external_audio
                        .as_deref()
                        .or(prepared.sibling_bounce.as_deref())
                        .map(Path::to_path_buf);
                    let audio_still_active = audio.player.sample() == Some(PROJECT_AUDIO_ID)
                        && audio.player.status() != Status::Stopped;

                    if self.preserve_active_audio && audio_still_active {
                        self.source_tab = AudioSourceTab::AudioBounce;
                        audio.flp_player.load(Arc::clone(&prepared), mode, 0, false);
                    } else if self.prefer_audio_bounce
                        && let Some(ref b) = bounce
                    {
                        self.source_tab = AudioSourceTab::AudioBounce;
                        audio.flp_player.load(Arc::clone(&prepared), mode, 0, false);
                        if self.pending_autoplay {
                            let start = self.pending_seek_secs.take().unwrap_or(0.0);
                            audio.player.play(PROJECT_AUDIO_ID, b, start);
                        }
                    } else {
                        self.source_tab = AudioSourceTab::MidiSynth;
                        if audio.player.sample() == Some(PROJECT_AUDIO_ID) {
                            audio.player.stop();
                        }
                        let start_tick = self.pending_seek_secs.take().map_or(0, |secs| {
                            let tps = prepared.project.ticks_per_second().max(1.0);
                            let total = prepared.length_ticks(mode).max(1);
                            ((secs * tps).round() as u32).min(total.saturating_sub(1))
                        });
                        audio.flp_player.load(
                            Arc::clone(&prepared),
                            mode,
                            start_tick,
                            self.pending_autoplay,
                        );
                    }
                    self.preserve_active_audio = false;
                    self.pending_seek_secs = None;
                    self.loaded = Some(prepared);
                    self.load_error = None;
                    self.sync_dirty = true;
                }
                Err(err) => {
                    audio.flp_player.stop();
                    if audio.player.sample() == Some(PROJECT_AUDIO_ID) {
                        audio.player.stop();
                    }
                    self.loaded = None;
                    self.preserve_active_audio = false;
                    self.pending_seek_secs = None;
                    self.load_error = Some(err);
                    self.sync_dirty = true;
                }
            }
        }
        // Release decoded PCM when the preview modal is closed and nothing is playing.
        if !self.preview_open
            && self.load_job.is_none()
            && self.loaded.is_some()
            && audio.flp_player.status() == Status::Stopped
            && (audio.player.sample() != Some(PROJECT_AUDIO_ID)
                || audio.player.status() == Status::Stopped)
        {
            self.loaded = None;
        }
    }

    pub fn loaded_project(&self) -> Option<&Arc<PreparedFlp>> {
        self.loaded.as_ref()
    }
}

/// Where the browser can start: global project folders, Manager folders, then Scanner folders.
fn roots(settings: &Settings) -> Vec<PathBuf> {
    settings.effective_all_project_roots()
}

fn is_backup_dir_name(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    matches!(low.as_str(), "backup" | "backups" | "autosave" | ".git") || low.starts_with('.')
}

fn read_directory_contents(
    dir: &Path,
    roots: &[PathBuf],
    include_backups: bool,
) -> (Vec<SubDirItem>, Vec<FlpEntry>) {
    let mut subdirs = Vec::new();
    let mut flps = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (subdirs, flps);
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !include_backups && is_backup_dir_name(&name) {
                continue;
            }
            let mtime = entry.metadata().ok().and_then(|m| m.modified().ok());
            let modified_secs =
                mtime.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let date_label = mtime.map(short_date_label).unwrap_or_default();
            subdirs.push(SubDirItem { path, name, date_label, modified_secs });
        } else if ft.is_file()
            && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("flp"))
        {
            flps.push(build_entry(&path, roots));
        }
    }
    (subdirs, flps)
}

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

fn sort_subdirs(dirs: &mut [SubDirItem], order: SortOrder) {
    match order {
        SortOrder::NewestFirst => dirs.sort_by(|a, b| {
            b.modified_secs
                .cmp(&a.modified_secs)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        SortOrder::OldestFirst => dirs.sort_by(|a, b| {
            a.modified_secs
                .cmp(&b.modified_secs)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        }),
        SortOrder::NameAsc => dirs.sort_by_key(|a| a.name.to_lowercase()),
        SortOrder::NameDesc => dirs.sort_by_key(|a| std::cmp::Reverse(a.name.to_lowercase())),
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

fn build_path_segments(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut segs: Vec<(String, PathBuf)> = Vec::new();
    let mut acc = PathBuf::new();
    for comp in dir.components() {
        acc.push(comp);
        let raw = comp.as_os_str().to_string_lossy();
        let label = match comp {
            std::path::Component::Prefix(_) => raw.trim_end_matches('\\').to_owned(),
            std::path::Component::RootDir => {
                if segs.is_empty() {
                    "/".to_owned()
                } else {
                    if let Some(last) = segs.last_mut() {
                        last.1 = acc.clone();
                    }
                    continue;
                }
            }
            _ => raw.into_owned(),
        };
        if !label.is_empty() {
            segs.push((label, acc.clone()));
        }
    }
    segs
}

fn toggle_active_playback(state: &mut State, audio: &mut player::Audio) {
    if state.is_audio_mode()
        && let Some(bounce) = state.effective_audio().map(Path::to_path_buf)
    {
        audio.flp_player.pause();
        let playing = audio.player.sample() == Some(PROJECT_AUDIO_ID)
            && audio.player.status() == Status::Playing;
        if playing {
            audio.player.set_paused(true);
        } else if audio.player.sample() == Some(PROJECT_AUDIO_ID)
            && audio.player.status() == Status::Paused
        {
            audio.player.set_paused(false);
        } else {
            audio.player.play(PROJECT_AUDIO_ID, &bounce, 0.0);
        }
    } else {
        state.source_tab = AudioSourceTab::MidiSynth;
        if audio.player.sample() == Some(PROJECT_AUDIO_ID) {
            audio.player.stop();
        }
        audio.flp_player.toggle_play();
    }
}

/// The file browser, in the sheet that the Manager gives it. `selected` is the project
/// that the Manager shows beside it.
pub fn browser(
    state: &mut State,
    selected: Option<&Path>,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    let roots = roots(cx.settings);
    let include_backups = cx.settings.flp_scanner.include_backups;
    if state.dir_scan_rx.is_none()
        && (state.scanned_dirs != roots || state.scanned_backups != include_backups)
    {
        state.refresh_list(cx.settings, ui.ctx());
    }
    state.ensure_dir_loaded(&roots, include_backups);

    let has_content = state.current_dir.is_some()
        || !state.entries.is_empty()
        || state.selected_path.is_some()
        || state.dir_scan_rx.is_some();

    if !has_content {
        empty_state(
            ui,
            palette,
            "No FL Studio projects",
            "Add a projects folder or open a .flp file.",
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
                    cx.actions.push(Action::ChooseProjectFolders);
                }
            },
        );
        return;
    }

    // Explorer keyboard shortcuts when preview window is closed and no text field is focused
    if !state.preview_open
        && !ui.ctx().text_edit_focused()
        && ui.ctx().memory(|m| m.top_modal_layer().is_none())
    {
        let (alt_left, alt_right, alt_up, backspace, esc) = ui.input(|i| {
            let a = i.modifiers.alt;
            (
                a && i.key_pressed(Key::ArrowLeft),
                a && i.key_pressed(Key::ArrowRight),
                a && i.key_pressed(Key::ArrowUp),
                !a && !i.modifiers.command && i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Escape),
            )
        });
        // In another text field Escape only leaves that field.
        if esc && !state.was_typing && !state.search.is_empty() {
            state.search.clear();
        } else if alt_left {
            state.navigate_back();
        } else if alt_right {
            state.navigate_forward();
        } else if alt_up || backspace {
            state.navigate_up();
        }
    }

    explorer_view(state, &roots, selected, ui, cx);
    let search_has_focus = ui.memory(|memory| memory.has_focus(Id::unique(SEARCH)));
    state.was_typing = ui.ctx().text_edit_focused() && !search_has_focus;
}

/// OpenExplorer-style directory & project browser.
fn explorer_view(
    state: &mut State,
    roots: &[PathBuf],
    selected: Option<&Path>,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;

    // ── 1. Top OpenExplorer Navigation + Breadcrumb + Search + Sort Toolbar ──
    explorer_toolbar(state, roots, ui, cx);
    ui.add_space(6.0);

    // ── 2. Build visible rows (Folder Explorer vs Recursive Search) ──
    let searching = !state.search.trim().is_empty();
    state.update_rows();
    let rows = std::mem::take(&mut state.rows);

    // ── 3. Column Header Strip ──
    let total_w = ui.available_width().max(260.0);
    let show_folder_col = searching && total_w >= 540.0;
    let show_mod_col = total_w >= 400.0;
    let col_icon = 32.0;
    let col_mod = if show_mod_col { 118.0 } else { 0.0 };
    let col_folder = if show_folder_col { (total_w * 0.28).clamp(130.0, 240.0) } else { 0.0 };
    let col_name = (total_w - col_icon - col_folder - col_mod - 12.0).max(120.0);

    let (hdr_r, _) = ui.allocate_exact_size(vec2(total_w, 24.0), Sense::hover());
    ui.painter().line_segment(
        [pos2(hdr_r.left(), hdr_r.bottom()), pos2(hdr_r.right(), hdr_r.bottom())],
        Stroke::new(1.0, palette.line.gamma_multiply(0.65)),
    );

    let name_hdr_r =
        Rect::from_min_size(pos2(hdr_r.left() + col_icon, hdr_r.top()), vec2(col_name, 24.0));
    let name_resp = ui.interact(name_hdr_r, Id::unique("flp_exp_hdr_name"), Sense::click());
    if name_resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        theme::paint_squircle_filled(ui.painter(), name_hdr_r.shrink(1.0), 5.0, palette.hover);
    }
    let name_sort_txt = match state.sort_order {
        SortOrder::NameAsc => "Name  ▲",
        SortOrder::NameDesc => "Name  ▼",
        _ => "Name",
    };
    let name_active = matches!(state.sort_order, SortOrder::NameAsc | SortOrder::NameDesc);
    ui.painter().text(
        pos2(name_hdr_r.left() + 4.0, name_hdr_r.center().y),
        Align2::LEFT_CENTER,
        name_sort_txt,
        FontId::proportional(11.5),
        if name_active { palette.text } else { palette.muted },
    );
    if name_resp.clicked() {
        let next = if state.sort_order == SortOrder::NameAsc {
            SortOrder::NameDesc
        } else {
            SortOrder::NameAsc
        };
        state.set_sort_order(next);
    }

    if show_folder_col {
        let fx = name_hdr_r.right();
        ui.painter().text(
            pos2(fx + 6.0, hdr_r.center().y),
            Align2::LEFT_CENTER,
            "Folder",
            FontId::proportional(11.5),
            palette.muted,
        );
    }

    if show_mod_col {
        let mod_hdr_r = Rect::from_min_size(
            pos2(hdr_r.right() - col_mod - 8.0, hdr_r.top()),
            vec2(col_mod, 24.0),
        );
        let mod_resp = ui.interact(mod_hdr_r, Id::unique("flp_exp_hdr_mod"), Sense::click());
        if mod_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            theme::paint_squircle_filled(ui.painter(), mod_hdr_r.shrink(1.0), 5.0, palette.hover);
        }
        let mod_txt = match state.sort_order {
            SortOrder::NewestFirst => "Modified  ▼",
            SortOrder::OldestFirst => "Modified  ▲",
            _ => "Modified",
        };
        let mod_active =
            matches!(state.sort_order, SortOrder::NewestFirst | SortOrder::OldestFirst);
        ui.painter().text(
            pos2(mod_hdr_r.right() - 4.0, mod_hdr_r.center().y),
            Align2::RIGHT_CENTER,
            mod_txt,
            FontId::proportional(11.5),
            if mod_active { palette.text } else { palette.muted },
        );
        if mod_resp.clicked() {
            let next = if state.sort_order == SortOrder::NewestFirst {
                SortOrder::OldestFirst
            } else {
                SortOrder::NewestFirst
            };
            state.set_sort_order(next);
        }
    }

    // ── 4. Virtualized File & Folder Rows ──
    if !ui.input(|i| i.pointer.primary_down()) {
        state.drag_arm = None;
    }

    let footer_h = 26.0;
    let list_h = (ui.available_height() - footer_h).max(80.0);
    let row_h = 34.0;
    let alt_fill =
        if palette.dark { Color32::from_white_alpha(6) } else { Color32::from_black_alpha(4) };
    let folder_tint = if palette.dark {
        Color32::from_rgb(0x64, 0xB5, 0xF6)
    } else {
        Color32::from_rgb(0x0A, 0x84, 0xFF)
    };

    let mut nav_dir: Option<PathBuf> = None;
    let mut open_flp: Option<PathBuf> = None;
    let mut drag_launch: Option<PathBuf> = None;
    let mut ctx_open_fl: Option<PathBuf> = None;
    let mut ctx_reveal: Option<PathBuf> = None;
    let mut ctx_export_midi: Option<(String, PathBuf)> = None;

    if rows.is_empty() {
        ui.allocate_ui(vec2(total_w, list_h), |ui| {
            empty_state(
                ui,
                palette,
                if searching { "No matching projects" } else { "Empty folder" },
                if searching {
                    "Try a different search term."
                } else {
                    "No subfolders or .flp projects here."
                },
                |ui| {
                    if searching {
                        if theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::Xmark),
                            "Clear search",
                            28.0,
                            false,
                            false,
                            palette,
                        )
                        .clicked()
                        {
                            state.search.clear();
                        }
                    } else if let Some(par) = state.current_dir.as_ref().and_then(|d| d.parent())
                        && par.is_dir()
                        && theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::ArrowUp),
                            "Parent folder",
                            28.0,
                            false,
                            false,
                            palette,
                        )
                        .clicked()
                    {
                        nav_dir = Some(par.to_path_buf());
                    }
                },
            );
        });
    } else {
        ScrollArea::vertical()
            .id_salt("flp_explorer_rows")
            .max_height(list_h)
            .auto_shrink(false)
            .show_rows(ui, row_h, rows.len(), |ui, range| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for idx in range {
                    let row = &rows[idx];
                    let row_w = ui.available_width();
                    let (outer_r, resp) = ui.allocate_exact_size(
                        vec2(row_w, row_h),
                        match row {
                            BrowserRow::Flp(_) => Sense::click_and_drag(),
                            _ => Sense::click(),
                        },
                    );
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    let pill_r = outer_r.shrink2(vec2(1.0, 1.5));

                    let is_active_flp =
                        matches!(row, BrowserRow::Flp(e) if selected == Some(e.path.as_path()));
                    if is_active_flp {
                        let sel_fill = Color32::from_rgba_unmultiplied(
                            palette.accent.r(),
                            palette.accent.g(),
                            palette.accent.b(),
                            if palette.dark { 50 } else { 26 },
                        );
                        theme::paint_squircle_filled(ui.painter(), pill_r, 7.0, sel_fill);
                    } else if resp.hovered() {
                        theme::paint_squircle_filled(ui.painter(), pill_r, 7.0, palette.hover);
                    } else if idx % 2 == 1 {
                        theme::paint_squircle_filled(ui.painter(), pill_r, 6.0, alt_fill);
                    }

                    let p = ui.painter();
                    let icon_rect = Rect::from_center_size(
                        pos2(pill_r.left() + col_icon * 0.5, pill_r.center().y),
                        Vec2::splat(15.0),
                    );
                    let name_left = pill_r.left() + col_icon + 4.0;
                    let name_right = (pill_r.left() + col_icon + col_name).min(pill_r.right() - 8.0);
                    let name_clip =
                        Rect::from_min_max(pos2(name_left, pill_r.top()), pos2(name_right, pill_r.bottom()));

                    match row {
                        BrowserRow::ParentDir(par_path) => {
                            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Parent folder"));
                            theme::draw_sf(p, SfSymbol::Folder, icon_rect, 15.0, palette.muted);
                            p.with_clip_rect(name_clip.intersect(ui.clip_rect())).text(
                                pos2(name_left, pill_r.center().y),
                                Align2::LEFT_CENTER,
                                "..",
                                FontId::proportional(13.0),
                                palette.text,
                            );
                            if show_mod_col {
                                p.text(
                                    pos2(pill_r.right() - 12.0, pill_r.center().y),
                                    Align2::RIGHT_CENTER,
                                    "Parent",
                                    FontId::proportional(11.5),
                                    palette.muted,
                                );
                            }
                            if resp.clicked() {
                                nav_dir = Some(par_path.clone());
                            }
                        }

                        BrowserRow::SubDir(sd) => {
                            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, &sd.name));
                            theme::draw_sf(p, SfSymbol::Folder, icon_rect, 15.0, folder_tint);
                            p.with_clip_rect(name_clip.intersect(ui.clip_rect())).text(
                                pos2(name_left, pill_r.center().y),
                                Align2::LEFT_CENTER,
                                &sd.name,
                                FontId::proportional(13.0),
                                palette.text,
                            );
                            if show_mod_col {
                                let ch_r = Rect::from_center_size(
                                    pos2(pill_r.right() - 10.0, pill_r.center().y),
                                    Vec2::splat(10.0),
                                );
                                theme::draw_sf(
                                    p,
                                    SfSymbol::ChevronRight,
                                    ch_r,
                                    10.0,
                                    palette.muted.gamma_multiply(0.65),
                                );
                                if !sd.date_label.is_empty() {
                                    p.text(
                                        pos2(pill_r.right() - 24.0, pill_r.center().y),
                                        Align2::RIGHT_CENTER,
                                        &sd.date_label,
                                        FontId::proportional(11.5),
                                        palette.muted,
                                    );
                                }
                            }
                            if resp.clicked() {
                                nav_dir = Some(sd.path.clone());
                            }
                        }

                        BrowserRow::Flp(entry) => {
                            resp.widget_info(|| {
                                WidgetInfo::selected(Role::Button, true, is_active_flp, &entry.name)
                            });
                            let ic_col = if is_active_flp { palette.accent } else { palette.muted };
                            theme::draw_sf(p, SfSymbol::MusicNote, icon_rect, 14.0, ic_col);
                            let name_font = if is_active_flp {
                                theme::strong(13.0)
                            } else {
                                FontId::proportional(13.0)
                            };
                            let name_col = if is_active_flp && !palette.dark {
                                palette.accent
                            } else {
                                palette.text
                            };
                            p.with_clip_rect(name_clip.intersect(ui.clip_rect())).text(
                                pos2(name_left, pill_r.center().y),
                                Align2::LEFT_CENTER,
                                &entry.name,
                                name_font,
                                name_col,
                            );

                            if show_folder_col && !entry.folder_hint.is_empty() {
                                let f_clip = Rect::from_min_max(
                                    pos2(name_right + 6.0, pill_r.top()),
                                    pos2((name_right + col_folder - 4.0).min(pill_r.right() - col_mod), pill_r.bottom()),
                                );
                                p.with_clip_rect(f_clip.intersect(ui.clip_rect())).text(
                                    pos2(f_clip.left(), pill_r.center().y),
                                    Align2::LEFT_CENTER,
                                    &entry.folder_hint,
                                    FontId::proportional(11.5),
                                    palette.muted,
                                );
                            }

                            if show_mod_col && !entry.date_label.is_empty() {
                                p.text(
                                    pos2(pill_r.right() - 12.0, pill_r.center().y),
                                    Align2::RIGHT_CENTER,
                                    &entry.date_label,
                                    FontId::proportional(11.5),
                                    palette.muted,
                                );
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
                                open_flp = Some(entry.path.clone());
                            }

                            let entry_path = entry.path.clone();
                            let entry_name = entry.name.clone();
                            resp.context_menu(|ui| {
                                if ui.button("Preview").clicked() {
                                    open_flp = Some(entry_path.clone());
                                    ui.close();
                                }
                                if ui.button("Open in FL Studio").clicked() {
                                    ctx_open_fl = Some(entry_path.clone());
                                    ui.close();
                                }
                                if ui.button("Export MIDI…").clicked() {
                                    let zip_name =
                                        format!("{} MIDI.zip", safe_component(&entry_name));
                                    ctx_export_midi = Some((zip_name, entry_path.clone()));
                                    ui.close();
                                }
                                ui.separator();
                                if ui.button("Reveal in Explorer").clicked() {
                                    ctx_reveal = Some(entry_path.clone());
                                    ui.close();
                                }
                            });
                        }
                    }
                }
            });
    }

    // ── 5. Quiet Single-Line Status Footer ──
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let status = if searching {
            let n = rows.len();
            format!("{n} {} matching", if n == 1 { "project" } else { "projects" })
        } else {
            let nf = state.dir_subdirs.len();
            let np = state.dir_flps.len();
            match (nf, np) {
                (0, p) => format!("{p} {}", if p == 1 { "project" } else { "projects" }),
                (f, 0) => format!("{f} {}", if f == 1 { "folder" } else { "folders" }),
                (f, p) => format!(
                    "{f} {}  ·  {p} {}",
                    if f == 1 { "folder" } else { "folders" },
                    if p == 1 { "project" } else { "projects" }
                ),
            }
        };
        ui.label(RichText::new(status).font(FontId::proportional(11.5)).color(palette.muted));

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let right_note = if state.dir_scan_rx.is_some() {
                "Indexing…"
            } else {
                "Click to preview · Drag .flp to FL Studio"
            };
            ui.label(
                RichText::new(right_note).font(FontId::proportional(11.5)).color(palette.muted),
            );
        });
    });
    state.rows = rows;

    if let Some(path) = drag_launch {
        cx.actions.push(Action::DragFlpFile(path));
    } else if let Some(dest) = nav_dir {
        state.navigate_to(dest, true);
    } else if let Some(flp) = open_flp {
        cx.actions.push(Action::PreviewFlp(flp));
    }
    if let Some(flp) = ctx_open_fl
        && let Err(err) = filesystem::open_default(&flp)
    {
        cx.actions.push(Action::Report(format!("Could not open .flp: {err}")));
    }
    if let Some(flp) = ctx_reveal
        && let Err(err) = filesystem::reveal(&flp)
    {
        cx.actions.push(Action::Report(format!("Could not reveal .flp: {err}")));
    }
    if let Some((name, flp_path)) = ctx_export_midi {
        cx.actions.push(Action::ExportFlpMidiZip { name, flp_path });
    }
}

/// Single-line OpenExplorer-style toolbar: Back / Forward / Up + Clickable Breadcrumbs + Search + Sort + Actions.
fn explorer_toolbar(
    state: &mut State,
    roots: &[PathBuf],
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    let mut nav_back = false;
    let mut nav_fwd = false;
    let mut nav_up = false;
    let mut nav_target: Option<PathBuf> = None;

    ui.horizontal(|ui| {
        ui.set_height(30.0);
        ui.spacing_mut().item_spacing.x = 4.0;

        // 1. Back / Forward / Up borderless SF icons (exact OpenSound/OpenExplorer style)
        let can_back = !state.dir_back.is_empty();
        let can_fwd = !state.dir_forward.is_empty();
        let can_up = state.current_dir.as_ref().and_then(|d| d.parent()).is_some_and(Path::is_dir);
        let en_col = palette.text.gamma_multiply(0.88);
        let dis_col = palette.muted.gamma_multiply(0.45);

        for (sym, tip, enabled, idx) in [
            (SfSymbol::ArrowLeft, "Back (Alt+Left)", can_back, 0u8),
            (SfSymbol::ArrowRight, "Forward (Alt+Right)", can_fwd, 1u8),
            (SfSymbol::ArrowUp, "Parent folder (Alt+Up)", can_up, 2u8),
        ] {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, tip));
            if enabled && resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                theme::paint_squircle_filled(ui.painter(), r, 6.5, palette.hover);
            }
            theme::draw_sf(ui.painter(), sym, r, 13.5, if enabled { en_col } else { dis_col });
            if enabled && resp.on_hover_text(tip).clicked() {
                match idx {
                    0 => nav_back = true,
                    1 => nav_fwd = true,
                    _ => nav_up = true,
                }
            }
        }

        // Root switcher when multiple FLP folders are configured
        if roots.len() > 1 {
            let cur_label = state
                .current_dir
                .as_ref()
                .and_then(|cur| roots.iter().find(|r| cur.starts_with(r)))
                .and_then(|r| r.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("Folders");
            ComboBox::from_id_salt("flp_explorer_roots")
                .selected_text(cur_label)
                .width(106.0)
                .show_ui(ui, |ui| {
                    let mut chosen = state.current_dir.clone().unwrap_or_default();
                    for root in roots {
                        let lbl = root
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(str::to_owned)
                            .unwrap_or_else(|| root.display().to_string());
                        if choice(ui, &mut chosen, root.clone(), &lbl) {
                            nav_target = Some(root.clone());
                        }
                    }
                });
        }

        // Reserve space for the right-side controls so breadcrumbs truncate cleanly
        let avail = ui.available_width();
        let search_w = if avail > 620.0 { 200.0 } else { 136.0 };
        let right_w = search_w + 216.0; // search + sort + 3 circular icons + generous breathing room
        let crumb_w = (avail - right_w).max(60.0);

        // 2. Seamless Clickable Breadcrumbs (OpenExplorer / OpenSound 1:1)
        let (crumb_r, _) = ui.allocate_exact_size(vec2(crumb_w, 26.0), Sense::hover());
        if let Some(ref cur_dir) = state.current_dir {
            let segs = build_path_segments(cur_dir);
            let font = FontId::proportional(12.5);
            let sep_w = 12.0;
            let widths: Vec<f32> = segs
                .iter()
                .map(|(lbl, _)| {
                    ui.painter().layout_no_wrap(lbl.clone(), font.clone(), palette.text).size().x
                        + 12.0
                })
                .collect();

            let mut start_idx = segs.len();
            let mut used = 0.0f32;
            let ellip_w = 22.0 + sep_w;
            for i in (0..segs.len()).rev() {
                let need = widths[i] + if start_idx < segs.len() { sep_w } else { 0.0 };
                let reserve = if i > 0 { ellip_w } else { 0.0 };
                if used + need + reserve <= crumb_w - 6.0 || start_idx == segs.len() {
                    used += need;
                    start_idx = i;
                } else {
                    break;
                }
            }

            let mut x = crumb_r.left() + 2.0;
            if start_idx > 0 {
                let er = Rect::from_min_size(pos2(x, crumb_r.top() + 1.0), vec2(22.0, 24.0));
                let eresp = ui.interact(er, Id::unique("flp_crumb_ellip"), Sense::click());
                if eresp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    theme::paint_squircle_filled(ui.painter(), er, 6.0, palette.hover);
                }
                ui.painter().text(
                    er.center(),
                    Align2::CENTER_CENTER,
                    "…",
                    font.clone(),
                    palette.muted,
                );
                if eresp.clicked() {
                    nav_target = Some(segs[start_idx - 1].1.clone());
                }
                x = er.right();
                let ch = Rect::from_min_size(pos2(x, crumb_r.top()), vec2(sep_w, 26.0));
                theme::draw_sf(
                    ui.painter(),
                    SfSymbol::ChevronRight,
                    ch,
                    10.0,
                    palette.muted.gamma_multiply(0.65),
                );
                x = ch.right();
            }

            for i in start_idx..segs.len() {
                let (ref lbl, ref full_p) = segs[i];
                let is_last = i + 1 == segs.len();
                let rem = (crumb_r.right() - x).max(20.0);
                let sw = widths[i].min(rem);
                let sr = Rect::from_min_size(pos2(x, crumb_r.top() + 1.0), vec2(sw, 24.0));
                let sresp = ui.interact(sr, Id::unique(("flp_crumb", i)), Sense::click());
                if sresp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    theme::paint_squircle_filled(ui.painter(), sr, 6.0, palette.hover);
                }
                let sfont = if is_last { theme::strong(12.5) } else { font.clone() };
                let scol = if is_last || sresp.hovered() { palette.text } else { palette.muted };
                ui.painter()
                    .with_clip_rect(sr.shrink2(vec2(5.0, 0.0)).intersect(ui.clip_rect()))
                    .text(
                        pos2(sr.left() + 6.0, sr.center().y),
                        Align2::LEFT_CENTER,
                        lbl,
                        sfont,
                        scol,
                    );
                if sresp.clicked() && !is_last {
                    nav_target = Some(full_p.clone());
                }
                x = sr.right();
                if !is_last && x + sep_w < crumb_r.right() {
                    let ch = Rect::from_min_size(pos2(x, crumb_r.top()), vec2(sep_w, 26.0));
                    theme::draw_sf(
                        ui.painter(),
                        SfSymbol::ChevronRight,
                        ch,
                        10.0,
                        palette.muted.gamma_multiply(0.65),
                    );
                    x = ch.right();
                }
            }
        }

        // 3. Right Controls: Search Pill + Sort + Add / Open / Refresh
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;

            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::ArrowCounterclockwise,
                "Refresh projects",
                26.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Refresh")
            .clicked()
            {
                state.refresh_list(cx.settings, ui.ctx());
            }

            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::Document,
                "Open .flp file",
                26.0,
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
                "Add projects folder",
                26.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Add projects folder…")
            .clicked()
            {
                cx.actions.push(Action::ChooseProjectFolders);
            }

            let mut order = state.sort_order;
            ComboBox::from_id_salt("flp_preview_sort")
                .selected_text(order.label())
                .width(88.0)
                .show_ui(ui, |ui| {
                    for opt in SortOrder::ALL {
                        if choice(ui, &mut order, opt, opt.label()) {
                            state.set_sort_order(opt);
                        }
                    }
                });

            theme::draw_search_pill(
                ui,
                Id::unique(SEARCH),
                &mut state.search,
                "Search projects",
                search_w,
                palette,
            );
        });
    });

    if nav_back {
        state.navigate_back();
    } else if nav_fwd {
        state.navigate_forward();
    } else if nav_up {
        state.navigate_up();
    } else if let Some(dest) = nav_target {
        state.navigate_to(dest, true);
    }
}

/// Floating macOS 26 Tahoe Liquid Glass Preview Window (opens on selecting an `.flp` file).
pub fn window(
    state: &mut State,
    manager: &mut flp_manager::State,
    ctx: &Context,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    let screen = ctx.content_rect();
    let win_w = (screen.width() - 64.0).clamp(540.0, 980.0);
    let win_h = (screen.height() - 72.0).clamp(380.0, 580.0);

    // Keyboard transport shortcuts while Preview Window is open
    if !ctx.text_edit_focused() {
        if ctx.input(|i| i.key_pressed(Key::Space)) {
            toggle_active_playback(state, cx.audio);
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
            state.step = 1;
        } else if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
            state.step = -1;
        }
    }
    // Escape only leaves a text field, which has lost the focus already.
    if state.was_typing {
        ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
    }

    let scrim =
        if palette.dark { Color32::from_black_alpha(116) } else { Color32::from_black_alpha(64) };

    let mut close_requested = false;
    let modal_resp = Modal::new(Id::unique("flp_preview_window"))
        .backdrop_color(scrim)
        .frame(Frame::NONE)
        .show(ctx, |ui| {
            let bg = ui.painter().with_clip_rect(screen);
            let slot = bg.add(Shape::Noop);
            let shown = Frame::new().inner_margin(Margin::symmetric(20, 16)).show(ui, |ui| {
                ui.set_min_size(vec2(win_w, win_h));
                ui.set_max_size(vec2(win_w, win_h));
                preview_window_contents(state, manager, ui, cx, &mut close_requested);
            });
            let rect = shown.response.rect;
            bg.set(slot, glass::overlay_shape(rect, palette, f32::from(glass::RADIUS)));
        });

    state.was_typing = ctx.text_edit_focused();
    if state.just_dragged_frames > 0 {
        state.just_dragged_frames -= 1;
        return;
    }
    if close_requested || modal_resp.should_close() {
        state.close_preview();
    }
}

fn preview_window_contents(
    state: &mut State,
    manager: &mut flp_manager::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    close_requested: &mut bool,
) {
    let palette = cx.palette;

    if let Some(job) = &state.load_job {
        let name = job.path.file_stem().and_then(|s| s.to_str()).unwrap_or("project");
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).font(theme::strong(16.5)).color(palette.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::draw_glass_icon_circle(
                    ui,
                    SfSymbol::Xmark,
                    "Close",
                    28.0,
                    false,
                    false,
                    palette,
                )
                .on_hover_text("Close (Esc)")
                .clicked()
                {
                    *close_requested = true;
                }
            });
        });
        empty_state(ui, palette, &format!("Loading “{name}”…"), "", |_| {});
        return;
    }

    if let Some(err) = &state.load_error {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Project Preview").font(theme::strong(16.5)).color(palette.text),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if theme::draw_glass_icon_circle(
                    ui,
                    SfSymbol::Xmark,
                    "Close",
                    28.0,
                    false,
                    false,
                    palette,
                )
                .clicked()
                {
                    *close_requested = true;
                }
            });
        });
        empty_state(ui, palette, "Could not open project", err, |_| {});
        return;
    }

    let Some(prepared) = state.loaded.clone() else {
        *close_requested = true;
        return;
    };

    // ── 1. TWO-ROW HEADER (Row 1: Title Pill + BPM/Key + File Actions; Row 2: Mode Strip) ──
    preview_header(state, &prepared, ui, cx, close_requested);
    ui.add_space(8.0);

    // ── 2. Seekable Arrangement / Piano-Roll Timeline (or Audio Waveform) ──
    if state.source_tab == AudioSourceTab::AudioBounce
        && let Some(bounce) = state.effective_audio()
    {
        player::waveform_path(ui, palette, cx.audio, bounce, PROJECT_AUDIO_ID, 136.0);
    } else {
        arrangement_canvas(&prepared, ui, cx);
    }
    ui.add_space(8.0);

    // ── 3. OpenSound 1:1 macOS 26 Tahoe Playbar ──
    opensound_playbar(state, &prepared, ui, cx);
    ui.add_space(8.0);

    // ── 4. Clean Channels Section (No `+ Kit`, No Clutter), or the user's notes ──
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if let Some(tab) = theme::draw_segmented_glass_tabs(
            ui,
            Id::unique("flp_preview_lower_tabs"),
            &["Channels", "Notes"],
            usize::from(state.show_notes),
            168.0,
            26.0,
            palette,
        ) {
            state.show_notes = tab == 1;
        }
        if !state.show_notes {
            ui.add_space(4.0);
            stem_macros(ui, cx);
        }
    });
    ui.add_space(4.0);
    ui.separator();
    if state.show_notes {
        flp_manager::notes_on(manager, &prepared.project.path, ui, cx);
    } else {
        channel_mixer(&prepared, ui, cx);
    }
}

/// Clean two-row preview header so the draggable title pill always has generous breathing room:
/// Row 1: Draggable Title pill + inline `BPM · Key` on the left; `Export MIDI…`, `Reveal`,
///        `Open in FL`, and `×` Close on the right.
/// Row 2: `[Song | Pattern]` (+ Pattern picker) + optional `[MIDI | Audio]` + optional `Drop`.
fn preview_header(
    state: &mut State,
    prepared: &PreparedFlp,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    close_requested: &mut bool,
) {
    let palette = cx.palette;
    let cur_mode = cx.audio.flp_player.mode();
    let is_pattern = matches!(cur_mode, PreviewMode::Pattern(_));
    let bpm = prepared.project.bpm();
    let has_midi = prepared.project.patterns.iter().any(|p| !p.notes.is_empty());
    let has_drop = prepared.drop_tick > 0 && cur_mode == PreviewMode::Song;
    let has_bounce = state.effective_audio().is_some();

    // Row 1: Title + BPM/Key + File actions
    ui.horizontal(|ui| {
        ui.set_height(30.0);
        ui.spacing_mut().item_spacing.x = 6.0;

        let mut right_est = 28.0 + 102.0 + 28.0 + 24.0; // close + Open in FL + reveal + gaps
        if has_midi {
            right_est += 116.0;
        }
        let meta_est = if prepared.inferred_key.is_some() { 118.0 } else { 66.0 };
        let max_title_w = (ui.available_width() - right_est - meta_est).clamp(140.0, 460.0);

        if !ui.input(|i| i.pointer.primary_down()) {
            state.header_drag_arm = None;
        }
        // Draggable Tahoe Liquid Glass project pill (drag directly to Discord, FL Studio, Explorer!)
        let title_str = prepared.project.name();
        let title_font = theme::strong(15.0);
        let natural_w = ui
            .painter()
            .layout_no_wrap(title_str.clone(), title_font.clone(), palette.text)
            .size()
            .x
            + 38.0;
        let pill_w = natural_w.min(max_title_w).max(110.0);
        let (pill_r, title_resp) = ui.allocate_exact_size(vec2(pill_w, 28.0), Sense::drag());
        let bg = if title_resp.hovered() || title_resp.dragged() {
            palette.hover
        } else if palette.dark {
            Color32::from_white_alpha(14)
        } else {
            Color32::from_black_alpha(10)
        };
        let rim = if palette.dark {
            Color32::from_white_alpha(26)
        } else {
            Color32::from_black_alpha(18)
        };
        theme::paint_squircle_filled(ui.painter(), pill_r, 8.0, bg);
        ui.painter().rect_stroke(
            pill_r.shrink(0.5),
            CornerRadius::same(8),
            Stroke::new(0.75, rim),
            StrokeKind::Middle,
        );
        let doc_r =
            Rect::from_center_size(pos2(pill_r.left() + 14.0, pill_r.center().y), Vec2::splat(13.0));
        theme::draw_sf(ui.painter(), SfSymbol::Document, doc_r, 12.5, palette.muted);
        let text_rect = Rect::from_min_max(
            pos2(pill_r.left() + 26.0, pill_r.top()),
            pos2(pill_r.right() - 10.0, pill_r.bottom()),
        );
        let text_ui = UiBuilder::new()
            .id_salt("flp_preview_title_label")
            .max_rect(text_rect)
            .layout(Layout::left_to_right(Align::Center));
        ui.scope_builder(text_ui, |ui| {
            ui.add(
                Label::new(RichText::new(&title_str).font(title_font).color(palette.text))
                    .selectable(false)
                    .truncate(),
            );
        });
        let title_resp = title_resp.on_hover_text("Drag to FL Studio, Explorer, or Discord");
        if title_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if title_resp.drag_started()
            && let Some(origin) = title_resp.interact_pointer_pos()
        {
            state.header_drag_arm = Some((prepared.project.path.clone(), origin));
        }
        if title_resp.dragged()
            && let Some((ref armed_path, origin)) = state.header_drag_arm
            && let Some(now_pos) = title_resp.interact_pointer_pos()
            && now_pos.distance(origin) >= DRAG_THRESHOLD_PX
        {
            let drag_path = armed_path.clone();
            state.header_drag_arm = None;
            cx.actions.push(Action::DragFlpFile(drag_path));
        }

        // Quiet inline BPM & inferred Key
        ui.add_space(2.0);
        ui.label(
            RichText::new(format!("{bpm:.0} BPM")).font(theme::strong(12.5)).color(palette.accent),
        );
        if let Some(key) = &prepared.inferred_key {
            ui.label(RichText::new("·").font(FontId::proportional(12.5)).color(palette.muted));
            ui.label(RichText::new(key).font(FontId::proportional(12.5)).color(palette.muted));
        }

        // Right-aligned file actions
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::Xmark,
                "Close",
                28.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Close (Esc — playback continues)")
            .clicked()
            {
                *close_requested = true;
            }

            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::ArrowUpRightSquare),
                "Open in FL",
                28.0,
                false,
                true,
                palette,
            )
            .on_hover_text("Open in FL Studio")
            .clicked()
                && let Err(err) = filesystem::open_default(&prepared.project.path)
            {
                cx.actions.push(Action::Report(format!("Could not open .flp: {err}")));
            }

            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::Folder,
                "Reveal",
                28.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Reveal in Explorer")
            .clicked()
                && let Err(err) = filesystem::reveal(&prepared.project.path)
            {
                cx.actions.push(Action::Report(format!("Could not reveal .flp: {err}")));
            }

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
                .on_hover_text("Export MIDI tracks as .zip")
                .clicked()
            {
                let zip_name = format!("{} MIDI.zip", safe_component(&prepared.project.name()));
                cx.actions.push(Action::ExportFlpMidiZip {
                    name: zip_name,
                    flp_path: prepared.project.path.clone(),
                });
            }
        });
    });

    ui.add_space(6.0);

    // Row 2: Playback mode strip (`[Song | Pattern]`, Pattern selector, `[MIDI | Audio]`, `Drop`)
    ui.horizontal(|ui| {
        ui.set_height(28.0);
        ui.spacing_mut().item_spacing.x = 6.0;

        if let Some(clicked) = theme::draw_segmented_glass_tabs(
            ui,
            Id::unique("flp_mode_tabs"),
            &["Song", "Pattern"],
            usize::from(is_pattern),
            122.0,
            26.0,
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
                .width(110.0)
                .show_ui(ui, |ui| {
                    for pat in &prepared.project.patterns {
                        let label = format!("{} ({})", pat.display_name(), pat.notes.len());
                        if choice(ui, &mut cur_pat, pat.id, &label) {
                            cx.audio.flp_player.set_mode(PreviewMode::Pattern(pat.id), 0);
                        }
                    }
                });
        }

        if has_bounce {
            let active = usize::from(state.source_tab == AudioSourceTab::AudioBounce);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("flp_source_tabs"),
                &["MIDI", "Audio"],
                active,
                118.0,
                26.0,
                palette,
            ) {
                let tps = prepared.project.ticks_per_second().max(1.0);
                if clicked == 0 && state.source_tab != AudioSourceTab::MidiSynth {
                    let cur_secs = if cx.audio.player.sample() == Some(PROJECT_AUDIO_ID) {
                        cx.audio.player.position()
                    } else {
                        0.0
                    };
                    let was_playing = cx.audio.player.sample() == Some(PROJECT_AUDIO_ID)
                        && cx.audio.player.status() == Status::Playing;
                    if cx.audio.player.sample() == Some(PROJECT_AUDIO_ID) {
                        cx.audio.player.stop();
                    }
                    state.source_tab = AudioSourceTab::MidiSynth;
                    let total = prepared.length_ticks(cx.audio.flp_player.mode()).max(1);
                    let target_tick = ((cur_secs * tps).round() as u32).min(total.saturating_sub(1));
                    if was_playing {
                        cx.audio.flp_player.play_from(target_tick);
                    } else {
                        cx.audio.flp_player.seek_tick(target_tick);
                    }
                    state.sync_dirty = true;
                } else if clicked == 1 && state.source_tab != AudioSourceTab::AudioBounce {
                    let cur_secs = f64::from(cx.audio.flp_player.playhead_tick()) / tps;
                    let was_playing = cx.audio.flp_player.status() == Status::Playing;
                    cx.audio.flp_player.pause();
                    state.source_tab = AudioSourceTab::AudioBounce;
                    if let Some(bounce) = state.effective_audio() {
                        cx.audio.player.play(PROJECT_AUDIO_ID, bounce, cur_secs);
                        if !was_playing {
                            cx.audio.player.set_paused(true);
                        }
                    }
                    state.sync_dirty = true;
                }
            }
        }

        if has_drop {
            let drop_bar = prepared.bar_of_tick(prepared.drop_tick);
            if theme::draw_glass_capsule_button(
                ui,
                Some(SfSymbol::PlayFill),
                "Drop",
                26.0,
                false,
                false,
                palette,
            )
            .on_hover_text(format!("Jump to drop (Bar {drop_bar})"))
            .clicked()
            {
                state.source_tab = AudioSourceTab::MidiSynth;
                if cx.audio.player.sample() == Some(PROJECT_AUDIO_ID) {
                    cx.audio.player.stop();
                }
                cx.audio.flp_player.play_from(prepared.drop_tick);
                state.sync_dirty = true;
            }
        }
    });
}

#[derive(Clone, PartialEq, Eq)]
struct ArrCanvasKey {
    prepared_ptr: usize,
    mode: PreviewMode,
    rect_bits: [u32; 4],
    dark: bool,
    ppp_bits: u32,
}

#[derive(Clone, Default)]
struct ArrCanvasCache(Option<(ArrCanvasKey, Arc<[Shape]>)>);

fn arrangement_canvas(prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let mode = cx.audio.flp_player.mode();
    let total_ticks = prepared.length_ticks(mode).max(1);
    let bar_ticks = prepared.project.bar_ticks().max(1);
    let playhead = cx.audio.flp_player.playhead_tick();

    let height = 136.0;
    let width = ui.available_width().max(160.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
    let clip_rect_outer = rect.intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(clip_rect_outer);

    let header_h = 20.0;
    let inner = Rect::from_min_max(
        pos2(rect.left() + 6.0, rect.top() + header_h),
        pos2(rect.right() - 6.0, rect.bottom() - 6.0),
    );
    let tick_to_x = |t: u32| -> f32 {
        inner.left() + (t as f32 / total_ticks as f32).clamp(0.0, 1.0) * inner.width()
    };

    let cache_id = Id::unique("flp_arrangement_canvas_cache");
    let cache_key = ArrCanvasKey {
        prepared_ptr: prepared as *const PreparedFlp as usize,
        mode,
        rect_bits: [
            rect.min.x.to_bits(),
            rect.min.y.to_bits(),
            rect.max.x.to_bits(),
            rect.max.y.to_bits(),
        ],
        dark: palette.dark,
        ppp_bits: painter.pixels_per_point().to_bits(),
    };
    let cached_shapes = ui.ctx().data(|d| {
        d.get_temp::<ArrCanvasCache>(cache_id)
            .and_then(|c| c.0)
            .filter(|(k, _)| k == &cache_key)
            .map(|(_, s)| s)
    });

    let static_shapes = if let Some(shapes) = cached_shapes {
        shapes
    } else {
        let mut shapes: Vec<Shape> = Vec::new();
        let bg_painter = egui::Painter::new(
            painter.ctx().clone(),
            painter.layer_id(),
            clip_rect_outer,
        );
        // Record static geometry into an offscreen vec by emitting onto a scratch list.
        let mut rec = |s: Shape| shapes.push(s);

        rec(Shape::rect_filled(rect, CornerRadius::same(10), palette.rail));
        rec(Shape::rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(0.85, palette.surface_border),
            StrokeKind::Inside,
        ));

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
            rec(Shape::line_segment(
                [pos2(x, inner.top()), pos2(x, inner.bottom())],
                Stroke::new(1.0, grid_col),
            ));
            if b < num_bars && b % label_step == 0 {
                let galley = bg_painter.layout_no_wrap(
                    format!("{}", b + 1),
                    FontId::proportional(10.5),
                    palette.muted,
                );
                let pos = Align2::LEFT_CENTER.anchor_size(pos2(x + 3.0, rect.top() + 10.0), galley.size()).min;
                rec(Shape::galley(pos, galley, palette.muted));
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
                    rec(Shape::rect_filled(clip_rect, CornerRadius::same(4), fill));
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
                        let mut job = egui::text::LayoutJob::single_section(
                            label,
                            egui::TextFormat {
                                font_id: FontId::proportional(10.0),
                                color: Color32::WHITE,
                                ..Default::default()
                            },
                        );
                        job.wrap = egui::text::TextWrapping {
                            max_rows: 1,
                            max_width: (clip_rect.width() - 8.0).max(1.0),
                            break_anywhere: true,
                            overflow_character: Some('…'),
                        };
                        let galley = bg_painter.layout_job(job);
                        let pos = Align2::LEFT_CENTER
                            .anchor_size(pos2(clip_rect.left() + 4.0, clip_rect.center().y), galley.size())
                            .min;
                        rec(Shape::galley(pos, galley, Color32::WHITE));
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
                let galley = bg_painter.layout_no_wrap(
                    "No MIDI notes".to_owned(),
                    FontId::proportional(12.0),
                    palette.muted,
                );
                let pos = Align2::CENTER_CENTER.anchor_size(inner.center(), galley.size()).min;
                rec(Shape::galley(pos, galley, palette.muted));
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
                    rec(Shape::rect_filled(nrect, CornerRadius::same(2), color.gamma_multiply(0.88)));
                }
            }
        }

        if mode == PreviewMode::Song && prepared.drop_tick > 0 && prepared.drop_tick < total_ticks {
            let dx = tick_to_x(prepared.drop_tick);
            rec(Shape::line_segment(
                [pos2(dx, inner.top()), pos2(dx, inner.bottom())],
                Stroke::new(1.5, palette.warning.gamma_multiply(0.8)),
            ));
        }

        let arc: Arc<[Shape]> = shapes.into();
        ui.ctx().data_mut(|d| {
            d.insert_temp(cache_id, ArrCanvasCache(Some((cache_key, Arc::clone(&arc)))));
        });
        arc
    };

    painter.extend(static_shapes.iter().cloned());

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

/// OpenSound 1:1 macOS 26 Tahoe Playbar.
fn opensound_playbar(
    state: &mut State,
    prepared: &PreparedFlp,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    let is_bounce =
        state.source_tab == AudioSourceTab::AudioBounce && state.effective_audio().is_some();
    let playing = if is_bounce {
        cx.audio.player.sample() == Some(PROJECT_AUDIO_ID)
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
            UiBuilder::new()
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

        // Play / Pause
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

        // 2. Subtle Liquid Glass Loop Pill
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
        state.step = step_delta;
    }
    if toggle_play {
        toggle_active_playback(state, cx.audio);
    }
    if stop_now {
        cx.audio.flp_player.stop();
        cx.audio.player.stop();
    }
}

/// Buttons that solo or mute a kind of channel.
fn stem_macros(ui: &mut Ui, cx: &mut PageContext<'_>) {
    for (label, m) in [
        ("All", StemMacro::All),
        ("Drums Only", StemMacro::DrumsOnly),
        ("Melody Only", StemMacro::MelodyOnly),
        ("Mute Vocals", StemMacro::MuteVocals),
    ] {
        if theme::draw_glass_capsule_button(ui, None, label, 24.0, false, false, cx.palette)
            .clicked()
        {
            cx.audio.flp_player.apply_stem_macro(m);
        }
    }
}

/// Clean channel strip list (strictly FLP viewing/auditioning — zero drumkit import buttons).
fn channel_mixer(prepared: &PreparedFlp, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let visible_channels: Vec<usize> = prepared
        .channels
        .iter()
        .enumerate()
        .filter(|(_, ch)| {
            ch.source != ChannelSourceKind::Automation
                && (ch.note_count > 0 || ch.playlist_count > 0)
        })
        .map(|(i, _)| i)
        .collect();

    if visible_channels.is_empty() {
        ui.add_space(8.0);
        ui.label(RichText::new("No active channels.").color(palette.muted));
        return;
    }

    let controls = cx.audio.flp_player.controls_snapshot();
    let alt_fill =
        if palette.dark { Color32::from_white_alpha(6) } else { Color32::from_black_alpha(4) };
    let row_height = 30.0;
    ScrollArea::vertical().id_salt("flp_preview_channels").auto_shrink(false).show_rows(
        ui,
        row_height,
        visible_channels.len(),
        |ui, range| {
            ui.spacing_mut().item_spacing.y = 3.0;
            for row_i in range {
                let idx = visible_channels[row_i];
                let ch = &prepared.channels[idx];
                let muted = controls.muted.contains(&ch.iid);
                let soloed = controls.soloed.contains(&ch.iid);
                let triggered = cx.audio.flp_player.channel_triggered_recently(ch.iid);

                let row_w = (ui.available_width() - 4.0).max(160.0);
                let (row_r, row_resp) =
                    ui.allocate_exact_size(vec2(row_w, row_height), Sense::hover());
                if row_resp.hovered() {
                    theme::paint_squircle_filled(ui.painter(), row_r, 8.0, palette.hover);
                } else if row_i % 2 == 1 {
                    theme::paint_squircle_filled(ui.painter(), row_r, 8.0, alt_fill);
                }

                let inner = UiBuilder::new().id_salt(ch.iid).max_rect(row_r.shrink2(vec2(8.0, 2.0)));
                ui.scope_builder(inner, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        // Live trigger LED
                        let (led_rect, _) = ui.allocate_exact_size(vec2(10.0, 24.0), Sense::hover());
                        let led_col = if triggered && !muted { palette.accent } else { palette.line };
                        ui.painter().circle_filled(led_rect.center(), 3.6, led_col);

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
                            let (sw, _) = ui.allocate_exact_size(vec2(4.0, 15.0), Sense::hover());
                            ui.painter()
                                .rect_filled(sw, CornerRadius::same(2), Color32::from_rgb(r, g, b));
                        }

                        // Right-aligned Tahoe Liquid Glass source/status badge FIRST so text aligns flush right
                        let detail = match (&ch.library_name, &ch.preset_name) {
                            (Some(lib), Some(pre)) if !lib.eq_ignore_ascii_case(pre) => {
                                Some(format!("{lib} · {pre}"))
                            }
                            (Some(lib), _) => Some(lib.clone()),
                            (None, Some(pre)) => Some(pre.clone()),
                            (None, None) => None,
                        };
                        let mut tip_parts: Vec<String> = [
                            (!ch.plugin_name.is_empty()).then(|| format!("Plugin: {}", ch.plugin_name)),
                            ch.library_name.as_ref().map(|l| format!("Library: {l}")),
                            ch.preset_name.as_ref().map(|p| format!("Preset: {p}")),
                        ]
                        .into_iter()
                        .flatten()
                        .collect();
                        if ch.root_pitch_offset.abs() > 0.1 {
                            tip_parts.push(format!(
                                "808 root pitch auto-tuned ({:+.0} st → C)",
                                ch.root_pitch_offset
                            ));
                        }

                        let timbre = controls
                            .timbres
                            .get(&ch.iid)
                            .copied()
                            .unwrap_or(ch.default_timbre);

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            const CHANNEL_BADGE_W: f32 = 128.0;
                            ui.spacing_mut().item_spacing.x = 6.0;
                            match &ch.source {
                                ChannelSourceKind::Sample(path)
                                | ChannelSourceKind::AudioClip(path) => {
                                    let sample_id = CHANNEL_AUDITION_BASE_ID - i64::from(ch.iid);
                                    if theme::draw_glass_capsule_button_sized(
                                        ui,
                                        Some(SfSymbol::PlayFill),
                                        ch.source.badge(),
                                        Some(CHANNEL_BADGE_W),
                                        24.0,
                                        false,
                                        false,
                                        palette,
                                    )
                                    .on_hover_text("Audition sample")
                                    .clicked()
                                    {
                                        cx.audio.flp_player.pause();
                                        cx.audio.player.play(sample_id, path, 0.0);
                                    }
                                }
                                ChannelSourceKind::Synth(_) => {
                                    let synth_resp = theme::draw_glass_capsule_button_sized(
                                        ui,
                                        Some(SfSymbol::MusicNote),
                                        &format!("Synth: {}", timbre.label()),
                                        Some(CHANNEL_BADGE_W),
                                        24.0,
                                        false,
                                        false,
                                        palette,
                                    )
                                    .on_hover_text(
                                        "Left-click: next synth · Right-click: previous synth",
                                    );
                                    if synth_resp.clicked() {
                                        cx.audio.flp_player.cycle_timbre(ch.iid);
                                    } else if synth_resp.secondary_clicked() {
                                        cx.audio.flp_player.cycle_timbre_prev(ch.iid);
                                    }
                                }
                                ChannelSourceKind::MissingSample => {
                                    let mut miss_tip = ch.raw_sample_path.clone();
                                    if let Some(ref fb) = ch.fallback_sample
                                        && let Some(fname) = fb.file_name().and_then(|s| s.to_str())
                                    {
                                        miss_tip = format!("{miss_tip}\nPlayback fallback: {fname}");
                                    }
                                    let (mr, mresp) = ui.allocate_exact_size(
                                        vec2(CHANNEL_BADGE_W, 24.0),
                                        Sense::hover(),
                                    );
                                    let m_bg = Color32::from_rgba_unmultiplied(
                                        palette.warning.r(),
                                        palette.warning.g(),
                                        palette.warning.b(),
                                        if palette.dark { 34 } else { 26 },
                                    );
                                    let m_rim = palette.warning.gamma_multiply(0.5);
                                    theme::paint_squircle_filled(ui.painter(), mr, 12.0, m_bg);
                                    ui.painter().rect_stroke(
                                        mr.shrink(0.5),
                                        CornerRadius::same(12),
                                        Stroke::new(0.75, m_rim),
                                        StrokeKind::Middle,
                                    );
                                    ui.painter().text(
                                        mr.center(),
                                        Align2::CENTER_CENTER,
                                        "Missing",
                                        theme::strong(11.0),
                                        palette.warning,
                                    );
                                    mresp.on_hover_text(miss_tip);
                                }
                                ChannelSourceKind::Automation => {}
                            }

                            // Strictly left-aligned channel name + library/preset detail
                            let name_w = ui.available_width().max(60.0);
                            ui.allocate_ui_with_layout(
                                vec2(name_w, 24.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    let name_col = if muted { palette.muted } else { palette.text };
                                    let mut label_resp = ui.add(ui_layout_text_with_detail(
                                        &ch.display_name,
                                        detail.as_deref(),
                                        name_col,
                                        palette.muted,
                                    ));
                                    if !tip_parts.is_empty() {
                                        label_resp = label_resp.on_hover_text(tip_parts.join("\n"));
                                    }
                                    if matches!(ch.source, ChannelSourceKind::Synth(_)) {
                                        let current = timbre;
                                        label_resp.context_menu(|ui| {
                                            for t in SynthTimbre::ALL {
                                                if ui
                                                    .selectable_label(current == t, t.label())
                                                    .clicked()
                                                {
                                                    cx.audio.flp_player.set_timbre(ch.iid, t);
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                },
                            );
                        });
                    });
                });
            }
        },
    );
}

fn ui_layout_text_with_detail(
    name: &str,
    detail: Option<&str>,
    name_col: Color32,
    muted_col: Color32,
) -> Label {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        name,
        0.0,
        egui::TextFormat {
            font_id: FontId::proportional(13.0),
            color: name_col,
            ..Default::default()
        },
    );
    if let Some(d) = detail {
        job.append(
            &format!("  ·  {d}"),
            0.0,
            egui::TextFormat {
                font_id: FontId::proportional(11.5),
                color: muted_col,
                ..Default::default()
            },
        );
    }
    Label::new(job).truncate()
}

fn draw_ms_pill(
    ui: &mut Ui,
    label: &str,
    active: bool,
    active_col: Color32,
    palette: theme::Palette,
) -> egui::Response {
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
        Color32::from_white_alpha(18)
    } else {
        Color32::from_black_alpha(12)
    };
    let rim = if active {
        active_col.gamma_multiply(0.9)
    } else if palette.dark {
        Color32::from_white_alpha(26)
    } else {
        Color32::from_black_alpha(18)
    };
    theme::paint_squircle_filled(ui.painter(), rect, 6.0, bg);
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        CornerRadius::same(6),
        Stroke::new(0.75, rim),
        StrokeKind::Middle,
    );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_the_manager_and_the_scanner_is_listed_once() {
        let mut settings = Settings::default();
        settings.flp_scanner.flp_dirs = ["C:/Music", "C:/Old"].map(PathBuf::from).to_vec();
        assert_eq!(roots(&settings), settings.flp_scanner.flp_dirs);
        settings.flp_manager.folders = ["C:/New", "c:/music/"].map(PathBuf::from).to_vec();
        assert_eq!(roots(&settings), ["C:/New", "c:/music/", "C:/Old"].map(PathBuf::from));
    }
}
