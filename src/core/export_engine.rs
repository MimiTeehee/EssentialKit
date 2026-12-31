//! Writes a kit as ordinary folders and files, as a ZIP, or both.
//!
//! [`plan`] lists every file, [`check`] compares that list with the disk, and
//! [`run`] writes it. Sources are only ever read. Everything is prepared in a
//! folder beside the kit and moved into place at the end. If anything goes
//! wrong before or during that, the disk is put back as it was.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

use super::{
    arrange::LOWEST,
    audio_trim::{self, Trim, TrimError, Wav},
    counting::Counted,
    export_kit::is_cover_name,
    image_engine,
    image_fit::Cut,
    importer::now,
    naming_engine::{Proposal, split_extension},
    nfo_engine::{Field, Nfo},
};
use crate::utils::validation::{MAX_PATH, filename_problem};

const STAGING: &str = "~rumble-export-";
/// The NFO file of a folder that FL Studio's browser leaves out.
pub(super) const HIDDEN: &[u8] = b"Visible=False\r\n";
const UPDATE_EVERY: Duration = Duration::from_millis(80);
/// Files from here on need the larger ZIP headers. A bit below the real limit.
const LARGE_FILE: u64 = 4_000_000_000;

/// Everything that belongs in a kit.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kit {
    /// The kit's own folder.
    pub root: KitFolder,
    pub images: Vec<KitImage>,
    pub nfo_place: NfoPlace,
    pub number_repeats: bool,
    /// Keeps the folders with the images out of FL Studio's browser.
    pub hides_images: bool,
    /// It goes back into the folder that it came from, which has more in it than
    /// samples and may have references that lead nowhere.
    pub edited: bool,
    /// What was noticed while the kit was put together.
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KitFolder {
    /// In the project. `None` is the kit itself.
    pub id: Option<i64>,
    pub name: String,
    pub folders: Vec<KitFolder>,
    pub samples: Vec<KitSample>,
    /// Contents of the folder's NFO file.
    pub nfo: Option<Vec<u8>>,
    /// It is only there for the image of the folder around it, and has the same
    /// id.
    pub cover: bool,
    /// Where its NFO file goes, if not where the others go.
    pub nfo_place: Option<NfoPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitSample {
    pub id: i64,
    pub source: PathBuf,
    /// Filename in the kit.
    pub name: String,
    /// Where the name came from, if a template made it.
    pub proposal: Option<Proposal>,
    /// The part of it that the kit gets. `None` is all of it.
    pub trim: Option<Trim>,
    /// See [`Content::TrimmedSample`].
    pub or_whole: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitImage {
    /// Inside the kit, with `/` between levels, such as `images/kicks.png`.
    pub path: String,
    pub source: PathBuf,
    /// What to make of it. `None` copies the file as it is.
    pub cut: Option<Cut>,
}

impl Kit {
    /// Names that are on the disk already work, even if they are odd. Those of
    /// an edited kit are checked when it is known which ones are new.
    fn name_problem(&self, name: &str) -> Option<String> {
        if self.edited { None } else { filename_problem(name) }
    }
}

/// Where the NFO file of a folder goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NfoPlace {
    /// `Kicks.nfo` next to the folder `Kicks`.
    #[default]
    Beside,
    /// `Kicks/Kicks.nfo`
    Inside,
}

/// Something the user should know before exporting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// Has to be solved first.
    pub blocks: bool,
    /// The file or folder it is about. Can be empty.
    pub about: String,
    pub text: String,
}

impl Finding {
    pub fn warning(about: impl Into<String>, text: impl Into<String>) -> Self {
        Self { blocks: false, about: about.into(), text: text.into() }
    }

