//! The list of application modules: their names, summaries and pages.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Module {
    #[default]
    Dashboard,
    FlpScanner,
    FlpPreview,
    FlpOrganizer,
    FlpManager,
    Kit,
    Library,
    BulkRenamer,
    AudioPreview,
    FolderBuilder,
    ImageManager,
    NfoEditor,
    Templates,
    ExportStudio,
    Settings,
}

impl Module {
    pub const ALL: [Self; 15] = [
        Self::Dashboard,
        Self::FlpScanner,
        Self::FlpPreview,
        Self::FlpOrganizer,
        Self::FlpManager,
        Self::Kit,
        Self::Library,
        Self::BulkRenamer,
        Self::AudioPreview,
        Self::FolderBuilder,
        Self::ImageManager,
        Self::NfoEditor,
        Self::Templates,
        Self::ExportStudio,
        Self::Settings,
    ];

    pub const fn is_fl_project(self) -> bool {
        matches!(
            self,
            Self::FlpScanner | Self::FlpPreview | Self::FlpOrganizer | Self::FlpManager
        )
    }

    pub const fn is_kit_maker(self) -> bool {
        matches!(
            self,
            Self::Library
                | Self::AudioPreview
                | Self::BulkRenamer
                | Self::FolderBuilder
                | Self::ImageManager
                | Self::Kit
                | Self::NfoEditor
                | Self::Templates
                | Self::ExportStudio
        )
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::FlpScanner => "FLP Scanner",
            Self::FlpPreview => "FLP Preview",
            Self::FlpOrganizer => "FLP Organizer",
            Self::FlpManager => "FLP Manager",
            Self::Kit => "Kit Studio",
            Self::Library => "Library",
            Self::BulkRenamer => "Bulk Renamer",
            Self::AudioPreview => "Audio Preview",
            Self::FolderBuilder => "Folder Builder",
            Self::ImageManager => "Image Manager",
            Self::NfoEditor => "NFO Editor",
            Self::Templates => "Templates",
            Self::ExportStudio => "Export Studio",
            Self::Settings => "Settings",
        }
    }

    pub const fn summary(self) -> &'static str {
        match self {
            Self::Dashboard => "Where a session starts",
            Self::FlpScanner => "Rank samples across .flp projects",
            Self::FlpPreview => "Audition .flp projects",
            Self::FlpOrganizer => "Organize .flp projects by folder layout",
            Self::FlpManager => "Track how far along your projects are, from any DAW",
            Self::Kit => "Style folders and see them as in FL Studio",
            Self::Library => "Import samples and sort them into categories",
            Self::BulkRenamer => "Rename batches cleanly with presets or custom rules",
            Self::AudioPreview => "Listen to samples and see their waveforms",
            Self::FolderBuilder => "Design the folder structure of a kit",
            Self::ImageManager => "Give folders their own artwork",
            Self::NfoEditor => "Set how folders look in the FL Studio browser",
            Self::Templates => "Reuse naming, folder and NFO setups",
            Self::ExportStudio => "Write the finished kit to disk",
            Self::Settings => "Appearance, audio, kit defaults and local storage",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_module_is_listed_once() {
        let unique: std::collections::HashSet<_> = Module::ALL.into_iter().collect();
        assert_eq!(unique.len(), Module::ALL.len());
    }
}
