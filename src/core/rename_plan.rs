//! The preview: new names for many samples, checked against each other, the
//! rest of the project and the disk. Nothing here changes anything.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
};

use super::{
    counting::{Counted, file_by_value},
    library::{Library, NameChange, NameSource, Naming},
    naming_engine::{Namer, Proposal, split_extension},
    query::natural_order,
    renamer::key,
};
use crate::{
    database::models::{AudioFormat, Location, Sample},
    utils::validation::{MAX_PATH, filename_problem},
};

/// Which samples to rename.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    All,
    Category(i64),
    /// An original folder and everything in it, as in `NewSample::folder`.
    Folder(String),
    Samples(HashSet<i64>),
}

impl Scope {
    pub fn includes(&self, sample: &Sample) -> bool {
        match self {
            Self::All => true,
            Self::Category(id) => sample.category == *id,
            Self::Folder(folder) => sample
                .info
                .folder
                .strip_prefix(folder.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')),
            Self::Samples(ids) => ids.contains(&sample.id),
        }
    }
}

/// What the user decided about one row.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Choice {
    /// A name typed by hand.
    pub name: Option<String>,
    /// Ticked or unticked by hand.
    pub included: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Valid,
    /// Has this name already.
    Unchanged,
    /// Left out until the user ticks it.
    Review,
    /// Another sample would get the same name.
    Duplicate,
    /// Something that is not being renamed has the name.
    Conflict,
    Invalid,
    Empty,
}

impl Status {
    pub const ALL: [Self; 7] = [
        Self::Valid,
        Self::Review,
        Self::Duplicate,
        Self::Conflict,
        Self::Invalid,
        Self::Empty,
        Self::Unchanged,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Valid => "Valid",
            Self::Unchanged => "No change",
            Self::Review => "Needs review",
            Self::Duplicate => "Duplicate",
            Self::Conflict => "Conflict",
            Self::Invalid => "Invalid",
            Self::Empty => "Empty",
        }
    }

    /// Whether ticking the row can have an effect.
    pub const fn can_include(self) -> bool {
        !matches!(self, Self::Unchanged | Self::Invalid | Self::Empty)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub sample: i64,
    /// The name the new one was made from.
    pub source: String,
    pub new_name: String,
    pub status: Status,
    /// What is wrong, or worth knowing.
    pub note: String,
    pub included: bool,
    /// The name was typed by hand.
    pub edited: bool,
    /// What applying the plan does to this sample. `None` leaves it alone.
    pub change: Option<NameChange>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub rows: Vec<Row>,
}

impl Plan {
    pub fn changes(&self) -> Vec<NameChange> {
        self.rows.iter().filter_map(|row| row.change.clone()).collect()
    }

    pub fn count(&self, status: Status) -> usize {
        self.rows.iter().filter(|row| row.status == status).count()
    }
}

/// Everything in the folders where files will be renamed.
#[derive(Debug, Clone, Default)]
pub struct DiskNames(HashSet<String>);

impl DiskNames {
    /// Reads the folders. Slow on a slow disk, so not for the GUI thread.
    pub fn read(folders: &[PathBuf]) -> Self {
        let mut names = HashSet::new();
        for folder in folders {
            match std::fs::read_dir(folder) {
                Ok(entries) => names.extend(entries.flatten().map(|entry| key(&entry.path()))),
                // Renaming in it will fail too, and say why.
                Err(error) => {
                    tracing::warn!(%error, folder = %folder.display(), "folder not checked");
                }
            }
        }
        Self(names)
    }

    /// Whether a file is there, by its [`key`].
    pub fn has(&self, file: &str) -> bool {
        self.0.contains(file)
    }
}

pub struct Request<'a> {
    pub library: &'a Library,
    pub naming: &'a Naming,
    pub scope: &'a Scope,
    pub choices: &'a HashMap<i64, Choice>,
    /// Also rename the user's own files. Copies in the project always are.
    pub rename_originals: bool,
    pub disk: &'a DiskNames,
}

/// The folders a [`DiskNames`] is needed for.
pub fn folders(library: &Library, scope: &Scope, rename_originals: bool) -> Vec<PathBuf> {
    let folders: HashSet<PathBuf> = library
        .samples()
        .iter()
        .filter(|sample| scope.includes(sample) && renames_file(sample, rename_originals))
        .filter_map(|sample| library.path_of(sample).parent().map(Path::to_path_buf))
        .collect();
    let mut folders: Vec<_> = folders.into_iter().collect();
    folders.sort();
    folders
}