    pub fn error(about: impl Into<String>, text: impl Into<String>) -> Self {
        Self { blocks: true, about: about.into(), text: text.into() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Folder,
    Sample(PathBuf),
    /// A WAV of a part of a sample, which stays as it is. `true` copies all of it
    /// if it can't be read, because nobody asked to trim just this one.
    TrimmedSample(PathBuf, Trim, bool),
    Image(PathBuf),
    /// Made from an image, which stays as it is.
    CutImage(PathBuf, Cut),
    Nfo(Vec<u8>),
}

impl Content {
    pub fn is_sample(&self) -> bool {
        matches!(self, Self::Sample(_) | Self::TrimmedSample(..))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// From the destination, with `/` between levels. Starts with the kit name.
    pub path: String,
    pub content: Content,
}

impl Entry {
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or_default()
    }

    pub fn depth(&self) -> usize {
        self.path.matches('/').count()
    }

    fn source(&self) -> Option<&Path> {
        match &self.content {
            Content::Sample(source)
            | Content::TrimmedSample(source, ..)
            | Content::Image(source)
            | Content::CutImage(source, _) => Some(source),
            Content::Folder | Content::Nfo(_) => None,
        }
    }
}

/// Every file and folder of the kit, folders before what is in them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub kit_name: String,
    pub entries: Vec<Entry>,
    pub findings: Vec<Finding>,
}

impl Plan {
    pub fn samples(&self) -> usize {
        self.entries.iter().filter(|entry| entry.content.is_sample()).count()
    }
}

/// Windows compares names without case.
fn key(path: &str) -> String {
    path.to_lowercase()
}

pub fn plan(kit: &Kit) -> Plan {
    let mut plan = Plan {
        kit_name: kit.root.name.clone(),
        entries: Vec::new(),
        findings: kit.findings.clone(),
    };
    add_folder(kit, &kit.root, "", &mut plan);
    add_images(kit, &mut plan);

    if plan.samples() == 0 && !kit.edited {
        plan.findings.push(Finding::error("", "There are no samples to export."));
    }
    // Samples were numbered or reported before. This finds the rest, such as an
    // NFO file and a folder with the same name.
    let mut seen = HashSet::new();
    for entry in &plan.entries {
        if !seen.insert(key(&entry.path)) && !entry.content.is_sample() {
            let text = "Something else in the kit has the same name.";
            plan.findings.push(Finding::error(&entry.path, text));
        }
    }
    if !kit.edited {
        check_bitmaps(&mut plan);
    }
    plan
}

fn add_folder(kit: &Kit, folder: &KitFolder, parent: &str, plan: &mut Plan) {
    let path = format!("{parent}{}", folder.name);
    let inside = format!("{path}/");
    if folder.name.is_empty() {
        plan.findings.push(Finding::error("", "The kit needs a name."));
    } else if let Some(problem) = kit.name_problem(&folder.name) {
        let text = format!("This can't be a folder name. {problem}");
        plan.findings.push(Finding::error(&path, text));
    }
    plan.entries.push(Entry { path, content: Content::Folder });
    for inner in &folder.folders {
        add_folder(kit, inner, &inside, plan);
    }

    let names = sample_names(kit, folder, &inside, &mut plan.findings);
    for (sample, name) in folder.samples.iter().zip(names) {
        let path = format!("{inside}{name}");
        if let Some(problem) = kit.name_problem(&name) {
            plan.findings.push(Finding::error(&path, problem));
        }
        let source = sample.source.clone();
        let content = match sample.trim {
            Some(trim) => Content::TrimmedSample(source, trim, sample.or_whole),
            None => Content::Sample(source),
        };
        plan.entries.push(Entry { path, content });
    }
    if let Some(nfo) = &folder.nfo {
        let place = match folder.nfo_place.unwrap_or(kit.nfo_place) {
            NfoPlace::Beside => parent,
            NfoPlace::Inside => &inside,
        };
        let path = format!("{place}{}.nfo", folder.name);
        plan.entries.push(Entry { path, content: Content::Nfo(nfo.clone()) });
    }
}

/// The final filenames of a folder's samples, in the same order.
pub(super) fn sample_names(
    kit: &Kit,
    folder: &KitFolder,
    inside: &str,
    findings: &mut Vec<Finding>,
) -> Vec<String> {
    let folders = folder.folders.iter().map(|inner| key(&inner.name));
    let mut taken: HashSet<String> = folders.collect();
    // Numbering one sample must not take the name of another.
    let mut wanted: HashMap<String, usize> = HashMap::new();
    for sample in &folder.samples {
        *wanted.entry(key(&sample.name)).or_default() += 1;
    }
    let mut next: HashMap<String, i64> = HashMap::new();
    let counted = |sample: &KitSample| Counted::read(split_extension(&sample.name).0);
    // "ONE" for the second time goes on after the highest number.
    let mut highest: HashMap<String, i64> = HashMap::new();
    if kit.number_repeats {
        for name in folder.samples.iter().filter_map(counted) {
            let number = highest.entry(name.family()).or_insert(1);
            *number = name.number.max(*number);
        }
    }
    folder
        .samples
        .iter()
        .map(|sample| {
            let own = key(&sample.name);
            let mut name = sample.name.clone();
            if !kit.number_repeats {
                if wanted[&own] > 1 || taken.contains(&own) {
                    let text = "Something else in this folder has the same name.";
                    findings.push(Finding::error(format!("{inside}{name}"), text));
                }
                return name;
            }
            while (key(&name) != own && wanted.contains_key(&key(&name)))
                || !taken.insert(key(&name))
            {
                if let Some(counted) = counted(sample) {
                    let number = highest.entry(counted.family()).or_insert(1);
                    *number += 1;
                    name = counted.with(*number) + split_extension(&sample.name).1;
                    continue;
                }
                let number = next.entry(own.clone()).or_insert(2);
                name = numbered(sample, *number);
                *number += 1;
            }
            name
        })
        .collect()
}

fn numbered(sample: &KitSample, number: i64) -> String {
    match &sample.proposal {
        Some(proposal) => proposal.numbered(number),
        None => {
            let (stem, extension) = split_extension(&sample.name);
            format!("{stem} ({number}){extension}")
        }
    }
}

fn add_images(kit: &Kit, plan: &mut Plan) {
    let root = &kit.root.name;
    let mut there: HashMap<String, &KitImage> = HashMap::new();
    let mut folders: HashSet<String> = plan
        .entries
        .iter()
        .filter(|entry| entry.content == Content::Folder)
        .map(|entry| key(&entry.path))
        .collect();
    for image in &kit.images {
        let parts: Vec<&str> = image.path.split('/').collect();
        if parts.iter().any(|part| part.is_empty() || kit.name_problem(part).is_some()) {
            let text = "The image can't have this name in the kit.";
            plan.findings.push(Finding::error(&image.path, text));
            continue;
        }
        let path = format!("{root}/{}", image.path);
        // Several folders can use one image.
        match there.insert(key(&path), image) {
            Some(other) if (&other.source, other.cut) == (&image.source, image.cut) => continue,
            _ => {}
        }
        let mut folder = root.clone();
        for part in &parts[..parts.len() - 1] {
            folder = format!("{folder}/{part}");
            if folders.insert(key(&folder)) {
                insert(plan, Entry { path: folder.clone(), content: Content::Folder });
                if kit.hides_images {
                    let path = match kit.nfo_place {
                        NfoPlace::Beside => format!("{folder}.nfo"),
                        NfoPlace::Inside => format!("{folder}/{part}.nfo"),
                    };
                    let content = Content::Nfo(HIDDEN.to_vec());
                    insert(plan, Entry { path, content });
                }
            }
        }
        let source = image.source.clone();
        let content = match image.cut {
            Some(cut) => Content::CutImage(source, cut),
            None => Content::Image(source),
        };
        insert(plan, Entry { path, content });
    }
}

/// Adds an entry behind everything else in its folder, so that the list still
/// reads as a tree.
fn insert(plan: &mut Plan, entry: Entry) {
    let folder = entry.path.rsplit_once('/').map_or("", |(folder, _)| folder);
    let (folder, inside) = (key(folder), format!("{}/", key(folder)));
    let last = plan.entries.iter().rposition(|other| {
        let other = key(&other.path);
        other == folder || other.starts_with(&inside)
    });
    plan.entries.insert(last.map_or(plan.entries.len(), |last| last + 1), entry);
}

/// Finds NFO files that refer to an image that is not in the kit.
fn check_bitmaps(plan: &mut Plan) {
    let files: HashSet<String> = plan
        .entries
        .iter()
        .filter(|entry| entry.content != Content::Folder)
        .map(|entry| key(&entry.path))
        .collect();
    let mut findings = Vec::new();
    for entry in &plan.entries {
        let Content::Nfo(contents) = &entry.content else { continue };
        let text = String::from_utf8_lossy(contents);
        let bitmap = text.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            name.trim().eq_ignore_ascii_case("bitmap").then(|| value.trim().replace('\\', "/"))
        });
        let Some(bitmap) = bitmap.filter(|bitmap| !bitmap.is_empty()) else { continue };
        let beside = entry.path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let found = [beside, plan.kit_name.as_str()]
            .iter()
            .any(|base| resolve(base, &bitmap).is_some_and(|path| files.contains(&key(&path))));
        if !found {
            let text = format!("It uses the image {bitmap}, which is not in the kit.");
            findings.push(Finding::warning(&entry.path, text));
        }
    }
    plan.findings.extend(findings);
}

