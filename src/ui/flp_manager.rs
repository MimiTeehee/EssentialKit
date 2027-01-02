//! The Manager page: how far along every project is, whatever DAW it was made
//! with, and the notes, to-dos, custom tags, exported audio, and deadline that
//! belong to it. A second view browses the folders, and projects can be played
//! inline with one click (real audio export or FL Studio MIDI synth).

use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap},
    io,
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, mpsc::TryRecvError},
    time::Duration,
};

use egui::{
    Align, Context, CursorIcon, FontId, Frame, Id, Key, Label, Layout, Margin, Panel, Pos2, Rect,
    Response, RichText, Role, ScrollArea, Sense, TextEdit, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext, flp_preview, glass, player,
    sf_svg::SfSymbol,
    theme::{self, Palette},
    widgets::{
        checkbox, checkbox_box, choice, combo, empty_state, page_row, primary_button,
        section_title,
    },
};
use crate::{
    config::{FlpManagerSettings, Settings},
    core::{
        audio_engine::Status,
        audio_match,
        flp_analyzer::SimpleDate,
        flp_manager::{Phase, Project, Projects, ScanEvent, ScanJob, Todo, is_in_backup_folder},
        flp_parser::is_backup_flp,
        flp_synth::{FlpLoadJob, PreparedFlp},
        importer::now,
        module::Module,
    },
    utils::{filesystem, format},
};

const ROW: f32 = 50.0;
const SCROLL_BAR: f32 = 10.0;
const DOUBLE_CLICK: f64 = 0.3;
const DRAG_THRESHOLD_PX: f32 = 6.0;
/// An example would look like a value that was found in the file.
const UNKNOWN: &str = "–";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Projects,
    Folders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Sort {
    #[default]
    Changed,
    Name,
    Phase,
    Deadline,
}

impl Sort {
    const ALL: [Self; 4] = [Self::Changed, Self::Name, Self::Phase, Self::Deadline];

