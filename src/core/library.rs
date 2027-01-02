//! An open project: its samples and categories.
//!
//! Everything is held in memory for drawing and written to the project file as
//! part of the change that caused it, so there is never anything unsaved.

mod applied;
mod cover_rows;
mod group_order;
mod images;
mod trims;

use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use cover_rows::CoverRow;
pub use trims::TrimSource;

use super::{
    categorizer,
    export_kit::ExportOptions,
    folder_engine::Structure,
    image_fit::Fit,
    image_layout::Layout,
    importer::{Problem, now, source_key},
    kit_edit::{self, EditedKit},
    naming_engine::Template,
    nfo_engine::{self, Issue, Nfo},
    renamer::{self, Move, Outcome, RenameWork},
};
use crate::{
    database::{
        Moved, SampleRename, Store, StoreError,
        models::{
            Category, CategoryKind, Image, Location, NewSample, RenameBatch, RenameItem, Sample,
        },
    },
    utils::filesystem,
};

pub const PROJECT_FILE: &str = "project.rumble";
/// Folder inside the project that holds copied samples.
pub const SAMPLES_DIR: &str = "samples";

const NAMING_KEY: &str = "naming";
const EXPORT_KEY: &str = "export";
/// How long naming rules and folder settings must stay unchanged before they
/// are written.
const NAMING_DELAY: Duration = Duration::from_millis(600);

#[derive(Debug, Error)]
pub enum LibraryError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error("the project folder could not be created: {0}")]
    CreateFolder(#[source] io::Error),
    #[error("a folder named “{0}” already exists there")]
    FolderExists(String),
    #[error("the project file {0} is not there any more")]
    Missing(PathBuf),
    #[error("a name can't be empty")]
    EmptyName,
    #[error("“{0}” can't be used as a folder name in Windows")]
    BadProjectName(String),
    #[error("there is already a category named “{0}”")]
    CategoryExists(String),
    #[error("“{0}” can't be deleted, because samples without a category go there")]
    KeepsUncategorized(String),
    #[error("the last rename could not be stored. Close the project and open it again first")]
    RenameUnfinished,
}

/// Which name new names are made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NameSource {
    /// The filename at import, so that renaming again starts fresh.
    #[default]
    Original,
    Current,
}

/// How this project names its samples.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Naming {
    /// The template the rules were loaded from. They may have changed since.
    pub template_name: String,
    pub source: NameSource,
    /// Adds a number to a name that is already taken.
    pub number_repeats: bool,
    pub template: Template,
}

/// A sample and what it should be called.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameChange {
    pub sample: i64,
    pub name: String,
    /// Where the file goes, when it is renamed too. In the terms of the
    /// sample's location.
    pub path: Option<PathBuf>,
}

/// How a rename went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenameReport {
    pub renamed: usize,
    pub failed: Vec<Problem>,
}

type Result<T> = std::result::Result<T, LibraryError>;

#[derive(Debug)]
pub struct Library {
    name: String,
    folder: PathBuf,
    store: Store,
    categories: Vec<Category>,
    samples: Vec<Sample>,
    sample_index: HashMap<i64, usize>,
    missing: HashSet<i64>,
    renames: Vec<RenameBatch>,
    naming: Option<Naming>,
    /// The folders of the kit, once the user has started on them.
    structure: Option<Structure>,
    /// What the user chose in the Export Studio.
    export: ExportOptions,
    export_changed: Option<Instant>,
    /// Settings for FL Studio by folder. 0 is the kit.
    nfos: HashMap<i64, Nfo>,
    /// Folders whose settings are not stored yet, and since when.
    nfos_changed: (HashSet<i64>, Option<Instant>),
    images: Vec<Image>,
    /// Image of each folder that has one, and how it shows it. The kit itself is
    /// `None`.
    folder_images: HashMap<Option<i64>, (i64, Fit)>,
    /// See [`Library::image_height`].
    image_height: Option<u32>,
    /// See [`Library::image_layout`].
    image_layout: Option<Layout>,
    /// The rows above images that are not as usual. 0 is the kit.
    cover_rows: HashMap<i64, CoverRow>,
    trims: trims::Trims,
    /// The looks that FL Studio was given last.
    applied: applied::Applied,
    /// The kit folder that this project edits.
    edited: Option<EditedKit>,
    /// The highest id that a sample has or had. The edited kit, the renames and
    /// what undo brings back can still mean a removed one, so no other gets its id.
    last_sample: i64,
    /// Since when `naming` has changes that are not stored.
    naming_changed: Option<Instant>,
    /// What had to be put right when the project was opened.
    recovered: Option<RenameReport>,
    revision: u64,
}