fn resolve(base: &str, relative: &str) -> Option<String> {
    let mut parts: Vec<&str> = base.split('/').filter(|part| !part.is_empty()).collect();
    for part in relative.split('/') {
        match part {
            "." => {}
            ".." => drop(parts.pop()?),
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

/// Where a kit is written, and in which form.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Target {
    pub destination: PathBuf,
    pub folder: bool,
    pub zip: bool,
}

/// What an export must never touch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Protected {
    /// All samples of the project, exported or not, and other files it uses.
    pub files: Vec<PathBuf>,
    pub project_folder: PathBuf,
}

/// How a plan fits the disk.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Check {
    /// Sizes of the sources, by position in the plan.
    pub sizes: HashMap<usize, u64>,
    /// Samples whose file is gone, by position in the plan.
    pub missing: HashSet<usize>,
    /// The kit's folder is already there.
    pub folder_exists: bool,
    /// Files that would be replaced, as paths from the destination.
    pub existing: Vec<String>,
    /// What an earlier export made for images and this one doesn't have: small
    /// NFO files, and the empty folders they belong to.
    pub outdated: Vec<String>,
    /// A kit name that is still free, when this one is not.
    pub free_name: Option<String>,
    pub findings: Vec<Finding>,
}

impl Check {
    pub fn bytes(&self) -> u64 {
        self.sizes.values().sum()
    }
}

/// The plan with whole copies of the samples that can't be read to shorten them.
/// Every entry keeps its position.
fn with_whole_copies(plan: &Plan) -> (Plan, Vec<Finding>) {
    let mut plan = plan.clone();
    let mut findings = Vec::new();
    for index in 0..plan.entries.len() {
        let Entry { path, content: Content::TrimmedSample(source, trim, true) } =
            &plan.entries[index]
        else {
            continue;
        };
        if !source.is_file() {
            continue;
        }
        let Err(error) = audio_trim::estimate(source, *trim) else { continue };
        // Not a WAV any more, unless the sample is one.
        let ending = source.extension().and_then(|ending| ending.to_str()).unwrap_or_default();
        let path = if key(path).ends_with(&format!(".{}", key(ending))) {
            path.clone()
        } else {
            format!("{}.{ending}", path.strip_suffix(".wav").unwrap_or(path))
        };
        let taken = |(at, other): (usize, &Entry)| at != index && key(&other.path) == key(&path);
        if plan.entries.iter().enumerate().any(taken) {
            continue;
        }
        let text = format!("Copied whole. It can't be shortened, because {error}.");
        findings.push(Finding::warning(&path, text));
        let content = Content::Sample(source.clone());
        plan.entries[index] = Entry { path, content };
    }
    (plan, findings)
}