    const fn label(self) -> &'static str {
        match self {
            Self::Changed => "Last modified",
            Self::Name => "Name",
            Self::Phase => "Phase",
            Self::Deadline => "Deadline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
struct Filter {
    search: String,
    daw: Option<String>,
    phases: BTreeSet<Phase>,
    tags: BTreeSet<String>,
    year: Option<i32>,
    hidden: bool,
    sort: Sort,
}

/// The rows for a filter, kept because there can be thousands of projects.
#[derive(Default)]
struct Rows {
    /// `None` when the projects have changed since.
    made_for: Option<Filter>,
    order: Vec<usize>,
    /// How many there are of each phase, if the phase doesn't matter.
    counts: [usize; Phase::ALL.len()],
    tag_counts: HashMap<String, usize>,
    daws: BTreeSet<String>,
    years: BTreeSet<i32>,
}

/// Text fields of the open project, which can hold what isn't valid yet.
#[derive(Default)]
struct Drafts {
    deadline: String,
    bpm: String,
    key: String,
    todo: String,
    new_tag: String,
}

#[derive(Default)]
pub struct State {
    projects: Projects,
    job: Option<ScanJob>,
    progress: Option<(usize, usize, String)>,
    problem: Option<String>,
    filter: Filter,
    rows: Rows,
    open: Option<usize>,
    /// Selected like `open`, but not one of the projects.
    unknown: Option<PathBuf>,
    drafts: Drafts,
    view: View,
    /// Without room for both, the selected project is shown and not the view.
    details: bool,
    details_since: f64,
    /// What the preview goes through, if it was opened over the projects.
    playlist: Option<Vec<PathBuf>>,
    show_options: bool,
    type_draft: String,
    adding_tag: bool,
    tag_draft: String,
    adding_inspector_tag: bool,
    auto_scanned: bool,
    // Inline Manager playback state (one-click ▶ on left of each row)
    playing_project: Option<PathBuf>,
    playing_audio_mode: bool,
    playing_audio_duration: Option<f64>,
    mini_muted: bool,
    row_drag_arm: Option<(PathBuf, Pos2)>,
    inline_load_job: Option<FlpLoadJob>,
    inline_loaded: Option<Arc<PreparedFlp>>,
    inline_seek_secs: Option<f64>,
    inline_autoplay: bool,
    inline_error: Option<String>,
}

impl State {
    /// Also returns what the user should know, if the notes could not be read.
    pub fn load(file: &Path) -> (Self, Option<String>) {
        let (projects, problem) = Projects::load(file);
        (Self { projects, ..Self::default() }, problem)
    }

    /// See [`Projects::store`].
    pub fn store(&mut self, right_away: bool) -> io::Result<Option<Duration>> {
        self.projects.store(right_away)
    }

    pub fn projects(&self) -> &[Project] {
        self.projects.all()
    }

    pub fn projects_revision(&self) -> u64 {
        self.projects.revision()
    }

    pub fn view(&self) -> View {
        self.view
    }

    pub fn set_view(&mut self, view: View) {
        self.view = view;
        self.details = false;
    }

    pub fn is_scanning(&self) -> bool {
        self.job.is_some()
    }

    pub fn stop(&mut self) {
        if let Some(mut job) = self.job.take() {
            job.cancel();
            job.join();
        }
    }

    /// Returns `(audio_export, prefer_audio_over_midi)` for a project path.
    pub fn audio_for(&self, path: &Path) -> (Option<PathBuf>, bool) {
        let Some(index) = self.place(path) else {
            return (None, false);
        };
        let p = &self.projects.all()[index];
        let audio = p.audio_export().map(Path::to_path_buf);
        let prefer = p.has_linked_audio() || p.phase == Phase::Finished || !is_flp(&p.path);
        (audio, prefer)
    }

    /// Links a user-imported finished audio export (WAV/MP3/FLAC) to `project_path`.
    pub fn link_audio(&mut self, project_path: &Path, audio_path: PathBuf) {
        if let Some(index) = self.place(project_path) {
            self.change(index, |p| p.linked_audio = Some(audio_path));
        }
    }

    pub fn add_folders(
        &mut self,
        folders: Vec<PathBuf>,
        settings: &mut Settings,
        ctx: &Context,
    ) {
        let before = settings.flp_manager.folders.len();
        for folder in folders {
            if folder.is_dir() && !settings.flp_manager.folders.contains(&folder) {
                settings.flp_manager.folders.push(folder);
            }
        }
        if settings.flp_manager.folders.len() > before {
            self.rescan_with_settings(settings, ctx);
        }
    }

    pub fn rescan_with_settings(&mut self, settings: &Settings, ctx: &Context) {
        self.scan_dirs(settings.effective_project_folders(), settings.flp_manager.types.clone(), ctx);
    }

    fn scan_dirs(&mut self, folders: Vec<PathBuf>, types: Vec<String>, ctx: &Context) {
        self.stop();
        self.problem = None;
        self.progress = None;
        let ctx = ctx.clone();
        let wake = move || ctx.request_repaint();
        match ScanJob::start(folders, types, self.projects.known(), wake) {
            Ok(job) => self.job = Some(job),
            Err(error) => {
                tracing::error!(%error, "project scan not started");
                self.problem = Some(format!("The scan could not be started: {error}."));
            }
        }
    }

    pub fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        let result = loop {
            match job.events.try_recv() {
                Ok(ScanEvent::Progress { done, total, current }) => {
                    self.progress = Some((done, total, current));
                }
                Ok(ScanEvent::Finished(result)) => break Ok(result),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => break Err(()),
            }
        };
        self.stop();
        match result {
            Ok(Some(scan)) => {
                if !scan.unreadable.is_empty() {
                    let folders: Vec<_> =
                        scan.unreadable.iter().map(|path| path.display().to_string()).collect();
                    let folders = folders.join(", ");
                    self.problem = Some(format!("These folders could not be opened: {folders}"));
                }
                // The places in the list change.
                let open = self.selected().map(|(_, project)| project.path);
                self.projects.merge(scan);
                self.rows.made_for = None;
                if let Some(path) = open {
                    self.open = self.place(&path);
                    self.unknown = (self.open.is_none() && path.exists()).then_some(path);
                } else if let Some(path) = self.unknown.take() {
                    self.select(path);
                }
            }
            Ok(None) => {}
            Err(()) => self.problem = Some("The scan stopped because of an error.".to_owned()),
        }
    }

    pub fn poll_playback(&mut self, audio: &mut player::Audio) {
        if let Some(job) = &mut self.inline_load_job
            && let Some(outcome) = job.poll()
        {
            self.inline_load_job = None;
            match outcome {
                Ok(prepared) => {
                    let mode = prepared.default_mode;
                    if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
                        audio.player.stop();
                    }
                    let start_tick = self.inline_seek_secs.take().map_or(0, |secs| {
                        let tps = prepared.project.ticks_per_second().max(1.0);
                        let total = prepared.length_ticks(mode).max(1);
                        ((secs * tps).round() as u32).min(total.saturating_sub(1))
                    });
                    audio.flp_player.load(Arc::clone(&prepared), mode, start_tick, self.inline_autoplay);
                    self.inline_loaded = Some(prepared);
                    self.inline_error = None;
                }
                Err(err) => {
                    audio.flp_player.stop();
                    if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
                        audio.player.stop();
                    }
                    self.inline_seek_secs = None;
                    self.inline_loaded = None;
                    self.inline_error = Some(err);
                }
            }
        }
    }

    pub fn playing_project(&self) -> Option<&Path> {
        self.playing_project.as_deref()
    }

    pub fn playing_audio_mode(&self) -> bool {
        self.playing_audio_mode
    }

    pub fn has_active_playback(&self) -> bool {
        self.playing_project.is_some()
    }

    pub fn loaded_for(&self, path: &Path) -> Option<Arc<PreparedFlp>> {
        let wanted = key(path);
        self.inline_loaded
            .as_ref()
            .filter(|p| key(&p.project.path) == wanted)
            .cloned()
    }

    pub fn is_actively_playing(&self, audio: &player::Audio) -> bool {
        self.playing_project.as_deref().is_some_and(|p| self.is_project_playing(p, audio))
    }

    pub fn sync_from_preview(
        &mut self,
        path: PathBuf,
        is_audio: bool,
        loaded: Option<Arc<PreparedFlp>>,
        audio_path: Option<&Path>,
    ) {
        self.inline_load_job = None;
        self.inline_error = None;
        self.inline_seek_secs = None;
        self.playing_project = Some(path);
        self.playing_audio_mode = is_audio;
        if let Some(p) = loaded {
            self.inline_loaded = Some(p);
        }
        if is_audio
            && let Some(ap) = audio_path
        {
            self.playing_audio_duration = crate::core::audio_file::probe(ap)
                .ok()
                .and_then(|info| info.duration_ms.map(|ms| ms as f64 / 1000.0))
                .or_else(|| {
                    self.inline_loaded.as_ref().map(|p| p.duration_seconds(p.default_mode))
                });
        } else if !is_audio {
            self.playing_audio_duration = None;
        }
    }

    pub fn active_media_meta(&self) -> Option<(PathBuf, String, String, String)> {
        let path = self.playing_project.as_ref()?;
        let proj = self.place(path).and_then(|i| self.projects().get(i));
        let title = proj
            .map(Project::name)
            .unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
        let artist = proj
            .and_then(|p| {
                let mut parts = Vec::new();
                if let Some(b) = p.bpm() {
                    parts.push(bpm_text(b));
                }
                if let Some(k) = p.key() {
                    parts.push(k.to_owned());
                }
                (!parts.is_empty()).then(|| parts.join(" · "))
            })
            .unwrap_or_else(|| "EssentialKit".to_owned());
        let mode = if self.playing_audio_mode { "Audio" } else { "MIDI" }.to_owned();
        Some((path.clone(), title, artist, mode))
    }

    pub fn set_active_playing(
        &mut self,
        play: bool,
        audio: &mut player::Audio,
        settings: &Settings,
        ctx: &Context,
    ) {
        let Some(path) = self.playing_project.clone() else { return };
        if self.playing_audio_mode {
            if play {
                audio.flp_player.pause();
                if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID)
                    && audio.player.status() == Status::Paused
                {
                    audio.player.set_paused(false);
                } else if audio.player.sample() != Some(flp_preview::PROJECT_AUDIO_ID)
                    || audio.player.status() == Status::Stopped
                {
                    if let (Some(ap), _) = self.audio_for(&path) {
                        audio.player.play(flp_preview::PROJECT_AUDIO_ID, &ap, 0.0);
                    }
                }
            } else if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
                audio.player.set_paused(true);
            }
        } else if play {
            if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
                audio.player.stop();
            }
            if audio.flp_player.prepared().is_some_and(|p| key(&p.project.path) == key(&path)) {
                audio.flp_player.play();
            } else if let Some(loaded) = self.loaded_for(&path) {
                let mode = loaded.default_mode;
                audio.flp_player.load(loaded, mode, 0, true);
            } else if is_flp(&path) {
                self.inline_seek_secs = None;
                self.inline_autoplay = true;
                let wake_ctx = ctx.clone();
                let wake = move || wake_ctx.request_repaint();
                if let Ok(job) = FlpLoadJob::start(
                    path,
                    settings.effective_scanner_search_dirs(),
                    settings.flp_scanner.auto_discover_fl,
                    wake,
                ) {
                    self.inline_load_job = Some(job);
                }
            }
        } else {
            audio.flp_player.pause();
        }
    }

    pub fn toggle_active_playback(
        &mut self,
        audio: &mut player::Audio,
        settings: &Settings,
        ctx: &Context,
    ) {
        let playing = self.is_actively_playing(audio);
        self.set_active_playing(!playing, audio, settings, ctx);
    }

    pub fn stop_active_playback(&mut self, audio: &mut player::Audio) {
        self.stop_inline_playback(audio);
    }

    pub fn step_active_playback(
        &mut self,
        delta: isize,
        audio: &mut player::Audio,
        settings: &Settings,
        ctx: &Context,
    ) {
        let list = self.playable();
        if list.is_empty() {
            return;
        }
        let cur_idx = self
            .playing_project
            .as_deref()
            .map(key)
            .and_then(|k| list.iter().position(|p| key(p) == k));
        let next_idx = match cur_idx {
            Some(pos) => ((pos as isize + delta).rem_euclid(list.len() as isize)) as usize,
            None => 0,
        };
        let next_path = list[next_idx].clone();
        if let Some(index) = self.place(&next_path) {
            let (audio_path, prefer_audio) = self.audio_for(&next_path);
            self.start_play_path(index, next_path, audio_path, prefer_audio, audio, settings, ctx, 0.0, true);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn start_play_path(
        &mut self,
        index: usize,
        path: PathBuf,
        audio_path: Option<PathBuf>,
        want_audio: bool,
        audio: &mut player::Audio,
        settings: &Settings,
        ctx: &Context,
        start_secs: f64,
        autoplay: bool,
    ) {
        let same_project = self.playing_project.as_deref().is_some_and(|p| key(p) == key(&path));
        if !same_project {
            self.inline_load_job = None;
            self.inline_seek_secs = None;
            self.inline_error = None;
            audio.flp_player.stop();
            if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
                audio.player.stop();
            }
        }
        let _ = index;
        if want_audio
            && let Some(ref ap) = audio_path
        {
            self.inline_load_job = None;
            self.inline_error = None;
            audio.flp_player.pause();
            audio.player.play(flp_preview::PROJECT_AUDIO_ID, ap, start_secs);
            if !autoplay {
                audio.player.set_paused(true);
            }
            self.playing_project = Some(path);
            self.playing_audio_mode = true;
            self.playing_audio_duration = crate::core::audio_file::probe(ap)
                .ok()
                .and_then(|info| info.duration_ms.map(|ms| ms as f64 / 1000.0))
                .or_else(|| {
                    self.inline_loaded.as_ref().map(|p| p.duration_seconds(p.default_mode))
                });
        } else if is_flp(&path) {
            if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
                audio.player.stop();
            }
            self.inline_error = None;
            self.playing_project = Some(path.clone());
            self.playing_audio_mode = false;
            self.playing_audio_duration = None;
            if let Some(ref loaded) = self.inline_loaded
                && key(&loaded.project.path) == key(&path)
            {
                let mode = loaded.default_mode;
                let tps = loaded.project.ticks_per_second().max(1.0);
                let total = loaded.length_ticks(mode).max(1);
                let target_tick = ((start_secs * tps).round() as u32).min(total.saturating_sub(1));
                if audio.flp_player.prepared().is_some_and(|p| key(&p.project.path) == key(&path)) {
                    if autoplay {
                        audio.flp_player.play_from(target_tick);
                    } else {
                        audio.flp_player.seek_tick(target_tick);
                        audio.flp_player.pause();
                    }
                } else {
                    audio.flp_player.load(Arc::clone(loaded), mode, target_tick, autoplay);
                }
            } else {
                self.inline_seek_secs = (start_secs > 0.0).then_some(start_secs);
                self.inline_autoplay = autoplay;
                let wake_ctx = ctx.clone();
                let wake = move || wake_ctx.request_repaint();
                match FlpLoadJob::start(
                    path,
                    settings.effective_scanner_search_dirs(),
                    settings.flp_scanner.auto_discover_fl,
                    wake,
                ) {
                    Ok(job) => self.inline_load_job = Some(job),
                    Err(err) => self.inline_error = Some(format!("Could not play project: {err}")),
                }
            }
        }
    }

    fn change(&mut self, index: usize, change: impl FnOnce(&mut Project)) {
        self.projects.change(index, change);
        self.rows.made_for = None;
    }

    fn place(&self, path: &Path) -> Option<usize> {
        self.projects.index_of(path)
    }

    fn selected(&self) -> Option<(usize, Project)> {
        self.open.and_then(|index| Some((index, self.projects().get(index)?.clone())))
    }

    /// Selects the project of a file, whether it is known here or not.
    fn select(&mut self, path: PathBuf) {
        if let Some(index) = self.place(&path) {
            self.open(index);
        } else {
            self.keep_todo();
            self.open = None;
            self.unknown = Some(path);
        }
    }

    /// The projects in the list that can be played.
    fn playable(&mut self) -> Vec<PathBuf> {
        self.update_rows();
        let listed = self.rows.order.iter().map(|&index| &self.projects.all()[index]);
        let there = listed.filter(|project| is_flp(&project.path) && !project.missing);
        there.map(|project| project.path.clone()).collect()
    }

    /// Adds a to-do that was typed but not added yet, before another project is shown.
    fn keep_todo(&mut self) {
        let text = std::mem::take(&mut self.drafts.todo).trim().to_owned();
        if let Some(index) = self.open
            && !text.is_empty()
        {
            self.change(index, |project| project.todos.push(Todo { text, done: false }));
        }
    }

    fn open(&mut self, index: usize) {
        self.unknown = None;
        if self.open == Some(index) {
            return;
        }
        self.keep_todo();
        if let Some(project) = self.projects().get(index) {
            self.drafts = Drafts {
                deadline: project.deadline.clone().unwrap_or_default(),
                bpm: project.own_bpm.map(|bpm| bpm.to_string()).unwrap_or_default(),
                key: project.own_key.clone().unwrap_or_default(),
                todo: String::new(),
                new_tag: String::new(),
            };
            self.open = Some(index);
        }
    }

    fn only_fl_studio(&self) -> bool {
        self.rows.daws.len() <= 1 && self.rows.daws.iter().all(|d| d == "FL Studio")
    }

    fn update_rows(&mut self) {
        if self.rows.made_for.as_ref() == Some(&self.filter) {
            return;
        }
        let (filter, projects) = (&self.filter, self.projects.all());
        let search = filter.search.trim().to_lowercase();
        let mut counts = [0; Phase::ALL.len()];
        let mut tag_counts: HashMap<String, usize> = HashMap::new();
        let mut order = Vec::new();
        let mut years = BTreeSet::new();
        for (index, project) in projects.iter().enumerate() {
            let year = SimpleDate::from_days_since_epoch(project.modified.div_euclid(86_400)).year;
            if (1990..=2100).contains(&year) {
                years.insert(year);
            }
            let fits = (filter.hidden || !project.hidden)
                && filter.daw.as_ref().is_none_or(|daw| *daw == project.daw)
                && filter.year.is_none_or(|y| y == year)
                && (search.is_empty() || project.name().to_lowercase().contains(&search));
            if fits {
                counts[project.phase as usize] += 1;
                for t in &project.tags {
                    *tag_counts.entry(t.to_ascii_lowercase()).or_insert(0) += 1;
                }
                let phase_ok = filter.phases.is_empty() || filter.phases.contains(&project.phase);
                let tag_ok = filter.tags.is_empty()
                    || project.tags.iter().any(|t| filter.tags.contains(&t.to_ascii_lowercase()));
                if phase_ok && tag_ok {
                    order.push(index);
                }
            }
        }
        // Whatever it goes by, the newest comes first among equals.
        order.sort_by_key(|&index| Reverse(projects[index].modified));
        match filter.sort {
            Sort::Changed => {}
            Sort::Name => order.sort_by_cached_key(|&index| projects[index].name().to_lowercase()),
            Sort::Phase => order.sort_by_key(|&index| projects[index].phase),
            Sort::Deadline => order.sort_by_cached_key(|&index| {
                let deadline = projects[index].deadline.clone();
                (deadline.is_none(), deadline)
            }),
        }
        let daws = projects.iter().map(|project| project.daw.clone()).collect();
        self.rows = Rows { made_for: Some(filter.clone()), order, counts, tag_counts, daws, years };
    }

    fn is_project_playing(&self, path: &Path, audio: &player::Audio) -> bool {
        let Some(ref cur) = self.playing_project else { return false };
        if key(cur) != key(path) {
            return false;
        }
        if self.playing_audio_mode {
            audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID)
                && audio.player.status() == Status::Playing
        } else {
            self.inline_load_job.is_some() || audio.flp_player.status() == Status::Playing
        }
    }

    fn stop_inline_playback(&mut self, audio: &mut player::Audio) {
        self.inline_load_job = None;
        self.inline_loaded = None;
        self.inline_seek_secs = None;
        self.inline_error = None;
        self.playing_project = None;
        audio.flp_player.stop();
        if audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
            audio.player.stop();
        }
    }
}

