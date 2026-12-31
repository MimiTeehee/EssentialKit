//! Decides what goes in an exported kit: which samples, in which folders and
//! under which names. `export_engine` checks the result and writes it.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use serde::{Deserialize, Serialize};

use super::{
    arrange::top_group,
    export_engine::{Finding, Kit, KitFolder, KitImage, KitSample, NfoPlace},
    folder_engine::{Folder, FolderError, FolderTemplate, Structure},
    image_engine,
    library::{Library, NameSource, TrimSource},
    naming_engine::{Namer, Template, split_extension},
    nfo_engine::{self, Field, Level, Nfo, NfoTemplate},
    query::natural_order,
};
use crate::database::models::{AudioFormat, Sample};

/// Where the folders of the kit come from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// As in the Folder Builder. One folder per category if nothing is there.
    #[default]
    Project,
    Categories,
    /// A folder template, by name.
    Template(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Names {
    /// What the samples are called in the project.
    #[default]
    Current,
    /// A naming template, by name. Only names in the exported kit change.
    Template(String),
}

/// The folder that has the image of the folder around it.
const COVER: &str = "Cover";
/// A name that can't be seen. FL Studio leaves the row empty but for its icon.
const NAMELESS: &str = "\u{A0}";

/// Whether [`Look::cover`] can have made this name.
pub(super) fn is_cover_name(name: &str) -> bool {
    let number = name.strip_prefix(COVER).map(str::trim_start);
    let numbered = number.is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()));
    numbered || (!name.is_empty() && name.replace(NAMELESS, "").is_empty())
}

/// What the user chose for this project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportOptions {
    /// `None` follows the Folder Builder, or else the project.
    pub kit_name: Option<String>,
    /// `None` is the folder from the settings.
    pub destination: Option<PathBuf>,
    /// Everything else is exported, so that a new category is never forgotten.
    pub skipped_categories: HashSet<i64>,
    pub layout: Layout,
    pub names: Names,
    /// Adds a number to a name that is already taken in its folder.
    pub number_repeats: bool,
    pub empty_folders: bool,
    pub nfo: bool,
    /// An NFO template, by name. It goes over the settings of every folder, but
    /// only in the exported kit.
    pub nfo_template: Option<String>,
    pub nfo_place: NfoPlace,
    pub images: bool,
    /// FL Studio shows an image all the time. With this it is on a small folder
    /// inside, so it shows once the folder is opened.
    pub images_inside: bool,
    pub folder: bool,
    pub zip: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            kit_name: None,
            destination: None,
            skipped_categories: HashSet::new(),
            layout: Layout::Project,
            names: Names::Current,
            number_repeats: true,
            empty_folders: false,
            nfo: true,
            nfo_template: None,
            nfo_place: NfoPlace::default(),
            images: true,
            images_inside: true,
            folder: true,
            zip: false,
        }
    }
}

pub struct Request<'a> {
    pub library: &'a Library,
    pub options: &'a ExportOptions,
    /// The template that [`Layout::Template`] names.
    pub folders: Option<&'a FolderTemplate>,
    /// The template that [`Names::Template`] names.
    pub naming: Option<&'a Template>,
    /// The template that [`ExportOptions::nfo_template`] names.
    pub nfo: Option<&'a NfoTemplate>,
}

/// The kit name when the user has not typed another one for the export.
pub fn default_name(library: &Library) -> &str {
    library.structure().map_or(library.name(), |structure| &structure.kit_name)
}

/// What stays as it is when a kit is saved back into its own folder. The rest
/// goes where an export would put it.
#[derive(Debug, Clone, Default)]
pub(super) struct Kept {
    /// By folder, with 0 for the kit: where its image is in the kit.
    pub images: HashMap<i64, String>,
    /// Whether the image is on a small folder inside.
    pub covered: HashMap<i64, bool>,
    pub nfo_places: HashMap<i64, NfoPlace>,
    /// Files that other images can't take the place of, in lowercase.
    pub taken: HashSet<String>,
}

/// Puts the kit together. Reads nothing from the disk.
pub fn build(request: &Request<'_>) -> Result<Kit, FolderError> {
    build_with(request, None)
}

