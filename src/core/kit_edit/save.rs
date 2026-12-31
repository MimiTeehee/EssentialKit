//! Saves an edited kit back into its folder.
//!
//! [`snapshot`] takes what is needed from the project. [`compare`] works out
//! where every file belongs and how to get there. Files that the project has are
//! recognized by their place when the kit was read, so a renamed sample is moved
//! and not written again. All other files go where their folder goes.
//! `transaction.rs` then makes the changes.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use super::{
    At, BESIDE, Cover, Disk, EditedKit, KitError, Picture, Placed, Result, Seen, Trimmed, beside,
    bitmaps, follow_from, full, inside, key, name,
    open::point_to,
    parent, refused,
    transaction::{self, Arriving, Leaving, Recovery, Source, Stamp, Work},
};
use crate::{
    core::{
        audio_trim::{self, Trim},
        export_engine::{
            Finding, HIDDEN, Kit, KitFolder, KitSample, NfoPlace, real_path, sample_names,
        },
        export_kit::{self, ExportOptions, Kept, Request, relative},
        folder_engine::Structure,
        image_engine,
        image_fit::Cut,
        library::Library,
        nfo_engine::{Field, Nfo},
    },
    utils::{
        filesystem::{safe_component, write_atomic},
        validation::{MAX_PATH, filename_problem},
    },
};

/// In the project: copies of what the saves replaced or removed.
const BACKUPS: &str = "backups";
/// In the project: a finished save that it doesn't know of yet.
const FINISHED: &str = "saved-kit.toml";

/// What a save needs from the project.
#[derive(Debug, Clone)]
pub struct Snapshot {
    before: EditedKit,
    /// How the kit will be. Its `files` are read from the disk after the save.
    after: EditedKit,
    /// Name of the kit's folder after the save.
    kit: String,
    project: PathBuf,
    revision: u64,
    samples: Vec<PlannedSample>,
    looks: Vec<PlannedLook>,
    pictures: Vec<PlannedPicture>,
    findings: Vec<Finding>,
}

#[derive(Debug, Clone)]
struct PlannedSample {
    id: i64,
    source: PathBuf,
    trim: Option<Trim>,
    path: String,
}

#[derive(Debug, Clone)]
struct PlannedLook {
    /// 0 is the kit itself.
    folder: i64,
    /// On the small folder inside.
    cover: bool,
    path: String,
    nfo: Nfo,
    /// The picture that `Bitmap` has to lead to.
    picture: Option<String>,
}

#[derive(Debug, Clone)]
struct PlannedPicture {
    path: String,
    source: PathBuf,
    cut: Option<Cut>,
    /// Where the kit has it already.
    old: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Add,
    Move,
    Change,
    Remove,
}

/// A line in the list that the user agrees to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub what: What,
    /// Inside the kit, or for example “Look of Kicks”.
    pub path: String,
    pub to: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    pub list: Vec<Change>,
    pub findings: Vec<Finding>,
    work: Work,
}

impl Changes {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn blocked(&self) -> bool {
        self.findings.iter().any(|finding| finding.blocks)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub edited: EditedKit,
    pub folder: PathBuf,
    /// Copies of everything that was replaced or removed.
    pub backup: Option<PathBuf>,
    pub notes: Vec<String>,
    /// Of the project, when the snapshot was taken.
    revision: u64,
    /// A temporary folder has the only note of this save.
    unknown: bool,
}

/// Where the folders of the kit went.
struct Places<'a> {
    /// By the [`key`] of the old path. `None` if the folder was deleted.
    folders: HashMap<String, Option<&'a str>>,
    /// Name of the NFO file next to the kit.
    beside: String,
}

impl<'a> Places<'a> {
    fn new(before: &EditedKit, new: &'a HashMap<i64, String>, kit: &str) -> Self {
        let place = |old: &Placed| (key(&old.path), new.get(&old.id).map(String::as_str));
        Self {
            folders: before.folders.iter().map(place).collect(),
            beside: format!("{BESIDE}{kit}.nfo"),
        }
    }

    /// The new place of something that belongs in the same folder as before. If
    /// that folder was deleted, it stays where it is, inside the next one that is
    /// left.
    fn of(&self, path: &str) -> String {
        if path.starts_with(BESIDE) {
            return self.beside.clone();
        }
        let mut around = parent(path);
        while !around.is_empty() {
            if let Some(Some(new)) = self.folders.get(&key(around)) {
                return format!("{new}{}", &path[around.len()..]);
            }
            around = parent(around);
        }
        path.to_owned()
    }
}

fn place_of(nfo: &str, folder: &str) -> NfoPlace {
    if !nfo.starts_with(BESIDE) && key(parent(nfo)) == key(folder) {
        NfoPlace::Inside
    } else {
        NfoPlace::Beside
    }
}

fn nfo_path(folder: &str, kit: &str, place: NfoPlace) -> String {
    match (place, folder) {
        (NfoPlace::Beside, "") => format!("{BESIDE}{kit}.nfo"),
        (NfoPlace::Beside, _) => format!("{folder}.nfo"),
        (NfoPlace::Inside, "") => format!("{kit}.nfo"),
        (NfoPlace::Inside, _) => inside(folder, &format!("{}.nfo", name(folder))),
    }
}

fn by_id(placed: &[Placed]) -> HashMap<i64, &str> {
    placed.iter().map(|placed| (placed.id, placed.path.as_str())).collect()
}

