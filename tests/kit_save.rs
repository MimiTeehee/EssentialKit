//! Saves edited kits back into their folders. The kits are made up, but none of
//! them was made by RUMBLE.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use essentialkit::{
    config::Settings,
    core::{
        folder_engine::{Spot, Structure},
        image_engine,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        kit_edit::{self, Change, Changes, KitError, Saved},
        library::Library,
        nfo_engine::{Color, Field, Nfo},
    },
};

mod test_kits;

/// Every file with its contents and date, and every folder.
type Tree = BTreeMap<String, Option<(Vec<u8>, std::time::SystemTime)>>;

fn tree(folder: &Path) -> Tree {
    walkdir::WalkDir::new(folder)
        .min_depth(1)
        .into_iter()
        .map(|entry| {
            let entry = entry.unwrap();
            let path = entry.path().strip_prefix(folder).unwrap().to_string_lossy();
            let file = entry.file_type().is_file().then(|| {
                let date = entry.metadata().unwrap().modified().unwrap();
                (fs::read(entry.path()).unwrap(), date)
            });
            (path.replace('\\', "/"), file)
        })
        .collect()
}

struct Place {
    dir: tempfile::TempDir,
    name: &'static str,
}

impl Place {
    fn empty() -> Self {
        Self { dir: tempfile::tempdir().unwrap(), name: "Kit" }
    }

    /// Two folders with pictures, one of them with files that RUMBLE doesn't know.
    fn new() -> Self {
        let place = Self::empty();
        for path in ["Kicks/A.wav", "Kicks/B.wav", "Kicks/Deep/C.wav", "Snares/S.wav", "Loose.wav"]
        {
            place.sample(path);
        }
        place.write("Kicks/pattern.mid", "midi");
        place.write("Kicks/Deep/notes.txt", "deep");
        place.write("readme.txt", "thanks");
        place.write("Kicks.nfo", "Color=$0000FF\r\nMystery=7\r\nBitmap=art\\kicks.png\r\n");
        place.write("Snares.nfo", "Bitmap=art/snares.png\nColor=$00FF00\n");
        place.write("art.nfo", "Visible=False\r\n");
        place.write("../Kit.nfo", "Bitmap=Kit/art/cover.png\r\n");
        place.write("../Other.nfo", "Color=$123456\r\n");
        for (path, shade) in [("art/kicks.png", 1), ("art/snares.png", 2), ("art/cover.png", 3)] {
            place.write(path, picture(shade));
        }
        fs::create_dir(place.kit().join("Empty")).unwrap();
        place
    }

    fn packs(&self) -> PathBuf {
        self.dir.path().join("packs")
    }

    fn kit(&self) -> PathBuf {
        self.packs().join(self.name)
    }