/// Compares a plan with the disk. Slow for large kits, so not for the GUI
/// thread. Changes nothing.
pub fn check(plan: &Plan, target: &Target, protected: &Protected) -> Check {
    let (plan, findings) = with_whole_copies(plan);
    let plan = &plan;
    let mut check = Check { findings, ..Check::default() };
    let kit = &plan.kit_name;
    let mut errors = Vec::new();
    if !target.folder && !target.zip {
        errors.push(Finding::error("", "Choose a folder, a ZIP or both."));
    }
    if !target.destination.is_absolute() {
        errors.push(Finding::error("", "Choose where to export to."));
    } else if target.destination.exists() && !target.destination.is_dir() {
        errors.push(Finding::error("", "The destination is a file, not a folder."));
    }

    for (index, entry) in plan.entries.iter().enumerate() {
        let Some(source) = entry.source() else { continue };
        match fs::metadata(source) {
            Ok(found) if found.is_file() => {
                let mut size = found.len();
                if matches!(entry.content, Content::Image(_) | Content::CutImage(..)) {
                    match (image_engine::dimensions(source), &entry.content) {
                        (Ok([width, height]), Content::CutImage(_, cut)) => {
                            // A guess: files grow with the number of pixels.
                            let pixels = |[a, b]: [u32; 2]| (u64::from(a) * u64::from(b)).max(1);
                            size = size.saturating_mul(pixels(cut.size)) / pixels([width, height]);
                        }
                        (Ok(_), _) => {}
                        // It has to be read to be cut, so the export would fail.
                        (Err(error), Content::CutImage(..)) => {
                            let text = format!("The image can't be used, because {error}.");
                            errors.push(Finding::error(&entry.path, text));
                        }
                        (Err(error), _) => {
                            let text = format!("The image may not show, because {error}.");
                            check.findings.push(Finding::warning(&entry.path, text));
                        }
                    }
                }
                if let Content::TrimmedSample(_, trim, _) = &entry.content {
                    match audio_trim::estimate(source, *trim) {
                        Ok(made) => size = made,
                        Err(error) => {
                            let text = format!("The sample can't be trimmed, because {error}.");
                            errors.push(Finding::error(&entry.path, text));
                        }
                    }
                }
                check.sizes.insert(index, size);
            }
            _ if entry.content.is_sample() => {
                check.missing.insert(index);
                let text = format!("Left out, because {} is gone.", source.display());
                check.findings.push(Finding::warning(&entry.path, text));
            }
            _ => {
                let text = format!("The image {} is gone.", source.display());
                errors.push(Finding::error(&entry.path, text));
            }
        }
    }
    if !check.missing.is_empty() && check.missing.len() == plan.samples() {
        errors.push(Finding::error("", "None of the samples can be found."));
    }

    // Without a usable name or place, paths would mean something else.
    if !target.destination.is_absolute() || filename_problem(kit).is_some() {
        check.findings.extend(errors);
        return check;
    }
    let folder = target.destination.join(kit);
    if target.folder {
        let project = real_path(&protected.project_folder);
        if real_path(&folder).starts_with(&project) {
            let text = "This is inside the project's own folder. Choose another destination.";
            errors.push(Finding::error(folder.display().to_string(), text));
        }
        check.folder_exists = folder.is_dir();
        for entry in &plan.entries {
            let path = join(&target.destination, &entry.path);
            if path.as_os_str().to_string_lossy().encode_utf16().count() > MAX_PATH {
                let text = format!(
                    "With the destination it is longer than {MAX_PATH} characters, which many programs can't open."
                );
                errors.push(Finding::error(&entry.path, text));
            }
            // Nothing can be in a folder that is not there.
            if !check.folder_exists && entry.path.contains('/') {
                continue;
            }
            let Ok(found) = path.symlink_metadata() else { continue };
            match (entry.content == Content::Folder, path.is_dir()) {
                (true, true) => {}
                (true, false) => {
                    errors.push(Finding::error(&entry.path, "A file with this name is in the way."))
                }
                (false, true) if !found.is_symlink() => errors
                    .push(Finding::error(&entry.path, "A folder with this name is in the way.")),
                (false, _) => check.existing.push(entry.path.clone()),
            }
        }
    }
    if target.folder && check.folder_exists {
        let guard = Guard::new(protected);
        check.outdated = outdated(plan, &target.destination);
        check.outdated.retain(|path| !guard.covers(&join(&target.destination, path)));
    }
    let zip = format!("{kit}.zip");
    if target.zip {
        let path = target.destination.join(&zip);
        if path.is_dir() {
            errors.push(Finding::error(&zip, "A folder with this name is in the way."));
        } else if path.symlink_metadata().is_ok() {
            check.existing.push(zip);
        }
    }

    if !check.existing.is_empty() {
        let guard = Guard::new(protected);
        for path in &check.existing {
            if guard.covers(&join(&target.destination, path)) {
                let text = "This would replace a file that the project uses. Choose another name or destination.";
                errors.push(Finding::error(path, text));
            }
        }
    }
    if check.folder_exists || !check.existing.is_empty() {
        check.free_name = (2..1000).map(|number| format!("{kit} ({number})")).find(|name| {
            ["", ".zip", ".nfo"].iter().all(|end| {
                target.destination.join(format!("{name}{end}")).symlink_metadata().is_err()
            })
        });
    }
    for left in leftovers(&target.destination) {
        let text = "Left behind by an export that was cut off. It can hold files that were being replaced. Look inside before you delete it.";
        check.findings.push(Finding::warning(left.display().to_string(), text));
    }
    // What has to be solved goes first.
    errors.append(&mut check.findings);
    check.findings = errors;
    check
}

/// Finds folders for images that go by another name now. With them, FL Studio
/// would show an image twice. Only what an export wrote itself counts: a folder
/// with nothing in it, and an NFO file with nothing of the user's.
fn outdated(plan: &Plan, destination: &Path) -> Vec<String> {
    let planned: HashSet<String> = plan.entries.iter().map(|entry| key(&entry.path)).collect();
    let mut found = Vec::new();
    for around in plan.entries.iter().filter(|entry| entry.content == Content::Folder) {
        let Ok(inside) = fs::read_dir(join(destination, &around.path)) else { continue };
        for folder in inside.flatten() {
            let Ok(name) = folder.file_name().into_string() else { continue };
            let path = format!("{}/{name}", around.path);
            // The type is that of a link itself, not of where it leads.
            let is_folder = folder.file_type().is_ok_and(|kind| kind.is_dir());
            if !is_folder || !is_cover_name(&name) || planned.contains(&key(&path)) {
                continue;
            }
            let Ok(inner) = fs::read_dir(folder.path()) else { continue };
            let inner: Vec<_> = inner.flatten().map(|entry| entry.file_name()).collect();
            let nfo = match inner.as_slice() {
                [] => format!("{path}.nfo"),
                [only] if *only == *format!("{name}.nfo") => format!("{path}/{name}.nfo"),
                _ => continue,
            };
            let text = fs::read(join(destination, &nfo)).map(|bytes| Nfo::from_bytes(&bytes));
            if !planned.contains(&key(&nfo)) && text.is_ok_and(|nfo| is_cover_nfo(&nfo)) {
                found.extend([nfo, path]);
            }
        }
    }
    found.sort_by(|a, b| b.cmp(a));
    found
}