impl Library {
    /// Creates `parent/name` with an empty project in it.
    pub fn create(parent: &Path, name: &str, categories: &[String]) -> Result<Self> {
        let name = name.trim();
        if name.is_empty() {
            return Err(LibraryError::EmptyName);
        }
        if filesystem::safe_component(name) != name {
            return Err(LibraryError::BadProjectName(name.to_owned()));
        }
        let folder = parent.join(name);
        std::fs::create_dir_all(parent).map_err(LibraryError::CreateFolder)?;
        std::fs::create_dir(&folder).map_err(|error| match error.kind() {
            io::ErrorKind::AlreadyExists => LibraryError::FolderExists(name.to_owned()),
            _ => LibraryError::CreateFolder(error),
        })?;
        let store = Store::create(&folder.join(PROJECT_FILE), &starting_categories(categories))?;
        tracing::info!(folder = %folder.display(), "project created");
        Self::load(folder, store)
    }

    /// Opens a project by its `project.rumble` file.
    pub fn open(file: &Path) -> Result<Self> {
        if !file.is_file() {
            return Err(LibraryError::Missing(file.to_path_buf()));
        }
        let store = Store::open(file)?;
        let folder = file.parent().unwrap_or(Path::new("")).to_path_buf();
        tracing::info!(folder = %folder.display(), "project opened");
        Self::load(folder, store)
    }

    fn load(folder: PathBuf, store: Store) -> Result<Self> {
        let naming = store.setting(NAMING_KEY)?.and_then(|text| {
            toml::from_str(&text)
                .map_err(|error| tracing::error!(%error, "stored naming rules are not valid"))
                .ok()
        });
        let export = store.setting(EXPORT_KEY)?.and_then(|text| {
            toml::from_str(&text)
                .map_err(|error| tracing::error!(%error, "stored export options are not valid"))
                .ok()
        });
        let edited = kit_edit::stored(store.setting(kit_edit::KEY)?);
        let last_sample = edited.as_ref().map_or(0, EditedKit::last_sample);
        let samples = store.samples()?;
        let sample_index: HashMap<i64, usize> =
            samples.iter().enumerate().map(|(i, s)| (s.id, i)).collect();
        let mut library = Self {
            name: project_name(&folder),
            categories: store.categories()?,
            samples,
            sample_index,
            missing: HashSet::new(),
            renames: store.renames()?,
            naming,
            structure: store.structure()?,
            nfos: store.nfos()?,
            nfos_changed: Default::default(),
            images: store.images()?,
            folder_images: store.folder_images()?,
            image_height: images::stored_height(&store)?,
            image_layout: images::stored_layout(&store)?,
            cover_rows: cover_rows::stored(&store)?,
            trims: trims::stored(&store)?,
            applied: applied::stored(&store)?,
            edited,
            last_sample: last_sample.max(store.last_sample()?),
            naming_changed: None,
            export: export.unwrap_or_default(),
            export_changed: None,
            recovered: None,
            revision: 0,
            folder,
            store,
        };
        library.recover_rename()?;
        library.turn_groups_around()?;
        Ok(library)
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn file(&self) -> PathBuf {
        self.folder.join(PROJECT_FILE)
    }

    /// Writes a consistent SQLite snapshot of the currently open project file to `dest`.
    /// Used by the backup engine while the exclusive database lock is held.
    pub fn snapshot_db(&self, dest: &Path) -> Result<()> {
        self.store.snapshot_to(dest)?;
        Ok(())
    }

    pub fn samples_dir(&self) -> PathBuf {
        self.folder.join(SAMPLES_DIR)
    }

    /// Changes whenever samples, categories, folders or images do.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn samples(&self) -> &[Sample] {
        &self.samples
    }

