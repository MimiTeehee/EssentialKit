use std::path::PathBuf;

use directories::{ProjectDirs, UserDirs};

/// Every location the application writes to on its own.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub settings_file: PathBuf,
    pub logs_dir: PathBuf,
    /// Where new projects go unless the user picks another folder.
    pub projects_dir: PathBuf,
    /// Where exported kits go unless the user picks another folder.
    pub exports_dir: PathBuf,
    /// Where manual project, kit, and settings backups go unless the user picks another folder.
    pub backups_dir: PathBuf,
    pub templates_dir: PathBuf,
    /// Where the user can put custom fonts.
    pub fonts_dir: PathBuf,
    /// Persistent undo journals for FLP Organizer batches.
    pub history_dir: PathBuf,
    /// What the user keeps track of in the FLP Manager.
    pub flp_manager_file: PathBuf,
    /// Waveforms that can be made again at any time.
    pub waveforms_dir: PathBuf,
}

impl AppPaths {
    /// On Windows: `%APPDATA%\EssentialKit\config`, `%APPDATA%\EssentialKit\data\templates`,
    /// `%APPDATA%\EssentialKit\data\flp-manager.toml`,
    /// `%LOCALAPPDATA%\EssentialKit\data\logs` and `waveforms`, and
    /// `Documents\EssentialKit Projects`, `Documents\EssentialKit Kits`,
    /// `Documents\EssentialKit Backups`.
    /// Falls back to an `EssentialKit-data` folder in the working directory if the
    /// user profile cannot be resolved.
    pub fn discover() -> Self {
        match ProjectDirs::from("", "", "EssentialKit") {
            Some(dirs) => Self {
                settings_file: dirs.config_dir().join("settings.toml"),
                logs_dir: dirs.data_local_dir().join("logs"),
                waveforms_dir: dirs.data_local_dir().join("waveforms"),
                templates_dir: dirs.data_dir().join("templates"),
                fonts_dir: dirs.data_dir().join("fonts"),
                history_dir: dirs.data_dir().join("history"),
                flp_manager_file: dirs.data_dir().join("flp-manager.toml"),
                exports_dir: UserDirs::new()
                    .and_then(|user| user.document_dir().map(|dir| dir.join("EssentialKit Kits")))
                    .unwrap_or_else(|| dirs.data_local_dir().join("kits")),
                backups_dir: UserDirs::new()
                    .and_then(|user| {
                        user.document_dir().map(|dir| dir.join("EssentialKit Backups"))
                    })
                    .unwrap_or_else(|| dirs.data_local_dir().join("backups")),
                projects_dir: UserDirs::new()
                    .and_then(|user| {
                        user.document_dir().map(|dir| dir.join("EssentialKit Projects"))
                    })
                    .unwrap_or_else(|| dirs.data_local_dir().join("projects")),
            },
            None => Self::rooted_at(PathBuf::from("EssentialKit-data")),
        }
    }

    pub fn rooted_at(root: PathBuf) -> Self {
        Self {
            settings_file: root.join("settings.toml"),
            logs_dir: root.join("logs"),
            waveforms_dir: root.join("waveforms"),
            templates_dir: root.join("templates"),
            fonts_dir: root.join("fonts"),
            history_dir: root.join("history"),
            flp_manager_file: root.join("flp-manager.toml"),
            projects_dir: root.join("projects"),
            exports_dir: root.join("kits"),
            backups_dir: root.join("backups"),
        }
    }
}
