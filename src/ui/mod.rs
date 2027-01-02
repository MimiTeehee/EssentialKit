//! Everything drawn on screen. Pages hold no business logic: they read state
//! from [`PageContext`] and report what the user asked for through it.

pub mod backups;
pub mod clipboard;
pub mod dnd;
pub mod flp_manager;
pub mod flp_organizer;
pub mod flp_preview;
pub mod flp_scanner;
mod folder_builder;
pub mod fonts;
pub mod glass;
pub mod icon_font;
pub mod icons;
pub mod liquid_glass_gl;
pub mod motion;
pub mod picker;
pub mod player;
pub mod project;
pub mod sf_svg;
pub mod sidebar;
pub mod theme;
pub mod widgets;
pub mod win_glass;

mod audio_preview;
mod audio_trim;
mod bulk_folders;
pub mod cover;
pub mod d3d11_backend;
mod dashboard;
pub mod drop_spots;
mod duplicates;
mod export;
mod folder_colors;
mod folder_templates;
mod icon_browser;
mod image_crop;
pub mod image_icons;
mod image_layouts;
mod image_manager;
mod image_previews;
pub mod kit_edit;
mod kit_screen;
mod kit_templates;
mod library;
mod nfo_editor;
mod nfo_preview;
mod nfo_templates;
mod preview_handles;
mod renamer;
mod rule_editor;
mod settings;
pub mod shortcuts;
mod style_panel;
mod templates;

use std::{collections::HashSet, path::PathBuf};

use egui::Ui;

use crate::{
    config::{AppPaths, Settings},
    core::{
        export_engine::{Done, ExportWork},
        folder_engine::FolderTemplate,
        kit_template::KitTemplate,
        library::{Library, NameChange},
        module::Module,
        naming_engine::Template,
        nfo_engine::NfoTemplate,
        rename_plan::Scope,
        template_engine::TemplateStore,
    },
};
pub use image_manager::{ImageUse, Uses};
pub use nfo_preview::is_beside as has_preview;
use player::Audio;
use project::Report;
use theme::Palette;

/// Something a page asks the application shell to do after drawing.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Navigate(Module),
    ResetSettings,
    NewProject,
    /// Ask which project to open.
    ChooseProject,
    OpenProject(PathBuf),
    CloseProject,
    /// Ask for the folder of a drumkit to edit.
    ChooseKit,
    /// Show what a save to the edited kit would change, and ask.
    SaveKit,
    /// Toggle automatic Live Sync for opened drumkit folders.
    ToggleLiveSync,
    /// Run a Live Sync pass immediately (skipping debounce).
    SyncKitNow,
    ChooseFiles,
    ChooseFolders,
    /// Ask for image files, and what they are for.
    ChooseImages(ImageUse),
    /// Copy images into the project and give each to these folders, to show it
    /// like this.
    AssignImages(Vec<(PathBuf, Uses)>),
    /// Ask where the window for choosing images starts.
    ChooseImageFolder,
    /// Open the crop window for the first of these folders that has an image. The
    /// result goes to all of them that show the same one. `None` is the kit.
    CropImage(Vec<Option<i64>>),
    /// Open the window to choose the kit's cover in.
    ChooseCover,
    /// Show the image of a folder, or of the kit.
    OpenImages(Option<i64>),
    /// Show the renamer with these samples in it.
    OpenRenamer(Scope),
    Rename(Vec<NameChange>),
    /// Ask whether to take back a rename.
    UndoRename(i64),
    ChooseExportFolder,
    ChooseDefaultExportFolder,
    Export(Box<ExportWork>),
    /// Ask for an `.nfo` file to read into a folder, or into the kit.
    ChooseNfo(Option<i64>),
    /// Ask where to write a copy of an `.nfo` file.
    SaveNfo {
        name: String,
        text: String,
    },
    /// Put the files of these samples on the clipboard.
    Copy(HashSet<i64>),
    /// Paste what is on the clipboard into the page.
    Paste,
    /// Show a problem to the user in the notice bar.
    Report(String),
    /// Add one or more `.flp` project folders to the Scanner.
    ChooseFlpFolders,
    /// Pick a single `.flp` project file to preview.
    ChooseFlpFile,
    /// Show the Manager and preview a specific `.flp` project immediately.
    PreviewFlp(PathBuf),
    /// Save an `.flp` project's MIDI tracks & patterns as a `.zip` archive.
    ExportFlpMidiZip {
        name: String,
        flp_path: PathBuf,
    },
    /// Start a native OS external file drag for an `.flp` project.
    DragFlpFile(PathBuf),
    /// Choose the root FLP folder for Organizer.
    ChooseFlpOrganizerRoot,
    /// Choose a separate inbox folder for Organizer.
    ChooseFlpOrganizerInbox,
    /// Pick an additional subfolder to exclude from Organizer.
    ChooseFlpOrganizerExclude,
    /// Add global project folders shared across Manager, Scanner, Organizer, and Folders view.
    ChooseGlobalProjectFolders,
    /// Add global sample/drumkit folders shared across Scanner and FLP Preview resolver.
    ChooseGlobalSampleFolders,
    /// Import a finished WAV/MP3/FLAC audio export and link it to the given project file path.
    ChooseProjectAudio(PathBuf),
    /// Add folders with projects of any DAW to the Manager.
    ChooseProjectFolders,
    /// Add an extra sample search folder to the Scanner.
    ChooseFlpSearchFolder,
    /// Import selected resolved samples from the Scanner into the project.
    ImportFlpSamples(Vec<PathBuf>),
    /// Open the Backups & Restore dialog.
    OpenBackups,
    /// Choose the default backup folder.
    ChooseBackupFolder,
    /// Back up the open project as a `.zip` archive.
    BackupProject {
        include_referenced: bool,
    },
    /// Back up a specific drumkit folder as a `.zip` archive.
    BackupKit(PathBuf),
    /// Pick any drumkit folder on disk to back up.
    ChooseBackupKitFolder,
    /// Back up settings & templates as a `.zip` archive.
    BackupSettings,
    /// Pick a project backup `.zip` to restore into a fresh folder.
    ChooseRestoreProject,
    /// Pick a settings & templates backup `.zip` to restore.
    ChooseRestoreSettings,
    /// Check GitHub Releases for a newer version of EssentialKit.
    CheckForUpdates,
    /// Download, verify, and apply the offered release update.
    DownloadAndInstallUpdate(crate::utils::updater::ReleaseInfo),
    /// Cancel an in-progress update download.
    CancelUpdateDownload,
    /// Download and install Apple SF Pro fonts from GitHub.
    DownloadSfProFonts,
    /// Reload UI fonts immediately after the user picks a different font.
    ReloadFonts,
    /// Re-open the first-run onboarding modal.
    OpenOnboarding,
    /// Open an external `https://` URL in the default browser.
    OpenExternalUrl(String),
}

