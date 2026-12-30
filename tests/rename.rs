//! Renames real files in real projects.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use essentialkit::{
    core::{
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::{Library, LibraryError, NameSource, Naming, RenameReport},
        rename_plan::{self, Choice, DiskNames, Plan, Request, Row, Scope, Status},
        renamer,
        same_name::{self, Numbering},
    },
    database::models::Sample,
};

struct Setup {
    dir: tempfile::TempDir,
    library: Library,
    naming: Naming,
    choices: HashMap<i64, Choice>,
    originals: bool,
}

impl Setup {
    /// Imports files that each hold their own name, so they can be told apart.
    fn new(mode: ImportMode, files: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let kit = dir.path().join("Kit");
        let tone = fs::read("tests/fixtures/tone.wav").unwrap();
        for file in files {
            let path = kit.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            // Trailing bytes after the audio are ignored by players.
            fs::write(path, [&tone, file.as_bytes()].concat()).unwrap();
        }
        let names = essentialkit::config::Settings::default().default_categories;
        let library = Library::create(dir.path(), "Project", &names).unwrap();
        let naming = Naming::default();
        let mut setup = Self { dir, library, naming, choices: HashMap::new(), originals: false };
        assert_eq!(setup.import(mode), files.len());
        setup
    }

    fn kit(&self) -> PathBuf {
        self.dir.path().join("Kit")
    }

    /// Returns how many samples were new.
    fn import(&mut self, mode: ImportMode) -> usize {
        let request = ImportRequest {
            sources: vec![self.kit()],
            mode,
            keep_folders: true,
            project_folder: self.library.folder().to_path_buf(),
            known: self.library.source_keys(),
        };
        let job = ImportJob::start(request, || {}).unwrap();
        let mut added = 0;
        for event in &job.events {
            if let ImportEvent::Samples(samples) = event {
                added += self.library.add_samples(samples, true).unwrap();
            }
        }
        added
    }

    fn plan(&self, scope: Scope) -> Plan {
        let folders = rename_plan::folders(&self.library, &scope, self.originals);
        rename_plan::build(&Request {
            library: &self.library,
            naming: &self.naming,
            scope: &scope,
            choices: &self.choices,
            rename_originals: self.originals,
            disk: &DiskNames::read(&folders),
        })
    }

    fn apply(&mut self, plan: &Plan) -> RenameReport {
        let work = self.library.begin_rename(plan.changes(), None).unwrap();
        let outcomes = renamer::run(&work, |_| ());
        self.library.finish_rename(work.batch, outcomes).unwrap()
    }

    fn undo(&mut self, batch: i64) -> (RenameReport, usize) {
        let (changes, left) = self.library.undo_changes(batch).unwrap();
        let work = self.library.begin_rename(changes, Some(batch)).unwrap();
        let outcomes = renamer::run(&work, |_| ());
        (self.library.finish_rename(work.batch, outcomes).unwrap(), left)
    }

    fn id(&self, original: &str) -> i64 {
        self.sample(original).id
    }

    fn sample(&self, original: &str) -> &Sample {
        self.library.samples().iter().find(|sample| sample.original_name == original).unwrap()
    }

    /// Current names, by original name.
    fn names(&self) -> Vec<(&str, &str)> {
        let mut names: Vec<_> = self
            .library
            .samples()
            .iter()
            .map(|sample| (sample.original_name.as_str(), sample.info.name.as_str()))
            .collect();
        names.sort_unstable();
        names
    }

    /// Every sample's file is where the project says, and is the right one.
    fn check_files(&self) {
        for sample in self.library.samples() {
            let path = self.library.path_of(sample);
            let contents = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            let text = String::from_utf8_lossy(&contents);
            assert!(text.ends_with(&sample.original_name), "{} is another file", path.display());
        }
    }
}

fn row<'a>(plan: &'a Plan, source: &str) -> &'a Row {
    plan.rows.iter().find(|row| row.source == source).unwrap()
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = walkdir::WalkDir::new(folder)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

const EXAMPLES: [&str; 6] = [
    "Clap 1.wav",
    "Clap 23.wav",
    "Deep 808 Bass.wav",
    "Diddy Clap Amazing.wav",
    "Hard Snare 03.wav",
    "KICK_7.WAV",
];
const EXPECTED: [&str; 6] = [
    "CLAP - ONE.wav",
    "CLAP - TWENTY THREE.wav",
    "808 - DEEP.wav",
    "CLAP - DIDDY.wav",
    "SNARE - HARD THREE.wav",
    "KICK - SEVEN.WAV",
];

