//! Local configuration: where files live and what the user has chosen.

mod paths;
mod settings;
mod shortcuts;

pub use paths::AppPaths;
pub use settings::{
    AudioSettings, FlpManagerSettings, FlpScannerSettings, ImageSettings, ImportSettings,
    LoadedSettings, NfoSettings, PreviewSettings, SavedGradient, SavedIcon, Settings,
    SettingsError, ThemeChoice, WindowSettings,
};
pub use shortcuts::{Chord, Command, Shortcuts};