    pub fn categories(&self) -> &[Category] {
        &self.categories
    }

    pub fn category(&self, id: i64) -> Option<&Category> {
        self.categories.iter().find(|category| category.id == id)
    }

    pub fn sample(&self, id: i64) -> Option<&Sample> {
        self.sample_index.get(&id).and_then(|&idx| self.samples.get(idx))
    }

    fn rebuild_sample_index(&mut self) {
        self.sample_index.clear();
        self.sample_index.reserve(self.samples.len());
        for (idx, sample) in self.samples.iter().enumerate() {
            self.sample_index.insert(sample.id, idx);
        }
    }

    pub fn path_of(&self, sample: &Sample) -> PathBuf {
        match &sample.info.location {
            Location::Reference(path) => path.clone(),
            Location::Managed(path) => self.folder.join(path),
        }
    }

    pub fn source_keys(&self) -> HashSet<String> {
        self.samples.iter().map(|sample| sample.info.source_key.clone()).collect()
    }

    /// Whether the audio was gone when the project was last checked.
    pub fn is_missing(&self, id: i64) -> bool {
        self.missing.contains(&id)
    }

    pub fn missing_count(&self) -> usize {
        self.missing.len()
    }

    pub fn set_missing(&mut self, missing: HashSet<i64>) {
        self.missing = missing;
        self.revision += 1;
    }

    /// Adds imported samples. With `suggest`, categories come from filenames;
    /// otherwise everything goes to the fallback category. Returns how many
    /// were new to the project.
    pub fn add_samples(&mut self, samples: Vec<NewSample>, suggest: bool) -> Result<usize> {
        let fallback = self.fallback();
        let samples = samples
            .into_iter()
            .map(|info| {
                let category = suggest
                    .then(|| categorizer::suggest(&info.name, &info.folder, &self.categories))
                    .flatten();
                (info, category.unwrap_or(fallback), category.is_some())
            })
            .collect();
        let stored = self.store.insert_samples(samples, self.last_sample)?;
        let count = stored.len();
        self.last_sample = stored.last().map_or(self.last_sample, |sample| sample.id);
        let base = self.samples.len();
        for (offset, sample) in stored.iter().enumerate() {
            self.sample_index.insert(sample.id, base + offset);
        }
        self.samples.extend(stored);
        self.revision += 1;
        Ok(count)
    }

    pub fn add_category(&mut self, name: &str) -> Result<i64> {
        let name = self.check_category_name(name, None)?;
        let id = self.store.add_category(&name)?;
        self.categories.push(Category { id, name, kind: None });
        self.revision += 1;
        Ok(id)
    }

    pub fn rename_category(&mut self, id: i64, name: &str) -> Result<()> {
        let name = self.check_category_name(name, Some(id))?;
        self.store.rename_category(id, &name)?;
        if let Some(category) = self.categories.iter_mut().find(|category| category.id == id) {
            category.name = name;
        }
        self.revision += 1;
        Ok(())
    }

    /// Deletes a category. Its samples move to the fallback category.
    pub fn delete_category(&mut self, id: i64) -> Result<()> {
        let fallback = self.fallback();
        if id == fallback {
            let name = self.category(id).map(|category| category.name.clone());
            return Err(LibraryError::KeepsUncategorized(name.unwrap_or_default()));
        }
        self.store.delete_category(id, fallback)?;
        self.categories.retain(|category| category.id != id);
        self.forget_trims(&HashSet::new(), Some(id))?;
        self.tidy_structure();
        for sample in self.samples.iter_mut().filter(|sample| sample.category == id) {
            sample.category = fallback;
            sample.suggested = false;
        }
        self.revision += 1;
        Ok(())
    }

    /// Files samples under a category by the user's own choice.
    pub fn move_samples(&mut self, ids: &HashSet<i64>, category: i64) -> Result<()> {
        let changes = ids.iter().map(|&id| (id, category, false)).collect();
        self.assign(changes)
    }

