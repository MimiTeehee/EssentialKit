//! Templates that hold several parts of a kit at once: naming rules, folders,
//! and the NFO settings and images of those folders.
//!
//! The images lie beside the templates, in a folder that all of them share. A
//! template names the ones it uses, so copying or renaming one is still a matter
//! of a single file.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{
    arrange::turned_around,
    folder_engine::{FolderTemplate, Structure},
    image_engine::{IMAGES_DIR, has_image_extension, same},
    image_fit::Fit,
    library::{CoverRow, Library},
    naming_engine::Template,
    nfo_engine::{Field, Nfo},
    template_engine::{TemplateError, TemplateStore},
};
use crate::utils::filesystem;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KitTemplate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub naming: Option<NamingPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folders: Option<FolderTemplate>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub looks: Vec<FolderLook>,
    /// `SortGroup` counts from the bottom, as in FL Studio. Not in old templates.
    pub highest_first: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NamingPart {
    /// The naming template that the rules came from.
    pub name: String,
    pub template: Template,
}

/// How one folder looks in FL Studio.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderLook {
    /// Names from the top of the kit down. Empty for the kit itself.
    pub path: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nfo: Option<Nfo>,
    /// A file in the folder for images.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// The part of the image to show, and its size.
    #[serde(skip_serializing_if = "Fit::is_default")]
    pub fit: Fit,
    /// The row above the image.
    #[serde(skip_serializing_if = "CoverRow::is_default")]
    pub cover: CoverRow,
}

/// Which parts to save or to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parts {
    pub naming: bool,
    pub folders: bool,
    pub nfo: bool,
    pub images: bool,
}

impl Parts {
    pub const fn any(self) -> bool {
        self.naming || self.folders || self.nfo || self.images
    }

    /// What there is to save in a project.
    pub fn of_project(library: &Library) -> Self {
        let kit = library.structure();
        let ids = || kit.into_iter().flat_map(folder_ids);
        Self {
            naming: library.naming().is_some(),
            folders: kit.is_some_and(|kit| !kit.folders().is_empty()),
            nfo: ids().any(|folder| library.nfo(folder).is_some()),
            images: ids().any(|folder| library.image_of(folder).is_some()),
        }
    }
}

fn folder_ids(kit: &Structure) -> impl Iterator<Item = Option<i64>> {
    std::iter::once(None).chain(kit.walk().into_iter().map(|(_, folder)| Some(folder.id)))
}

impl KitTemplate {
    pub fn parts(&self) -> Parts {
        Parts {
            naming: self.naming.is_some(),
            folders: self.folders.is_some(),
            nfo: self.looks.iter().any(|look| look.nfo.is_some()),
            images: self.looks.iter().any(|look| look.image.is_some()),
        }
    }

    /// Turns the numbers of a template from before version 0.6.1 around, which keeps the
    /// order it was saved with.
    pub fn upgraded(mut self) -> Self {
        if std::mem::replace(&mut self.highest_first, true) {
            return self;
        }
        let mut levels: HashMap<String, Vec<(usize, String, i32)>> = HashMap::new();
        for (at, look) in self.looks.iter().enumerate() {
            if let Some((name, around)) = look.path.split_last()
                && let Some(group) = look.nfo.as_ref().and_then(|nfo| nfo.number(Field::SortGroup))
            {
                levels.entry(key(around)).or_default().push((at, name.clone(), group));
            }
        }
        for (around, folders) in levels {
            let outer = self
                .looks
                .iter()
                .position(|look| look.image.is_some() && key(&look.path) == around);
            let cover = outer.map(|at| self.looks[at].cover.group);
            let named: Vec<_> =
                folders.iter().map(|(_, name, group)| (name.as_str(), *group)).collect();
            let (groups, moved) = turned_around(&named, cover);
            for ((at, ..), group) in folders.iter().zip(groups) {
                if let Some(nfo) = &mut self.looks[*at].nfo {
                    nfo.set(Field::SortGroup, &group.to_string());
                }
            }
            if let Some(at) = outer {
                self.looks[at].cover.group = moved;
            }
        }
        self
    }

