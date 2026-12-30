//! The folder structure of a kit: which folders there are, and what goes where.
//!
//! A category is in one folder, or in none. Its samples go with it, except for
//! those that were placed by hand. Nothing here touches the disk.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    database::models::{Category, CategoryKind, Sample},
    utils::validation::filename_problem,
};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FolderError {
    #[error("a name can't be empty")]
    EmptyName,
    #[error("this name can't be used: {0}")]
    BadName(String),
    #[error("there is already a folder named “{0}” there")]
    Exists(String),
    #[error("a folder can't go inside itself")]
    IntoItself,
    #[error("the folder is not there any more")]
    Missing,
}

type Result<T> = std::result::Result<T, FolderError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: i64,
    /// `None` for folders right inside the kit.
    pub parent: Option<i64>,
    pub name: String,
}

/// Where a folder goes among its new neighbours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// After everything in this folder, or in the kit for `None`.
    Inside(Option<i64>),
    Before(i64),
    After(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Structure {
    /// Name of the outermost folder.
    pub kit_name: String,
    /// Folders with the same parent are shown in this order.
    folders: Vec<Folder>,
    /// Folder of each category that is in the kit.
    categories: HashMap<i64, i64>,
    /// Samples placed by hand. `None` means left out of the kit.
    samples: HashMap<i64, Option<i64>>,
    /// Ids below this were given out before. They are never used again, because
    /// images and other settings are kept by folder id.
    next_id: i64,
}

impl Structure {
    pub fn new(kit_name: String) -> Self {
        Self { kit_name, next_id: 1, ..Self::default() }
    }

    /// Puts a stored structure back together. Whatever refers to something that
    /// does not exist is left out.
    pub fn from_parts(
        kit_name: String,
        folders: Vec<Folder>,
        categories: HashMap<i64, i64>,
        samples: HashMap<i64, Option<i64>>,
        next_id: i64,
    ) -> Self {
        let mut structure = Self { kit_name, folders, categories, samples, next_id };
        let highest = structure.folders.iter().map(|folder| folder.id).max().unwrap_or(0);
        structure.reserve_ids(highest + 1);
        // Keeps only what hangs together with the kit, so no loop can remain.
        let reachable: HashSet<i64> =
            structure.walk().iter().map(|(_, folder)| folder.id).collect();
        structure.keep_folders(&reachable);
        structure
    }

    pub fn next_id(&self) -> i64 {
        self.next_id
    }

    /// Makes sure that new folders get this id or a later one.
    pub fn reserve_ids(&mut self, below: i64) {
        self.next_id = self.next_id.max(below).max(1);
    }

    pub fn folders(&self) -> &[Folder] {
        &self.folders
    }

    pub fn categories(&self) -> &HashMap<i64, i64> {
        &self.categories
    }

    /// Samples placed by hand.
    pub fn placed(&self) -> &HashMap<i64, Option<i64>> {
        &self.samples
    }

    pub fn folder(&self, id: i64) -> Option<&Folder> {
        self.folders.iter().find(|folder| folder.id == id)
    }

    pub fn children(&self, parent: Option<i64>) -> impl Iterator<Item = &Folder> {
        self.folders.iter().filter(move |folder| folder.parent == parent)
    }

    /// Every folder from top to bottom with its depth, parents first.
    pub fn walk(&self) -> Vec<(usize, &Folder)> {
        let mut inside: HashMap<Option<i64>, Vec<&Folder>> = HashMap::new();
        for folder in self.folders.iter().rev() {
            inside.entry(folder.parent).or_default().push(folder);
        }
        let mut found = Vec::with_capacity(self.folders.len());
        let mut waiting: Vec<(usize, &Folder)> =
            inside.remove(&None).unwrap_or_default().into_iter().map(|f| (0, f)).collect();
        while let Some((depth, folder)) = waiting.pop() {
            found.push((depth, folder));
            let children = inside.remove(&Some(folder.id)).unwrap_or_default();
            waiting.extend(children.into_iter().map(|child| (depth + 1, child)));
        }
        found
    }

    /// The names from the kit down to a folder, without the kit's own.
    pub fn path(&self, id: i64) -> Vec<&str> {
        let mut names = Vec::new();
        let mut next = self.folder(id);
        while let Some(folder) = next {
            names.push(folder.name.as_str());
            next = folder.parent.and_then(|parent| self.folder(parent));
        }
        names.reverse();
        names
    }

    /// Whether `id` is `ancestor` or somewhere inside it.
    pub fn is_within(&self, id: i64, ancestor: i64) -> bool {
        let mut next = Some(id);
        while let Some(current) = next {
            if current == ancestor {
                return true;
            }
            next = self.folder(current).and_then(|folder| folder.parent);
        }
        false
    }

    /// The folder a sample goes to, or `None` when it is not in the kit.
    pub fn folder_of(&self, sample: &Sample) -> Option<i64> {
        match self.samples.get(&sample.id) {
            Some(placed) => *placed,
            None => self.categories.get(&sample.category).copied(),
        }
    }

    pub fn rename_kit(&mut self, name: &str) -> Result<()> {
        self.kit_name = check_name(name)?;
        Ok(())
    }

    pub fn add(&mut self, parent: Option<i64>, name: &str) -> Result<i64> {
        let name = self.free_name(parent, name, None)?;
        Ok(self.push(parent, name))
    }

    /// Adds a folder that is on the disk, under the very name that it has there.
    /// It must be the only one with this name.
    pub fn add_existing(&mut self, parent: Option<i64>, name: &str) -> i64 {
        self.push(parent, name.to_owned())
    }

    /// Adds a folder, with a number behind its name if that is taken.
    pub fn add_numbered(&mut self, parent: Option<i64>, name: &str) -> Result<i64> {
        let mut number = 1;
        loop {
            let candidate = if number == 1 { name.to_owned() } else { format!("{name} {number}") };
            match self.add(parent, &candidate) {
                Err(FolderError::Exists(_)) => number += 1,
                result => return result,
            }
        }
    }

    fn push(&mut self, parent: Option<i64>, name: String) -> i64 {
        self.reserve_ids(1);
        let id = self.next_id;
        self.next_id += 1;
        self.folders.push(Folder { id, parent, name });
        id
    }

    pub fn rename(&mut self, id: i64, name: &str) -> Result<()> {
        let parent = self.folder(id).ok_or(FolderError::Missing)?.parent;
        let name = self.free_name(parent, name, Some(id))?;
        if let Some(folder) = self.folders.iter_mut().find(|folder| folder.id == id) {
            folder.name = name;
        }
        Ok(())
    }

    /// Takes a folder and everything inside it out of the structure. Samples
    /// that were placed there by hand go back to where their category is.
    pub fn remove(&mut self, id: i64) {
        let keep: HashSet<i64> = self
            .folders
            .iter()
            .map(|folder| folder.id)
            .filter(|&other| !self.is_within(other, id))
            .collect();
        self.keep_folders(&keep);
    }

    fn keep_folders(&mut self, keep: &HashSet<i64>) {
        self.folders.retain(|folder| keep.contains(&folder.id));
        self.categories.retain(|_, folder| keep.contains(folder));
        self.samples.retain(|_, folder| folder.is_none_or(|folder| keep.contains(&folder)));
    }

    pub fn move_folder(&mut self, id: i64, to: Spot) -> Result<()> {
        let neighbour = match to {
            Spot::Inside(_) => None,
            Spot::Before(other) | Spot::After(other) => Some(other),
        };
        if neighbour == Some(id) {
            return Ok(());
        }
        let parent = match (to, neighbour) {
            (Spot::Inside(parent), _) => parent,
            (_, Some(other)) => self.folder(other).ok_or(FolderError::Missing)?.parent,
            (_, None) => None,
        };
        if let Some(parent) = parent {
            self.folder(parent).ok_or(FolderError::Missing)?;
            if self.is_within(parent, id) {
                return Err(FolderError::IntoItself);
            }
        }
        let name = self.folder(id).ok_or(FolderError::Missing)?.name.clone();
        self.free_name(parent, &name, Some(id))?;
        let from = self.folders.iter().position(|folder| folder.id == id);
        let mut folder = self.folders.remove(from.ok_or(FolderError::Missing)?);
        folder.parent = parent;
        let next_to = neighbour.and_then(|id| self.folders.iter().position(|f| f.id == id));
        let place = match (to, next_to) {
            (Spot::Before(_), Some(place)) => place,
            (Spot::After(_), Some(place)) => place + 1,
            _ => self.folders.len(),
        };
        self.folders.insert(place, folder);
        Ok(())
    }

    /// Moves a folder one place up or down among its neighbours. Returns
    /// whether there was room.
    pub fn nudge(&mut self, id: i64, down: bool) -> bool {
        let Some(parent) = self.folder(id).map(|folder| folder.parent) else { return false };
        let row: Vec<i64> = self.children(parent).map(|folder| folder.id).collect();
        let at = row.iter().position(|&other| other == id).unwrap_or(0);
        let spot = if down {
            row.get(at + 1).map(|&other| Spot::After(other))
        } else {
            at.checked_sub(1).map(|before| Spot::Before(row[before]))
        };
        spot.is_some_and(|spot| self.move_folder(id, spot).is_ok())
    }

    /// `order` has to be the folders inside `parent`, each of them once.
    pub(super) fn set_order(&mut self, parent: Option<i64>, order: &[i64]) {
        let mut sorted: Vec<Folder> =
            order.iter().filter_map(|&id| self.folder(id)).cloned().collect();
        debug_assert_eq!(sorted.len(), self.children(parent).count());
        let places = self.folders.iter_mut().filter(|folder| folder.parent == parent);
        for (place, folder) in places.zip(sorted.drain(..)) {
            *place = folder;
        }
    }

    /// Puts a category in a folder, or takes it out of the kit.
    pub fn assign(&mut self, category: i64, folder: Option<i64>) {
        match folder {
            Some(folder) => self.categories.insert(category, folder),
            None => self.categories.remove(&category),
        };
    }

    /// Places samples by hand, or leaves them out with `None`.
    pub fn place(&mut self, samples: impl IntoIterator<Item = i64>, folder: Option<i64>) {
        self.samples.extend(samples.into_iter().map(|sample| (sample, folder)));
    }

    /// Lets samples go with their category again.
    pub fn release(&mut self, samples: &HashSet<i64>) {
        self.samples.retain(|sample, _| !samples.contains(sample));
    }

    /// Forgets categories and samples that are not in the project any more.
    pub fn retain(&mut self, categories: &[Category], samples: &HashSet<i64>) {
        self.categories.retain(|id, _| categories.iter().any(|category| category.id == *id));
        self.samples.retain(|id, _| samples.contains(id));
    }

    fn free_name(&self, parent: Option<i64>, name: &str, renaming: Option<i64>) -> Result<String> {
        let name = check_name(name)?;
        let lower = name.to_lowercase();
        let taken = self
            .children(parent)
            .any(|other| Some(other.id) != renaming && other.name.to_lowercase() == lower);
        if taken { Err(FolderError::Exists(name)) } else { Ok(name) }
    }

    /// One folder for each category, in the order of the project.
    pub fn from_categories(kit_name: String, categories: &[Category]) -> Self {
        let mut structure = Self::new(kit_name);
        for category in categories {
            let name = crate::utils::filesystem::safe_component(&category.name);
            if let Ok(folder) = structure.add_numbered(None, &name) {
                structure.assign(category.id, Some(folder));
            }
        }
        structure
    }

    pub fn to_template(&self, categories: &[Category]) -> FolderTemplate {
        FolderTemplate { folders: self.template_folders(None, categories) }
    }

    fn template_folders(
        &self,
        parent: Option<i64>,
        categories: &[Category],
    ) -> Vec<TemplateFolder> {
        self.children(parent)
            .map(|folder| TemplateFolder {
                name: folder.name.clone(),
                categories: categories
                    .iter()
                    .filter(|category| self.categories.get(&category.id) == Some(&folder.id))
                    .map(reference)
                    .collect(),
                folders: self.template_folders(Some(folder.id), categories),
            })
            .collect()
    }

    /// One folder for each category instead of the folders there are now.
    pub fn with_categories(&self, categories: &[Category]) -> Result<Self> {
        let wanted = Self::from_categories(String::new(), categories);
        self.with_template(&wanted.to_template(categories), categories)
    }

    /// The structure of a template for this kit. A folder at the same path as
    /// one that is there now is the same folder, and keeps its id and the
    /// samples placed in it by hand.
    pub fn with_template(
        &self,
        template: &FolderTemplate,
        categories: &[Category],
    ) -> Result<Self> {
        let key = |structure: &Self, id: i64| structure.path(id).join("/").to_lowercase();
        let mut old: HashMap<String, i64> =
            self.folders.iter().map(|folder| (key(self, folder.id), folder.id)).collect();
        let mut new = Self::new(self.kit_name.clone());
        new.reserve_ids(self.next_id);
        let mut waiting: Vec<(Option<i64>, &TemplateFolder)> =
            template.folders.iter().rev().map(|folder| (None, folder)).collect();
        while let Some((parent, folder)) = waiting.pop() {
            let mut id = new.add(parent, &folder.name)?;
            if let Some(known) = old.remove(&key(&new, id))
                && let Some(added) = new.folders.last_mut()
            {
                added.id = known;
                id = known;
            }
            for wanted in &folder.categories {
                if let Some(category) = resolve(wanted, categories) {
                    new.categories.entry(category).or_insert(id);
                }
            }
            waiting.extend(folder.folders.iter().rev().map(|inner| (Some(id), inner)));
        }
        new.samples.clone_from(&self.samples);
        let there = new.folders.iter().map(|folder| folder.id).collect();
        new.keep_folders(&there);
        Ok(new)
    }
}

fn check_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(FolderError::EmptyName);
    }
    match filename_problem(name) {
        Some(problem) => Err(FolderError::BadName(problem.trim_end_matches('.').to_lowercase())),
        None => Ok(name.to_owned()),
    }
}