    /// Fills in categories from filenames. Samples whose name says nothing stay
    /// where they are. Returns how many matched.
    pub fn suggest_categories(&mut self, ids: &HashSet<i64>) -> Result<usize> {
        let changes: Vec<_> = self
            .samples
            .iter()
            .filter(|sample| ids.contains(&sample.id))
            .filter_map(|sample| {
                let info = &sample.info;
                let category = categorizer::suggest(&info.name, &info.folder, &self.categories)?;
                Some((sample.id, category, true))
            })
            .collect();
        let count = changes.len();
        self.assign(changes)?;
        Ok(count)
    }

    fn assign(&mut self, changes: Vec<(i64, i64, bool)>) -> Result<()> {
        self.store.assign(&changes)?;
        let changes: std::collections::HashMap<_, _> = changes
            .into_iter()
            .map(|(id, category, suggested)| (id, (category, suggested)))
            .collect();
        for sample in &mut self.samples {
            if let Some(&(category, suggested)) = changes.get(&sample.id) {
                sample.category = category;
                sample.suggested = suggested;
            }
        }
        self.revision += 1;
        Ok(())
    }

    /// Takes samples out of the project. No audio file is deleted.
    pub fn remove_samples(&mut self, ids: &HashSet<i64>) -> Result<()> {
        self.store.remove_samples(&ids.iter().copied().collect::<Vec<_>>())?;
        self.samples.retain(|sample| !ids.contains(&sample.id));
        self.rebuild_sample_index();
        self.missing.retain(|id| !ids.contains(id));
        self.forget_trims(ids, None)?;
        self.tidy_structure();
        self.revision += 1;
        Ok(())
    }

    /// Finished renames, newest first.
    pub fn renames(&self) -> &[RenameBatch] {
        &self.renames
    }

    pub fn rename_items(&self, batch: i64) -> Result<Vec<RenameItem>> {
        Ok(self.store.rename_items(batch)?)
    }

    /// Whether a later batch took this one back, and was not itself undone.
    pub fn is_undone(&self, batch: i64) -> bool {
        self.renames
            .iter()
            .filter(|later| later.undoes == Some(batch))
            .any(|later| !self.is_undone(later.id))
    }

    /// The newest rename that can still be taken back.
    pub fn last_rename(&self) -> Option<&RenameBatch> {
        self.renames.iter().find(|batch| batch.undoes.is_none() && !self.is_undone(batch.id))
    }

    /// Records a rename that is about to happen. Do the returned work, then
    /// call [`finish_rename`](Self::finish_rename) with its outcome.
    pub fn begin_rename(
        &mut self,
        changes: Vec<NameChange>,
        undoes: Option<i64>,
    ) -> Result<RenameWork> {
        if self.store.interrupted_rename()?.is_some() {
            return Err(LibraryError::RenameUnfinished);
        }
        let samples: HashMap<i64, &Sample> =
            self.samples.iter().map(|sample| (sample.id, sample)).collect();
        let items: Vec<RenameItem> = changes
            .into_iter()
            .filter_map(|change| {
                let info = &samples.get(&change.sample)?.info;
                Some(RenameItem {
                    sample: change.sample,
                    old_name: info.name.clone(),
                    new_name: change.name,
                    paths: change.path.map(|to| (info.location.path().clone(), to)),
                    error: None,
                })
            })
            .collect();
        let batch = self.store.begin_rename(now(), undoes, &items)?;
        Ok(self.work_for(batch, &items))
    }

    fn work_for(&self, batch: i64, items: &[RenameItem]) -> RenameWork {
        let moves = items
            .iter()
            .filter_map(|item| {
                let (from, to) = item.paths.clone()?;
                Some(Move { sample: item.sample, from, to })
            })
            .collect();
        RenameWork { batch, project_folder: self.folder.clone(), moves }
    }

