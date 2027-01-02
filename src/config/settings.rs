use std::{io, path::Path, path::PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::Shortcuts;
use crate::{
    core::{
        flp_analyzer::DatePreset, importer::ImportMode, library::NameSource, module::Module,
        nfo_engine::Color, template_engine::BUILT_IN,
    },
    database::models::CategoryKind,
    utils::filesystem,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Default for WindowSettings {
    fn default() -> Self {
        Self { width: 1280.0, height: 800.0, maximized: false }
    }
}

/// What the import window starts with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportSettings {
    pub mode: ImportMode,
    pub keep_folders: bool,
    pub suggest_categories: bool,
}

impl Default for ImportSettings {
    fn default() -> Self {
        Self { mode: ImportMode::Reference, keep_folders: true, suggest_categories: true }
    }
}

/// What the Bulk Renamer starts with in a project that has no rules yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamingSettings {
    pub template: String,
    pub source: NameSource,
    pub number_repeats: bool,
}

impl Default for NamingSettings {
    fn default() -> Self {
        Self { template: BUILT_IN.to_owned(), source: NameSource::Original, number_repeats: false }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// What the player starts with, from 0 to 100.
    pub volume: u8,
    pub play_on_select: bool,
}

impl Default for AudioSettings {
    fn default() -> Self {
        Self { volume: 80, play_on_select: true }
    }
}

/// An icon number that the user wants to find again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedIcon {
    pub index: i32,
    pub name: String,
}

/// A saved custom two-stop gradient preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedGradient {
    pub start: Color,
    pub end: Color,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NfoSettings {
    /// Offered for folders without settings. Empty for none.
    pub template: String,
    pub icons: Vec<SavedIcon>,
    /// The user's own colors in the palette.
    pub colors: Vec<Color>,
    /// The user's saved custom gradient presets.
    pub gradients: Vec<SavedGradient>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageSettings {
    /// Longest side in pixels of images that are added to a project. Larger
    /// ones are made smaller. `None` copies every file as it is.
    pub max_side: Option<u32>,
    /// Where the window for choosing images starts. `None` leaves it to the
    /// system.
    pub folder: Option<PathBuf>,
}

/// The picture of the kit in FL Studio's browser.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PreviewSettings {
    /// Whether it stands beside the pages that change the kit.
    pub open: bool,
    /// The browser sorts by name, not by group.
    pub by_name: bool,
    /// Makes everything smaller, so that wide images fit.
    pub fit: bool,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self { open: true, by_name: false, fit: false }
    }
}

/// Saved preferences for the Scanner page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlpScannerSettings {
    pub flp_dirs: Vec<PathBuf>,
    pub search_dirs: Vec<PathBuf>,
    pub auto_discover_fl: bool,
    pub recursive: bool,
    pub include_backups: bool,
    pub only_used: bool,
    pub sampler_only: bool,
    pub wav_only: bool,
    pub min_projects: usize,
    pub date_preset: DatePreset,
    pub custom_since: String,
    pub custom_until: String,
    pub split_edm_trap: bool,
    pub extra_edm_keywords: Vec<String>,
}

impl Default for FlpScannerSettings {
    fn default() -> Self {
        Self {
            flp_dirs: Vec::new(),
            search_dirs: Vec::new(),
            auto_discover_fl: true,
            recursive: true,
            include_backups: false,
            only_used: true,
            sampler_only: false,
            wav_only: false,
            min_projects: 1,
            date_preset: DatePreset::AllTime,
            custom_since: String::new(),
            custom_until: String::new(),
            split_edm_trap: true,
            extra_edm_keywords: Vec::new(),
        }
    }
}

/// Where the Manager looks for projects, plus user-configured tags and hidden pills.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FlpManagerSettings {
    pub folders: Vec<PathBuf>,
    /// File endings without a dot that count as projects too.
    pub types: Vec<String>,
    /// User-defined custom project tags (beyond the built-in workflow phases).
    pub custom_tags: Vec<String>,
    /// Built-in phases hidden from the Manager filter bar and quick selector.
    pub hidden_phases: Vec<crate::core::flp_manager::Phase>,
    /// Custom tags hidden from the Manager filter bar.
    pub hidden_tags: Vec<String>,
}