pub(super) fn build_with(request: &Request<'_>, kept: Option<&Kept>) -> Result<Kit, FolderError> {
    let Request { library, options, .. } = *request;
    let structure = structure(request)?;
    let name = options.kit_name.as_deref().unwrap_or(default_name(library));
    let name = if kept.is_some() { name } else { name.trim() }.to_owned();
    let look = Look::new(request, &name, &structure, kept);
    let mut kit = Kit {
        root: KitFolder { name: name.clone(), ..KitFolder::default() },
        nfo_place: options.nfo_place,
        number_repeats: options.number_repeats,
        hides_images: options.nfo,
        edited: kept.is_some(),
        ..Kit::default()
    };

    let namer = request.naming.map(Namer::new);
    let mut inside: HashMap<i64, Vec<KitSample>> = HashMap::new();
    let mut outside = 0;
    for sample in library.samples() {
        if options.skipped_categories.contains(&sample.category) {
            continue;
        }
        match structure.folder_of(sample) {
            Some(folder) => {
                let sample = name_sample(library, namer.as_ref(), sample, &mut kit.findings);
                inside.entry(folder).or_default().push(sample);
            }
            // Kits from elsewhere can have samples next to their folders.
            None if library.edited().is_some_and(|edited| edited.is_loose(sample.id)) => {
                let sample = name_sample(library, namer.as_ref(), sample, &mut kit.findings);
                kit.root.samples.push(sample);
            }
            None => outside += 1,
        }
    }
    sort(&mut kit.root.samples);
    if outside > 0 {
        let text = match outside {
            1 => "1 sample is in no folder, so it is left out.".to_owned(),
            _ => format!("{outside} samples are in no folder, so they are left out."),
        };
        kit.findings.push(Finding::warning("", text));
    }

    // Backwards, so that every folder is complete before its parent takes it.
    let mut waiting: HashMap<Option<i64>, Vec<KitFolder>> = HashMap::new();
    let mut images = Vec::new();
    for (_, Folder { id, parent, name }) in structure.walk().into_iter().rev() {
        let mut samples = inside.remove(id).unwrap_or_default();
        sort(&mut samples);
        let mut folders = waiting.remove(&Some(*id)).unwrap_or_default();
        folders.reverse();
        if samples.is_empty() && folders.is_empty() && !options.empty_folders {
            continue;
        }
        let nfo = look.nfo(Some(*id), name, &mut kit.findings);
        images.extend(look.image(Some(*id)));
        folders.splice(0..0, look.cover(Some(*id), name, &folders));
        let folder = KitFolder {
            id: Some(*id),
            name: name.clone(),
            folders,
            samples,
            nfo,
            cover: false,
            nfo_place: Some(look.place(Some(*id))),
        };
        waiting.entry(*parent).or_default().push(folder);
    }
    kit.root.folders = waiting.remove(&None).unwrap_or_default();
    kit.root.folders.reverse();
    let cover = look.cover(None, &name, &kit.root.folders);
    kit.root.folders.splice(0..0, cover);
    kit.root.nfo = look.nfo(None, &name, &mut kit.findings);
    kit.root.nfo_place = Some(look.place(None));
    images.extend(look.image(None));
    images.reverse();
    kit.images = images;
    Ok(kit)
}

fn sort(samples: &mut [KitSample]) {
    samples.sort_by_cached_key(|sample| Natural(sample.name.to_lowercase(), sample.id));
}

/// Where the images of the project go in the kit.
pub(super) fn images(
    library: &Library,
    structure: &Structure,
    kept: Option<&Kept>,
) -> Vec<image_engine::KitImage> {
    let placed = |folder| library.placed(folder);
    let mut images = image_engine::kit_images(structure, library.folder(), placed);
    let Some(kept) = kept else { return images };
    let mut taken = kept.taken.clone();
    for image in &mut images {
        let id = image.folder.unwrap_or(0);
        if let Some(path) = kept.images.get(&id) {
            let parent = image.folder.and_then(|id| structure.folder(id)?.parent);
            let from = parent.map(|parent| structure.path(parent)).unwrap_or_default();
            image.bitmap = relative(&from, path);
            image.target.clone_from(path);
            continue;
        }
        let (stem, extension) = split_extension(&image.target);
        let (stem, extension) = (stem.to_owned(), extension.to_owned());
        let mut number = 1;
        while !taken.insert(image.target.to_lowercase()) {
            number += 1;
            image.target = format!("{stem} {number}{extension}");
        }
        let file = image.target.rsplit('/').next().unwrap_or_default();
        image.bitmap = format!("{}/{file}", image_engine::IMAGES_DIR);
    }
    images
}