/// For comparing paths like Windows does, which ignores capitals.
pub(super) fn key(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

fn is_flp(path: &Path) -> bool {
    path.extension().is_some_and(|ending| ending.eq_ignore_ascii_case("flp"))
}

/// Dates are written so that they sort like text.
fn is_overdue(project: &Project, today: &str) -> bool {
    project.phase != Phase::Finished
        && project.deadline.as_deref().is_some_and(|deadline| deadline < today)
}

// shortcut: the day changes at midnight UTC, use the local time once the app knows it.
fn today() -> String {
    SimpleDate::today_utc().to_string()
}

/// What a text field holds: nothing, or a value. `None` if it can't be understood.
fn typed<T>(text: &str, read: impl FnOnce(&str) -> Option<T>) -> Option<Option<T>> {
    let text = text.trim();
    if text.is_empty() { Some(None) } else { read(text).map(Some) }
}

/// Only whole dates, so that none is stored halfway through typing it.
fn read_date(text: &str) -> Option<String> {
    let date = SimpleDate::parse(text).ok()?.to_string();
    (date == text).then_some(date)
}

fn read_bpm(text: &str) -> Option<f64> {
    let bpm = text.replace(',', ".").parse().ok()?;
    (1.0..=999.0).contains(&bpm).then_some(bpm)
}

/// Turns "c#m" or "Bb Maj" into "C# minor" and "Bb major".
fn read_key(text: &str) -> Option<String> {
    let note = text.chars().next()?.to_ascii_uppercase();
    if !('A'..='G').contains(&note) {
        return None;
    }
    let rest = &text[1..];
    let (sign, mode) = if let Some(mode) = rest.strip_prefix(['#', '♯']) {
        ("#", mode)
    } else if let Some(mode) = rest.strip_prefix(['b', '♭']) {
        ("b", mode)
    } else {
        ("", rest)
    };
    let mode = match mode.trim() {
        "" | "M" => "major",
        "m" => "minor",
        mode => match mode.to_lowercase().as_str() {
            "maj" | "major" => "major",
            "min" | "minor" => "minor",
            _ => return None,
        },
    };
    Some(format!("{note}{sign} {mode}"))
}

fn bpm_text(bpm: f64) -> String {
    format!("{} BPM", (bpm * 100.0).round() / 100.0)
}

fn add_custom_tag(settings: &mut FlpManagerSettings, raw: &str) -> Option<String> {
    let tag = raw.trim();
    if tag.is_empty() {
        return None;
    }
    if let Some(existing) = settings.custom_tags.iter().find(|t| t.eq_ignore_ascii_case(tag)) {
        let name = existing.clone();
        settings.hidden_tags.retain(|h| !h.eq_ignore_ascii_case(&name));
        return Some(name);
    }
    let name = tag.to_owned();
    settings.custom_tags.push(name.clone());
    settings.hidden_tags.retain(|h| !h.eq_ignore_ascii_case(&name));
    Some(name)
}

#[allow(clippy::too_many_arguments)]
fn start_inline_play(
    state: &mut State,
    index: usize,
    cx: &mut PageContext<'_>,
    ctx: &Context,
    force_mode: Option<bool>, // Some(true) = force audio, Some(false) = force MIDI, None = smart
    start_secs: f64,
    autoplay: bool,
) {
    let Some(mut project) = state.projects().get(index).cloned() else { return };
    if !is_there(state, cx, index, &project.path) {
        return;
    }
    project.refresh_audio_cache();
    let prev_linked = state.projects().get(index).is_some_and(|p| p.linked_audio_exists);
    let prev_any = state.projects().get(index).is_some_and(|p| p.audio_export_exists);
    if project.linked_audio_exists != prev_linked || project.audio_export_exists != prev_any {
        state.change(index, |p| p.refresh_audio_cache());
    }
    let audio_path = project.audio_export().map(Path::to_path_buf);
    let can_audio = audio_path.is_some();
    let can_midi = is_flp(&project.path);

    let want_audio = match force_mode {
        Some(true) => can_audio,
        Some(false) => false,
        None => {
            can_audio
                && (project.has_linked_audio() || project.phase == Phase::Finished || !can_midi)
        }
    };

    state.start_play_path(
        index,
        project.path,
        audio_path,
        want_audio,
        cx.audio,
        cx.settings,
        ctx,
        start_secs,
        autoplay,
    );
}

pub fn show(
    state: &mut State,
    preview: &mut flp_preview::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    state.poll_playback(cx.audio);
    if !state.auto_scanned
        && state.projects().is_empty()
        && !state.is_scanning()
        && !cx.settings.effective_project_folders().is_empty()
    {
        state.auto_scanned = true;
        state.rescan_with_settings(cx.settings, ui.ctx());
    }
    if let Some(path) = preview.take_opened() {
        state.select(path);
    }
    if preview.is_preview_open() {
        ui.disable();
    }
    head_row(state, ui, cx.palette);
    page(state, preview, ui, cx);

    if !preview.is_preview_open() {
        state.playlist = None;
        return;
    }
    if state.view == View::Projects && state.playlist.is_none() {
        let listed = state.playable();
        let backups = cx.settings.flp_scanner.include_backups;
        let is_listed = preview.is_one_of(&listed);
        state.playlist = Some(if is_listed { listed } else { preview.neighbours(backups) });
    }
    flp_preview::window(preview, state, ui.ctx(), cx);
    if preview.wants_step() {
        let playlist = state.playlist.clone().unwrap_or_else(|| preview.playlist());
        preview.step(&playlist, state, cx.audio, cx.settings, ui.ctx());
    }
}

/// The title of the page, with the choice between its views.
fn head_row(state: &mut State, ui: &mut Ui, palette: Palette) {
    page_row(ui, |ui| {
        ui.heading(Module::FlpManager.title());
        ui.add_space(8.0);
        let (id, names) = (Id::unique("flp_manager_views"), ["Projects", "Folders"]);
        let active = usize::from(state.view == View::Folders);
        let clicked =
            theme::draw_segmented_glass_tabs(ui, id, &names, active, 168.0, 30.0, palette);
        if let Some(tab) = clicked {
            state.set_view(if tab == 1 { View::Folders } else { View::Projects });
        }
        ui.add_space(8.0);
        let summary = RichText::new(Module::FlpManager.summary()).color(palette.muted);
        ui.add(Label::new(summary).truncate());
    });
}

fn page(
    state: &mut State,
    preview: &mut flp_preview::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    Panel::top("flp_manager_controls")
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().outer_margin(Margin { bottom: glass::GAP, ..Margin::ZERO }))
        .show(ui, |ui| {
            glass::show(ui, palette, glass::SHEET, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 8.0;
                controls(state, ui, cx);
            });
        });

    if state.view == View::Projects && state.projects().is_empty() {
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| nothing_here(state, ui, cx));
        return;
    }
    let is_selected = state.open.is_some() || state.unknown.is_some();
    let narrow = ui.available_width() <= 760.0;
    if !narrow {
        // The scroll bar is in the margin.
        let margin = Margin { left: 10, right: 4, ..glass::SHEET };
        let frame = Frame::new()
            .outer_margin(Margin { left: glass::GAP, ..Margin::ZERO })
            .inner_margin(margin);
        Panel::right("flp_manager_inspector")
            .default_size(320.0)
            .size_range(260.0..=440.0)
            .show_separator_line(false)
            .frame(frame)
            .show(ui, |ui| {
                glass::behind(ui, palette, margin);
                inspector(state, ui, cx);
            });
    } else if state.details && is_selected {
        // There is no room for both, so the project takes the place of the list.
        glass::main_sheet(ui, palette, Margin::ZERO, |ui| {
            let back = match state.view {
                View::Projects => "All projects",
                View::Folders => "Back to the folders",
            };
            if capsule(ui, palette, Some(SfSymbol::ArrowLeft), back, false).clicked() {
                state.details = false;
            }
            ui.add_space(6.0);
            inspector(state, ui, cx);
            second_click(state, ui, cx);
        });
        return;
    }
    glass::main_sheet(ui, palette, Margin::ZERO, |ui| match state.view {
        View::Projects => list(state, ui, cx),
        View::Folders => {
            if narrow && is_selected {
                let symbol = Some(SfSymbol::CheckmarkCircle);
                if capsule(ui, palette, symbol, "Notes on the selected project", false).clicked() {
                    state.details = true;
                }
                ui.add_space(6.0);
            }
            let open = state.open.and_then(|index| state.projects().get(index));
            let selected = open.map(|project| project.path.as_path()).or(state.unknown.as_deref());
            flp_preview::browser(preview, selected, ui, cx);
        }
    });
}

