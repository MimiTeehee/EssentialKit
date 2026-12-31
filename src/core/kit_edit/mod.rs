//! Edits a drumkit folder that is on the disk already.
//!
//! [`open`] reads the folder into a new project with copies of its samples, and
//! changes nothing in it. [`save::compare`] says what a save would change, and
//! [`save::run`] does it: files are moved, replaced or removed one by one, never
//! the folder as a whole. Files that RUMBLE doesn't know stay with their folder.
//!
//! All paths here start inside the kit, with `/` between levels. The NFO file
//! next to the kit is [`BESIDE`] and its name.

mod open;
mod save;
mod transaction;

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use walkdir::WalkDir;

pub use open::{Opened, open};
pub use save::{
    Change, Changes, LiveSyncOutcome, Saved, Snapshot, What, compare, finish, live_sync, pending,
    recover, run, snapshot,
};

use super::{
    audio_trim::Trim,
    export_engine::{NfoPlace, reason},
    image_fit::Cut,
    library::LibraryError,
};

/// Setting of the project with the [`EditedKit`].
pub(super) const KEY: &str = "edited_kit";
const BESIDE: &str = "../";
/// More than any drumkit has. Someone picked a whole drive, or all their samples.
const MOST_FILES: usize = 20_000;

/// A kit as it was when it was read or saved last.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditedKit {
    /// The kit's own folder.
    pub folder: PathBuf,
    /// Tells the saves of different projects apart.
    id: String,
    /// How often it was saved.
    saves: u64,
    /// Whether pictures were on small folders inside.
    inside: bool,
    place: NfoPlace,
    folders: Vec<Placed>,
    /// Samples that the project has. A path without `/` is next to the folders.
    samples: Vec<Placed>,
    /// The project's names of samples that have another one in the kit.
    numbered: Vec<Placed>,
    /// Samples that the kit has only a part of.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    trims: Vec<Trimmed>,
    /// NFO files that were read into the project, by folder. 0 is the kit.
    nfos: Vec<Placed>,
    covers: Vec<Cover>,
    pictures: Vec<Picture>,
    /// Every file that was there, to notice changes by others.
    files: Vec<Seen>,
}

/// Something of the project and where it is in the kit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Placed {
    id: i64,
    path: String,
}

/// The part of a sample that the kit has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Trimmed {
    id: i64,
    trim: Trim,
}

/// The small folder that shows the picture of the folder around it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Cover {
    /// The folder around it. 0 is the kit itself.
    folder: i64,
    path: String,
    nfo: String,
}

/// The picture of a folder. As long as nobody changes it, it stays where the kit
/// has it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Picture {
    /// 0 is the kit itself.
    folder: i64,
    path: String,
    covered: bool,
    image: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cut: Option<Cut>,
}

/// Enough to notice that a file was changed by someone else.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Seen {
    path: String,
    size: u64,
    /// Milliseconds since 1970.
    changed: u64,
}

impl EditedKit {
    /// Whether RUMBLE has written to the kit.
    pub fn was_saved(&self) -> bool {
        self.saves > 0
    }

    /// Samples that are next to the folders of the kit, not in one.
    pub fn is_loose(&self, sample: i64) -> bool {
        self.samples.iter().any(|placed| placed.id == sample && !placed.path.contains('/'))
    }

    /// The highest id of a sample that the kit has, also if the project doesn't
    /// have it any more.
    pub(super) fn last_sample(&self) -> i64 {
        self.samples.iter().map(|placed| placed.id).max().unwrap_or(0)
    }

    /// The parts of samples that the kit has, by sample. The others are whole.
    fn trims(&self) -> HashMap<i64, Trim> {
        self.trims.iter().map(|trimmed| (trimmed.id, trimmed.trim)).collect()
    }

    /// Whether the folder still has exactly the files from the last time.
    pub fn is_current(&self) -> bool {
        Disk::read(&self.folder).is_ok_and(|disk| disk.seen() == self.files)
    }
}