/// Whether an NFO file has an image and nothing that the export doesn't write.
pub(super) fn is_cover_nfo(nfo: &Nfo) -> bool {
    let own = [Field::Color, Field::SortGroup, Field::Bitmap];
    let known = |line: &str| {
        line.split_once('=').is_some_and(|(name, _)| {
            own.iter().any(|field| field.key().eq_ignore_ascii_case(name.trim()))
        })
    };
    nfo.text().lines().filter(|line| !line.trim().is_empty()).all(known)
        && nfo.number(Field::SortGroup).is_some_and(|group| group >= LOWEST)
        && nfo.get(Field::Bitmap).is_some_and(|path| path.contains("images/"))
}

fn leftovers(destination: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(destination) else { return Vec::new() };
    entries
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(STAGING))
        .map(|entry| entry.path())
        .collect()
}

/// Joins with the separator of the system, so that paths read well.
pub(super) fn join(folder: &Path, path: &str) -> PathBuf {
    path.split('/').fold(folder.to_path_buf(), |path, part| path.join(part))
}

/// The path without links, also when its last parts do not exist yet.
pub(super) fn real_path(path: &Path) -> PathBuf {
    if let Ok(real) = path.canonicalize() {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real_path(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// Recognizes protected files, however their path is written.
struct Guard(HashSet<PathBuf>);

impl Guard {
    fn new(protected: &Protected) -> Self {
        Self(protected.files.iter().filter_map(|file| file.canonicalize().ok()).collect())
    }

    fn covers(&self, path: &Path) -> bool {
        match path.canonicalize() {
            Ok(real) => self.0.contains(&real),
            // A broken link is nobody's sample. Anything else is not worth a guess.
            Err(error) => error.kind() != io::ErrorKind::NotFound,
        }
    }
}

/// An export that the user has agreed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportWork {
    pub plan: Plan,
    pub target: Target,
    pub protected: Protected,
    /// The user agreed to add to a kit folder that is already there.
    pub into_existing: bool,
    /// Files the user agreed to replace, as in [`Check::existing`].
    pub replace: Vec<String>,
    /// What the user agreed to remove, as in [`Check::outdated`].
    pub remove: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Done {
    pub folder: Option<PathBuf>,
    pub zip: Option<PathBuf>,
    pub samples: usize,
    /// Samples whose file was gone.
    pub left_out: Vec<String>,
    pub bytes: u64,
    /// A temporary folder that could not be removed.
    pub leftover: Option<PathBuf>,
}

#[derive(Debug, Error)]
pub enum ExportError {
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Refused(String),
    #[error("{path}: {}", reason(error))]
    Disk { path: String, error: io::Error },
    /// Files that were replaced could not all be put back.
    #[error("{cause}. Some files could not be put back. They are in {}", folder.display())]
    NotRestored { cause: Box<ExportError>, folder: PathBuf },
}

pub(super) fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull => "the disk is full".to_owned(),
        io::ErrorKind::PermissionDenied => "the file or folder is protected".to_owned(),
        io::ErrorKind::NotFound => "it is not there any more".to_owned(),
        _ => error.to_string(),
    }
}

type Result<T> = std::result::Result<T, ExportError>;

trait At<T> {
    fn at(self, path: impl ToString) -> Result<T>;
}

impl<T> At<T> for io::Result<T> {
    fn at(self, path: impl ToString) -> Result<T> {
        self.map_err(|error| ExportError::Disk { path: path.to_string(), error })
    }
}

#[derive(Debug)]
pub enum ExportEvent {
    Progress { done: usize, total: usize, current: String },
    Finished(Result<Done>),
}

/// An export on a worker thread.
#[derive(Debug)]
pub struct ExportJob {
    pub events: Receiver<ExportEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ExportJob {
    pub fn start(work: ExportWork, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        let worker = std::thread::Builder::new().name("exporter".to_owned()).spawn(move || {
            let mut last_update: Option<Instant> = None;
            let result = run(&work, &cancelled, |done, total, current| {
                if last_update.is_none_or(|last| last.elapsed() >= UPDATE_EVERY) {
                    last_update = Some(Instant::now());
                    let current = current.to_owned();
                    let _ = sender.send(ExportEvent::Progress { done, total, current });
                    wake();
                }
            });
            // Fails only when the app has closed in the meantime.
            let _ = sender.send(ExportEvent::Finished(result));
            wake();
        })?;
        Ok(Self { events, cancel, worker: Some(worker) })
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn join(&mut self) {
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the exporter panicked");
        }
    }
}

/// Exports a kit. When this fails, nothing in the destination has changed.
pub fn run(
    work: &ExportWork,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<Done> {
    let ExportWork { target, protected, .. } = work;
    let plan = &with_whole_copies(&work.plan).0;
    // The disk can have changed since the user saw the preview.
    let check = check(plan, target, protected);
    if let Some(problem) = plan.findings.iter().chain(&check.findings).find(|f| f.blocks) {
        let about = if problem.about.is_empty() { "" } else { ": " };
        let text = problem.text.trim_end_matches('.');
        return Err(ExportError::Refused(format!("{}{about}{text}", problem.about)));
    }
    if check.folder_exists && !work.into_existing {
        let text = format!("a folder named “{}” is already there", plan.kit_name);
        return Err(ExportError::Refused(text));
    }
    let agreed: HashSet<String> = work.replace.iter().map(|path| key(path)).collect();
    if let Some(path) = check.existing.iter().find(|path| !agreed.contains(&key(path))) {
        return Err(ExportError::Refused(format!("{path} is already there")));
    }

    let entries: Vec<&Entry> = plan
        .entries
        .iter()
        .enumerate()
        .filter(|(index, _)| !check.missing.contains(index))
        .map(|(_, entry)| entry)
        .collect();
    let destination = &target.destination;
    fs::create_dir_all(destination).at(destination.display())?;
    let staging = Staging::create(destination)?;
    let mut writer = Writer {
        cancel,
        done: 0,
        total: entries.iter().filter(|entry| entry.content != Content::Folder).count()
            * (usize::from(target.folder) + usize::from(target.zip)),
        progress: &mut progress,
    };

    let result = prepare(&entries, target, &plan.kit_name, &staging, &mut writer);
    let moves = match result {
        Ok(moves) => moves,
        Err(error) => {
            staging.remove();
            return Err(error);
        }
    };
    let mut remove = check.outdated.clone();
    remove.retain(|path| work.remove.contains(path));
    let mut commit = Commit {
        staging: &staging.0,
        agreed,
        remove,
        folders: Vec::new(),
        moved: Vec::new(),
        removed: Vec::new(),
    };
    if let Err(cause) = commit.run(target, &entries, moves, &Guard::new(protected)) {
        return Err(if commit.undo() {
            staging.remove();
            cause
        } else {
            ExportError::NotRestored { cause: Box::new(cause), folder: staging.0 }
        });
    }
    let folder = staging.0.clone();
    let leftover = (!staging.remove()).then_some(folder);
    let left_out =
        plan.entries.iter().enumerate().filter(|(index, _)| check.missing.contains(index));
    let done = Done {
        folder: target.folder.then(|| destination.join(&plan.kit_name)),
        zip: target.zip.then(|| destination.join(format!("{}.zip", plan.kit_name))),
        samples: plan.samples() - check.missing.len(),
        left_out: left_out.map(|(_, entry)| entry.path.clone()).collect(),
        bytes: check.bytes(),
        leftover,
    };
    tracing::info!(samples = done.samples, destination = %destination.display(), "kit exported");
    Ok(done)
}

/// A folder in the destination, and so on the same drive, for unfinished files.
struct Staging(PathBuf);

impl Staging {
    fn create(destination: &Path) -> Result<Self> {
        let process = std::process::id();
        let mut number = 1;
        loop {
            let path = destination.join(format!("{STAGING}{process}-{number}"));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
                Err(error) => return Err(error).at(destination.display()),
            }
        }
    }

    /// Returns whether it is gone.
    fn remove(&self) -> bool {
        fs::remove_dir_all(&self.0)
            .inspect_err(|error| {
                tracing::warn!(%error, path = %self.0.display(), "temporary folder not removed");
            })
            .is_ok()
    }
}

struct Writer<'a> {
    cancel: &'a AtomicBool,
    done: usize,
    total: usize,
    progress: &'a mut dyn FnMut(usize, usize, &str),
}

impl Writer<'_> {
    fn next(&mut self, entry: &Entry) {
        self.done += 1;
        (self.progress)(self.done, self.total, entry.name());
    }

    /// Copies in pieces, so that cancelling does not wait for a large file.
    fn copy(&self, from: &Path, to: &mut impl Write) -> Result<()> {
        let mut source = File::open(from).at(from.display())?;
        let expected = source.metadata().at(from.display())?.len();
        let mut buffer = vec![0; 256 * 1024];
        let mut copied = 0;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(ExportError::Cancelled);
            }
            let count = match source.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error).at(from.display()),
            };
            to.write_all(&buffer[..count]).at("The destination")?;
            copied += count as u64;
        }
        if copied != expected {
            let text = format!("{} changed while it was copied", from.display());
            return Err(ExportError::Refused(text));
        }
        Ok(())
    }
}

