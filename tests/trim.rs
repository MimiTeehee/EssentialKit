//! Trims samples in real projects. Only the copies in a kit get shorter.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use essentialkit::{
    config::Settings,
    core::{
        audio_file,
        audio_trim::Trim,
        export_engine::{self, Done, ExportError, ExportWork, Protected, Target},
        export_kit::{self, ExportOptions, Request},
        folder_engine::Structure,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        kit_edit::{self, Change, Changes, KitError, LiveSyncOutcome, Saved},
        library::Library,
        naming_engine::Template,
    },
};
use test_kits::{Seen, differences, snapshot};

mod test_kits;

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn import(library: &mut Library, sources: Vec<PathBuf>, mode: ImportMode) {
    let request = ImportRequest {
        sources,
        mode,
        keep_folders: false,
        project_folder: library.folder().to_path_buf(),
        known: library.source_keys(),
    };
    for event in &ImportJob::start(request, || {}).unwrap().events {
        if let ImportEvent::Samples(samples) = event {
            library.add_samples(samples, true).unwrap();
        }
    }
}

fn sample(library: &Library, name: &str) -> i64 {
    let mut samples = library.samples().iter();
    samples.find(|sample| sample.info.name == name).unwrap_or_else(|| panic!("{name}")).id
}

fn folder(library: &Library, name: &str) -> i64 {
    let folders = library.structure().unwrap().folders();
    folders.iter().find(|folder| folder.name == name).unwrap_or_else(|| panic!("{name}")).id
}

/// Decoded, as one channel after the other.
fn audio(path: &Path) -> (u32, Vec<f32>) {
    let (mut rate, mut all) = (0, Vec::new());
    audio_file::decode(path, |spec, samples| {
        rate = spec.rate * u32::from(spec.channels);
        all.extend_from_slice(samples);
        ControlFlow::Continue(())
    })
    .unwrap();
    (rate, all)
}

fn seconds(path: &Path) -> f64 {
    let (rate, all) = audio(path);
    all.len() as f64 / f64::from(rate)
}

fn contents(seen: &BTreeMap<String, Seen>, path: &str) -> Vec<u8> {
    match seen.get(path) {
        Some(Seen::File { contents, .. }) => contents.clone(),
        other => panic!("{path}: {other:?}"),
    }
}

struct Setup {
    dir: tempfile::TempDir,
    library: Library,
}

impl Setup {
    /// A project that refers to these files, each a tone of half a second.
    fn new(files: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        fs::create_dir(&source).unwrap();
        for name in files {
            let kind = name.rsplit('.').next().unwrap();
            fs::copy(format!("tests/fixtures/tone.{kind}"), source.join(name)).unwrap();
        }
        let names = Settings::default().default_categories;
        let mut library = Library::create(dir.path(), "Project", &names).unwrap();
        import(&mut library, vec![source], ImportMode::Reference);
        assert_eq!(library.samples().len(), files.len());
        let mut structure = Structure::from_categories("Kit".to_owned(), library.categories());
        let special = structure.add(None, "Special").unwrap();
        let placed = library.samples().iter().filter(|s| s.info.name.starts_with("Special"));
        structure.place(placed.map(|sample| sample.id).collect::<Vec<_>>(), Some(special));
        library.set_structure(structure).unwrap();
        Self { dir, library }
    }

    fn category(&self, sample: &str) -> i64 {
        self.library.sample(self::sample(&self.library, sample)).unwrap().category
    }

    fn work(&self, folder: bool, zip: bool, naming: Option<&Template>) -> ExportWork {
        let request = Request {
            library: &self.library,
            options: &ExportOptions::default(),
            folders: None,
            naming,
            nfo: None,
        };
        let samples = self.library.samples().iter().map(|sample| self.library.path_of(sample));
        ExportWork {
            plan: export_engine::plan(&export_kit::build(&request).unwrap()),
            target: Target { destination: self.dir.path().join("out"), folder, zip },
            protected: Protected {
                files: samples.collect(),
                project_folder: self.library.folder().to_path_buf(),
            },
            into_existing: true,
            replace: Vec::new(),
            remove: Vec::new(),
        }
    }