/// What a page may read and change while it draws.
pub struct PageContext<'a> {
    pub palette: Palette,
    pub paths: &'a AppPaths,
    pub font: &'a fonts::Found,
    pub settings: &'a mut Settings,
    /// The open project, if there is one.
    pub library: Option<&'a mut Library>,
    /// An import, rename or export is running.
    pub busy: bool,
    /// Live Sync status for an opened drumkit folder.
    pub live_sync: kit_edit::LiveSyncState,
    /// Current state of the in-app GitHub Releases updater.
    pub update_status: &'a crate::utils::updater::UpdateStatus,
    /// Current state of the optional Apple SF Pro font download.
    pub sf_font_status: &'a fonts::SfFontDownloadStatus,
    pub templates: &'a TemplateStore<Template>,
    pub folder_templates: &'a TemplateStore<FolderTemplate>,
    pub nfo_templates: &'a TemplateStore<NfoTemplate>,
    pub kit_templates: &'a TemplateStore<KitTemplate>,
    pub audio: &'a mut Audio,
    pub actions: &'a mut Vec<Action>,
    /// Copied samples that are being pasted. A page that has a place for them
    /// takes them.
    pub pasted: &'a mut Option<HashSet<i64>>,
}

/// UI state that belongs to one page and is not worth saving.
#[derive(Default)]
pub struct PageState {
    pub dashboard: dashboard::State,
    pub flp_scanner: flp_scanner::State,
    pub flp_preview: flp_preview::State,
    pub flp_organizer: flp_organizer::State,
    pub flp_manager: flp_manager::State,
    library: library::State,
    renamer: renamer::State,
    audio_preview: audio_preview::State,
    folders: folder_builder::State,
    nfo: nfo_editor::State,
    pub images: image_manager::State,
    templates: templates::State,
    export: export::State,
    settings: settings::State,
    preview: nfo_preview::State,
    kit: kit_screen::State,
}

impl PageState {
    pub fn open_renamer(&mut self, scope: Scope) {
        self.renamer.open(scope);
    }

    /// `None` when the export did not work.
    pub fn export_finished(&mut self, done: Option<Done>) {
        self.export.finished(done);
    }

    /// Stores images that were copied since the last frame. Returns a report at
    /// the end if there is something to say.
    pub fn poll_images(&mut self, library: &mut Library) -> Option<Report> {
        let report = self.images.poll_import(library);
        let image = self.images.take_for_selection();
        image.and_then(|image| self.folders.give_image(library, image)).or(report)
    }

    /// Reads a file into a folder the next time the editor is drawn.
    pub fn import_nfo(&mut self, folder: Option<i64>, file: PathBuf) {
        self.nfo.offer_import(folder, file);
    }
}

pub fn show_page(module: Module, state: &mut PageState, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let top = ui.max_rect().top();
    if nfo_preview::dock(module, state, ui, cx) {
        return;
    }
    match module {
        Module::Dashboard => dashboard::show(
            &mut state.dashboard,
            &mut state.flp_manager,
            &mut state.flp_scanner,
            ui,
            cx,
        ),
        Module::FlpScanner => flp_scanner::show(&mut state.flp_scanner, ui, cx),
        Module::FlpOrganizer => flp_organizer::show(&mut state.flp_organizer, ui, cx),
        Module::FlpManager => {
            flp_manager::show(&mut state.flp_manager, &mut state.flp_preview, ui, cx);
        }
        Module::Kit => kit_screen::show(state, ui, cx),
        Module::Library => library::show(&mut state.library, ui, cx),
        Module::BulkRenamer => renamer::show(&mut state.renamer, ui, cx),
        Module::AudioPreview => {
            // It plays what the library shows, and shares its selection.
            audio_preview::show(&mut state.audio_preview, &mut state.library, ui, cx);
        }
        Module::FolderBuilder => {
            folder_builder::show(&mut state.folders, &mut state.images, ui, cx);
        }
        Module::ImageManager => image_manager::show(&mut state.images, ui, cx),
        Module::NfoEditor => {
            let library = cx.library.as_deref();
            let pictures = library.map(|library| state.images.pictures(library, ui.ctx()));
            nfo_editor::show(
                &mut state.nfo,
                &mut state.preview,
                &pictures.unwrap_or_default(),
                ui,
                cx,
            );
        }
        Module::Templates => {
            templates::show(&mut state.templates, &mut state.folders, &mut state.nfo, ui, cx);
        }
        Module::ExportStudio => export::show(&mut state.export, ui, cx),
        Module::Settings => settings::show(&mut state.settings, ui, cx),
    }
    nfo_preview::level(module, ui, top);
}
