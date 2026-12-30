//! The records a project stores.

use std::{path::PathBuf, str::FromStr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AudioFormat {
    Wav,
    Mp3,
    Flac,
    Ogg,
    Aiff,
}

impl AudioFormat {
    pub const ALL: [Self; 5] = [Self::Wav, Self::Mp3, Self::Flac, Self::Ogg, Self::Aiff];
    pub const EXTENSIONS: [&'static str; 8] =
        ["wav", "wave", "mp3", "flac", "ogg", "aiff", "aif", "aifc"];

    pub fn from_extension(extension: &str) -> Option<Self> {
        Some(match extension.to_ascii_lowercase().as_str() {
            "wav" | "wave" => Self::Wav,
            "mp3" => Self::Mp3,
            "flac" => Self::Flac,
            "ogg" => Self::Ogg,
            "aiff" | "aif" | "aifc" => Self::Aiff,
            _ => return None,
        })
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Wav => "WAV",
            Self::Mp3 => "MP3",
            Self::Flac => "FLAC",
            Self::Ogg => "OGG",
            Self::Aiff => "AIFF",
        }
    }
}

impl FromStr for AudioFormat {
    type Err = ();

    fn from_str(label: &str) -> Result<Self, ()> {
        Self::ALL.into_iter().find(|format| format.label() == label).ok_or(())
    }
}

/// What a built-in category is for. Kept when the category is renamed, so
/// filename suggestions keep working. Custom categories have none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CategoryKind {
    Kicks,
    Snares,
    Claps,
    HiHats,
    Bass808,
    Percussion,
    Fx,
    Loops,
    Vocals,
    Other,
}

impl CategoryKind {
    pub const ALL: [Self; 10] = [
        Self::Kicks,
        Self::Snares,
        Self::Claps,
        Self::HiHats,
        Self::Bass808,
        Self::Percussion,
        Self::Fx,
        Self::Loops,
        Self::Vocals,
        Self::Other,
    ];

    pub const fn default_name(self) -> &'static str {
        match self {
            Self::Kicks => "Kicks",
            Self::Snares => "Snares",
            Self::Claps => "Claps",
            Self::HiHats => "Hi-Hats",
            Self::Bass808 => "808s",
            Self::Percussion => "Percussion",
            Self::Fx => "FX",
            Self::Loops => "Loops",
            Self::Vocals => "Vocals",
            Self::Other => "Other",
        }
    }

    /// The name used in the project file. Never change these.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Kicks => "kicks",
            Self::Snares => "snares",
            Self::Claps => "claps",
            Self::HiHats => "hi_hats",
            Self::Bass808 => "808s",
            Self::Percussion => "percussion",
            Self::Fx => "fx",
            Self::Loops => "loops",
            Self::Vocals => "vocals",
            Self::Other => "other",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.key() == key)
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.default_name().eq_ignore_ascii_case(name.trim()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub kind: Option<CategoryKind>,
}

/// Where the audio of a sample is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    /// The user's own file, by absolute path.
    Reference(PathBuf),
    /// A copy inside the project folder, relative to it.
    Managed(PathBuf),
}

impl Location {
    pub fn path(&self) -> &PathBuf {
        match self {
            Self::Reference(path) | Self::Managed(path) => path,
        }
    }
}

/// A sample as the importer produces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSample {
    /// Identifies the original, so that it is imported only once.
    pub source_key: String,
    pub name: String,
    pub location: Location,
    /// Where it was imported from, for display.
    pub origin: String,
    /// Original folder, with `/` between levels. Empty when not kept.
    pub folder: String,
    pub format: AudioFormat,
    pub size: u64,
    pub duration_ms: Option<u64>,
    /// Seconds since 1970.
    pub added_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    pub id: i64,
    pub category: i64,
    /// The category came from the filename and nobody has confirmed it.
    pub suggested: bool,
    /// The filename at import. Never changes, whatever the sample is called now.
    pub original_name: String,
    /// Name and location are the current ones.
    pub info: NewSample,
}

/// One rename operation in the history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameBatch {
    pub id: i64,
    /// Seconds since 1970.
    pub made_at: i64,
    /// The batch that this one took back.
    pub undoes: Option<i64>,
    /// How many samples got a new name.
    pub renamed: usize,
}

/// What a batch did to one sample.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenameItem {
    pub sample: i64,
    pub old_name: String,
    pub new_name: String,
    /// Old and new path when the file on disk was renamed too, in the terms of
    /// the sample's [`Location`].
    pub paths: Option<(PathBuf, PathBuf)>,
    /// Why this sample was not renamed.
    pub error: Option<String>,
}

/// An image as it is copied into a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewImage {
    /// Its original name, with the extension that fits its contents.
    pub name: String,
    /// Name of the copy in the project's `images` folder.
    pub file: String,
    pub width: u32,
    pub height: u32,
    pub size: u64,
    /// Seconds since 1970.
    pub added_at: i64,
}

impl NewImage {
    pub const fn dimensions(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn extension(&self) -> &str {
        self.file.rsplit_once('.').map_or("", |(_, extension)| extension)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub id: i64,
    pub info: NewImage,
}