/// Takes what a save needs from the project. Reads nothing from the disk.
pub fn snapshot(library: &Library) -> Result<Snapshot> {
    let Some(before) = library.edited() else { return refused("this project has no kit folder") };
    let Some(structure) = library.structure() else {
        return refused("this project has no folders");
    };
    let project_options = library.export_options();
    let options = ExportOptions {
        empty_folders: true,
        images_inside: project_options.images_inside,
        nfo_place: project_options.nfo_place,
        ..ExportOptions::default()
    };
    let kit_name = structure.kit_name.clone();
    let folders: HashMap<i64, String> =
        structure.folders().iter().map(|f| (f.id, structure.path(f.id).join("/"))).collect();
    let places = Places::new(before, &folders, &kit_name);

    let kept = kept(library, structure, before, &places, &options);
    let request = Request { library, options: &options, folders: None, naming: None, nfo: None };
    let kit = export_kit::build_with(&request, Some(&kept))
        .map_err(|error| KitError::Refused(error.to_string()))?;

    let mut pictures: Vec<PlannedPicture> = Vec::new();
    let mut picture_of = HashMap::new();
    let mut after = EditedKit {
        folder: before.folder.with_file_name(&kit_name),
        id: before.id.clone(),
        saves: before.saves + 1,
        inside: options.images_inside,
        place: options.nfo_place,
        ..EditedKit::default()
    };
    for image in export_kit::images(library, structure, Some(&kept)) {
        let folder = image.folder.unwrap_or(0);
        let old = kept.images.get(&folder).and_then(|_| {
            before.pictures.iter().find(|p| p.folder == folder).map(|p| p.path.clone())
        });
        picture_of.insert(folder, image.target.clone());
        after.pictures.push(Picture {
            folder,
            path: image.target.clone(),
            covered: *kept.covered.get(&folder).unwrap_or(&options.images_inside),
            image: library.image_of(image.folder).map_or(0, |image| image.id),
            cut: image.cut,
        });
        // Several folders can show one picture.
        if !pictures.iter().any(|other| key(&other.path) == key(&image.target)) {
            let (path, source, cut) = (image.target, image.source, image.cut);
            pictures.push(PlannedPicture { path, source, cut, old });
        }
    }

    let mut walk = Walk {
        before,
        places: &places,
        options: &options,
        kit: &kit_name,
        planned: folders.values().map(|path| key(path)).collect(),
        old_samples: by_id(&before.samples),
        names: library.samples().iter().map(|s| (s.id, s.info.name.as_str())).collect(),
        pictures: picture_of,
        planned_kit: &kit,
        samples: Vec::new(),
        looks: Vec::new(),
        after,
        findings: kit.findings.clone(),
    };
    walk.folder(&kit.root, "");
    let Walk { samples, looks, after, findings, .. } = walk;
    Ok(Snapshot {
        before: before.clone(),
        after,
        kit: kit_name,
        project: library.folder().to_path_buf(),
        revision: library.revision(),
        samples,
        looks,
        pictures,
        findings,
    })
}

/// The pictures and NFO files that stay where the kit has them.
fn kept(
    library: &Library,
    structure: &Structure,
    before: &EditedKit,
    places: &Places<'_>,
    options: &ExportOptions,
) -> Kept {
    let mut kept = Kept::default();
    for old in &before.pictures {
        let folder = (old.folder != 0).then_some(old.folder);
        if folder.is_some_and(|id| structure.folder(id).is_none()) {
            continue;
        }
        let Some((image, cut)) = library.placed(folder) else { continue };
        if options.images_inside == before.inside {
            kept.covered.insert(old.folder, old.covered);
        }
        let cut = Some(cut).filter(|cut| cut.changes(image.info.dimensions()));
        if image.id == old.image && cut == old.cut {
            let path = places.of(&old.path);
            kept.taken.insert(key(&path));
            kept.images.insert(old.folder, path);
        }
    }
    if options.nfo_place == before.place {
        let folders = by_id(&before.folders);
        for nfo in &before.nfos {
            let folder = folders.get(&nfo.id).copied().unwrap_or_default();
            kept.nfo_places.insert(nfo.id, place_of(&nfo.path, folder));
        }
    }
    let ours = before.ours();
    let others = before.files.iter().filter(|seen| !ours.contains(&key(&seen.path)));
    kept.taken.extend(others.map(|seen| key(&places.of(&seen.path))));
    kept
}

impl EditedKit {
    /// Keys of the files that the project has.
    fn ours(&self) -> HashSet<String> {
        let placed = self.samples.iter().chain(&self.nfos).map(|placed| &placed.path);
        let covers = self.covers.iter().map(|cover| &cover.nfo);
        let pictures = self.pictures.iter().map(|picture| &picture.path);
        placed.chain(covers).chain(pictures).map(|path| key(path)).collect()
    }
}

/// Goes through the folders of the new kit.
struct Walk<'a> {
    before: &'a EditedKit,
    places: &'a Places<'a>,
    options: &'a ExportOptions,
    kit: &'a str,
    /// Keys of the folders that the user sees.
    planned: HashSet<String>,
    old_samples: HashMap<i64, &'a str>,
    /// What the samples are called in the project.
    names: HashMap<i64, &'a str>,
    pictures: HashMap<i64, String>,
    planned_kit: &'a Kit,
    samples: Vec<PlannedSample>,
    looks: Vec<PlannedLook>,
    after: EditedKit,
    findings: Vec<Finding>,
}

impl Walk<'_> {
    fn folder(&mut self, folder: &KitFolder, path: &str) {
        let id = folder.id.unwrap_or(0);
        if id != 0 {
            self.after.folders.push(Placed { id, path: path.to_owned() });
        }
        let mut covered = false;
        for inner in &folder.folders {
            if inner.cover {
                covered = true;
                self.cover(inner, &inside(path, &inner.name));
            } else {
                self.folder(inner, &inside(path, &inner.name));
            }
        }

        let around = if path.is_empty() { String::new() } else { format!("{path}/") };
        let names = sample_names(self.planned_kit, folder, &around, &mut self.findings);
        for (sample, mut new) in folder.samples.iter().zip(names) {
            // The project can have a tamer version of a name from the kit.
            if let Some(old) = self.old_samples.get(&sample.id).map(|old| name(old))
                && safe_component(old) == new
            {
                new = old.to_owned();
            }
            let path = inside(path, &new);
            self.after.samples.push(Placed { id: sample.id, path: path.clone() });
            if let Some(&own) = self.names.get(&sample.id)
                && own != name(&path)
            {
                self.after.numbered.push(Placed { id: sample.id, path: own.to_owned() });
            }
            let KitSample { id, trim, .. } = *sample;
            self.after.trims.extend(trim.map(|trim| Trimmed { id, trim }));
            self.samples.push(PlannedSample { id, source: sample.source.clone(), trim, path });
        }

        if let Some(nfo) = &folder.nfo {
            let place = folder.nfo_place.unwrap_or(self.options.nfo_place);
            let nfo_path = nfo_path(path, self.kit, place);
            self.after.nfos.push(Placed { id, path: nfo_path.clone() });
            let picture = self.pictures.get(&id).filter(|_| !covered).cloned();
            self.look(id, false, nfo_path, nfo, picture);
        }
    }

    fn cover(&mut self, cover: &KitFolder, path: &str) {
        let folder = cover.id.unwrap_or(0);
        let mut path = path.to_owned();
        let mut nfo = nfo_path(&path, self.kit, self.options.nfo_place);
        // Its name has a number that depends on what is beside it.
        if self.options.nfo_place == self.before.place
            && let Some(old) = self.before.covers.iter().find(|old| old.folder == folder)
            && name(&old.path).starts_with('\u{A0}') == cover.name.starts_with('\u{A0}')
            && !self.planned.contains(&key(&self.places.of(&old.path)))
        {
            path = self.places.of(&old.path);
            nfo = nfo_path(&path, self.kit, place_of(&old.nfo, &old.path));
        }
        self.after.covers.push(Cover { folder, path, nfo: nfo.clone() });
        if let Some(bytes) = &cover.nfo {
            self.look(folder, true, nfo, bytes, self.pictures.get(&folder).cloned());
        }
    }

    fn look(
        &mut self,
        folder: i64,
        cover: bool,
        path: String,
        nfo: &[u8],
        picture: Option<String>,
    ) {
        self.looks.push(PlannedLook { folder, cover, path, nfo: Nfo::from_bytes(nfo), picture });
    }
}