/// A finished file in the staging folder, and where it goes.
struct Move {
    from: PathBuf,
    /// From the destination, with `/` between levels.
    to: String,
}

fn prepare(
    entries: &[&Entry],
    target: &Target,
    kit: &str,
    staging: &Staging,
    writer: &mut Writer<'_>,
) -> Result<Vec<Move>> {
    let mut moves = Vec::new();
    if target.folder {
        for (index, entry) in entries.iter().enumerate() {
            if entry.content == Content::Folder {
                continue;
            }
            writer.next(entry);
            let from = staging.0.join(index.to_string());
            let mut file = File::create_new(&from).at(&entry.path)?;
            match &entry.content {
                Content::Nfo(contents) => file.write_all(contents).at(&entry.path)?,
                Content::Sample(source) | Content::Image(source) => {
                    writer.copy(source, &mut file)?;
                }
                Content::TrimmedSample(source, trim, _) => {
                    trimmed(source, *trim, writer.cancel)?
                        .write(&mut file, writer.cancel)
                        .map_err(|error| not_trimmed(source, error))?;
                }
                Content::CutImage(source, cut) => {
                    file.write_all(&cut_image(source, cut)?).at(&entry.path)?;
                }
                Content::Folder => {}
            }
            moves.push(Move { from, to: entry.path.clone() });
        }
    }
    if target.zip {
        let to = format!("{kit}.zip");
        let from = staging.0.join("kit.zip");
        write_zip(entries, &from, &moves, writer)?;
        moves.push(Move { from, to });
    }
    Ok(moves)
}

fn trimmed(source: &Path, trim: Trim, cancel: &AtomicBool) -> Result<Wav> {
    Wav::new(source, trim, cancel).map_err(|error| not_trimmed(source, error))
}

fn not_trimmed(source: &Path, error: TrimError) -> ExportError {
    match error {
        TrimError::Cancelled => ExportError::Cancelled,
        TrimError::Write(error) => ExportError::Disk { path: "The destination".to_owned(), error },
        _ => ExportError::Refused(format!("{} can't be trimmed: {error}", source.display())),
    }
}