/// The way from a folder to a file, both starting inside the kit.
pub(super) fn relative(from: &[&str], to: &str) -> String {
    let to: Vec<&str> = to.split('/').collect();
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let same = same.min(to.len() - 1);
    format!("{}{}", "../".repeat(from.len() - same), to[same..].join("/"))
}

fn structure(request: &Request<'_>) -> Result<Structure, FolderError> {
    let library = request.library;
    let categories = library.categories();
    let from_categories =
        || Structure::from_categories(default_name(library).to_owned(), categories);
    // Folders that are also in the project's own structure keep their ids, and
    // with them their images and NFO settings.
    match (&request.options.layout, library.structure(), request.folders) {
        (Layout::Project, Some(own), _) => Ok(own.clone()),
        (Layout::Categories, Some(own), _) => own.with_categories(categories),
        (Layout::Template(_), Some(own), Some(template)) => own.with_template(template, categories),
        (Layout::Template(_), None, Some(template)) => {
            Structure::new(library.name().to_owned()).with_template(template, categories)
        }
        _ => Ok(from_categories()),
    }
}

/// Images and NFO files, in the places that the options ask for.
struct Look<'a> {
    request: &'a Request<'a>,
    kit_name: &'a str,
    images: HashMap<Option<i64>, image_engine::KitImage>,
    kept: Option<&'a Kept>,
}

impl<'a> Look<'a> {
    fn new(
        request: &'a Request<'a>,
        kit_name: &'a str,
        structure: &Structure,
        kept: Option<&'a Kept>,
    ) -> Self {
        let images = request.options.images.then(|| images(request.library, structure, kept));
        let images = images.unwrap_or_default().into_iter().map(|image| (image.folder, image));
        Self { request, kit_name, images: images.collect(), kept }
    }

    fn place(&self, folder: Option<i64>) -> NfoPlace {
        let kept = self.kept.and_then(|kept| kept.nfo_places.get(&folder.unwrap_or(0)));
        kept.copied().unwrap_or(self.request.options.nfo_place)
    }

    fn image(&self, folder: Option<i64>) -> Option<KitImage> {
        let image = self.images.get(&folder)?;
        Some(KitImage { path: image.target.clone(), source: image.source.clone(), cut: image.cut })
    }

    /// Whether the image of a folder goes on a small folder inside.
    fn inside(&self, folder: Option<i64>) -> bool {
        let kept = self.kept.and_then(|kept| kept.covered.get(&folder.unwrap_or(0)));
        *kept.unwrap_or(&self.request.options.images_inside) && self.request.options.nfo
    }

    /// The folder inside a folder that has its image, if there is one.
    fn cover(&self, folder: Option<i64>, around: &str, beside: &[KitFolder]) -> Option<KitFolder> {
        let image = self.images.get(&folder).filter(|_| self.inside(folder))?;
        let is_free = |name: &String| {
            beside.iter().all(|other| other.name.to_lowercase() != name.to_lowercase())
        };
        let row = self.request.library.cover_row(folder);
        let name = (1..)
            .map(|n| match (row.named, n) {
                (false, _) => NAMELESS.repeat(n),
                (true, 1) => COVER.to_owned(),
                (true, _) => format!("{COVER} {n}"),
            })
            .find(is_free)?;
        let mut up = if folder.is_some() { "../" } else { "" }.to_owned();
        if self.request.options.nfo_place == NfoPlace::Inside {
            up.push_str("../");
        }
        let mut nfo = Nfo::default();
        if let Some(color) = row.color.or_else(|| self.settings(folder, around).color()) {
            nfo.set_color(color);
        }
        // In front of the other folders, when the browser sorts by group, unless it was moved.
        let groups = beside
            .iter()
            .filter_map(|other| Nfo::from_bytes(other.nfo.as_deref()?).number(Field::SortGroup));
        let group = row.group.unwrap_or_else(|| top_group(groups));
        nfo.set(Field::SortGroup, &group.to_string());
        nfo.set(Field::Bitmap, &format!("{up}{}", image.bitmap));
        let nfo = Some(nfo.to_file_text().into_bytes());
        Some(KitFolder { id: folder, name, nfo, cover: true, ..KitFolder::default() })
    }

    /// What is set for a folder, with the template over it.
    fn settings(&self, folder: Option<i64>, name: &str) -> Nfo {
        let mut made = self.request.library.nfo(folder).cloned().unwrap_or_default();
        if let Some(template) = self.request.nfo {
            made.apply(&template.text, name);
        }
        made
    }