/// Persistent Tahoe Liquid Glass project playbar shown across every page while a project
/// is active and the full Preview modal is closed.
pub fn show_global_playbar(
    state: &mut State,
    preview_open: bool,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    if preview_open || state.playing_project.is_none() {
        return;
    }
    let palette = cx.palette;
    Panel::bottom("global_project_playbar")
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().outer_margin(Margin { left: 12, right: 14, bottom: 8, top: 0 }))
        .show(ui, |ui| {
            glass::show(ui, palette, Margin::symmetric(14, 8), |ui| {
                mini_playbar(state, ui, cx);
            });
        });
}

fn fmt_mmss(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn mini_playbar(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let Some(cur_path) = state.playing_project.clone() else { return };
    let idx = state.place(&cur_path);
    let proj_opt = idx.and_then(|i| state.projects().get(i)).cloned();
    let name = cur_path.file_stem().and_then(|s| s.to_str()).unwrap_or("Project").to_owned();
    let has_audio = proj_opt.as_ref().and_then(Project::audio_export).is_some();
    let can_midi = is_flp(&cur_path);
    let is_playing = state.is_project_playing(&cur_path, cx.audio);
    let loading = state.inline_load_job.is_some();

    let (cur_secs, tot_secs) = if state.playing_audio_mode {
        let cur = if cx.audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
            cx.audio.player.position()
        } else {
            0.0
        };
        let tot = state.playing_audio_duration.unwrap_or(0.0).max(cur);
        (cur, tot)
    } else if let Some(ref loaded) = state.inline_loaded
        && key(&loaded.project.path) == key(&cur_path)
    {
        let mode = cx.audio.flp_player.mode();
        let tps = loaded.project.ticks_per_second().max(1.0);
        let cur = f64::from(cx.audio.flp_player.playhead_tick()) / tps;
        let tot = loaded.duration_seconds(mode);
        (cur, tot)
    } else {
        (0.0, proj_opt.as_ref().and_then(|p| p.midi_duration_secs).unwrap_or(0.0))
    };

    let mut toggle_play = false;
    let mut stop_now = false;
    let mut switch_to_audio: Option<bool> = None;
    let mut open_full = false;
    let mut seek_frac: Option<f64> = None;

    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let sym = if is_playing { SfSymbol::PauseFill } else { SfSymbol::PlayFill };
            if theme::draw_glass_icon_circle(ui, sym, "Toggle playback", 28.0, true, true, palette)
                .on_hover_text("Play / Pause (Space)")
                .clicked()
            {
                toggle_play = true;
            }
            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::Xmark,
                "Stop playback",
                24.0,
                false,
                false,
                palette,
            )
            .on_hover_text("Stop (Shift+Space)")
            .clicked()
            {
                stop_now = true;
            }

            let compact_bar = ui.available_width() < 560.0;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let mut vol = cx.audio.volume();
                let show_pct = !compact_bar;
                let vol_w = if show_pct { 132.0 } else { 96.0 };
                let vr = theme::draw_tahoe_volume_pill(
                    ui,
                    Id::unique("flp_mgr_mini_vol"),
                    &mut vol,
                    &mut state.mini_muted,
                    vol_w,
                    show_pct,
                    palette,
                );
                if vr.volume_changed || vr.mute_toggled {
                    let eff = if state.mini_muted { 0 } else { vol };
                    cx.audio.set_volume(eff);
                    if !state.mini_muted {
                        cx.settings.audio.volume = vol;
                    }
                }
                if can_midi {
                    let clicked = if compact_bar {
                        theme::draw_glass_icon_circle(
                            ui,
                            SfSymbol::ArrowUpRightSquare,
                            "Open Preview",
                            26.0,
                            false,
                            false,
                            palette,
                        )
                        .on_hover_text("Open Preview")
                        .clicked()
                    } else {
                        capsule(ui, palette, Some(SfSymbol::ArrowUpRightSquare), "Preview", false)
                            .on_hover_text("Open Preview")
                            .clicked()
                    };
                    if clicked {
                        open_full = true;
                    }
                }
                if can_midi && has_audio {
                    let active = usize::from(state.playing_audio_mode);
                    if let Some(tab) = theme::draw_segmented_glass_tabs(
                        ui,
                        Id::unique("flp_mgr_mini_src"),
                        &["MIDI", "Audio"],
                        active,
                        108.0,
                        26.0,
                        palette,
                    ) {
                        switch_to_audio = Some(tab == 1);
                    }
                }

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add(
                        Label::new(RichText::new(&name).font(theme::strong(13.0)).color(palette.text))
                            .truncate(),
                    );
                    let time_txt = if loading {
                        "Loading…".to_owned()
                    } else if tot_secs > 0.0 {
                        format!("{} / {}", fmt_mmss(cur_secs), fmt_mmss(tot_secs))
                    } else if state.playing_audio_mode {
                        "Audio".to_owned()
                    } else {
                        "MIDI".to_owned()
                    };
                    ui.label(RichText::new(time_txt).small().color(palette.muted));
                    if let Some(err) = &state.inline_error {
                        ui.label(RichText::new(err).small().color(palette.error));
                    }
                });
            });
        });

        // Full-width interactive Tahoe capsule scrubber
        let bar_w = ui.available_width().max(80.0);
        let (bar_r, bar_resp) = ui.allocate_exact_size(vec2(bar_w, 10.0), Sense::click_and_drag());
        let frac = if tot_secs > 0.0 { (cur_secs / tot_secs).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let track_r = Rect::from_center_size(bar_r.center(), vec2(bar_r.width(), 6.0));
        theme::paint_squircle_filled(ui.painter(), track_r, 3.0, palette.rail);
        if frac > 0.0 {
            let mut fill_r = track_r;
            fill_r.set_width((track_r.width() * frac).max(6.0));
            theme::paint_squircle_filled(ui.painter(), fill_r, 3.0, palette.accent);
        }
        if bar_resp.hovered() || bar_resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            let kx = track_r.left() + track_r.width() * frac;
            ui.painter().circle_filled(pos2(kx, track_r.center().y), 5.0, palette.accent);
        }
        if (bar_resp.clicked() || bar_resp.dragged())
            && tot_secs > 0.0
            && let Some(pos) = bar_resp.interact_pointer_pos()
        {
            seek_frac = Some(f64::from(((pos.x - track_r.left()) / track_r.width().max(1.0)).clamp(0.0, 1.0)));
        }
    });

    if let Some(frac) = seek_frac {
        if state.playing_audio_mode {
            if cx.audio.player.sample() == Some(flp_preview::PROJECT_AUDIO_ID) {
                cx.audio.player.seek(tot_secs * frac);
            }
        } else {
            let total_ticks = cx.audio.flp_player.total_ticks();
            let target = (f64::from(total_ticks) * frac) as u32;
            cx.audio.flp_player.seek_tick(target);
        }
    }

    if stop_now {
        state.stop_inline_playback(cx.audio);
    } else if open_full {
        cx.actions.push(Action::PreviewFlp(cur_path));
    } else if let Some(audio_mode) = switch_to_audio
        && audio_mode != state.playing_audio_mode
        && let Some(i) = idx
    {
        start_inline_play(state, i, cx, ui.ctx(), Some(audio_mode), cur_secs, is_playing);
    } else if toggle_play {
        state.set_active_playing(!is_playing, cx.audio, cx.settings, ui.ctx());
    }
}

/// Opens the preview of an FL Studio project without interrupting ongoing playback.
fn play(state: &mut State, cx: &mut PageContext<'_>, index: usize, path: &Path) {
    if is_flp(path) && is_there(state, cx, index, path) {
        cx.actions.push(Action::PreviewFlp(path.to_path_buf()));
    }
}

/// The first click of a double click on a row has put the project in place of the list.
/// The second one still plays it, and must not press what is there now.
fn second_click(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    if ui.input(|input| input.time) - state.details_since > DOUBLE_CLICK {
        return;
    }
    let id = Id::unique("flp_manager_second_click");
    let cover = ui.interact(ui.max_rect(), id, Sense::click());
    ui.ctx().request_repaint_after(Duration::from_secs_f64(DOUBLE_CLICK));
    if cover.double_clicked()
        && let Some((index, project)) = state.selected()
    {
        play(state, cx, index, &project.path);
        state.details = !is_flp(&project.path);
    }
}

fn capsule(
    ui: &mut Ui,
    palette: Palette,
    symbol: Option<SfSymbol>,
    text: &str,
    active: bool,
) -> Response {
    theme::draw_glass_capsule_button(ui, symbol, text, 28.0, active, false, palette)
}

/// Things that can be taken out of a list. Returns the one that was clicked.
fn removable(ui: &mut Ui, palette: Palette, items: &[(String, String)]) -> Option<usize> {
    let mut remove = None;
    for (index, (text, hover)) in items.iter().enumerate() {
        let symbol = Some(SfSymbol::Xmark);
        let button =
            theme::draw_glass_capsule_button(ui, symbol, text, 24.0, false, false, palette);
        if button.on_hover_text(format!("{hover} (click to remove)")).clicked() {
            remove = Some(index);
        }
    }
    remove
}