#[test]
fn copies_are_renamed_undone_and_redone() {
    let mut setup = Setup::new(ImportMode::Copy, &EXAMPLES);
    let plan = setup.plan(Scope::All);
    assert_eq!(plan.count(Status::Valid), 6, "{plan:?}");
    let report = setup.apply(&plan);
    assert_eq!((report.renamed, report.failed.len()), (6, 0), "{report:?}");
    let expected: Vec<_> = EXAMPLES.into_iter().zip(EXPECTED).collect();
    assert_eq!(setup.names(), expected);
    setup.check_files();
    let samples = setup.library.samples_dir();
    assert_eq!(files_in(&samples).len(), 6);
    assert!(files_in(&samples).contains(&"CLAP - DIDDY.wav".to_owned()));
    assert_eq!(files_in(&setup.kit()), EXAMPLES, "originals keep their names");

    // Again: nothing to do, because it starts from the original names.
    assert_eq!(setup.plan(Scope::All).count(Status::Unchanged), 6);

    let batch = setup.library.last_rename().unwrap().id;
    let (report, left) = setup.undo(batch);
    assert_eq!((report.renamed, left), (6, 0));
    assert!(setup.names().iter().all(|(original, now)| original == now));
    assert_eq!(files_in(&samples), EXAMPLES);
    setup.check_files();
    assert!(setup.library.is_undone(batch));
    assert!(setup.library.last_rename().is_none());

    // Undoing the undo brings the new names back, also after a restart.
    let undo = setup.library.renames()[0].id;
    let file = setup.library.file();
    let folder = setup.dir.path().join("Other");
    setup.library = Library::create(&folder, "x", &[]).unwrap();
    setup.library = Library::open(&file).unwrap();
    setup.undo(undo);
    assert_eq!(setup.names(), expected);
    assert!(!setup.library.is_undone(batch));
    assert_eq!(setup.library.renames().len(), 3);
    setup.check_files();
}

#[test]
fn originals_are_renamed_only_when_asked() {
    let mut setup = Setup::new(ImportMode::Reference, &EXAMPLES);
    let plan = setup.plan(Scope::All);
    setup.apply(&plan);
    assert_eq!(setup.names()[0].1, "CLAP - ONE.wav");
    assert_eq!(files_in(&setup.kit()), EXAMPLES);
    setup.check_files();

    // The names in the project are right already, the files are not.
    setup.originals = true;
    let plan = setup.plan(Scope::All);
    assert_eq!(plan.count(Status::Valid), 6, "{plan:?}");
    setup.apply(&plan);
    let mut expected = EXPECTED.to_vec();
    expected.sort_unstable();
    assert_eq!(files_in(&setup.kit()), expected);
    setup.check_files();
    assert_eq!(setup.import(ImportMode::Reference), 0, "renamed files are still known");

    let batch = setup.library.last_rename().unwrap().id;
    setup.undo(batch);
    assert_eq!(files_in(&setup.kit()), EXAMPLES);
    assert_eq!(setup.import(ImportMode::Reference), 0);
    setup.check_files();
}

