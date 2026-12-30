//! One kit through the whole application: folders, images, NFO settings and
//! export, across all the pages that have a part in it.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use eframe::egui::Role;
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        folder_engine::Structure,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::Library,
        module::Module,
    },
    ui::ImageUse,
};

type App = Harness<'static, RumbleApp>;

fn launch(root: &Path, library: Library) -> App {
    let settings = Settings {
        open_project: Some(library.file()),
        last_page: Module::NfoEditor,
        ..Settings::default()
    };
    drop(library);
    let paths = AppPaths::rooted_at(root.join("data"));
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut harness = Harness::builder().with_size([1400.0, 1000.0]).build_ui_state(
        move |ui, app: &mut RumbleApp| {
            if let Some(loaded) = loaded.take() {
                *app = RumbleApp::new(ui.ctx(), paths.clone(), loaded, Output::Silent);
                ui.ctx().request_discard("fonts installed");
                return;
            }
            app.draw(ui);
        },
        blank,
    );
    harness.run_steps(5);
    harness
}

fn wait(harness: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let since = Instant::now();
    while !done(harness) {
        assert!(since.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(10));
        harness.run_steps(1);
    }
    harness.run_steps(3);
}

fn has(harness: &App, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(4);
}

#[test]
fn a_kit_goes_from_samples_to_a_folder_with_its_look() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let source = root.join("source");
    fs::create_dir_all(&source).unwrap();
    for name in ["Kick 1.wav", "Open Hat.wav"] {
        let tone = fs::read("tests/fixtures/tone.wav").unwrap();
        fs::write(source.join(name), [&tone, name.as_bytes()].concat()).unwrap();
    }
    let art = root.join("Fire.png");
    image::RgbImage::from_pixel(300, 80, image::Rgb([240, 90, 20])).save(&art).unwrap();

    let names = ["Kicks".to_owned(), "Hi-Hats".to_owned()];
    let mut library = Library::create(root, "My Kit", &names).unwrap();
    let request = ImportRequest {
        sources: vec![source.clone()],
        mode: ImportMode::Reference,
        keep_folders: false,
        project_folder: library.folder().to_path_buf(),
        known: library.source_keys(),
    };
    for event in &ImportJob::start(request, || {}).unwrap().events {
        if let ImportEvent::Samples(samples) = event {
            library.add_samples(samples, true).unwrap();
        }
    }
    let mut kit = Structure::new("MY DRUMKIT".to_owned());
    let kicks = kit.add(None, "Kicks").unwrap();
    let hats = kit.add(None, "Hats").unwrap();
    let open = kit.add(Some(hats), "Open").unwrap();
    for (category, folder) in library.categories().iter().zip([kicks, open]) {
        kit.assign(category.id, Some(folder));
    }
    library.set_structure(kit).unwrap();
    let mut harness = launch(root, library);

    // In the NFO Editor: a color, and an image from a file.
    click(&mut harness, "Open, no settings");
    click(&mut harness, "Orange");
    let ctx = harness.ctx.clone();
    harness.state_mut().add_images(vec![art.clone()], ImageUse::Folder(Some(open)), &ctx);
    wait(&mut harness, "the image is not shown", |app| has(app, "images/open.png"));
    click(&mut harness, "Open");
    // The picture itself is read on another thread.
    std::thread::sleep(Duration::from_millis(200));
    harness.run_steps(5);
    assert!(!has(&harness, "Check before exporting"));

    // The same folder in the Image Manager, where the kit gets the image too.
    click(&mut harness, "Show all images");
    wait(&mut harness, "not there", |app| has(app, "Hats/images/open.png"));
    click(&mut harness, "MY DRUMKIT: No image");
    click(&mut harness, "Image Fire.png");
    click(&mut harness, "Use for this folder");
    assert!(has(&harness, "MY DRUMKIT/images/cover.png"), "Bitmap of the kit");

    harness.state_mut().navigate(Module::ExportStudio);
    wait(&mut harness, "not ready", |app| has(app, "Ready to export"));
    for name in ["images.nfo", "Open.nfo", "cover.png", "open.png"] {
        assert!(has(&harness, name), "{name} is not in the preview");
    }
    click(&mut harness, "Export kit");
    wait(&mut harness, "not exported", |app| has(app, "Kit exported with 2 samples."));

    let kits = root.join("data/kits");
    let read = |name: &str| fs::read(kits.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let cover = b"SortGroup=1\r\nBitmap=images/cover.png\r\n";
    assert_eq!(read("MY DRUMKIT/\u{A0}.nfo"), cover);
    assert_eq!(read("MY DRUMKIT/Hats/Open.nfo"), b"Color=$107AEE\r\n");
    let cover = b"Color=$107AEE\r\nSortGroup=1\r\nBitmap=../images/open.png\r\n";
    assert_eq!(read("MY DRUMKIT/Hats/Open/\u{A0}.nfo"), cover);
    let picture = fs::read(&art).unwrap();
    assert_eq!(read("MY DRUMKIT/images/cover.png"), picture);
    assert_eq!(read("MY DRUMKIT/Hats/images/open.png"), picture);
    for (name, place) in [("Kick 1.wav", "Kicks"), ("Open Hat.wav", "Hats/Open")] {
        let original = fs::read(source.join(name)).unwrap();
        assert_eq!(read(&format!("MY DRUMKIT/{place}/{name}")), original);
    }
    assert!(!kits.join("MY DRUMKIT/Kicks.nfo").exists());

    // Taking the image away in the editor leaves the color and the project's copy.
    harness.state_mut().navigate(Module::NfoEditor);
    harness.run_steps(4);
    click(&mut harness, "Remove image");
    assert!(!has(&harness, "images/open.png"));
    let library = harness.state().library().unwrap();
    assert_eq!(library.image_of(Some(open)), None);
    assert_eq!(library.images().len(), 1);
    assert_eq!(library.nfo(Some(open)).unwrap().text(), "Color=$107AEE\n");
}