    /// The looks and the folders of a kit that they are for. A folder that is
    /// somewhere else counts too, as long as only one has that name.
    pub fn matches<'a>(&'a self, kit: &Structure) -> Vec<(Option<i64>, &'a FolderLook)> {
        let mut paths = HashMap::new();
        let mut names: HashMap<String, Vec<i64>> = HashMap::new();
        for (_, folder) in kit.walk() {
            paths.insert(key(&kit.path(folder.id)), folder.id);
            names.entry(folder.name.to_lowercase()).or_default().push(folder.id);
        }
        let mut taken = HashSet::new();
        let mut found = vec![None; self.looks.len()];
        for (look, found) in self.looks.iter().zip(&mut found) {
            let id = match look.path.is_empty() {
                true => Some(None),
                false => paths.get(&key(&look.path)).map(|&id| Some(id)),
            };
            *found = id.filter(|id| taken.insert(*id));
        }
        // Exact places first, so that a guess never takes one of them.
        for (look, found) in self.looks.iter().zip(&mut found) {
            if found.is_none()
                && let Some(name) = look.path.last()
                && let Some([id]) = names.get(&name.to_lowercase()).map(Vec::as_slice)
                && taken.insert(Some(*id))
            {
                *found = Some(Some(*id));
            }
        }
        found.into_iter().zip(&self.looks).filter_map(|(id, look)| Some((id?, look))).collect()
    }
}

fn key<T: AsRef<str>>(path: &[T]) -> String {
    path.iter().map(|name| name.as_ref().to_lowercase()).collect::<Vec<_>>().join("/")
}

impl TemplateStore<KitTemplate> {
    pub fn images_dir(&self) -> PathBuf {
        self.folder().join(IMAGES_DIR)
    }

    /// The file of an image, if the template names one that can be there.
    pub fn image_file(&self, name: &str) -> Option<PathBuf> {
        let plain = Path::new(name).file_name().is_some_and(|file| file == name);
        plain.then(|| self.images_dir().join(name))
    }

    /// Saves parts of a project under a name that is not in use.
    pub fn save(
        &self,
        name: &str,
        library: &Library,
        parts: Parts,
    ) -> Result<String, TemplateError> {
        // Before any image is copied for nothing.
        self.check_name(name)?;
        let mut template = KitTemplate { highest_first: true, ..KitTemplate::default() };
        if parts.naming {
            template.naming = library.naming().map(|naming| NamingPart {
                name: naming.template_name.clone(),
                template: naming.template.clone(),
            });
        }
        if let Some(kit) = library.structure() {
            template.folders = parts.folders.then(|| kit.to_template(library.categories()));
            for folder in folder_ids(kit) {
                let path = folder.map(|id| kit.path(id)).unwrap_or_default();
                let mut look = FolderLook {
                    path: path.into_iter().map(str::to_owned).collect(),
                    ..FolderLook::default()
                };
                if parts.nfo
                    && let Some(nfo) = library.nfo(folder)
                {
                    let mut nfo = nfo.clone();
                    nfo.remove(Field::Bitmap);
                    look.nfo = Some(nfo).filter(|nfo| !nfo.is_blank());
                }
                if parts.images
                    && let Some(image) = library.image_of(folder)
                {
                    let source = library.image_path(image);
                    look.image = Some(self.keep_image(&source, &image.info.name)?);
                    look.cover = library.cover_row(folder);
                    look.fit = library.image_fit(folder);
                    if let Some(cut) = library.image_cut(folder)
                        && cut.size != cut.crop.size()
                    {
                        // Another project can have another height for its images.
                        look.fit.size = Some(cut.size);
                    }
                }
                if look.nfo.is_some() || look.image.is_some() {
                    template.looks.push(look);
                }
            }
        }
        self.create(name, &template)
    }

    /// Copies an image beside the templates, unless it is there already.
    fn keep_image(&self, source: &Path, name: &str) -> io::Result<String> {
        let folder = self.images_dir();
        fs::create_dir_all(&folder)?;
        let size = fs::metadata(source)?.len();
        for entry in fs::read_dir(&folder)?.flatten() {
            if same(&entry.path(), source, size)
                && let Ok(name) = entry.file_name().into_string()
            {
                return Ok(name);
            }
        }
        let (mut file, stored) = filesystem::create_unique(&folder, name)?;
        let copied = fs::File::open(source)
            .and_then(|mut source| io::copy(&mut source, &mut file))
            .and_then(|_| file.sync_all());
        if let Err(error) = copied {
            drop(file);
            // Best effort: the first error is the one worth reporting.
            let _ = fs::remove_file(folder.join(&stored));
            return Err(error);
        }
        Ok(stored)
    }