#[test]
fn problems_are_flagged_and_left_out() {
    let files = [
        "Fat Clap a.wav",
        "Fat Clap b.wav",
        "Clap.wav",
        "Clap 1 2.wav",
        "Dry Clap.wav",
        "Wet Clap.wav",
        "Tight Snare.wav",
        "---.wav",
    ];
    let mut setup = Setup::new(ImportMode::Copy, &files);
    let plan = setup.plan(Scope::All);
    for (name, status) in [
        ("Fat Clap a.wav", Status::Duplicate),
        ("Fat Clap b.wav", Status::Duplicate),
        ("Clap.wav", Status::Review),
        ("Clap 1 2.wav", Status::Review),
        ("Dry Clap.wav", Status::Valid),
        ("---.wav", Status::Empty),
    ] {
        let row = row(&plan, name);
        assert_eq!(row.status, status, "{row:?}");
        assert_eq!(row.change.is_some(), status == Status::Valid, "{row:?}");
        assert_eq!(row.note.is_empty(), status == Status::Valid, "{row:?}");
    }

    // Decisions by hand.
    let choose = |name: Option<&str>, included| Choice { name: name.map(str::to_owned), included };
    let id = |name| setup.id(name);
    setup.choices = HashMap::from([
        (id("Fat Clap b.wav"), choose(None, Some(false))),
        (id("Clap.wav"), choose(None, Some(true))),
        (id("Dry Clap.wav"), choose(Some("clap - fat.wav"), None)),
        (id("Wet Clap.wav"), choose(Some("What?.wav"), None)),
        (id("Tight Snare.wav"), choose(Some("  "), None)),
        (id("Clap 1 2.wav"), choose(Some("No extension"), None)),
        (id("---.wav"), choose(Some("DASHES.wav"), None)),
    ]);
    let plan = setup.plan(Scope::All);
    for (name, status, changes) in [
        // Names that differ only in case are the same to Windows.
        ("Fat Clap a.wav", Status::Duplicate, false),
        ("Fat Clap b.wav", Status::Valid, false),
        ("Clap.wav", Status::Review, true),
        ("Dry Clap.wav", Status::Duplicate, false),
        ("Wet Clap.wav", Status::Invalid, false),
        ("Tight Snare.wav", Status::Empty, false),
        ("Clap 1 2.wav", Status::Invalid, false),
        ("---.wav", Status::Valid, true),
    ] {
        let row = row(&plan, name);
        assert_eq!((row.status, row.change.is_some()), (status, changes), "{row:?}");
    }
    setup.apply(&plan);
    assert_eq!(setup.sample("Clap.wav").info.name, "CLAP.wav");
    setup.check_files();
}

#[test]
fn names_that_stay_in_use_stop_others_in_turn() {
    let mut setup = Setup::new(ImportMode::Copy, &["Clap 1.wav", "Clap 2.wav", "Clap 3.wav"]);
    let typed = |name: &str| Choice { name: Some(name.to_owned()), included: None };
    setup.choices = HashMap::from([
        (setup.id("Clap 1.wav"), typed("Clap 2.wav")),
        (setup.id("Clap 2.wav"), typed("Clap 3.wav")),
        (setup.id("Clap 3.wav"), typed("Clap 1.wav")),
    ]);
    let plan = setup.plan(Scope::All);
    assert_eq!(plan.changes().len(), 3, "a full circle is fine: {plan:?}");
    // With the last one staying, no other can move.
    let last = setup.id("Clap 3.wav");
    setup.choices.get_mut(&last).unwrap().included = Some(false);
    let stuck = setup.plan(Scope::All);
    assert_eq!(stuck.changes(), []);
    assert_eq!(stuck.count(Status::Conflict), 2);

    setup.apply(&plan);
    assert_eq!(
        setup.names(),
        [("Clap 1.wav", "Clap 2.wav"), ("Clap 2.wav", "Clap 3.wav"), ("Clap 3.wav", "Clap 1.wav")]
    );
    setup.check_files();
    let batch = setup.library.last_rename().unwrap().id;
    setup.undo(batch);
    setup.check_files();
}

#[test]
fn files_from_elsewhere_are_never_overwritten() {
    let mut setup = Setup::new(ImportMode::Reference, &["Clap 1.wav", "Clap 2.wav"]);
    setup.originals = true;
    fs::write(setup.kit().join("clap - one.WAV"), "mine").unwrap();
    let plan = setup.plan(Scope::All);
    assert_eq!(row(&plan, "Clap 1.wav").status, Status::Conflict);
    assert_eq!(row(&plan, "Clap 2.wav").status, Status::Valid);

    // One that shows up after the preview, and one that disappears.
    let mut setup = Setup::new(ImportMode::Reference, &["Clap 1.wav", "Clap 2.wav", "Clap 3.wav"]);
    setup.originals = true;
    let plan = setup.plan(Scope::All);
    let intruder = setup.kit().join("CLAP - ONE.wav");
    fs::write(&intruder, "mine").unwrap();
    fs::remove_file(setup.kit().join("Clap 3.wav")).unwrap();
    let report = setup.apply(&plan);
    assert_eq!((report.renamed, report.failed.len()), (1, 2), "{report:?}");
    assert_eq!(fs::read_to_string(&intruder).unwrap(), "mine");
    assert_eq!(setup.sample("Clap 1.wav").info.name, "Clap 1.wav");
    assert!(setup.kit().join("Clap 1.wav").is_file());
    assert_eq!(setup.library.renames()[0].renamed, 1);

    let missing = HashSet::from([setup.id("Clap 3.wav")]);
    setup.library.set_missing(missing);
    assert_eq!(row(&setup.plan(Scope::All), "Clap 3.wav").status, Status::Invalid);
}