    fn write(&self, path: &str, contents: impl AsRef<[u8]>) {
        let path = match path.strip_prefix("../") {
            Some(path) => self.packs().join(path),
            None => self.kit().join(path),
        };
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn sample(&self, path: &str) {
        self.write(path, sound(path));
    }

    fn open(&self) -> Library {
        let names = Settings::default().default_categories;
        let projects = self.dir.path().join("projects");
        let never = AtomicBool::new(false);
        kit_edit::open(&self.kit(), &projects, &names, &never, |_, _, _| {}).unwrap().library
    }
}

fn sound(path: &str) -> Vec<u8> {
    let tone = fs::read("tests/fixtures/tone.wav").unwrap();
    [&tone, path.as_bytes()].concat()
}

fn picture(shade: u8) -> Vec<u8> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(40, 20, image::Rgb([shade, 0, 0]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    bytes.into_inner()
}

fn compare(library: &Library) -> Changes {
    kit_edit::compare(&kit_edit::snapshot(library).unwrap()).unwrap()
}

/// The list as text, such as `Move Kicks > Drums`.
fn lines(changes: &Changes) -> Vec<String> {
    let line = |Change { what, path, to }: &Change| match to {
        Some(to) => format!("{what:?} {path} > {to}"),
        None => format!("{what:?} {path}"),
    };
    changes.list.iter().map(line).collect()
}

fn save(library: &mut Library) -> Saved {
    let snapshot = kit_edit::snapshot(library).unwrap();
    let changes = kit_edit::compare(&snapshot).unwrap();
    assert!(!changes.blocked(), "{:?}", changes.findings);
    let never = AtomicBool::new(false);
    let saved = kit_edit::run(&snapshot, &changes, &never, |_, _, _| {}).unwrap();
    kit_edit::finish(library, &saved).unwrap();
    assert_eq!(kit_edit::pending(library), 0);
    let again = compare(library);
    assert!(again.is_empty(), "nothing is left to save: {:?}", again.list);
    saved
}

fn edit(library: &mut Library, change: impl FnOnce(&mut Structure)) {
    let mut structure = library.structure().unwrap().clone();
    change(&mut structure);
    library.set_structure(structure).unwrap();
}

fn folder(library: &Library, name: &str) -> i64 {
    let folders = library.structure().unwrap().folders();
    folders.iter().find(|folder| folder.name == name).unwrap_or_else(|| panic!("{name}")).id
}

fn sample(library: &Library, name: &str) -> i64 {
    library.samples().iter().find(|sample| sample.info.name == name).unwrap().id
}

fn text(tree: &Tree, path: &str) -> String {
    let Some(Some((bytes, _))) = tree.get(path) else { panic!("{path} in {:?}", tree.keys()) };
    String::from_utf8(bytes.clone()).unwrap()
}

/// Asserts that both have the same, but for these paths. `moved` are pairs of
/// paths with the same file.
fn assert_only(before: &Tree, after: &Tree, moved: &[(&str, &str)], other: &[&str]) {
    let mut expected = before.clone();
    let taken: Vec<_> = moved.iter().map(|(from, to)| (expected.remove(*from), to)).collect();
    for (file, to) in taken {
        expected.insert((*to).to_owned(), file.expect("it was there"));
    }
    let but = |tree: &Tree| -> Tree {
        let kept = tree.iter().filter(|(path, _)| !other.contains(&path.as_str()));
        kept.map(|(path, file)| (path.clone(), file.clone())).collect()
    };
    let (expected, after) = (but(&expected), but(after));
    let names = |tree: &Tree| tree.keys().cloned().collect::<Vec<_>>();
    assert_eq!(names(&after), names(&expected));
    for (path, file) in &expected {
        assert!(after[path] == *file, "{path} changed");
    }
}

#[test]
fn saving_without_edits_changes_nothing() {
    for (name, make) in test_kits::ALL {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().join("packs");
        let kit = make(&outer);
        let before = tree(&outer);
        let names = Settings::default().default_categories;
        let projects = dir.path().join("projects");
        let never = AtomicBool::new(false);
        let mut library =
            kit_edit::open(&kit.folder, &projects, &names, &never, |_, _, _| {}).unwrap().library;
        assert_eq!(kit_edit::pending(&library), 0, "{name}");
        let changes = compare(&library);
        assert_eq!(lines(&changes), [""; 0], "{name}");
        assert_eq!(changes.findings, [], "{name}");
        assert_eq!(save(&mut library).backup, None, "{name}");
        assert!(tree(&outer) == before, "{name}");
    }
}

#[test]
fn a_renamed_folder_takes_everything_along() {
    let place = Place::new();
    let mut library = place.open();
    let before = tree(&place.packs());
    let kicks = folder(&library, "Kicks");
    edit(&mut library, |structure| structure.rename(kicks, "Drums").unwrap());
    assert_eq!(kit_edit::pending(&library), 1);
    assert_eq!(lines(&compare(&library)), ["Move Kicks > Drums"]);
    let saved = save(&mut library);
    assert_eq!(saved.backup, None, "nothing was replaced");
    let moved: Vec<(&str, String)> = before
        .keys()
        .filter(|path| path.starts_with("Kit/Kicks"))
        .map(|path| (path.as_str(), path.replacen("Kicks", "Drums", 1)))
        .collect();
    let moved: Vec<(&str, &str)> = moved.iter().map(|(from, to)| (*from, to.as_str())).collect();
    assert_only(&before, &tree(&place.packs()), &moved, &[]);

    // In capitals only, which are the same name for Windows.
    edit(&mut library, |structure| structure.rename(kicks, "DRUMS").unwrap());
    assert_eq!(lines(&compare(&library)), ["Move Drums > DRUMS"]);
    save(&mut library);
    let after = tree(&place.packs());
    assert!(after.contains_key("Kit/DRUMS/Deep/notes.txt") && !after.contains_key("Kit/Drums"));
}

#[test]
fn a_folder_that_moves_still_shows_its_picture() {
    let place = Place::new();
    let mut library = place.open();
    let before = tree(&place.packs());
    let (kicks, snares) = (folder(&library, "Kicks"), folder(&library, "Snares"));
    edit(&mut library, |s| s.move_folder(snares, Spot::Inside(Some(kicks))).unwrap());
    assert_eq!(
        lines(&compare(&library)),
        ["Change Look of Kicks/Snares", "Move Snares > Kicks/Snares"]
    );
    let backup = tree(&save(&mut library).backup.unwrap());
    assert!(
        backup["Kit/Snares.nfo"].as_ref().unwrap().0
            == before["Kit/Snares.nfo"].as_ref().unwrap().0
    );
    let after = tree(&place.packs());
    assert_eq!(
        text(&after, "Kit/Kicks/Snares.nfo"),
        "Color=$00FF00\r\nBitmap=../art/snares.png\r\n"
    );
    assert_only(
        &before,
        &after,
        &[("Kit/Snares/S.wav", "Kit/Kicks/Snares/S.wav"), ("Kit/Snares", "Kit/Kicks/Snares")],
        &["Kit/Snares.nfo", "Kit/Kicks/Snares.nfo", "Kit/Kicks/Snares"],
    );
}

#[test]
fn samples_are_moved_added_and_removed() {
    let place = Place::new();
    let mut library = place.open();
    let before = tree(&place.packs());
    let (a, s) = (sample(&library, "A.wav"), sample(&library, "S.wav"));
    let snares = folder(&library, "Snares");
    edit(&mut library, |structure| structure.place([a], Some(snares)));
    library.remove_samples(&HashSet::from([s])).unwrap();
    assert_eq!(kit_edit::pending(&library), 2);
    assert_eq!(
        lines(&compare(&library)),
        ["Remove Snares/S.wav", "Move Kicks/A.wav > Snares/A.wav"]
    );
    let backup = tree(&save(&mut library).backup.unwrap());
    assert!(backup["Kit/Snares/S.wav"] == before["Kit/Snares/S.wav"], "with its date");
    assert_eq!(backup.values().flatten().count(), 1);
    let after = tree(&place.packs());
    assert_only(&before, &after, &[("Kit/Kicks/A.wav", "Kit/Snares/A.wav")], &["Kit/Snares/S.wav"]);

    // The project still has the sample, also if it is gone from the kit.
    fs::remove_file(place.kit().join("Snares/A.wav")).unwrap();
    assert_eq!(lines(&compare(&library)), ["Add Snares/A.wav"]);
    save(&mut library);
    assert_eq!(fs::read(place.kit().join("Snares/A.wav")).unwrap(), sound("Kicks/A.wav"));
}

/// SQLite gives the number of the newest sample out again once that is removed.
#[test]
fn a_new_sample_is_not_taken_for_the_one_removed_before_it() {
    for reopened in [false, true] {
        let place = Place::new();
        let mut library = place.open();
        let newest = library.samples().iter().max_by_key(|sample| sample.id).unwrap();
        let (id, old) = (newest.id, newest.info.name.clone());
        let place_of = |tree: &Tree, name: &str| {
            tree.keys().find(|path| path.ends_with(&format!("/{name}"))).cloned()
        };
        let removed = place_of(&tree(&place.packs()), &old).unwrap();
        library.remove_samples(&HashSet::from([id])).unwrap();
        if reopened {
            let file = library.file();
            drop(library);
            library = Library::open(&file).unwrap();
        }

        let source = place.dir.path().join("New.wav");
        fs::write(&source, sound("new")).unwrap();
        let request = ImportRequest {
            sources: vec![source],
            mode: ImportMode::Copy,
            keep_folders: false,
            project_folder: library.folder().to_path_buf(),
            known: library.source_keys(),
        };
        for event in &ImportJob::start(request, || {}).unwrap().events {
            if let ImportEvent::Samples(samples) = event {
                library.add_samples(samples, false).unwrap();
            }
        }
        let new = sample(&library, "New.wav");
        let kicks = folder(&library, "Kicks");
        edit(&mut library, |structure| structure.place([new], Some(kicks)));
        assert_eq!(
            lines(&compare(&library)),
            [format!("Remove {}", &removed["Kit/".len()..]), "Add Kicks/New.wav".to_owned()]
        );
        save(&mut library);
        let after = tree(&place.packs());
        assert_eq!(fs::read(place.kit().join("Kicks/New.wav")).unwrap(), sound("new"));
        assert_eq!(place_of(&after, &old), None);
    }
}

#[test]
fn a_deleted_folder_leaves_what_rumble_does_not_know() {
    let place = Place::new();
    let mut library = place.open();
    let before = tree(&place.packs());
    let kicks = folder(&library, "Kicks");
    let inside = HashSet::from(["A.wav", "B.wav", "C.wav"].map(|name| sample(&library, name)));
    edit(&mut library, |structure| structure.remove(kicks));
    library.remove_samples(&inside).unwrap();
    let changes = compare(&library);
    assert_eq!(
        lines(&changes),
        [
            "Remove art/kicks.png",
            "Remove Kicks/A.wav",
            "Remove Kicks/B.wav",
            "Remove Kicks/Deep/C.wav",
        ]
    );
    assert_eq!(changes.findings.len(), 1, "the folder stays: {:?}", changes.findings);
    let backup = tree(&save(&mut library).backup.unwrap());
    let gone = [
        "Kit/Kicks/A.wav",
        "Kit/Kicks/B.wav",
        "Kit/Kicks/Deep/C.wav",
        "Kit/art/kicks.png",
        "Kit/Kicks.nfo",
    ];
    for path in gone {
        assert!(backup[path] == before[path], "{path}");
    }
    let after = tree(&place.packs());
    assert_only(&before, &after, &[], &gone);
}

#[test]
fn looks_and_pictures_change_alone() {
    let place = Place::new();
    let mut library = place.open();
    let before = tree(&place.packs());
    let (kicks, snares) = (folder(&library, "Kicks"), folder(&library, "Snares"));
    let mut nfo = library.nfo(Some(kicks)).unwrap().clone();
    nfo.set_color(Color::from_hex("#112233").unwrap());
    library.set_nfo(Some(kicks), nfo);
    assert_eq!(lines(&compare(&library)), ["Change Look of Kicks"]);
    save(&mut library);
    let after = tree(&place.packs());
    assert_only(&before, &after, &[], &["Kit/Kicks.nfo"]);
    let nfo = Nfo::from_bytes(text(&after, "Kit/Kicks.nfo").as_bytes());
    assert_eq!(nfo.color(), Color::from_hex("#112233"));
    assert_eq!(nfo.get(Field::Bitmap), Some("art/kicks.png"));
    assert!(nfo.text().contains("Mystery=7"));

    // Another picture for one of them, and none for the others.
    let new = place.dir.path().join("new.png");
    fs::write(&new, picture(99)).unwrap();
    let new = image_engine::copy_whole(&new, library.folder()).unwrap();
    let new = library.add_image(new).unwrap();
    library.set_image(Some(kicks), Some(new)).unwrap();
    library.set_image(Some(snares), None).unwrap();
    library.set_image(None, None).unwrap();
    let list = lines(&compare(&library));
    for line in [
        "Remove art/kicks.png",
        "Remove art/snares.png",
        "Remove art/cover.png",
        "Add images/kicks.png",
    ] {
        assert!(list.contains(&line.to_owned()), "{line} in {list:?}");
    }
    save(&mut library);
    let after = tree(&place.packs());
    assert!(!after.contains_key("Kit/art") && !after.contains_key("Kit/art.nfo"), "nothing in it");
    assert!(after["Kit/images/kicks.png"].as_ref().unwrap().0 == picture(99));
    assert_eq!(text(&after, "Kit/images.nfo"), "Visible=False\r\n");
    assert!(!after.contains_key("Kit.nfo"));
    assert!(
        after["Other.nfo"] == before["Other.nfo"]
            && after["Kit/readme.txt"] == before["Kit/readme.txt"]
    );
    let shown = text(&after, "Kit/Kicks.nfo");
    assert!(shown.contains("Bitmap=images/kicks.png"), "{shown}");
}

#[test]
fn the_kit_itself_can_be_renamed() {
    let mut place = Place::new();
    let mut library = place.open();
    edit(&mut library, |structure| structure.rename_kit("Other").unwrap());
    let changes = compare(&library);
    assert!(changes.blocked(), "Other.nfo belongs to someone else");
    edit(&mut library, |structure| structure.rename_kit("New Kit").unwrap());
    assert_eq!(
        lines(&compare(&library)),
        ["Move Kit > New Kit", "Change Look of the kit"]
            .map(str::to_owned)
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
    );
    let before = tree(&place.kit());
    save(&mut library);
    place.name = "New Kit";
    assert!(tree(&place.kit()) == before, "everything in it is the same");
    let packs = tree(&place.packs());
    assert_eq!(text(&packs, "New Kit.nfo"), "Bitmap=New Kit/art/cover.png\r\n");
    assert!(!packs.contains_key("Kit") && !packs.contains_key("Kit.nfo"));

    // The same project is found again.
    let folder = library.folder().to_path_buf();
    drop(library);
    assert_eq!(place.open().folder(), folder);
}

#[test]
fn names_that_are_taken_block() {
    let place = Place::new();
    place.write("Kicks/taken.wav", "not a sound");
    let mut library = place.open();
    let source = place.dir.path().join("taken.wav");
    fs::write(&source, sound("mine")).unwrap();
    let kicks = folder(&library, "Kicks");
    let request = essentialkit::core::importer::ImportRequest {
        sources: vec![source],
        mode: ImportMode::Copy,
        keep_folders: false,
        project_folder: library.folder().to_path_buf(),
        known: HashSet::new(),
    };
    let job = essentialkit::core::importer::ImportJob::start(request, || {}).unwrap();
    for event in job.events.iter() {
        if let essentialkit::core::importer::ImportEvent::Samples(samples) = event {
            library.add_samples(samples, false).unwrap();
        }
    }
    let new = sample(&library, "taken.wav");
    edit(&mut library, |structure| structure.place([new], Some(kicks)));
    let before = tree(&place.packs());
    let snapshot = kit_edit::snapshot(&library).unwrap();
    let changes = kit_edit::compare(&snapshot).unwrap();
    assert!(changes.blocked());
    let never = AtomicBool::new(false);
    let result = kit_edit::run(&snapshot, &changes, &never, |_, _, _| {});
    assert!(matches!(result, Err(KitError::Refused(_))));
    assert!(tree(&place.packs()) == before);

    let snares = folder(&library, "Snares");
    edit(&mut library, |structure| structure.place([new], Some(snares)));
    assert_eq!(lines(&compare(&library)), ["Add Snares/taken.wav"]);
    save(&mut library);
    assert_eq!(fs::read(place.kit().join("Snares/taken.wav")).unwrap(), sound("mine"));
    assert_only(&before, &tree(&place.packs()), &[], &["Kit/Snares/taken.wav"]);
}

/// Edits of every type, which need all steps of a save.
fn edit_much(library: &mut Library) {
    let (kicks, snares) = (folder(library, "Kicks"), folder(library, "Snares"));
    let (a, b, s) = (sample(library, "A.wav"), sample(library, "B.wav"), sample(library, "S.wav"));
    edit(library, |structure| {
        structure.rename(kicks, "KICKS").unwrap();
        structure.place([a], Some(snares));
        structure.place([b], None);
        structure.add(Some(kicks), "New").unwrap();
        structure.rename_kit("KIT").unwrap();
    });
    library.remove_samples(&HashSet::from([s, b])).unwrap();
    library.set_image(Some(snares), None).unwrap();
}

#[test]
fn a_save_that_stops_at_any_step_can_be_put_right() {
    let count = {
        let place = Place::new();
        let mut library = place.open();
        edit_much(&mut library);
        let snapshot = kit_edit::snapshot(&library).unwrap();
        let changes = kit_edit::compare(&snapshot).unwrap();
        let mut count = 0;
        kit_edit::run(&snapshot, &changes, &AtomicBool::new(false), |_, _, _| count += 1).unwrap();
        count
    };
    assert!(count > 15);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut problems = Vec::new();
    for stop in 1..=count {
        let place = Place::new();
        let mut library = place.open();
        let before = tree(&place.packs());
        edit_much(&mut library);
        let waiting = kit_edit::pending(&library);
        let snapshot = kit_edit::snapshot(&library).unwrap();
        let changes = kit_edit::compare(&snapshot).unwrap();
        let mut calls = 0;
        let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            kit_edit::run(&snapshot, &changes, &AtomicBool::new(false), |_, _, _| {
                calls += 1;
                assert!(calls != stop);
            })
        }));
        let file = library.file();
        drop(library);
        let mut library = Library::open(&file).unwrap();
        let told = kit_edit::recover(&mut library);
        if crash.is_ok() || tree(&place.packs()) != before || kit_edit::pending(&library) != waiting
        {
            problems.push((stop, told));
            continue;
        }
        let snapshot = kit_edit::snapshot(&library).unwrap();
        let saved = kit_edit::run(&snapshot, &changes, &AtomicBool::new(false), |_, _, _| {});
        // This time it stops after the save, before the project hears of it.
        drop(library);
        let mut library = Library::open(&file).unwrap();
        let told = kit_edit::recover(&mut library);
        if saved.is_err() || kit_edit::pending(&library) != 0 || !compare(&library).is_empty() {
            problems.push((stop, told));
        }
    }
    std::panic::set_hook(hook);
    assert_eq!(problems, []);
}