fn controls(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let effective_folders = cx.settings.effective_project_folders();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if capsule(ui, palette, Some(SfSymbol::Plus), "Add project folders…", false).clicked() {
            cx.actions.push(Action::ChooseProjectFolders);
        }
        let from_scanner = &cx.settings.flp_scanner.flp_dirs;
        if effective_folders.is_empty()
            && !from_scanner.is_empty()
            && capsule(ui, palette, Some(SfSymbol::Folder), "Use my Scanner folders", false)
                .clicked()
        {
            let folders = from_scanner.clone();
            state.add_folders(folders, cx.settings, ui.ctx());
        }
        let ready = !state.is_scanning() && !cx.settings.effective_project_folders().is_empty();
        let scan = ui.add_enabled_ui(ready, |ui| primary_button(ui, palette, "Scan projects"));
        if scan.inner.clicked() {
            state.rescan_with_settings(cx.settings, ui.ctx());
        }
        let symbol = Some(SfSymbol::SliderHorizontal3);
        if capsule(ui, palette, symbol, "Options", state.show_options).clicked() {
            state.show_options = !state.show_options;
        }
        let note = "Your project files are only read.";
        ui.label(RichText::new(note).small().color(palette.muted));
    });

    let mut changed = false;
    if !cx.settings.global_project_folders.is_empty()
        || !cx.settings.flp_manager.folders.is_empty()
    {
        let mut remove_global = None;
        let mut remove_local = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Folders").small().color(palette.muted));
            for (idx, folder) in cx.settings.global_project_folders.iter().enumerate() {
                let path = folder.display().to_string();
                let name = folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                if theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Globe),
                    &name,
                    24.0,
                    false,
                    false,
                    palette,
                )
                .on_hover_text(format!("Global folder: {path} (click to remove)"))
                .clicked()
                {
                    remove_global = Some(idx);
                }
            }
            for (idx, folder) in cx.settings.flp_manager.folders.iter().enumerate() {
                if cx.settings.global_project_folders.iter().any(|g| g == folder) {
                    continue;
                }
                let path = folder.display().to_string();
                let name = folder
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.clone());
                if theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Xmark),
                    &name,
                    24.0,
                    false,
                    false,
                    palette,
                )
                .on_hover_text(format!("{path} (click to remove)"))
                .clicked()
                {
                    remove_local = Some(idx);
                }
            }
        });
        if let Some(idx) = remove_global {
            cx.settings.global_project_folders.remove(idx);
            changed = true;
        }
        if let Some(idx) = remove_local {
            cx.settings.flp_manager.folders.remove(idx);
            changed = true;
        }
    }
    if state.show_options {
        ui.separator();
        changed |= options(state, ui, palette, &mut cx.settings.flp_manager);
    }
    if changed {
        state.rescan_with_settings(cx.settings, ui.ctx());
    }
    if !state.projects.is_stored() {
        let text = "Notes and changes made here are not saved. Close other windows of the app, and start it again.";
        ui.label(RichText::new(text).color(palette.error));
    }
    if let Some(problem) = &state.problem {
        ui.label(RichText::new(problem).color(palette.error));
    }
    if let Some(job) = &state.job {
        ui.horizontal(|ui| {
            let (along, text) = match &state.progress {
                Some((done, total, current)) => (
                    *done as f32 / (*total).max(1) as f32,
                    format!("Reading {done} / {total}: {current}"),
                ),
                None => (0.0, "Looking for projects…".to_owned()),
            };
            let width = (ui.available_width() - 90.0).max(120.0);
            theme::progress_bar(ui, palette, along, &text, width);
            if ui.button("Cancel").clicked() {
                job.cancel();
            }
        });
    }
}

/// Returns whether the file types changed.
fn options(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    settings: &mut FlpManagerSettings,
) -> bool {
    let before = settings.types.len();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let label = ui.label(RichText::new("Other file types").small().color(palette.muted));
        let edit = TextEdit::singleline(&mut state.type_draft).hint_text(".xyz");
        let edit = ui
            .add(edit.desired_width(90.0))
            .labelled_by(label.id)
            .on_hover_text("What your DAW's project files end with, if the scan misses them");
        let entered = edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if ui.button("Add file type").clicked() || entered {
            for word in state.type_draft.split([',', ';', ' ']) {
                let ending = word.rsplit('.').next().unwrap_or_default().to_lowercase();
                if !ending.is_empty() && !settings.types.contains(&ending) {
                    settings.types.push(ending);
                }
            }
            state.type_draft.clear();
        }
        let types: Vec<_> = settings
            .types
            .iter()
            .map(|ending| (format!(".{ending}"), format!("Files that end with .{ending}")))
            .collect();
        if let Some(index) = removable(ui, palette, &types) {
            settings.types.remove(index);
        }
    });

    if !settings.hidden_phases.is_empty() || !settings.hidden_tags.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new("Hidden tags").small().color(palette.muted));
            let mut unhide_phase = None;
            for &ph in &settings.hidden_phases {
                if theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Eye),
                    ph.label(),
                    22.0,
                    false,
                    false,
                    palette,
                )
                .on_hover_text("Click to show again")
                .clicked()
                {
                    unhide_phase = Some(ph);
                }
            }
            if let Some(ph) = unhide_phase {
                settings.hidden_phases.retain(|&p| p != ph);
            }
            let mut unhide_tag = None;
            for tag in &settings.hidden_tags {
                if theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Eye),
                    tag,
                    22.0,
                    false,
                    false,
                    palette,
                )
                .on_hover_text("Click to show again")
                .clicked()
                {
                    unhide_tag = Some(tag.clone());
                }
            }
            if let Some(t) = unhide_tag {
                settings.hidden_tags.retain(|h| h != &t);
            }
        });
    }

    settings.types.len() != before
}

fn nothing_here(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    if state.is_scanning() {
        ui.label(RichText::new("Looking for projects…").color(palette.muted));
    } else if cx.settings.effective_project_folders().is_empty() {
        let text = "Add the folders with your projects (or set Global Folders in Settings). \
                    Then track Melody, Arranging, Mixing, Mastering, Finished, custom tags, \
                    notes, to-dos, and finished WAV/MP3 exports.";
        empty_state(ui, palette, "Keep track of your music projects", text, |ui| {
            if primary_button(ui, palette, "Choose folders…").clicked() {
                cx.actions.push(Action::ChooseProjectFolders);
            }
        });
    } else {
        let text = "There are no projects in your folders that the scan knows. If your DAW uses \
                    another file type, add it under Options.";
        empty_state(ui, palette, "No projects found", text, |ui| {
            if primary_button(ui, palette, "Add a file type").clicked() {
                state.show_options = true;
            }
        });
    }
}

fn list(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    // Twice: first for the counts in the filters, then for what they were set to.
    state.update_rows();
    filters(state, ui, palette, &mut cx.settings.flp_manager);
    state.update_rows();
    let (shown, all) = (state.rows.order.len(), state.projects().len());
    if shown == 0 {
        let text = "Your search and filters leave no project over.";
        empty_state(ui, palette, "Nothing to show", text, |ui| {
            if primary_button(ui, palette, "Show all projects").clicked() {
                state.filter =
                    Filter { hidden: true, sort: state.filter.sort, ..Filter::default() };
            }
        });
        return;
    }
    ui.horizontal(|ui| {
        let text = format!("Showing {shown} of {}", format::count(all, "project", "projects"));
        ui.label(RichText::new(text).small().color(palette.muted));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let hint = "Click ▶ to listen · Click a project for details & tags";
            ui.add(Label::new(RichText::new(hint).small().color(palette.muted)).truncate());
        });
    });
    ui.separator();
    ScrollArea::vertical().id_salt("flp_manager_rows").auto_shrink(false).show_rows(
        ui,
        ROW,
        shown,
        |ui, range| rows(state, ui, cx, range),
    );
}

