//! Opens kits that RUMBLE didn't make, changes them and saves them back. No sample and no
//! unknown file may get lost or change on the way.

mod test_kits;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use essentialkit::{
    config::Settings,
    core::{
        audio_file,
        counting::Counted,
        image_engine,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        kit_edit::{self, Changes, KitError, Opened, Saved, What},
        library::{Library, NameChange},
        nfo_engine::{Color, Field, Nfo},
        renamer,
    },
    database::models::AudioFormat,
};
use test_kits::{Make, Seen, TestKit, differences, snapshot};

struct Edit {
    dir: tempfile::TempDir,
    kit: TestKit,
    /// The kit and what lies beside it, before it was opened.
    before: BTreeMap<String, Seen>,
}

impl Edit {
    fn new(make: Make) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let kit = make(&dir.path().join("packs"));
        let before = snapshot(&kit.outer);
        Self { dir, kit, before }
    }

    fn projects(&self) -> PathBuf {
        self.dir.path().join("projects")
    }

    fn open(&self) -> Result<Opened, KitError> {
        let names = Settings::default().default_categories;
        let go_on = AtomicBool::new(false);
        kit_edit::open(&self.kit.folder, &self.projects(), &names, &go_on, |_, _, _| {})
    }

    /// What is different on the disk since the start.
    fn changes(&self) -> Vec<String> {
        differences(&self.before, &snapshot(&self.kit.outer))
    }
}

/// The samples of the project, as the paths they would have in the kit.
fn samples(library: &Library) -> BTreeSet<String> {
    let structure = library.structure().unwrap();
    let path = |sample| {
        let folder = structure.folder_of(sample);
        let mut path = folder.map_or_else(Vec::new, |folder| structure.path(folder));
        path.push(&sample.info.name);
        path.join("/")
    };
    library.samples().iter().map(path).collect()
}

/// The files of the kit that can be played, by their extension and contents.
fn playable(kit: &Path) -> BTreeSet<String> {
    let known = |name: &str| {
        let extension = name.rsplit_once('.').and_then(|(_, ext)| AudioFormat::from_extension(ext));
        extension.is_some() && audio_file::probe(&kit.join(name)).is_ok()
    };
    snapshot(kit)
        .into_iter()
        .filter(|(_, s)| *s != Seen::Folder)
        .map(|(n, _)| n)
        .filter(|n| known(n))
        .collect()
}

#[test]
#[ignore = "writes the test kits to a folder, to try them by hand"]
fn write_the_test_kits() {
    let target = std::env::var("RUMBLE_TEST_KITS").expect("RUMBLE_TEST_KITS names a folder");
    for (name, make) in test_kits::ALL {
        make(&Path::new(&target).join(name));
    }
}