    /// Deletes a template, and the images that no other one uses.
    pub fn delete_with_images(&self, name: &str) -> Result<(), TemplateError> {
        self.delete(name)?;
        let used: Result<HashSet<String>, TemplateError> = self.list().and_then(|names| {
            let mut used = HashSet::new();
            for name in names {
                let looks = self.load(&name)?.looks;
                used.extend(looks.into_iter().filter_map(|look| look.image?.to_lowercase().into()));
            }
            Ok(used)
        });
        // One that can't be read may need any of them.
        let Ok(used) = used else { return Ok(()) };
        for entry in fs::read_dir(self.images_dir()).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if has_image_extension(&path)
                && !used.contains(&name)
                && let Err(error) = fs::remove_file(&path)
            {
                tracing::warn!(%error, path = %path.display(), "unused image was not deleted");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::models::NewImage;

    fn image(library: &mut Library, name: &str, contents: &str) -> i64 {
        let folder = library.folder().join("images");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join(name), contents).unwrap();
        let (name, file) = (name.to_owned(), name.to_owned());
        let size = contents.len() as u64;
        library.add_image(NewImage { name, file, width: 1, height: 1, size, added_at: 0 }).unwrap()
    }

    #[test]
    fn a_kit_is_saved_with_its_images() {
        let dir = tempfile::tempdir().unwrap();
        let store = TemplateStore::kits(&dir.path().join("templates"));
        let names = ["Kicks".to_owned()];
        let mut library = Library::create(dir.path(), "A", &names).unwrap();
        assert!(!Parts::of_project(&library).any());
        let mut kit = Structure::new("KIT".to_owned());
        let hats = kit.add(None, "Hats").unwrap();
        let open = kit.add(Some(hats), "Open").unwrap();
        library.set_structure(kit).unwrap();
        let (red, blue) =
            (image(&mut library, "red.png", "r"), image(&mut library, "blue.png", "b"));
        for (folder, image) in [(None, red), (Some(hats), red), (Some(open), blue)] {
            library.set_image(folder, Some(image)).unwrap();
        }
        library.set_nfo(Some(open), "Tip=x\nBitmap=images/open.png".into());
        let parts = Parts::of_project(&library);
        assert_eq!(parts, Parts { naming: false, folders: true, nfo: true, images: true });

        store.save("One", &library, parts).unwrap();
        let one = store.load("One").unwrap();
        assert_eq!(one.parts(), parts);
        let looks: Vec<_> = one
            .looks
            .iter()
            .map(|look| {
                let nfo = look.nfo.as_ref().map(Nfo::text);
                (look.path.join("/"), nfo, look.image.as_deref())
            })
            .collect();
        assert_eq!(
            looks,
            [
                (String::new(), None, Some("red.png")),
                ("Hats".into(), None, Some("red.png")),
                ("Hats/Open".into(), Some("Tip=x\n"), Some("blue.png")),
            ]
        );
        assert_eq!(fs::read(store.image_file("blue.png").unwrap()).unwrap(), b"b");
        assert_eq!(store.image_file("../blue.png"), None);

        // The same images are shared, and go with the last template.
        library.set_image(Some(open), None).unwrap();
        store.save("Two", &library, Parts { folders: false, nfo: false, ..parts }).unwrap();
        assert!(matches!(store.save("two", &library, parts), Err(TemplateError::Exists(_))));
        let files = || fs::read_dir(store.images_dir()).unwrap().count();
        assert_eq!(files(), 2);
        store.delete_with_images("One").unwrap();
        assert_eq!(files(), 1);
        store.delete_with_images("Two").unwrap();
        assert_eq!(files(), 0);
    }

    #[test]
    fn old_templates_keep_their_order() {
        let text = "[[looks]]\npath = []\nimage = \"a.png\"\n\
                    [[looks]]\npath = [\"A\"]\nnfo = \"SortGroup=3\"\n\
                    [[looks]]\npath = [\"B\"]\nnfo = \"SortGroup=2\"\n";
        let new = toml::from_str::<KitTemplate>(text).unwrap().upgraded();
        let groups: Vec<_> = new
            .looks
            .iter()
            .filter_map(|look| look.nfo.as_ref()?.number(Field::SortGroup))
            .collect();
        assert_eq!((groups, new.looks[0].cover.group), (vec![1, 2], None));
        assert_eq!(new.clone().upgraded(), new);
    }

    #[test]
    fn looks_find_their_folders() {
        let look = |path: &str| FolderLook {
            path: path.split('/').filter(|name| !name.is_empty()).map(str::to_owned).collect(),
            ..FolderLook::default()
        };
        let looks = ["", "HATS/Open", "Drums/Kicks", "Drums/Open", "Drums/Twice", "Gone"];
        let template = KitTemplate { looks: looks.map(look).to_vec(), ..KitTemplate::default() };
        let mut kit = Structure::new("KIT".to_owned());
        let hats = kit.add(None, "Hats").unwrap();
        let open = kit.add(Some(hats), "Open").unwrap();
        let kicks = kit.add(None, "Kicks").unwrap();
        kit.add(None, "Twice").unwrap();
        kit.add(Some(hats), "Twice").unwrap();
        let found: Vec<_> = template
            .matches(&kit)
            .into_iter()
            .map(|(id, look)| (id, look.path.join("/")))
            .collect();
        assert_eq!(
            found,
            [
                (None, String::new()),
                (Some(open), "HATS/Open".into()),
                (Some(kicks), "Drums/Kicks".into()),
            ]
        );
    }
}