/// What a file is, for the list of changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sample,
    Picture,
    /// The NFO file of a folder.
    Look(i64),
    /// The NFO file that hides the pictures.
    Hidden,
    /// The project doesn't have it.
    Other,
}

/// A file of the kit after the save.
#[derive(Debug, Clone)]
struct Goal {
    path: String,
    kind: Kind,
    from: From,
}

#[derive(Debug, Clone)]
enum From {
    /// The [`key`] of where it is now.
    Old(String),
    New(Source),
}

/// Compares the kit as it should be with the disk. Slow, so not for the GUI
/// thread. Changes nothing.
pub fn compare(snapshot: &Snapshot) -> Result<Changes> {
    let root = &snapshot.before.folder;
    if !root.is_dir() {
        return refused(format!("the folder {} is not there any more", root.display()));
    }
    let disk = Disk::read(root)?;
    let new_folders =
        snapshot.after.folders.iter().map(|placed| (placed.id, placed.path.clone())).collect();
    let mut compare = Compare {
        snapshot,
        disk: &disk,
        root,
        old_kit: root.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        places: Places::new(&snapshot.before, &new_folders, &snapshot.kit),
        new_folders: &new_folders,
        goals: BTreeMap::new(),
        went: HashMap::new(),
        changed: HashMap::new(),
        kinds: HashMap::new(),
        old_nfos: HashMap::new(),
        findings: Vec::new(),
    };
    compare.others()?;
    compare.samples();
    compare.pictures()?;
    compare.looks()?;
    compare.hide_pictures();
    compare.unhide()?;
    compare.finish()
}

struct Compare<'a> {
    snapshot: &'a Snapshot,
    disk: &'a Disk,
    root: &'a Path,
    old_kit: String,
    places: Places<'a>,
    new_folders: &'a HashMap<i64, String>,
    /// By the [`key`] of the path.
    goals: BTreeMap<String, Goal>,
    /// Where files from before go, by key.
    went: HashMap<String, String>,
    /// Samples that get other audio: the old file by the new place, both keys.
    changed: HashMap<String, String>,
    /// What the files on the disk are, by key. Only those that the project has.
    kinds: HashMap<String, Kind>,
    /// Those that the project doesn't have, by key.
    old_nfos: HashMap<String, Nfo>,
    findings: Vec<Finding>,
}