#[test]
fn repeated_names_are_numbered_and_stay_put() {
    let files = ["A/Fat Clap a.wav", "A/Fat Clap b.wav", "B/Fat Clap c.wav", "B/Clap 1.wav"];
    let mut setup = Setup::new(ImportMode::Copy, &files);
    setup.naming.number_repeats = true;
    let plan = setup.plan(Scope::All);
    setup.apply(&plan);
    let expected = [
        ("Clap 1.wav", "CLAP - ONE.wav"),
        ("Fat Clap a.wav", "CLAP - FAT.wav"),
        ("Fat Clap b.wav", "CLAP - FAT TWO.wav"),
        ("Fat Clap c.wav", "CLAP - FAT THREE.wav"),
    ];
    assert_eq!(setup.names(), expected);
    let again = setup.plan(Scope::All);
    assert_eq!(again.count(Status::Unchanged), 4, "{again:?}");

    // A part of them, with the rest staying.
    let only = Scope::Folder("Kit/B".to_owned());
    assert_eq!(setup.plan(only).count(Status::Unchanged), 2);
    // From the current names, "FAT TWO" is two words and a repeat again.
    setup.naming.source = NameSource::Current;
    let plan = setup.plan(Scope::All);
    setup.apply(&plan);
    setup.check_files();
}

#[test]
fn scopes_pick_the_right_samples() {
    let files = ["A/Clap 1.wav", "A/Deep/Kick 1.wav", "AB/Clap 2.wav", "Clap 3.wav"];
    let setup = Setup::new(ImportMode::Reference, &files);
    let sources = |scope| -> Vec<String> {
        setup.plan(scope).rows.into_iter().map(|row| row.source).collect()
    };
    assert_eq!(sources(Scope::All), ["Kick 1.wav", "Clap 1.wav", "Clap 2.wav", "Clap 3.wav"]);
    assert_eq!(sources(Scope::Folder("Kit/A".into())), ["Kick 1.wav", "Clap 1.wav"]);
    let claps = setup.sample("Clap 1.wav").category;
    assert_eq!(sources(Scope::Category(claps)).len(), 3);
    assert_eq!(sources(Scope::Samples(HashSet::from([setup.id("Clap 3.wav")]))), ["Clap 3.wav"]);
}

#[test]
fn undo_leaves_later_changes_alone() {
    let mut setup = Setup::new(ImportMode::Copy, &["Clap 1.wav", "Clap 2.wav", "Clap 3.wav"]);
    let plan = setup.plan(Scope::All);
    setup.apply(&plan);
    let first = setup.library.last_rename().unwrap().id;
    let id = setup.id("Clap 1.wav");
    setup.choices.insert(id, Choice { name: Some("Mine.wav".into()), included: None });
    let plan = setup.plan(Scope::Samples(HashSet::from([id])));
    setup.apply(&plan);
    let gone = setup.id("Clap 2.wav");
    setup.library.remove_samples(&HashSet::from([gone])).unwrap();

    let (report, left) = setup.undo(first);
    assert_eq!((report.renamed, left), (1, 2));
    assert_eq!(setup.names(), [("Clap 1.wav", "Mine.wav"), ("Clap 3.wav", "Clap 3.wav")]);
    setup.check_files();
}