    fn export(&self, folder: bool, zip: bool) -> Result<Done, ExportError> {
        export_engine::run(&self.work(folder, zip, None), &never(), |_, _, _| ())
    }

    /// The samples of an exported folder.
    fn exported(&self) -> BTreeMap<String, Seen> {
        let mut found = snapshot(&self.dir.path().join("out/Kit"));
        found.retain(|_, seen| *seen != Seen::Folder);
        found
    }
}

/// Every file in a ZIP that was exported.
fn unzipped(path: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let mut found = BTreeMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).unwrap();
        if entry.is_file() {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            found.insert(entry.name().unwrap().trim_start_matches("Kit/").to_owned(), bytes);
        }
    }
    found
}

#[test]
fn an_export_has_shortened_copies_and_the_originals_stay() {
    let mut setup = Setup::new(&[
        "Kick own.wav",
        "Kick rest.mp3",
        "Special one.flac",
        "Special two.ogg",
        "Clap whole.wav",
    ]);
    let source = setup.dir.path().join("source");
    let before = snapshot(&source);
    let kicks = setup.category("Kick own.wav");
    let own = sample(&setup.library, "Kick own.wav");
    setup.library.set_category_length(kicks, Some(200_000)).unwrap();
    setup.library.set_trim(own, Some(Trim::from_seconds(0.1, 0.4))).unwrap();
    let special = folder(&setup.library, "Special");
    setup.library.set_folder_length(special, Some(100_000)).unwrap();

    // The trims are still there when the project is opened again.
    let file = setup.library.file();
    let Setup { dir, library } = setup;
    drop(library);
    let mut setup = Setup { dir, library: Library::open(&file).unwrap() };

    let work = setup.work(true, true, None);
    let check = export_engine::check(&work.plan, &work.target, &work.protected);
    assert_eq!(work.plan.samples(), 5);
    let done = setup.export(true, true).unwrap();
    assert_eq!((done.samples, done.left_out.len(), done.leftover), (5, 0, None));
    let written = setup.exported();
    let sizes: usize = written.keys().map(|path| contents(&written, path).len()).sum();
    assert!(check.bytes().abs_diff(sizes as u64) < 2000, "{} {sizes}", check.bytes());
    let root = setup.dir.path().join("out/Kit");
    for (path, length) in [
        ("Kicks/Kick own.wav", 0.3),
        ("Kicks/Kick rest.wav", 0.2),
        ("Special/Special one.wav", 0.1),
        ("Special/Special two.wav", 0.1),
        ("Claps/Clap whole.wav", 0.5),
    ] {
        assert!((seconds(&root.join(path)) - length).abs() < 0.001, "{path}");
    }
    assert_eq!(written.len(), 5);
    assert_eq!(contents(&written, "Claps/Clap whole.wav"), contents(&before, "Clap whole.wav"));
    let (rate, whole) = audio(&source.join("Kick own.wav"));
    let (_, kept) = audio(&root.join("Kicks/Kick own.wav"));
    let (from, middle) = (rate as usize / 10, kept.len() / 2);
    assert_eq!(kept[middle..][..500], whole[from + middle..][..500], "from the right place");

    // The ZIP has the same, also when it is made alone.
    let zip = setup.dir.path().join("out/Kit.zip");
    let zipped = unzipped(&zip);
    fs::remove_file(&zip).unwrap();
    setup.export(false, true).unwrap();
    assert_eq!(unzipped(&zip), zipped);
    let folder = written.keys().map(|path| (path.clone(), contents(&written, path)));
    assert_eq!(zipped, folder.collect());
    assert_eq!(snapshot(&source), before);

    // Without trims, the kit gets the files themselves again.
    setup.library.set_category_length(kicks, None).unwrap();
    setup.library.set_folder_length(special, None).unwrap();
    setup.library.set_trim(own, None).unwrap();
    fs::remove_dir_all(&root).unwrap();
    setup.export(true, false).unwrap();
    let written = setup.exported();
    for path in ["Kicks/Kick rest.mp3", "Special/Special one.flac", "Kicks/Kick own.wav"] {
        let name = path.rsplit('/').next().unwrap();
        assert_eq!(contents(&written, path), contents(&before, name), "{path}");
    }
}