fn cut_image(source: &Path, cut: &Cut) -> Result<Vec<u8>> {
    image_engine::cut(source, cut)
        .map_err(|error| ExportError::Refused(format!("{}: {error}", source.display())))
}

/// Uses the copies that were just made, if there are any, so that the folder
/// and the ZIP are sure to be the same.
fn write_zip(
    entries: &[&Entry],
    path: &Path,
    copies: &[Move],
    writer: &mut Writer<'_>,
) -> Result<()> {
    let failed = |error: zip::result::ZipError| ExportError::Disk {
        path: "The ZIP".to_owned(),
        error: error.into(),
    };
    let copies: HashMap<&str, &Path> =
        copies.iter().map(|copy| (copy.to.as_str(), copy.from.as_path())).collect();
    let file = File::create_new(path).at("The ZIP")?;
    let mut zip = ZipWriter::new(io::BufWriter::new(file));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(zip_time(now()));
    for entry in entries {
        let made = match &entry.content {
            Content::CutImage(..) | Content::TrimmedSample(..) => None,
            _ => entry.source(),
        };
        let Some(source) = copies.get(entry.path.as_str()).copied().or(made) else {
            match &entry.content {
                Content::CutImage(source, cut) => {
                    writer.next(entry);
                    let contents = cut_image(source, cut)?;
                    zip.start_file(entry.path.as_str(), options).map_err(failed)?;
                    zip.write_all(&contents).at("The ZIP")?;
                }
                Content::TrimmedSample(source, trim, _) => {
                    writer.next(entry);
                    let wav = trimmed(source, *trim, writer.cancel)?;
                    let options = options.large_file(wav.size() >= LARGE_FILE);
                    zip.start_file(entry.path.as_str(), options).map_err(failed)?;
                    wav.write(&mut zip, writer.cancel)
                        .map_err(|error| not_trimmed(source, error))?;
                }
                Content::Nfo(contents) => {
                    writer.next(entry);
                    zip.start_file(entry.path.as_str(), options).map_err(failed)?;
                    zip.write_all(contents).at("The ZIP")?;
                }
                _ => zip.add_directory(entry.path.as_str(), options).map_err(failed)?,
            }
            continue;
        };
        writer.next(entry);
        let size = fs::metadata(source).at(source.display())?.len();
        let options = options.large_file(size >= LARGE_FILE);
        zip.start_file(entry.path.as_str(), options).map_err(failed)?;
        writer.copy(source, &mut zip)?;
    }
    let file = zip.finish().map_err(failed)?;
    file.into_inner()
        .map_err(io::IntoInnerError::into_error)
        .at("The ZIP")?
        .sync_all()
        .at("The ZIP")
}

/// The time as a ZIP stores it. In UTC, because ZIP has no time zones.
pub(super) fn zip_time(seconds: i64) -> DateTime {
    let days = seconds.div_euclid(86_400);
    let time = seconds.rem_euclid(86_400);
    // Counts days from 1 March of year 0, so that leap days come last.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day = shifted.rem_euclid(146_097);
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let day = day - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    u16::try_from(year)
        .ok()
        .and_then(|year| {
            let (month, day) = (month as u8, day as u8);
            let (hour, minute) = ((time / 3600) as u8, (time / 60 % 60) as u8);
            DateTime::from_date_and_time(year, month, day, hour, minute, (time % 60) as u8).ok()
        })
        .unwrap_or_default()
}

/// Moves finished files into place, and remembers how to undo that.
struct Commit<'a> {
    staging: &'a Path,
    agreed: HashSet<String>,
    /// Files and empty folders of an earlier export.
    remove: Vec<String>,
    /// Folders that were made.
    folders: Vec<PathBuf>,
    /// Files that were moved, and where the old file went.
    moved: Vec<(PathBuf, Option<PathBuf>)>,
    /// Folders that were removed.
    removed: Vec<PathBuf>,
}

impl Commit<'_> {
    fn run(
        &mut self,
        target: &Target,
        entries: &[&Entry],
        moves: Vec<Move>,
        guard: &Guard,
    ) -> Result<()> {
        if target.folder {
            for entry in entries.iter().filter(|entry| entry.content == Content::Folder) {
                let path = join(&target.destination, &entry.path);
                match fs::create_dir(&path) {
                    Ok(()) => self.folders.push(path),
                    Err(_) if path.is_dir() => {}
                    Err(error) => return Err(error).at(&entry.path),
                }
            }
        }
        for (index, Move { from, to }) in moves.into_iter().enumerate() {
            let path = join(&target.destination, &to);
            let mut old = None;
            if path.symlink_metadata().is_ok() {
                // Someone else may have put it there a moment ago.
                if !self.agreed.contains(&key(&to)) || guard.covers(&path) {
                    return Err(ExportError::Refused(format!("{to} is already there")));
                }
                let backup = self.staging.join(format!("old-{index}"));
                rename(&path, &backup).at(&to)?;
                old = Some(backup);
            }
            // Noted first, so that the old file comes back if the move fails.
            let result = rename(&from, &path);
            if result.is_ok() || old.is_some() {
                self.moved.push((path, old));
            }
            result.at(&to)?;
        }
        for (index, to) in std::mem::take(&mut self.remove).into_iter().enumerate() {
            let path = join(&target.destination, &to);
            if path.is_dir() {
                // Only works while it is empty.
                match fs::remove_dir(&path) {
                    Ok(()) => self.removed.push(path),
                    Err(error) => tracing::warn!(%error, path = %path.display(), "folder stays"),
                }
            } else {
                let backup = self.staging.join(format!("removed-{index}"));
                rename(&path, &backup).at(&to)?;
                self.moved.push((path, Some(backup)));
            }
        }
        Ok(())
    }

    /// Puts everything back. Returns whether that worked for every old file.
    fn undo(&mut self) -> bool {
        let mut restored = true;
        for folder in self.removed.drain(..).rev() {
            restored &= fs::create_dir(folder).is_ok();
        }
        for (index, (path, old)) in self.moved.drain(..).enumerate().rev() {
            // Aside instead of deleted: it goes with the staging folder.
            let aside = self.staging.join(format!("undone-{index}"));
            if path.symlink_metadata().is_ok()
                && let Err(error) = rename(&path, &aside)
            {
                tracing::error!(%error, path = %path.display(), "exported file not removed");
            }
            if let Some(old) = old
                && let Err(error) = rename(&old, &path)
            {
                tracing::error!(%error, path = %path.display(), "old file not put back");
                restored = false;
            }
        }
        for folder in self.folders.drain(..).rev() {
            // Only works while it is empty, so nothing of the user's is lost.
            let _ = fs::remove_dir(folder);
        }
        restored
    }
}