#[test]
fn changes_by_others_are_noticed() {
    let place = Place::new();
    let mut library = place.open();
    let a = sample(&library, "A.wav");
    library.remove_samples(&HashSet::from([a])).unwrap();
    let snapshot = kit_edit::snapshot(&library).unwrap();
    let changes = kit_edit::compare(&snapshot).unwrap();
    assert_eq!(changes.findings, []);
    place.write("Kicks/A.wav", "someone's");
    let before = tree(&place.packs());
    let never = AtomicBool::new(false);
    let result = kit_edit::run(&snapshot, &changes, &never, |_, _, _| {});
    assert!(matches!(result, Err(KitError::Refused(_))));
    assert!(tree(&place.packs()) == before);
    let changes = kit_edit::compare(&snapshot).unwrap();
    assert_eq!(changes.findings.len(), 1, "and the user is told");
    let cancel = AtomicBool::new(false);
    let result = kit_edit::run(&snapshot, &changes, &cancel, |_, _, _| {
        cancel.store(true, Ordering::Relaxed)
    });
    assert!(matches!(result, Err(KitError::Cancelled)));
    assert!(tree(&place.packs()) == before);

    // Unlike the settings of today, these were not in the project yet.
    let saved = kit_edit::run(&snapshot, &changes, &never, |_, _, _| {}).unwrap();
    let kicks = folder(&library, "Kicks");
    library.set_nfo(Some(kicks), Nfo::from("Color=$000001"));
    kit_edit::finish(&mut library, &saved).unwrap();
    assert!(kit_edit::pending(&library) > 0, "an edit during the save is not lost");
    assert_eq!(lines(&compare(&library)), ["Change Look of Kicks"]);
}