impl Compare<'_> {
    fn read_nfo(&self, path: &str) -> Result<Nfo> {
        let file = full(self.root, path);
        Ok(Nfo::from_bytes(&fs::read(&file).at(file.display())?))
    }

    /// Places a file. The first one in a place keeps it, except that an NFO file
    /// of the project goes over one that it didn't read.
    fn put(&mut self, goal: Goal) {
        let at = key(&goal.path);
        if let Some(there) = self.goals.get(&at) {
            if there.kind == Kind::Other && matches!(goal.kind, Kind::Look(_)) {
                let text = "This file was there already, but RUMBLE didn't use it. It is replaced, and the backup has it.";
                self.findings.push(Finding::warning(&there.path, text));
                if let From::Old(old) = &there.from {
                    self.went.remove(old);
                }
            } else {
                let text = if there.kind == Kind::Other {
                    "The kit already has a file with this name that RUMBLE didn't open. Choose another name."
                } else {
                    "Two files would have this name. Rename one of them."
                };
                self.findings.push(Finding::error(&goal.path, text));
                return;
            }
        }
        if let From::Old(old) = &goal.from {
            self.went.insert(old.clone(), goal.path.clone());
        }
        self.goals.insert(at, goal);
    }

    fn put_old(&mut self, old: &str, path: String, kind: Kind) {
        self.put(Goal { path, kind, from: From::Old(key(old)) });
    }

    /// Everything that the project doesn't have goes along with its folder.
    fn others(&mut self) -> Result<()> {
        let before = &self.snapshot.before;
        let kinds = before.samples.iter().map(|sample| (key(&sample.path), Kind::Sample));
        let pictures = before.pictures.iter().map(|picture| (key(&picture.path), Kind::Picture));
        let covers = before.covers.iter().map(|cover| (key(&cover.nfo), Kind::Look(cover.folder)));
        let looks = before.nfos.iter().map(|nfo| (key(&nfo.path), Kind::Look(nfo.id)));
        self.kinds = kinds.chain(pictures).chain(covers).chain(looks).collect();

        for (at, seen) in &self.disk.files {
            if self.kinds.contains_key(at) {
                continue;
            }
            if at.ends_with(".nfo") {
                let nfo = self.read_nfo(&seen.path)?;
                self.old_nfos.insert(at.clone(), nfo);
            }
            self.put_old(&seen.path, self.places.of(&seen.path), Kind::Other);
        }
        Ok(())
    }

    fn samples(&mut self) {
        let old = by_id(&self.snapshot.before.samples);
        let trims = self.snapshot.before.trims();
        let in_kit = self.sources_in_kit();
        for sample in &self.snapshot.samples {
            let there = old.get(&sample.id).and_then(|old| self.disk.file(old));
            let from = match there {
                Some(old) if trims.get(&sample.id).copied() == sample.trim => From::Old(key(old)),
                _ => {
                    let source = sample.source.clone();
                    if !source.is_file() {
                        let text = format!("The sample {} is gone.", source.display());
                        self.findings.push(Finding::error(&sample.path, text));
                    }
                    let replaced = there.map(|old| full(self.root, old));
                    let own = sample.trim.map(|_| source.clone());
                    if replaced.iter().chain(&own).any(|file| in_kit.contains(&real_path(file))) {
                        let text = "The project uses a file in the kit's own folder for this, so a trim would shorten the only full one. Remove that sample from the project and import it again as a copy.";
                        self.findings.push(Finding::error(&sample.path, text));
                    }
                    if let Some(old) = there {
                        self.changed.insert(key(&sample.path), key(old));
                    }
                    From::New(match sample.trim {
                        Some(trim) => {
                            if source.is_file()
                                && let Err(error) = audio_trim::estimate(&source, trim)
                            {
                                let text = format!("The sample can't be trimmed, because {error}.");
                                self.findings.push(Finding::error(&sample.path, text));
                            }
                            Source::Trimmed(source, trim)
                        }
                        None => Source::Copy(source),
                    })
                }
            };
            self.put(Goal { path: sample.path.clone(), kind: Kind::Sample, from });
        }
    }

    /// Files of the kit that samples of the project refer to, instead of having a
    /// copy. If one of them became shorter, the next save would trim it again.
    fn sources_in_kit(&self) -> HashSet<PathBuf> {
        if self.snapshot.before.trims.is_empty() && self.snapshot.after.trims.is_empty() {
            return HashSet::new();
        }
        let root = real_path(self.root);
        let sources = self.snapshot.samples.iter().map(|sample| real_path(&sample.source));
        sources.filter(|source| source.starts_with(&root)).collect()
    }

    fn pictures(&mut self) -> Result<()> {
        for picture in &self.snapshot.pictures {
            let there = picture.old.as_ref().and_then(|old| self.disk.file(old));
            let from = match (there, picture.cut) {
                (Some(old), _) => From::Old(key(old)),
                (None, cut) => {
                    let checked = match cut {
                        Some(_) => image_engine::check(&picture.source),
                        None => match picture.source.is_file() {
                            true => Ok(()),
                            false => Err(image_engine::ImageFailure::Missing),
                        },
                    };
                    if let Err(error) = checked {
                        let text = format!("The picture can't be used, because {error}.");
                        self.findings.push(Finding::error(&picture.path, text));
                    }
                    let source = picture.source.clone();
                    From::New(match cut {
                        Some(cut) => Source::Cut(source, cut),
                        None => Source::Copy(source),
                    })
                }
            };
            self.put(Goal { path: picture.path.clone(), kind: Kind::Picture, from });
        }

        // An NFO file that the project doesn't have can use one of its pictures.
        let mut used = BTreeSet::new();
        for (at, nfo) in &self.old_nfos {
            if let Some(bitmap) = nfo.get(Field::Bitmap)
                && let Some(picture) = self.disk.picture(at, bitmap, &self.old_kit)
                && self.kinds.get(&key(picture)) == Some(&Kind::Picture)
                && !self.went.contains_key(&key(picture))
            {
                used.insert(picture.to_owned());
            }
        }
        for picture in used {
            let path = self.places.of(&picture);
            if !self.goals.contains_key(&key(&path)) {
                self.put_old(&picture, path, Kind::Picture);
            }
        }
        Ok(())
    }

    fn looks(&mut self) -> Result<()> {
        let before = &self.snapshot.before;
        for look in &self.snapshot.looks {
            let old = if look.cover {
                before.covers.iter().find(|old| old.folder == look.folder).map(|old| &old.nfo)
            } else {
                before.nfos.iter().find(|old| old.id == look.folder).map(|old| &old.path)
            };
            let old = old.and_then(|old| self.disk.file(old));
            let old = old.map(|old| self.read_nfo(old).map(|nfo| (old, nfo))).transpose()?;

            // Where `Bitmap` has to lead. A picture that couldn't be read is not in
            // the project, but it can move with its folder.
            let old_bitmap = old.as_ref().and_then(|(path, nfo)| {
                let picture = self.disk.picture(path, nfo.get(Field::Bitmap)?, &self.old_kit)?;
                self.went.get(&key(picture)).cloned()
            });
            let own_bitmap = look.nfo.get(Field::Bitmap);
            let same_bitmap = own_bitmap.is_some()
                && old.as_ref().is_some_and(|(_, nfo)| nfo.get(Field::Bitmap) == own_bitmap);
            let picture = look.picture.clone().or(old_bitmap.filter(|_| same_bitmap));

            // Some kits have `KICKS.NFO` for the folder `Kicks`.
            let place = old.as_ref().map(|(old, _)| self.places.of(old));
            let place = place.filter(|place| key(place) == key(&look.path));
            let place = place.unwrap_or_else(|| look.path.clone());
            let mut nfo = look.nfo.clone();
            if let Some(picture) = &picture
                && !self.leads(&place, own_bitmap, picture, false)
            {
                nfo.set(Field::Bitmap, &self.way(&place, picture));
            }
            let from = match old {
                Some((path, old))
                    if settings(&old) == settings(&nfo) && {
                        let bitmap = old.get(Field::Bitmap);
                        match &picture {
                            Some(picture) => {
                                let loose = self.is_from_kit(path, bitmap);
                                self.leads(&place, bitmap, picture, loose)
                            }
                            None => bitmap == nfo.get(Field::Bitmap),
                        }
                    } =>
                {
                    From::Old(key(path))
                }
                _ => From::New(Source::Bytes(nfo.to_file_text().into_bytes())),
            };
            self.put(Goal { path: place, kind: Kind::Look(look.folder), from });
        }
        Ok(())
    }

    /// Whether `Bitmap` leads to a picture once everything is in its new place.
    /// `loose` also allows paths that start in the kit and not at the NFO file.
    fn leads(&self, nfo: &str, bitmap: Option<&str>, picture: &str, loose: bool) -> bool {
        let kit = &self.snapshot.kit;
        let there = |path: &String| self.goals.contains_key(&key(path));
        let Some(bitmap) = bitmap else { return false };
        let found = match follow_from(nfo, bitmap, kit).filter(there) {
            Some(path) => Some(path),
            None if loose => bitmaps(nfo, bitmap, kit).find(there),
            None => None,
        };
        found.is_some_and(|path| key(&path) == key(picture))
    }

    /// Whether the `Bitmap` of an old NFO file only works from the kit's folder.
    fn is_from_kit(&self, nfo: &str, bitmap: Option<&str>) -> bool {
        bitmap
            .and_then(|bitmap| follow_from(nfo, bitmap, &self.old_kit))
            .is_none_or(|path| self.disk.file(&path).is_none())
    }

    fn way(&self, nfo: &str, picture: &str) -> String {
        if nfo.starts_with(BESIDE) {
            return format!("{}/{picture}", self.snapshot.kit);
        }
        let from: Vec<&str> = parent(nfo).split('/').filter(|part| !part.is_empty()).collect();
        relative(&from, picture)
    }

    /// Keeps a new folder with pictures out of FL Studio's browser.
    fn hide_pictures(&mut self) {
        let mut there: HashSet<String> =
            self.disk.dirs.values().map(|dir| key(&self.places.of(dir))).collect();
        there.extend(self.new_folders.values().map(|path| key(path)));
        for picture in &self.snapshot.pictures {
            let folder = parent(&picture.path);
            if name(folder) != image_engine::IMAGES_DIR || !there.insert(key(folder)) {
                continue;
            }
            let path = nfo_path(folder, &self.snapshot.kit, self.snapshot.after.place);
            if !self.goals.contains_key(&key(&path)) {
                let from = From::New(Source::Bytes(HIDDEN.to_vec()));
                self.put(Goal { path, kind: Kind::Hidden, from });
            }
        }
    }

    /// The NFO file that hides a folder goes when its last picture does.
    fn unhide(&mut self) -> Result<()> {
        let before = &self.snapshot.before;
        let ours: HashSet<String> = before.folders.iter().map(|folder| key(&folder.path)).collect();
        let folders: BTreeSet<&str> =
            before.pictures.iter().map(|picture| parent(&picture.path)).collect();
        for folder in folders {
            if folder.is_empty() || ours.contains(&key(folder)) || !self.disk.has_dir(folder) {
                continue;
            }
            let within = format!("{}/", key(&self.places.of(folder)));
            for place in [NfoPlace::Beside, NfoPlace::Inside] {
                let nfo = key(&nfo_path(folder, &self.old_kit, place));
                let hides = self
                    .old_nfos
                    .get(&nfo)
                    .is_some_and(|found| found.text().trim().eq_ignore_ascii_case("Visible=False"));
                let Some(goal) = self.went.get(&nfo).filter(|_| hides).map(|path| key(path)) else {
                    continue;
                };
                if self.goals.keys().any(|path| path.starts_with(&within) && *path != goal) {
                    continue;
                }
                self.goals.remove(&goal);
                self.went.remove(&nfo);
                self.kinds.insert(nfo, Kind::Hidden);
            }
        }
        Ok(())
    }

    /// The folders of the new kit, by key. Those that the user named come first,
    /// because all paths have to agree on capitals.
    fn folders(&self) -> BTreeMap<String, String> {
        let mut folders: BTreeMap<String, String> = BTreeMap::new();
        for path in self.new_folders.values() {
            folders.insert(key(path), path.clone());
        }
        for cover in &self.snapshot.after.covers {
            folders.entry(key(&cover.path)).or_insert_with(|| cover.path.clone());
        }
        // Folders that nobody made for RUMBLE stay, also if they are empty.
        let before = &self.snapshot.before;
        let ours: HashSet<String> = before
            .folders
            .iter()
            .map(|folder| &folder.path)
            .chain(before.covers.iter().map(|cover| &cover.path))
            .map(|path| key(path))
            .collect();
        let mut wanted: Vec<String> = Vec::new();
        for (at, dir) in &self.disk.dirs {
            let within = format!("{at}/");
            let next = self.disk.files.range(within.clone()..).next();
            let empty = next.is_none_or(|(file, _)| !file.starts_with(&within));
            if empty && !ours.contains(at) {
                wanted.push(self.places.of(dir));
            }
        }
        // What is there already decides before what is new.
        let is_new = |goal: &&Goal| matches!(goal.from, From::New(_));
        let files = self.goals.values().filter(|goal| !goal.path.starts_with(BESIDE));
        let (new, old): (Vec<&Goal>, Vec<&Goal>) = files.partition(is_new);
        wanted.extend(old.into_iter().chain(new).map(|goal| parent(&goal.path).to_owned()));
        for path in wanted {
            let ends = path.match_indices('/').map(|(at, _)| at).chain([path.len()]);
            for path in ends.map(|end| &path[..end]).filter(|path| !path.is_empty()) {
                let around = folders.get(&key(parent(path))).map_or("", String::as_str);
                let spelled = inside(around, name(path));
                folders.entry(key(path)).or_insert(spelled);
            }
        }
        folders
    }

    fn finish(mut self) -> Result<Changes> {
        let folders = self.folders();
        for goal in self.goals.values_mut().filter(|goal| !goal.path.starts_with(BESIDE)) {
            if let Some(folder) = folders.get(&key(parent(&goal.path))) {
                goal.path = inside(folder, name(&goal.path));
            }
        }
        let list = self.list(&folders);
        let work = self.work(&folders)?;
        self.check(&folders, &work);

        let mut list = list;
        if list.is_empty() && !work.is_empty() {
            // Nothing happens that is not in the list.
            let line = |what, path: &str| Change { what, path: path.to_owned(), to: None };
            let short = |path: &str| self.short(path);
            list.extend(work.arriving.iter().map(|file| line(What::Change, &short(&file.path))));
            list.extend(work.leaving.iter().map(|file| line(What::Change, &short(&file.path))));
            list.extend(work.make_folders.iter().map(|path| line(What::Add, &short(path))));
            list.extend(work.remove_folders.iter().map(|path| line(What::Remove, &short(path))));
        }
        // What has to be solved goes first.
        let mut findings = self.findings;
        // Remarks on settings that nobody changed would only be in the way.
        let looks_change = work.arriving.iter().any(|file| matches!(file.source, Source::Bytes(_)));
        findings.extend(
            self.snapshot
                .findings
                .iter()
                .filter(|finding| {
                    finding.blocks || looks_change || !key(&finding.about).ends_with(".nfo")
                })
                .cloned(),
        );
        findings.sort_by_key(|finding| !finding.blocks);
        Ok(Changes { list, findings, work })
    }

    /// A path from the root, as it is in the list.
    fn short(&self, path: &str) -> String {
        path.strip_prefix(&format!("{}/", self.old_kit)).unwrap_or(path).to_owned()
    }

    /// From the folder around the kit, as `transaction.rs` has it.
    fn rooted(&self, path: &str) -> String {
        match path.strip_prefix(BESIDE) {
            Some(name) => name.to_owned(),
            None => format!("{}/{path}", self.old_kit),
        }
    }

    fn work(&self, folders: &BTreeMap<String, String>) -> Result<Work> {
        let before = &self.snapshot.before;
        let Some(root) = self.root.parent() else { return refused("the kit is a whole drive") };
        let mut work = Work {
            root: root.to_path_buf(),
            kit: self.old_kit.clone(),
            rename_to: (self.snapshot.kit != self.old_kit).then(|| self.snapshot.kit.clone()),
            id: before.id.clone(),
            backups: self.snapshot.project.join(BACKUPS),
            note: note(&self.snapshot.after)?,
            ..Work::default()
        };
        let mut stays = HashSet::new();
        for goal in self.goals.values() {
            let source = match &goal.from {
                From::Old(old) => {
                    let old_path = &self.disk.files[old].path;
                    if *old_path == goal.path {
                        stays.insert(old.as_str());
                        continue;
                    }
                    Source::Moved(self.rooted(old_path))
                }
                From::New(source) => source.clone(),
            };
            work.arriving.push(Arriving { path: self.rooted(&goal.path), source });
        }
        for (at, seen) in &self.disk.files {
            if !stays.contains(at.as_str()) {
                let stamp = Stamp { size: seen.size, changed: seen.changed };
                work.leaving.push(Leaving { path: self.rooted(&seen.path), stamp });
            }
        }
        let there: HashSet<&String> = self.disk.dirs.values().collect();
        let wanted: HashSet<&String> = folders.values().collect();
        let dirs = self.disk.dirs.values().filter(|dir| !wanted.contains(dir));
        work.remove_folders = dirs.map(|dir| self.rooted(dir)).collect();
        let dirs = folders.values().filter(|dir| !there.contains(dir));
        work.make_folders = dirs.map(|dir| self.rooted(dir)).collect();
        Ok(work)
    }

    /// Finds what would go wrong, and what the user should know.
    fn check(&mut self, folders: &BTreeMap<String, String>, work: &Work) {
        let mut found = Vec::new();
        for goal in self.goals.values() {
            if folders.contains_key(&key(&goal.path)) {
                let text = "A file and a folder would have the same name. Rename one of them.";
                found.push(Finding::error(&goal.path, text));
            }
        }
        let new_root = self.root.with_file_name(&self.snapshot.kit);
        let old_dirs: HashSet<&str> = self.disk.dirs.values().map(|dir| name(dir)).collect();
        let files = self.goals.values().map(|goal| {
            let old = match &goal.from {
                From::Old(old) => Some(old),
                From::New(_) => self.changed.get(&key(&goal.path)),
            };
            let old = old.map(|old| &self.disk.files[old].path);
            let same = old == Some(&goal.path);
            let old_name = old.map(|old| name(old));
            let new_name = name(&goal.path);
            // The NFO file of a folder that has an odd name has to have it too.
            let folder = new_name.strip_suffix(".nfo").filter(|_| goal.kind != Kind::Other);
            let same_name =
                old_name == Some(new_name) || folder.is_some_and(|name| old_dirs.contains(name));
            (&goal.path, same, same_name)
        });
        let dirs = folders.values().map(|dir| {
            let same = self.disk.dirs.get(&key(dir)) == Some(dir);
            // A folder that moves takes its odd name along.
            (dir, same, old_dirs.contains(name(dir)))
        });
        for (path, same_place, same_name) in files.chain(dirs) {
            if same_place && work.rename_to.is_none() {
                continue;
            }
            if !same_name && let Some(problem) = filename_problem(name(path)) {
                found.push(Finding::error(path, problem));
            }
            let length = |root: &Path| full(root, path).to_string_lossy().encode_utf16().count();
            if length(&new_root) > MAX_PATH && !(same_place && length(self.root) > MAX_PATH) {
                let text = format!(
                    "With the kit's folder it is longer than {MAX_PATH} characters, which many programs can't open."
                );
                found.push(Finding::error(path, text));
            }
        }

        if let Some(new) = &work.rename_to {
            if let Some(problem) = filename_problem(new) {
                found.push(Finding::error(new, format!("The kit can't have this name. {problem}")));
            }
            if key(new) != key(&self.old_kit) {
                for path in [new_root.clone(), beside(&new_root)] {
                    if path.symlink_metadata().is_ok() {
                        let text = "This is already there. Choose another name for the kit.";
                        found.push(Finding::error(path.display().to_string(), text));
                    }
                }
            }
        }

        for Placed { id, path } in &self.snapshot.before.folders {
            let new = key(&self.places.of(path));
            let around = self.snapshot.before.folders.iter().any(|other| {
                !self.new_folders.contains_key(&other.id) && key(parent(path)) == key(&other.path)
            });
            let is_new = |id: &i64| self.new_folders.contains_key(id);
            if !is_new(id)
                && !around
                && self.disk.has_dir(path)
                && folders.contains_key(&new)
                && !self.new_folders.values().any(|other| key(other) == new)
            {
                let text = "This folder stays, because it has files that RUMBLE doesn't know. Delete it in Windows if you don't need them.";
                found.push(Finding::warning(path, text));
            }
        }

        let before: HashMap<String, &Seen> =
            self.snapshot.before.files.iter().map(|seen| (key(&seen.path), seen)).collect();
        for (at, seen) in &self.disk.files {
            let goes = !self.went.contains_key(at);
            if goes && self.kinds.contains_key(at) && before.get(at).is_some_and(|old| *old != seen)
            {
                let text = "Another program changed this file since the kit was opened. The save replaces or removes it, and the backup has it.";
                found.push(Finding::warning(&seen.path, text));
            }
        }
        self.findings.append(&mut found);
    }

    fn list(&self, folders: &BTreeMap<String, String>) -> Vec<Change> {
        let before = &self.snapshot.before;
        let mut list: Vec<Change> = Vec::new();
        let mut add = |what, path: &str, to: Option<&str>| {
            let line = Change { what, path: path.to_owned(), to: to.map(str::to_owned) };
            if !list.contains(&line) {
                list.push(line);
            }
        };
        if self.snapshot.kit != self.old_kit {
            add(What::Move, &self.old_kit, Some(&self.snapshot.kit));
        }

        let old_folders = by_id(&before.folders);
        let mut moved = HashSet::new();
        for Placed { id, path } in &self.snapshot.after.folders {
            match old_folders.get(id).filter(|old| self.disk.has_dir(old)) {
                None => {
                    if self.disk.dirs.get(&key(path)) != Some(path) {
                        add(What::Add, path, None);
                    }
                }
                Some(old) => {
                    if self.places.of(old) != *path {
                        add(What::Move, old, Some(path));
                        moved.insert(*id);
                    }
                }
            }
        }
        let mut removed = HashSet::new();
        for Placed { id, path } in &before.folders {
            if !self.new_folders.contains_key(id) {
                removed.insert(*id);
                // It stays if something is in it that RUMBLE doesn't know.
                if self.disk.has_dir(path) && !folders.contains_key(&key(&self.places.of(path))) {
                    add(What::Remove, path, None);
                }
            }
        }

        let look_of = |id: i64| match id {
            0 => "Look of the kit".to_owned(),
            _ => {
                let path = self.new_folders.get(&id).map(String::as_str);
                let path = path.or(old_folders.get(&id).copied()).unwrap_or_default();
                format!("Look of {path}")
            }
        };
        let mut looks: BTreeMap<i64, What> = BTreeMap::new();
        let mut look = |id: i64, what: What| {
            // Several files can make up one look.
            looks
                .entry(id)
                .and_modify(|w| *w = if *w == what { what } else { What::Change })
                .or_insert(what);
        };
        for goal in self.goals.values() {
            match (&goal.from, goal.kind) {
                (From::Old(old), kind) => {
                    let old = &self.disk.files[old].path;
                    let expected = self.places.of(old);
                    if *old == goal.path
                        || (key(&expected) == key(&goal.path) && name(old) == name(&goal.path))
                    {
                        continue;
                    }
                    match kind {
                        // It goes with the name of its folder.
                        Kind::Look(id) if moved.contains(&id) || id == 0 => {}
                        Kind::Look(id) => look(id, What::Change),
                        _ if old.starts_with(BESIDE) => {}
                        _ => add(What::Move, old, Some(&goal.path)),
                    }
                }
                (From::New(_), Kind::Look(id)) => {
                    let had = self.kinds.iter().any(|(at, kind)| {
                        *kind == Kind::Look(id) && self.disk.files.contains_key(at)
                    });
                    look(id, if had { What::Change } else { What::Add });
                }
                (From::New(_), Kind::Hidden) => {}
                (From::New(_), _) => {
                    let at = key(&goal.path);
                    if let Some(old) = self.changed.get(&at) {
                        let old = &self.disk.files[old].path;
                        let to = Some(goal.path.as_str()).filter(|to| *to != self.places.of(old));
                        add(What::Change, if to.is_some() { old } else { &goal.path }, to);
                        continue;
                    }
                    let over = self.disk.files.contains_key(&at) && !self.went.contains_key(&at);
                    add(if over { What::Change } else { What::Add }, &goal.path, None);
                }
            }
        }
        let changed: HashSet<&String> = self.changed.values().collect();
        for (at, seen) in &self.disk.files {
            if self.went.contains_key(at) {
                continue;
            }
            match self.kinds.get(at) {
                Some(Kind::Look(id)) if removed.contains(id) => {}
                Some(Kind::Look(id)) => {
                    let left = self.goals.values().any(|goal| goal.kind == Kind::Look(*id));
                    look(*id, if left { What::Change } else { What::Remove });
                }
                Some(Kind::Hidden) => {}
                _ => {
                    // Something new in the same place is a line already, and so is other
                    // audio for a sample.
                    if !self.goals.contains_key(at) && !changed.contains(at) {
                        add(What::Remove, &seen.path, None);
                    }
                }
            }
        }
        for (id, what) in looks {
            add(what, &look_of(id), None);
        }
        let order = [What::Remove, What::Change, What::Move, What::Add];
        list.sort_by_key(|line| order.iter().position(|what| *what == line.what));
        list
    }
}