#[derive(Debug, Error)]
pub enum KitError {
    #[error("{0}")]
    Refused(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{path}: {}", reason(error))]
    Disk { path: String, error: std::io::Error },
    #[error(transparent)]
    Library(#[from] LibraryError),
    /// A save failed, and some files could not be put back.
    #[error("{cause}. Some files could not be put back. They are in {}", folder.display())]
    NotRestored { cause: Box<KitError>, folder: PathBuf },
}

type Result<T> = std::result::Result<T, KitError>;

trait At<T> {
    fn at(self, path: impl ToString) -> Result<T>;
}

impl<T> At<T> for std::io::Result<T> {
    fn at(self, path: impl ToString) -> Result<T> {
        self.map_err(|error| KitError::Disk { path: path.to_string(), error })
    }
}

fn refused<T>(text: impl Into<String>) -> Result<T> {
    Err(KitError::Refused(text.into()))
}

/// Windows compares names without case.
fn key(path: &str) -> String {
    path.to_lowercase()
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or_default()
}

fn inside(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.to_owned() } else { format!("{folder}/{name}") }
}

/// The path on the disk.
fn full(root: &Path, path: &str) -> PathBuf {
    match path.strip_prefix(BESIDE) {
        Some(name) => root.with_file_name(name),
        None if path.is_empty() => root.to_path_buf(),
        None => path.split('/').fold(root.to_path_buf(), |path, part| path.join(part)),
    }
}

/// The files that `Bitmap` can mean: from the NFO file, or from the kit.
fn bitmaps(nfo: &str, relative: &str, kit: &str) -> impl Iterator<Item = String> {
    [follow_from(nfo, relative, kit), follow("", relative)].into_iter().flatten()
}

/// Follows `relative`, as `Bitmap` has it, from a folder. `None` leads out of
/// the kit.
fn follow(folder: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split(['/', '\\']) {
        match part.trim() {
            "" | "." => {}
            ".." => drop(parts.pop()?),
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// The same for an NFO file, which can be next to the kit.
fn follow_from(nfo: &str, relative: &str, kit: &str) -> Option<String> {
    if nfo.starts_with(BESIDE) {
        let path = follow("", relative)?;
        let (first, rest) = path.split_once('/')?;
        return (key(first) == key(kit)).then(|| rest.to_owned());
    }
    follow(parent(nfo), relative)
}

/// What is in a kit's folder right now, by the [`key`] of its path.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Disk {
    files: BTreeMap<String, Seen>,
    dirs: BTreeMap<String, String>,
}

impl Disk {
    fn read(root: &Path) -> Result<Self> {
        let mut disk = Self::default();
        // Links are not followed, so nothing outside the kit is touched.
        for entry in WalkDir::new(root).min_depth(1) {
            let entry = entry.map_err(|error| {
                let path = error.path().unwrap_or(root).display().to_string();
                let error = error.into_io_error().unwrap_or(std::io::ErrorKind::Other.into());
                KitError::Disk { path, error }
            })?;
            let relative = entry.path().strip_prefix(root).unwrap_or(entry.path());
            let parts: Option<Vec<&str>> =
                relative.components().map(|part| part.as_os_str().to_str()).collect();
            let Some(parts) = parts else {
                let path = entry.path().display();
                return refused(format!("the name of {path} has characters that can't be read"));
            };
            let path = parts.join("/");
            if entry.file_type().is_dir() {
                disk.dirs.insert(key(&path), path);
                continue;
            }
            disk.add(path, entry.path())?;
            if disk.files.len() > MOST_FILES {
                return refused(
                    "this folder has too many files for one drumkit. Choose the folder of one kit",
                );
            }
        }
        let nfo = beside(root);
        if nfo.is_file()
            && let Some(name) = nfo.file_name().and_then(|name| name.to_str())
        {
            disk.add(format!("{BESIDE}{name}"), &nfo)?;
        }
        Ok(disk)
    }

    fn add(&mut self, path: String, file: &Path) -> Result<()> {
        let found = file.symlink_metadata().at(file.display())?;
        self.files
            .insert(key(&path), Seen { path, size: found.len(), changed: changed_at(&found) });
        Ok(())
    }

    fn seen(&self) -> Vec<Seen> {
        self.files.values().cloned().collect()
    }

    fn file(&self, path: &str) -> Option<&str> {
        self.files.get(&key(path)).map(|seen| seen.path.as_str())
    }

    /// The file that the `Bitmap` of an NFO file leads to.
    fn picture(&self, nfo: &str, bitmap: &str, kit: &str) -> Option<&str> {
        bitmaps(nfo, bitmap, kit).find_map(|path| self.file(&path))
    }

    fn has_dir(&self, path: &str) -> bool {
        path.is_empty() || self.dirs.contains_key(&key(path))
    }
}

/// Milliseconds since 1970.
fn changed_at(found: &std::fs::Metadata) -> u64 {
    let changed = found.modified().ok().and_then(|when| when.duration_since(UNIX_EPOCH).ok());
    changed.map_or(0, |since| since.as_millis() as u64)
}

/// The NFO file next to a kit: `Kit 1.5` has `Kit 1.5.nfo`.
fn beside(root: &Path) -> PathBuf {
    let mut name = root.file_name().unwrap_or_default().to_owned();
    name.push(".nfo");
    root.with_file_name(name)
}

/// The kit that a project edits, if it was opened from one.
pub(super) fn stored(text: Option<String>) -> Option<EditedKit> {
    toml::from_str(&text?)
        .map_err(|error| tracing::error!(%error, "the edited kit is not valid"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kits_from_before_there_were_trims_can_be_read() {
        let mut edited = EditedKit { folder: "Kit".into(), saves: 2, ..EditedKit::default() };
        let text = toml::to_string(&edited).unwrap();
        assert!(!text.contains("trim"), "{text}");
        assert_eq!(stored(Some(text)), Some(edited.clone()));
        edited.trims.push(Trimmed { id: 3, trim: Trim { start: 5, end: 9000 } });
        let text = toml::to_string(&edited).unwrap();
        assert_eq!(stored(Some(text)), Some(edited));
    }
}
