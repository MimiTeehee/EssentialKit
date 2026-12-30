//! Reads a kit folder into a new project.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use super::{
    Cover, Disk, EditedKit, KitError, MOST_FILES, Picture, Placed, Result, beside, full, inside,
    key, name, parent, refused, save,
};
use crate::{
    core::{
        arrange::cover_group,
        browser::is_hidden,
        export_engine::{NfoPlace, is_cover_nfo, real_path},
        export_kit::{ExportOptions, is_cover_name},
        folder_engine::Structure,
        image_engine,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest, source_key},
        library::{CoverRow, Library, PROJECT_FILE},
        nfo_engine::{Field, Nfo, sort_key},
        query::natural_order,
    },
    utils::filesystem,
};

/// Says which kit a project edits, without opening the project.
const POINTER: &str = "edited-kit.txt";

/// A project for a kit.
#[derive(Debug)]
pub struct Opened {
    pub library: Library,
    /// The project was there already.
    pub again: bool,
    /// What is worth telling the user.
    pub notes: Vec<String>,
}

/// Opens the project of a kit, or makes one if there is none or the kit has
/// changed since. Slow, so not for the GUI thread. Nothing in the kit changes.
pub fn open(
    folder: &Path,
    projects: &Path,
    categories: &[String],
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize, &str),
) -> Result<Opened> {
    let folder = std::path::absolute(folder)
        .map_err(|error| KitError::Disk { path: folder.display().to_string(), error })?;
    progress(0, 0, "");
    let kit = check_folder(&folder, projects)?;
    let disk = Disk::read(&folder)?;
    let mut notes = Vec::new();
    for project in projects_of(&folder, projects) {
        // One that can't be opened is no reason to leave the kit alone.
        let Ok(mut library) = Library::open(&project.join(PROJECT_FILE)) else { continue };
        notes.extend(save::recover(&mut library));
        let edited = library.edited().filter(|edited| edited.folder == folder);
        if edited.is_some_and(|edited| Disk::read(&folder).is_ok_and(|d| d.seen() == edited.files))
        {
            return Ok(Opened { library, again: true, notes });
        }
        if edited.is_some() && notes.is_empty() {
            notes.push(format!(
                "The kit's files changed since RUMBLE last saw them, so the kit was read again. What you hadn't saved is still in the project “{}”.",
                library.name()
            ));
        }
    }

    let mut library = create(&kit, projects, categories)?;
    let read =
        Reader { folder: &folder, kit: &kit, disk, library: &mut library, notes: &mut notes }
            .read(cancel, &mut progress);
    match read {
        Ok(()) => Ok(Opened { library, again: false, notes }),
        Err(error) => {
            // Made a moment ago, and only has copies.
            let project = library.folder().to_path_buf();
            drop(library);
            if let Err(error) = fs::remove_dir_all(&project) {
                tracing::warn!(%error, path = %project.display(), "project not removed");
            }
            Err(error)
        }
    }
}

/// Returns the name of the kit.
fn check_folder(folder: &Path, projects: &Path) -> Result<String> {
    if !folder.is_dir() {
        return refused("the folder is not there any more");
    }
    let (Some(name), Some(_)) = (folder.file_name(), folder.parent()) else {
        return refused("this is a whole drive. Choose the folder of one kit");
    };
    let Some(name) = name.to_str() else {
        return refused("the name of the folder has characters that can't be read");
    };
    let (kit, projects) = (real_path(folder), real_path(projects));
    if folder.join(PROJECT_FILE).exists() || kit.starts_with(&projects) {
        return refused("this is a RUMBLE project, not a drumkit. Use “Open project…” for it");
    }
    if projects.starts_with(&kit) {
        return refused("your RUMBLE projects are in this folder. Choose the folder of one kit");
    }
    Ok(name.to_owned())
}

/// Existing projects for a kit, the newest first.
fn projects_of(kit: &Path, projects: &Path) -> Vec<PathBuf> {
    let same = |text: String| source_key(text.trim()) == source_key(&kit.to_string_lossy());
    let Ok(entries) = fs::read_dir(projects) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|project| fs::read_to_string(project.join(POINTER)).is_ok_and(same))
        .map(|project| {
            let file = project.join(PROJECT_FILE);
            (file.metadata().and_then(|found| found.modified()).ok(), project)
        })
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, project)| project).collect()
}

/// Lets the next [`open`] find the project.
pub(super) fn point_to(project: &Path, kit: &Path) {
    let text = kit.to_string_lossy();
    if let Err(error) = filesystem::write_atomic(&project.join(POINTER), text.as_bytes()) {
        // The kit is then read again the next time.
        tracing::warn!(%error, "could not note which kit the project is for");
    }
}