/// The lines of an NFO file, whatever their order, without the picture.
fn settings(nfo: &Nfo) -> Vec<String> {
    let mut nfo = nfo.clone();
    nfo.remove(Field::Bitmap);
    let lines = nfo.text().lines().map(str::trim).filter(|line| !line.is_empty());
    let mut lines: Vec<String> = lines.map(str::to_owned).collect();
    lines.sort();
    lines
}

fn note(edited: &EditedKit) -> Result<String> {
    toml::to_string(edited).map_err(|error| KitError::Refused(error.to_string()))
}

/// Result of a background Live Sync pass on an edited drumkit folder.
#[derive(Debug, Clone)]
pub enum LiveSyncOutcome {
    /// Kit folder is already up to date with the project.
    UpToDate,
    /// Changes met the safety allowlist and were applied transactionally.
    Saved(Box<Saved>),
    /// Files in the drumkit changed outside EssentialKit; Live Sync paused for review.
    Conflict(Box<(Snapshot, Changes)>),
    /// Changes include a sample deletion, changed audio, root rename, warning, or blocking
    /// issue; Live Sync paused so the user can review and confirm.
    NeedsReview(Box<(Snapshot, Changes)>),
}

/// Evaluates and (if strictly safe) applies edits directly to the opened drumkit folder.
/// Runs entirely off the GUI thread (including [`EditedKit::is_current`]).
pub fn live_sync(
    snapshot: Snapshot,
    cancel: &AtomicBool,
    progress: impl FnMut(usize, usize, &str),
) -> Result<LiveSyncOutcome> {
    let current = snapshot.before.is_current();
    let changes = compare(&snapshot)?;
    if !current {
        return Ok(LiveSyncOutcome::Conflict(Box::new((snapshot, changes))));
    }
    if changes.is_empty() && !changes.blocked() {
        return Ok(LiveSyncOutcome::UpToDate);
    }
    let deletes_sample = snapshot
        .before
        .samples
        .iter()
        .any(|old| !snapshot.after.samples.iter().any(|after| after.id == old.id));
    // That replaces files, so it waits for the user's yes.
    let trims = snapshot.before.trims();
    let changes_audio =
        snapshot.samples.iter().any(|sample| trims.get(&sample.id).copied() != sample.trim);
    let safe_to_auto_apply = !changes.blocked()
        && changes.findings.is_empty()
        && changes.work.rename_to.is_none()
        && !deletes_sample
        && !changes_audio;
    if !safe_to_auto_apply {
        return Ok(LiveSyncOutcome::NeedsReview(Box::new((snapshot, changes))));
    }
    let saved = run(&snapshot, &changes, cancel, progress)?;
    Ok(LiveSyncOutcome::Saved(Box::new(saved)))
}