    /// Stores what a rename did.
    pub fn finish_rename(&mut self, batch: i64, outcomes: Vec<Outcome>) -> Result<RenameReport> {
        let items = self.store.rename_items(batch)?;
        let mut outcomes: HashMap<i64, Outcome> =
            outcomes.into_iter().map(|outcome| (outcome.sample, outcome)).collect();
        let positions: HashMap<i64, usize> =
            self.samples.iter().enumerate().map(|(index, sample)| (sample.id, index)).collect();
        let mut report = RenameReport::default();
        let mut changes = Vec::new();
        let mut failed = Vec::new();
        for item in items {
            let Some(&position) = positions.get(&item.sample) else { continue };
            let info = &self.samples[position].info;
            let outcome = outcomes.remove(&item.sample);
            let error = match (&outcome, &item.paths) {
                (Some(outcome), _) => outcome.error.clone(),
                (None, Some(_)) => Some("nothing is known about the file".to_owned()),
                (None, None) => None,
            };
            let path = outcome.map(|outcome| outcome.path);
            let moved = path.filter(|path| path != info.location.path()).map(|path| {
                let source = match info.location {
                    Location::Reference(_) => {
                        let shown = path.to_string_lossy().into_owned();
                        Some((source_key(&shown), shown))
                    }
                    Location::Managed(_) => None,
                };
                Moved { path, source }
            });
            let name = match error {
                None => {
                    report.renamed += 1;
                    item.new_name
                }
                Some(reason) => {
                    failed.push((item.sample, reason.clone()));
                    report.failed.push(Problem { path: item.old_name.clone(), reason });
                    item.old_name
                }
            };
            changes.push((position, SampleRename { sample: item.sample, name, moved }));
        }
        let stored: Vec<SampleRename> = changes.iter().map(|(_, change)| change.clone()).collect();
        self.store.finish_rename(batch, &stored, &failed)?;
        renamer::forget_journal(&self.folder);
        for (position, change) in changes {
            let info = &mut self.samples[position].info;
            info.name = change.name;
            let Some(moved) = change.moved else { continue };
            info.location = match info.location {
                Location::Reference(_) => Location::Reference(moved.path),
                Location::Managed(_) => Location::Managed(moved.path),
            };
            if let Some((key, shown)) = moved.source {
                info.source_key = key;
                info.origin = shown;
            }
        }
        self.renames = self.store.renames()?;
        self.revision += 1;
        tracing::info!(batch, renamed = report.renamed, failed = report.failed.len(), "renamed");
        Ok(report)
    }

    /// Finishes a rename that was cut off when the app last stopped.
    fn recover_rename(&mut self) -> Result<()> {
        if let Some(batch) = self.store.interrupted_rename()? {
            tracing::warn!(batch, "the last rename was interrupted");
            let items = self.store.rename_items(batch)?;
            let outcomes = renamer::recover(&self.work_for(batch, &items));
            self.recovered = Some(self.finish_rename(batch, outcomes)?);
        }
        Ok(())
    }

    /// What was put right after an interrupted rename. Returned once.
    pub fn take_recovered(&mut self) -> Option<RenameReport> {
        self.recovered.take()
    }

    /// What it takes to undo a batch, and how many of its samples have been
    /// renamed again or removed since, which are left as they are.
    pub fn undo_changes(&self, batch: i64) -> Result<(Vec<NameChange>, usize)> {
        let samples: HashMap<i64, &Sample> =
            self.samples.iter().map(|sample| (sample.id, sample)).collect();
        let mut changes = Vec::new();
        let mut left = 0;
        for item in self.store.rename_items(batch)? {
            if item.error.is_some() {
                continue;
            }
            let as_it_was_left = samples.get(&item.sample).is_some_and(|sample| {
                sample.info.name == item.new_name
                    && item.paths.as_ref().is_none_or(|(_, to)| sample.info.location.path() == to)
            });
            if as_it_was_left {
                let path = item.paths.map(|(from, _)| from);
                changes.push(NameChange { sample: item.sample, name: item.old_name, path });
            } else {
                left += 1;
            }
        }
        Ok((changes, left))
    }

    /// The folder structure of the kit, if there is one yet.
    pub fn structure(&self) -> Option<&Structure> {
        self.structure.as_ref()
    }

