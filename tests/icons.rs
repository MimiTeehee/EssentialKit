//! Chooses icons in the real application shell. `fixtures/icons.ttf` stands in
//! for FL Studio's font: it has plain boxes in some of the same places.

use std::{fs, path::Path};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{audio_engine::Output, folder_engine::Structure, library::Library, module::Module},
};

type App = Harness<'static, RumbleApp>;

/// Opens the NFO Editor for a kit with the folder Kicks, with or without the
/// font. Returns the folder too.
fn launch(root: &Path, font: bool) -> (App, i64) {
    let names = Settings::default().default_categories;
    let mut library = Library::create(root, "My Kit", &names).unwrap();
    let mut kit = Structure::new("My Kit".to_owned());
    let kicks = kit.add(None, "Kicks").unwrap();
    library.set_structure(kit).unwrap();
    let settings = Settings {
        open_project: Some(library.file()),
        last_page: Module::NfoEditor,
        ..Settings::default()
    };
    drop(library);
    let paths = AppPaths::rooted_at(root.join("data"));
    if font {
        fs::create_dir_all(&paths.fonts_dir).unwrap();
        let bytes = include_bytes!("fixtures/icons.ttf");
        fs::write(paths.fonts_dir.join("ILGlyphsEx.ttf"), bytes).unwrap();
    }
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut app = Harness::builder().with_size([1280.0, 800.0]).build_ui_state(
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
    app.run_steps(5);
    click(&mut app, "Kicks, no settings");
    (app, kicks)
}

fn click(app: &mut App, label: &str) {
    app.get_by_role_and_label(Role::Button, label).click();
    app.run_steps(4);
}

fn search(app: &mut App, text: &str) {
    app.get_by_role_and_label(Role::TextInput, "Search icons").click();
    app.run_steps(2);
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    app.run_steps(2);
    app.event(Event::Text(text.to_owned()));
    app.run_steps(4);
}

fn nfo(app: &App, folder: i64) -> String {
    let library = app.state().library().expect("no project is open");
    library.nfo(Some(folder)).map(|nfo| nfo.text().to_owned()).unwrap_or_default()
}

fn is_open(app: &App) -> bool {
    app.query_by_role_and_label(Role::TextInput, "Search icons").is_some()
}

#[test]
fn an_icon_is_found_chosen_undone_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, kicks) = launch(dir.path(), true);
    click(&mut app, "Browse icons…");
    // The four that the font has. Its empty place is left out.
    app.get_by_role_and_label(Role::Button, "For drumkits 4");
    app.get_by_role_and_label(Role::Button, "FL Studio 8");
    click(&mut app, "Snare drum");
    assert_eq!(nfo(&app, kicks), "IconIndex=772\n");
    assert!(!is_open(&app));
    assert!(app.query_by_label("Snare drum").is_some(), "the form names the icon");

    click(&mut app, "Browse icons…");
    // Typing works right away, and Enter takes the first icon.
    app.event(Event::Text("808".to_owned()));
    app.run_steps(4);
    assert!(app.query_by_role_and_label(Role::Button, "Snare drum").is_none());
    app.key_press(Key::Enter);
    app.run_steps(4);
    assert_eq!(nfo(&app, kicks), "IconIndex=773\n");

    click(&mut app, "Undo");
    assert_eq!(nfo(&app, kicks), "IconIndex=772\n");
    click(&mut app, "Browse icons…");
    click(&mut app, "Remove icon");
    assert_eq!(nfo(&app, kicks), "");
}

#[test]
fn letters_get_a_number_that_is_not_a_picture() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, kicks) = launch(dir.path(), true);
    click(&mut app, "Browse icons…");
    search(&mut app, "A");
    app.key_press(Key::Enter);
    app.run_steps(4);
    // The wide A, U+FF21. The place of the ordinary A has a picture.
    assert_eq!(nfo(&app, kicks), format!("IconIndex={}\n", 0xFF21 - 0xF100));

    click(&mut app, "Browse icons…");
    search(&mut app, "no such icon");
    assert!(app.query_by_label("No icon found").is_some());
    app.key_press(Key::Escape);
    app.run_steps(4);
    assert!(!is_open(&app));
    assert_eq!(nfo(&app, kicks), format!("IconIndex={}\n", 0xFF21 - 0xF100));
}

#[test]
fn icons_can_be_chosen_without_fl_studio() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, kicks) = launch(dir.path(), false);
    click(&mut app, "Browse icons…");
    if app.query_by_label_contains("FL Studio wasn't found").is_none() {
        // This computer has FL Studio.
        return;
    }
    click(&mut app, "Hi-hat");
    assert_eq!(nfo(&app, kicks), "IconIndex=1007\n");
}

#[test]
fn an_icon_goes_to_all_selected_folders() {
    let dir = tempfile::tempdir().unwrap();
    let (mut app, kicks) = launch(dir.path(), true);
    // Shift-click takes everything from Kicks up to the kit.
    let pos = app.get_by_role_and_label(Role::Button, "My Kit, no settings").rect().center();
    app.event(Event::PointerMoved(pos));
    let modifiers = Modifiers::SHIFT;
    app.event_modifiers(Event::ModifiersChanged(modifiers), modifiers);
    for pressed in [true, false] {
        let button = PointerButton::Primary;
        app.event_modifiers(Event::PointerButton { pos, button, pressed, modifiers }, modifiers);
        app.run_steps(1);
    }
    app.event(Event::ModifiersChanged(Modifiers::NONE));
    app.run_steps(3);

    click(&mut app, "Browse icons…");
    assert!(app.query_by_label("for 2 folders").is_some());
    click(&mut app, "Snare drum");
    let kit = |app: &App| {
        let nfo = app.state().library().unwrap().nfo(None);
        nfo.map(|nfo| nfo.text().to_owned()).unwrap_or_default()
    };
    assert_eq!((nfo(&app, kicks), kit(&app)), ("IconIndex=772\n".into(), "IconIndex=772\n".into()));
    click(&mut app, "Undo");
    assert_eq!((nfo(&app, kicks), kit(&app)), (String::new(), String::new()));
}