/// Saves the kit. When this fails, the kit is as it was before, unless the error
/// is [`KitError::NotRestored`]. `progress` is called before each step.
pub fn run(
    snapshot: &Snapshot,
    changes: &Changes,
    cancel: &AtomicBool,
    progress: impl FnMut(usize, usize, &str),
) -> Result<Saved> {
    // The disk can have changed since the user saw the list.
    let now = compare(snapshot)?;
    if let Some(problem) = now.findings.iter().find(|finding| finding.blocks) {
        return refused(format!("{}: {}", problem.about, problem.text.trim_end_matches('.')));
    }
    if now != *changes {
        return refused("the kit's folder changed in the meantime. Look at the changes again");
    }
    let mut edited = snapshot.after.clone();
    let mut backup = None;
    let mut unknown = false;
    let mut notes = Vec::new();
    if !now.work.is_empty() {
        let finished = snapshot.project.join(FINISHED);
        let done = transaction::run(&now.work, cancel, progress, || {
            write_atomic(&finished, now.work.note.as_bytes())
                .inspect_err(|error| tracing::warn!(%error, "could not note the save"))
                .is_ok()
        })?;
        backup = done.backup;
        unknown = done.unknown;
        if let Some(folder) = done.leftover {
            notes.push(format!(
                "The temporary folder {} could not be removed. You can delete it.",
                folder.display()
            ));
        }
    }
    let made: HashSet<String> = now.work.make_folders.iter().map(|path| key(path)).collect();
    for path in now.work.remove_folders.iter().filter(|path| !made.contains(&key(path))) {
        // Windows Explorer can hold on to a folder that it shows.
        let folder = full(&edited.folder, path.split_once('/').map_or("", |(_, path)| path));
        if folder.is_dir() && fs::remove_dir(&folder).is_err() {
            notes.push(format!(
                "The old folder {} could not be removed. Look inside before you delete it.",
                folder.display()
            ));
        }
    }
    match Disk::read(&edited.folder) {
        Ok(disk) => edited.files = disk.seen(),
        // The save is done. The kit is then read again the next time.
        Err(error) => tracing::warn!(%error, "could not look at the saved kit"),
    }
    let folder = edited.folder.clone();
    Ok(Saved { edited, folder, backup, notes, revision: snapshot.revision, unknown })
}