/// A folder structure that can be used in any project. Refers to categories by
/// name, because each project has its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderTemplate {
    pub folders: Vec<TemplateFolder>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateFolder {
    pub name: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folders: Vec<TemplateFolder>,
}

impl FolderTemplate {
    /// Every folder from top to bottom with its depth.
    pub fn walk(&self) -> Vec<(usize, &TemplateFolder)> {
        let mut found = Vec::new();
        let mut waiting: Vec<_> = self.folders.iter().rev().map(|folder| (0, folder)).collect();
        while let Some((depth, folder)) = waiting.pop() {
            found.push((depth, folder));
            waiting.extend(folder.folders.iter().rev().map(|inner| (depth + 1, inner)));
        }
        found
    }

    /// The templates that are always there, for different types of kit.
    pub fn built_in() -> Vec<(&'static str, Self)> {
        use CategoryKind::{
            Bass808, Claps, Fx, HiHats, Kicks, Loops, Other, Percussion, Snares, Vocals,
        };
        let one = |kind: CategoryKind| with(kind.default_name(), &[kind], Vec::new());
        let bare = |name: &str| with(name, &[], Vec::new());
        let hats = || with("Hi-Hats", &[HiHats], vec![bare("Closed"), bare("Open")]);
        let hits = [Bass808, Kicks, Snares, Claps, HiHats, Percussion];
        let kit = |folders| Self { folders };
        vec![
            (
                "Drumkit",
                kit(vec![
                    one(Bass808),
                    one(Kicks),
                    one(Snares),
                    one(Claps),
                    hats(),
                    one(Percussion),
                    one(Fx),
                    one(Loops),
                ]),
            ),
            (
                "One-shots and loops",
                kit(vec![
                    with(
                        "One-Shots",
                        &[Other],
                        hits.into_iter().chain([Fx, Vocals]).map(one).collect(),
                    ),
                    one(Loops),
                ]),
            ),
            (
                "Loop kit",
                kit(vec![one(Loops), one(Vocals), one(Fx), with("One-Shots", &hits, Vec::new())]),
            ),
        ]
    }
}