fn create(kit: &str, projects: &Path, categories: &[String]) -> Result<Library> {
    let name = filesystem::safe_component(kit.trim());
    let free = (1..10_000)
        .map(|n| if n == 1 { name.clone() } else { format!("{name} ({n})") })
        .find(|name| projects.join(name).symlink_metadata().is_err())
        .unwrap_or(name);
    Ok(Library::create(projects, &free, categories)?)
}

struct Reader<'a> {
    folder: &'a Path,
    kit: &'a str,
    disk: Disk,
    library: &'a mut Library,
    notes: &'a mut Vec<String>,
}

/// An NFO file and what it belongs to.
struct Settings {
    path: String,
    place: NfoPlace,
    nfo: Nfo,
}

impl Reader<'_> {
    fn read(
        mut self,
        cancel: &AtomicBool,
        progress: &mut impl FnMut(usize, usize, &str),
    ) -> Result<()> {
        let samples = self.import(cancel, progress)?;
        let mut settings = self.settings()?;
        let covers = self.covers(&settings);
        let folders = self.folders(&samples, &settings, &covers);

        let mut structure = Structure::new(self.kit.to_owned());
        let mut ids: HashMap<String, i64> = HashMap::from([(String::new(), 0)]);
        let mut edited = EditedKit { folder: self.folder.to_path_buf(), ..EditedKit::default() };
        for path in &folders {
            let around = ids.get(&key(parent(path))).copied().filter(|&id| id != 0);
            let id = structure.add_existing(around, name(path));
            ids.insert(key(path), id);
            edited.folders.push(Placed { id, path: path.clone() });
        }
        for (id, path) in samples {
            let folder = ids.get(&key(parent(&path))).copied().filter(|&id| id != 0);
            structure.place([id], folder);
            edited.samples.push(Placed { id, path });
        }
        self.library.set_structure(structure)?;

        let mut images = HashMap::new();
        let mut beside = 0;
        let mut within = 0;
        for (folder, &id) in &ids {
            let around = (id != 0).then_some(id);
            let Some(Settings { path, place, mut nfo }) = settings.remove(folder) else { continue };
            match place {
                NfoPlace::Beside => beside += 1,
                NfoPlace::Inside => within += 1,
            }
            if !covers.contains_key(folder)
                && let Some(picture) = self.picture(&path, &nfo)
                && let Some(image) = self.image(&picture, &mut images)?
            {
                self.library.set_image(around, Some(image))?;
                nfo.remove(Field::Bitmap);
                let cut = None;
                edited.pictures.push(Picture {
                    folder: id,
                    path: picture,
                    covered: false,
                    image,
                    cut,
                });
            }
            self.library.set_nfo(around, nfo);
            edited.nfos.push(Placed { id, path });
        }
        for (folder, path) in &covers {
            let (Some(&id), Some(Settings { path: nfo_path, nfo, .. })) =
                (ids.get(folder), settings.get(&key(path)))
            else {
                continue;
            };
            let around = (id != 0).then_some(id);
            let Some(picture) = self.picture(nfo_path, nfo) else { continue };
            // It was checked before that it can be read.
            let Some(image) = self.image(&picture, &mut images)? else { continue };
            self.library.set_image(around, Some(image))?;
            let own = self.library.nfo(around).and_then(Nfo::color);
            let beside: Vec<i32> = folders
                .iter()
                .filter(|path| key(parent(path)) == *folder)
                .filter_map(|path| self.library.nfo(Some(*ids.get(&key(path))?)))
                .filter_map(|nfo| nfo.number(Field::SortGroup))
                .collect();
            let row = CoverRow {
                color: nfo.color().filter(|color| Some(*color) != own),
                named: !name(path).starts_with('\u{A0}'),
                group: nfo.number(Field::SortGroup).and_then(|group| cover_group(group, beside)),
            };
            self.library.set_cover_rows(&[(around, row)])?;
            let cover = Cover { folder: id, path: path.clone(), nfo: nfo_path.clone() };
            edited.covers.push(cover);
            edited.pictures.push(Picture {
                folder: id,
                path: picture,
                covered: true,
                image,
                cut: None,
            });
        }
        self.library.store_nfos(true)?;
        // Pictures stay as large as they are until the user wants it otherwise.
        self.library.set_image_height(None)?;

        edited.inside = edited.pictures.is_empty() || !edited.covers.is_empty();
        edited.place = if within > beside { NfoPlace::Inside } else { NfoPlace::Beside };
        self.library.set_export_options(ExportOptions {
            empty_folders: true,
            images_inside: edited.inside,
            nfo_place: edited.place,
            ..ExportOptions::default()
        });
        self.library.store_export(true)?;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        edited.id = format!("{:x}", now.as_nanos());
        edited.files = self.disk.seen();
        self.library.set_edited(edited)?;
        self.library.mark_applied()?;
        point_to(self.library.folder(), self.folder);
        Ok(())
    }

    /// Copies the samples. Returns their ids and where they are in the kit.
    fn import(
        &mut self,
        cancel: &AtomicBool,
        progress: &mut impl FnMut(usize, usize, &str),
    ) -> Result<Vec<(i64, String)>> {
        let request = ImportRequest {
            sources: vec![self.folder.to_path_buf()],
            mode: ImportMode::Copy,
            keep_folders: true,
            project_folder: self.library.folder().to_path_buf(),
            known: HashSet::new(),
        };
        let mut job = ImportJob::start(request, || {})
            .map_err(|error| KitError::Disk { path: self.folder.display().to_string(), error })?;
        let mut report = None;
        loop {
            if cancel.load(Ordering::Relaxed) {
                job.cancel();
            }
            use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
            match job.events.recv_timeout(Duration::from_millis(100)) {
                Ok(ImportEvent::Samples(samples)) => {
                    self.library.add_samples(samples, true)?;
                }
                Ok(ImportEvent::Progress { done, total, current }) => {
                    progress(done, total, &current);
                }
                Ok(ImportEvent::Finished(finished)) => report = Some(finished),
                Ok(ImportEvent::Scanning { .. }) | Err(Timeout) => {}
                Err(Disconnected) => break,
            }
        }
        job.join();
        let Some(report) = report else { return refused("reading the samples stopped halfway") };
        if report.cancelled || cancel.load(Ordering::Relaxed) {
            return Err(KitError::Cancelled);
        }
        // A copy that failed for lack of space must not look like a file that
        // RUMBLE can't play.
        if let Some(problem) =
            report.failed.iter().find(|p| p.reason.contains("could not be copied"))
        {
            return refused(format!("{}: {}", problem.path, problem.reason));
        }
        let broken =
            report.failed.iter().filter_map(|problem| Path::new(&problem.path).file_name());
        let broken: Vec<_> = broken.map(|name| name.to_string_lossy()).collect();
        if !broken.is_empty() {
            let more = match broken.len() {
                1..=3 => String::new(),
                count => format!(" and {} more", count - 3),
            };
            let names = broken[..broken.len().min(3)].join(", ");
            self.notes.push(format!(
                "RUMBLE can't play {names}{more}, so you don't see them here. They stay in the kit."
            ));
        }
        let origins: HashMap<PathBuf, &String> = self
            .disk
            .files
            .values()
            .map(|seen| (full(self.folder, &seen.path), &seen.path))
            .collect();
        let samples = self.library.samples().iter();
        let found = samples
            .filter_map(|sample| {
                let path = origins.get(Path::new(&sample.info.origin))?;
                Some((sample.id, (*path).clone()))
            })
            .collect::<Vec<_>>();
        if found.len() != self.library.samples().len() || found.len() > MOST_FILES {
            return refused("the kit changed while it was read. Try again");
        }
        Ok(found)
    }

    /// The NFO files of folders and of the kit, by [`key`] of the folder.
    fn settings(&mut self) -> Result<HashMap<String, Settings>> {
        let mut found = HashMap::new();
        let dirs = std::iter::once("").chain(self.disk.dirs.values().map(String::as_str));
        for dir in dirs {
            let (next_to, own) = if dir.is_empty() {
                let nfo = beside(self.folder);
                let nfo = nfo.file_name().unwrap_or_default().to_string_lossy().into_owned();
                (format!("{}{nfo}", super::BESIDE), nfo)
            } else {
                (format!("{dir}.nfo"), inside(dir, &format!("{}.nfo", name(dir))))
            };
            for (path, place) in [(next_to, NfoPlace::Beside), (own, NfoPlace::Inside)] {
                // `Kicks/Kicks.nfo` can also belong to a folder `Kicks/Kicks`.
                if place == NfoPlace::Inside
                    && self.disk.has_dir(path.strip_suffix(".nfo").unwrap_or(&path))
                {
                    continue;
                }
                let Some(path) = self.disk.file(&path).map(str::to_owned) else { continue };
                let file = full(self.folder, &path);
                let bytes = fs::read(&file)
                    .map_err(|error| KitError::Disk { path: file.display().to_string(), error })?;
                let nfo = Nfo::from_bytes(&bytes);
                if !nfo.is_blank() {
                    found.insert(key(dir), Settings { path, place, nfo });
                    break;
                }
            }
        }
        Ok(found)
    }

    fn picture(&self, nfo_path: &str, nfo: &Nfo) -> Option<String> {
        let bitmap = nfo.get(Field::Bitmap)?;
        self.disk.picture(nfo_path, bitmap, self.kit).map(str::to_owned)
    }

    /// Copies a picture into the project, once. `None` if it can't be read. Its
    /// `Bitmap` line then stays as it is.
    fn image(
        &mut self,
        path: &str,
        known: &mut HashMap<String, Option<i64>>,
    ) -> Result<Option<i64>> {
        if let Some(known) = known.get(path) {
            return Ok(*known);
        }
        let id = match image_engine::copy_whole(&full(self.folder, path), self.library.folder()) {
            Ok(image) => Some(self.library.add_image(image)?),
            Err(error) => {
                self.notes.push(format!("The picture {path} stays as it is, because {error}."));
                None
            }
        };
        known.insert(path.to_owned(), id);
        Ok(id)
    }

    /// Small folders that are only there for the picture of the folder around
    /// them, by [`key`] of that folder.
    fn covers(&self, settings: &HashMap<String, Settings>) -> BTreeMap<String, String> {
        let mut covers = BTreeMap::new();
        for (dir, path) in &self.disk.dirs {
            let around = key(parent(path));
            let Some(Settings { path: nfo_path, nfo, .. }) = settings.get(dir) else { continue };
            let within = format!("{dir}/");
            let empty =
                self.disk.files.keys().all(|f| !f.starts_with(&within) || *f == key(nfo_path))
                    && !self.disk.dirs.keys().any(|other| other.starts_with(&within));
            // A folder can show one picture. With one of its own, this is another.
            let other = settings.get(&around).and_then(|s| s.nfo.get(Field::Bitmap));
            if empty
                && is_cover_name(name(path))
                && is_cover_nfo(nfo)
                && other.is_none()
                && self.picture(nfo_path, nfo).is_some_and(|picture| {
                    image_engine::check(&full(self.folder, &picture)).is_ok()
                })
            {
                covers.entry(around).or_insert_with(|| path.clone());
            }
        }
        covers
    }

    /// The folders that the user edits, in the order of FL Studio. The others
    /// hold pictures, or are hidden.
    fn folders(
        &self,
        samples: &[(i64, String)],
        settings: &HashMap<String, Settings>,
        covers: &BTreeMap<String, String>,
    ) -> Vec<String> {
        let covers: HashSet<String> = covers.values().map(|path| key(path)).collect();
        let mut filled = BTreeSet::new();
        for (_, path) in samples {
            let mut folder = parent(path);
            while !folder.is_empty() && filled.insert(key(folder)) {
                folder = parent(folder);
            }
        }
        // By folder: how many files, and how many of them are pictures.
        let mut contents: HashMap<String, [usize; 2]> = HashMap::new();
        for seen in self.disk.files.values() {
            let picture = image_engine::has_image_extension(Path::new(&seen.path));
            let mut folder = parent(&seen.path);
            loop {
                let counts = contents.entry(key(folder)).or_default();
                counts[0] += 1;
                counts[1] += usize::from(picture);
                if folder.is_empty() {
                    break;
                }
                folder = parent(folder);
            }
        }
        let mut left_out: HashSet<String> = HashSet::new();
        for dir in self.disk.dirs.keys() {
            let hidden = settings.get(dir).is_some_and(|settings| is_hidden(&settings.nfo));
            let pictures = contents.get(dir).is_some_and(|[all, pictures]| all == pictures);
            if !filled.contains(dir)
                && (hidden || pictures || covers.contains(dir) || left_out.contains(parent(dir)))
            {
                left_out.insert(dir.clone());
            }
        }
        let mut folders: Vec<&String> = self
            .disk
            .dirs
            .iter()
            .filter(|(dir, _)| !left_out.contains(*dir))
            .map(|(_, path)| path)
            .collect();
        folders.sort_by(|a, b| {
            let group = |path: &str| sort_key(settings.get(&key(path)).map(|found| &found.nfo));
            let depth = |path: &str| path.matches('/').count();
            // Parents first. Only the order among neighbours matters otherwise.
            depth(a)
                .cmp(&depth(b))
                .then_with(|| group(a).cmp(&group(b)))
                .then_with(|| natural_order(&key(a), &key(b)))
        });
        folders.into_iter().cloned().collect()
    }
}