    /// What `Bitmap` says, as seen from where the NFO file goes.
    fn bitmap(&self, folder: Option<i64>) -> Option<String> {
        let image = self.images.get(&folder)?;
        Some(match (self.place(folder), folder) {
            (NfoPlace::Beside, None) => image.bitmap_beside_kit(self.kit_name),
            (NfoPlace::Beside, Some(_)) | (NfoPlace::Inside, None) => image.bitmap.clone(),
            (NfoPlace::Inside, Some(_)) => format!("../{}", image.bitmap),
        })
    }

    fn nfo(&self, folder: Option<i64>, name: &str, findings: &mut Vec<Finding>) -> Option<Vec<u8>> {
        let options = self.request.options;
        if !options.nfo {
            return None;
        }
        let mut made = self.settings(folder, name);
        let covered = self.inside(folder) && self.images.contains_key(&folder);
        if !options.images || covered {
            // Without the images, a reference to one would be broken.
            made.remove(Field::Bitmap);
        }
        let bitmap = self.bitmap(folder).filter(|_| !covered);
        let made = made.with_bitmap(bitmap.as_deref());
        if made.is_blank() {
            return None;
        }
        // The plan compares images with what is in the kit.
        let mut rest = made.clone();
        rest.remove(Field::Bitmap);
        for issue in nfo_engine::check(&rest, None) {
            if issue.level > Level::Note {
                findings.push(Finding::warning(nfo_engine::file_name(name), issue.text));
            }
        }
        Some(made.to_file_text().into_bytes())
    }
}

/// A trimmed copy is always a WAV, whatever the sample is.
fn as_wav(name: &str) -> String {
    let (stem, extension) = split_extension(name);
    match AudioFormat::from_extension(extension.trim_start_matches('.')) {
        Some(AudioFormat::Wav) => name.to_owned(),
        Some(_) => format!("{stem}.wav"),
        None => format!("{name}.wav"),
    }
}

fn name_sample(
    library: &Library,
    namer: Option<&Namer<'_>>,
    sample: &Sample,
    findings: &mut Vec<Finding>,
) -> KitSample {
    let current = &sample.info.name;
    let trim = library.trim_of(sample);
    let own = library.trim_and_source(sample).is_some_and(|(_, by)| by == TrimSource::Sample);
    let named = |name: &str| if trim.is_some() { as_wav(name) } else { name.to_owned() };
    let mut found = KitSample {
        id: sample.id,
        source: library.path_of(sample),
        name: named(current),
        proposal: None,
        trim,
        or_whole: !own,
    };
    let Some(namer) = namer else { return found };
    let source = match library.naming().map(|naming| naming.source).unwrap_or_default() {
        NameSource::Original => &sample.original_name,
        NameSource::Current => current,
    };
    let source = named(source);
    let proposal =
        library.category(sample.category).and_then(|category| namer.propose(&source, category));
    // A name that a person should look at first is never used by itself.
    let problem = match &proposal {
        None => Some("No rule in the template fits it.".to_owned()),
        Some(proposal) if proposal.is_empty() => {
            Some("The template leaves nothing of its name.".to_owned())
        }
        Some(proposal) => proposal.review.clone(),
    };
    match (problem, proposal) {
        (None, Some(proposal)) => {
            found.name = proposal.filename();
            found.proposal = Some(proposal);
        }
        (problem, _) => {
            let reason = problem.unwrap_or_default();
            findings.push(Finding::warning(current, format!("Keeps its name. {reason}")));
        }
    }
    found
}

#[derive(PartialEq, Eq)]
struct Natural(String, i64);

impl Ord for Natural {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        natural_order(&self.0, &other.0)
            .then_with(|| self.0.cmp(&other.0))
            .then_with(|| self.1.cmp(&other.1))
    }
}

impl PartialOrd for Natural {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_survive_being_stored() {
        for (layout, names) in [
            (Layout::Project, Names::Current),
            (Layout::Template("Loop kit".into()), Names::Template("Mine".into())),
        ] {
            let options = ExportOptions {
                kit_name: Some("Näme".into()),
                destination: Some("C:/Kits".into()),
                skipped_categories: HashSet::from([3]),
                layout,
                names,
                zip: true,
                ..ExportOptions::default()
            };
            let text = toml::to_string(&options).unwrap();
            assert_eq!(toml::from_str::<ExportOptions>(&text).unwrap(), options, "{text}");
        }
    }
}
