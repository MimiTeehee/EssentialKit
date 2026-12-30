//! Builds kits in the real application shell, and checks what is stored.

use std::{collections::HashSet, fs, path::Path};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        folder_engine::{Folder, Structure},
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::Library,
        module::Module,
    },
};

type App = Harness<'static, RumbleApp>;

const FILES: [&str; 4] = ["Kick 1.wav", "Hat Closed.wav", "Hat Open.wav", "Vox.wav"];

fn project(root: &Path) -> Library {
    let kit = root.join("source");
    fs::create_dir_all(&kit).unwrap();
    for name in FILES {
        fs::copy("tests/fixtures/tone.wav", kit.join(name)).unwrap();
    }
    let names = Settings::default().default_categories;
    let mut library = Library::create(root, "My Kit", &names).unwrap();
    let request = ImportRequest {
        sources: vec![kit],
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
    assert_eq!(library.samples().len(), FILES.len());
    library
}

fn launch(root: &Path, library: Library, page: Module) -> App {
    let mut settings =
        Settings { open_project: Some(library.file()), last_page: page, ..Settings::default() };
    settings.audio.play_on_select = false;
    drop(library);
    let paths = AppPaths::rooted_at(root.join("data"));
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut harness = Harness::builder().with_size([1280.0, 800.0]).build_ui_state(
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

fn library(harness: &App) -> &Library {
    harness.state().library().expect("no project is open")
}

fn kit(harness: &App) -> &Structure {
    library(harness).structure().expect("no folders yet")
}

fn tree(kit: &Structure) -> Vec<String> {
    let line = |(depth, folder): (usize, &Folder)| "-".repeat(depth) + &folder.name;
    kit.walk().into_iter().map(line).collect()
}

/// Path of the folder that a sample goes to.
fn home(library: &Library, name: &str) -> Option<String> {
    let sample = library.samples().iter().find(|sample| sample.info.name == name).unwrap();
    let kit = library.structure().unwrap();
    kit.folder_of(sample).map(|id| kit.path(id).join("/"))
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(4);
}

fn press(harness: &mut App, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(4);
}

fn type_name(harness: &mut App, text: &str) {
    press(harness, Modifiers::COMMAND, Key::A);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(2);
    press(harness, Modifiers::NONE, Key::Enter);
}

/// Drags from the middle of one thing to a height within another.
fn drag(harness: &mut App, from: &str, to: &str, height: f32) {
    let from = harness.get_by_role_and_label(Role::Button, from).rect().center();
    let target = harness.get_by_role_and_label(Role::Button, to).rect();
    let to = Pos2::new(target.center().x, target.top() + target.height() * height);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(from));
    harness.event(button(from, true));
    harness.run_steps(2);
    for step in 1..=4 {
        harness.event(Event::PointerMoved(from + (to - from) * (step as f32 / 4.0)));
        harness.run_steps(1);
    }
    harness.event(button(to, false));
    harness.run_steps(4);
}

#[test]
fn a_structure_is_stored_and_follows_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = project(dir.path());
    let file = library.file();
    assert_eq!(library.structure(), None);
    let names = library.categories().to_vec();
    let mut kit = Structure::from_categories("My Kit".to_owned(), &names);
    let hats = names.iter().find(|category| category.name == "Hi-Hats").unwrap().id;
    let hats_folder = kit.categories()[&hats];
    let open = kit.add(Some(hats_folder), "Open").unwrap();
    // The last one first, so that order and ids differ.
    let last = kit.children(None).last().unwrap().id;
    while kit.nudge(last, false) {}
    let id = |library: &Library, name: &str| {
        library.samples().iter().find(|sample| sample.info.name == name).unwrap().id
    };
    kit.place([id(&library, "Hat Open.wav")], Some(open));
    kit.place([id(&library, "Vox.wav")], None);
    library.set_structure(kit.clone()).unwrap();
    drop(library);

    let mut library = Library::open(&file).unwrap();
    assert_eq!(library.structure(), Some(&kit));
    assert_eq!(home(&library, "Hat Open.wav").as_deref(), Some("Hi-Hats/Open"));
    assert_eq!(home(&library, "Hat Closed.wav").as_deref(), Some("Hi-Hats"));
    assert_eq!(home(&library, "Vox.wav"), None);

    // Another category takes a sample along, unless it was placed by hand.
    let kicks = names.iter().find(|category| category.name == "Kicks").unwrap().id;
    let both = HashSet::from([id(&library, "Hat Closed.wav"), id(&library, "Hat Open.wav")]);
    library.move_samples(&both, kicks).unwrap();
    assert_eq!(home(&library, "Hat Closed.wav").as_deref(), Some("Kicks"));
    assert_eq!(home(&library, "Hat Open.wav").as_deref(), Some("Hi-Hats/Open"));

    // What is deleted elsewhere disappears here, in memory as on disk.
    library.remove_samples(&HashSet::from([id(&library, "Vox.wav")])).unwrap();
    library.delete_category(kicks).unwrap();
    let after = library.structure().unwrap().clone();
    assert_eq!((after.categories().len(), after.placed().len()), (9, 1));
    // An old state can be brought back even so. Its ids are not given out again.
    let mut more = after.clone();
    let extra = more.add(None, "Extra").unwrap();
    library.set_structure(more).unwrap();
    library.set_structure(kit).unwrap();
    assert_eq!(library.structure().unwrap().folders(), after.folders());
    drop(library);
    let mut stored = Library::open(&file).unwrap().structure().unwrap().clone();
    assert_eq!((stored.categories(), stored.placed()), (after.categories(), after.placed()));
    assert!(stored.add(None, "Another").unwrap() > extra);
}

#[test]
fn folders_are_built_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path(), project(dir.path()), Module::FolderBuilder);
    click(&mut harness, "Start empty");
    click(&mut harness, "New folder…");
    type_name(&mut harness, "Drums");
    assert_eq!(tree(kit(&harness)), ["Drums"]);
    // It is selected, so the next one goes inside.
    click(&mut harness, "New folder…");
    type_name(&mut harness, "Kicks");
    click(&mut harness, "My Kit, 0 samples");
    click(&mut harness, "New folder…");
    type_name(&mut harness, "drums");
    assert!(harness.query_by_label_contains("already a folder").is_some());
    type_name(&mut harness, "Hats");
    assert_eq!(tree(kit(&harness)), ["Drums", "-Kicks", "Hats"]);

    // Before, inside, and back out by dropping on the kit.
    drag(&mut harness, "Hats, 0 samples", "Drums, 0 samples", 0.1);
    assert_eq!(tree(kit(&harness)), ["Hats", "Drums", "-Kicks"]);
    drag(&mut harness, "Hats, 0 samples", "Kicks, 0 samples", 0.5);
    assert_eq!(tree(kit(&harness)), ["Drums", "-Kicks", "--Hats"]);
    drag(&mut harness, "Drums, 0 samples", "Hats, 0 samples", 0.5);
    assert_eq!(tree(kit(&harness)), ["Drums", "-Kicks", "--Hats"], "not into itself");
    drag(&mut harness, "Hats, 0 samples", "My Kit, 0 samples", 0.5);
    assert_eq!(tree(kit(&harness)), ["Drums", "-Kicks", "Hats"]);

    click(&mut harness, "Drums, 0 samples");
    press(&mut harness, Modifiers::ALT, Key::ArrowDown);
    assert_eq!(tree(kit(&harness)), ["Hats", "Drums", "-Kicks"]);
    press(&mut harness, Modifiers::NONE, Key::F2);
    type_name(&mut harness, "Percussion");
    press(&mut harness, Modifiers::NONE, Key::Delete);
    click(&mut harness, "Delete folder");
    assert_eq!(tree(kit(&harness)), ["Hats"]);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(tree(kit(&harness)), ["Hats", "Percussion", "-Kicks"]);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(tree(kit(&harness)), ["Hats", "Drums", "-Kicks"]);
    press(&mut harness, Modifiers::COMMAND, Key::Y);
    assert_eq!(tree(kit(&harness)), ["Hats", "Percussion", "-Kicks"]);
}

