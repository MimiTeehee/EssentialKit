//! The application shell: owns state, lays out the window and routes actions.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

use egui::{
    self, Align2, CentralPanel, Context, Frame, Id, LayerId, Order, Panel, Stroke, StrokeKind, Ui,
};

use crate::{
    config::{AppPaths, Command, LoadedSettings, NfoSettings, Settings, Shortcuts, ThemeChoice},
    core,
    core::{
        audio_engine::{Output, Status},
        backup::{
            self, BackupError, BackupEvent, BackupJob, BackupOutcome, BackupTask, RestoreDone,
        },
        export_engine::{ExportError, ExportEvent, ExportJob, ExportWork},
        folder_engine::FolderTemplate,
        image_engine,
        importer::{ImportEvent, ImportJob, ImportRequest},
        kit_template::KitTemplate,
        library::{Library, LibraryError, NameChange, RenameReport},
        module::Module,
        naming_engine::Template,
        nfo_engine::NfoTemplate,
        renamer::{RenameEvent, RenameJob},
        template_engine::TemplateStore,
    },
    database::models::Location,
    ui::{
        self, Action, ImageUse, PageContext, PageState, backups,
        clipboard::{self, Clipboard},
        drop_spots, fonts, glass, kit_edit, liquid_glass_gl, motion,
        picker::{Pick, Picker},
        player::Audio,
        project::{self, Dialog, ImportForm, NewProject, Outcome, Progress, Report, UndoForm},
        shortcuts, sidebar, theme, win_glass,
    },
    utils::filesystem,
};

/// How long settings must stay unchanged before they are written, so dragging
/// the sidebar or window does not hammer the disk.
const SAVE_DELAY: Duration = Duration::from_millis(600);
/// Debounce window before Live Sync writes edits to an opened drumkit folder.
const LIVE_SYNC_DEBOUNCE: Duration = Duration::from_millis(800);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LivePause {
    Conflict,
    NeedsReview,
}

pub struct RumbleApp {
    paths: AppPaths,
    settings: Settings,
    saved: Settings,
    /// Last observed settings and when they changed; `None` when up to date.
    pending: Option<(Settings, Instant)>,
    applied_look: Option<(ThemeChoice, u16, bool)>,
    applied_shortcuts: Option<Shortcuts>,
    applied_fl_startup: Option<bool>,
    current: Module,
    pages: PageState,
    /// The files of Nexa in use, if there are any.
    font: fonts::Found,
    notice: Option<Notice>,
    library: Option<Library>,
    import: Option<RunningImport>,
    rename: Option<RunningRename>,
    export: Option<RunningExport>,
    backup: Option<RunningBackup>,
    backups_ui: backups::State,
    /// Opens or saves a drumkit folder.
    kit: Option<kit_edit::Job>,
    /// Waits for a yes before the drumkit folder changes.
    saving: Option<kit_edit::Confirm>,
    /// When the next debounced Live Sync pass should fire.
    live_sync_at: Option<Instant>,
    /// Last project revision scheduled or synced by Live Sync.
    live_sync_rev: Option<u64>,
    /// Set when Live Sync pauses due to external disk conflicts or edits needing review.
    live_sync_paused: Option<LivePause>,
    /// First backup created during this Live Sync session (always kept).
    live_session_backup: Option<PathBuf>,
    /// Most recent rolling backup created by Live Sync (only the latest is kept).
    live_rolling_backup: Option<PathBuf>,
    /// The project to go back to if a kit can't be opened.
    before: Option<PathBuf>,
    templates: TemplateStore<Template>,
    folder_templates: TemplateStore<FolderTemplate>,
    nfo_templates: TemplateStore<NfoTemplate>,
    kit_templates: TemplateStore<KitTemplate>,
    audio: Audio,
    /// Looks for samples whose files are gone, off the GUI thread.
    missing_check: Option<Receiver<HashSet<i64>>>,
    dialog: Option<Dialog>,
    picker: Picker,
    clipboard: Clipboard,
    /// Samples that were copied here, while they are still on the clipboard.
    copied: Option<Copied>,
    /// Copied samples on their way into the page.
    pasted: Option<HashSet<i64>>,
    /// A system window to open once the native window is at hand.
    pick: Option<Pick>,
    /// True in interactive desktop runs (`Output::System`); false in silent headless tests.
    system_output: bool,
    /// Native Win32 HWND for frameless rounded corners & behind-window Liquid Glass.
    native_hwnd: Option<isize>,
    smtc: crate::utils::smtc::SmtcController,
    updater: crate::utils::updater::UpdaterState,
    sf_fonts: fonts::SfFontInstaller,
    sf_font_status: fonts::SfFontDownloadStatus,
    onboarding_open: bool,
    applied_glass: Option<(bool, bool, u8)>,
    /// Uncomposed desktop wallpaper (never overwritten by behind-window composed frames).
    clean_wallpaper: Option<Arc<win_glass::DecodedWallpaper>>,
    /// Signature of `clean_wallpaper` currently uploaded directly (when `has_behind == false`).
    clean_wp_uploaded_sig: Option<(String, u64)>,
    /// Last backdrop composition key `(wp_sig, mon_rect_i32, behind_sig)`.
    last_backdrop_key: Option<((String, u64), [i32; 4], u64)>,
    last_window_geom: Option<([i32; 2], [i32; 4])>,
    last_focused: Option<bool>,
    wallpaper_rx: Option<
        Receiver<(
            Arc<win_glass::DecodedWallpaper>,
            Option<Arc<win_glass::DecodedWallpaper>>,
            ((String, u64), [i32; 4], u64),
        )>,
    >,
    last_wp_check: Option<Instant>,
}

/// Samples on the clipboard.
struct Copied {
    /// The project they are in.
    project: PathBuf,
    samples: HashSet<i64>,
    /// The clipboard as it was afterwards, to notice other content.
    files: Vec<PathBuf>,
}

struct Notice {
    text: String,
    /// About a sample that didn't play. Gone once one does.
    playback: bool,
    /// About a paste that had no place to go. Gone on another page.
    paste: bool,
    /// Details about files that something went wrong with.
    report: Option<Report>,
}

impl From<String> for Notice {
    fn from(text: String) -> Self {
        Self { text, playback: false, paste: false, report: None }
    }
}

struct RunningImport {
    job: ImportJob,
    progress: Progress,
    suggest: bool,
}

struct RunningRename {
    job: RenameJob,
    progress: Progress,
    undo: bool,
}

struct RunningExport {
    job: ExportJob,
    progress: Progress,
}

struct RunningBackup {
    job: BackupJob,
    progress: Progress,
    label: String,
}

impl RumbleApp {
    pub fn new(ctx: &Context, paths: AppPaths, loaded: LoadedSettings, output: Output) -> Self {
        let font_places = fonts::places(&paths.fonts_dir);
        let font = fonts::install(ctx, &font_places, &loaded.settings.ui_font);
        let onboarding_open = false;
        // The scale lives in settings; egui's own zoom keys would bypass it.
        ctx.options_mut(|options| options.zoom_with_keyboard = false);

        let mut settings = loaded.settings;
        if matches!(output, Output::System)
            && settings.sync_openexplorer_theme
            && let Some(oe) = theme::OpenExplorerPrefs::load()
        {
            if let Some(t) = oe.theme {
                settings.theme = t;
            }
            if let Some(lg) = oe.liquid_glass {
                settings.liquid_glass = lg;
            }
            if let Some(op) = oe.glass_opacity {
                settings.glass_opacity = op;
            }
        }
        let current =
            if settings.reopen_last_page { settings.last_page } else { Module::Dashboard };
        let templates = TemplateStore::naming(&paths.templates_dir);
        let folder_templates = TemplateStore::folders(&paths.templates_dir);
        let nfo_templates = TemplateStore::nfo(&paths.templates_dir);
        let kit_templates = TemplateStore::kits(&paths.templates_dir);
        let clipboard = match output {
            Output::System => Clipboard::System(None),
            Output::Silent => Clipboard::Private(Vec::new()),
        };
        let system_output = matches!(output, Output::System);
        let audio = Audio::new(ctx, output, &paths.waveforms_dir, settings.audio.volume);
        let (flp_manager, unread) = ui::flp_manager::State::load(&paths.flp_manager_file);
        if let Some(data_dir) = paths.flp_manager_file.parent() {
            let bank = core::flp_synth::FallbackSampleBank::load(&data_dir.join("fallback-samples.toml"));
            if !bank.samples.is_empty() {
                core::flp_synth::set_fallback_sample_bank(bank);
            }
        }
        let problems: Vec<_> = loaded.problem.into_iter().chain(unread).collect();
        let mut app = Self {
            audio,
            paths,
            templates,
            folder_templates,
            nfo_templates,
            kit_templates,
            rename: None,
            export: None,
            backup: None,
            backups_ui: backups::State::default(),
            kit: None,
            saving: None,
            live_sync_at: None,
            live_sync_rev: None,
            live_sync_paused: None,
            live_session_backup: None,
            live_rolling_backup: None,
            before: None,
            saved: settings.clone(),
            settings,
            pending: None,
            applied_look: None,
            applied_shortcuts: None,
            applied_fl_startup: None,
            current,
            pages: PageState::default(),
            font,
            notice: (!problems.is_empty()).then(|| Notice::from(problems.join(" "))),
            library: None,
            import: None,
            missing_check: None,
            dialog: None,
            picker: Picker::default(),
            pick: None,
            system_output,
            sf_fonts: fonts::SfFontInstaller::default(),
            sf_font_status: fonts::SfFontDownloadStatus::default(),
            onboarding_open,
            clipboard,
            copied: None,
            pasted: None,
            native_hwnd: None,
            smtc: crate::utils::smtc::SmtcController::new(),
            updater: crate::utils::updater::UpdaterState::default(),
            applied_glass: None,
            clean_wallpaper: None,
            clean_wp_uploaded_sig: None,
            last_backdrop_key: None,
            last_window_geom: None,
            last_focused: None,
            wallpaper_rx: None,
            last_wp_check: None,
        };
        app.pages.flp_manager = flp_manager;
        app.apply_look(ctx);
        if let Some(file) = app.settings.open_project.take()
            && app.settings.reopen_last_project
        {
            app.open_project(&file, ctx);
        }
        app
    }

