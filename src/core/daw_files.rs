//! Project files of music programs: which program made them, and what they say
//! about the song. They are only ever read.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// File endings in small letters, and the program they belong to.
const TYPES: &[(&str, &str)] = &[
    ("flp", "FL Studio"),
    ("als", "Ableton Live"),
    ("alp", "Ableton Live"),
    ("logicx", "Logic Pro"),
    ("band", "GarageBand"),
    ("cpr", "Cubase"),
    ("npr", "Nuendo"),
    ("ptx", "Pro Tools"),
    ("rpp", "REAPER"),
    ("song", "Studio One"),
    ("bwproject", "Bitwig Studio"),
];

/// What a project file says about the song. Everything can be unknown.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Metadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    /// Such as “C# minor”.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Version of the program that saved it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// The program that a file belongs to, by its ending.
pub fn daw_of(path: &Path) -> Option<&'static str> {
    let ending = path.extension()?.to_str()?.to_lowercase();
    TYPES.iter().find(|(known, _)| *known == ending).map(|(_, daw)| *daw)
}

/// Whether projects of this type are folders that look like a file on a Mac.
pub fn is_bundle(path: &Path) -> bool {
    let ending = path.extension().and_then(|ending| ending.to_str()).unwrap_or_default();
    ["logicx", "band", "luna"].iter().any(|bundle| ending.eq_ignore_ascii_case(bundle))
}

/// Reads what is known about the format. Never fails: what can't be read is
/// unknown.
pub fn read(_path: &Path) -> Metadata {
    Metadata::default()
}