#[test]
fn opening_changes_nothing_and_finds_every_sample() {
    let mut problems = Vec::new();
    for (name, make) in test_kits::ALL {
        let edit = Edit::new(make);
        match edit.open() {
            Ok(Opened { library, again, notes }) => {
                let (found, there) = (samples(&library), playable(&edit.kit.folder));
                if found != there || again {
                    let missing: Vec<_> = there.difference(&found).collect();
                    let extra: Vec<_> = found.difference(&there).collect();
                    problems.push(format!("{name}: missing {missing:?}, extra {extra:?}"));
                }
                if kit_edit::pending(&library) != 0 {
                    problems.push(format!("{name}: has changes right after opening"));
                }
                println!("{name}: {notes:#?}");
            }
            Err(error) => problems.push(format!("{name}: {error}")),
        }
        problems.extend(edit.changes().into_iter().map(|line| format!("{name}: {line}")));
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn a_kit_opens_again_as_it_was() {
    for (name, make) in test_kits::ALL {
        let edit = Edit::new(make);
        // Kits that don't open are for the test above.
        let Ok(first) = edit.open() else { continue };
        let found = samples(&first.library);
        drop(first);
        let second = edit.open().unwrap();
        assert!(second.again, "{name} was read twice");
        assert_eq!(samples(&second.library), found, "{name}");
        assert_eq!(edit.changes(), [""; 0], "{name}");
    }
}

#[test]
fn every_nfo_file_is_read_or_left_for_the_user_to_see() {
    let edit = Edit::new(test_kits::odd_nfo);
    let library = edit.open().unwrap().library;
    let structure = library.structure().unwrap();
    let text = |name: &str| {
        let folder = structure.folders().iter().find(|folder| folder.name == name).unwrap();
        library.nfo(Some(folder.id)).map(|nfo| nfo.text().to_owned()).unwrap_or_default()
    };
    assert_eq!(text("Ansi"), "Tip=Schöne Kicks – hart\nColor=$0000FF\n");
    assert_eq!(text("Utf8 mark"), "Color=$00FF00\nTip=café\n");
    assert_eq!(text("Utf16"), "Color=$FF0000\nTip=café\n");
    assert_eq!(text("Twice"), "Color=$0000FF\nColor=$00FF00\nTip=a\nTIP=b\n");
    assert!(text("Unknown lines").contains("; made with SomeTool 1.2\n[Folder]\n"));
    assert!(text("Unknown lines").contains("X-Custom = keep me "));
    for (folder, line) in [
        ("Missing picture", "Bitmap=art/gone.png"),
        ("Picture outside", "Bitmap=../shared art.png"),
        ("Picture on a disk", "Bitmap=C:\\Users\\someone\\Desktop\\cover.png"),
        ("Fake picture", "Bitmap=art/fake.png"),
        ("Folder as picture", "Bitmap=art"),
    ] {
        assert!(text(folder).contains(line), "{folder}: {}", text(folder));
    }
    let image = |name: &str| {
        let folder = structure.folders().iter().find(|folder| folder.name == name).unwrap();
        library.image_of(Some(folder.id)).map(|image| image.id)
    };
    assert!(image("Backslashes").is_some());
    assert_eq!(image("Backslashes"), image("Shares a picture"));
}

const PINK: Color = Color { red: 250, green: 80, blue: 160 };

fn folder(library: &Library, path: &str) -> i64 {
    let structure = library.structure().unwrap();
    let found = structure.folders().iter().find(|f| structure.path(f.id).join("/") == path);
    found.unwrap_or_else(|| panic!("no folder {path}")).id
}

fn sample(library: &Library, path: &str) -> i64 {
    let structure = library.structure().unwrap();
    let (around, name) = path.rsplit_once('/').unwrap_or(("", path));
    let around = (!around.is_empty()).then(|| folder(library, around));
    let mut samples = library.samples().iter();
    let found = samples.find(|s| s.info.name == name && structure.folder_of(s) == around);
    found.unwrap_or_else(|| panic!("no sample {path}")).id
}

/// Changes names in the project, as the Bulk Renamer does.
fn rename_samples(library: &mut Library, names: &[(i64, String)]) {
    let changes = names
        .iter()
        .map(|(sample, name)| NameChange { sample: *sample, name: name.clone(), path: None })
        .collect();
    let work = library.begin_rename(changes, None).unwrap();
    let outcomes = renamer::run(&work, |_| ());
    assert!(library.finish_rename(work.batch, outcomes).unwrap().failed.is_empty());
}

fn rename_sample(library: &mut Library, path: &str, name: &str) {
    let id = sample(library, path);
    rename_samples(library, &[(id, name.to_owned())]);
}

fn rename_folder(library: &mut Library, path: &str, name: &str) {
    let id = folder(library, path);
    let mut structure = library.structure().unwrap().clone();
    structure.rename(id, name).unwrap();
    library.set_structure(structure).unwrap();
}

fn move_sample(library: &mut Library, path: &str, to: Option<&str>) {
    let id = sample(library, path);
    let to = to.map(|to| folder(library, to));
    let mut structure = library.structure().unwrap().clone();
    structure.place([id], to);
    library.set_structure(structure).unwrap();
}

/// Takes a folder out with its samples.
fn delete_folder(library: &mut Library, path: &str) {
    let id = folder(library, path);
    let mut structure = library.structure().unwrap().clone();
    let within = |s: &_| structure.folder_of(s).is_some_and(|f| structure.is_within(f, id));
    let samples: HashSet<i64> =
        library.samples().iter().filter(|s| within(s)).map(|s| s.id).collect();
    structure.remove(id);
    library.set_structure(structure).unwrap();
    library.remove_samples(&samples).unwrap();
}

fn paint(library: &mut Library, folder: Option<i64>, color: Color) {
    let mut nfo = library.nfo(folder).cloned().unwrap_or_default();
    nfo.set_color(color);
    library.set_nfo(folder, nfo);
    library.store_nfos(true).unwrap();
}

/// A new picture in the project, from a file.
fn picture(library: &mut Library, near: &Path, shade: u8) -> i64 {
    let file = near.join(format!("new {shade}.png"));
    image::RgbImage::from_pixel(30, 20, image::Rgb([shade, 200, 7])).save(&file).unwrap();
    let image = image_engine::copy_whole(&file, library.folder()).unwrap();
    library.add_image(image).unwrap()
}

/// Adds a sample from outside of the kit.
fn add_sample(library: &mut Library, near: &Path, name: &str, to: Option<&str>) {
    let source = near.join("new samples").join(name);
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, test_kits::wav(&format!("new {name}"))).unwrap();
    let request = ImportRequest {
        sources: vec![source],
        mode: ImportMode::Copy,
        keep_folders: false,
        project_folder: library.folder().to_path_buf(),
        known: library.source_keys(),
    };
    let known: HashSet<i64> = library.samples().iter().map(|s| s.id).collect();
    for event in &ImportJob::start(request, || {}).unwrap().events {
        if let ImportEvent::Samples(samples) = event {
            library.add_samples(samples, false).unwrap();
        }
    }
    let new: Vec<i64> =
        library.samples().iter().map(|s| s.id).filter(|id| !known.contains(id)).collect();
    assert_eq!(new.len(), 1);
    let to = to.map(|to| folder(library, to));
    let mut structure = library.structure().unwrap().clone();
    structure.place(new, to);
    library.set_structure(structure).unwrap();
}

fn compare(library: &Library) -> Changes {
    let changes = kit_edit::compare(&kit_edit::snapshot(library).unwrap()).unwrap();
    assert!(!changes.blocked(), "{:#?}", changes.findings);
    changes
}

/// Agrees to all changes and saves them.
fn save(library: &mut Library) -> Result<Saved, KitError> {
    save_with(library, &AtomicBool::new(false), |_| ())
}

fn save_with(
    library: &mut Library,
    cancel: &AtomicBool,
    mut step: impl FnMut(usize),
) -> Result<Saved, KitError> {
    let snapshot = kit_edit::snapshot(library)?;
    let changes = kit_edit::compare(&snapshot)?;
    assert!(!changes.blocked(), "{:#?}", changes.findings);
    let mut steps = 0;
    let saved = kit_edit::run(&snapshot, &changes, cancel, |_, _, _| {
        steps += 1;
        step(steps);
    })?;
    kit_edit::finish(library, &saved)?;
    Ok(saved)
}

fn contents(files: &BTreeMap<String, Seen>) -> HashMap<&[u8], Vec<&str>> {
    let mut found: HashMap<&[u8], Vec<&str>> = HashMap::new();
    for (name, seen) in files {
        if let Seen::File { contents, .. } = seen {
            found.entry(contents).or_default().push(name);
        }
    }
    found
}

/// The contents of every file from before are still in the kit or in the backup, as
/// often as they were there.
fn assert_nothing_lost(
    what: &str,
    before: &BTreeMap<String, Seen>,
    after: &BTreeMap<String, Seen>,
    backup: Option<&Path>,
) {
    let kept = backup.map(snapshot).unwrap_or_default();
    let (after, kept) = (contents(after), contents(&kept));
    for (contents, names) in contents(before) {
        let count = |files: &HashMap<&[u8], Vec<&str>>| files.get(contents).map_or(0, Vec::len);
        let left = count(&after) + count(&kept);
        assert!(left >= names.len(), "{what}: {left} left of {names:?}");
    }
}

/// Nothing that a save needs in between is still there.
fn assert_tidy(what: &str, before: &BTreeMap<String, Seen>, after: &BTreeMap<String, Seen>) {
    let new = after.keys().filter(|name| !before.contains_key(*name));
    let left: Vec<_> = new.filter(|name| name.contains("~rumble-save")).collect();
    assert!(left.is_empty(), "{what}: {left:?}");
}

type Change = (&'static str, fn(&mut Library, &Path));

/// Opens a kit, changes it and saves it. Then checks what holds for every save, and
/// returns what is different on the disk.
fn edit_and_save(make: Make, (what, change): Change) -> (Edit, Vec<String>, Saved) {
    let edit = Edit::new(make);
    let mut library = edit.open().unwrap().library;
    change(&mut library, edit.dir.path());
    let Changes { list, findings, .. } = compare(&library);
    assert_eq!(edit.changes(), [""; 0], "{what}: comparing changed the kit");
    let saved = save(&mut library).unwrap_or_else(|error| panic!("{what}: {error}"));
    let after = snapshot(&edit.kit.outer);
    let changes = edit.changes();
    assert_nothing_lost(what, &edit.before, &after, saved.backup.as_deref());
    assert_tidy(what, &edit.before, &after);
    assert_eq!(list.is_empty(), changes.is_empty(), "{what}: {list:#?} but {changes:#?}");
    // A file that is neither moved nor there any more is in the list, by itself or with
    // its folder. Settings are in it by the name of their folder.
    let kit = edit.kit.folder.file_name().unwrap();
    let (old, new) = (contents(&edit.before), contents(&after));
    for name in old.iter().filter(|(c, _)| !new.contains_key(*c)).flat_map(|(_, names)| names) {
        let path = Path::new(name);
        let path = path.strip_prefix(kit).unwrap_or(path);
        let listed = list.iter().any(|line| {
            let [path, line_path] =
                [path, Path::new(&line.path)].map(|p| p.to_str().unwrap().to_lowercase());
            matches!(line.what, What::Remove | What::Change)
                && Path::new(&path).starts_with(line_path)
        });
        let look = name.to_lowercase().ends_with(".nfo") && !list.is_empty();
        assert!(listed || look, "{what}: the list doesn't say that {name} goes: {list:#?}");
    }
    // The project and the kit agree now, and stay that way.
    assert!(compare(&library).is_empty(), "{what}: {:#?}", compare(&library).list);
    assert_eq!(kit_edit::pending(&library), 0, "{what}");
    assert_samples(what, &library, &saved.folder);
    let file = library.file();
    drop(library);
    let library = Library::open(&file).unwrap();
    assert!(compare(&library).is_empty(), "{what}: changes after opening the project again");
    // Someone else who opens the kit sees the same.
    let elsewhere = edit.dir.path().join("elsewhere");
    let names = Settings::default().default_categories;
    let go_on = AtomicBool::new(false);
    let fresh = kit_edit::open(&saved.folder, &elsewhere, &names, &go_on, |_, _, _| {});
    let fresh = fresh.unwrap().library;
    let (mut fresh, own) = (looks(&fresh), looks(&library));
    // A deleted folder with unknown files stays, and the user was told before.
    fresh.retain(|folder, _| {
        own.contains_key(folder)
            || !findings.iter().any(|finding| {
                let about = &finding.about;
                !about.is_empty()
                    && (Path::new(folder).starts_with(about)
                        || Path::new(about).starts_with(folder))
            })
    });
    assert_eq!(fresh, own, "{what}");
    (edit, changes, saved)
}

/// Every sample of the project that is in a folder, or was never in one, is in the kit
/// under its name, or a numbered one if that was taken. Nothing else is.
fn assert_samples(what: &str, library: &Library, kit: &Path) {
    let structure = library.structure().unwrap();
    let edited = library.edited().unwrap();
    let mut there: BTreeMap<String, Vec<u8>> = playable(kit)
        .into_iter()
        .map(|path| (path.clone(), fs::read(kit.join(path)).unwrap()))
        .collect();
    for sample in library.samples() {
        let folder = structure.folder_of(sample);
        if folder.is_none() && !edited.is_loose(sample.id) {
            continue;
        }
        let mut path = folder.map_or_else(Vec::new, |folder| structure.path(folder)).join("/");
        path += if path.is_empty() { "" } else { "/" };
        path += &sample.info.name;
        let own = fs::read(library.path_of(sample)).unwrap();
        let (stem, extension) = path.rsplit_once('.').unwrap();
        // "Kick 1" for the second time goes on after the highest number.
        let counted = Counted::read(stem);
        let next =
            (2..200).filter_map(|n| Some(format!("{}.{extension}", counted.as_ref()?.with(n))));
        let names = (2..20).map(|n| format!("{stem} ({n}).{extension}")).chain(next);
        let found = std::iter::once(path.clone()).chain(names).find(|p| there.get(p) == Some(&own));
        let found = found.unwrap_or_else(|| panic!("{what}: {path} is not in the kit"));
        there.remove(&found);
    }
    assert!(there.is_empty(), "{what}: more in the kit: {:?}", there.keys());
}

/// The folders with their settings and the size of their picture.
fn looks(library: &Library) -> BTreeMap<String, (BTreeSet<String>, Option<[u32; 2]>)> {
    let structure = library.structure().unwrap();
    let of = |folder: Option<i64>| {
        let nfo = library.nfo(folder).map(|nfo| nfo.text().to_owned()).unwrap_or_default();
        // A picture of the project goes over a `Bitmap` that led nowhere.
        let hidden = |line: &str| library.image_of(folder).is_some() && line.starts_with("Bitmap=");
        let lines = nfo.lines().filter(|line| !line.trim().is_empty() && !hidden(line));
        let lines = lines.map(str::to_owned);
        (lines.collect(), library.image_cut(folder).map(|cut| cut.size))
    };
    let folders =
        structure.folders().iter().map(|f| (structure.path(f.id).join("/"), of(Some(f.id))));
    folders.chain([(String::new(), of(None))]).collect()
}

const KIT: &str = "@someproducer - NIGHT SHIFT (Drum Kit)";

/// The changes on the disk, without the name of the kit's folder.
fn short(changes: Vec<String>, kit: &str) -> Vec<String> {
    changes.into_iter().map(|line| line.replacen(&format!(" {kit}/"), " ", 1)).collect()
}

#[test]
fn saving_without_changes_writes_nothing() {
    for (name, make) in test_kits::ALL {
        let edit = Edit::new(make);
        let mut library = edit.open().unwrap().library;
        let changes = compare(&library);
        assert!(changes.is_empty(), "{name}: {:#?}", changes.list);
        let saved = save(&mut library).unwrap();
        assert_eq!(saved.backup, None, "{name}");
        assert_eq!(edit.changes(), [""; 0], "{name}");
        // Pages store settings again when they are shown.
        for id in library.structure().unwrap().folders().iter().map(|f| f.id).collect::<Vec<_>>() {
            if let Some(nfo) = library.nfo(Some(id)).cloned() {
                library.set_nfo(Some(id), nfo);
            }
        }
        library.store_nfos(true).unwrap();
        assert!(compare(&library).is_empty(), "{name}");
    }
}

#[test]
fn one_change_touches_only_its_own_files() {
    let cases: [(Change, &[&str]); 14] = [
        (
            ("a color", |library, _| {
                let id = folder(library, "02 - Kicks");
                paint(library, Some(id), PINK);
            }),
            &["~ 02 - Kicks.nfo"],
        ),
        (
            ("a color for a folder without settings", |library, _| {
                let id = folder(library, "05 - Loops");
                paint(library, Some(id), PINK);
            }),
            &["+ 05 - Loops.nfo"],
        ),
        (
            ("the color of the kit", |library, _| paint(library, None, PINK)),
            &["~ @someproducer - NIGHT SHIFT (Drum Kit).nfo"],
        ),
        (
            ("a sample's name", |library, _| {
                rename_sample(library, "02 - Kicks/Kick - Neon @someproducer.wav", "Neon.wav");
            }),
            &["- 02 - Kicks/Kick - Neon @someproducer.wav", "+ 02 - Kicks/Neon.wav"],
        ),
        (
            ("a sample's folder", |library, _| {
                move_sample(library, "04 - Hats/Hat - Ghost @someproducer.wav", Some("05 - Loops"));
            }),
            &[
                "- 04 - Hats/Hat - Ghost @someproducer.wav",
                "+ 05 - Loops/Hat - Ghost @someproducer.wav",
            ],
        ),
        (
            ("a sample in no folder, so left out of the kit", |library, _| {
                move_sample(library, "05 - Loops/Perc 128bpm.flac", None);
            }),
            &["- 05 - Loops/Perc 128bpm.flac"],
        ),
        (
            ("a sample less", |library, _| {
                let id = sample(library, "01 - 808s/808 - Ghost @someproducer.wav");
                library.remove_samples(&HashSet::from([id])).unwrap();
            }),
            &["- 01 - 808s/808 - Ghost @someproducer.wav"],
        ),
        (
            ("a new sample", |library, dir| add_sample(library, dir, "New.wav", Some("04 - Hats"))),
            &["+ 04 - Hats/New.wav"],
        ),
        (
            ("a new folder", |library, _| {
                let mut structure = library.structure().unwrap().clone();
                structure.add(None, "08 - Vox").unwrap();
                library.set_structure(structure).unwrap();
            }),
            &["+ 08 - Vox"],
        ),
        (
            ("a folder with files that RUMBLE doesn't know", |library, _| {
                rename_folder(library, "06 - Presets", "06 - FLEX");
            }),
            &[
                "- 06 - Presets",
                "- 06 - Presets/Glide.fst",
                "- 06 - Presets/Mixer.fst",
                "+ 06 - FLEX",
                "+ 06 - FLEX/Glide.fst",
                "+ 06 - FLEX/Mixer.fst",
            ],
        ),
        (
            ("only the capitals of a folder", |library, _| {
                rename_folder(library, "05 - Loops", "05 - LOOPS");
            }),
            &[
                "- 05 - Loops",
                "- 05 - Loops/Drums 150bpm.ogg",
                "- 05 - Loops/Melody 140bpm Cmin.mp3",
                "- 05 - Loops/Perc 128bpm.flac",
                "+ 05 - LOOPS",
                "+ 05 - LOOPS/Drums 150bpm.ogg",
                "+ 05 - LOOPS/Melody 140bpm Cmin.mp3",
                "+ 05 - LOOPS/Perc 128bpm.flac",
            ],
        ),
        (
            ("two samples swap names", |library, _| {
                let kicks = "02 - Kicks/Kick - ";
                let (a, b) = ("Ghost @someproducer.wav", "Neon @someproducer.wav");
                let ids = [a, b].map(|name| sample(library, &format!("{kicks}{name}")));
                let names = [b, a].map(|name| format!("Kick - {name}"));
                rename_samples(library, &ids.into_iter().zip(names).collect::<Vec<_>>());
            }),
            &[
                "~ 02 - Kicks/Kick - Ghost @someproducer.wav",
                "~ 02 - Kicks/Kick - Neon @someproducer.wav",
            ],
        ),
        (
            ("no picture for a folder", |library, _| {
                let id = folder(library, "04 - Hats");
                library.set_image(Some(id), None).unwrap();
            }),
            &["~ 04 - Hats.nfo", "- images/hat.png"],
        ),
        (
            ("a folder less", |library, _| delete_folder(library, "05 - Loops")),
            &[
                "- 05 - Loops",
                "- 05 - Loops/Drums 150bpm.ogg",
                "- 05 - Loops/Melody 140bpm Cmin.mp3",
                "- 05 - Loops/Perc 128bpm.flac",
            ],
        ),
    ];
    let mut wrong = Vec::new();
    for (change, expected) in cases {
        let what = change.0;
        let (edit, changes, saved) = edit_and_save(test_kits::shared, change);
        let changes = short(changes, KIT);
        if changes != expected {
            wrong.push(format!("{what}: {changes:#?}"));
        }
        // Whatever is gone or replaced can be found under its old path.
        for line in &changes {
            let (mark, path) = line.split_at(2);
            let old = edit.before.get(&format!("{KIT}/{path}")).or(edit.before.get(path));
            let Some(Seen::File { contents: old, .. }) = old else { continue };
            let after = snapshot(&edit.kit.outer);
            let moved =
                after.values().any(|s| matches!(s, Seen::File { contents, .. } if contents == old));
            if mark == "+ " || moved {
                continue;
            }
            let backup = saved.backup.as_ref().unwrap_or_else(|| panic!("{what}: no backup"));
            let kept = snapshot(backup);
            let found = kept.iter().any(|(name, seen)| {
                name.ends_with(path.rsplit('/').next().unwrap())
                    && matches!(seen, Seen::File { contents, .. } if contents == old)
            });
            assert!(found, "{what}: {path} is not in the backup, only {:?}", kept.keys());
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn a_changed_nfo_file_keeps_every_other_line() {
    let (edit, changes, _) = edit_and_save(
        test_kits::odd_nfo,
        ("colors", |library, _| {
            for name in ["Unknown lines", "Ansi", "Utf16", "Picture outside", "Picture on a disk"] {
                let id = folder(library, name);
                paint(library, Some(id), PINK);
            }
        }),
    );
    let expected = ["Ansi", "Picture on a disk", "Picture outside", "Unknown lines", "Utf16"];
    assert_eq!(short(changes, "NFO Zoo"), expected.map(|name| format!("~ {name}.nfo")));
    let read = |name: &str| {
        let bytes = fs::read(edit.kit.folder.join(format!("{name}.nfo"))).unwrap();
        assert!(!bytes.windows(2).any(|pair| pair[1] == b'\n' && pair[0] != b'\r'), "{name}");
        Nfo::from_bytes(&bytes)
    };
    let unknown = read("Unknown lines");
    for line in ["; made with SomeTool 1.2", "[Folder]", "FontSize=12", "X-Custom = keep me "] {
        assert!(unknown.text().lines().any(|other| other == line), "{line}");
    }
    assert_eq!(unknown.color(), Some(PINK));
    assert_eq!(read("Ansi").get(Field::Tip), Some("Schöne Kicks – hart"));
    assert_eq!(read("Utf16").get(Field::Tip), Some("café"));
    assert_eq!(read("Picture outside").get(Field::Bitmap), Some("../shared art.png"));
    let far = "C:\\Users\\someone\\Desktop\\cover.png";
    assert_eq!(read("Picture on a disk").get(Field::Bitmap), Some(far));
}

#[test]
fn a_picture_that_another_folder_uses_stays() {
    let picture = "art/snare.jpg";
    let (edit, changes, _) = edit_and_save(
        test_kits::odd_nfo,
        ("one of two", |library, _| {
            let id = folder(library, "Shares a picture");
            library.set_image(Some(id), None).unwrap();
        }),
    );
    assert_eq!(short(changes, "NFO Zoo"), ["~ Shares a picture.nfo"]);
    assert!(edit.kit.folder.join(picture).exists());

    let (edit, _, _) = edit_and_save(
        test_kits::odd_nfo,
        ("a new one", |library, dir| {
            let id = folder(library, "Shares a picture");
            let image = picture_from(library, dir);
            library.set_image(Some(id), Some(image)).unwrap();
        }),
    );
    let after = snapshot(&edit.kit.outer);
    let key = format!("NFO Zoo/{picture}");
    assert_eq!(after[&key], edit.before[&key], "the other folder's picture changed");
}

fn picture_from(library: &mut Library, dir: &Path) -> i64 {
    picture(library, dir, 77)
}

#[test]
fn renaming_the_kit_moves_its_settings_and_no_other_kit() {
    let (edit, changes, saved) = edit_and_save(
        test_kits::shared,
        ("the kit's name", |library, _| {
            let mut structure = library.structure().unwrap().clone();
            structure.rename_kit("NIGHT SHIFT 2").unwrap();
            library.set_structure(structure).unwrap();
        }),
    );
    assert_eq!(saved.folder, edit.kit.outer.join("NIGHT SHIFT 2"));
    assert!(!edit.kit.folder.exists());
    let nfo = Nfo::from_bytes(&fs::read(edit.kit.outer.join("NIGHT SHIFT 2.nfo")).unwrap());
    assert_eq!(nfo.get(Field::Bitmap), Some("NIGHT SHIFT 2/images/cover.png"));
    assert!(changes.iter().all(|line| !line.contains("Another Kit")), "{changes:#?}");
}

/// Large changes that fit any kit.
const EVERYWHERE: [Change; 8] = [
    ("all samples renamed", |library, _| {
        let name = |(at, s): (usize, &essentialkit::database::models::Sample)| {
            let extension = s.info.name.rsplit_once('.').unwrap().1;
            (s.id, format!("Renamed {at}.{extension}"))
        };
        let names: Vec<_> = library.samples().iter().enumerate().map(name).collect();
        rename_samples(library, &names);
    }),
    ("all folders renamed", |library, _| {
        let mut structure = library.structure().unwrap().clone();
        let ids: Vec<i64> = structure.folders().iter().map(|f| f.id).collect();
        for id in ids {
            structure.rename(id, &format!("Folder {id}")).unwrap();
        }
        library.set_structure(structure).unwrap();
    }),
    ("folder names go round", |library, _| {
        let mut structure = library.structure().unwrap().clone();
        let top: Vec<(i64, String)> =
            structure.children(None).map(|f| (f.id, f.name.clone())).collect();
        for (id, _) in &top {
            structure.rename(*id, &format!("between {id}")).unwrap();
        }
        for (at, (id, _)) in top.iter().enumerate() {
            let name = top[(at + 1) % top.len()].1.trim();
            // Names that differ only in spaces can't both be typed.
            let _ = structure.rename(*id, name);
        }
        library.set_structure(structure).unwrap();
    }),
    ("everything in one folder", |library, _| {
        let mut structure = library.structure().unwrap().clone();
        let all = structure.add(None, "All of it").unwrap();
        structure.place(library.samples().iter().map(|s| s.id), Some(all));
        library.set_structure(structure).unwrap();
    }),
    ("all samples removed", |library, _| {
        let ids = library.samples().iter().map(|s| s.id).collect();
        library.remove_samples(&ids).unwrap();
    }),
    ("all folders and samples removed", |library, _| {
        let ids = library.samples().iter().map(|s| s.id).collect();
        let mut structure = library.structure().unwrap().clone();
        for id in structure.children(None).map(|f| f.id).collect::<Vec<_>>() {
            structure.remove(id);
        }
        library.set_structure(structure).unwrap();
        library.remove_samples(&ids).unwrap();
    }),
    ("all folders painted", |library, _| {
        let ids: Vec<i64> = library.structure().unwrap().folders().iter().map(|f| f.id).collect();
        for id in ids.into_iter().map(Some).chain([None]) {
            paint(library, id, PINK);
        }
    }),
    ("a new picture everywhere, and a new name for the kit", |library, dir| {
        let image = picture(library, dir, 200);
        let ids: Vec<i64> = library.structure().unwrap().folders().iter().map(|f| f.id).collect();
        for id in ids.into_iter().map(Some).chain([None]) {
            library.set_image(id, Some(image)).unwrap();
        }
        let mut structure = library.structure().unwrap().clone();
        structure.rename_kit("Other Name").unwrap();
        library.set_structure(structure).unwrap();
    }),
];

/// Runs each kit on a thread of its own and collects what goes wrong.
fn for_all_kits(test: impl Fn(&str, Make) -> Vec<String> + Sync) {
    let problems: Vec<String> = std::thread::scope(|scope| {
        let test = &test;
        let threads = test_kits::ALL.map(|(name, make)| scope.spawn(move || test(name, make)));
        threads.into_iter().flat_map(|thread| thread.join().unwrap()).collect()
    });
    assert!(problems.is_empty(), "{problems:#?}");
}

fn message(panic: &(dyn std::any::Any + Send)) -> String {
    let text = panic.downcast_ref::<String>().cloned();
    text.or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_owned())).unwrap_or_default()
}

#[test]
fn large_changes_lose_nothing_in_any_kit() {
    for_all_kits(|name, make| {
        let mut problems = Vec::new();
        for change in EVERYWHERE {
            let run = || drop(edit_and_save(make, change));
            if let Err(panic) = catch_unwind(AssertUnwindSafe(run)) {
                problems.push(format!("{name}, {}: {}", change.0, message(&*panic)));
            }
        }
        problems
    });
}

/// Files that RUMBLE has no use for keep their contents and their dates, whatever happens
/// to the folders around them.
#[test]
fn unknown_files_are_never_rewritten() {
    for change in EVERYWHERE {
        let (edit, _, _) = edit_and_save(test_kits::messy, change);
        let after = snapshot(&edit.kit.outer);
        for (path, seen) in &edit.before {
            let own = [".wav", ".png", ".nfo"].iter().any(|end| path.ends_with(end));
            if *seen != Seen::Folder && (!own || path.contains("__MACOSX")) {
                assert!(after.values().any(|other| other == seen), "{}: {path}", change.0);
            }
        }
    }
}

#[test]
fn a_kit_that_changed_in_the_meantime_is_left_alone() {
    type Meddle = (&'static str, fn(&Path));
    let meddle: [Meddle; 5] = [
        ("a new file in the way", |kit| {
            fs::write(kit.join("02 - Kicks/Neon.wav"), "mine").unwrap()
        }),
        ("a sample is another one", |kit| {
            fs::write(kit.join("02 - Kicks/Kick - Neon @someproducer.wav"), "mine").unwrap();
        }),
        ("a sample is gone", |kit| {
            fs::remove_file(kit.join("02 - Kicks/Kick - Neon @someproducer.wav")).unwrap();
        }),
        ("other settings", |kit| fs::write(kit.join("02 - Kicks.nfo"), "Tip=mine\r\n").unwrap()),
        ("a folder in the way", |kit| fs::create_dir(kit.join("02 - Kicks/Neon.wav")).unwrap()),
    ];
    for (what, meddle) in meddle {
        let edit = Edit::new(test_kits::shared);
        let mut library = edit.open().unwrap().library;
        rename_sample(&mut library, "02 - Kicks/Kick - Neon @someproducer.wav", "Neon.wav");
        let id = folder(&library, "02 - Kicks");
        paint(&mut library, Some(id), PINK);
        let taken = kit_edit::snapshot(&library).unwrap();
        let agreed = kit_edit::compare(&taken).unwrap();
        meddle(&edit.kit.folder);
        let between = snapshot(&edit.kit.outer);
        let result = kit_edit::run(&taken, &agreed, &AtomicBool::new(false), |_, _, _| {});
        assert!(result.is_err(), "{what}: saved without asking again");
        let after = snapshot(&edit.kit.outer);
        assert_eq!(differences(&between, &after), [""; 0], "{what}");
        // Asked again, it either says no or saves, and never loses the other file.
        let again = kit_edit::compare(&taken).unwrap();
        if again.blocked() {
            continue;
        }
        if let Ok(saved) = kit_edit::run(&taken, &again, &AtomicBool::new(false), |_, _, _| {}) {
            let after = snapshot(&edit.kit.outer);
            assert_nothing_lost(what, &between, &after, saved.backup.as_deref());
        }
    }
}

/// Does a bit of everything, so that a save has every kind of step.
fn many_changes(library: &mut Library, dir: &Path) {
    rename_folder(library, "01 - 808s", "01 - Bass");
    rename_folder(library, "06 - Presets", "06 - FLEX");
    rename_sample(library, "02 - Kicks/Kick - Neon @someproducer.wav", "Neon.wav");
    move_sample(library, "05 - Loops/Perc 128bpm.flac", None);
    add_sample(library, dir, "New.wav", Some("04 - Hats"));
    delete_folder(library, "03 - Snares");
    let hats = folder(library, "04 - Hats");
    let image = picture(library, dir, 123);
    library.set_image(Some(hats), Some(image)).unwrap();
    paint(library, Some(hats), PINK);
    let mut structure = library.structure().unwrap().clone();
    structure.add(Some(hats), "Open").unwrap();
    structure.rename_kit("NIGHT SHIFT 2").unwrap();
    library.set_structure(structure).unwrap();
}

/// The kit as it is after a save that worked, to compare with.
fn whole_new_kit() -> BTreeMap<String, Vec<u8>> {
    let edit = Edit::new(test_kits::shared);
    let mut library = edit.open().unwrap().library;
    many_changes(&mut library, edit.dir.path());
    save(&mut library).unwrap();
    undated(snapshot(&edit.kit.outer))
}

fn undated(files: BTreeMap<String, Seen>) -> BTreeMap<String, Vec<u8>> {
    let contents = |seen| match seen {
        Seen::Folder => b"folder".to_vec(),
        Seen::File { contents, .. } => contents,
    };
    files.into_iter().map(|(name, seen)| (name, contents(seen))).collect()
}

/// Whether the kit is what it was, or else what it should be. `None` is neither.
fn is_new(edit: &Edit, new: &BTreeMap<String, Vec<u8>>) -> Option<bool> {
    let now = snapshot(&edit.kit.outer);
    if now == edit.before {
        return Some(false);
    }
    (undated(now) == *new).then_some(true)
}

/// How many steps the save of `many_changes` has.
fn steps() -> usize {
    let edit = Edit::new(test_kits::shared);
    let mut library = edit.open().unwrap().library;
    many_changes(&mut library, edit.dir.path());
    let mut steps = 0;
    save_with(&mut library, &AtomicBool::new(false), |step| steps = step).unwrap();
    assert!(steps > 15, "only {steps} steps to stop at");
    steps
}

#[test]
fn cancelling_at_any_step_leaves_a_whole_kit() {
    let new = whole_new_kit();
    for stop in 1..=steps() {
        let edit = Edit::new(test_kits::shared);
        let mut library = edit.open().unwrap().library;
        many_changes(&mut library, edit.dir.path());
        let cancel = AtomicBool::new(false);
        let result = save_with(&mut library, &cancel, |step| {
            if step == stop {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        // Too late to cancel is fine, as long as the save is then finished.
        let state = is_new(&edit, &new);
        assert_eq!(state, Some(result.is_ok()), "step {stop}: {result:?} {:#?}", edit.changes());
    }
}

/// A panic stands for a crash: nothing after it runs.
#[test]
fn a_crash_at_any_step_is_put_right_when_the_project_opens() {
    let new = whole_new_kit();
    for stop in 1..=steps() {
        let edit = Edit::new(test_kits::shared);
        let mut library = edit.open().unwrap().library;
        many_changes(&mut library, edit.dir.path());
        let wanted = samples(&library);
        let file = library.file();
        let crash = catch_unwind(AssertUnwindSafe(|| {
            save_with(&mut library, &AtomicBool::new(false), |step| assert!(step != stop, "crash"))
        }));
        assert!(crash.is_err());
        drop(library);
        let mut library = Library::open(&file).unwrap();
        let note = kit_edit::recover(&mut library);
        let state = is_new(&edit, &new);
        assert!(state.is_some(), "step {stop}: {note:?} {:#?}", edit.changes());
        // What the user did is still there, and can be saved now.
        assert_eq!(samples(&library), wanted, "step {stop}");
        save(&mut library).unwrap_or_else(|error| panic!("step {stop}: {error}"));
        assert_eq!(is_new(&edit, &new), Some(true), "step {stop}: {:#?}", edit.changes());
    }
}

/// Something of someone else appears where the save wants to put its files.
#[test]
fn a_file_in_the_way_halfway_is_not_overwritten() {
    let mut refused = 0;
    for stop in 1..=steps() {
        for (at, place) in
            ["02 - Kicks/Neon.wav", "Perc 128bpm.flac", "01 - Bass"].iter().enumerate()
        {
            let edit = Edit::new(test_kits::shared);
            let mut library = edit.open().unwrap().library;
            many_changes(&mut library, edit.dir.path());
            let mine = edit.kit.folder.join(place);
            let mut placed = false;
            let result = save_with(&mut library, &AtomicBool::new(false), |step| {
                if step == stop && edit.kit.folder.exists() {
                    placed = fs::File::create_new(&mine)
                        .and_then(|mut file| std::io::Write::write_all(&mut file, b"mine"))
                        .is_ok();
                }
            });
            let after = snapshot(&edit.kit.outer);
            let what = format!("step {stop}, file {at}: {result:?}");
            let backup = result.as_ref().ok().and_then(|saved| saved.backup.clone());
            assert_nothing_lost(&what, &edit.before, &after, backup.as_deref());
            if placed {
                assert!(contents(&after).contains_key(&b"mine"[..]), "{what}: it is gone");
            }
            if result.is_err() {
                refused += 1;
                let lines = edit.changes();
                assert!(lines.len() == usize::from(placed), "{what}: {lines:#?}");
            }
        }
    }
    assert!(refused > 0, "nothing was in the way");
}

/// Files copied from a CD or by some download programs can't be written to.
#[test]
fn write_protected_files_can_be_saved_or_stay() {
    let new = whole_new_kit();
    let edit = Edit::new(test_kits::shared);
    let protect = |yes: bool, root: &Path| {
        for (name, seen) in snapshot(root) {
            if seen != Seen::Folder {
                let path = root.join(name);
                let mut permissions = fs::metadata(&path).unwrap().permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(yes);
                fs::set_permissions(&path, permissions).unwrap();
            }
        }
    };
    let mut library = edit.open().unwrap().library;
    protect(true, &edit.kit.outer);
    many_changes(&mut library, edit.dir.path());
    let result = save(&mut library);
    let state = is_new(&edit, &new);
    // Windows can't delete the temporary folder otherwise.
    protect(false, edit.dir.path());
    assert_eq!(state, Some(result.is_ok()), "{result:?} {:#?}", edit.changes());
}

/// A sample that FL Studio plays, or an NFO file that is open in another program.
#[cfg(windows)]
#[test]
fn a_locked_file_stops_the_save_and_nothing_changes() {
    use std::os::windows::fs::OpenOptionsExt;

    let new = whole_new_kit();
    for path in [
        "01 - 808s/808 - Ghost @someproducer.wav",
        "03 - Snares/Snare - Neon @someproducer.wav",
        "04 - Hats.nfo",
        "06 - Presets/Glide.fst",
        "Demo Project.flp",
    ] {
        // Nobody else may do anything, or others may only read.
        for share in [0, 1] {
            let edit = Edit::new(test_kits::shared);
            let mut library = edit.open().unwrap().library;
            many_changes(&mut library, edit.dir.path());
            let file = edit.kit.folder.join(path);
            let lock = fs::File::options().read(true).share_mode(share).open(&file).unwrap();
            let result = save(&mut library);
            drop(lock);
            let state = is_new(&edit, &new);
            assert_eq!(state, Some(result.is_ok()), "{path}: {result:?} {:#?}", edit.changes());
            save(&mut library).unwrap();
            assert_eq!(is_new(&edit, &new), Some(true), "{path}, unlocked");
        }
    }
}

/// One stage of a save in a process of its own. `tests/kit_edit_faults.sh` makes the
/// calls of the middle one fail, or ends the process there.
#[test]
#[ignore = "used by tests/kit_edit_faults.sh"]
fn stage() {
    let dir = PathBuf::from(std::env::var("RUMBLE_STAGE_DIR").unwrap());
    let project = || {
        let entry = fs::read_dir(dir.join("projects")).unwrap().next().unwrap().unwrap();
        Library::open(&entry.path().join("project.rumble")).unwrap()
    };
    match std::env::var("RUMBLE_STAGE").unwrap().as_str() {
        "prepare" => {
            let kit = test_kits::shared(&dir.join("packs"));
            let names = Settings::default().default_categories;
            let go_on = AtomicBool::new(false);
            let projects = dir.join("projects");
            let opened = kit_edit::open(&kit.folder, &projects, &names, &go_on, |_, _, _| {});
            many_changes(&mut opened.unwrap().library, &dir);
        }
        "save" => {
            let mut library = project();
            let taken = kit_edit::snapshot(&library).unwrap();
            let changes = kit_edit::compare(&taken).unwrap();
            let go_on = AtomicBool::new(false);
            match kit_edit::run(&taken, &changes, &go_on, |_, _, _| {}) {
                Ok(saved) => {
                    println!("SAVED {:?}", saved.notes);
                    // The project can miss it. Then it has to find out later.
                    if let Err(error) = kit_edit::finish(&mut library, &saved) {
                        println!("NOT NOTED {error}");
                    }
                }
                Err(error) => println!("FAILED {error}"),
            }
        }
        // Everything works again. The project and the kit have to fit, whatever happened.
        "after" => {
            let mut library = project();
            println!("RECOVERED {:?}", kit_edit::recover(&mut library));
            match compare(&library).is_empty() {
                true => println!("NOTHING TO SAVE"),
                false => {
                    save(&mut library).unwrap();
                    println!("SAVED AGAIN");
                }
            }
        }
        other => panic!("{other}"),
    }
}
