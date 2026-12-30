//! Edits folder settings in the real application shell, and checks what is
//! stored and what an export would write.

use std::{fs, path::Path};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        folder_engine::Structure,
        library::Library,
        module::Module,
        nfo_engine::{Color, Field, Image, Nfo},
    },
};

type App = Harness<'static, RumbleApp>;

/// A kit with the folders Kicks and Hats, and Open inside Hats.
fn project(root: &Path) -> (Library, [i64; 3]) {
    let names = Settings::default().default_categories;
    let mut library = Library::create(root, "My Kit", &names).unwrap();
    let mut kit = Structure::new("My Kit".to_owned());
    let kicks = kit.add(None, "Kicks").unwrap();
    let hats = kit.add(None, "Hats").unwrap();
    let open = kit.add(Some(hats), "Open").unwrap();
    library.set_structure(kit).unwrap();
    (library, [kicks, hats, open])
}

fn launch(root: &Path, library: Library, size: [f32; 2]) -> App {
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
    let mut harness = Harness::builder().with_size(size).build_ui_state(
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

fn text(harness: &App, folder: Option<i64>) -> String {
    let library = harness.state().library().expect("no project is open");
    library.nfo(folder).map(|nfo| nfo.text().to_owned()).unwrap_or_default()
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(4);
}

fn click_with(harness: &mut App, label: &str, modifiers: Modifiers) {
    let pos = harness.get_by_role_and_label(Role::Button, label).rect().center();
    harness.event(Event::PointerMoved(pos));
    harness.event_modifiers(Event::ModifiersChanged(modifiers), modifiers);
    for pressed in [true, false] {
        let button = PointerButton::Primary;
        harness
            .event_modifiers(Event::PointerButton { pos, button, pressed, modifiers }, modifiers);
        harness.run_steps(1);
    }
    harness.event(Event::ModifiersChanged(Modifiers::NONE));
    harness.run_steps(3);
}

fn press(harness: &mut App, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(4);
}

/// Replaces everything in a text field.
fn fill(harness: &mut App, role: Role, label: &str, text: &str) {
    harness.get_by_role_and_label(role, label).click();
    harness.run_steps(2);
    press(harness, Modifiers::COMMAND, Key::A);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(3);
}

fn has(harness: &App, text: &str) -> bool {
    harness.query_by_label_contains(text).is_some()
}

#[test]
fn settings_are_stored_by_folder_and_written_for_export() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, [kicks, hats, _]) = project(dir.path());
    let file = library.file();
    library.set_nfo(None, "Tip=kit".into());
    library.set_nfo(Some(kicks), "Mine=1\nColor=$1047EE".into());
    library.set_nfo(Some(hats), "Tip=x".into());
    assert!(library.store_nfos(false).unwrap().is_some(), "waits for more changes");
    library.set_nfo(Some(hats), Nfo::default());
    // Dropping stores what is left.
    drop(library);

    let mut library = Library::open(&file).unwrap();
    assert_eq!(library.nfo(None).unwrap().text(), "Tip=kit");
    assert_eq!(library.nfo(Some(hats)), None);
    assert_eq!(library.nfo_text(Some(hats), None), None, "nothing to write");
    assert_eq!(
        library.nfo_text(Some(hats), Some("images/h.png")).unwrap(),
        "Bitmap=images/h.png\r\n"
    );
    assert_eq!(
        library.nfo_text(Some(kicks), Some("images/kicks.png")).unwrap(),
        "Mine=1\r\nColor=$1047EE\r\nBitmap=images/kicks.png\r\n"
    );
    let gone = Image { bitmap: "images/kicks.png", exists: false };
    let issues = library.nfo_issues(Some(kicks), Some(gone));
    assert!(issues[0].text.contains("is missing"), "{issues:?}");

    // A folder that is deleted and brought back still has its settings.
    let full = library.structure().unwrap().clone();
    let mut less = full.clone();
    less.remove(kicks);
    library.set_structure(less).unwrap();
    library.set_nfo(Some(hats), "Tip=y".into());
    drop(library);
    let mut library = Library::open(&file).unwrap();
    library.set_structure(full).unwrap();
    assert_eq!(library.nfo(Some(kicks)).unwrap().color(), Some(Color::new(0xEE, 0x47, 0x10)));
    assert_eq!(library.nfo(Some(hats)).unwrap().get(Field::Tip), Some("y"));
}