/// User preferences, stored as TOML. Missing keys take their default, so older
/// files keep working as settings are added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    /// macOS 26 Tahoe GPU Liquid Glass refraction (matches OpenSound / OpenExplorer).
    pub liquid_glass: bool,
    /// Liquid Glass translucency (`0.20..=1.00`).
    pub glass_opacity: f32,
    /// Sync dark/light & Liquid Glass opacity from OpenExplorer (`%APPDATA%\RustPilot\prefs.json`).
    pub sync_openexplorer_theme: bool,
    #[serde(default)]
    pub onboarding_completed: bool,
    /// Interface scale in percent, on top of the Windows display scale.
    pub scale_percent: u16,
    /// Optional user-selected UI font filename (empty = Auto: SF Pro / Nexa / Segoe UI).
    #[serde(default)]
    pub ui_font: String,
    pub reopen_last_page: bool,
    #[serde(serialize_with = "page_for_all_versions")]
    pub last_page: Module,
    pub sidebar_collapsed: bool,
    /// Whether the `FL PROJECTS` sidebar group is expanded.
    pub sidebar_fl_open: bool,
    /// Whether the `KIT MAKER` sidebar group is expanded.
    pub sidebar_kit_open: bool,
    /// Whether things move, or are simply there.
    pub animations: bool,
    pub sidebar_width: f32,
    pub reopen_last_project: bool,
    /// The project that was open when the app last closed.
    pub open_project: Option<PathBuf>,
    /// Project files, most recent first.
    pub recent_projects: Vec<PathBuf>,
    /// Categories that a new project starts with.
    pub default_categories: Vec<String>,
    pub import: ImportSettings,
    pub naming: NamingSettings,
    pub audio: AudioSettings,
    /// Whether changes made while editing an existing drumkit folder sync live to disk.
    pub live_kit_sync: bool,
    /// Where kits go unless a project has its own place. `None` is
    /// [`AppPaths::exports_dir`](super::AppPaths).
    pub export_folder: Option<PathBuf>,
    /// Where manual backup ZIPs go. `None` is [`AppPaths::backups_dir`](super::AppPaths).
    pub backup_folder: Option<PathBuf>,
    /// Global project folders shared across Manager, Scanner, Organizer, and Folders view.
    pub global_project_folders: Vec<PathBuf>,
    /// Global sample/drumkit folders shared across Scanner and FLP Preview resolver.
    pub global_sample_folders: Vec<PathBuf>,
    /// Opt-in background watcher that launches EssentialKit when FL Studio starts.
    pub launch_with_fl_studio: bool,
    /// Open folders and reveal files in OpenPilot / OpenExplorer when installed.
    pub use_open_explorer: bool,
    pub flp_scanner: FlpScannerSettings,
    pub flp_manager: FlpManagerSettings,
    pub nfo: NfoSettings,
    pub images: ImageSettings,
    pub preview: PreviewSettings,
    pub shortcuts: Shortcuts,
    pub window: WindowSettings,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeChoice::Dark,
            liquid_glass: true,
            glass_opacity: 0.74,
            sync_openexplorer_theme: true,
            onboarding_completed: false,
            scale_percent: 100,
            ui_font: String::new(),
            reopen_last_page: true,
            last_page: Module::Dashboard,
            sidebar_collapsed: false,
            sidebar_fl_open: true,
            sidebar_kit_open: true,
            animations: true,
            sidebar_width: 224.0,
            reopen_last_project: true,
            open_project: None,
            recent_projects: Vec::new(),
            default_categories: Self::built_in_categories(),
            import: ImportSettings::default(),
            naming: NamingSettings::default(),
            audio: AudioSettings::default(),
            live_kit_sync: true,
            export_folder: None,
            backup_folder: None,
            global_project_folders: Vec::new(),
            global_sample_folders: Vec::new(),
            launch_with_fl_studio: false,
            use_open_explorer: true,
            flp_scanner: FlpScannerSettings::default(),
            flp_manager: FlpManagerSettings::default(),
            nfo: NfoSettings::default(),
            images: ImageSettings::default(),
            preview: PreviewSettings::default(),
            shortcuts: Shortcuts::default(),
            window: WindowSettings::default(),
        }
    }
}

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("settings could not be read: {0}")]
    Read(#[source] io::Error),
    #[error("settings could not be saved: {0}")]
    Write(#[source] io::Error),
    #[error("settings could not be encoded: {0}")]
    Encode(#[from] toml::ser::Error),
}

/// Settings plus anything the user should be told about how they were loaded.
#[derive(Debug, Default)]
pub struct LoadedSettings {
    pub settings: Settings,
    pub problem: Option<String>,
}

impl Settings {
    pub const SCALES: [u16; 6] = [80, 90, 100, 110, 125, 150];
    pub const SIDEBAR_MIN: f32 = 180.0;
    pub const SIDEBAR_MAX: f32 = 320.0;

    const MAX_RECENT: usize = 8;

    pub fn built_in_categories() -> Vec<String> {
        CategoryKind::ALL.into_iter().map(|kind| kind.default_name().to_owned()).collect()
    }

    pub fn project_opened(&mut self, file: PathBuf) {
        self.forget_project(&file);
        self.recent_projects.insert(0, file.clone());
        self.recent_projects.truncate(Self::MAX_RECENT);
        self.open_project = Some(file);
    }

    pub fn forget_project(&mut self, file: &Path) {
        self.recent_projects.retain(|recent| recent != file);
    }

    fn merge_dirs_dedup(lists: &[&[PathBuf]]) -> Vec<PathBuf> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for list in lists {
            for dir in *list {
                let key = dir.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
                if !key.is_empty() && seen.insert(key) {
                    out.push(dir.clone());
                }
            }
        }
        out
    }

    /// Global project folders merged with Manager-specific folders (globals first).
    pub fn effective_project_folders(&self) -> Vec<PathBuf> {
        Self::merge_dirs_dedup(&[&self.global_project_folders, &self.flp_manager.folders])
    }

    /// Global project folders merged with Scanner-specific FLP folders (globals first).
    pub fn effective_scanner_flp_dirs(&self) -> Vec<PathBuf> {
        Self::merge_dirs_dedup(&[&self.global_project_folders, &self.flp_scanner.flp_dirs])
    }

    /// Global sample/drumkit folders merged with Scanner-specific search folders (globals first).
    pub fn effective_scanner_search_dirs(&self) -> Vec<PathBuf> {
        Self::merge_dirs_dedup(&[&self.global_sample_folders, &self.flp_scanner.search_dirs])
    }

    /// All configured project roots across Global, Manager, and Scanner.
    pub fn effective_all_project_roots(&self) -> Vec<PathBuf> {
        Self::merge_dirs_dedup(&[
            &self.global_project_folders,
            &self.flp_manager.folders,
            &self.flp_scanner.flp_dirs,
        ])
    }

    /// Never fails: a missing file means first run, and an unreadable one falls
    /// back to defaults. A file that does not parse is kept as a `.invalid` copy.
    pub fn load(path: &Path) -> LoadedSettings {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return LoadedSettings::default();
            }
            Err(error) => {
                let error = SettingsError::Read(error);
                tracing::error!(%error, path = %path.display(), "using default settings");
                return LoadedSettings {
                    settings: Self::default(),
                    problem: Some(format!("Using default settings: {error}")),
                };
            }
        };
        match toml::from_str::<Self>(&text) {
            Ok(settings) => LoadedSettings { settings: settings.sanitized(), problem: None },
            Err(error) => {
                tracing::error!(%error, path = %path.display(), "settings file is not valid");
                let backup = Self::backup_path(path);
                let kept = std::fs::copy(path, &backup).is_ok();
                let mut problem =
                    "The settings file could not be understood, so defaults are in use.".to_owned();
                if kept {
                    problem.push_str(&format!(" The old file was kept at {}.", backup.display()));
                }
                LoadedSettings { settings: Self::default(), problem: Some(problem) }
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), SettingsError> {
        let text = toml::to_string_pretty(self)?;
        filesystem::write_atomic(path, text.as_bytes()).map_err(SettingsError::Write)
    }

    fn backup_path(path: &Path) -> PathBuf {
        path.with_extension("toml.invalid")
    }

    /// Pulls hand-edited values back into the supported range.
    fn sanitized(mut self) -> Self {
        if !Self::SCALES.contains(&self.scale_percent) {
            self.scale_percent = 100;
        }
        self.audio.volume = self.audio.volume.min(100);
        let defaults = Self::default();
        let within = |value: f32, min: f32, max: f32, default: f32| {
            if value.is_finite() { value.clamp(min, max) } else { default }
        };
        self.glass_opacity = within(self.glass_opacity, 0.20, 1.00, defaults.glass_opacity);
        self.flp_scanner.min_projects = self.flp_scanner.min_projects.max(1);
        self.sidebar_width = within(
            self.sidebar_width,
            Self::SIDEBAR_MIN,
            Self::SIDEBAR_MAX,
            defaults.sidebar_width,
        );
        self.window.width = within(self.window.width, 820.0, 7680.0, defaults.window.width);
        self.window.height = within(self.window.height, 540.0, 4320.0, defaults.window.height);
        self
    }
}

/// Older versions would not understand the name of the Manager, and drop all settings
/// because of it. They know the page that is part of it now.
fn page_for_all_versions<S: serde::Serializer>(page: &Module, to: S) -> Result<S::Ok, S::Error> {
    if *page == Module::FlpManager { to.serialize_str("flp_preview") } else { page.serialize(to) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_versions_can_read_the_last_page() {
        let text = |last_page| toml::to_string(&Settings { last_page, ..Settings::default() });
        assert!(text(Module::FlpManager).unwrap().contains("last_page = \"flp_preview\""));
        assert!(text(Module::Library).unwrap().contains("last_page = \"library\""));
    }

    #[test]
    fn the_page_that_moved_into_the_manager_still_loads() {
        let old = "last_page = \"flp_preview\"\nscale_percent = 125";
        let settings: Settings = toml::from_str(old).unwrap();
        assert_eq!((settings.last_page, settings.scale_percent), (Module::FlpManager, 125));
    }

    #[test]
    fn round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/settings.toml");
        let settings = Settings {
            theme: ThemeChoice::Light,
            scale_percent: 125,
            last_page: Module::NfoEditor,
            nfo: NfoSettings {
                template: "Mine".to_owned(),
                icons: vec![SavedIcon { index: -101, name: "Drum".to_owned() }],
                colors: vec![Color::new(0x10, 0x20, 0x30)],
                gradients: vec![SavedGradient {
                    start: Color::new(0xFF, 0x5E, 0x3A),
                    end: Color::new(0x4C, 0x74, 0xF0),
                }],
            },
            open_project: Some("C:/Kits/A/project.rumble".into()),
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        settings.save(&path).unwrap(); // replacing an existing file works too
        let loaded = Settings::load(&path);
        assert!(loaded.problem.is_none());
        assert_eq!(loaded.settings, settings);
    }

    #[test]
    fn missing_file_is_a_quiet_first_run() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = Settings::load(&dir.path().join("settings.toml"));
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.problem.is_none());
    }

    #[test]
    fn invalid_file_is_kept_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "theme = [broken").unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.problem.is_some());
        let kept = std::fs::read_to_string(dir.path().join("settings.toml.invalid")).unwrap();
        assert_eq!(kept, "theme = [broken");
    }

    #[test]
    fn partial_and_out_of_range_files_are_repaired() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "scale_percent = 7\nsidebar_width = 9000.0\n[window]\nwidth = nan\n[audio]\nvolume = 200\n")
            .unwrap();
        let settings = Settings::load(&path).settings;
        assert_eq!(settings.scale_percent, 100);
        assert_eq!(settings.sidebar_width, Settings::SIDEBAR_MAX);
        assert_eq!(settings.window, WindowSettings::default());
        assert_eq!(settings.audio, AudioSettings { volume: 100, play_on_select: true });
    }

    #[test]
    fn global_folders_merge_and_dedup_case_insensitively() {
        let mut s = Settings::default();
        s.global_project_folders = vec![PathBuf::from(r"C:\Beats")];
        s.flp_manager.folders = vec![PathBuf::from(r"c:/beats/"), PathBuf::from(r"D:\Other")];
        s.flp_scanner.flp_dirs = vec![PathBuf::from(r"C:\beats"), PathBuf::from(r"E:\Archive")];
        assert_eq!(
            s.effective_project_folders(),
            vec![PathBuf::from(r"C:\Beats"), PathBuf::from(r"D:\Other")]
        );
        assert_eq!(
            s.effective_scanner_flp_dirs(),
            vec![PathBuf::from(r"C:\Beats"), PathBuf::from(r"E:\Archive")]
        );
        assert_eq!(
            s.effective_all_project_roots(),
            vec![
                PathBuf::from(r"C:\Beats"),
                PathBuf::from(r"D:\Other"),
                PathBuf::from(r"E:\Archive"),
            ]
        );
    }
}