#[test]
fn trimmed_samples_that_end_up_with_one_name_are_numbered() {
    let mut setup = Setup::new(&["Kick 1.mp3", "Kick 1.wav", "Kick 1.flac"]);
    let kicks = setup.category("Kick 1.wav");
    let names = |work: ExportWork| -> Vec<String> {
        let samples = work.plan.entries.iter().filter(|entry| entry.content.is_sample());
        samples.map(|entry| entry.name().to_owned()).collect()
    };
    let template = Template::default();
    let whole = names(setup.work(true, false, Some(&template)));
    assert_eq!(whole, ["KICK - ONE.flac", "KICK - ONE.mp3", "KICK - ONE.wav"]);
    setup.library.set_category_length(kicks, Some(200_000)).unwrap();
    for naming in [None, Some(&template)] {
        let names = names(setup.work(true, false, naming));
        let different: HashSet<String> = names.iter().map(|name| name.to_lowercase()).collect();
        assert_eq!(different.len(), 3, "{names:?}");
        assert!(names.iter().all(|name| name.ends_with(".wav")), "{names:?}");
    }
    setup.export(true, false).unwrap();
    assert_eq!(setup.exported().len(), 3);
}

#[test]
fn a_sample_that_can_not_be_trimmed_stops_the_export() {
    let mut setup = Setup::new(&["Kick 1.wav", "Kick 2.wav", "Kick 3.wav", "Kick 4.mp3"]);
    let source = setup.dir.path().join("source");
    let kicks = setup.category("Kick 1.wav");
    setup.library.set_category_length(kicks, Some(200_000)).unwrap();
    setup.export(true, true).unwrap();
    let before = snapshot(&setup.dir.path().join("out"));
    let agree = |mut work: ExportWork| {
        let check = export_engine::check(&work.plan, &work.target, &work.protected);
        work.replace = check.existing.clone();
        (work, check)
    };

    // It starts after the end of the sample.
    let late = sample(&setup.library, "Kick 2.wav");
    setup.library.set_trim(late, Some(Trim::from_seconds(3.0, 4.0))).unwrap();
    for (folder, zip) in [(true, true), (true, false), (false, true)] {
        let (work, _) = agree(setup.work(folder, zip, None));
        let error = export_engine::run(&work, &never(), |_, _, _| ()).unwrap_err().to_string();
        assert!(error.contains("Kick 2.wav"), "{error}");
        assert_eq!(snapshot(&setup.dir.path().join("out")), before);
    }

    // Damaged since it was imported. This is known before the export starts.
    fs::write(source.join("Kick 1.wav"), "not a sound").unwrap();
    fs::write(source.join("Kick 4.mp3"), "nor is this").unwrap();
    let first = sample(&setup.library, "Kick 1.wav");
    setup.library.set_trim(late, None).unwrap();
    setup.library.set_trim(first, Some(Trim::from_seconds(0.1, 0.2))).unwrap();
    let (work, check) = agree(setup.work(true, false, None));
    let blocks = check.findings.iter().find(|finding| finding.blocks).unwrap();
    assert!(blocks.about.ends_with("Kick 1.wav"), "{blocks:?}");
    let result = export_engine::run(&work, &never(), |_, _, _| ());
    assert!(matches!(result, Err(ExportError::Refused(_))));
    assert_eq!(snapshot(&setup.dir.path().join("out")), before);

    // Only the length of its category: it is copied whole, and the user hears of it.
    setup.library.set_trim(first, None).unwrap();
    let (work, check) = agree(setup.work(true, true, None));
    assert!(check.findings.iter().all(|finding| !finding.blocks), "{:?}", check.findings);
    let whole = check.findings.iter().filter(|finding| finding.text.contains("Copied whole"));
    let whole: Vec<_> = whole.map(|finding| finding.about.as_str()).collect();
    assert_eq!(whole, ["Kit/Kicks/Kick 1.wav", "Kit/Kicks/Kick 4.mp3"]);
    assert_eq!(export_engine::run(&work, &never(), |_, _, _| ()).unwrap().samples, 4);
    let kicks = setup.dir.path().join("out/Kit/Kicks");
    assert_eq!(fs::read(kicks.join("Kick 1.wav")).unwrap(), b"not a sound");
    assert_eq!(fs::read(kicks.join("Kick 4.mp3")).unwrap(), b"nor is this");
    assert!((seconds(&kicks.join("Kick 3.wav")) - 0.2).abs() < 0.01);

    // One that is gone is left out, like any other.
    fs::remove_file(source.join("Kick 1.wav")).unwrap();
    let (work, check) = agree(setup.work(true, false, None));
    assert_eq!(check.missing.len(), 1);
    let done = export_engine::run(&work, &never(), |_, _, _| ()).unwrap();
    assert_eq!((done.samples, done.left_out), (3, vec!["Kit/Kicks/Kick 1.wav".to_owned()]));
}