/// The look and the folders of one project, saved and used in another one.
#[test]
fn a_kit_template_carries_everything_to_another_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let art = root.join("Fire.png");
    image::RgbImage::from_pixel(30, 8, image::Rgb([240, 90, 20])).save(&art).unwrap();
    let names = ["Kicks".to_owned()];
    let mut library = Library::create(root, "First", &names).unwrap();
    let mut kit = Structure::new("FIRST".to_owned());
    let kicks = kit.add(None, "Kicks").unwrap();
    let hard = kit.add(Some(kicks), "Hard").unwrap();
    kit.assign(library.categories()[0].id, Some(hard));
    library.set_structure(kit).unwrap();
    library.set_nfo(Some(hard), "Color=$107AEE\nMine=1".into());
    let mut harness = launch(root, library);
    let ctx = harness.ctx.clone();
    for folder in [None, Some(hard)] {
        harness.state_mut().add_images(vec![art.clone()], ImageUse::Folder(folder), &ctx);
        wait(&mut harness, "no image", |app| {
            app.state().library().unwrap().image_of(folder).is_some()
        });
    }
    harness.state_mut().navigate(Module::Templates);
    harness.run_steps(3);
    click(&mut harness, "Drumkits and images");
    click(&mut harness, "Save the open project…");
    harness.event(eframe::egui::Event::Text("Fire".to_owned()));
    harness.run_steps(3);
    click(&mut harness, "Save");
    assert!(root.join("data/templates/kits/Fire.toml").is_file());
    drop(harness);
    // The first project is not needed any more.
    fs::remove_dir_all(root.join("First")).unwrap();

    let second = Library::create(root, "Second", &names).unwrap();
    let file = second.file();
    let mut harness = launch(root, second);
    harness.state_mut().navigate(Module::Templates);
    harness.run_steps(3);
    click(&mut harness, "Drumkits and images");
    click(&mut harness, "Use in this project");
    click(&mut harness, "Use template");
    wait(&mut harness, "no images", |app| !app.state().library().unwrap().kit_images().is_empty());
    drop(harness);
    let second = Library::open(&file).unwrap();
    let kit = second.structure().unwrap();
    assert_eq!(kit.kit_name, "Second", "the kit keeps its own name");
    let hard = kit.folders().iter().find(|folder| folder.name == "Hard").unwrap().id;
    assert_eq!(kit.path(hard), ["Kicks", "Hard"]);
    assert_eq!(kit.categories()[&second.categories()[0].id], hard);
    assert_eq!(second.nfo(Some(hard)).unwrap().text(), "Color=$107AEE\nMine=1\n");
    assert_eq!(second.images().len(), 1, "one image for both");
    for folder in [None, Some(hard)] {
        let image = second.image_of(folder).unwrap();
        assert_eq!(fs::read(second.image_path(image)).unwrap(), fs::read(&art).unwrap());
    }
}