#[test]
fn a_rename_cut_off_by_a_crash_is_finished_on_opening() {
    // Stopped before the first file, and after the last one but before the
    // project file knew about it.
    for files_done in [false, true] {
        let mut setup = Setup::new(ImportMode::Copy, &EXAMPLES);
        let plan = setup.plan(Scope::All);
        let work = setup.library.begin_rename(plan.changes(), None).unwrap();
        if files_done {
            renamer::run(&work, |_| ());
        }
        assert!(matches!(
            setup.library.begin_rename(plan.changes(), None),
            Err(LibraryError::RenameUnfinished)
        ));
        let file = setup.library.file();
        let other = setup.dir.path().join("Other");
        setup.library = Library::create(&other, "x", &[]).unwrap();
        setup.library = Library::open(&file).unwrap();
        let report = setup.library.take_recovered().unwrap();
        assert_eq!(report.renamed, if files_done { 6 } else { 0 });
        setup.check_files();
        let plan = setup.plan(Scope::All);
        setup.apply(&plan);
        assert_eq!(setup.sample("Clap 1.wav").info.name, "CLAP - ONE.wav");
        setup.check_files();
        assert!(!setup.library.folder().join("rename-journal.txt").exists());
    }
}

#[test]
fn naming_rules_are_kept_with_the_project() {
    let mut setup = Setup::new(ImportMode::Copy, &["Clap 1.wav"]);
    assert_eq!(setup.library.naming(), None);
    let mut naming = Naming { template_name: "Mine".into(), ..Naming::default() };
    naming.template.rules.truncate(2);
    setup.library.set_naming(naming.clone());
    assert!(setup.library.store_naming(false).unwrap().is_some(), "waits for more changes");
    let file = setup.library.file();
    let other = setup.dir.path().join("Other");
    setup.library = Library::create(&other, "x", &[]).unwrap();
    setup.library = Library::open(&file).unwrap();
    assert_eq!(setup.library.naming(), Some(&naming));
}

/// Many random plans: whatever the preview allows must work completely.
#[test]
fn whatever_the_preview_allows_can_be_done() {
    let mut seed = 7_u32;
    let mut random = move |below: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % below
    };
    let files: Vec<String> =
        (0..12).map(|n| format!("{}/Clap {n}.wav", ["A", "B"][n % 2])).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    let mut setup = Setup::new(ImportMode::Copy, &files);
    let ids: Vec<i64> = setup.library.samples().iter().map(|sample| sample.id).collect();
    for round in 0..150 {
        setup.naming.number_repeats = random(2) == 0;
        setup.choices = ids
            .iter()
            .map(|id| {
                let name = (random(8) > 0).then(|| match random(3) {
                    0 => format!("clap {}.wav", random(12)),
                    1 => format!("CLAP {}.wav", random(12)),
                    _ => format!("Clap {}.wav", random(12)),
                });
                let included = (random(4) == 0).then(|| random(2) == 0);
                (*id, Choice { name, included })
            })
            .collect();
        let plan = setup.plan(Scope::All);
        let changes = plan.changes().len();
        let report = setup.apply(&plan);
        assert_eq!(
            (report.renamed, report.failed.len()),
            (changes, 0),
            "round {round}: {report:?}"
        );
        setup.check_files();
        let names: HashSet<String> =
            setup.library.samples().iter().map(|s| s.info.name.to_lowercase()).collect();
        assert_eq!(names.len(), ids.len(), "round {round}");
        if changes > 0 && random(3) == 0 {
            let batch = setup.library.renames()[0].id;
            let (report, left) = setup.undo(batch);
            assert_eq!((report.renamed, report.failed.len(), left), (changes, 0, 0));
            setup.check_files();
        }
    }
}

fn together(setup: &Setup, scope: &Scope, name: &str, numbering: Numbering) -> Plan {
    let disk = DiskNames::read(&rename_plan::folders(&setup.library, scope, false));
    same_name::plan(&setup.library, scope, name, numbering, &disk).unwrap()
}