    /// Stores a changed folder structure.
    pub fn set_structure(&mut self, mut structure: Structure) -> Result<()> {
        // It may be an older one that is brought back.
        structure.retain(&self.categories, &self.samples.iter().map(|sample| sample.id).collect());
        // Also then, ids that were used since stay used.
        structure.reserve_ids(self.structure.as_ref().map_or(0, Structure::next_id));
        self.store.save_structure(&structure)?;
        self.structure = Some(structure);
        self.revision += 1;
        Ok(())
    }

    /// Follows the project file, which drops what belongs to deleted rows.
    fn tidy_structure(&mut self) {
        if let Some(structure) = &mut self.structure {
            let samples = self.samples.iter().map(|sample| sample.id).collect();
            structure.retain(&self.categories, &samples);
        }
    }

    /// The FL Studio settings of a folder, or of the kit for `None`.
    pub fn nfo(&self, folder: Option<i64>) -> Option<&Nfo> {
        self.nfos.get(&folder.unwrap_or(0))
    }

    /// Changes the settings of a folder. They are stored a moment after the
    /// last change, by [`store_nfos`](Self::store_nfos).
    pub fn set_nfo(&mut self, folder: Option<i64>, nfo: Nfo) {
        let id = folder.unwrap_or(0);
        let old = if nfo.is_blank() {
            if !self.nfos.contains_key(&id) {
                return;
            }
            self.nfos.remove(&id);
            None
        } else {
            self.nfos.insert(id, nfo)
        };
        if old.as_ref() != self.nfos.get(&id) || old.is_none() {
            self.nfos_changed.0.insert(id);
            self.revision += 1;
            self.nfos_changed.1 = Some(Instant::now());
        }
    }

    /// Stores changed folder settings once they have settled, or at once with
    /// `now`. Returns how long to wait before calling this again.
    pub fn store_nfos(&mut self, now: bool) -> Result<Option<Duration>> {
        let elapsed = self.nfos_changed.1.map(|changed| changed.elapsed());
        match elapsed {
            Some(elapsed) if !now && elapsed < NAMING_DELAY => {
                return Ok(Some(NAMING_DELAY - elapsed));
            }
            None if !now => return Ok(None),
            _ if self.nfos_changed.0.is_empty() => return Ok(None),
            _ => {}
        }
        // Also on failure: try again on the next change, not on every frame.
        self.nfos_changed.1 = None;
        self.store
            .save_nfos(self.nfos_changed.0.iter().map(|&id| (id, self.nfos.get(&id))), &[])?;
        self.nfos_changed.0.clear();
        Ok(None)
    }

    /// The finished `.nfo` file of a folder, or of the kit for `None`. `bitmap`
    /// is the path of its image as the file has to give it. Returns `None` when
    /// the folder needs no file.
    pub fn nfo_text(&self, folder: Option<i64>, bitmap: Option<&str>) -> Option<String> {
        let nfo = self.nfo(folder).cloned().unwrap_or_default().with_bitmap(bitmap);
        (!nfo.is_blank()).then(|| nfo.to_file_text())
    }

    /// What may not work in the file that [`nfo_text`](Self::nfo_text) gives.
    pub fn nfo_issues(
        &self,
        folder: Option<i64>,
        image: Option<nfo_engine::Image<'_>>,
    ) -> Vec<Issue> {
        let nfo = self.nfo(folder).cloned().unwrap_or_default();
        nfo_engine::check(&nfo.with_bitmap(image.map(|image| image.bitmap)), image)
    }

    /// The project's naming rules, if it has its own yet.
    pub fn naming(&self) -> Option<&Naming> {
        self.naming.as_ref()
    }

    /// Changes the naming rules. They are stored a moment after the last
    /// change, by [`store_naming`](Self::store_naming).
    pub fn set_naming(&mut self, naming: Naming) {
        if self.naming.as_ref() != Some(&naming) {
            self.naming = Some(naming);
            self.naming_changed = Some(Instant::now());
        }
    }

