//! The system's file and folder windows, run on their own thread so that the
//! app keeps drawing (and importing) while one is open.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, Sender, channel},
};

use egui::Context;
use rfd::FileDialog;

use super::ImageUse;
use crate::{
    core::{image_engine, nfo_engine},
    database::models::AudioFormat,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    SampleFiles,
    SampleFolders,
    /// Images, starting at this folder.
    Images(ImageUse, Option<PathBuf>),
    /// Where the window for images starts, starting at this folder.
    ImageFolder(Option<PathBuf>),
    Project,
    /// The folder of a drumkit to edit.
    Kit,
    /// Where to put a new project, starting at this folder.
    ProjectLocation(PathBuf),
    /// Where the open project exports to, starting at this folder.
    ExportFolder(PathBuf),
    /// The same for projects that have no place of their own.
    DefaultExportFolder(PathBuf),
    /// An `.nfo` file to read into this folder, or into the kit.
    OpenNfo(Option<i64>),
    /// Where to write a copy of this `.nfo` file.
    SaveNfo {
        name: String,
        text: String,
    },
    /// Folders containing `.flp` projects to scan.
    FlpFolders,
    /// Single `.flp` project file to preview.
    FlpFile,
    /// Save destination for an exported `.flp` MIDI `.zip` archive.
    SaveFlpMidiZip {
        name: String,
        flp_path: PathBuf,
    },
    /// Destination library root folder for Organizer.
    FlpOrganizerRoot,
    /// Separate inbox folder to sort into Organizer's root.
    FlpOrganizerInbox,
    /// Subfolder to exclude from Organizer scanning & moves.
    FlpOrganizerExclude(Option<PathBuf>),
    /// Global project folders shared across Manager, Scanner, Organizer, and Folders view.
    GlobalProjectFolders,
    /// Global sample/drumkit folders shared across Scanner and FLP Preview resolver.
    GlobalSampleFolders,
    /// Finished WAV/MP3/FLAC export to link to a project.
    ProjectAudio(PathBuf),
    /// Folders with projects of any DAW for the Manager.
    ProjectFolders,
    /// Extra sample/drum search folder for resolving moved `.flp` samples.
    FlpSearchFolder,
    /// Default destination folder for backup archives.
    BackupFolder(PathBuf),
    /// Any drumkit folder to back up as a `.zip`.
    BackupKitFolder,
    /// Project backup `.zip` to restore into a new project folder.
    RestoreProjectBackup(PathBuf),
    /// Settings & Templates backup `.zip` to restore.
    RestoreSettingsBackup(PathBuf),
}

#[derive(Debug)]
pub struct Picker {
    sender: Sender<(Pick, Vec<PathBuf>)>,
    results: Receiver<(Pick, Vec<PathBuf>)>,
    open: bool,
}

impl Default for Picker {
    fn default() -> Self {
        let (sender, results) = channel();
        Self { sender, results, open: false }
    }
}