#[test]
fn a_category_gets_one_name() {
    // The same names in several folders, as in kits put together from others.
    let files = [
        "A/Clap (1).wav",
        "A/Clap (2).wav",
        "B/Clap (1).wav",
        "B/Clap (10).WAV",
        "B/Clap (9).wav",
        "Kick 1.wav",
    ];
    let mut setup = Setup::new(ImportMode::Copy, &files);
    let claps = Scope::Category(setup.sample("Clap (2).wav").category);
    let plan = together(&setup, &claps, "Open-Hat", Numbering::Brackets);
    let report = setup.apply(&plan);
    assert_eq!((report.renamed, report.failed.len()), (5, 0), "{report:?}");
    let mut names: Vec<_> = setup.names();
    names.sort_by_key(|(_, name)| *name);
    let expected = [
        ("Kick 1.wav", "Kick 1.wav"),
        ("Clap (1).wav", "Open-Hat (1).wav"),
        ("Clap (1).wav", "Open-Hat (2).wav"),
        ("Clap (2).wav", "Open-Hat (3).wav"),
        ("Clap (9).wav", "Open-Hat (4).wav"),
        ("Clap (10).WAV", "Open-Hat (5).WAV"),
    ];
    assert_eq!(names, expected);
    setup.check_files();
    let mut originals: Vec<_> = files.iter().map(|f| f.rsplit('/').next().unwrap()).collect();
    originals.sort_unstable();
    assert_eq!(files_in(&setup.kit()), originals, "originals keep their names");

    // Again: nothing to do. In another style they keep their order.
    let plan = together(&setup, &claps, "Open-Hat.wav", Numbering::Brackets);
    assert_eq!(plan.count(Status::Unchanged), 5, "{plan:?}");
    let plan = together(&setup, &claps, "OPEN-HAT", Numbering::Words);
    setup.apply(&plan);
    assert_eq!(setup.sample("Clap (10).WAV").info.name, "OPEN-HAT FIVE.WAV");
    setup.check_files();
    let plan = together(&setup, &claps, "open-hat", Numbering::Padded);
    setup.apply(&plan);
    assert_eq!(setup.sample("Clap (9).wav").info.name, "open-hat 04.wav");

    for _ in 0..3 {
        let batch = setup.library.last_rename().unwrap().id;
        let (report, left) = setup.undo(batch);
        assert_eq!((report.renamed, left), (5, 0));
        setup.check_files();
    }
    assert!(setup.names().iter().all(|(original, now)| original == now));
}

#[test]
fn samples_added_later_get_the_next_numbers() {
    let files = ["Clap 1.wav", "Clap 2.wav", "Boom.wav"];
    let mut setup = Setup::new(ImportMode::Copy, &files);
    let category = setup.sample("Clap 1.wav").category;
    let claps = Scope::Category(category);
    let plan = together(&setup, &claps, "Snap", Numbering::Plain);
    setup.apply(&plan);
    // "Boom" comes before "Snap" in the alphabet, but was added later.
    let boom = HashSet::from([setup.id("Boom.wav")]);
    setup.library.move_samples(&boom, category).unwrap();
    let plan = together(&setup, &claps, "Snap", Numbering::Plain);
    assert_eq!(plan.changes().len(), 1);
    setup.apply(&plan);
    assert_eq!(setup.sample("Boom.wav").info.name, "Snap 3.wav");
    setup.check_files();
}

#[test]
fn names_that_others_have_are_skipped() {
    let files = ["Clap 1.wav", "Clap 2.wav", "Clap 3.wav", "Kick 1.wav"];
    let mut setup = Setup::new(ImportMode::Copy, &files);
    // One that stays, one of another category in the same folder, and a file that
    // RUMBLE doesn't know.
    let typed = |name: &str| Choice { name: Some(name.to_owned()), included: None };
    setup.choices = HashMap::from([
        (setup.id("Clap 3.wav"), typed("snap 1.wav")),
        (setup.id("Kick 1.wav"), typed("Snap 2.wav")),
    ]);
    let ids = setup.choices.keys().copied().collect();
    let plan = setup.plan(Scope::Samples(ids));
    setup.apply(&plan);
    let unknown = setup.library.path_of(setup.sample("Clap 1.wav")).with_file_name("Snap 3.wav");
    fs::write(&unknown, "mine").unwrap();

    let two = Scope::Samples(HashSet::from([setup.id("Clap 1.wav"), setup.id("Clap 2.wav")]));
    let plan = together(&setup, &two, "Snap", Numbering::Plain);
    let report = setup.apply(&plan);
    assert_eq!((report.renamed, report.failed.len()), (2, 0), "{report:?}");
    assert_eq!(setup.sample("Clap 1.wav").info.name, "Snap 4.wav");
    assert_eq!(setup.sample("Clap 2.wav").info.name, "Snap 5.wav");
    assert_eq!(fs::read_to_string(&unknown).unwrap(), "mine");
    setup.check_files();

    // One alone needs no number.
    let one = Scope::Samples(HashSet::from([setup.id("Clap 1.wav")]));
    let plan = together(&setup, &one, "Alone", Numbering::Plain);
    assert_eq!(plan.rows[0].new_name, "Alone.wav");
    // Problems are explained, and a missing copy is left out.
    let refuse =
        |name| same_name::plan(&setup.library, &two, name, Numbering::Plain, &DiskNames::default());
    assert_eq!(refuse("  ").unwrap_err(), "Type a name.");
    assert!(refuse("What?").unwrap_err().contains('?'));
    setup.library.set_missing(HashSet::from([setup.id("Clap 1.wav")]));
    let plan = together(&setup, &two, "Clap", Numbering::Plain);
    assert_eq!(plan.rows.len(), 1);
}