#[test]
fn form_and_raw_text_stay_in_step() {
    let dir = tempfile::tempdir().unwrap();
    let (library, [kicks, ..]) = project(dir.path());
    let mut app = launch(dir.path(), library, [1280.0, 900.0]);
    click(&mut app, "Kicks, no settings");

    fill(&mut app, Role::TextInput, "Color as #RRGGBB", "#EE47");
    assert_eq!(text(&app, Some(kicks)), "", "not a color yet");
    assert!(has(&app, "Not a color yet"));
    app.event(Event::Text("10".to_owned()));
    app.run_steps(3);
    assert_eq!(text(&app, Some(kicks)), "Color=$1047EE\n");
    fill(&mut app, Role::TextInput, "Tip", "me | KICKS");
    app.get_by_label("IconIndex").click();
    app.run_steps(3);
    assert_eq!(text(&app, Some(kicks)), "Color=$1047EE\nIconIndex=0\nTip=me | KICKS\n");
    let shown = app.get_by_role_and_label(Role::MultilineTextInput, "Raw NFO").value();
    assert_eq!(shown.as_deref(), Some("Color=$1047EE\nIconIndex=0\nTip=me | KICKS\n"));

    // The other way round, with a line that RUMBLE doesn't know.
    let typed = "Visible=True\nSortGroup=x\nTip=typed";
    fill(&mut app, Role::MultilineTextInput, "Raw NFO", typed);
    assert_eq!(text(&app, Some(kicks)), typed);
    let tip = app.get_by_role_and_label(Role::TextInput, "Tip").value();
    assert_eq!(tip.as_deref(), Some("typed"));
    assert!(has(&app, "Line 2: SortGroup has to be a whole number"));
    assert!(has(&app, "doesn't know “Visible”"));
    assert!(app.query_by_label("Kicks, has problems").is_some());
    click(&mut app, "Teal");
    assert_eq!(text(&app, Some(kicks)), "Visible=True\nColor=$B6C42E\nSortGroup=x\nTip=typed\n");

    click(&mut app, "Undo");
    click(&mut app, "Undo");
    click(&mut app, "Redo");
    assert_eq!(text(&app, Some(kicks)), typed);

    // Another folder has its own settings.
    click(&mut app, "Open, no settings");
    let raw = app.get_by_role_and_label(Role::MultilineTextInput, "Raw NFO").value();
    assert_eq!(raw.unwrap_or_default(), "");
}