#[test]
fn deleted_samples_and_categories_take_their_trims_along() {
    let mut setup = Setup::new(&["Kick 1.wav", "Clap 1.wav"]);
    let last = setup.library.samples().iter().map(|sample| sample.id).max().unwrap();
    let name = setup.library.sample(last).unwrap().info.name.clone();
    setup.library.set_trim(last, Some(Trim::from_seconds(0.1, 0.2))).unwrap();
    setup.library.remove_samples(&HashSet::from([last])).unwrap();
    let file = setup.library.file();
    drop(setup.library);
    setup.library = Library::open(&file).unwrap();
    import(&mut setup.library, vec![setup.dir.path().join("source")], ImportMode::Reference);
    let again = sample(&setup.library, &name);
    assert_eq!(again, last, "ids are given out again after opening");
    assert_eq!(setup.library.trim_of(setup.library.sample(again).unwrap()), None);

    let kicks = setup.category("Kick 1.wav");
    setup.library.set_category_length(kicks, Some(100_000)).unwrap();
    setup.library.delete_category(kicks).unwrap();
    assert_eq!(setup.library.category_length(kicks), None);
    drop(setup.library);
    let library = Library::open(&file).unwrap();
    assert!(library.samples().iter().all(|sample| library.trim_of(sample).is_none()));
}

/// A kit folder with samples of every format, and the project that edits it.
struct Edited {
    dir: tempfile::TempDir,
    outer: PathBuf,
    kit: PathBuf,
    library: Library,
}

const LOOPS: [&str; 3] =
    ["05 - Loops/Drums 150bpm", "05 - Loops/Melody 140bpm Cmin", "05 - Loops/Perc 128bpm"];
const KICK: &str = "02 - Kicks/Kick - Ghost @someproducer.wav";