/// Remembers a finished save in the project.
pub fn finish(library: &mut Library, saved: &Saved) -> Result<()> {
    let unchanged = library.revision() == saved.revision;
    library.set_edited(saved.edited.clone())?;
    point_to(library.folder(), &saved.folder);
    let _ = fs::remove_file(library.folder().join(FINISHED));
    if unchanged {
        library.mark_applied()?;
    }
    if saved.unknown
        && let (Some(root), Some(kit)) = (saved.folder.parent(), saved.folder.file_name())
        && let Err(error) = transaction::recover(root, &saved.edited.id, &kit.to_string_lossy())
    {
        tracing::warn!(%error, "temporary folder not removed");
    }
    Ok(())
}

/// Puts right what a save left behind when it was cut off. Call it when a
/// project is opened. Returns what to tell the user.
pub fn recover(library: &mut Library) -> Option<String> {
    let edited = library.edited()?;
    let (root, kit) = (edited.folder.parent()?, edited.folder.file_name()?.to_str()?);
    let noted = library.folder().join(FINISHED);
    let recovery = match transaction::recover(root, &edited.id, kit) {
        Ok(Recovery::Nothing) => match fs::read_to_string(&noted) {
            Ok(note) => Recovery::Finished(note),
            Err(_) => return None,
        },
        Ok(recovery) => recovery,
        Err(error) => {
            tracing::error!(%error, "a save could not be put right");
            return Some(format!("The last save of this kit was cut off: {error}."));
        }
    };
    let Recovery::Finished(note) = recovery else {
        return Some(
            "The last save was cut off, so RUMBLE put the kit back to how it was before. Your changes are still here. Save again when you're ready."
                .to_owned(),
        );
    };
    let mut edited: EditedKit = toml::from_str(&note)
        .inspect_err(|error| tracing::error!(%error, "the finished save is not valid"))
        .ok()?;
    edited.files = Disk::read(&edited.folder).ok()?.seen();
    if library.edited().is_some_and(|known| known.saves >= edited.saves) {
        // It was only the temporary folder that couldn't be removed.
        let _ = fs::remove_file(&noted);
        return None;
    }
    let folder = edited.folder.clone();
    let revision = library.revision();
    finish(
        library,
        &Saved { edited, folder, backup: None, notes: Vec::new(), revision, unknown: false },
    )
    .inspect_err(|error| tracing::error!(%error, "the finished save was not stored"))
    .ok()?;
    None
}