    pub fn current(&self) -> Module {
        self.current
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    pub fn flp_scanner_mut(&mut self) -> &mut ui::flp_scanner::State {
        &mut self.pages.flp_scanner
    }

    pub fn flp_preview(&self) -> &ui::flp_preview::State {
        &self.pages.flp_preview
    }

    pub fn flp_preview_mut(&mut self) -> &mut ui::flp_preview::State {
        &mut self.pages.flp_preview
    }

    pub fn flp_organizer_mut(&mut self) -> &mut ui::flp_organizer::State {
        &mut self.pages.flp_organizer
    }

    pub fn preview_flp(&mut self, path: PathBuf, ctx: &Context) {
        let (audio, default_prefer) = self.pages.flp_manager.audio_for(&path);
        let matches_playing = self
            .pages
            .flp_manager
            .playing_project()
            .is_some_and(|p| p.to_string_lossy().eq_ignore_ascii_case(&path.to_string_lossy()));
        let existing_loaded = matches_playing
            .then(|| self.pages.flp_manager.loaded_for(&path))
            .flatten();
        let prefer_audio = if matches_playing && self.pages.flp_manager.playing_audio_mode() {
            true
        } else {
            default_prefer
        };
        self.pages.flp_preview.open_file_preserving(
            path.clone(),
            audio,
            prefer_audio,
            existing_loaded,
            &mut self.audio,
            &self.settings,
            ctx,
            true,
        );
        self.sync_preview_to_manager();
        self.navigate(Module::FlpManager);
    }

    fn sync_preview_to_manager(&mut self) {
        if let Some(p) = self.pages.flp_preview.selected_path().map(Path::to_path_buf) {
            let is_audio = self.pages.flp_preview.is_audio_mode();
            let loaded = self.pages.flp_preview.loaded_project().cloned();
            let audio_path = self.pages.flp_preview.effective_audio_path();
            self.pages
                .flp_manager
                .sync_from_preview(p, is_audio, loaded, audio_path.as_deref());
        }
    }

    pub fn flp_manager(&self) -> &ui::flp_manager::State {
        &self.pages.flp_manager
    }

    pub fn is_scanning_flps(&self) -> bool {
        self.pages.flp_scanner.is_scanning()
    }

    pub fn is_organizing_flps(&self) -> bool {
        self.pages.flp_organizer.is_analyzing()
    }

    pub fn is_backing_up(&self) -> bool {
        self.backup.is_some()
    }

    pub fn library(&self) -> Option<&Library> {
        self.library.as_ref()
    }

    pub fn library_mut(&mut self) -> Option<&mut Library> {
        self.library.as_mut()
    }

    pub fn audio(&self) -> &Audio {
        &self.audio
    }

    pub fn audio_mut(&mut self) -> &mut Audio {
        &mut self.audio
    }

    pub fn clipboard(&mut self) -> &mut Clipboard {
        &mut self.clipboard
    }

    pub fn is_importing(&self) -> bool {
        self.import.is_some()
    }

    pub fn is_renaming(&self) -> bool {
        self.rename.is_some()
    }

    pub fn is_exporting(&self) -> bool {
        self.export.is_some()
    }

    /// A drumkit folder is being read or saved.
    pub fn is_on_kit(&self) -> bool {
        self.kit.is_some()
    }

    /// Current Live Sync status for the open project, if it edits a drumkit on disk.
    pub fn live_sync_state(&self) -> kit_edit::LiveSyncState {
        use kit_edit::LiveSyncState;
        let Some(library) = &self.library else {
            return LiveSyncState::NotLinked;
        };
        if library.edited().is_none() {
            return LiveSyncState::NotLinked;
        }
        if let Some(paused) = self.live_sync_paused {
            return match paused {
                LivePause::Conflict => LiveSyncState::Conflict,
                LivePause::NeedsReview => LiveSyncState::NeedsReview,
            };
        }
        if !self.settings.live_kit_sync {
            return LiveSyncState::Off;
        }
        if self.kit.as_ref().is_some_and(kit_edit::Job::is_silent) {
            return LiveSyncState::Syncing;
        }
        let pending = core::kit_edit::pending(library);
        if pending > 0 || self.live_sync_at.is_some() {
            LiveSyncState::Pending(pending)
        } else {
            LiveSyncState::Synced
        }
    }

    fn report(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice::from(text.into()));
    }

    fn report_paste(&mut self, text: &str) {
        self.notice = Some(Notice { paste: true, ..Notice::from(text.to_owned()) });
    }

    pub fn navigate(&mut self, module: Module) {
        if module.is_fl_project() {
            self.settings.sidebar_fl_open = true;
        } else if module.is_kit_maker() {
            self.settings.sidebar_kit_open = true;
        }
        if self.current != module {
            tracing::debug!(?module, "navigate");
            self.current = module;
            if self.notice.as_ref().is_some_and(|notice| notice.paste) {
                self.notice = None;
            }
        }
        self.settings.last_page = module;
    }

    fn apply_look(&mut self, ctx: &Context) {
        liquid_glass_gl::set_glass_enabled(self.settings.liquid_glass);
        liquid_glass_gl::set_glass_opacity(self.settings.glass_opacity);
        filesystem::set_use_open_explorer(self.settings.use_open_explorer);
        if self.system_output && self.applied_fl_startup != Some(self.settings.launch_with_fl_studio) {
            if let Ok(exe) = std::env::current_exe() {
                if let Err(err) = crate::utils::fl_startup::sync_startup_registration(
                    self.settings.launch_with_fl_studio,
                    &exe,
                ) {
                    tracing::warn!(%err, "could not update FL Studio startup watcher");
                }
            }
            self.applied_fl_startup = Some(self.settings.launch_with_fl_studio);
        }
        let look = (self.settings.theme, self.settings.scale_percent, self.settings.animations);
        if self.applied_look != Some(look) {
            theme::apply(ctx, look.0, look.2);
            ctx.set_zoom_factor(f32::from(look.1) / 100.0);
            self.applied_look = Some(look);
        }
    }