fn filters(state: &mut State, ui: &mut Ui, palette: Palette, mgr_cfg: &mut FlpManagerSettings) {
    let only_fl = state.only_fl_studio();
    if only_fl {
        state.filter.daw = None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let id = Id::unique("flp_manager_search");
        let search = theme::draw_search_pill(
            ui,
            id,
            &mut state.filter.search,
            "Search by name",
            185.0,
            palette,
        );
        search.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Search projects"));
        if !only_fl {
            let shown = state.filter.daw.clone().unwrap_or_else(|| "All DAWs".to_owned());
            combo(ui, "flp_manager_daw", "DAW", &shown, 120.0, |ui| {
                choice(ui, &mut state.filter.daw, None, "All DAWs");
                for daw in &state.rows.daws {
                    choice(ui, &mut state.filter.daw, Some(daw.clone()), daw);
                }
            });
        }
        if state.rows.years.len() > 1 || state.filter.year.is_some() {
            let shown = state
                .filter
                .year
                .map(|y| y.to_string())
                .unwrap_or_else(|| "All years".to_owned());
            combo(ui, "flp_manager_year", "Year", &shown, 96.0, |ui| {
                choice(ui, &mut state.filter.year, None, "All years");
                for &y in state.rows.years.iter().rev() {
                    choice(ui, &mut state.filter.year, Some(y), &y.to_string());
                }
            });
        }
        let shown = format!("Sort: {}", state.filter.sort.label());
        combo(ui, "flp_manager_sort", "Order", &shown, 148.0, |ui| {
            for sort in Sort::ALL {
                choice(ui, &mut state.filter.sort, sort, sort.label());
            }
        });
        checkbox(ui, &mut state.filter.hidden, "Show hidden");
    });

    // Multi-select phase & custom tag filter strip (`+` to add, right-click to hide/delete).
    let total_all: usize = state.rows.counts.iter().sum();
    let hidden_count = mgr_cfg.hidden_phases.len() + mgr_cfg.hidden_tags.len();
    let mut hide_phase: Option<Phase> = None;
    let mut hide_tag: Option<String> = None;
    let mut delete_tag: Option<String> = None;

    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        let all_active = state.filter.phases.is_empty() && state.filter.tags.is_empty();
        let all_label = format!("All {total_all}");
        if theme::draw_glass_capsule_button(ui, None, &all_label, 26.0, all_active, false, palette)
            .clicked()
        {
            state.filter.phases.clear();
            state.filter.tags.clear();
        }

        for phase in Phase::ALL {
            if mgr_cfg.hidden_phases.contains(&phase) {
                continue;
            }
            let count = state.rows.counts[phase as usize];
            let lbl = format!("{} {count}", phase.label());
            let active = state.filter.phases.contains(&phase);
            let resp = theme::draw_glass_capsule_button(ui, None, &lbl, 26.0, active, false, palette)
                .on_hover_text("Click to toggle filter · Right-click to hide");
            if resp.clicked() {
                if !state.filter.phases.remove(&phase) {
                    state.filter.phases.insert(phase);
                }
            }
            resp.context_menu(|ui| {
                if ui.button(format!("Hide {}", phase.label())).clicked() {
                    hide_phase = Some(phase);
                    ui.close();
                }
            });
        }

        for tag in &mgr_cfg.custom_tags {
            if mgr_cfg.hidden_tags.iter().any(|h| h.eq_ignore_ascii_case(tag)) {
                continue;
            }
            let tag_lc = tag.to_ascii_lowercase();
            let count = state.rows.tag_counts.get(&tag_lc).copied().unwrap_or(0);
            let lbl = format!("{tag} {count}");
            let active = state.filter.tags.contains(&tag_lc);
            let resp = theme::draw_glass_capsule_button(ui, None, &lbl, 26.0, active, false, palette)
                .on_hover_text("Click to toggle filter · Right-click to hide or delete");
            if resp.clicked() {
                if !state.filter.tags.remove(&tag_lc) {
                    state.filter.tags.insert(tag_lc);
                }
            }
            let tag_clone = tag.clone();
            resp.context_menu(|ui| {
                if ui.button(format!("Hide {tag_clone}")).clicked() {
                    hide_tag = Some(tag_clone.clone());
                    ui.close();
                }
                if ui.button(format!("Delete {tag_clone}")).clicked() {
                    delete_tag = Some(tag_clone.clone());
                    ui.close();
                }
            });
        }

        if state.adding_tag {
            let edit = ui.add(
                TextEdit::singleline(&mut state.tag_draft)
                    .id_salt("flp_mgr_new_tag")
                    .hint_text("New tag…")
                    .desired_width(96.0),
            );
            let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button("Add").clicked() || entered {
                if add_custom_tag(mgr_cfg, &state.tag_draft).is_some() {
                    state.tag_draft.clear();
                    state.adding_tag = false;
                }
            }
            if theme::draw_glass_icon_circle(
                ui,
                SfSymbol::Xmark,
                "Cancel tag",
                24.0,
                false,
                false,
                palette,
            )
            .clicked()
            {
                state.tag_draft.clear();
                state.adding_tag = false;
            }
        } else if theme::draw_glass_icon_circle(
            ui,
            SfSymbol::Plus,
            "Add tag",
            26.0,
            false,
            false,
            palette,
        )
        .on_hover_text("Add custom tag")
        .clicked()
        {
            state.adding_tag = true;
        }

        if hidden_count > 0 {
            let lbl = format!("Hidden ({hidden_count})");
            ui.menu_button(lbl, |ui| {
                let mut unhide_ph = None;
                for &ph in &mgr_cfg.hidden_phases {
                    if ui.button(format!("Show {}", ph.label())).clicked() {
                        unhide_ph = Some(ph);
                        ui.close();
                    }
                }
                if let Some(ph) = unhide_ph {
                    mgr_cfg.hidden_phases.retain(|&p| p != ph);
                }
                let mut unhide_t = None;
                for t in &mgr_cfg.hidden_tags {
                    if ui.button(format!("Show {t}")).clicked() {
                        unhide_t = Some(t.clone());
                        ui.close();
                    }
                }
                if let Some(t) = unhide_t {
                    mgr_cfg.hidden_tags.retain(|h| h != &t);
                }
            });
        }
    });

    if let Some(ph) = hide_phase {
        if !mgr_cfg.hidden_phases.contains(&ph) {
            mgr_cfg.hidden_phases.push(ph);
        }
        state.filter.phases.remove(&ph);
    }
    if let Some(t) = hide_tag {
        if !mgr_cfg.hidden_tags.iter().any(|h| h.eq_ignore_ascii_case(&t)) {
            mgr_cfg.hidden_tags.push(t.clone());
        }
        state.filter.tags.remove(&t.to_ascii_lowercase());
    }
    if let Some(t) = delete_tag {
        mgr_cfg.custom_tags.retain(|x| !x.eq_ignore_ascii_case(&t));
        mgr_cfg.hidden_tags.retain(|x| !x.eq_ignore_ascii_case(&t));
        state.filter.tags.remove(&t.to_ascii_lowercase());
    }
}

fn rows(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, range: Range<usize>) {
    let palette = cx.palette;
    let only_fl = state.only_fl_studio();
    let (now, today) = (now(), today());
    if !ui.input(|i| i.pointer.primary_down()) {
        state.row_drag_arm = None;
    }
    let mut play_clicked: Option<usize> = None;
    let mut preview_target: Option<(usize, PathBuf)> = None;
    let mut open_clicked: Option<usize> = None;
    let mut drag_launch: Option<PathBuf> = None;
    let mut phase_update: Option<(usize, Phase)> = None;

    let hidden_phases = cx.settings.flp_manager.hidden_phases.clone();

    for at in range {
        let index = state.rows.order[at];
        let project = &state.projects()[index];
        let mut phase = project.phase;
        let orig_phase = project.phase;
        let size = vec2(ui.available_width(), ROW);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        let is_open = state.open == Some(index);
        let is_playing = state.is_project_playing(&project.path, cx.audio);
        let can_play = is_flp(&project.path) || project.audio_export().is_some();
        let audio_ext = project
            .audio_export()
            .and_then(|p| p.extension())
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_uppercase());
        let name = project.name();
        let proj_path = project.path.clone();
        let row_tags: Vec<String> = project.tags.iter().take(2).cloned().collect();

        glass::row(ui.painter(), palette, rect, &response, is_open);
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, is_open, &name));

        let inside = UiBuilder::new().id_salt(index).max_rect(rect.shrink2(vec2(8.0, 4.0)));
        ui.scope_builder(inside, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                // 1. LEFT: One-click Play / Pause button
                let play_sym = if is_playing { SfSymbol::PauseFill } else { SfSymbol::PlayFill };
                let btn = ui.add_enabled_ui(can_play, |ui| {
                    theme::draw_glass_icon_circle(
                        ui,
                        play_sym,
                        &format!("Play {name}"),
                        28.0,
                        is_playing,
                        is_playing,
                        palette,
                    )
                });
                if btn
                    .inner
                    .on_hover_text(if can_play {
                        if audio_ext.is_some() {
                            "Play project / audio export"
                        } else {
                            "Play project preview"
                        }
                    } else {
                        "No preview available — import a WAV/MP3 in Inspector"
                    })
                    .clicked()
                {
                    play_clicked = Some(index);
                }

                // 2. FAR RIGHT FIRST (right-to-left): Phase bar on far right, stoplight beside it, deadline/to-dos
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let label = format!("Phase of {name}");
                    combo(ui, "phase", &label, phase.label(), 106.0, |ui| {
                        for one in Phase::ALL {
                            if !hidden_phases.contains(&one) || one == phase {
                                choice(ui, &mut phase, one, one.label());
                            }
                        }
                    });

                    // Stoplight progress indicator directly left of the phase bar
                    steps(ui, palette, project.phase);

                    // Deadline & to-dos summary
                    if project.deadline.is_some() || !project.todos.is_empty() {
                        ui.allocate_ui_with_layout(
                            vec2(108.0, ui.available_height()),
                            Layout::top_down(Align::Max),
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                if let Some(deadline) = &project.deadline {
                                    let (text, color) = if is_overdue(project, &today) {
                                        ("Overdue", palette.warning)
                                    } else {
                                        ("Due", palette.muted)
                                    };
                                    let text =
                                        RichText::new(format!("{text} {deadline}")).small().color(color);
                                    ui.add(Label::new(text).selectable(false));
                                }
                                if !project.todos.is_empty() {
                                    let done = project.todos.iter().filter(|todo| todo.done).count();
                                    let text = format!("{done}/{} to-dos", project.todos.len());
                                    let text = RichText::new(text).small().color(palette.muted);
                                    ui.add(Label::new(text).selectable(false));
                                }
                            },
                        );
                    }

                    // 3. LEFT-CENTER: Vertically centered 2-line title + audio/tag pills + subtitle
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        let avail_w = ui.available_width().max(80.0);
                        ui.allocate_ui_with_layout(
                            vec2(avail_w, 34.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.spacing_mut().interact_size.y = 0.0;
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 5.0;
                                    let color = if project.hidden { palette.muted } else { palette.text };
                                    ui.add(Label::new(RichText::new(&name).color(color)).selectable(false).truncate());
                                    if let Some(ref ext) = audio_ext {
                                        let badge_col = if project.has_linked_audio() {
                                            palette.live
                                        } else {
                                            palette.accent
                                        };
                                        ui.label(
                                            RichText::new(ext)
                                                .font(theme::strong(10.0))
                                                .color(badge_col),
                                        );
                                    }
                                    for tag in &row_tags {
                                        ui.label(
                                            RichText::new(tag)
                                                .font(FontId::proportional(10.5))
                                                .color(palette.muted),
                                        );
                                    }
                                });
                                ui.horizontal(|ui| {
                                    if project.missing {
                                        let text =
                                            RichText::new("File missing").small().color(palette.error);
                                        ui.add(Label::new(text).selectable(false));
                                    }
                                    let text = RichText::new(about(project, now, only_fl))
                                        .small()
                                        .color(palette.muted);
                                    ui.add(Label::new(text).selectable(false).truncate());
                                });
                            },
                        );
                    });
                });
            });
        });

        if response.drag_started()
            && let Some(origin) = response.interact_pointer_pos()
        {
            state.row_drag_arm = Some((proj_path.clone(), origin));
        }
        if response.dragged()
            && let Some((ref armed_path, origin)) = state.row_drag_arm
            && armed_path == &proj_path
            && let Some(now_pos) = response.interact_pointer_pos()
            && now_pos.distance(origin) >= DRAG_THRESHOLD_PX
        {
            drag_launch = Some(proj_path.clone());
            state.row_drag_arm = None;
        }

        let mut wants_preview = response.double_clicked();
        if is_flp(&proj_path) {
            response.context_menu(|ui| {
                if ui.button("Preview").clicked() {
                    wants_preview = true;
                    ui.close();
                }
            });
        }
        if phase != orig_phase {
            phase_update = Some((index, phase));
        }
        if response.clicked() {
            open_clicked = Some(index);
        }
        if wants_preview {
            preview_target = Some((index, proj_path));
        }
    }

    if let Some((index, phase)) = phase_update {
        state.change(index, |project| project.set_phase(phase));
    }
    if let Some(index) = open_clicked {
        state.open(index);
        state.details = true;
        state.details_since = ui.input(|input| input.time);
    }
    if let Some(index) = play_clicked {
        let path = state.projects()[index].path.clone();
        if state.is_project_playing(&path, cx.audio) {
            if state.playing_audio_mode {
                cx.audio.player.set_paused(true);
            } else {
                cx.audio.flp_player.pause();
            }
        } else {
            start_inline_play(state, index, cx, ui.ctx(), None, 0.0, true);
        }
    }
    if let Some(path) = drag_launch {
        cx.actions.push(Action::DragFlpFile(path));
    }
    if let Some((index, path)) = preview_target {
        play(state, cx, index, &path);
    }
}