/// About how many things are waiting to be saved. Cheap enough for every frame.
pub fn pending(library: &Library) -> usize {
    let (Some(before), Some(structure)) = (library.edited(), library.structure()) else {
        return 0;
    };
    let ids: HashMap<String, i64> =
        before.folders.iter().map(|folder| (key(&folder.path), folder.id)).collect();
    let around = |path: &str| ids.get(&key(parent(path))).copied();

    let old: HashMap<i64, &str> = by_id(&before.folders);
    let folders = structure.folders().iter().filter(|folder| {
        old.get(&folder.id)
            .is_none_or(|old| name(old) != folder.name || around(old) != folder.parent)
    });
    let gone = before.folders.iter().filter(|old| structure.folder(old.id).is_none());
    let mut count = folders.count() + gone.count();

    let old = by_id(&before.samples);
    let numbered = by_id(&before.numbered);
    let trims = before.trims();
    let mut left = old.len();
    for sample in library.samples() {
        let folder = structure.folder_of(sample);
        let Some(old) = old.get(&sample.id) else {
            count += usize::from(folder.is_some());
            continue;
        };
        left -= 1;
        let same_name = match numbered.get(&sample.id) {
            Some(name) => *name == sample.info.name,
            None => [name(old), &safe_component(name(old))].contains(&sample.info.name.as_str()),
        };
        let same_audio = trims.get(&sample.id).copied() == library.trim_of(sample);
        count += usize::from(!same_name || !same_audio || around(old) != folder);
    }
    let old_name = before.folder.file_name().unwrap_or_default().to_string_lossy();
    let options = library.export_options();
    count
        + left
        + usize::from(old_name != structure.kit_name)
        + usize::from(options.images_inside != before.inside || options.nfo_place != before.place)
        + library.changed_looks().len()
}