    fn sync_native_glass(&mut self, ctx: &Context, frame: &crate::ui::d3d11_backend::D3d11Frame<'_>) {
        if self.native_hwnd.is_none() {
            #[cfg(windows)]
            {
                use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                if let Ok(wh) = frame.window_handle()
                    && let RawWindowHandle::Win32(h) = wh.as_raw()
                {
                    self.native_hwnd = Some(h.hwnd.get());
                }
            }
            if self.native_hwnd.is_none() {
                self.native_hwnd = win_glass::find_main_hwnd();
            }
            if let Some(hwnd) = self.native_hwnd {
                win_glass::enforce_frameless_window(hwnd);
                if self.system_output {
                    let wake = ctx.clone();
                    self.smtc.init(hwnd, move |_| wake.request_repaint());
                }
            }
        }
        let _ = frame;

        if win_glass::take_setting_changed()
            && self.settings.sync_openexplorer_theme
            && let Some(oe) = theme::OpenExplorerPrefs::load()
        {
            if let Some(t) = oe.theme {
                self.settings.theme = t;
            }
            if let Some(lg) = oe.liquid_glass {
                self.settings.liquid_glass = lg;
            }
            if let Some(op) = oe.glass_opacity {
                self.settings.glass_opacity = op;
            }
        }

        let Some(hwnd) = self.native_hwnd else {
            return;
        };

        let is_dark = self.settings.theme == ThemeChoice::Dark;
        let op_pct = (self.settings.glass_opacity * 100.0).round() as u8;
        let glass_key = (self.settings.liquid_glass, is_dark, op_pct);
        if self.applied_glass != Some(glass_key) {
            win_glass::apply_liquid_glass(
                hwnd,
                self.settings.liquid_glass,
                is_dark,
                self.settings.glass_opacity,
            );
            self.applied_glass = Some(glass_key);
        }

        let geom = win_glass::query_window_monitor_geometry(hwnd);
        liquid_glass_gl::set_frame_geometry(geom);

        if let Some(rx) = &self.wallpaper_rx {
            match rx.try_recv() {
                Ok((clean_wp, composed_opt, key)) => {
                    let clean_sig = clean_wp.signature.clone();
                    self.clean_wallpaper = Some(Arc::clone(&clean_wp));
                    if let Some(composed) = composed_opt {
                        liquid_glass_gl::set_wallpaper(composed);
                        self.clean_wp_uploaded_sig = None;
                    } else {
                        liquid_glass_gl::set_wallpaper(clean_wp);
                        self.clean_wp_uploaded_sig = Some(clean_sig);
                    }
                    self.last_backdrop_key = Some(key);
                    self.wallpaper_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.wallpaper_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }

        let dirty = win_glass::take_wallpaper_dirty();
        let mon_rect_i32 = [
            geom.monitor_rect[0].round() as i32,
            geom.monitor_rect[1].round() as i32,
            geom.monitor_rect[2].round() as i32,
            geom.monitor_rect[3].round() as i32,
        ];
        let geom_i32 = (
            [geom.client_origin[0].round() as i32, geom.client_origin[1].round() as i32],
            mon_rect_i32,
        );
        let focused = ctx.input(|i| i.focused);
        let geom_changed = self.last_window_geom != Some(geom_i32);
        let focus_changed = self.last_focused != Some(focused);

        if self.settings.liquid_glass && self.wallpaper_rx.is_none() {
            let need_probe = dirty
                || geom_changed
                || focus_changed
                || self.last_backdrop_key.is_none()
                || self.clean_wallpaper.is_none()
                || self.last_wp_check.is_none_or(|t| t.elapsed() >= Duration::from_millis(500));

            if need_probe {
                self.last_wp_check = Some(Instant::now());
                self.last_window_geom = Some(geom_i32);
                self.last_focused = Some(focused);

                let (has_behind, behind_sig) =
                    win_glass::behind_windows_signature(hwnd, geom.monitor_rect);

                let clean_sig = self.clean_wallpaper.as_ref().map(|w| w.signature.clone());
                let key_unchanged = clean_sig
                    .as_ref()
                    .is_some_and(|sig| {
                        self.last_backdrop_key.as_ref()
                            == Some(&(sig.clone(), mon_rect_i32, behind_sig))
                    });

                if !dirty && !has_behind && clean_sig.is_some() {
                    if self.clean_wp_uploaded_sig.as_ref() != clean_sig.as_ref()
                        && let Some(clean_wp) = self.clean_wallpaper.as_ref()
                    {
                        liquid_glass_gl::set_wallpaper(Arc::clone(clean_wp));
                        self.clean_wp_uploaded_sig = clean_sig.clone();
                    }
                    if let Some(sig) = clean_sig {
                        self.last_backdrop_key = Some((sig, mon_rect_i32, 0));
                    }
                } else if dirty
                    || self.clean_wallpaper.is_none()
                    || !key_unchanged
                    || geom_changed
                    || focus_changed
                {
                    let prev_clean = self.clean_wallpaper.clone();
                    let prev_sig = clean_sig;
                    let mon_rect = geom.monitor_rect;
                    let wake_ctx = ctx.clone();
                    let (tx, rx) = channel();
                    self.wallpaper_rx = Some(rx);
                    let _ = std::thread::Builder::new()
                        .name("tahoe-backdrop".to_owned())
                        .spawn(move || {
                            let base = if let Some(sig) = win_glass::current_wallpaper_signature() {
                                if prev_sig.as_ref() == Some(&sig) {
                                    prev_clean
                                } else {
                                    win_glass::load_wallpaper_rgba(sig).map(Arc::new)
                                }
                            } else {
                                prev_clean
                            };
                            if let Some(clean_wp) = base {
                                let key = (clean_wp.signature.clone(), mon_rect_i32, behind_sig);
                                let composed = if has_behind {
                                    Some(Arc::new(win_glass::compose_behind_window_backdrop(
                                        hwnd, mon_rect, &clean_wp,
                                    )))
                                } else {
                                    None
                                };
                                let _ = tx.send((clean_wp, composed, key));
                                wake_ctx.request_repaint();
                            }
                        });
                }
            }
        }
    }

    fn handle_shortcuts(&mut self, ctx: &Context) {
        // Shortcuts must not act on a page behind an open window.
        if ctx.memory(|memory| memory.top_modal_layer().is_some()) {
            return;
        }
        // Text fields have their own undo.
        let can_undo = matches!(self.current, Module::Library | Module::BulkRenamer)
            && !ctx.text_edit_focused();
        if can_undo && shortcuts::pressed(ctx, Command::Undo) {
            let last = self.library.as_ref().and_then(Library::last_rename).map(|batch| batch.id);
            if let Some(batch) = last {
                self.apply_action(Action::UndoRename(batch), ctx);
            }
        }
        if shortcuts::pressed(ctx, Command::NewProject) {
            self.apply_action(Action::NewProject, ctx);
        } else if shortcuts::pressed(ctx, Command::OpenProject) {
            self.apply_action(Action::ChooseProject, ctx);
        }
        let mut pages = Module::ALL.into_iter();
        if let Some(module) = pages.find(|page| shortcuts::pressed(ctx, Command::page(*page))) {
            self.navigate(module);
        }
        if shortcuts::pressed(ctx, Command::FlpPreview) {
            self.pages.flp_manager.set_view(ui::flp_manager::View::Folders);
            self.navigate(Module::FlpManager);
        }
        if ui::has_preview(self.current) && shortcuts::pressed(ctx, Command::Preview) {
            self.pages.toggle_preview(&mut self.settings.preview.open);
        }
        if !self.pages.flp_preview.is_preview_open()
            && self.pages.flp_manager.has_active_playback()
        {
            let kit_page = matches!(
                self.current,
                Module::Library | Module::AudioPreview | Module::FolderBuilder
            ) && self.library.is_some();
            let yield_to_kit =
                kit_page && !self.pages.flp_manager.is_actively_playing(&self.audio);
            if !yield_to_kit {
                if shortcuts::pressed(ctx, Command::PlayPause) {
                    self.pages.flp_manager.toggle_active_playback(
                        &mut self.audio,
                        &self.settings,
                        ctx,
                    );
                }
                if shortcuts::pressed(ctx, Command::Stop) {
                    self.pages.flp_manager.stop_active_playback(&mut self.audio);
                }
            }
        }
        if shortcuts::pressed(ctx, Command::Sidebar) {
            self.settings.sidebar_collapsed = !self.settings.sidebar_collapsed;
        }
    }

    fn remember_window(&mut self, ctx: &Context) {
        let zoom = ctx.zoom_factor();
        ctx.input(|input| {
            let viewport = input.viewport();
            if viewport.minimized == Some(true) {
                return;
            }
            let maximized = viewport.maximized.unwrap_or(false);
            self.settings.window.maximized = maximized;
            // Keep the restored size while maximized. Sizes are stored without
            // the interface scale, which is how the window is created.
            if !maximized && let Some(rect) = viewport.inner_rect {
                self.settings.window.width = (rect.width() * zoom).round();
                self.settings.window.height = (rect.height() * zoom).round();
            }
        });
    }

    fn save_when_settled(&mut self, ctx: &Context) {
        if self.settings == self.saved {
            self.pending = None;
            return;
        }
        match &self.pending {
            Some((seen, since)) if *seen == self.settings => {
                let elapsed = since.elapsed();
                if elapsed >= SAVE_DELAY {
                    self.save_now();
                } else {
                    ctx.request_repaint_after(SAVE_DELAY - elapsed);
                }
            }
            _ => {
                self.pending = Some((self.settings.clone(), Instant::now()));
                ctx.request_repaint_after(SAVE_DELAY);
            }
        }
    }

    fn save_now(&mut self) {
        if let Err(error) = self.settings.save(&self.paths.settings_file) {
            tracing::error!(%error, "settings not saved");
            self.report(format!("Your {error}"));
        }
        // Also on failure: retry on the next change, not on every frame.
        self.saved = self.settings.clone();
        self.pending = None;
    }

    fn apply_action(&mut self, action: Action, ctx: &Context) {
        match action {
            Action::Navigate(module) => self.navigate(module),
            Action::ResetSettings => {
                self.settings = Settings {
                    window: self.settings.window.clone(),
                    last_page: self.current,
                    open_project: self.settings.open_project.take(),
                    recent_projects: std::mem::take(&mut self.settings.recent_projects),
                    nfo: NfoSettings {
                        icons: std::mem::take(&mut self.settings.nfo.icons),
                        ..NfoSettings::default()
                    },
                    ..Settings::default()
                };
                self.audio.set_volume(self.settings.audio.volume);
            }
            Action::Copy(samples) => self.copy(samples),
            Action::Paste => self.paste(ctx),
            Action::Report(message) => self.report(message),
            Action::NewProject => {
                if self.can_switch_project() {
                    self.new_project(Vec::new());
                }
            }
            Action::ChooseProject => {
                if self.can_switch_project() {
                    self.pick = Some(Pick::Project);
                }
            }
            Action::OpenProject(file) => {
                if self.can_switch_project() {
                    self.open_project(&file, ctx);
                }
            }
            Action::CloseProject => {
                if self.can_switch_project() {
                    self.close_project();
                }
            }
            Action::ChooseKit => {
                if self.can_switch_project() {
                    self.pick = Some(Pick::Kit);
                }
            }
            Action::SaveKit => self.compare_kit(ctx),
            Action::ToggleLiveSync => {
                self.settings.live_kit_sync = !self.settings.live_kit_sync;
                self.live_sync_paused = None;
                self.live_sync_at = None;
                if self.settings.live_kit_sync
                    && let Some(library) = &self.library
                    && library.edited().is_some()
                    && core::kit_edit::pending(library) > 0
                {
                    self.live_sync_rev = Some(library.revision());
                    self.live_sync_at = Some(Instant::now());
                }
            }
            Action::SyncKitNow => {
                self.live_sync_at = None;
                self.live_sync_paused = None;
                self.start_live_sync(ctx);
            }
            Action::ChooseNfo(folder) => self.pick = Some(Pick::OpenNfo(folder)),
            Action::SaveNfo { name, text } => self.pick = Some(Pick::SaveNfo { name, text }),
            Action::ChooseFiles => self.pick = Some(Pick::SampleFiles),
            Action::ChooseFolders => self.pick = Some(Pick::SampleFolders),
            Action::ChooseImages(purpose) => {
                let start = self.settings.images.folder.clone();
                self.pick = Some(Pick::Images(purpose, start));
            }
            Action::ChooseImageFolder => {
                self.pick = Some(Pick::ImageFolder(self.settings.images.folder.clone()));
            }
            Action::AssignImages(images) => {
                if let Some(library) = &self.library
                    && let Err(problem) = self.pages.images.assign(library, images, ctx)
                {
                    self.report(problem);
                }
            }
            Action::CropImage(folders) => {
                if let Some(library) = &self.library {
                    self.pages.images.start_crop(library, &folders);
                }
            }
            Action::ChooseCover => self.pages.images.choose_cover(),
            Action::OpenImages(folder) => {
                if let Some(library) = &self.library {
                    self.pages.images.select(library, folder);
                }
                self.navigate(Module::ImageManager);
            }
            Action::OpenRenamer(scope) => {
                self.pages.open_renamer(scope);
                self.navigate(Module::BulkRenamer);
            }
            Action::Rename(changes) => self.start_rename(changes, None, ctx),
            Action::UndoRename(batch) => self.ask_undo(batch),
            Action::ChooseExportFolder => {
                let own = self
                    .library
                    .as_ref()
                    .and_then(|library| library.export_options().destination.clone());
                let start = own.unwrap_or_else(|| self.default_export_folder());
                self.pick = Some(Pick::ExportFolder(start));
            }
            Action::ChooseDefaultExportFolder => {
                self.pick = Some(Pick::DefaultExportFolder(self.default_export_folder()));
            }
            Action::Export(work) => self.start_export(*work, ctx),
            Action::ChooseFlpFolders => self.pick = Some(Pick::FlpFolders),
            Action::ChooseFlpFile => self.pick = Some(Pick::FlpFile),
            Action::PreviewFlp(path) => self.preview_flp(path, ctx),
            Action::ExportFlpMidiZip { name, flp_path } => {
                self.pick = Some(Pick::SaveFlpMidiZip { name, flp_path });
            }
            Action::DragFlpFile(path) => {
                if self.system_output {
                    let _ = ui::dnd::start_external_file_drag(&[path]);
                }
                self.pages.flp_preview.mark_drag_finished();
                ctx.request_repaint();
            }
            Action::ChooseFlpOrganizerRoot => self.pick = Some(Pick::FlpOrganizerRoot),
            Action::ChooseFlpOrganizerInbox => self.pick = Some(Pick::FlpOrganizerInbox),
            Action::ChooseFlpOrganizerExclude => {
                let start = self.pages.flp_organizer.root_dir().map(Path::to_path_buf);
                self.pick = Some(Pick::FlpOrganizerExclude(start));
            }
            Action::ChooseGlobalProjectFolders => self.pick = Some(Pick::GlobalProjectFolders),
            Action::ChooseGlobalSampleFolders => self.pick = Some(Pick::GlobalSampleFolders),
            Action::ChooseProjectAudio(project_path) => {
                self.pick = Some(Pick::ProjectAudio(project_path));
            }
            Action::ChooseProjectFolders => self.pick = Some(Pick::ProjectFolders),
            Action::ChooseFlpSearchFolder => self.pick = Some(Pick::FlpSearchFolder),
            Action::ImportFlpSamples(paths) => {
                if !paths.is_empty() {
                    self.offer_import(paths);
                }
            }
            Action::OpenBackups => self.backups_ui.open(),
            Action::ChooseBackupFolder => {
                self.pick = Some(Pick::BackupFolder(self.default_backup_folder()));
            }
            Action::BackupProject { include_referenced } => {
                self.start_project_backup(include_referenced, ctx);
            }
            Action::BackupKit(folder) => self.start_kit_backup(folder, ctx),
            Action::ChooseBackupKitFolder => self.pick = Some(Pick::BackupKitFolder),
            Action::BackupSettings => self.start_settings_backup(ctx),
            Action::ChooseRestoreProject => {
                if self.can_switch_project() {
                    self.pick = Some(Pick::RestoreProjectBackup(self.default_backup_folder()));
                }
            }
            Action::ChooseRestoreSettings => {
                self.pick = Some(Pick::RestoreSettingsBackup(self.default_backup_folder()));
            }
            Action::CheckForUpdates => self.updater.start_check(ctx),
            Action::DownloadAndInstallUpdate(info) => {
                self.updater.start_download_and_apply(info, ctx);
            }
            Action::CancelUpdateDownload => self.updater.cancel(),
            Action::DownloadSfProFonts => self.sf_fonts.start(ctx),
            Action::ReloadFonts => {
                self.font = fonts::install(
                    ctx,
                    &fonts::places(&self.paths.fonts_dir),
                    &self.settings.ui_font,
                );
            }
            Action::OpenOnboarding => self.onboarding_open = true,
            Action::OpenExternalUrl(url) => crate::utils::updater::open_url(&url),
        }
    }

    fn default_backup_folder(&self) -> PathBuf {
        self.settings.backup_folder.clone().unwrap_or_else(|| self.paths.backups_dir.clone())
    }

    pub fn start_project_backup(&mut self, include_referenced: bool, ctx: &Context) {
        if self.backup.is_some() {
            self.report("A backup or restore is already running.");
            return;
        }
        let Some(library) = &self.library else {
            self.report("Open a project first to back it up.");
            return;
        };
        let dest_dir = self.default_backup_folder();
        match backup::prepare_project_backup(library, dest_dir, include_referenced) {
            Ok(work) => self.spawn_backup(BackupTask::Project(work), "Backing up project…", ctx),
            Err(err) => {
                tracing::error!(%err, "project backup could not be prepared");
                self.report(format!("Project backup failed: {err}"));
            }
        }
    }

    pub fn start_kit_backup(&mut self, kit_dir: PathBuf, ctx: &Context) {
        if self.backup.is_some() {
            self.report("A backup or restore is already running.");
            return;
        }
        let dest_dir = self.default_backup_folder();
        self.spawn_backup(BackupTask::KitFolder { kit_dir, dest_dir }, "Backing up drumkit…", ctx);
    }

    pub fn start_settings_backup(&mut self, ctx: &Context) {
        if self.backup.is_some() {
            self.report("A backup or restore is already running.");
            return;
        }
        self.save_now();
        let dest_dir = self.default_backup_folder();
        self.spawn_backup(
            BackupTask::SettingsAndTemplates { paths: self.paths.clone(), dest_dir },
            "Backing up settings & templates…",
            ctx,
        );
    }

    pub fn start_restore_project(&mut self, archive: PathBuf, ctx: &Context) {
        if !self.can_switch_project() {
            return;
        }
        let target_parent = self.paths.projects_dir.clone();
        self.spawn_backup(
            BackupTask::RestoreProject { archive, target_parent, relink_bundled_references: false },
            "Restoring project backup…",
            ctx,
        );
    }

    pub fn start_restore_settings(&mut self, archive: PathBuf, ctx: &Context) {
        if self.backup.is_some() {
            self.report("A backup or restore is already running.");
            return;
        }
        self.spawn_backup(
            BackupTask::RestoreSettingsAndTemplates { archive, paths: self.paths.clone() },
            "Restoring settings & templates…",
            ctx,
        );
    }

    fn spawn_backup(&mut self, task: BackupTask, label: &str, ctx: &Context) {
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match BackupJob::start(task, wake) {
            Ok(job) => {
                self.backup = Some(RunningBackup {
                    job,
                    progress: Progress::default(),
                    label: label.to_owned(),
                });
            }
            Err(err) => {
                tracing::error!(%err, "backup worker could not start");
                self.report(format!("Could not start backup: {err}"));
            }
        }
    }

    fn poll_backup(&mut self, ctx: &Context) {
        let Some(running) = &mut self.backup else {
            return;
        };
        let mut finished = None;
        loop {
            match running.job.events.try_recv() {
                Ok(BackupEvent::Progress { done, total, current }) => {
                    running.progress.done = done;
                    running.progress.total = Some(total);
                    running.progress.current = current;
                }
                Ok(BackupEvent::Finished(result)) => {
                    finished = Some(result);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished =
                        Some(Err(BackupError::Invalid("backup stopped unexpectedly".to_owned())));
                    break;
                }
            }
        }
        if let Some(outcome) = finished {
            if let Some(mut running) = self.backup.take() {
                running.job.join();
            }
            match outcome {
                Ok(BackupOutcome::Created(done)) => {
                    let mut msg = format!(
                        "{} backup saved to {} ({} files).",
                        done.kind.label(),
                        done.archive.display(),
                        done.files_written
                    );
                    if !done.skipped_missing.is_empty() {
                        msg.push_str(&format!(
                            " {} missing external file(s) were skipped.",
                            done.skipped_missing.len()
                        ));
                    }
                    self.report(msg);
                }
                Ok(BackupOutcome::Restored(RestoreDone::Project {
                    project_file,
                    files_restored,
                    relinked_samples,
                    ..
                })) => {
                    self.open_project(&project_file, ctx);
                    let extra = if relinked_samples > 0 {
                        format!(" Relinked {relinked_samples} bundled sample(s).")
                    } else {
                        String::new()
                    };
                    self.report(format!(
                        "Restored project backup ({files_restored} files).{extra}"
                    ));
                }
                Ok(BackupOutcome::Restored(RestoreDone::SettingsAndTemplates {
                    files_restored,
                    settings_restored,
                })) => {
                    if settings_restored {
                        let reloaded = Settings::load(&self.paths.settings_file);
                        self.settings = reloaded.settings;
                        self.saved = self.settings.clone();
                        self.audio.set_volume(self.settings.audio.volume);
                    }
                    self.report(format!("Restored settings & templates ({files_restored} files)."));
                }
                Err(BackupError::Cancelled) => {
                    self.report("Backup cancelled. No partial file was left behind.");
                }
                Err(err) => {
                    tracing::error!(%err, "backup failed");
                    self.report(format!("Backup failed: {err}"));
                }
            }
        }
    }

    fn finish_backup(&mut self, ctx: &Context) {
        if let Some(running) = &mut self.backup {
            running.job.cancel();
            running.job.join();
            self.poll_backup(ctx);
        }
    }

    /// An import writes to the open project, so that project has to stay open.
    fn can_switch_project(&mut self) -> bool {
        if self.import.is_some() {
            self.report("An import is running. Wait for it to finish, or cancel it first.");
            return false;
        }
        if self.rename.is_some() {
            self.report("Files are being renamed. Try again when that is done.");
            return false;
        }
        if self.export.is_some() {
            self.report("A kit is being exported. Wait for it to finish, or cancel it first.");
            return false;
        }
        if self.kit.is_some() {
            self.report("A drumkit is being read or saved. Try again when that is done.");
            return false;
        }
        if self.backup.is_some() {
            self.report("A backup or restore is running. Try again when that is done.");
            return false;
        }
        if self.pages.images.is_importing() {
            self.report("Images are being added. Try again when that is done.");
            return false;
        }
        true
    }

    fn new_project(&mut self, sources: Vec<PathBuf>) {
        let form = NewProject::new(self.paths.projects_dir.clone(), sources);
        self.dialog = Some(Dialog::New(form));
    }

    fn open_project(&mut self, file: &Path, ctx: &Context) {
        if self.library.as_ref().is_some_and(|library| library.file() == file) {
            return;
        }
        match Library::open(file) {
            Ok(library) => self.set_project(library, ctx),
            Err(error) => {
                tracing::error!(%error, file = %file.display(), "project not opened");
                if !file.exists() {
                    self.settings.forget_project(file);
                }
                self.report(format!("The project was not opened: {error}."));
            }
        }
    }

    /// Opens the folder of a drumkit to edit it. Nothing in it changes.
    pub fn edit_kit(&mut self, folder: PathBuf, ctx: &Context) {
        if !self.can_switch_project() {
            return;
        }
        // The project of this kit can only be open once.
        if let Some(library) = &self.library
            && library.edited().is_some_and(|edited| kit_edit::is_same(&edited.folder, &folder))
        {
            self.before = Some(library.file());
            self.close_project();
        }
        let categories = self.settings.default_categories.clone();
        let job = kit_edit::Job::open(folder, self.paths.projects_dir.clone(), categories, ctx);
        self.start_kit_job(job);
    }

    /// Finds out what a save would change, and asks then.
    fn compare_kit(&mut self, ctx: &Context) {
        if !self.can_switch_project() {
            return;
        }
        let Some(library) = &self.library else { return };
        match core::kit_edit::snapshot(library) {
            Ok(snapshot) => {
                let job = kit_edit::Job::compare(snapshot, ctx);
                self.start_kit_job(job);
            }
            Err(error) => self.kit_failed("The drumkit was not saved", &error),
        }
    }

    /// Runs a quiet background Live Sync pass on the edited drumkit folder.
    fn start_live_sync(&mut self, ctx: &Context) {
        if self.import.is_some()
            || self.rename.is_some()
            || self.export.is_some()
            || self.kit.is_some()
            || self.backup.is_some()
            || self.saving.is_some()
            || self.pages.images.is_importing()
        {
            return;
        }
        let Some(library) = &self.library else { return };
        if library.edited().is_none() {
            return;
        }
        match core::kit_edit::snapshot(library) {
            Ok(snapshot) => {
                self.live_sync_rev = Some(library.revision());
                match kit_edit::Job::live_sync(snapshot, ctx) {
                    Ok(job) => self.kit = Some(job),
                    Err(error) => {
                        tracing::error!(%error, "live sync did not start");
                        self.report(format!("Live sync could not start: {error}"));
                    }
                }
            }
            Err(error) => self.kit_failed("Live sync paused", &error),
        }
    }

    /// Arms and triggers debounced Live Sync after edits settle (never mid-drag or mid-typing).
    fn schedule_live_sync(&mut self, ctx: &Context) {
        if !self.settings.live_kit_sync || self.live_sync_paused.is_some() {
            self.live_sync_at = None;
            return;
        }
        let busy = self.import.is_some()
            || self.rename.is_some()
            || self.export.is_some()
            || self.kit.is_some()
            || self.backup.is_some()
            || self.saving.is_some()
            || self.pages.images.is_importing()
            || ctx.memory(|m| m.top_modal_layer().is_some());
        if busy {
            return;
        }
        let Some(library) = &self.library else {
            self.live_sync_at = None;
            return;
        };
        if library.edited().is_none() {
            self.live_sync_at = None;
            return;
        }
        let rev = library.revision();
        let pending = core::kit_edit::pending(library);
        let interacting = ctx.input(|i| i.pointer.any_down()) || ctx.text_edit_focused();

        if pending > 0 && self.live_sync_rev != Some(rev) {
            self.live_sync_rev = Some(rev);
            self.live_sync_at = Some(Instant::now() + LIVE_SYNC_DEBOUNCE);
        } else if pending == 0 {
            self.live_sync_rev = Some(rev);
            self.live_sync_at = None;
        }

        if interacting {
            if self.live_sync_at.is_some() {
                self.live_sync_at = Some(Instant::now() + LIVE_SYNC_DEBOUNCE);
            }
            return;
        }

        if let Some(when) = self.live_sync_at {
            let now = Instant::now();
            if now >= when {
                self.live_sync_at = None;
                self.start_live_sync(ctx);
            } else {
                ctx.request_repaint_after(when.saturating_duration_since(now));
            }
        }
    }

    fn start_kit_job(&mut self, job: std::io::Result<kit_edit::Job>) {
        match job {
            Ok(job) => {
                self.notice = None;
                self.kit = Some(job);
            }
            Err(error) => {
                tracing::error!(%error, "the work on a kit folder did not start");
                self.report(format!("This could not be started: {error}"));
            }
        }
    }

    fn kit_failed(&mut self, what: &str, error: &core::kit_edit::KitError) {
        tracing::error!(%error, what);
        self.report(format!("{what}: {}.", error.to_string().trim_end_matches('.')));
    }

    fn poll_kit(&mut self, ctx: &Context) {
        use core::kit_edit::KitError;
        use kit_edit::Finished;
        let Some(finished) = self.kit.as_mut().and_then(kit_edit::Job::poll) else { return };
        self.kit = None;
        let before = self.before.take();
        match finished {
            Finished::Opened(Ok(opened)) => {
                self.set_project(opened.library, ctx);
                self.navigate(Module::Kit);
                if !opened.notes.is_empty() {
                    self.report(opened.notes.join(" "));
                }
                return;
            }
            Finished::Opened(Err(KitError::Cancelled)) => self.report("Nothing was opened."),
            Finished::Opened(Err(error)) => self.kit_failed("The drumkit was not opened", &error),
            Finished::Compared(Ok(compared)) => {
                let (snapshot, changes) = *compared;
                let Some(library) = &self.library else { return };
                let Some(edited) = library.edited() else { return };
                if changes.is_empty() && !changes.blocked() {
                    self.report("There is nothing to save. The drumkit folder is up to date.");
                } else {
                    let kit = edited.folder.clone();
                    self.saving = Some(kit_edit::Confirm { kit, snapshot, changes });
                }
            }
            Finished::Saved(Ok(saved)) => {
                self.live_sync_paused = None;
                let Some(library) = &mut self.library else { return };
                let stored = core::kit_edit::finish(library, &saved);
                self.live_sync_rev = Some(library.revision());
                self.report(kit_edit::summary(&saved));
                if let Err(error) = stored {
                    self.kit_failed("The drumkit was saved, but the project was not", &error);
                }
            }
            Finished::Saved(Err(KitError::Cancelled)) => {
                self.report("Saving was cancelled. Nothing in the drumkit folder has changed.");
            }
            Finished::LiveSynced(Ok(core::kit_edit::LiveSyncOutcome::UpToDate)) => {
                self.live_sync_rev = self.library.as_ref().map(Library::revision);
            }
            Finished::LiveSynced(Ok(core::kit_edit::LiveSyncOutcome::Saved(saved))) => {
                self.live_sync_paused = None;
                let Some(library) = &mut self.library else { return };
                let stored = core::kit_edit::finish(library, &saved);
                self.live_sync_rev = Some(library.revision());
                // Retain the first session-start backup plus at most one rolling pre-sync backup
                // inside the project's own backups directory.
                if let Some(backup) = &saved.backup {
                    let backups_root = library.folder().join("backups");
                    if self.live_session_backup.is_none() {
                        self.live_session_backup = Some(backup.clone());
                    } else if let Some(prev) = self.live_rolling_backup.replace(backup.clone())
                        && self.live_session_backup.as_ref() != Some(&prev)
                        && prev.parent() == Some(backups_root.as_path())
                    {
                        let _ = std::fs::remove_dir_all(&prev);
                    }
                }
                if !saved.notes.is_empty() {
                    self.report(saved.notes.join(" "));
                }
                if let Err(error) = stored {
                    self.kit_failed("The drumkit was synced, but the project was not", &error);
                }
            }
            Finished::LiveSynced(Ok(core::kit_edit::LiveSyncOutcome::Conflict(compared))) => {
                let (snapshot, changes) = *compared;
                self.live_sync_paused = Some(LivePause::Conflict);
                if let Some(edited) = self.library.as_ref().and_then(Library::edited) {
                    self.saving =
                        Some(kit_edit::Confirm { kit: edited.folder.clone(), snapshot, changes });
                }
                self.report(
                    "Live sync paused: files in the drumkit changed outside EssentialKit. Review changes before saving.",
                );
            }
            Finished::LiveSynced(Ok(core::kit_edit::LiveSyncOutcome::NeedsReview(compared))) => {
                let (snapshot, changes) = *compared;
                self.live_sync_paused = Some(LivePause::NeedsReview);
                if let Some(edited) = self.library.as_ref().and_then(Library::edited) {
                    self.saving =
                        Some(kit_edit::Confirm { kit: edited.folder.clone(), snapshot, changes });
                }
            }
            Finished::LiveSynced(Err(KitError::Cancelled)) => {}
            Finished::LiveSynced(Err(error)) => {
                self.live_sync_paused = Some(LivePause::NeedsReview);
                self.kit_failed("Live sync paused", &error);
            }
            Finished::Compared(Err(error)) | Finished::Saved(Err(error)) => {
                self.kit_failed("The drumkit was not saved", &error);
            }
            Finished::Broken => {
                self.report("This stopped unexpectedly. The log has more details.");
            }
        }
        if let Some(file) = before
            && self.library.is_none()
        {
            let notice = self.notice.take();
            self.open_project(&file, ctx);
            self.notice = notice.or(self.notice.take());
        }
    }

    fn ask_save(&mut self, ctx: &Context, palette: theme::Palette) {
        let Some(asking) = self.saving.take() else { return };
        match kit_edit::confirm(&asking, ctx, palette) {
            Some(kit_edit::Answer::Save) => {
                if self.can_switch_project() {
                    let job = kit_edit::Job::save(asking.snapshot, asking.changes, ctx);
                    self.start_kit_job(job);
                }
            }
            Some(kit_edit::Answer::Close) => {}
            None => self.saving = Some(asking),
        }
    }

    fn set_project(&mut self, mut library: Library, ctx: &Context) {
        if let Some(text) = core::kit_edit::recover(&mut library) {
            self.report(text);
        }
        self.saving = None;
        self.live_sync_at = None;
        self.live_sync_paused = None;
        self.live_session_backup = None;
        self.live_rolling_backup = None;
        self.live_sync_rev = Some(library.revision());
        if let Some(report) = library.take_recovered() {
            self.report(format!(
                "RUMBLE was closed during a rename. It is sorted out now: {} renamed, {} kept the old name.",
                report.renamed,
                report.failed.len()
            ));
        }
        // Samples of different projects can have the same number.
        self.audio.player.clear();
        self.settings.project_opened(library.file());
        self.check_missing(&library, ctx);
        self.library = Some(library);
    }

    fn close_project(&mut self) {
        self.audio.player.clear();
        self.library = None;
        self.missing_check = None;
        self.live_sync_at = None;
        self.live_sync_rev = None;
        self.live_sync_paused = None;
        self.live_session_backup = None;
        self.live_rolling_backup = None;
        self.settings.open_project = None;
    }

    fn check_missing(&mut self, library: &Library, ctx: &Context) {
        self.audio.waveforms.retry_failed();
        let paths: Vec<_> =
            library.samples().iter().map(|sample| (sample.id, library.path_of(sample))).collect();
        let (sender, receiver) = channel();
        let ctx = ctx.clone();
        let check = move || {
            let missing =
                paths.into_iter().filter(|(_, path)| !path.exists()).map(|(id, _)| id).collect();
            // Fails only when the project was closed in the meantime.
            let _ = sender.send(missing);
            ctx.request_repaint();
        };
        match std::thread::Builder::new().name("missing files".to_owned()).spawn(check) {
            Ok(_) => self.missing_check = Some(receiver),
            Err(error) => tracing::error!(%error, "missing files were not checked"),
        }
    }

    /// Reads an `.nfo` file into a folder, or into the kit for `None`.
    pub fn import_nfo(&mut self, folder: Option<i64>, file: PathBuf) {
        self.pages.import_nfo(folder, file);
        self.navigate(Module::NfoEditor);
    }

    /// Copies images into the open project.
    pub fn add_images(&mut self, sources: Vec<PathBuf>, purpose: ImageUse, ctx: &Context) {
        let Some(library) = &self.library else { return };
        let limit = self.settings.images.max_side;
        if let Err(problem) = self.pages.images.import(library, sources, purpose, limit, ctx) {
            self.report(problem);
        }
    }

    fn poll_images(&mut self) {
        if let Some(library) = &mut self.library
            && let Some(report) = self.pages.poll_images(library)
        {
            self.show_report(report);
        }
    }

    /// Puts the files of samples on the clipboard. They can be pasted here or
    /// in any other program.
    fn copy(&mut self, mut samples: HashSet<i64>) {
        let Some(library) = &self.library else { return };
        let mut files = Vec::new();
        samples.retain(|&id| {
            let path = library.sample(id).map(|sample| library.path_of(sample));
            let path = path.filter(|path| path.exists());
            files.extend(path.clone());
            path.is_some()
        });
        files.sort();
        if files.is_empty() {
            self.report("Nothing was copied, because the files are not there any more.");
            return;
        }
        if let Err(error) = self.clipboard.set_files(&files) {
            tracing::error!(%error, "samples not copied");
            self.report(format!("The samples were not copied: {error}"));
            return;
        }
        let project = library.folder().to_path_buf();
        // Read back, because the system may write the paths in another way.
        self.copied = Some(Copied { project, samples, files: self.clipboard.files() });
    }

    /// Pastes samples that were copied here into the page, and imports
    /// everything else.
    pub fn paste(&mut self, ctx: &Context) {
        let asking = matches!(self.dialog, Some(Dialog::Import(_) | Dialog::New(_)));
        if !asking && ctx.memory(|memory| memory.top_modal_layer().is_some()) {
            return;
        }
        let files = self.clipboard.files();
        if files.is_empty() {
            self.report_paste("There is nothing to paste. Copy samples or folders first.");
            return;
        }
        if let (Some(copied), Some(library)) = (&self.copied, &self.library)
            && copied.files == files
            && copied.project == library.folder()
        {
            let samples: HashSet<i64> =
                copied.samples.iter().copied().filter(|id| library.sample(*id).is_some()).collect();
            if !samples.is_empty() {
                if !asking {
                    self.pasted = Some(samples);
                    ctx.request_repaint();
                }
                return;
            }
        }
        if self.notice.as_ref().is_some_and(|notice| notice.paste) {
            self.notice = None;
        }
        self.add_files(files, ctx);
    }

    /// Takes files that were dropped or pasted.
    fn add_files(&mut self, files: Vec<PathBuf>, ctx: &Context) {
        // On its page, images are for the kit. The rest are samples as ever.
        let for_kit = self.current == Module::ImageManager && self.library.is_some();
        let (images, samples): (Vec<_>, Vec<_>) =
            files.into_iter().partition(|path| for_kit && image_engine::has_image_extension(path));
        if !images.is_empty() {
            self.add_images(images, ImageUse::Keep, ctx);
        }
        self.offer_import(samples);
    }

    /// Asks how to import `sources`, after making sure there is a project.
    pub fn offer_import(&mut self, sources: Vec<PathBuf>) {
        if sources.is_empty() {
            return;
        }
        if self.import.is_some() {
            self.report("An import is already running. Add these when it has finished.");
            return;
        }
        if self.kit.is_some() {
            self.report("A drumkit is being read or saved. Add these when that is done.");
            return;
        }
        if self.rename.is_some() {
            self.report("Files are being renamed. Add these when that is done.");
            return;
        }
        if self.export.is_some() {
            self.report("A kit is being exported. Add these when that is done.");
            return;
        }
        match &mut self.dialog {
            // More files for a window that is already asking.
            Some(
                Dialog::Import(ImportForm { sources: waiting, .. })
                | Dialog::New(NewProject { sources: waiting, .. }),
            ) => waiting.extend(sources),
            _ if self.library.is_none() => self.new_project(sources),
            _ => self.ask_import(sources),
        }
    }

    fn ask_import(&mut self, sources: Vec<PathBuf>) {
        let options = self.settings.import.clone();
        self.dialog = Some(Dialog::Import(ImportForm { sources, options }));
    }

    fn start_import(&mut self, form: ImportForm, ctx: &Context) {
        let Some(library) = &self.library else { return };
        let request = ImportRequest {
            sources: form.sources,
            mode: form.options.mode,
            keep_folders: form.options.keep_folders,
            project_folder: library.folder().to_path_buf(),
            known: library.source_keys(),
        };
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match ImportJob::start(request, wake) {
            Ok(job) => {
                let suggest = form.options.suggest_categories;
                self.notice = None;
                self.import = Some(RunningImport { job, progress: Progress::default(), suggest });
                self.navigate(Module::Library);
            }
            Err(error) => {
                tracing::error!(%error, "import not started");
                self.report(format!("The import could not be started: {error}"));
            }
        }
    }

    /// Takes in whatever the importer has produced since the last frame.
    fn poll_import(&mut self) {
        while let Some(running) = &mut self.import {
            match running.job.events.try_recv() {
                Ok(ImportEvent::Scanning { found }) => running.progress.done = found,
                Ok(ImportEvent::Progress { done, total, current }) => {
                    running.progress = Progress { done, total: Some(total), current };
                }
                Ok(ImportEvent::Samples(samples)) => {
                    let Some(library) = &mut self.library else { continue };
                    if let Err(error) = library.add_samples(samples, running.suggest) {
                        tracing::error!(%error, "imported samples were not stored");
                        self.import = None;
                        self.report(format!("The import stopped: {error}."));
                    }
                }
                Ok(ImportEvent::Finished(report)) => {
                    self.import = None;
                    self.show_report(Report::of_import(report));
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.import = None;
                    self.report("The import stopped unexpectedly. The log has more details.");
                }
            }
        }
    }

    fn show_report(&mut self, report: Report) {
        let text = report.summary.clone();
        self.notice = Some(Notice {
            text,
            playback: false,
            paste: false,
            report: (!report.rows.is_empty()).then_some(report),
        });
    }

    fn start_rename(&mut self, changes: Vec<NameChange>, undoes: Option<i64>, ctx: &Context) {
        if !self.can_switch_project() || changes.is_empty() {
            return;
        }
        let Some(library) = &mut self.library else { return };
        let work = match library.begin_rename(changes, undoes) {
            Ok(work) => work,
            Err(error) => return self.rename_failed(&error),
        };
        let undo = undoes.is_some();
        if work.moves.is_empty() {
            // Only names in the project change, so there is nothing to wait for.
            let result = library.finish_rename(work.batch, Vec::new());
            return self.rename_done(result, undo, ctx);
        }
        // Paths are about to change under it. It runs again afterwards.
        self.missing_check = None;
        let progress = Progress { total: Some(work.moves.len()), ..Progress::default() };
        let batch = work.batch;
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match RenameJob::start(work, wake) {
            Ok(job) => self.rename = Some(RunningRename { job, progress, undo }),
            Err(error) => {
                tracing::error!(%error, "rename not started");
                // No file was touched, so the batch is stored as such.
                let result = library.finish_rename(batch, Vec::new());
                self.rename_done(result, undo, ctx);
            }
        }
    }

    fn poll_rename(&mut self, ctx: &Context) {
        while let Some(running) = &mut self.rename {
            match running.job.events.try_recv() {
                Ok(RenameEvent::Progress { done, total }) => {
                    running.progress.done = done;
                    running.progress.total = Some(total);
                }
                Ok(RenameEvent::Finished(outcomes)) => {
                    let (batch, undo) = (running.job.batch, running.undo);
                    self.rename = None;
                    if let Some(library) = &mut self.library {
                        let result = library.finish_rename(batch, outcomes);
                        self.rename_done(result, undo, ctx);
                    }
                }
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.rename = None;
                    self.report(
                        "Renaming stopped unexpectedly. Close the project and open it again to sort out the files.",
                    );
                }
            }
        }
    }

    fn default_export_folder(&self) -> PathBuf {
        self.settings.export_folder.clone().unwrap_or_else(|| self.paths.exports_dir.clone())
    }

    fn start_export(&mut self, work: ExportWork, ctx: &Context) {
        if !self.can_switch_project() {
            return;
        }
        let wake = {
            let ctx = ctx.clone();
            move || ctx.request_repaint()
        };
        match ExportJob::start(work, wake) {
            Ok(job) => {
                self.notice = None;
                self.export = Some(RunningExport { job, progress: Progress::default() });
            }
            Err(error) => {
                tracing::error!(%error, "export not started");
                self.report(format!("The export could not be started: {error}"));
            }
        }
    }

    fn poll_export(&mut self) {
        while let Some(running) = &mut self.export {
            let result = match running.job.events.try_recv() {
                Ok(ExportEvent::Progress { done, total, current }) => {
                    running.progress = Progress { done, total: Some(total), current };
                    continue;
                }
                Ok(ExportEvent::Finished(result)) => Some(result),
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => None,
            };
            self.export = None;
            match result {
                Some(Ok(done)) => {
                    self.show_report(Report::of_export(&done));
                    if done.folder.is_some()
                        && let Some(library) = &mut self.library
                        && let Err(error) = library.mark_applied()
                    {
                        tracing::error!(%error, "the applied looks were not stored");
                    }
                    self.pages.export_finished(Some(done));
                    continue;
                }
                Some(Err(ExportError::Cancelled)) => {
                    self.report("Export cancelled. Nothing was written.");
                }
                Some(Err(error)) => {
                    tracing::error!(%error, "kit not exported");
                    let unchanged = match error {
                        ExportError::NotRestored { .. } => "",
                        _ => " Nothing in the destination has changed.",
                    };
                    self.report(format!("The kit was not exported. {error}.{unchanged}"));
                }
                None => {
                    self.report("The export stopped unexpectedly. The log has more details.");
                }
            }
            self.pages.export_finished(None);
        }
    }

    /// Stops a running export, which cleans up after itself.
    fn finish_export(&mut self) {
        if let Some(running) = &mut self.export {
            running.job.cancel();
            running.job.join();
            self.poll_export();
        }
    }

    fn rename_done(
        &mut self,
        result: Result<RenameReport, LibraryError>,
        undo: bool,
        ctx: &Context,
    ) {
        match result {
            Ok(report) => self.show_report(Report::of_rename(report, undo)),
            Err(error) => self.rename_failed(&error),
        }
        if let Some(library) = self.library.take() {
            self.check_missing(&library, ctx);
            self.library = Some(library);
        }
    }

    fn rename_failed(&mut self, error: &LibraryError) {
        tracing::error!(%error, "rename not stored");
        self.report(format!("The rename was not completed: {error}."));
    }

    fn ask_undo(&mut self, batch: i64) {
        if !self.can_switch_project() {
            return;
        }
        let Some(library) = &self.library else { return };
        match library.undo_changes(batch) {
            Ok((changes, left)) => {
                let references: HashSet<i64> = library
                    .samples()
                    .iter()
                    .filter(|sample| matches!(sample.info.location, Location::Reference(_)))
                    .map(|sample| sample.id)
                    .collect();
                let originals = changes
                    .iter()
                    .filter(|change| change.path.is_some() && references.contains(&change.sample))
                    .count();
                self.dialog = Some(Dialog::Undo(UndoForm { batch, changes, left, originals }));
            }
            Err(error) => self.rename_failed(&error),
        }
    }

    /// Writes a copy of an `.nfo` file where the user asked for it.
    fn save_nfo(&mut self, file: &Path, text: &str) {
        match filesystem::write_atomic(file, text.as_bytes()) {
            Ok(()) => self.report(format!("Saved {}.", file.display())),
            Err(error) => {
                tracing::error!(%error, file = %file.display(), "NFO file not saved");
                self.report(format!("The NFO file was not saved: {error}."));
            }
        }
    }

    /// Stores folder settings once the user has stopped changing them.
    fn store_nfos(&mut self, ctx: &Context) {
        let Some(library) = &mut self.library else { return };
        match library.store_nfos(false) {
            Ok(Some(wait)) => ctx.request_repaint_after(wait),
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, "folder settings were not stored");
                self.report(format!("Your NFO settings were not saved: {error}."));
            }
        }
    }

    /// Stores naming rules once the user has stopped changing them.
    fn store_naming(&mut self, ctx: &Context) {
        let Some(library) = &mut self.library else { return };
        match library.store_naming(false) {
            Ok(Some(wait)) => ctx.request_repaint_after(wait),
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, "naming rules were not stored");
                self.report(format!("Your naming rules were not saved: {error}."));
            }
        }
        let Some(library) = &mut self.library else { return };
        match library.store_export(false) {
            Ok(Some(wait)) => ctx.request_repaint_after(wait),
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, "export options were not stored");
                self.report(format!("Your export options were not saved: {error}."));
            }
        }
    }

    /// Stores what the Manager keeps track of, once the user has stopped
    /// changing it.
    fn store_projects(&mut self, ctx: &Context) {
        match self.pages.flp_manager.store(false) {
            Ok(Some(wait)) => ctx.request_repaint_after(wait),
            Ok(None) => {}
            Err(error) => {
                tracing::error!(%error, "project notes were not stored");
                self.report(format!(
                    "Your project notes were not saved: {error}. The app will try again."
                ));
                ctx.request_repaint();
            }
        }
    }

    fn poll_audio(&mut self, ctx: &Context) {
        self.audio.poll(ctx, self.library.as_ref());
        let Some(id) = self.audio.player.sample() else { return };
        if id < 0 {
            // Negative IDs are Scanner previews of files outside the open project.
            if let Some(error) = self.audio.player.take_error() {
                let text = format!("Sample can't be played: {error}.");
                self.notice = Some(Notice { text, playback: true, paste: false, report: None });
            } else if self.audio.player.status() == Status::Playing
                && self.notice.as_ref().is_some_and(|notice| notice.playback)
            {
                self.notice = None;
            }
            return;
        }
        let sample = self.library.as_ref().and_then(|library| library.sample(id));
        let Some(sample) = sample else { return self.audio.player.clear() };
        if let Some(error) = self.audio.player.take_error() {
            let name = sample.info.name.clone();
            let text = format!("{name} can't be played: {error}.");
            self.notice = Some(Notice { text, playback: true, paste: false, report: None });
        } else if self.audio.player.status() == Status::Playing
            && self.notice.as_ref().is_some_and(|notice| notice.playback)
        {
            self.notice = None;
        }
    }

    fn poll_background(&mut self, ctx: &Context) {
        self.poll_audio(ctx);
        self.poll_import();
        self.poll_images();
        self.poll_rename(ctx);
        self.poll_export();
        self.poll_kit(ctx);
        self.poll_backup(ctx);
        if self.pages.flp_scanner.poll(self.settings.flp_scanner.min_projects)
            && let Some(data_dir) = self.paths.flp_manager_file.parent()
        {
            let bank = core::flp_synth::fallback_sample_bank();
            bank.save(&data_dir.join("fallback-samples.toml"));
        }
        self.pages.flp_preview.poll(&mut self.audio);
        if self.pages.flp_preview.take_sync_dirty() {
            self.sync_preview_to_manager();
        }
        self.pages.flp_organizer.poll();
        self.pages.flp_manager.poll();
        self.pages.flp_manager.poll_playback(&mut self.audio);
        if self.updater.poll(ctx) {
            if self.settings != self.saved {
                self.save_now();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        for cmd in self.smtc.drain_commands() {
            use crate::utils::smtc::SmtcCommand;
            match cmd {
                SmtcCommand::Play => {
                    if self.pages.flp_preview.is_preview_open() {
                        self.pages.flp_preview.set_active_playing(true, &mut self.audio);
                    } else {
                        self.pages.flp_manager.set_active_playing(
                            true,
                            &mut self.audio,
                            &self.settings,
                            ctx,
                        );
                    }
                }
                SmtcCommand::Pause => {
                    if self.pages.flp_preview.is_preview_open() {
                        self.pages.flp_preview.set_active_playing(false, &mut self.audio);
                    } else {
                        self.pages.flp_manager.set_active_playing(
                            false,
                            &mut self.audio,
                            &self.settings,
                            ctx,
                        );
                    }
                }
                SmtcCommand::Stop => {
                    self.pages.flp_manager.stop_active_playback(&mut self.audio);
                }
                SmtcCommand::Next => {
                    if self.pages.flp_preview.is_preview_open() {
                        self.pages.flp_preview.request_step(1);
                    } else {
                        self.pages.flp_manager.step_active_playback(
                            1,
                            &mut self.audio,
                            &self.settings,
                            ctx,
                        );
                    }
                }
                SmtcCommand::Previous => {
                    if self.pages.flp_preview.is_preview_open() {
                        self.pages.flp_preview.request_step(-1);
                    } else {
                        self.pages.flp_manager.step_active_playback(
                            -1,
                            &mut self.audio,
                            &self.settings,
                            ctx,
                        );
                    }
                }
            }
        }
        if let Some((path, title, artist, album)) = self.pages.flp_manager.active_media_meta() {
            let playing = self.pages.flp_manager.is_actively_playing(&self.audio);
            self.smtc.update_metadata(Some(&path), &title, &artist, &album);
            self.smtc.update_playback_status(playing, true);
        } else {
            self.smtc.update_playback_status(false, false);
        }
        if let Some(check) = &self.missing_check {
            match check.try_recv() {
                Ok(missing) => {
                    if let Some(library) = &mut self.library {
                        library.set_missing(missing);
                    }
                    self.missing_check = None;
                }
                Err(TryRecvError::Disconnected) => self.missing_check = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some((pick, paths)) = self.picker.poll() {
            match (pick, paths.first()) {
                (_, None) => {}
                (Pick::SampleFiles | Pick::SampleFolders, _) => self.offer_import(paths),
                (Pick::Images(purpose, _), _) => self.add_images(paths, purpose, ctx),
                (Pick::Project, Some(file)) => {
                    self.apply_action(Action::OpenProject(file.clone()), ctx);
                }
                (Pick::Kit, Some(folder)) => self.edit_kit(folder.clone(), ctx),
                (Pick::ExportFolder(_), Some(folder)) => {
                    if let Some(library) = &mut self.library {
                        let mut options = library.export_options().clone();
                        options.destination = Some(folder.clone());
                        library.set_export_options(options);
                    }
                }
                (Pick::ImageFolder(_), Some(folder)) => {
                    self.settings.images.folder = Some(folder.clone());
                }
                (Pick::DefaultExportFolder(_), Some(folder)) => {
                    self.settings.export_folder = Some(folder.clone());
                }
                (Pick::OpenNfo(folder), Some(file)) => {
                    self.import_nfo(folder, file.clone());
                }
                (Pick::SaveNfo { text, .. }, Some(file)) => self.save_nfo(file, &text),
                (Pick::ProjectLocation(_), Some(folder)) => {
                    if let Some(Dialog::New(form)) = &mut self.dialog {
                        form.location = folder.clone();
                        form.error = None;
                    }
                }
                (Pick::FlpFolders, _) => {
                    for dir in paths {
                        if dir.is_dir()
                            && !self.settings.flp_scanner.flp_dirs.iter().any(|d| d == &dir)
                        {
                            self.settings.flp_scanner.flp_dirs.push(dir);
                        }
                    }
                }
                (Pick::FlpFile, Some(file)) => self.preview_flp(file.clone(), ctx),
                (Pick::SaveFlpMidiZip { flp_path, .. }, Some(dest)) => {
                    let res = if let Some(loaded) = self.pages.flp_preview.loaded_project()
                        && loaded.project.path == flp_path
                    {
                        core::flp_midi::export_project_midi_zip(&loaded.project, dest)
                    } else {
                        core::flp_midi::export_flp_path_midi_zip(&flp_path, dest)
                    };
                    match res {
                        Ok(done) => {
                            let fname = done
                                .archive
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("MIDI.zip");
                            self.report(format!(
                                "Exported {} MIDI files ({} channels, {} patterns) to {fname}.",
                                done.midi_files_written, done.channel_files, done.pattern_files
                            ));
                        }
                        Err(err) => self.report(format!("MIDI export failed: {err}")),
                    }
                }
                (Pick::FlpOrganizerRoot, Some(folder)) => {
                    self.pages.flp_organizer.set_root_dir(folder.clone());
                }
                (Pick::FlpOrganizerInbox, Some(folder)) => {
                    self.pages.flp_organizer.set_inbox_dir(folder.clone());
                }
                (Pick::FlpOrganizerExclude(_), Some(folder)) => {
                    self.pages.flp_organizer.exclude_dir(folder.clone());
                }
                (Pick::GlobalProjectFolders, _) => {
                    for dir in paths {
                        if dir.is_dir()
                            && !self.settings.global_project_folders.iter().any(|d| d == &dir)
                        {
                            self.settings.global_project_folders.push(dir);
                        }
                    }
                    self.pages.flp_manager.rescan_with_settings(&self.settings, ctx);
                }
                (Pick::GlobalSampleFolders, _) => {
                    for dir in paths {
                        if dir.is_dir()
                            && !self.settings.global_sample_folders.iter().any(|d| d == &dir)
                        {
                            self.settings.global_sample_folders.push(dir);
                        }
                    }
                    core::flp_synth::invalidate_resolver_cache();
                }
                (Pick::ProjectAudio(project_path), Some(audio_path)) => {
                    self.pages.flp_manager.link_audio(&project_path, audio_path.clone());
                }
                (Pick::ProjectFolders, _) => {
                    self.pages.flp_manager.add_folders(paths, &mut self.settings, ctx);
                }
                (Pick::FlpSearchFolder, Some(folder)) => {
                    if folder.is_dir()
                        && !self.settings.flp_scanner.search_dirs.iter().any(|d| d == folder)
                    {
                        self.settings.flp_scanner.search_dirs.push(folder.clone());
                        core::flp_synth::invalidate_resolver_cache();
                    }
                }
                (Pick::BackupFolder(_), Some(folder)) => {
                    self.settings.backup_folder = Some(folder.clone());
                }
                (Pick::BackupKitFolder, Some(folder)) => {
                    self.start_kit_backup(folder.clone(), ctx);
                }
                (Pick::RestoreProjectBackup(_), Some(file)) => {
                    self.start_restore_project(file.clone(), ctx);
                }
                (Pick::RestoreSettingsBackup(_), Some(file)) => {
                    self.start_restore_settings(file.clone(), ctx);
                }
            }
        }
    }

    fn accept_drops(&mut self, ctx: &Context, palette: theme::Palette) {
        let (dropped, hovered) = ctx.input(|input| {
            let dropped: Vec<PathBuf> =
                input.raw.dropped_files.iter().map(|file| file.path().to_path_buf()).collect();
            let hovered = input.raw.hovered_files.iter().map(|file| file.path.clone());
            (dropped, hovered.map(Option::unwrap_or_default).collect::<Vec<_>>())
        });
        let spots = drop_spots::all(ctx);
        let only_images = |files: &[PathBuf]| {
            !files.is_empty() && files.iter().all(|file| image_engine::has_image_extension(file))
        };
        let spot = drop_spots::pointer(ctx)
            .and_then(|at| spots.iter().find(|(rect, _)| rect.contains(at)).copied());
        let only_flps = |files: &[PathBuf]| {
            !files.is_empty()
                && files.iter().all(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("flp"))
                })
        };
        if only_flps(&dropped) {
            if let Some(first) = dropped.into_iter().next() {
                self.preview_flp(first, ctx);
            }
        } else if self.current == Module::FlpScanner
            && !dropped.is_empty()
            && dropped.iter().all(|p| p.is_dir())
        {
            for dir in dropped {
                if !self.settings.flp_scanner.flp_dirs.iter().any(|d| d == &dir) {
                    self.settings.flp_scanner.flp_dirs.push(dir);
                }
            }
        } else if self.current == Module::FlpManager
            && !dropped.is_empty()
            && dropped.iter().all(|p| p.is_dir())
        {
            self.pages.flp_manager.add_folders(dropped, &mut self.settings, ctx);
        } else if self.library.is_some() && !spots.is_empty() && only_images(&dropped) {
            if let Some((_, folder)) = spot {
                self.add_images(dropped, ImageUse::Folder(folder), ctx);
            } else {
                self.add_images(dropped, ImageUse::Keep, ctx);
                // So that it is clear where they went.
                self.navigate(Module::ImageManager);
            }
        } else {
            self.add_files(dropped, ctx);
        }
        if self.library.is_some() && !spots.is_empty() && only_images(&hovered) {
            // The page stays in sight, to aim at a folder.
            let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("drop_image")));
            let area = spot.map_or(ctx.content_rect().shrink(6.0), |(rect, _)| rect);
            let stroke = Stroke::new(2.0, palette.accent);
            painter.rect_stroke(area, 8.0, stroke, StrokeKind::Inside);
            // Nothing says when the pointer moves.
            ctx.request_repaint();
        } else if !hovered.is_empty() {
            let area = ctx.content_rect();
            let mut painter =
                ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("drop_files")));
            painter.multiply_opacity(motion::appear(ctx, Id::unique("drop_shown"), 0.18));
            painter.rect_filled(area, 0.0, palette.background.gamma_multiply(0.85));
            painter.rect_stroke(
                area.shrink(12.0),
                20.0,
                Stroke::new(2.0, palette.accent),
                StrokeKind::Inside,
            );
            let text = "Drop to import";
            let center = area.center();
            painter.text(center, Align2::CENTER_CENTER, text, theme::strong(24.0), palette.text);
            // The beat runs for as long as the files hang over the window.
            let along = if motion::enabled(ctx) {
                ctx.request_repaint();
                (ctx.input(|input| input.time) / 1.6).fract() as f32
            } else {
                1.0
            };
            glass::steps(&painter, palette, center + egui::vec2(0.0, 44.0), along);
        }
    }

    fn show_onboarding(&mut self, ctx: &Context, palette: theme::Palette) {
        if !self.onboarding_open {
            return;
        }
        let sf_installed =
            fonts::is_sf_pro_installed(&fonts::places(&self.paths.fonts_dir));
        let sf = self.sf_font_status.clone();
        let mut close = false;
        let mut start_dl = false;
        let modal = ui::widgets::dialog("onboarding", palette).show(ctx, |ui| {
            ui.set_width(480.0);
            ui.heading(egui::RichText::new("Welcome to EssentialKit").color(palette.text));
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Optional setup for Apple-style SF Pro typography used across the UI.",
                )
                .color(palette.muted),
            );
            ui.add_space(12.0);
            ui::widgets::card(ui, palette, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(egui::RichText::new("Apple SF Pro Fonts").color(palette.text));
                    ui.add_space(6.0);
                    let (badge, col) = if sf_installed {
                        ("Installed", palette.live)
                    } else {
                        ("Not installed", palette.warning)
                    };
                    ui.label(egui::RichText::new(badge).small().color(col));
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new("Source:")
                            .small()
                            .color(palette.muted),
                    );
                    if ui.link("github.com/barracudagouda/San-Francisco-Pro-Fonts ↗").clicked() {
                        crate::utils::updater::open_url(fonts::SF_PRO_REPO_URL);
                    }
                });
                ui.add_space(8.0);
                let btn_label = if sf.running {
                    "Downloading…"
                } else if sf_installed {
                    "Reinstall SF Pro"
                } else {
                    "Download SF Pro"
                };
                if ui
                    .add_enabled(!sf.running, egui::Button::new(btn_label))
                    .clicked()
                {
                    start_dl = true;
                }
                if sf.running {
                    ui.add_space(6.0);
                    let total = sf.total.max(1) as f32;
                    let frac = (sf.done as f32 / total).clamp(0.0, 1.0);
                    let text = format!(
                        "Downloading ({}/{}): {}",
                        (sf.done + 1).min(sf.total),
                        sf.total,
                        sf.current_file
                    );
                    theme::progress_bar(ui, palette, frac, &text, ui.available_width());
                } else if let Some((ref msg, is_err)) = sf.message {
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(msg).small().color(if is_err {
                            palette.error
                        } else {
                            palette.live
                        }),
                    );
                }
            });
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui::widgets::primary_button(ui, palette, "Get Started").clicked() {
                    close = true;
                }
            });
        });
        if start_dl {
            self.sf_fonts.start(ctx);
        }
        if close || modal.should_close() {
            self.onboarding_open = false;
            self.settings.onboarding_completed = true;
        }
    }

    fn show_dialog(&mut self, ctx: &Context, palette: theme::Palette) {
        let Some(mut dialog) = self.dialog.take() else { return };
        match (project::show(&mut dialog, ctx, palette), dialog) {
            (Some(Outcome::Close), _) => {}
            (Some(Outcome::Create), Dialog::New(mut form)) => {
                let categories = &self.settings.default_categories;
                match Library::create(&form.location, &form.name, categories) {
                    Ok(library) => {
                        self.set_project(library, ctx);
                        if form.sources.is_empty() {
                            self.navigate(Module::Library);
                        } else {
                            self.ask_import(form.sources);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "project not created");
                        form.error = Some(project::explain(&error));
                        self.dialog = Some(Dialog::New(form));
                    }
                }
            }
            (Some(Outcome::Import), Dialog::Import(form)) => self.start_import(form, ctx),
            (Some(Outcome::Undo), Dialog::Undo(form)) => {
                self.start_rename(form.changes, Some(form.batch), ctx);
            }
            (outcome, dialog) => {
                if let (Some(Outcome::ChooseLocation), Dialog::New(form)) = (outcome, &dialog) {
                    self.pick = Some(Pick::ProjectLocation(form.location.clone()));
                }
                self.dialog = Some(dialog);
            }
        }
    }

    fn notice_bar(&mut self, ui: &mut Ui, palette: theme::Palette) {
        let Some(notice) = self.notice.take() else { return };
        let mut keep = true;
        let mut details = false;
        glass::bar(ui, palette, Panel::top("notice"), |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(&notice.text);
                if notice.report.is_some() {
                    details = ui.button("Show details").clicked();
                }
                keep = !ui.button("Dismiss").clicked();
            });
        });
        if details && let Some(report) = &notice.report {
            self.dialog = Some(Dialog::Report(report.clone()));
        }
        if keep {
            self.notice = Some(notice);
        }
    }

    fn import_bar(&mut self, ui: &mut Ui, palette: theme::Palette) {
        if let Some(running) = &self.import
            && project::progress_bar(ui, palette, &running.progress, running.job.is_cancelling())
        {
            running.job.cancel();
        }
        if let Some(job) = &self.kit
            && !job.is_silent()
        {
            job.bar(ui, palette);
        }
        if let Some(running) = &self.rename {
            project::rename_bar(ui, palette, &running.progress);
        }
        if let Some(running) = &self.export
            && project::export_bar(ui, palette, &running.progress, running.job.is_cancelling())
        {
            running.job.cancel();
        }
        if let Some(running) = &self.backup {
            let mut cancel = false;
            glass::bar(ui, palette, Panel::top("backup_progress"), |ui| {
                ui.horizontal(|ui| {
                    let total = running.progress.total.unwrap_or(0);
                    let frac =
                        if total == 0 { 0.0 } else { running.progress.done as f32 / total as f32 };
                    let text = if running.progress.current.is_empty() {
                        running.label.clone()
                    } else {
                        format!(
                            "{} ({}/{}) {}",
                            running.label, running.progress.done, total, running.progress.current
                        )
                    };
                    let width = (ui.available_width() - 90.0).max(120.0);
                    theme::progress_bar(ui, palette, frac, &text, width);
                    if ui
                        .add_enabled(!running.job.is_cancelling(), egui::Button::new("Cancel"))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
            if cancel {
                running.job.cancel();
            }
        }
    }

    /// Lets a running rename finish, so that no file is left half way.
    fn finish_rename(&mut self, ctx: &Context) {
        if let Some(running) = &mut self.rename {
            running.job.join();
            self.poll_rename(ctx);
        }
    }

    /// Stops a running import and stores what it had finished.
    fn finish_import(&mut self) {
        if let Some(running) = &mut self.import {
            running.job.cancel();
            running.job.join();
            self.poll_import();
        }
    }

    /// Draws one frame. Separate from [`crate::ui::d3d11_backend::D3d11App`] so tests can run it
    /// without a window.
    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        self.poll_background(&ctx);
        self.sf_font_status = self.sf_fonts.snapshot();
        if self.sf_font_status.running {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
        if self.sf_fonts.take_needs_reload() {
            self.font = fonts::install(
                &ctx,
                &fonts::places(&self.paths.fonts_dir),
                &self.settings.ui_font,
            );
            self.report("Installed Apple SF Pro fonts.");
        }
        if self.applied_shortcuts.as_ref() != Some(&self.settings.shortcuts) {
            shortcuts::install(&ctx, &self.settings.shortcuts);
            self.applied_shortcuts = Some(self.settings.shortcuts.clone());
        }
        self.handle_shortcuts(&ctx);
        let palette = theme::Palette::of(self.settings.theme);
        glass::backdrop(ui, palette, self.current as usize, self.audio.level());

        let mut actions = Vec::new();
        let live_sync = self.live_sync_state();
        if let Some(module) =
            sidebar::show(ui, palette, &mut self.settings, self.current, &self.audio)
        {
            self.navigate(module);
        }
        self.notice_bar(ui, palette);
        self.import_bar(ui, palette);

        let mut pasted = self.pasted.take();
        let pasting = pasted.is_some();
        if !self.pages.flp_preview.is_preview_open()
            && self.pages.flp_manager.has_active_playback()
        {
            let mut bar_cx = PageContext {
                palette,
                paths: &self.paths,
                font: &self.font,
                settings: &mut self.settings,
                library: self.library.as_mut(),
                busy: self.import.is_some()
                    || self.rename.is_some()
                    || self.export.is_some()
                    || self.kit.is_some()
                    || self.backup.is_some(),
                live_sync,
                update_status: &self.updater.status,
                sf_font_status: &self.sf_font_status,
                templates: &self.templates,
                folder_templates: &self.folder_templates,
                nfo_templates: &self.nfo_templates,
                kit_templates: &self.kit_templates,
                audio: &mut self.audio,
                actions: &mut actions,
                pasted: &mut pasted,
            };
            ui::flp_manager::show_global_playbar(
                &mut self.pages.flp_manager,
                false,
                ui,
                &mut bar_cx,
            );
        }
        // A new page rises into place. Its height stays the same.
        let arrived = motion::page(&ctx, self.current);
        let below = ((1.0 - arrived) * 16.0).round() as i8;
        let mut margin = theme::PAGE_MARGIN;
        margin.top += below;
        margin.bottom -= below;
        let frame = Frame::new().inner_margin(margin);
        CentralPanel::default().frame(frame).show(ui, |ui| {
            ui.multiply_opacity(arrived);
            // Ids are scoped per page so scroll positions do not leak between them.
            ui.push_id(self.current, |ui| {
                let mut cx = PageContext {
                    palette,
                    paths: &self.paths,
                    font: &self.font,
                    settings: &mut self.settings,
                    library: self.library.as_mut(),
                    busy: self.import.is_some()
                        || self.rename.is_some()
                        || self.export.is_some()
                        || self.kit.is_some()
                        || self.backup.is_some(),
                    live_sync,
                    update_status: &self.updater.status,
                sf_font_status: &self.sf_font_status,
                    templates: &self.templates,
                    folder_templates: &self.folder_templates,
                    nfo_templates: &self.nfo_templates,
                    kit_templates: &self.kit_templates,
                    audio: &mut self.audio,
                    actions: &mut actions,
                    pasted: &mut pasted,
                };
                ui::show_page(self.current, &mut self.pages, ui, &mut cx);
            });
        });
        if let Some(library) = &mut self.library {
            self.pages.images.windows(ui, palette, library, &mut actions);
        }
        if pasting && self.notice.as_ref().is_some_and(|notice| notice.paste) {
            self.notice = None;
        }
        if pasted.is_some() {
            self.report_paste(match self.current {
                Module::FolderBuilder => {
                    "Select a folder of the kit first, then paste the samples into it."
                }
                _ => {
                    "These samples are in the library already. Open a category here, or a folder \
                     in the Folder Builder, and paste them there."
                }
            });
        }
        for action in actions {
            self.apply_action(action, &ctx);
        }
        // The preview is drawn before the page that changes the kit.
        if let Some(library) = &self.library
            && self.pages.preview_is_behind(library)
        {
            ctx.request_repaint();
        }
        let mut backup_actions = Vec::new();
        backups::show(
            &mut self.backups_ui,
            &ctx,
            backups::BackupView {
                palette,
                paths: &self.paths,
                settings: &self.settings,
                library: self.library.as_ref(),
                busy: self.import.is_some()
                    || self.rename.is_some()
                    || self.export.is_some()
                    || self.kit.is_some()
                    || self.backup.is_some(),
            },
            &mut backup_actions,
        );
        for action in backup_actions {
            self.apply_action(action, &ctx);
        }
        self.show_dialog(&ctx, palette);
        self.show_onboarding(&ctx, palette);
        self.ask_save(&ctx, palette);
        self.accept_drops(&ctx, palette);
        self.apply_look(&ctx);
        self.remember_window(&ctx);
        self.save_when_settled(&ctx);
        self.store_naming(&ctx);
        self.store_nfos(&ctx);
        self.store_projects(&ctx);
        self.schedule_live_sync(&ctx);
    }
}

impl crate::ui::d3d11_backend::D3d11App for RumbleApp {
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        let typing = ctx.text_edit_focused();
        if clipboard::translate(&mut input.events, &mut self.clipboard, typing) {
            self.paste(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut crate::ui::d3d11_backend::D3d11Frame<'_>) {
        self.sync_native_glass(ui.ctx(), frame);
        self.draw(ui);
        if let Some(pick) = self.pick.take() {
            self.picker.open(pick, frame, ui.ctx());
        }
    }

    fn on_exit(&mut self) {
        self.pages.flp_scanner.stop();
        self.pages.flp_organizer.stop();
        self.pages.flp_manager.stop();
        if let Err(error) = self.pages.flp_manager.store(true) {
            tracing::error!(%error, "project notes were not stored");
        }
        self.finish_backup(&Context::default());
        self.finish_import();
        self.finish_export();
        if let Some(job) = &mut self.kit {
            job.stop();
            self.poll_kit(&Context::default());
        }
        self.pages.images.stop_import();
        self.poll_images();
        self.finish_rename(&Context::default());
        if self.settings != self.saved {
            self.save_now();
        }
    }
}