/// The line below the name of a project.
fn about(project: &Project, now: i64, hide_fl_studio: bool) -> String {
    let hidden = project.hidden.then(|| "Hidden".to_owned());
    let daw = if hide_fl_studio && project.daw == "FL Studio" {
        None
    } else {
        Some(project.daw.clone())
    };
    let modified = format!("modified {}", format::ago(project.modified, now));
    let parts = [
        hidden,
        daw,
        project.bpm().map(bpm_text),
        project.key().map(str::to_owned),
        Some(modified),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// Stoplight progress indicator for each phase, lit up to the one the project is in.
fn steps(ui: &mut Ui, palette: Palette, phase: Phase) {
    let (rect, _) = ui.allocate_exact_size(vec2(54.0, 6.0), Sense::hover());
    let lit = if phase == Phase::Finished { palette.live } else { palette.accent };
    for step in Phase::ALL {
        let left = rect.left() + 11.0 * f32::from(step as u8);
        let bar = Rect::from_min_size(pos2(left, rect.top()), vec2(9.0, rect.height()));
        let color = if step <= phase { lit } else { palette.muted.gamma_multiply(0.28) };
        ui.painter().rect_filled(bar, 3.0, color);
    }
}

fn inspector(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let Some((index, project)) = state.selected() else {
        if let Some(path) = state.unknown.clone() {
            not_listed(state, &path, ui, cx);
        } else {
            let text = "Select a project to see its notes, tags, exported audio, to-dos and deadline.";
            ui.label(RichText::new(text).color(palette.muted));
        }
        return;
    };
    // An id for each project, or undoing text in one would bring back that of another.
    ui.push_id(&project.path, |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            // Or the scroll bar covers the buttons at the end of the to-dos.
            ui.set_max_width(ui.available_width() - SCROLL_BAR);
            ui.spacing_mut().item_spacing.y = 10.0;
            head(state, ui, cx, index, &project);
            ui.separator();
            exported_audio_section(state, ui, cx, index, &project);
            ui.separator();
            progress(state, ui, cx, index, &project);
            ui.separator();
            todos(state, ui, palette, index, &project);
            ui.separator();
            notes(state, ui, palette, index, &project);
        });
    });
}

/// The same for the project that the preview window plays, without what is about its
/// file. `path` is that of the project.
pub(super) fn notes_on(state: &mut State, path: &Path, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let Some((index, project)) = state.selected() else {
        ui.add_space(4.0);
        return not_listed(state, path, ui, cx);
    };
    ui.push_id(("preview", &project.path), |ui| {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(ui.available_width() - SCROLL_BAR);
            ui.spacing_mut().item_spacing = vec2(20.0, 10.0);
            ui.columns_const(|[left, right]| {
                for side in [&mut *left, &mut *right] {
                    side.spacing_mut().item_spacing.x = 8.0;
                }
                progress(state, left, cx, index, &project);
                left.separator();
                todos(state, left, palette, index, &project);
                notes(state, right, palette, index, &project);
            });
        });
    });
}

/// Says why there is nothing to note about a file, and offers the way to change that.
fn not_listed(state: &mut State, path: &Path, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let folders = cx.settings.effective_project_folders();
    let file = key(path);
    let mut inside =
        folders.iter().filter_map(|folder| file.strip_prefix(key(folder)).ok()).peekable();
    let is_inside = inside.peek().is_some();
    let is_backup = is_backup_flp(path) || (is_inside && inside.all(is_in_backup_folder));
    let text = if is_backup {
        format!("“{name}” is a backup. The Manager leaves those out.")
    } else if !is_inside {
        format!("“{name}” is not in the Manager yet.")
    } else if state.is_scanning() {
        format!("The scan is still looking for “{name}”.")
    } else {
        format!("“{name}” is not in the list yet.")
    };
    ui.add(Label::new(RichText::new(text).color(palette.muted)).wrap());
    if is_backup || (is_inside && state.is_scanning()) {
        return;
    }
    ui.add_space(4.0);
    if is_inside {
        if capsule(ui, palette, Some(SfSymbol::MagnifyingGlass), "Scan again", false).clicked() {
            state.rescan_with_settings(cx.settings, ui.ctx());
        }
    } else if let Some(folder) = path.parent()
        && capsule(ui, palette, Some(SfSymbol::Plus), "Add its folder", false)
            .on_hover_text(folder.display().to_string())
            .clicked()
    {
        state.add_folders(vec![folder.to_path_buf()], cx.settings, ui.ctx());
    }
}

fn exported_audio_section(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    index: usize,
    project: &Project,
) {
    let palette = cx.palette;
    ui.label(RichText::new("Final Audio / Export").color(palette.muted));

    if let Some(audio_path) = project.audio_export().map(Path::to_path_buf) {
        let fname = audio_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("audio")
            .to_owned();
        let origin = if project.has_linked_audio() { "Imported" } else { "Auto-matched" };
        let origin_col = if project.has_linked_audio() { palette.live } else { palette.accent };
        ui.horizontal(|ui| {
            ui.add(Label::new(RichText::new(&fname).color(palette.text)).truncate())
                .on_hover_text(audio_path.display().to_string());
            ui.label(RichText::new(origin).small().color(origin_col));
        });
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            if capsule(ui, palette, Some(SfSymbol::PlayFill), "Play Audio", false).clicked() {
                start_inline_play(state, index, cx, ui.ctx(), Some(true), 0.0, true);
            }
            if is_flp(&project.path)
                && capsule(ui, palette, Some(SfSymbol::MusicNote), "Play MIDI", false).clicked()
            {
                start_inline_play(state, index, cx, ui.ctx(), Some(false), 0.0, true);
            }
            if ui.button("Replace…").clicked() {
                cx.actions.push(Action::ChooseProjectAudio(project.path.clone()));
            }
            if ui.button("Unlink").clicked() {
                state.change(index, |p| {
                    if p.linked_audio.is_some() {
                        p.linked_audio = None;
                    } else {
                        p.matched_audio = None;
                    }
                });
            }
        });
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            let import_label = "Import finished audio (WAV/MP3)…";
            let clicked = if project.phase == Phase::Finished {
                primary_button(ui, palette, import_label).clicked()
            } else {
                capsule(ui, palette, Some(SfSymbol::Plus), import_label, false).clicked()
            };
            if clicked {
                cx.actions.push(Action::ChooseProjectAudio(project.path.clone()));
            }
            if ui.button("Find matching export").clicked() {
                let found = audio_match::find_matching_export(
                    &project.path,
                    project.bpm(),
                    project.key(),
                    project.midi_duration_secs,
                );
                match found {
                    Some(p) => {
                        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("export").to_owned();
                        state.change(index, |proj| proj.matched_audio = Some(p));
                        cx.actions.push(Action::Report(format!("Matched export: {name}")));
                    }
                    None => {
                        cx.actions.push(Action::Report(
                            "No matching exported audio file found nearby.".to_owned(),
                        ));
                    }
                }
            }
        });
    }
}

fn notes(state: &mut State, ui: &mut Ui, palette: Palette, index: usize, project: &Project) {
    let label = ui.label(RichText::new("Notes").color(palette.muted));
    let mut notes = project.notes.clone();
    let edit = TextEdit::multiline(&mut notes)
        .id_salt("notes")
        .hint_text("Lyrics, ideas, what is missing…")
        .desired_rows(6)
        .desired_width(f32::INFINITY)
        .margin(Margin::symmetric(8, 6));
    if ui.add(edit).labelled_by(label.id).changed() {
        state.change(index, |project| project.notes = notes);
    }
}

