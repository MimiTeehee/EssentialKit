//! Opens kits that were not made in RUMBLE, and checks that nothing in them
//! changes.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

use essentialkit::{
    config::Settings,
    core::{
        kit_edit::{self, KitError, Opened},
        library::Library,
        nfo_engine::{Color, Field},
    },
};

struct Place {
    dir: tempfile::TempDir,
}

impl Place {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap() }
    }

    fn kit(&self) -> PathBuf {
        self.dir.path().join("packs/Old Kit")
    }

    fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let path = self.kit().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    /// A sample that ends with its own path, so that it can be told apart.
    fn sample(&self, path: &str) {
        let tone = fs::read("tests/fixtures/tone.wav").unwrap();
        self.write(path, [&tone, path.as_bytes()].concat());
    }

    fn picture(&self, path: &str, shade: u8, side: u32) {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(side, side, image::Rgb([shade, 0, 0]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        self.write(path, bytes.into_inner());
    }

    fn open(&self) -> Result<Opened, KitError> {
        let names = Settings::default().default_categories;
        let projects = self.dir.path().join("projects");
        kit_edit::open(&self.kit(), &projects, &names, &AtomicBool::new(false), |_, _, _| {})
    }

    fn files(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        let mut waiting = vec![self.dir.path().join("packs")];
        while let Some(next) = waiting.pop() {
            for entry in fs::read_dir(next).unwrap().flatten() {
                match entry.path() {
                    path if path.is_dir() => waiting.push(path),
                    path => drop(found.insert(path.clone(), fs::read(path).unwrap())),
                }
            }
        }
        found
    }
}

/// The folders of the kit with their samples.
fn tree(library: &Library) -> Vec<(String, Vec<String>)> {
    let structure = library.structure().unwrap();
    let inside = |folder: Option<i64>| {
        let samples = library.samples().iter().filter(|s| structure.folder_of(s) == folder);
        let mut names: Vec<_> = samples.map(|s| s.info.name.clone()).collect();
        names.sort();
        names
    };
    let folders = structure.walk().into_iter();
    std::iter::once((String::new(), inside(None)))
        .chain(folders.map(|(_, f)| (structure.path(f.id).join("/"), inside(Some(f.id)))))
        .collect()
}

fn folder(library: &Library, name: &str) -> Option<i64> {
    let folders = library.structure().unwrap().folders();
    Some(folders.iter().find(|folder| folder.name == name).unwrap().id)
}

fn owned(tree: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    tree.iter()
        .map(|(path, names)| (path.to_string(), names.iter().map(|n| n.to_string()).collect()))
        .collect()
}

#[test]
fn a_kit_from_elsewhere_is_read_whole() {
    let place = Place::new();
    for path in ["Snares/Snare.wav", "Kicks/Hard/Kick.wav", "Kicks/Kick.wav", "Loose.wav"] {
        place.sample(path);
    }
    place.write("Snares/broken.wav", "no audio");
    place.write("MIDI/roll.mid", "midi");
    place.write("readme.txt", "thanks");
    place.write(
        "Kicks.nfo",
        "Color=$0000FF\r\nMystery=7\r\nBitmap=art\\kicks.png\r\nSortGroup=2\r\n",
    );
    place.write("Snares.nfo", "SortGroup=3\r\nBitmap=art/gone.png\r\n");
    place.picture("art/kicks.png", 9, 400);
    place.write("art.nfo", "Visible=False\r\n");
    let before = place.files();

    let Opened { library, again, notes } = place.open().unwrap();
    assert!(!again);
    assert_eq!(place.files(), before);
    let expected = owned(&[
        ("", &["Loose.wav"]),
        ("Snares", &["Snare.wav"]),
        ("Kicks", &["Kick.wav"]),
        ("Kicks/Hard", &["Kick.wav"]),
        ("MIDI", &[]),
    ]);
    assert_eq!(tree(&library), expected);
    assert_eq!(library.structure().unwrap().kit_name, "Old Kit");
    let kicks = folder(&library, "Kicks");
    let nfo = library.nfo(kicks).unwrap();
    assert_eq!(nfo.color(), Some(Color { red: 255, green: 0, blue: 0 }));
    assert_eq!(nfo.text(), "Color=$0000FF\nMystery=7\nSortGroup=2\n");
    let image = library.image_of(kicks).unwrap();
    assert_eq!(image.info.dimensions(), [400, 400]);
    assert!(!library.image_cut(kicks).unwrap().changes([400, 400]), "it stays as large as it is");
    // A picture that isn't there is left for the user to see.
    let snares = library.nfo(folder(&library, "Snares")).unwrap();
    assert_eq!(snares.get(Field::Bitmap), Some("art/gone.png"));
    assert!(!library.export_options().images_inside);
    assert_eq!(kit_edit::pending(&library), 0);
    assert_eq!(notes.len(), 1, "{notes:?}");

    // The samples are copies.
    for sample in library.samples() {
        assert!(library.path_of(sample).starts_with(library.folder()));
    }
}

#[test]
fn small_folders_with_pictures_are_not_folders_to_edit() {
    let place = Place::new();
    place.sample("Kicks/a.wav");
    place.sample("Hats/b.wav");
    place.picture("images/kicks.png", 1, 20);
    place.picture("images/hats.png", 2, 20);
    place.write("images.nfo", "Visible=False\r\n");
    place.write("Kicks.nfo", "Color=$0000FF\r\n");
    fs::create_dir(place.kit().join("Kicks/\u{A0}")).unwrap();
    let cover = "Color=$0000FF\r\nSortGroup=1\r\nBitmap=../images/kicks.png\r\n";
    place.write("Kicks/\u{A0}.nfo", cover);
    fs::create_dir(place.kit().join("Hats/Cover")).unwrap();
    let cover = "Color=$00FF00\r\nSortGroup=3\r\nBitmap=../images/hats.png\r\n";
    place.write("Hats/Cover.nfo", cover);
    place.sample("Hats/Open/c.wav");
    place.write("Hats/Open.nfo", "SortGroup=5\r\n");

    let library = place.open().unwrap().library;
    assert_eq!(
        tree(&library),
        owned(
            &[("", &[]), ("Hats", &["b.wav"]), ("Hats/Open", &["c.wav"]), ("Kicks", &["a.wav"]),]
        )
    );
    let (kicks, hats) = (folder(&library, "Kicks"), folder(&library, "Hats"));
    assert!(library.cover_row(kicks).is_default());
    let row = library.cover_row(hats);
    assert_eq!((row.color, row.named), (Some(Color { red: 0, green: 255, blue: 0 }), true));
    assert_eq!(row.group, Some(3), "it is below another folder");
    assert!(library.image_of(kicks).is_some() && library.image_of(hats).is_some());
    assert!(library.export_options().images_inside);
}

#[test]
fn settings_can_be_inside_and_beside_the_kit() {
    let place = Place::new();
    place.sample("Kicks/a.wav");
    place.sample("Kicks/Kicks/b.wav");
    place.write("Kicks/Kicks.nfo", "Color=$0000FF\r\n");
    place.write("../Old Kit.nfo", "Color=$00FF00\r\nBitmap=Old Kit/cover.png\r\n");
    place.picture("cover.png", 1, 20);
    let library = place.open().unwrap().library;
    assert_eq!(library.nfo(None).unwrap().text(), "Color=$00FF00\n");
    assert!(library.image_of(None).is_some());
    // The file between the two belongs to the inner folder.
    let structure = library.structure().unwrap();
    let outer = structure.children(None).next().unwrap().id;
    let inner = structure.children(Some(outer)).next().unwrap().id;
    assert!(library.nfo(Some(outer)).is_none());
    assert!(library.nfo(Some(inner)).is_some());
}

#[test]
fn the_same_kit_opens_the_same_project() {
    let place = Place::new();
    place.sample("Kicks/a.wav");
    let first = place.open().unwrap().library;
    let folder = first.folder().to_path_buf();
    assert_eq!(first.name(), "Old Kit");
    drop(first);
    let Opened { library, again, notes } = place.open().unwrap();
    assert!(again && notes.is_empty());
    assert_eq!(library.folder(), folder);
    drop(library);

    place.sample("Kicks/b.wav");
    let Opened { library, again, notes } = place.open().unwrap();
    assert!(!again && notes.len() == 1);
    assert_eq!((library.name(), library.samples().len()), ("Old Kit (2)", 2));
}

#[test]
fn wrong_folders_are_refused_and_nothing_is_left_behind() {
    let place = Place::new();
    assert!(matches!(place.open(), Err(KitError::Refused(_))), "it is not there");
    place.write("project.rumble", "");
    assert!(matches!(place.open(), Err(KitError::Refused(_))), "it is a project");
    fs::remove_file(place.kit().join("project.rumble")).unwrap();
    place.sample("a.wav");
    let run = |folder: &Path, projects: &Path, cancel: bool| {
        kit_edit::open(folder, projects, &[], &AtomicBool::new(cancel), |_, _, _| {})
    };
    let projects = place.dir.path().join("projects");
    assert!(matches!(run(Path::new("/"), &projects, false), Err(KitError::Refused(_))));
    assert!(matches!(run(place.dir.path(), &projects, false), Err(KitError::Refused(_))));
    assert!(matches!(run(&place.kit(), &projects, true), Err(KitError::Cancelled)));
    assert_eq!(fs::read_dir(&projects).unwrap().count(), 0);
}

/// Version 0.6.0 listed the lowest number first. A project that wasn't changed keeps the
/// numbers of the kit, which FL Studio showed in the right order.
#[test]
fn an_unchanged_project_from_before_follows_the_numbers() {
    let place = Place::new();
    for (name, group) in [("Kicks", 1), ("Hats", 2)] {
        place.sample(&format!("{name}/a.wav"));
        place.write(&format!("{name}.nfo"), format!("SortGroup={group}\r\n"));
    }
    let mut library = place.open().unwrap().library;
    let names = |library: &Library| -> Vec<String> {
        library.structure().unwrap().children(None).map(|folder| folder.name.clone()).collect()
    };
    assert_eq!(names(&library), ["Hats", "Kicks"]);
    let mut old = library.structure().unwrap().clone();
    let kicks = folder(&library, "Kicks").unwrap();
    old.nudge(kicks, false);
    library.set_structure(old).unwrap();
    library.store_nfos(true).unwrap();
    let file = library.file();
    drop(library);
    let db = rusqlite::Connection::open(&file).unwrap();
    assert_eq!(db.execute("DELETE FROM setting WHERE key = 'group_order'", []).unwrap(), 1);
    drop(db);
    let library = Library::open(&file).unwrap();
    assert_eq!(names(&library), ["Hats", "Kicks"]);
    assert_eq!(library.nfo(Some(kicks)).unwrap().text(), "SortGroup=1\n");
    assert!(library.changed_looks().is_empty());
}