    /// Stores changed naming rules once they have settled, or at once with
    /// `now`. Returns how long to wait before calling this again.
    pub fn store_naming(&mut self, now: bool) -> Result<Option<Duration>> {
        let Some(changed) = self.naming_changed else { return Ok(None) };
        let elapsed = changed.elapsed();
        if !now && elapsed < NAMING_DELAY {
            return Ok(Some(NAMING_DELAY - elapsed));
        }
        // Also on failure: try again on the next change, not on every frame.
        self.naming_changed = None;
        let text = toml::to_string(&self.naming).map_err(|error| {
            LibraryError::Store(StoreError::BadValue(format!("naming rules: {error}")))
        })?;
        self.store.set_setting(NAMING_KEY, &text)?;
        Ok(None)
    }

    pub fn export_options(&self) -> &ExportOptions {
        &self.export
    }

    /// Changes the export options. They are stored like the naming rules, by
    /// [`store_export`](Self::store_export).
    pub fn set_export_options(&mut self, options: ExportOptions) {
        if self.export != options {
            self.export = options;
            self.export_changed = Some(Instant::now());
        }
    }

    pub fn store_export(&mut self, now: bool) -> Result<Option<Duration>> {
        let Some(changed) = self.export_changed else { return Ok(None) };
        let elapsed = changed.elapsed();
        if !now && elapsed < NAMING_DELAY {
            return Ok(Some(NAMING_DELAY - elapsed));
        }
        self.export_changed = None;
        let text = toml::to_string(&self.export).map_err(|error| {
            LibraryError::Store(StoreError::BadValue(format!("export options: {error}")))
        })?;
        self.store.set_setting(EXPORT_KEY, &text)?;
        Ok(None)
    }

    /// The kit folder that this project edits, if it was opened from one.
    pub fn edited(&self) -> Option<&EditedKit> {
        self.edited.as_ref()
    }

    pub fn set_edited(&mut self, edited: EditedKit) -> Result<()> {
        let text = toml::to_string(&edited).map_err(|error| {
            LibraryError::Store(StoreError::BadValue(format!("edited kit: {error}")))
        })?;
        self.store.set_setting(kit_edit::KEY, &text)?;
        self.edited = Some(edited);
        self.revision += 1;
        Ok(())
    }

    /// The category for samples that have no other.
    pub fn fallback(&self) -> i64 {
        self.categories
            .iter()
            .find(|category| category.kind == Some(CategoryKind::Other))
            .or(self.categories.last())
            .map_or(0, |category| category.id)
    }

    fn check_category_name(&self, name: &str, renaming: Option<i64>) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(LibraryError::EmptyName);
        }
        let lower = name.to_lowercase();
        let taken = self
            .categories
            .iter()
            .any(|other| Some(other.id) != renaming && other.name.to_lowercase() == lower);
        if taken {
            return Err(LibraryError::CategoryExists(name.to_owned()));
        }
        Ok(name.to_owned())
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        if let Err(error) = self.store_naming(true) {
            tracing::error!(%error, "naming rules were not stored");
        }
        if let Err(error) = self.store_export(true) {
            tracing::error!(%error, "export options were not stored");
        }
        if let Err(error) = self.store_nfos(true) {
            tracing::error!(%error, "folder settings were not stored");
        }
    }
}

/// The project name is the name of its folder.
pub fn project_name(folder: &Path) -> String {
    folder
        .file_name()
        .map_or_else(|| folder.display().to_string(), |name| name.to_string_lossy().into_owned())
}

/// Cleans up a list of category names: no blanks or repeats, and always a
/// fallback for samples that match nothing.
pub fn starting_categories(names: &[String]) -> Vec<(String, Option<CategoryKind>)> {
    let mut seen = HashSet::new();
    let mut categories: Vec<_> = names
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty() && seen.insert(name.to_lowercase()))
        .map(|name| (name.to_owned(), CategoryKind::from_name(name)))
        .collect();
    if !categories.iter().any(|(_, kind)| *kind == Some(CategoryKind::Other)) {
        let other = CategoryKind::Other;
        categories.push((other.default_name().to_owned(), Some(other)));
    }
    categories
}