impl Edited {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let outer = dir.path().join("packs");
        let kit = test_kits::shared(&outer).folder;
        let library = open(&kit, dir.path());
        Self { dir, outer, kit, library }
    }

    /// Trims a kick, and the three loops by their folder.
    fn trim(&mut self) {
        let kick = sample(&self.library, "Kick - Ghost @someproducer.wav");
        self.library.set_trim(kick, Some(Trim::from_seconds(0.01, 0.04))).unwrap();
        let loops = folder(&self.library, "05 - Loops");
        self.library.set_folder_length(loops, Some(200_000)).unwrap();
    }

    fn rename_folder(&mut self, folder: i64, name: &str) {
        let mut structure = self.library.structure().unwrap().clone();
        structure.rename(folder, name).unwrap();
        self.library.set_structure(structure).unwrap();
    }

    fn save(&mut self) -> Saved {
        let snapshot = kit_edit::snapshot(&self.library).unwrap();
        let changes = kit_edit::compare(&snapshot).unwrap();
        assert!(!changes.blocked(), "{:?}", changes.findings);
        let saved = kit_edit::run(&snapshot, &changes, &never(), |_, _, _| {}).unwrap();
        kit_edit::finish(&mut self.library, &saved).unwrap();
        saved
    }

    fn live_sync(&self) -> LiveSyncOutcome {
        let snapshot = kit_edit::snapshot(&self.library).unwrap();
        kit_edit::live_sync(snapshot, &never(), |_, _, _| {}).unwrap()
    }

    fn path(&self, path: &str) -> String {
        format!("{}/{path}", self.kit.file_name().unwrap().to_str().unwrap())
    }
}

fn open(kit: &Path, dir: &Path) -> Library {
    let names = Settings::default().default_categories;
    kit_edit::open(kit, &dir.join("projects"), &names, &never(), |_, _, _| {}).unwrap().library
}

fn compare(library: &Library) -> Changes {
    kit_edit::compare(&kit_edit::snapshot(library).unwrap()).unwrap()
}

fn lines(changes: &Changes) -> Vec<String> {
    let line = |Change { what, path, to }: &Change| match to {
        Some(to) => format!("{what:?} {path} > {to}"),
        None => format!("{what:?} {path}"),
    };
    changes.list.iter().map(line).collect()
}

fn sorted(mut lines: Vec<String>) -> Vec<String> {
    lines.sort();
    lines
}