fn renames_file(sample: &Sample, rename_originals: bool) -> bool {
    rename_originals || matches!(sample.info.location, Location::Managed(_))
}

/// Something only one sample can have.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    /// A name within a category. Categories become folders in the kit.
    Name(i64, String),
    /// A path on disk.
    File(String),
}

/// A row with what is needed to check it.
struct Draft<'a> {
    row: Row,
    sample: &'a Sample,
    proposal: Option<Proposal>,
    on_disk: bool,
}

impl Draft<'_> {
    fn target_path(&self, library: &Library) -> Option<PathBuf> {
        self.on_disk.then(|| library.path_of(self.sample).with_file_name(&self.row.new_name))
    }

    fn target_keys(&self, library: &Library, name: &str) -> Vec<Key> {
        let mut keys = vec![Key::Name(self.sample.category, name.to_lowercase())];
        if self.on_disk {
            keys.push(Key::File(key(&library.path_of(self.sample).with_file_name(name))));
        }
        keys
    }

    /// What this sample gives up when it is renamed.
    fn current_keys(&self, library: &Library) -> Vec<Key> {
        let mut keys = vec![name_key(self.sample)];
        if self.on_disk {
            keys.push(Key::File(key(&library.path_of(self.sample))));
        }
        keys
    }

    fn stop(&mut self, status: Status, note: impl Into<String>) {
        self.row.status = status;
        self.row.note = note.into();
        self.row.change = None;
    }
}

fn name_key(sample: &Sample) -> Key {
    Key::Name(sample.category, sample.info.name.to_lowercase())
}

/// Works out the preview. Applying all of its changes at once can not make two
/// samples clash.
pub fn build(request: &Request<'_>) -> Plan {
    let library = request.library;
    let namer = Namer::new(&request.naming.template);
    let mut drafts: Vec<Draft<'_>> = library
        .samples()
        .iter()
        .filter(|sample| request.scope.includes(sample))
        .map(|sample| draft(request, &namer, sample))
        .collect();
    sort(library, &mut drafts);

    if request.naming.number_repeats {
        number_repeats(request, &mut drafts);
    }
    for draft in &mut drafts {
        check_alone(library, draft);
    }
    check_together(request, &mut drafts);
    Plan { rows: drafts.into_iter().map(|draft| draft.row).collect() }
}

/// Checks a name typed for one sample. Returns `None` when it has it already,
/// and an explanation when it can't have it.
pub fn one(library: &Library, sample: i64, name: &str) -> Result<Option<NameChange>, String> {
    let choice = Choice { name: Some(name.to_owned()), included: Some(true) };
    let plan = build(&Request {
        library,
        naming: &Naming::default(),
        scope: &Scope::Samples(HashSet::from([sample])),
        choices: &HashMap::from([(sample, choice)]),
        rename_originals: false,
        // Looking in one folder is not worth a thread, and the renamer itself
        // never overwrites a file.
        disk: &DiskNames::default(),
    });
    let Some(row) = plan.rows.into_iter().next() else { return Ok(None) };
    match row.status {
        Status::Valid | Status::Unchanged | Status::Review => Ok(row.change),
        _ => Err(row.note),
    }
}

fn draft<'a>(request: &Request<'_>, namer: &Namer<'_>, sample: &'a Sample) -> Draft<'a> {
    let source = match request.naming.source {
        NameSource::Original => &sample.original_name,
        NameSource::Current => &sample.info.name,
    };
    let choice = request.choices.get(&sample.id);
    let typed = choice.and_then(|choice| choice.name.clone());
    let category = request.library.category(sample.category);
    let proposal = match typed {
        Some(_) => None,
        None => category.and_then(|category| namer.propose(source, category)),
    };
    let (new_name, status, note) = match (&typed, &proposal) {
        (Some(name), _) => (name.clone(), Status::Valid, String::new()),
        (None, None) => {
            let note = "No rule that is switched on fits this category.";
            (sample.info.name.clone(), Status::Unchanged, note.to_owned())
        }
        (None, Some(proposal)) if proposal.is_empty() => {
            (String::new(), Status::Empty, "The rules leave nothing of this name.".to_owned())
        }
        (None, Some(proposal)) => match &proposal.review {
            Some(reason) => (proposal.filename(), Status::Review, reason.clone()),
            None => (proposal.filename(), Status::Valid, String::new()),
        },
    };
    let included = choice.and_then(|choice| choice.included).unwrap_or(status == Status::Valid);
    let row = Row {
        sample: sample.id,
        source: source.clone(),
        new_name,
        status,
        note,
        included,
        edited: typed.is_some(),
        change: None,
    };
    Draft { row, sample, proposal, on_disk: renames_file(sample, request.rename_originals) }
}