#[test]
fn templates_go_to_one_some_or_all_folders() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, [kicks, hats, open]) = project(dir.path());
    library.set_nfo(Some(kicks), "Color=$010203\nTip=me | KICKS\nBitmap=images/kicks.png".into());
    library.set_nfo(Some(hats), "Mine=1\nColor=$FFFFFF".into());
    let mut app = launch(dir.path(), library, [1280.0, 900.0]);
    // Its image is not in the project.
    click(&mut app, "Kicks, has problems");
    // The sidebar has a button of that name too, further to the left.
    let menus = app.get_all_by_role_and_label(Role::Button, "Templates");
    menus.max_by(|a, b| a.rect().left().total_cmp(&b.rect().left())).unwrap().click();
    app.run_steps(4);
    click(&mut app, "Save these settings as a template…");
    app.event(Event::Text("Mine".to_owned()));
    app.run_steps(2);
    click(&mut app, "Save");
    let file = fs::read_to_string(dir.path().join("data/templates/nfo/Mine.toml")).unwrap();
    assert!(file.contains("{FOLDER}") && !file.contains("Bitmap"), "{file}");

    click_with(&mut app, "Hats", Modifiers::COMMAND);
    app.get_by_label_contains("2 folders selected");
    app.key_press_modifiers(Modifiers::COMMAND, Key::Num8);
    app.run_steps(3);
    click(&mut app, "NFO files");
    click(&mut app, "Use in this project");
    assert_eq!(app.state().current(), Module::NfoEditor);
    click(&mut app, "Use template");
    assert_eq!(text(&app, Some(hats)), "Mine=1\nColor=$010203\nTip=me | HATS\n");
    assert!(text(&app, Some(kicks)).contains("Bitmap=images/kicks.png"));
    assert_eq!(text(&app, Some(open)), "");

    app.key_press_modifiers(Modifiers::COMMAND, Key::Num8);
    app.run_steps(3);
    click(&mut app, "Use in this project");
    app.get_by_label("For the kit and all its folders").click();
    app.run_steps(2);
    click(&mut app, "Use template");
    assert_eq!(text(&app, Some(open)), "Color=$010203\nTip=me | OPEN\n");
    assert_eq!(text(&app, None), "Color=$010203\nTip=me | MY KIT\n");
    press(&mut app, Modifiers::COMMAND, Key::Z);
    assert_eq!(text(&app, None), "");
    assert_eq!(text(&app, Some(open)), "");

    click(&mut app, "Sorting");
    click(&mut app, "Number every folder in the order of the list");
    assert!(text(&app, Some(hats)).contains("SortGroup=1"));
    assert_eq!(text(&app, Some(open)), "SortGroup=1\n");
}

#[test]
fn files_are_imported_and_icons_remembered() {
    let dir = tempfile::tempdir().unwrap();
    let (library, [kicks, ..]) = project(dir.path());
    let file = dir.path().join("Old.nfo");
    fs::write(&file, b"Tip=Fr\xFCh\r\nOther=1\r\nIconIndex=774\r\n").unwrap();
    let mut app = launch(dir.path(), library, [1280.0, 900.0]);
    app.state_mut().import_nfo(Some(kicks), file.clone());
    app.run_steps(4);
    assert_eq!(text(&app, Some(kicks)), "Tip=Früh\nOther=1\nIconIndex=774\n");
    assert_eq!(fs::read(&file).unwrap(), b"Tip=Fr\xFCh\r\nOther=1\r\nIconIndex=774\r\n");

    click(&mut app, "Save this number…");
    app.event(Event::Text("Drum".to_owned()));
    app.run_steps(2);
    click(&mut app, "Save");
    click(&mut app, "Open, no settings");
    click(&mut app, "Drum 774");
    let open = app.state().library().unwrap().structure().unwrap().folders()[2].id;
    assert_eq!(text(&app, Some(open)), "IconIndex=774\n");

    app.state_mut().import_nfo(None, dir.path().join("missing.nfo"));
    app.run_steps(4);
    assert!(has(&app, "The NFO file was not imported"));
}

/// Tiled windows can be small. Everything is then in one column.
#[test]
fn the_editor_works_in_a_small_window() {
    let dir = tempfile::tempdir().unwrap();
    let (library, _) = project(dir.path());
    let mut app = launch(dir.path(), library, [820.0, 540.0]);
    click(&mut app, "Kicks, no settings");
    app.get_by_label("FL STUDIO PREVIEW").scroll_to_me();
    app.run_steps(20);
    let raw = app.get_by_role_and_label(Role::MultilineTextInput, "Raw NFO").rect();
    assert!(raw.right() <= 820.0 && raw.top() < 540.0, "{raw:?}");
}

fn color(harness: &App, folder: i64) -> Option<String> {
    let library = harness.state().library().expect("no project is open");
    library.nfo(Some(folder)).and_then(Nfo::color).map(Color::to_hex)
}