#[test]
fn categories_and_samples_are_dragged_into_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path(), project(dir.path()), Module::FolderBuilder);
    click(&mut harness, "Use a template");
    click(&mut harness, "Drumkit");
    assert_eq!(kit(&harness).folders().len(), 10);
    assert_eq!(home(library(&harness), "Kick 1.wav").as_deref(), Some("Kicks"));
    // It has no place for vocals, and says so.
    assert!(harness.query_by_label_contains("no folder for Vocals").is_some());

    click(&mut harness, "Not in the kit, 1 sample");
    drag(&mut harness, "Category Vocals", "FX, 0 samples", 0.5);
    assert_eq!(home(library(&harness), "Vox.wav").as_deref(), Some("FX"));
    click(&mut harness, "Hi-Hats, 2 samples");
    drag(&mut harness, "Hat Open.wav", "Open, 0 samples", 0.5);
    assert_eq!(home(library(&harness), "Hat Open.wav").as_deref(), Some("Hi-Hats/Open"));
    assert!(harness.query_by_label("Hi-Hats, 2 samples").is_some(), "counts what is inside");
    drag(&mut harness, "Hat Closed.wav", "Not in the kit, 0 samples", 0.5);
    assert_eq!(home(library(&harness), "Hat Closed.wav"), None);

    // A category dropped on the kit brings its own folder.
    click(&mut harness, "FX, 1 sample");
    drag(&mut harness, "Category Vocals", "My Kit, 3 samples", 0.5);
    assert_eq!(home(library(&harness), "Vox.wav").as_deref(), Some("Vocals"));

    // Several at once, from the view of the whole kit.
    click(&mut harness, "My Kit, 3 samples");
    harness.get_by_role_and_label(Role::Button, "Hat Closed.wav").click();
    harness.run_steps(2);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    click(&mut harness, "Move to folder");
    click(&mut harness, "Put back with its category");
    assert_eq!(home(library(&harness), "Hat Open.wav").as_deref(), Some("Hi-Hats"));
    assert_eq!(home(library(&harness), "Hat Closed.wav").as_deref(), Some("Hi-Hats"));
}