/// What the project is, and what can be done with its file.
fn head(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, index: usize, project: &Project) {
    let palette = cx.palette;
    let path = &project.path;
    section_title(ui, palette, &project.name());
    let version = project.metadata.version.as_deref().unwrap_or_default();
    let made_with = if state.only_fl_studio() && project.daw == "FL Studio" {
        if version.is_empty() { String::new() } else { format!("v{version}") }
    } else {
        format!("{} {version}", project.daw)
    };
    let made_with = made_with.trim_end();
    if !made_with.is_empty() {
        ui.label(RichText::new(made_with).small().color(palette.muted));
    }
    ui.add(Label::new(RichText::new(path.display().to_string()).small()).wrap());
    if project.missing {
        let text = "The file is not there any more. If you moved it into one of your folders, scan \
                    again. Your notes are kept.";
        ui.label(RichText::new(text).color(palette.error));
    }
    ui.horizontal_wrapped(|ui| {
        if primary_button(ui, palette, &format!("Open in {}", project.daw)).clicked()
            && is_there(state, cx, index, path)
            && let Err(error) = filesystem::open_default(path)
        {
            cx.actions.push(Action::Report(format!("The project could not be opened: {error}")));
        }
        if ui.button("Show in folder").clicked()
            && is_there(state, cx, index, path)
            && let Err(error) = filesystem::reveal(path)
        {
            cx.actions.push(Action::Report(format!("The folder could not be opened: {error}")));
        }
        if is_flp(path)
            && ui.button("Preview").on_hover_text("Listen to it without FL Studio").clicked()
        {
            play(state, cx, index, path);
        }
        let (text, hover) = if project.hidden {
            ("Show again", "Puts the project back in the list")
        } else {
            ("Hide", "Takes the project out of the list. “Show hidden” brings it back")
        };
        if ui.button(text).on_hover_text(hover).clicked() {
            state.change(index, |project| project.hidden = !project.hidden);
        }
        let hover = "Takes the project off the list for good. Its notes and to-dos go too";
        // The next scan would find any other again.
        let folders = cx.settings.effective_project_folders();
        let can_go = project.missing || !folders.iter().any(|folder| path.starts_with(folder));
        if can_go && ui.button("Remove from list").on_hover_text(hover).clicked() {
            state.projects.forget(index);
            state.rows.made_for = None;
            state.open = None;
        }
    });
}

/// Whether a project file is there. If not, the user is told.
fn is_there(state: &mut State, cx: &mut PageContext<'_>, index: usize, path: &Path) -> bool {
    let there = path.exists();
    if !there {
        state.change(index, |project| project.missing = true);
        let text = format!("The project file is not there any more: {}", path.display());
        cx.actions.push(Action::Report(text));
    }
    there
}

/// Phase, custom tags, deadline, tempo and key.
fn progress(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    index: usize,
    project: &Project,
) {
    let palette = cx.palette;
    let since = project.phase_changed.map(|then| format!(" · since {}", format::ago(then, now())));
    let auto_hint = if !project.phase_manual && project.phase_changed.is_none() {
        " · Auto"
    } else {
        ""
    };
    let text = format!("Phase{auto_hint}{}", since.unwrap_or_default());
    ui.label(RichText::new(text).color(palette.muted));
    let hidden_phases = cx.settings.flp_manager.hidden_phases.clone();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
        for phase in Phase::ALL {
            if hidden_phases.contains(&phase) && phase != project.phase {
                continue;
            }
            if capsule(ui, palette, None, phase.label(), phase == project.phase).clicked() {
                state.change(index, |project| project.set_phase(phase));
            }
        }
    });

    // Custom Tags
    ui.label(RichText::new("Tags").color(palette.muted));
    let mut toggle_tag: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
        for tag in &cx.settings.flp_manager.custom_tags {
            let is_hidden = cx
                .settings
                .flp_manager
                .hidden_tags
                .iter()
                .any(|h| h.eq_ignore_ascii_case(tag));
            let has_it = project.tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
            if is_hidden && !has_it {
                continue;
            }
            if theme::draw_glass_capsule_button(ui, None, tag, 24.0, has_it, false, palette)
                .clicked()
            {
                toggle_tag = Some(tag.clone());
            }
        }
        // Any tags on the project that aren't in custom_tags yet
        for tag in &project.tags {
            if cx
                .settings
                .flp_manager
                .custom_tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case(tag))
            {
                continue;
            }
            if theme::draw_glass_capsule_button(ui, None, tag, 24.0, true, false, palette).clicked()
            {
                toggle_tag = Some(tag.clone());
            }
        }
        if state.adding_inspector_tag {
            let edit = ui.add(
                TextEdit::singleline(&mut state.drafts.new_tag)
                    .id_salt("flp_mgr_insp_tag")
                    .hint_text("New tag…")
                    .desired_width(88.0),
            );
            let entered = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if ui.button("Add").clicked() || entered {
                if let Some(created) = add_custom_tag(&mut cx.settings.flp_manager, &state.drafts.new_tag) {
                    toggle_tag = Some(created);
                    state.drafts.new_tag.clear();
                    state.adding_inspector_tag = false;
                }
            }
        } else if theme::draw_glass_icon_circle(
            ui,
            SfSymbol::Plus,
            "Add tag to project",
            24.0,
            false,
            false,
            palette,
        )
        .on_hover_text("Create and attach tag")
        .clicked()
        {
            state.adding_inspector_tag = true;
        }
    });
    if let Some(tag) = toggle_tag {
        state.change(index, |p| {
            if let Some(pos) = p.tags.iter().position(|t| t.eq_ignore_ascii_case(&tag)) {
                p.tags.remove(pos);
            } else {
                p.tags.push(tag);
            }
        });
    }

    ui.horizontal(|ui| {
        let edit = field(ui, palette, "Deadline", "YYYY-MM-DD", &mut state.drafts.deadline, 100.0);
        let deadline = typed(&state.drafts.deadline, read_date);
        if deadline.is_none() && !edit.has_focus() {
            ui.label(RichText::new("Not saved: write YYYY-MM-DD").color(palette.warning));
        } else if is_overdue(project, &today()) {
            ui.label(RichText::new("Overdue").color(palette.warning));
        }
        if let Some(deadline) = deadline.filter(|_| edit.changed()) {
            state.change(index, |project| project.deadline = deadline);
        }
    });

    let found = &project.metadata;
    let (bad_bpm, bad_key) = ui
        .horizontal(|ui| {
            let hint = found.bpm.map(|bpm| bpm_text(bpm).replace(" BPM", ""));
            let hint = hint.as_deref().unwrap_or(UNKNOWN);
            let edit = field(ui, palette, "BPM", hint, &mut state.drafts.bpm, 52.0);
            let bpm = typed(&state.drafts.bpm, read_bpm);
            let bad_bpm = bpm.is_none() && !edit.has_focus();
            if let Some(bpm) = bpm.filter(|_| edit.changed()) {
                state.change(index, |project| project.own_bpm = bpm);
            }
            let hint = found.key.as_deref().unwrap_or(UNKNOWN);
            let edit = field(ui, palette, "Key", hint, &mut state.drafts.key, 90.0);
            let key = typed(&state.drafts.key, read_key);
            let bad_key = key.is_none() && !edit.has_focus();
            if let Some(key) = key.filter(|_| edit.changed()) {
                state.change(index, |project| project.own_key = key);
            }
            (bad_bpm, bad_key)
        })
        .inner;
    for (bad, text) in [
        (bad_bpm, "The BPM is not saved: write a number, such as 140."),
        (bad_key, "The key is not saved: write it like C# minor or Bb major."),
    ] {
        if bad {
            ui.label(RichText::new(text).color(palette.warning));
        }
    }
}

/// A short text field with its name in front.
fn field(
    ui: &mut Ui,
    palette: Palette,
    name: &str,
    hint: &str,
    text: &mut String,
    width: f32,
) -> Response {
    let label = ui.label(RichText::new(name).color(palette.muted));
    let edit = TextEdit::singleline(text).id_salt(name).hint_text(hint).desired_width(width);
    ui.add(edit).labelled_by(label.id)
}

fn todos(state: &mut State, ui: &mut Ui, palette: Palette, index: usize, project: &Project) {
    ui.label(RichText::new("To-dos").color(palette.muted));
    for (at, todo) in project.todos.iter().enumerate() {
        ui.horizontal_top(|ui| {
            let mut done = todo.done;
            let tick = checkbox_box(ui, &mut done);
            tick.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, done, &todo.text));
            if tick.changed() {
                state.change(index, |project| project.todos[at].done = done);
            }
            let width = ui.available_width() - 28.0;
            ui.vertical(|ui| {
                ui.set_width(width);
                let color = if todo.done { palette.muted } else { palette.text };
                ui.add(Label::new(RichText::new(&todo.text).color(color)).wrap());
            });
            let name = format!("Remove to-do {}", todo.text);
            let symbol = SfSymbol::Xmark;
            if theme::draw_glass_icon_circle(ui, symbol, &name, 20.0, false, false, palette)
                .on_hover_text("Remove")
                .clicked()
            {
                state.change(index, |project| {
                    project.todos.remove(at);
                });
            }
        });
    }
    ui.horizontal(|ui| {
        let edit = TextEdit::singleline(&mut state.drafts.todo)
            .id_salt("todo")
            .hint_text("Add a to-do")
            .desired_width(ui.available_width() - 80.0);
        let edit = ui.add(edit);
        edit.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "New to-do"));
        let entered = edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        if (ui.button("Add").clicked() || entered) && !state.drafts.todo.trim().is_empty() {
            let text = std::mem::take(&mut state.drafts.todo).trim().to_owned();
            state.change(index, |project| project.todos.push(Todo { text, done: false }));
            // Ready for the next one.
            edit.request_focus();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_take_only_what_they_understand() {
        for (text, key) in [
            ("c#m", Some("C# minor")),
            ("Bb Maj", Some("Bb major")),
            ("F♯ minor", Some("F# minor")),
            ("b", Some("B major")),
            ("GM", Some("G major")),
            ("H minor", None),
            ("C# mi", None),
            ("é", None),
        ] {
            assert_eq!(read_key(text).as_deref(), key, "{text}");
        }
        assert_eq!(read_bpm("141,5"), Some(141.5));
        for bad in ["fast", "0", "-3", "NaN", "inf", "1e9"] {
            assert_eq!(read_bpm(bad), None, "{bad}");
        }
        assert_eq!(read_date("2027-02-28").as_deref(), Some("2027-02-28"));
        for bad in ["2027", "2027-2-8", "2027-02-30", "soon"] {
            assert_eq!(read_date(bad), None, "{bad}");
        }
        assert_eq!(typed("  ", read_bpm), Some(None));
    }
}