impl Picker {
    /// Opens a window on top of `parent`. Ignored while another one is open.
    pub fn open(&mut self, pick: Pick, parent: &crate::ui::d3d11_backend::D3d11Frame<'_>, ctx: &Context) {
        if self.open {
            return;
        }
        let dialog = FileDialog::new().set_parent(parent);
        let (sender, ctx) = (self.sender.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("file picker".to_owned()).spawn(move || {
            let paths = show(dialog, &pick);
            // Fails only when the app has closed in the meantime.
            let _ = sender.send((pick, paths));
            ctx.request_repaint();
        });
        match spawned {
            Ok(_) => self.open = true,
            Err(error) => tracing::error!(%error, "the file window could not be opened"),
        }
    }

    /// What the user picked, once. Empty when they cancelled.
    pub fn poll(&mut self) -> Option<(Pick, Vec<PathBuf>)> {
        let result = self.results.try_recv().ok()?;
        self.open = false;
        Some(result)
    }
}

/// A folder that is gone is left to the system.
fn starting(dialog: FileDialog, folder: Option<&Path>) -> FileDialog {
    match folder.filter(|folder| folder.is_dir()) {
        Some(folder) => dialog.set_directory(folder),
        None => dialog,
    }
}

fn show(dialog: FileDialog, pick: &Pick) -> Vec<PathBuf> {
    match pick {
        Pick::SampleFiles => {
            let mut extensions = AudioFormat::EXTENSIONS.to_vec();
            extensions.push("zip");
            dialog
                .set_title("Import samples")
                .add_filter("Audio and ZIP files", &extensions)
                .add_filter("All files", &["*"])
                .pick_files()
                .unwrap_or_default()
        }
        Pick::SampleFolders => {
            dialog.set_title("Import folders").pick_folders().unwrap_or_default()
        }
        Pick::ImageFolder(start) => starting(dialog, start.as_deref())
            .set_title("Choose where your images are")
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::Images(purpose, start) => {
            let dialog = starting(dialog, start.as_deref())
                .set_title("Choose images")
                .add_filter("PNG and JPG images", &image_engine::EXTENSIONS);
            match purpose {
                ImageUse::Keep => dialog.pick_files().unwrap_or_default(),
                _ => dialog.pick_file().into_iter().collect(),
            }
        }
        Pick::Project => dialog
            .set_title("Open project")
            .add_filter("RUMBLE project", &["rumble"])
            .pick_file()
            .into_iter()
            .collect(),
        Pick::Kit => {
            dialog.set_title("Choose the folder of a drumkit").pick_folder().into_iter().collect()
        }
        Pick::ProjectLocation(start) => dialog
            .set_title("Choose where to keep the project")
            .set_directory(start)
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::ExportFolder(start) | Pick::DefaultExportFolder(start) => dialog
            .set_title("Choose where to put exported kits")
            .set_directory(start)
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::OpenNfo(_) => dialog
            .set_title("Import an NFO file")
            .add_filter("FL Studio NFO file", &[nfo_engine::EXTENSION])
            .pick_file()
            .into_iter()
            .collect(),
        Pick::SaveNfo { name, .. } => dialog
            .set_title("Save NFO file")
            .add_filter("FL Studio NFO file", &[nfo_engine::EXTENSION])
            .set_file_name(name)
            .save_file()
            .into_iter()
            .collect(),
        Pick::FlpFolders => dialog
            .set_title("Add FL Studio project folders (.flp)")
            .pick_folders()
            .unwrap_or_default(),
        Pick::FlpFile => dialog
            .set_title("Open FL Studio project (.flp) to preview")
            .add_filter("FL Studio Project", &["flp"])
            .pick_file()
            .into_iter()
            .collect(),
        Pick::SaveFlpMidiZip { name, .. } => dialog
            .set_title("Export project MIDI as ZIP")
            .add_filter("ZIP archive", &["zip"])
            .set_file_name(name)
            .save_file()
            .into_iter()
            .collect(),
        Pick::FlpOrganizerRoot => dialog
            .set_title("Choose FL Studio projects root folder to organize")
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::FlpOrganizerInbox => dialog
            .set_title("Choose inbox folder of unsorted .flp files")
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::FlpOrganizerExclude(start) => starting(dialog, start.as_deref())
            .set_title("Choose subfolder to exclude")
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::GlobalProjectFolders => dialog
            .set_title("Add global project folders")
            .pick_folders()
            .unwrap_or_default(),
        Pick::GlobalSampleFolders => dialog
            .set_title("Add global sample / drumkit folders")
            .pick_folders()
            .unwrap_or_default(),
        Pick::ProjectAudio(_) => dialog
            .set_title("Import finished audio export")
            .add_filter("Audio files", &["wav", "mp3", "flac", "ogg", "aiff", "aif"])
            .pick_file()
            .into_iter()
            .collect(),
        Pick::ProjectFolders => {
            dialog.set_title("Add project folders").pick_folders().unwrap_or_default()
        }
        Pick::FlpSearchFolder => {
            dialog.set_title("Add sample search folder").pick_folder().into_iter().collect()
        }
        Pick::BackupFolder(start) => starting(dialog, Some(start.as_path()))
            .set_title("Choose backup folder")
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::BackupKitFolder => dialog
            .set_title("Choose a drumkit folder to back up")
            .pick_folder()
            .into_iter()
            .collect(),
        Pick::RestoreProjectBackup(start) => starting(dialog, Some(start.as_path()))
            .set_title("Choose a project backup (.zip) to restore")
            .add_filter("EssentialKit backup", &["zip"])
            .pick_file()
            .into_iter()
            .collect(),
        Pick::RestoreSettingsBackup(start) => starting(dialog, Some(start.as_path()))
            .set_title("Choose a settings & templates backup (.zip) to restore")
            .add_filter("EssentialKit backup", &["zip"])
            .pick_file()
            .into_iter()
            .collect(),
    }
}