#[test]
fn a_gradient_is_spread_over_folders() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, [kicks, hats, open]) = project(dir.path());
    library.set_nfo(Some(kicks), "Mine=1\nTip=x".into());
    let mut app = launch(dir.path(), library, [1280.0, 900.0]);
    click(&mut app, "Gradient");
    fill(&mut app, Role::TextInput, "First color as #RRGGBB", "#FF0000");
    click(&mut app, "Last");
    click(&mut app, "White");

    // The two main folders, in the order of the browser: Hats, then Kicks.
    assert!(has(&app, "Spread over: Main folders"));
    click(&mut app, "Color 2 folders");
    assert_eq!(color(&app, hats).as_deref(), Some("#FF0000"));
    assert_eq!(color(&app, kicks).as_deref(), Some("#FFFFFF"));
    assert_eq!(color(&app, open), None);
    assert!(text(&app, Some(kicks)).starts_with("Mine=1\n"), "other lines stay");
    click(&mut app, "Undo");
    assert_eq!((color(&app, hats), color(&app, kicks)), (None, None), "one step");

    // Folders that are selected come first, in the order of the browser too.
    click(&mut app, "Kicks");
    click_with(&mut app, "Hats, no settings", Modifiers::COMMAND);
    click_with(&mut app, "Open, no settings", Modifiers::COMMAND);
    assert!(has(&app, "Spread over: Selected folders"));
    click(&mut app, "Swap");
    click(&mut app, "Color 3 folders");
    assert_eq!(color(&app, hats).as_deref(), Some("#FFFFFF"));
    assert_eq!(color(&app, kicks).as_deref(), Some("#FF0000"));
    let middle = color(&app, open).unwrap();
    assert!(middle != "#FFFFFF" && middle != "#FF0000", "{middle}");

    // One color for all of them.
    click(&mut app, "Solid");
    click(&mut app, "Teal");
    for folder in [kicks, hats, open] {
        assert_eq!(color(&app, folder).as_deref(), Some("#2EC4B6"));
    }
    click(&mut app, "Undo");
    assert_eq!(color(&app, kicks).as_deref(), Some("#FF0000"));
}

#[test]
fn a_folder_gets_a_gradient_bar() {
    let dir = tempfile::tempdir().unwrap();
    let (library, [kicks, hats, _]) = project(dir.path());
    let mut app = launch(dir.path(), library, [1280.0, 900.0]);
    let bar = |app: &App, folder| {
        let library = app.state().library().unwrap();
        let image = library.image_of(Some(folder)).unwrap();
        assert!(library.image_path(image).is_file());
        image.info.name.clone()
    };
    click(&mut app, "Kicks, no settings");
    click(&mut app, "Gradient");
    click(&mut app, "Ocean gradient");
    click(&mut app, "Add gradient bar");
    assert_eq!(bar(&app, kicks), "gradient 4FE0D0 3D6BF2.png");
    assert!(text(&app, Some(kicks)).is_empty(), "the image is not a setting");

    // Trying another one leaves nothing behind, and equal ones share a file.
    click(&mut app, "Ember gradient");
    click(&mut app, "Swap image for gradient bar");
    assert_eq!(bar(&app, kicks), "gradient FFC857 E5383B.png");
    click(&mut app, "Hats, no settings");
    click(&mut app, "Add gradient bar");
    assert_eq!(bar(&app, hats), bar(&app, kicks));
    assert_eq!(app.state().library().unwrap().images().len(), 1);
}

#[test]
fn own_colors_are_kept_in_the_palette() {
    let dir = tempfile::tempdir().unwrap();
    let (library, [kicks, hats, _]) = project(dir.path());
    let mut app = launch(dir.path(), library, [1280.0, 900.0]);
    click(&mut app, "Kicks, no settings");
    fill(&mut app, Role::TextInput, "Color as #RRGGBB", "#123456");
    click(&mut app, "Save this color");
    click(&mut app, "Hats, no settings");
    click(&mut app, "Saved #123456");
    assert_eq!(color(&app, hats), color(&app, kicks));
}