#[test]
fn folder_templates_are_saved_and_used() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = project(dir.path());
    let mut wanted = Structure::new("Old".to_owned());
    let drums = wanted.add(None, "Drums").unwrap();
    wanted.assign(library.categories()[0].id, Some(drums));
    library.set_structure(wanted).unwrap();
    let mut harness = launch(dir.path(), library, Module::Templates);
    click(&mut harness, "Folder structures");
    click(&mut harness, "Save the open project's folders…");
    type_name(&mut harness, "Drumkit");
    assert!(harness.query_by_label_contains("already a template").is_some());
    type_name(&mut harness, "Mine");
    let file = dir.path().join("data/templates/folders/Mine.toml");
    assert!(fs::read_to_string(&file).unwrap().contains("Drums"));

    click(&mut harness, "Loop kit");
    click(&mut harness, "Use in this project");
    // There are folders already, so it asks.
    assert_eq!(tree(kit(&harness)), ["Drums"]);
    assert_eq!(harness.state().current(), Module::FolderBuilder);
    click(&mut harness, "Use template");
    assert_eq!(tree(kit(&harness)), ["Loops", "Vocals", "FX", "One-Shots"]);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(tree(kit(&harness)), ["Drums"]);
}

fn paste(harness: &mut App) {
    let ctx = harness.ctx.clone();
    harness.state_mut().paste(&ctx);
    harness.run_steps(4);
}

#[test]
fn copied_samples_are_pasted_into_folders_and_categories() {
    let dir = tempfile::tempdir().unwrap();
    let mut library_ = project(dir.path());
    let mut structure = Structure::new("My Kit".to_owned());
    structure.add(None, "Favorites").unwrap();
    library_.set_structure(structure).unwrap();
    let mut harness = launch(dir.path(), library_, Module::Library);
    let samples = library(&harness).samples().len();

    let at = harness.get_by_label("Kick 1.wav").rect().center();
    for pressed in [true, false] {
        let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
        harness.event(Event::PointerMoved(at));
        harness.event(Event::PointerButton { pos: at, button, pressed, modifiers });
        harness.run_steps(1);
    }
    harness.run_steps(4);
    harness.event(Event::Copy);
    harness.run_steps(4);
    let copied = harness.state_mut().clipboard().files();
    assert_eq!(copied.len(), 1);
    assert!(copied[0].ends_with("source/Kick 1.wav"), "{copied:?}");

    // Every sample is in the library already, so there is no place for it.
    paste(&mut harness);
    harness.get_by_label_contains("These samples are in the library already");

    press(&mut harness, Modifiers::COMMAND, Key::Num5);
    harness.run_steps(20);
    paste(&mut harness);
    harness.get_by_label_contains("Select a folder of the kit first");
    assert_eq!(home(library(&harness), "Kick 1.wav"), None);
    harness.get_by_label_contains("Favorites, ").click();
    harness.run_steps(4);
    paste(&mut harness);
    assert_eq!(home(library(&harness), "Kick 1.wav").as_deref(), Some("Favorites"));
    assert!(harness.query_by_label_contains("Select a folder of the kit first").is_none());
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(home(library(&harness), "Kick 1.wav"), None);

    press(&mut harness, Modifiers::COMMAND, Key::Num2);
    harness.run_steps(20);
    let loops = library(&harness).categories().iter().find(|c| c.name == "Loops").unwrap().id;
    harness.get_by_label("Loops, 0").click();
    harness.run_steps(4);
    paste(&mut harness);
    let kick = library(&harness).samples().iter().find(|s| s.info.name == "Kick 1.wav").unwrap();
    assert_eq!(kick.category, loops);
    assert_eq!(library(&harness).samples().len(), samples);
}

#[test]
fn files_from_outside_are_offered_for_import() {
    let dir = tempfile::tempdir().unwrap();
    let library_ = project(dir.path());
    let mut harness = launch(dir.path(), library_, Module::Library);
    paste(&mut harness);
    harness.get_by_label_contains("There is nothing to paste");

    let new = dir.path().join("Snare New.wav");
    fs::copy("tests/fixtures/tone.wav", &new).unwrap();
    harness.state_mut().clipboard().set_files(&[&new]).unwrap();
    paste(&mut harness);
    click(&mut harness, "Start import");
    for _ in 0..200 {
        harness.run_steps(1);
        if !harness.state().is_importing() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(library(&harness).samples().iter().any(|s| s.info.name == "Snare New.wav"));
    assert!(new.exists(), "the original stays");
}