#[test]
fn a_saved_kit_has_shortened_copies_until_the_trim_is_removed() {
    let mut edited = Edited::new();
    let before = snapshot(&edited.outer);
    let copies = snapshot(&edited.library.samples_dir());
    edited.trim();
    assert_eq!(kit_edit::pending(&edited.library), 4);
    let [drums, melody, perc] = LOOPS;
    assert_eq!(
        sorted(lines(&compare(&edited.library))),
        [
            format!("Change {KICK}"),
            format!("Change {drums}.ogg > {drums}.wav"),
            format!("Change {melody}.mp3 > {melody}.wav"),
            format!("Change {perc}.flac > {perc}.wav"),
        ]
    );

    // Files would be replaced, so Live Sync asks.
    assert!(matches!(edited.live_sync(), LiveSyncOutcome::NeedsReview(_)));
    assert_eq!(differences(&before, &snapshot(&edited.outer)), [""; 0]);

    let backup = snapshot(&edited.save().backup.unwrap());
    let after = snapshot(&edited.outer);
    let mut wanted = vec![format!("~ {}", edited.path(KICK))];
    for (path, kind) in LOOPS.iter().zip(["ogg", "mp3", "flac"]) {
        wanted.push(format!("- {}.{kind}", edited.path(path)));
        wanted.push(format!("+ {}.wav", edited.path(path)));
    }
    assert_eq!(sorted(differences(&before, &after)), sorted(wanted));
    let gone = [KICK.to_owned(), format!("{drums}.ogg"), format!("{melody}.mp3")];
    for path in gone.iter().chain([&format!("{perc}.flac")]).map(|path| edited.path(path)) {
        assert_eq!(backup[&path], before[&path], "with its date");
    }
    assert_eq!(backup.values().filter(|seen| **seen != Seen::Folder).count(), 4);
    assert!((seconds(&edited.kit.join(KICK)) - 0.03).abs() < 0.001);
    for path in LOOPS {
        assert!((seconds(&edited.kit.join(format!("{path}.wav"))) - 0.2).abs() < 0.001, "{path}");
    }
    assert_eq!(snapshot(&edited.library.samples_dir()), copies, "the project has it all");

    // The second time there is nothing to do, also after closing the project.
    for _ in 0..2 {
        assert_eq!(kit_edit::pending(&edited.library), 0);
        assert_eq!(lines(&compare(&edited.library)), [""; 0]);
        assert!(matches!(edited.live_sync(), LiveSyncOutcome::UpToDate));
        assert_eq!(edited.save().backup, None);
        assert_eq!(differences(&after, &snapshot(&edited.outer)), [""; 0]);
        let project = edited.library.folder().to_path_buf();
        // Only one can have the project open.
        let Edited { dir, outer, kit, library } = edited;
        drop(library);
        let library = open(&kit, dir.path());
        assert_eq!(library.folder(), project);
        edited = Edited { dir, outer, kit, library };
    }

    // A trimmed sample moves without being made again, so Live Sync can do that.
    let loops = folder(&edited.library, "05 - Loops");
    edited.rename_folder(loops, "Loops");
    assert_eq!(lines(&compare(&edited.library)), ["Move 05 - Loops > Loops"]);
    let LiveSyncOutcome::Saved(saved) = edited.live_sync() else { panic!("it is safe") };
    kit_edit::finish(&mut edited.library, &saved).unwrap();
    let moved = snapshot(&edited.outer);
    let (old, new) = (format!("{melody}.wav"), format!("{melody}.wav").replace("05 - ", ""));
    assert_eq!(moved[&edited.path(&new)], after[&edited.path(&old)]);
    edited.rename_folder(loops, "05 - Loops");
    edited.save();

    // Without the trims, the kit is as it was at first.
    let kick = sample(&edited.library, "Kick - Ghost @someproducer.wav");
    edited.library.set_trim(kick, None).unwrap();
    edited.library.set_folder_length(loops, None).unwrap();
    assert_eq!(kit_edit::pending(&edited.library), 4);
    assert!(matches!(edited.live_sync(), LiveSyncOutcome::NeedsReview(_)));
    let backup = snapshot(&edited.save().backup.unwrap());
    assert_eq!(backup.values().filter(|seen| **seen != Seen::Folder).count(), 4);
    let restored = snapshot(&edited.outer);
    assert_eq!(restored.keys().collect::<Vec<_>>(), before.keys().collect::<Vec<_>>());
    for (path, seen) in &before {
        if *seen != Seen::Folder {
            assert_eq!(contents(&restored, path), contents(&before, path), "{path}");
        }
    }
    assert_eq!(lines(&compare(&edited.library)), [""; 0]);
}

#[test]
fn a_save_with_trims_that_does_not_finish_changes_nothing() {
    let mut edited = Edited::new();
    edited.trim();
    let before = snapshot(&edited.outer);
    let state = kit_edit::snapshot(&edited.library).unwrap();
    let changes = kit_edit::compare(&state).unwrap();
    for stop in 1..=8 {
        let cancel = never();
        let mut calls = 0;
        let result = kit_edit::run(&state, &changes, &cancel, |_, _, _| {
            calls += 1;
            cancel.store(calls == stop, Ordering::Relaxed);
        });
        assert!(matches!(result, Err(KitError::Cancelled)), "{stop}: {result:?}");
        assert_eq!(differences(&before, &snapshot(&edited.outer)), [""; 0]);
    }

    let kick = sample(&edited.library, "Kick - Ghost @someproducer.wav");
    edited.library.set_trim(kick, Some(Trim::from_seconds(3.0, 4.0))).unwrap();
    let state = kit_edit::snapshot(&edited.library).unwrap();
    let changes = kit_edit::compare(&state).unwrap();
    let error = kit_edit::run(&state, &changes, &never(), |_, _, _| {}).unwrap_err().to_string();
    assert!(error.contains("Kick - Ghost"), "{error}");
    assert_eq!(differences(&before, &snapshot(&edited.outer)), [""; 0]);
}