#[test]
fn original_files_keep_their_names_when_renamed_together() {
    let mut setup = Setup::new(ImportMode::Reference, &["Clap 1.wav", "Clap 2.wav"]);
    let plan = together(&setup, &Scope::All, "Snap", Numbering::Brackets);
    setup.apply(&plan);
    assert_eq!(setup.sample("Clap 2.wav").info.name, "Snap (2).wav");
    assert_eq!(files_in(&setup.kit()), ["Clap 1.wav", "Clap 2.wav"]);
    setup.check_files();
}

/// What E sees after renaming by rules, with 45 as the highest number.
#[test]
fn repeated_numbers_go_on_from_the_highest() {
    let files = ["A/Kick 1.wav", "A/Kick 45.wav", "B/Kick 1.wav", "B/Kick 45.wav", "B/Clap 1.wav"];
    let mut setup = Setup::new(ImportMode::Copy, &files);
    setup.naming.number_repeats = true;
    let plan = setup.plan(Scope::All);
    let mut names: Vec<&str> = plan.rows.iter().map(|row| row.new_name.as_str()).collect();
    names.sort_unstable();
    let expected = [
        "CLAP - ONE.wav",
        "KICK - FORTY FIVE.wav",
        "KICK - FORTY SEVEN.wav",
        "KICK - FORTY SIX.wav",
        "KICK - ONE.wav",
    ];
    assert_eq!(names, expected);
    setup.apply(&plan);
    setup.check_files();
    let again = setup.plan(Scope::All);
    assert_eq!(again.count(Status::Unchanged), 5, "{again:?}");
    // One of them alone keeps its number too.
    let last = |s: &Sample| s.info.name == "KICK - FORTY SEVEN.wav";
    let one = setup.library.samples().iter().find(|s| last(s)).unwrap().id;
    let plan = setup.plan(Scope::Samples(HashSet::from([one])));
    assert_eq!(plan.count(Status::Unchanged), 1, "{plan:?}");
}

#[test]
fn repeats_from_before_get_the_next_numbers() {
    let files = [
        "KICK - ONE.wav",
        "KICK - ONE (TWO).wav",
        "KICK - FIVE.wav",
        "KICK - FIVE (TWO).wav",
        "KICK - FIVE (THREE).wav",
        "KICK - HARD (TWO).wav",
        "KICK - NINETEEN.wav",
        "X/KICK - NINETEEN.wav",
        "SNARE - ONE (TWO).wav",
        "SNARE - FOUR.wav",
    ];
    let mut setup = Setup::new(ImportMode::Copy, &files);
    let disk = DiskNames::read(&rename_plan::folders(&setup.library, &Scope::All, false));
    let plan = same_name::plan_repeats(&setup.library, &Scope::All, &disk).unwrap();
    let mut names: Vec<_> =
        plan.rows.iter().map(|row| (row.source.as_str(), row.new_name.as_str())).collect();
    names.sort_unstable();
    let expected = [
        ("KICK - FIVE (THREE).wav", "KICK - TWENTY TWO.wav"),
        ("KICK - FIVE (TWO).wav", "KICK - TWENTY ONE.wav"),
        ("KICK - NINETEEN.wav", "KICK - TWENTY THREE.wav"),
        ("KICK - ONE (TWO).wav", "KICK - TWENTY.wav"),
        ("SNARE - ONE (TWO).wav", "SNARE - FIVE.wav"),
    ];
    assert_eq!(names, expected);
    let report = setup.apply(&plan);
    assert_eq!((report.renamed, report.failed.len()), (5, 0), "{report:?}");
    setup.check_files();
    assert_eq!(same_name::repeats(&setup.library), [] as [i64; 0]);
}
