//! Exports real kits to disk, and checks that nothing else changes.

use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use eframe::egui::{Key, Modifiers, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        export_engine::{
            self, Check, Content, Done, ExportError, ExportWork, NfoPlace, Plan, Protected, Target,
        },
        export_kit::{self, ExportOptions, Layout, Names, Request},
        folder_engine::{FolderTemplate, Structure},
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::{CoverRow, Library, RenameReport},
        module::Module,
        naming_engine::Template,
        nfo_engine::{Color, NfoTemplate},
    },
    database::models::NewImage,
};

/// Every file below a folder with its contents.
fn snapshot(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(next) = waiting.pop() {
        for entry in fs::read_dir(next).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                waiting.push(path);
            } else {
                let name = path.strip_prefix(folder).unwrap().to_string_lossy().replace('\\', "/");
                found.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    found
}

struct Setup {
    dir: tempfile::TempDir,
    library: Library,
    options: ExportOptions,
    nfo: Option<NfoTemplate>,
}

const FILES: [(&str, &str); 6] = [
    ("Clap 1.wav", "wav"),
    ("Diddy Clap Amazing.wav", "wav"),
    ("Hard Snare 03.flac", "flac"),
    ("Kick 1.mp3", "mp3"),
    ("Kick 2.ogg", "ogg"),
    ("Hat.aiff", "aiff"),
];

impl Setup {
    fn new(mode: ImportMode) -> Self {
        Self::with(mode, &FILES)
    }

    /// Imports files that each end with their own name, so they can be told apart.
    fn with(mode: ImportMode, files: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source");
        for (name, kind) in files {
            let path = source.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let tone = fs::read(format!("tests/fixtures/tone.{kind}")).unwrap();
            fs::write(path, [&tone, name.as_bytes()].concat()).unwrap();
        }
        let names = Settings::default().default_categories;
        let mut library = Library::create(dir.path(), "My Kit", &names).unwrap();
        let request = ImportRequest {
            sources: vec![source],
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
        assert_eq!(library.samples().len(), files.len());
        let options = ExportOptions::default();
        Self { dir, library, options, nfo: None }
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    fn plan(&self) -> Plan {
        let folders = match &self.options.layout {
            Layout::Template(name) => {
                FolderTemplate::built_in().into_iter().find(|(other, _)| other == name)
            }
            _ => None,
        };
        let naming = matches!(self.options.names, Names::Template(_)).then(Template::default);
        let kit = export_kit::build(&Request {
            library: &self.library,
            options: &self.options,
            folders: folders.as_ref().map(|(_, template)| template),
            naming: naming.as_ref(),
            nfo: self.nfo.as_ref(),
        });
        export_engine::plan(&kit.unwrap())
    }

    fn work_to(&self, destination: PathBuf) -> ExportWork {
        let samples = self.library.samples().iter().map(|sample| self.library.path_of(sample));
        ExportWork {
            plan: self.plan(),
            target: Target { destination, folder: self.options.folder, zip: self.options.zip },
            protected: Protected {
                files: samples.chain([self.library.file()]).collect(),
                project_folder: self.library.folder().to_path_buf(),
            },
            into_existing: false,
            replace: Vec::new(),
            remove: Vec::new(),
        }
    }

    fn work(&self) -> ExportWork {
        self.work_to(self.out())
    }

    fn export(&self) -> Done {
        run(&self.work()).unwrap()
    }

    /// An image in the project, as the Image Manager leaves it.
    fn image(&mut self, name: &str) -> i64 {
        let folder = self.library.folder().join("images");
        fs::create_dir_all(&folder).unwrap();
        image::RgbImage::from_pixel(8, 4, image::Rgb([9, 9, 200])).save(folder.join(name)).unwrap();
        let info = NewImage {
            name: name.to_owned(),
            file: name.to_owned(),
            width: 8,
            height: 4,
            size: 1,
            added_at: 0,
        };
        self.library.add_image(info).unwrap()
    }

    fn sample_id(&self, name: &str) -> i64 {
        self.library.samples().iter().find(|s| s.original_name == name).unwrap().id
    }
}

fn run(work: &ExportWork) -> Result<Done, ExportError> {
    export_engine::run(work, &AtomicBool::new(false), |_, _, _| ())
}

fn check(work: &ExportWork) -> Check {
    export_engine::check(&work.plan, &work.target, &work.protected)
}

/// Agrees to everything, as the user can after the question.
fn agree(mut work: ExportWork) -> ExportWork {
    let check = check(&work);
    work.into_existing = check.folder_exists;
    work.replace = check.existing;
    work.remove = check.outdated;
    work
}

fn names(files: &BTreeMap<String, Vec<u8>>) -> Vec<&str> {
    files.keys().map(String::as_str).collect()
}

#[test]
fn a_kit_is_written_and_the_sources_stay_as_they_are() {
    for mode in [ImportMode::Reference, ImportMode::Copy] {
        let mut setup = Setup::new(mode);
        setup.options.names = Names::Template("RUMBLE default".into());
        let source = snapshot(&setup.dir.path().join("source"));
        let project = snapshot(&setup.library.samples_dir());
        let done = setup.export();
        assert_eq!((done.samples, done.left_out.len(), done.leftover), (6, 0, None));

        let written = snapshot(&setup.out());
        assert_eq!(
            names(&written),
            [
                "My Kit/Claps/CLAP - DIDDY.wav",
                "My Kit/Claps/CLAP - ONE.wav",
                // Nothing is left of "Hat", so it keeps its name.
                "My Kit/Hi-Hats/Hat.aiff",
                "My Kit/Kicks/KICK - ONE.mp3",
                "My Kit/Kicks/KICK - TWO.ogg",
                "My Kit/Snares/SNARE - HARD THREE.flac",
            ]
        );
        // Byte for byte, so the format can't have changed.
        assert_eq!(written["My Kit/Claps/CLAP - DIDDY.wav"], source["Diddy Clap Amazing.wav"]);
        assert_eq!(written["My Kit/Kicks/KICK - ONE.mp3"], source["Kick 1.mp3"]);
        assert_eq!(snapshot(&setup.dir.path().join("source")), source);
        assert_eq!(snapshot(&setup.library.samples_dir()), project);
        assert!(setup.library.samples().iter().all(|s| s.info.name == s.original_name));
    }
}

#[test]
fn folders_and_categories_can_be_chosen() {
    let mut setup = Setup::new(ImportMode::Reference);
    let kicks = setup.library.sample(setup.sample_id("Kick 1.mp3")).unwrap().category;
    setup.options.skipped_categories = HashSet::from([kicks]);
    setup.options.layout = Layout::Template("One-shots and loops".into());
    setup.options.kit_name = Some("Other".into());
    let paths: Vec<String> = setup.plan().entries.into_iter().map(|entry| entry.path).collect();
    assert_eq!(
        paths,
        [
            "Other",
            "Other/One-Shots",
            "Other/One-Shots/Snares",
            "Other/One-Shots/Snares/Hard Snare 03.flac",
            "Other/One-Shots/Claps",
            "Other/One-Shots/Claps/Clap 1.wav",
            "Other/One-Shots/Claps/Diddy Clap Amazing.wav",
            "Other/One-Shots/Hi-Hats",
            "Other/One-Shots/Hi-Hats/Hat.aiff",
        ]
    );
    setup.options.empty_folders = true;
    assert!(setup.plan().entries.iter().any(|entry| entry.path == "Other/Loops"));

    // The Folder Builder's own structure, with a sample placed by hand and one left out.
    let categories = setup.library.categories().to_vec();
    let mut structure = essentialkit::core::folder_engine::Structure::from_categories(
        "Built".to_owned(),
        &categories,
    );
    let special = structure.add(None, "Special").unwrap();
    structure.place([setup.sample_id("Clap 1.wav")], Some(special));
    structure.place([setup.sample_id("Hat.aiff")], None);
    setup.library.set_structure(structure).unwrap();
    setup.options = ExportOptions::default();
    let plan = setup.plan();
    assert_eq!(plan.kit_name, "Built");
    assert!(plan.entries.iter().any(|entry| entry.path == "Built/Special/Clap 1.wav"));
    assert_eq!(plan.samples(), 5);
    assert!(plan.findings.iter().any(|finding| finding.text.contains("1 sample is in no folder")));
}

#[test]
fn a_zip_holds_the_same_files() {
    let mut setup = Setup::new(ImportMode::Reference);
    setup.library.set_nfo(None, "Color=$1047EE".into());
    setup.options.zip = true;
    let done = setup.export();
    let mut written = snapshot(&setup.out());
    written.remove("My Kit.zip").unwrap();
    assert_eq!(written["My Kit.nfo"], b"Color=$1047EE\r\n");

    let mut zip = zip::ZipArchive::new(fs::File::open(done.zip.unwrap()).unwrap()).unwrap();
    let mut packed = BTreeMap::new();
    for index in 0..zip.len() {
        let mut file = zip.by_index(index).unwrap();
        assert!(file.last_modified().unwrap().year() > 2000);
        if !file.is_dir() {
            let name = file.name().unwrap().into_owned();
            let mut contents = Vec::new();
            file.read_to_end(&mut contents).unwrap();
            packed.insert(name, contents);
        }
    }
    assert_eq!(packed, written);

    // Only a ZIP, from the original files.
    setup.options.folder = false;
    let done = run(&setup.work_to(setup.dir.path().join("zips"))).unwrap();
    assert_eq!(done.folder, None);
    assert_eq!(names(&snapshot(&setup.dir.path().join("zips"))), ["My Kit.zip"]);
}

#[test]
fn nfo_files_and_images_go_along() {
    let mut setup = Setup::new(ImportMode::Reference);
    let categories = setup.library.categories().to_vec();
    let mut structure = Structure::from_categories("Built".to_owned(), &categories);
    let id = |name: &str| structure.folders().iter().find(|f| f.name == name).unwrap().id;
    let (kicks, hats, loops) = (id("Kicks"), id("Hi-Hats"), id("Loops"));
    let hat = categories.iter().find(|category| category.name == "Hi-Hats").unwrap().id;
    let closed = structure.add(Some(hats), "Closed").unwrap();
    structure.assign(hat, Some(closed));
    setup.library.set_structure(structure).unwrap();
    let art = setup.image("art.png");
    for folder in [None, Some(kicks), Some(closed), Some(loops)] {
        setup.library.set_image(folder, Some(art)).unwrap();
    }
    setup.library.set_nfo(Some(kicks), "Mine=1\nColor=$1047EE\nTip=Café".into());

    // On folders inside, which FL Studio shows once the outer one is opened.
    let plan = setup.plan();
    assert_eq!(plan.findings, []);
    assert_eq!(nfo(&plan, "Built/\u{A0}.nfo"), "SortGroup=1\r\nBitmap=images/cover.png\r\n");
    assert_eq!(nfo(&plan, "Built/Kicks.nfo"), "Mine=1\r\nColor=$1047EE\r\nTip=Café\r\n");
    // The row has no name to see, and the color of its folder.
    let bitmap = "Color=$1047EE\r\nSortGroup=1\r\nBitmap=../images/kicks.png\r\n";
    assert_eq!(nfo(&plan, "Built/Kicks/\u{A0}.nfo"), bitmap);
    let row = CoverRow { color: Some(Color::new(1, 2, 3)), named: true, group: Some(4) };
    setup.library.set_cover_rows(&[(Some(kicks), row)]).unwrap();
    let bitmap = "Color=$030201\r\nSortGroup=4\r\nBitmap=../images/kicks.png\r\n";
    assert_eq!(nfo(&setup.plan(), "Built/Kicks/Cover.nfo"), bitmap);
    let bitmap = "SortGroup=1\r\nBitmap=../images/closed.png\r\n";
    assert_eq!(nfo(&plan, "Built/Hi-Hats/Closed/\u{A0}.nfo"), bitmap);
    assert_eq!(nfo(&plan, "Built/images.nfo"), "Visible=False\r\n");
    assert!(!plan.entries.iter().any(|entry| entry.path == "Built.nfo"));
    setup.options.nfo_place = NfoPlace::Inside;
    let plan = setup.plan();
    assert_eq!(plan.findings, [], "every reference leads to an image");
    assert!(
        nfo(&plan, "Built/Kicks/Cover/Cover.nfo").ends_with("Bitmap=../../images/kicks.png\r\n")
    );
    setup.options.nfo_place = NfoPlace::Beside;
    setup.options.images_inside = false;

    let work = setup.work();
    assert_eq!(work.plan.findings, []);
    assert_eq!(check(&work).findings, []);
    run(&work).unwrap();
    let written = snapshot(&setup.out());
    let text = |name: &str| String::from_utf8(written[name].clone()).unwrap();
    assert_eq!(text("Built.nfo"), "Bitmap=Built/images/cover.png\r\n");
    assert_eq!(
        text("Built/Kicks.nfo"),
        "Mine=1\r\nColor=$1047EE\r\nTip=Café\r\nBitmap=images/kicks.png\r\n"
    );
    assert_eq!(text("Built/Hi-Hats/Closed.nfo"), "Bitmap=images/closed.png\r\n");
    let picture = fs::read(setup.library.folder().join("images/art.png")).unwrap();
    for name in ["images/cover.png", "images/kicks.png", "Hi-Hats/images/closed.png"] {
        assert_eq!(written[&format!("Built/{name}")], picture, "{name}");
    }
    assert!(!written.contains_key("Built/Hi-Hats.nfo"), "nothing is set for it");
    // There are no loops, so their folder is left out with all that belongs to it.
    assert!(!names(&written).iter().any(|name| name.to_lowercase().contains("loops")));

    // The kit's own name in the export is part of the path.
    setup.options.kit_name = Some("Other".to_owned());
    setup.options.nfo_place = NfoPlace::Inside;
    let plan = setup.plan();
    assert_eq!(plan.findings, [], "every reference leads to an image");
    assert_eq!(nfo(&plan, "Other/Other.nfo"), "Bitmap=images/cover.png\r\n");
    assert!(nfo(&plan, "Other/Kicks/Kicks.nfo").ends_with("Bitmap=../images/kicks.png\r\n"));
    setup.options.nfo_place = NfoPlace::Beside;
    assert_eq!(nfo(&setup.plan(), "Other.nfo"), "Bitmap=Other/images/cover.png\r\n");

    setup.options.images = false;
    let plan = setup.plan();
    assert_eq!(plan.findings, [], "no reference to an image that is not there");
    assert!(!plan.entries.iter().any(|entry| entry.path.contains("images")));
    let files = plan.entries.iter().filter(|entry| matches!(entry.content, Content::Nfo(_)));
    assert_eq!(files.count(), 1, "no empty files");
    setup.options.images = true;

    let copy = setup.library.folder().join("images/art.png");
    fs::write(&copy, "broken").unwrap();
    let findings = check(&setup.work()).findings;
    assert!(findings.iter().any(|f| !f.blocks && f.text.contains("may not show")), "{findings:?}");
    fs::remove_file(&copy).unwrap();
    assert!(check(&setup.work()).findings.iter().any(|finding| finding.blocks));
}

#[test]
fn an_nfo_template_goes_over_every_folder() {
    let mut setup = Setup::new(ImportMode::Reference);
    let categories = setup.library.categories().to_vec();
    let structure = Structure::from_categories("Built".to_owned(), &categories);
    let kicks = structure.folders().iter().find(|folder| folder.name == "Kicks").unwrap().id;
    setup.library.set_structure(structure).unwrap();
    setup.library.set_nfo(Some(kicks), "SortGroup=4\nTip=old".into());
    setup.nfo = Some(NfoTemplate { text: "Tip=me | {FOLDER}\nColor=red".into() });
    let plan = setup.plan();
    assert_eq!(nfo(&plan, "Built/Kicks.nfo"), "Color=red\r\nSortGroup=4\r\nTip=me | KICKS\r\n");
    assert_eq!(nfo(&plan, "Built/Claps.nfo"), "Color=red\r\nTip=me | CLAPS\r\n");
    assert!(plan.findings.iter().any(|f| f.about == "Claps.nfo" && f.text.contains("not a color")));
    assert_eq!(setup.library.nfo(Some(kicks)).unwrap().text(), "SortGroup=4\nTip=old");

    // Folders from a template of folders get it too.
    setup.options.layout = Layout::Categories;
    assert!(nfo(&setup.plan(), "Built/Snares.nfo").contains("SNARES"));
    setup.options.nfo = false;
    assert!(!setup.plan().entries.iter().any(|entry| entry.path.ends_with(".nfo")));
}

fn nfo(plan: &Plan, path: &str) -> String {
    let entry = plan.entries.iter().find(|entry| entry.path == path);
    match &entry.unwrap_or_else(|| panic!("{path} is not in {:#?}", plan.entries)).content {
        Content::Nfo(contents) => String::from_utf8(contents.clone()).unwrap(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn nothing_is_replaced_without_a_yes() {
    let mut setup = Setup::new(ImportMode::Reference);
    setup.options.zip = true;
    setup.library.set_nfo(None, "Tip=new".into());
    setup.export();
    let kit = setup.out().join("My Kit");
    fs::write(kit.join("mine.txt"), "mine").unwrap();
    fs::write(kit.join("Claps/Clap 1.wav"), "old").unwrap();
    fs::write(setup.out().join("My Kit.nfo"), "old").unwrap();
    let before = snapshot(&setup.out());

    let work = setup.work();
    let found = check(&work);
    assert!(found.folder_exists);
    assert_eq!(found.existing.len(), 8, "6 samples, an NFO file and a ZIP");
    assert_eq!(found.free_name.as_deref(), Some("My Kit (2)"));
    assert!(matches!(run(&work), Err(ExportError::Refused(_))));
    // A yes to the folder is not a yes to its files, and one file is not all.
    let partly = ExportWork {
        into_existing: true,
        replace: vec!["My Kit/Claps/Clap 1.wav".into()],
        ..work.clone()
    };
    assert!(matches!(run(&partly), Err(ExportError::Refused(_))));
    assert_eq!(snapshot(&setup.out()), before);

    run(&agree(work)).unwrap();
    let after = snapshot(&setup.out());
    assert_eq!(after["My Kit/mine.txt"], b"mine");
    assert_eq!(after["My Kit.nfo"], b"Tip=new\r\n");
    assert_eq!(
        after["My Kit/Claps/Clap 1.wav"],
        fs::read(setup.dir.path().join("source/Clap 1.wav")).unwrap()
    );
    assert_eq!(after.len(), before.len(), "no temporary files stay behind");
}

/// Another name for the rows above images must not leave the old ones, or FL
/// Studio would show each image twice.
#[test]
fn old_rows_of_images_go_away() {
    let mut setup = Setup::new(ImportMode::Reference);
    let categories = setup.library.categories().to_vec();
    let structure = Structure::from_categories("My Kit".to_owned(), &categories);
    let id = |name: &str| structure.folders().iter().find(|f| f.name == name).unwrap().id;
    let folders = [None, Some(id("Kicks")), Some(id("Claps"))];
    setup.library.set_structure(structure).unwrap();
    let art = setup.image("art.png");
    let rows = |named| folders.map(|id| (id, CoverRow { color: None, named, group: None }));
    for folder in folders {
        setup.library.set_image(folder, Some(art)).unwrap();
    }
    for place in [NfoPlace::Beside, NfoPlace::Inside] {
        setup.options.nfo_place = place;
        let _ = fs::remove_dir_all(setup.out());
        setup.library.set_cover_rows(&rows(true)).unwrap();
        setup.export();
        let kit = setup.out().join("My Kit");
        assert!(kit.join("Kicks/Cover").is_dir());
        // The user put something in this one, so it is theirs now.
        fs::write(kit.join("Claps/Cover/mine.txt"), "mine").unwrap();
        let before = snapshot(&setup.out());

        setup.library.set_cover_rows(&rows(false)).unwrap();
        let work = setup.work();
        let found = check(&work);
        assert_eq!(found.outdated.len(), 4, "a folder and its file, twice: {:?}", found.outdated);
        let kept = ExportWork { remove: Vec::new(), ..agree(work.clone()) };
        run(&kept).unwrap();
        assert!(kit.join("Kicks/Cover").is_dir(), "not without a yes");

        run(&agree(work)).unwrap();
        for gone in ["Cover", "Cover.nfo", "Kicks/Cover", "Kicks/Cover.nfo"] {
            assert!(!kit.join(gone).exists(), "{gone}");
        }
        assert_eq!(fs::read(kit.join("Claps/Cover/mine.txt")).unwrap(), b"mine");
        assert!(kit.join("Kicks/\u{A0}").is_dir());
        let after = snapshot(&setup.out());
        assert_eq!(after.len(), before.len() + 1, "only Claps has both");
        assert_eq!(check(&setup.work()).outdated, [""; 0]);
    }
}

/// Exporting a kit over the folder it was imported from.
#[test]
fn sources_are_never_replaced_even_with_a_yes() {
    let files = [("Claps/Clap 1.wav", "wav"), ("Kicks/Kick 1.wav", "wav")];
    let mut setup = Setup::with(ImportMode::Reference, &files);
    setup.options.kit_name = Some("source".into());
    let source = snapshot(&setup.dir.path().join("source"));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut destinations = vec![setup.dir.path().to_path_buf()];
    #[cfg(unix)]
    {
        let link = setup.dir.path().join("link");
        std::os::unix::fs::symlink(setup.dir.path(), &link).unwrap();
        destinations.push(link);
    }
    for destination in destinations {
        let work = agree(setup.work_to(destination));
        assert_eq!(work.replace.len(), 2);
        assert_eq!(check(&work).findings.iter().filter(|finding| finding.blocks).count(), 2);
        assert!(matches!(run(&work), Err(ExportError::Refused(_))));
        assert_eq!(snapshot(&setup.dir.path().join("source")), source);
    }

    // Leaving a sample out of the kit does not make its file fair game.
    let kicks = setup.library.sample(setup.sample_id("Kick 1.wav")).unwrap().category;
    setup.options.skipped_categories = HashSet::from([kicks]);
    let mut work = setup.work_to(setup.dir.path().to_path_buf());
    for entry in &mut work.plan.entries {
        entry.path = entry.path.replace("Claps", "Kicks").replace("Clap 1", "Kick 1");
    }
    assert!(matches!(run(&agree(work)), Err(ExportError::Refused(_))));

    // Nor is the project folder a place for a kit.
    setup.options = ExportOptions::default();
    let work = agree(setup.work_to(setup.dir.path().to_path_buf()));
    assert!(matches!(run(&work), Err(ExportError::Refused(_))));
    assert_eq!(snapshot(&setup.dir.path().join("source")), source);
}

#[test]
fn a_failed_or_cancelled_export_leaves_no_trace() {
    let mut setup = Setup::new(ImportMode::Reference);
    setup.export();
    fs::write(setup.out().join("My Kit/Claps/Clap 1.wav"), "old").unwrap();
    let before = snapshot(&setup.out());
    setup.options.zip = true;

    let work = agree(setup.work());
    for stop_at in [1, 4, 9] {
        let cancel = AtomicBool::new(false);
        let result = export_engine::run(&work, &cancel, |done, _, _| {
            cancel.store(done >= stop_at, Ordering::Relaxed);
        });
        assert!(matches!(result, Err(ExportError::Cancelled)));
        assert_eq!(snapshot(&setup.out()), before);
    }

    // Something gets in the way after the check, once files are being moved.
    let zip = setup.out().join("My Kit.zip");
    let result = export_engine::run(&work, &AtomicBool::new(false), |done, total, _| {
        if done == total {
            fs::write(&zip, "someone else's").unwrap();
        }
    });
    assert!(matches!(result, Err(ExportError::Refused(_))), "{result:?}");
    assert_eq!(fs::read(&zip).unwrap(), b"someone else's");
    fs::remove_file(&zip).unwrap();
    assert_eq!(snapshot(&setup.out()), before, "old files are back in place");
    assert_eq!(fs::read_dir(setup.out()).unwrap().count(), 1);

    // The same without a kit there: its folders go away again.
    let fresh = setup.dir.path().join("fresh");
    let result = export_engine::run(
        &setup.work_to(fresh.clone()),
        &AtomicBool::new(false),
        |done, total, _| {
            if done == total {
                fs::write(fresh.join("My Kit.zip"), "x").unwrap();
            }
        },
    );
    assert!(result.is_err());
    assert_eq!(fs::read_dir(&fresh).unwrap().count(), 1);
}

#[test]
fn problems_are_found_before_exporting() {
    let mut setup = Setup::new(ImportMode::Reference);
    fs::remove_file(setup.dir.path().join("source/Hat.aiff")).unwrap();
    let work = setup.work();
    let found = check(&work);
    assert_eq!(found.missing.len(), 1);
    assert!(found.findings.iter().all(|finding| !finding.blocks));
    let done = run(&work).unwrap();
    assert_eq!((done.samples, done.left_out), (5, vec!["My Kit/Hi-Hats/Hat.aiff".to_owned()]));

    let blocks = |work: &ExportWork| {
        work.plan.findings.iter().chain(&check(work).findings).any(|finding| finding.blocks)
    };
    assert!(blocks(&setup.work_to("relative".into())));
    assert!(blocks(&setup.work_to(setup.dir.path().join("x".repeat(250)))), "too long");
    let file = setup.dir.path().join("file");
    fs::write(&file, "").unwrap();
    assert!(blocks(&setup.work_to(file)));
    let way = setup.dir.path().join("way");
    fs::create_dir_all(way.join("My Kit/Claps/Clap 1.wav")).unwrap();
    fs::write(way.join("My Kit/Kicks"), "").unwrap();
    let found = check(&setup.work_to(way));
    assert_eq!(found.findings.iter().filter(|finding| finding.blocks).count(), 2);
    setup.options.folder = false;
    assert!(blocks(&setup.work()), "neither folder nor ZIP");
    fs::remove_dir_all(setup.dir.path().join("source")).unwrap();
    setup.options.folder = true;
    assert!(blocks(&setup.work()), "every sample is gone");
}

#[test]
fn renamed_samples_are_exported_under_their_new_name() {
    let mut setup = Setup::with(ImportMode::Reference, &[("Clap 1.wav", "wav")]);
    let change = essentialkit::core::library::NameChange {
        sample: setup.sample_id("Clap 1.wav"),
        name: "CLAP - ONE.wav".to_owned(),
        path: None,
    };
    let work = setup.library.begin_rename(vec![change], None).unwrap();
    let report: RenameReport = setup.library.finish_rename(work.batch, Vec::new()).unwrap();
    assert_eq!(report.renamed, 1);
    setup.export();
    assert_eq!(names(&snapshot(&setup.out())), ["My Kit/Claps/CLAP - ONE.wav"]);
    assert_eq!(names(&snapshot(&setup.dir.path().join("source"))), ["Clap 1.wav"]);
}

type App = Harness<'static, RumbleApp>;

fn launch(root: &Path, project: PathBuf, size: [f32; 2]) -> App {
    let settings = Settings {
        open_project: Some(project),
        last_page: Module::ExportStudio,
        ..Settings::default()
    };
    let paths = AppPaths::rooted_at(root.join("data"));
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut harness = Harness::builder().with_size(size).build_ui_state(
        move |ui, state: &mut RumbleApp| {
            if let Some(loaded) = loaded.take() {
                *state = RumbleApp::new(ui.ctx(), paths.clone(), loaded, Output::Silent);
                ui.ctx().request_discard("fonts installed");
                return;
            }
            state.draw(ui);
        },
        blank,
    );
    wait(&mut harness);
    harness
}

/// Runs frames until the destination is checked and exports are done.
fn wait(harness: &mut App) {
    harness.run_steps(3);
    std::thread::sleep(std::time::Duration::from_millis(350));
    for _ in 0..400 {
        harness.run_steps(1);
        if !harness.state().is_exporting() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    harness.run_steps(4);
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    wait(harness);
}

#[test]
fn a_kit_is_exported_from_the_page() {
    let Setup { dir, library, .. } = Setup::new(ImportMode::Reference);
    let project = library.file();
    drop(library);
    let source = snapshot(&dir.path().join("source"));
    let kits = dir.path().join("data/kits");
    let mut harness = launch(dir.path(), project.clone(), [1280.0, 1000.0]);
    harness.get_by_label("Ready to export");
    harness.get_by_label("Clap 1.wav");
    harness.get_by_label("As a ZIP file").click();
    harness.get_by_label("Kicks (2)").click();
    wait(&mut harness);
    assert!(harness.query_by_label("Kick 1.mp3").is_none());
    click(&mut harness, "Export kit");
    harness.get_by_label("Kit exported with 4 samples.");
    let first = snapshot(&kits);
    assert_eq!(first.len(), 5);
    assert!(first.contains_key("My Kit/Claps/Clap 1.wav") && first.contains_key("My Kit.zip"));

    // Again: asks first, and cancelling changes nothing.
    fs::write(kits.join("My Kit/Claps/Clap 1.wav"), "old").unwrap();
    click(&mut harness, "Export kit");
    harness.get_by_label("“My Kit” is already there");
    click(&mut harness, "Cancel");
    assert_eq!(fs::read(kits.join("My Kit/Claps/Clap 1.wav")).unwrap(), b"old");
    click(&mut harness, "Export kit");
    click(&mut harness, "Name it “My Kit (2)”");
    click(&mut harness, "Export kit");
    assert_eq!(snapshot(&kits.join("My Kit (2)")).len(), 4);
    assert_eq!(fs::read(kits.join("My Kit/Claps/Clap 1.wav")).unwrap(), b"old");
    click(&mut harness, "Export kit");
    click(&mut harness, "Replace 5 files");
    harness.get_by_label("Kit exported with 4 samples.");
    assert_eq!(snapshot(&dir.path().join("source")), source);

    // The choices are kept with the project.
    drop(harness);
    let library = Library::open(&project).unwrap();
    let options = library.export_options();
    assert_eq!(options.kit_name.as_deref(), Some("My Kit (2)"));
    assert!(options.zip && options.skipped_categories.len() == 1);
}

#[test]
fn the_page_works_in_a_narrow_window_and_without_a_project() {
    let Setup { dir, library, .. } = Setup::new(ImportMode::Reference);
    let project = library.file();
    drop(library);
    let mut harness = launch(dir.path(), project, [820.0, 540.0]);
    if harness.query_by_label("Preview").is_some() {
        harness.get_by_label("Preview").click();
        wait(&mut harness);
    }
    harness.get_by_label("Claps");
    assert!(harness.get_by_label("Export kit").rect().right() <= 820.0);
    drop(harness);

    let mut harness = launch(dir.path(), dir.path().join("none/project.rumble"), [1280.0, 800.0]);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num9);
    wait(&mut harness);
    harness.get_by_label("No project is open");
}