fn with(name: &str, kinds: &[CategoryKind], folders: Vec<TemplateFolder>) -> TemplateFolder {
    let categories = kinds.iter().map(|kind| kind.default_name().to_owned()).collect();
    TemplateFolder { name: name.to_owned(), categories, folders }
}

/// How a template refers to a category. Built-in ones keep their first name, so
/// that a template still fits where they are called something else.
fn reference(category: &Category) -> String {
    category.kind.map_or_else(|| category.name.clone(), |kind| kind.default_name().to_owned())
}

fn resolve(wanted: &str, categories: &[Category]) -> Option<i64> {
    let lower = wanted.trim().to_lowercase();
    let kind = CategoryKind::from_name(wanted);
    categories
        .iter()
        .find(|category| kind.is_some() && category.kind == kind)
        .or_else(|| categories.iter().find(|category| category.name.to_lowercase() == lower))
        .map(|category| category.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn categories() -> Vec<Category> {
        let kinds = CategoryKind::ALL.into_iter().enumerate();
        kinds
            .map(|(i, kind)| Category {
                id: i as i64 + 1,
                name: kind.default_name().to_owned(),
                kind: Some(kind),
            })
            .collect()
    }

    /// The tree as text, one folder a line.
    fn shown(structure: &Structure) -> Vec<String> {
        let line = |(depth, folder): (usize, &Folder)| "-".repeat(depth) + &folder.name;
        structure.walk().into_iter().map(line).collect()
    }

    #[test]
    fn folders_can_be_nested_and_rearranged() {
        let mut kit = Structure::new("KIT".to_owned());
        let hats = kit.add(None, " Hats ").unwrap();
        let open = kit.add(Some(hats), "Open").unwrap();
        let closed = kit.add(Some(hats), "Closed").unwrap();
        let kicks = kit.add(None, "Kicks").unwrap();
        assert_eq!(shown(&kit), ["Hats", "-Open", "-Closed", "Kicks"]);
        assert_eq!(kit.path(closed), ["Hats", "Closed"]);

        kit.move_folder(closed, Spot::Before(open)).unwrap();
        kit.move_folder(kicks, Spot::Before(hats)).unwrap();
        assert_eq!(shown(&kit), ["Kicks", "Hats", "-Closed", "-Open"]);
        assert!(kit.nudge(kicks, true));
        assert!(!kit.nudge(kicks, true));
        kit.move_folder(open, Spot::After(hats)).unwrap();
        kit.move_folder(kicks, Spot::Inside(Some(hats))).unwrap();
        assert_eq!(shown(&kit), ["Hats", "-Closed", "-Kicks", "Open"]);

        assert_eq!(kit.move_folder(hats, Spot::Inside(Some(closed))), Err(FolderError::IntoItself));
        assert_eq!(kit.move_folder(hats, Spot::Before(closed)), Err(FolderError::IntoItself));
        assert_eq!(kit.move_folder(hats, Spot::Inside(Some(99))), Err(FolderError::Missing));
        assert_eq!(shown(&kit), ["Hats", "-Closed", "-Kicks", "Open"]);
    }

    #[test]
    fn names_have_to_work_as_windows_folders() {
        let mut kit = Structure::new("KIT".to_owned());
        let hats = kit.add(None, "Hats").unwrap();
        assert_eq!(kit.add(None, "HATS"), Err(FolderError::Exists("HATS".to_owned())));
        assert_eq!(kit.add(None, "  "), Err(FolderError::EmptyName));
        assert!(matches!(kit.add(None, "a/b"), Err(FolderError::BadName(_))));
        assert!(matches!(kit.rename_kit("CON"), Err(FolderError::BadName(_))));
        kit.add(Some(hats), "Hats").unwrap();
        kit.rename(hats, "HATS").unwrap();
        let second = kit.add_numbered(None, "Hats").unwrap();
        assert_eq!(kit.folder(second).unwrap().name, "Hats 2");
        assert!(kit.rename(second, "hats").is_err());
        // A move can't cause a repeat either.
        let inner = kit.children(Some(hats)).next().unwrap().id;
        assert!(matches!(kit.move_folder(inner, Spot::Inside(None)), Err(FolderError::Exists(_))));
    }

    #[test]
    fn removing_a_folder_takes_its_contents_out() {
        let mut kit = Structure::from_categories("KIT".to_owned(), &categories());
        assert_eq!(kit.folders().len(), 10);
        let kicks = kit.categories()[&1];
        let inner = kit.add(Some(kicks), "Deep").unwrap();
        kit.assign(2, Some(inner));
        kit.place([5, 6], Some(inner));
        kit.place([7], None);
        kit.remove(kicks);
        assert!(kit.folder(inner).is_none());
        assert_eq!(kit.categories().len(), 8);
        assert_eq!(kit.placed(), &HashMap::from([(7, None)]));
        kit.retain(&categories()[2..3], &HashSet::new());
        assert_eq!((kit.categories().len(), kit.placed().len()), (1, 0));
    }

    #[test]
    fn templates_fit_other_projects() {
        let mut from = Structure::new("A".to_owned());
        let hats = from.add(None, "HATS").unwrap();
        let open = from.add(Some(hats), "Open").unwrap();
        from.assign(4, Some(hats));
        from.assign(11, Some(open));
        let mut theirs = categories();
        theirs.push(Category { id: 11, name: "Rides".to_owned(), kind: None });
        let template = from.to_template(&theirs);
        let text = toml::to_string_pretty(&template).unwrap();
        assert_eq!(toml::from_str::<FolderTemplate>(&text).unwrap(), template, "{text}");

        let mut mine = categories();
        // Renamed here, but still the hi-hats.
        mine[3].name = "Cymbals".to_owned();
        let mut kit = Structure::new("B".to_owned());
        let old = kit.add(None, "hats").unwrap();
        let gone = kit.add(None, "Gone").unwrap();
        kit.place([1], Some(old));
        kit.place([2], Some(gone));
        kit.place([3], None);
        let kit = kit.with_template(&template, &mine).unwrap();
        assert_eq!(
            (kit.kit_name.as_str(), shown(&kit)),
            ("B", vec!["HATS".into(), "-Open".into()])
        );
        let hats = kit.children(None).next().unwrap().id;
        assert_eq!(hats, old, "the same folder");
        assert!(kit.folders().iter().all(|folder| folder.id != gone), "ids are not used again");
        assert_eq!(kit.categories(), &HashMap::from([(4, hats)]));
        assert_eq!(kit.placed(), &HashMap::from([(1, Some(hats)), (3, None)]));
    }

    #[test]
    fn built_in_templates_are_valid() {
        for (name, template) in FolderTemplate::built_in() {
            let kit = Structure::default().with_template(&template, &categories()).unwrap();
            assert_eq!(kit.folders().len(), template.walk().len(), "{name}");
            assert!(kit.categories().len() >= 8, "{name}");
        }
    }

    #[test]
    fn damaged_structures_are_repaired() {
        let folder = |id, parent| Folder { id, parent, name: id.to_string() };
        let folders = vec![
            folder(1, None),
            folder(2, Some(3)),
            folder(3, Some(2)),
            folder(4, Some(1)),
            folder(5, Some(9)),
        ];
        let categories = HashMap::from([(1, 4), (2, 3)]);
        let samples = HashMap::from([(1, Some(5)), (2, Some(1))]);
        let kit = Structure::from_parts("K".to_owned(), folders, categories, samples, 0);
        assert_eq!(shown(&kit), ["1", "-4"]);
        assert_eq!((kit.categories().len(), kit.placed().len(), kit.next_id()), (1, 1, 6));
    }
}