/// Never overwrites. Waits a little for virus scanners, which hold on to new
/// files.
pub(super) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match renamore::rename_exclusive_fallback(from, to) {
            Ok(_) => return Ok(()),
            // Access denied, and sharing violation.
            Err(error)
                if cfg!(windows) && tries < 20 && matches!(error.raw_os_error(), Some(5 | 32)) =>
            {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: i64, name: &str) -> KitSample {
        KitSample {
            id,
            source: format!("/{id}").into(),
            name: name.to_owned(),
            proposal: None,
            trim: None,
            or_whole: false,
        }
    }

    fn folder(name: &str, samples: Vec<KitSample>) -> KitFolder {
        KitFolder { name: name.to_owned(), samples, ..KitFolder::default() }
    }

    fn kit(folders: Vec<KitFolder>) -> Kit {
        let root = KitFolder { name: "KIT".to_owned(), folders, ..KitFolder::default() };
        Kit { root, number_repeats: true, ..Kit::default() }
    }

    fn paths(plan: &Plan) -> Vec<&str> {
        plan.entries.iter().map(|entry| entry.path.as_str()).collect()
    }

    #[test]
    fn repeats_are_numbered_without_taking_other_names() {
        let names = ["Kick.wav", "KICK.wav", "Kick (2).wav", "kick.WAV"];
        let samples = names.iter().enumerate().map(|(i, name)| sample(i as i64, name)).collect();
        let mut kit = kit(vec![folder("Kicks", samples)]);
        let found = plan(&kit);
        assert_eq!(
            paths(&found)[2..],
            [
                "KIT/Kicks/Kick.wav",
                "KIT/Kicks/KICK (3).wav",
                "KIT/Kicks/Kick (2).wav",
                "KIT/Kicks/kick (4).WAV"
            ]
        );
        assert_eq!(found.findings, []);

        kit.number_repeats = false;
        let found = plan(&kit);
        assert_eq!(found.findings.iter().filter(|finding| finding.blocks).count(), 3);
    }

    #[test]
    fn nfo_files_go_beside_or_inside() {
        let mut kicks = folder("Kicks", vec![sample(1, "a.wav")]);
        kicks.nfo = Some(b"Bitmap=images\\KICKS.png\r\n".to_vec());
        let mut kit = kit(vec![kicks]);
        kit.root.nfo = Some(b"Bitmap=images/gone.png".to_vec());
        let source = PathBuf::from("/k.png");
        kit.images = vec![
            KitImage { path: "images/kicks.png".into(), source: source.clone(), cut: None },
            KitImage { path: "images/kicks.png".into(), source, cut: None },
        ];
        let found = plan(&kit);
        assert_eq!(
            paths(&found),
            [
                "KIT",
                "KIT/Kicks",
                "KIT/Kicks/a.wav",
                "KIT/Kicks.nfo",
                "KIT/images",
                "KIT/images/kicks.png",
                "KIT.nfo"
            ]
        );
        assert_eq!(found.findings.len(), 1);
        assert_eq!(
            (found.findings[0].about.as_str(), found.findings[0].blocks),
            ("KIT.nfo", false)
        );

        let source = PathBuf::from("/deep.png");
        kit.images.push(KitImage { path: "Kicks/images/deep.png".into(), source, cut: None });
        assert_eq!(paths(&plan(&kit))[3..5], ["KIT/Kicks/images", "KIT/Kicks/images/deep.png"]);

        kit.nfo_place = NfoPlace::Inside;
        assert!(paths(&plan(&kit)).contains(&"KIT/Kicks/Kicks.nfo"));
        assert!(paths(&plan(&kit)).contains(&"KIT/KIT.nfo"));

        kit.images[1].source = "/other.png".into();
        assert!(plan(&kit).findings.iter().any(|finding| finding.blocks), "two images, one name");
        kit.images[1].path = "../x.png".into();
        assert!(plan(&kit).findings.iter().any(|finding| finding.blocks), "outside the kit");
    }

    #[test]
    fn bad_names_block() {
        for name in ["", "a/b", "..", "CON"] {
            let mut kit = kit(vec![folder("Kicks", vec![sample(1, "a.wav")])]);
            kit.root.name = name.to_owned();
            assert!(plan(&kit).findings.iter().any(|finding| finding.blocks), "{name}");
        }
        assert!(plan(&kit(Vec::new())).findings[0].blocks, "nothing to export");
    }

    #[test]
    fn dates_are_right() {
        for (seconds, expected) in [
            (1_709_210_096, (2024, 2, 29, 12, 34, 56)),
            (1_798_510_800, (2026, 12, 29, 2, 20, 0)),
            (951_868_800, (2000, 3, 1, 0, 0, 0)),
        ] {
            let time = zip_time(seconds);
            let found =
                (time.year(), time.month(), time.day(), time.hour(), time.minute(), time.second());
            assert_eq!(found, expected);
        }
    }
}