fn sort(library: &Library, drafts: &mut [Draft<'_>]) {
    let order: HashMap<i64, usize> =
        library.categories().iter().enumerate().map(|(i, category)| (category.id, i)).collect();
    drafts.sort_by_cached_key(|draft| {
        let position = order.get(&draft.sample.category).copied();
        (position, Natural(file_by_value(&draft.row.source)), draft.sample.id)
    });
}

#[derive(PartialEq, Eq)]
struct Natural(String);

impl Ord for Natural {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        natural_order(&self.0, &other.0).then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for Natural {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Whether a row takes part, before clashes are looked for.
fn takes_part(row: &Row) -> bool {
    row.included && row.status.can_include()
}

/// Everything that stays taken when the drafts that take part move away.
fn staying(request: &Request<'_>, drafts: &[Draft<'_>]) -> HashSet<Key> {
    let library = request.library;
    let mut leaving_ids = HashSet::new();
    let mut leaving_files = HashSet::new();
    for draft in drafts.iter().filter(|draft| takes_part(&draft.row)) {
        leaving_ids.insert(draft.sample.id);
        if draft.on_disk {
            leaving_files.insert(key(&library.path_of(draft.sample)));
        }
    }
    let names =
        library.samples().iter().filter(|sample| !leaving_ids.contains(&sample.id)).map(name_key);
    let files = request.disk.0.iter().filter(|file| !leaving_files.contains(*file));
    names.chain(files.cloned().map(Key::File)).collect()
}

/// Gives names that are already taken a number. Names that end with a number go on
/// from the highest one in their category, others start at 2.
fn number_repeats(request: &Request<'_>, drafts: &mut [Draft<'_>]) {
    let library = request.library;
    let mut taken = staying(request, drafts);
    // Names that others have now, or will get without a number, are avoided, so
    // that numbering one sample never pushes another out of its place.
    let mut reserved: HashSet<Key> = library.samples().iter().map(name_key).collect();
    reserved.extend(request.disk.0.iter().cloned().map(Key::File));
    for draft in drafts.iter().filter(|draft| takes_part(&draft.row)) {
        reserved.extend(draft.target_keys(library, &draft.row.new_name));
    }
    let mut next: HashMap<Key, i64> = HashMap::new();
    let mut highest = highest_numbers(library, drafts);
    for draft in drafts.iter_mut().filter(|draft| takes_part(&draft.row)) {
        let mut keys = draft.target_keys(library, &draft.row.new_name);
        if keys.iter().any(|key| taken.contains(key))
            && let Some(proposal) = &draft.proposal
        {
            let own = draft.current_keys(library);
            let free =
                |key: &Key| !taken.contains(key) && (!reserved.contains(key) || own.contains(key));
            let (stem, extension) = split_extension(&draft.row.new_name);
            let counted = Counted::read(stem);
            let family = counted.as_ref().map(|name| (draft.sample.category, name.family()));
            // Doing it again gives the same number, whatever else was added since.
            let (stem, own_extension) = split_extension(&draft.sample.info.name);
            let current = Counted::read(stem)
                .map(|name| (draft.sample.category, name.family()))
                .filter(|current| Some(current) == family.as_ref() && own_extension == extension);
            if current.is_some()
                && let current = draft.target_keys(library, &draft.sample.info.name)
                && current.iter().all(free)
            {
                draft.row.new_name.clone_from(&draft.sample.info.name);
                taken.extend(current);
                continue;
            }
            let extension = extension.to_owned();
            let number = match family {
                Some(family) => highest.entry(family).or_insert(1),
                None => next.entry(keys[0].clone()).or_insert(1),
            };
            loop {
                *number += 1;
                let name = match &counted {
                    Some(counted) => counted.with(*number) + &extension,
                    None => proposal.numbered(*number),
                };
                keys = draft.target_keys(library, &name);
                if keys.iter().all(free) {
                    draft.row.new_name = name;
                    break;
                }
            }
        }
        taken.extend(keys);
    }
}

/// The highest number of each kind of name, by category, once the plan is done.
fn highest_numbers(library: &Library, drafts: &[Draft<'_>]) -> HashMap<(i64, String), i64> {
    let leaving = drafts.iter().filter(|draft| takes_part(&draft.row));
    let leaving: HashMap<i64, &str> =
        leaving.map(|draft| (draft.sample.id, draft.row.new_name.as_str())).collect();
    let mut highest = HashMap::new();
    for sample in library.samples() {
        let name = leaving.get(&sample.id).copied().unwrap_or(&sample.info.name);
        if let Some(name) = Counted::read(split_extension(name).0) {
            let number = highest.entry((sample.category, name.family())).or_insert(1);
            *number = name.number.max(*number);
        }
    }
    highest
}

/// Problems that a row has all by itself.
fn check_alone(library: &Library, draft: &mut Draft<'_>) {
    if matches!(draft.row.status, Status::Unchanged | Status::Empty) {
        return;
    }
    if draft.row.new_name.trim().is_empty() {
        return draft.stop(Status::Empty, "The new name is empty.");
    }
    if let Some(problem) = filename_problem(&draft.row.new_name) {
        return draft.stop(Status::Invalid, problem);
    }
    // Only possible for typed names. FL Studio goes by the extension.
    let (_, extension) = split_extension(&draft.row.new_name);
    let format = AudioFormat::from_extension(extension.trim_start_matches('.'));
    if format != Some(draft.sample.info.format) {
        let (_, extension) = split_extension(&draft.sample.info.name);
        return draft.stop(Status::Invalid, format!("The name has to end in {extension}"));
    }
    let target = draft.target_path(library);
    let same_name = draft.row.new_name == draft.sample.info.name;
    let same_file = match &draft.sample.info.location {
        // A copy can have a number in its filename that its name does not.
        Location::Managed(_) => true,
        Location::Reference(path) => target.as_ref().is_none_or(|target| target == path),
    };
    if same_name && same_file {
        return draft.stop(Status::Unchanged, "");
    }
    if let Some(target) = target {
        if library.is_missing(draft.sample.id) {
            return draft.stop(Status::Invalid, "The file is missing, so it can't be renamed.");
        }
        if target.as_os_str().to_string_lossy().encode_utf16().count() > MAX_PATH {
            let note = format!("With its folder it is longer than {MAX_PATH} characters.");
            draft.stop(Status::Invalid, note);
        }
    }
}

/// Finds clashes. A sample that has to stay keeps its old name taken, which can
/// stop another one in turn.
fn check_together(request: &Request<'_>, drafts: &mut [Draft<'_>]) {
    let library = request.library;
    let mut staying = staying(request, drafts);
    let mut wanted: HashMap<Key, Vec<usize>> = HashMap::new();
    for (index, draft) in drafts.iter().enumerate().filter(|(_, d)| takes_part(&d.row)) {
        for key in draft.target_keys(library, &draft.row.new_name) {
            wanted.entry(key).or_default().push(index);
        }
    }

    let mut stopped = VecDeque::new();
    let mut moving: Vec<bool> = drafts.iter().map(|draft| takes_part(&draft.row)).collect();
    for rivals in wanted.values().filter(|rivals| rivals.len() > 1) {
        for &index in rivals {
            if std::mem::replace(&mut moving[index], false) {
                let other = rivals.iter().find(|other| **other != index).copied();
                let other = other.map(|other| drafts[other].row.source.clone());
                let note = format!("“{}” would get the same name.", other.unwrap_or_default());
                drafts[index].stop(Status::Duplicate, note);
                stopped.push_back(index);
            }
        }
    }
    for (key, rivals) in &wanted {
        if staying.contains(key) {
            for &index in rivals {
                if std::mem::replace(&mut moving[index], false) {
                    conflict(library, &mut drafts[index], key);
                    stopped.push_back(index);
                }
            }
        }
    }
    while let Some(index) = stopped.pop_front() {
        for key in drafts[index].current_keys(library) {
            for &rival in wanted.get(&key).into_iter().flatten() {
                if std::mem::replace(&mut moving[rival], false) {
                    conflict(library, &mut drafts[rival], &key);
                    stopped.push_back(rival);
                }
            }
            staying.insert(key);
        }
    }

    for (draft, moving) in drafts.iter_mut().zip(moving) {
        if moving {
            let path = draft
                .on_disk
                .then(|| draft.sample.info.location.path().with_file_name(&draft.row.new_name));
            let name = draft.row.new_name.clone();
            draft.row.change = Some(NameChange { sample: draft.sample.id, name, path });
        }
    }
}

fn conflict(library: &Library, draft: &mut Draft<'_>, key: &Key) {
    let note = match key {
        Key::Name(category, _) => {
            let name = library.category(*category).map_or("", |category| &category.name);
            format!("Another sample in “{name}” has this name and keeps it.")
        }
        Key::File(_) => "A file with this name is already in the folder.".to_owned(),
    };
    draft.stop(Status::Conflict, note);
}