/// If the project has no copy of its own, the kit's file is the only full one.
#[test]
fn a_file_of_the_kit_that_the_project_refers_to_is_never_shortened() {
    let mut edited = Edited::new();
    let kick = sample(&edited.library, "Kick - Ghost @someproducer.wav");
    let kicks = folder(&edited.library, "02 - Kicks");
    edited.library.remove_samples(&HashSet::from([kick])).unwrap();
    import(&mut edited.library, vec![edited.kit.join(KICK)], ImportMode::Reference);
    let kick = sample(&edited.library, "Kick - Ghost @someproducer.wav");
    let mut structure = edited.library.structure().unwrap().clone();
    structure.place([kick], Some(kicks));
    edited.library.set_structure(structure).unwrap();
    edited.save();
    let before = snapshot(&edited.outer);

    edited.library.set_trim(kick, Some(Trim::from_seconds(0.01, 0.04))).unwrap();
    let state = kit_edit::snapshot(&edited.library).unwrap();
    let changes = kit_edit::compare(&state).unwrap();
    assert!(changes.blocked(), "{:?}", changes.findings);
    let result = kit_edit::run(&state, &changes, &never(), |_, _, _| {});
    assert!(matches!(result, Err(KitError::Refused(_))));
    assert_eq!(differences(&before, &snapshot(&edited.outer)), [""; 0]);

    // As a copy it works, and the project keeps the full sample.
    edited.library.remove_samples(&HashSet::from([kick])).unwrap();
    import(&mut edited.library, vec![edited.kit.join(KICK)], ImportMode::Copy);
    let kick = sample(&edited.library, "Kick - Ghost @someproducer.wav");
    let mut structure = edited.library.structure().unwrap().clone();
    structure.place([kick], Some(kicks));
    edited.library.set_structure(structure).unwrap();
    edited.library.set_trim(kick, Some(Trim::from_seconds(0.01, 0.04))).unwrap();
    edited.save();
    assert!((seconds(&edited.kit.join(KICK)) - 0.03).abs() < 0.001);
    let own = edited.library.path_of(edited.library.sample(kick).unwrap());
    assert_eq!(fs::read(own).unwrap(), contents(&before, &edited.path(KICK)));
}

#[test]
fn a_sample_can_get_a_trim_a_name_and_a_folder_at_once() {
    let mut edited = Edited::new();
    let before = snapshot(&edited.outer);
    let ghost = sample(&edited.library, "Kick - Ghost @someproducer.wav");
    let neon = sample(&edited.library, "Kick - Neon @someproducer.wav");
    let hats = folder(&edited.library, "04 - Hats");
    let mut structure = edited.library.structure().unwrap().clone();
    structure.place([ghost, neon], Some(hats));
    edited.library.set_structure(structure).unwrap();
    edited.library.set_trim(ghost, Some(Trim::up_to(30_000))).unwrap();
    assert_eq!(kit_edit::pending(&edited.library), 2);
    let new = "04 - Hats/Kick - Ghost @someproducer.wav";
    assert_eq!(
        lines(&compare(&edited.library)),
        [
            format!("Change {KICK} > {new}"),
            "Move 02 - Kicks/Kick - Neon @someproducer.wav > 04 - Hats/Kick - Neon @someproducer.wav"
                .to_owned(),
        ]
    );
    let backup = snapshot(&edited.save().backup.unwrap());
    assert_eq!(backup[&edited.path(KICK)], before[&edited.path(KICK)]);
    assert!(!edited.kit.join(KICK).exists());
    assert!((seconds(&edited.kit.join(new)) - 0.03).abs() < 0.001);
    assert_eq!(kit_edit::pending(&edited.library), 0);
    assert_eq!(lines(&compare(&edited.library)), [""; 0]);
}
