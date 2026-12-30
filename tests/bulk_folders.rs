//! Changes several folders at once in the real application shell.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, SavedIcon, Settings},
    core::{
        audio_engine::Output,
        folder_engine::{Folder, Structure},
        library::Library,
        module::Module,
        nfo_engine::{Field, Nfo},
    },
    ui::ImageUse,
};

type App = Harness<'static, RumbleApp>;

/// Kicks 1, Snares 2, Hats 3 with Open 4 and Closed 5, FX 6.
fn launch(root: &Path) -> App {
    let mut library = Library::create(root, "My Kit", &["Kicks".to_owned()]).unwrap();
    let mut kit = Structure::new("KIT".to_owned());
    kit.add(None, "Kicks").unwrap();
    kit.add(None, "Snares").unwrap();
    let hats = kit.add(None, "Hats").unwrap();
    kit.add(Some(hats), "Open").unwrap();
    kit.add(Some(hats), "Closed").unwrap();
    kit.add(None, "FX").unwrap();
    library.set_structure(kit).unwrap();
    library.set_nfo(Some(1), Nfo::from("Mine=1\nColor=$FF102030\nTip=boom\n"));
    let mut settings = Settings {
        open_project: Some(library.file()),
        last_page: Module::FolderBuilder,
        ..Settings::default()
    };
    // Leaves room for the panel.
    settings.preview.open = false;
    settings.nfo.icons = vec![SavedIcon { index: 774, name: "Drum".to_owned() }];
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

fn tree(harness: &App) -> String {
    let line = |(depth, folder): (usize, &Folder)| "-".repeat(depth) + &folder.name;
    let kit = library(harness).structure().unwrap();
    kit.walk().into_iter().map(line).collect::<Vec<_>>().join(" ")
}

/// The value of a field in folders 1 to 6.
fn values(harness: &App, field: Field) -> [Option<&str>; 6] {
    [1, 2, 3, 4, 5, 6].map(|id| library(harness).nfo(Some(id))?.get(field))
}

fn images(harness: &App) -> [Option<&str>; 6] {
    let image = |id| Some(library(harness).image_of(Some(id))?.info.name.as_str());
    [1, 2, 3, 4, 5, 6].map(image)
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(4);
}

fn row(harness: &App, name: &str) -> Pos2 {
    let label = format!("{name}, 0 samples");
    harness.get_by_role_and_label(Role::Button, &label).rect().center()
}

fn pointer(pos: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
    Event::PointerButton { pos, button, pressed, modifiers }
}

fn select(harness: &mut App, name: &str, modifiers: Modifiers) {
    let at = row(harness, name);
    harness.event(Event::PointerMoved(at));
    harness.event_modifiers(pointer(at, PointerButton::Primary, true, modifiers), modifiers);
    harness.event_modifiers(pointer(at, PointerButton::Primary, false, modifiers), modifiers);
    harness.run_steps(2);
}

fn press(harness: &mut App, modifiers: Modifiers, key: Key) {
    harness.key_press_modifiers(modifiers, key);
    harness.run_steps(4);
}

fn drag(harness: &mut App, from: &str, to: &str, down: f32) {
    let (from, to) = (row(harness, from), row(harness, to) + eframe::egui::vec2(0.0, down));
    harness.event(Event::PointerMoved(from));
    harness.event(pointer(from, PointerButton::Primary, true, Modifiers::NONE));
    harness.run_steps(2);
    for step in 1..=4 {
        harness.event(Event::PointerMoved(from + (to - from) * (step as f32 / 4.0)));
        harness.run_steps(1);
    }
    harness.event(pointer(to, PointerButton::Primary, false, Modifiers::NONE));
    harness.run_steps(4);
}

fn shows(harness: &App, text: &str) -> bool {
    harness.query_by_label_contains(text).is_some()
}

/// Changes that follow each other quickly are one step for Undo.
fn pause() {
    std::thread::sleep(Duration::from_millis(950));
}

#[test]
fn folders_are_selected_like_files() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    select(&mut harness, "Kicks", Modifiers::NONE);
    assert!(!shows(&harness, "selected"));
    select(&mut harness, "FX", Modifiers::COMMAND);
    assert!(shows(&harness, "2 folders selected"));
    assert!(shows(&harness, "Kicks, FX"), "in the order of the tree");
    select(&mut harness, "FX", Modifiers::COMMAND);
    assert!(!shows(&harness, "folders selected"));
    select(&mut harness, "Open", Modifiers::SHIFT);
    assert!(shows(&harness, "Kicks, Snares, Hats, Open"));
    select(&mut harness, "Snares", Modifiers::NONE);
    assert!(!shows(&harness, "folders selected"));

    press(&mut harness, Modifiers::COMMAND, Key::A);
    assert!(!shows(&harness, "folders selected"), "there it means the samples");
    select(&mut harness, "Kicks", Modifiers::SHIFT);
    press(&mut harness, Modifiers::COMMAND, Key::A);
    assert!(shows(&harness, "6 folders selected"));
    // Folders that get hidden are not selected any more.
    let at = row(&harness, "Hats");
    let left = harness.get_by_role_and_label(Role::Button, "Hats, 0 samples").rect().left();
    let arrow = Pos2::new(left + 15.0, at.y);
    harness.event(Event::PointerMoved(arrow));
    harness.event(pointer(arrow, PointerButton::Primary, true, Modifiers::NONE));
    harness.event(pointer(arrow, PointerButton::Primary, false, Modifiers::NONE));
    harness.run_steps(4);
    assert!(shows(&harness, "4 folders selected"));
    click(&mut harness, "KIT, 0 samples");
    assert!(!shows(&harness, "folders selected"));
}

#[test]
fn folders_get_the_same_look() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    select(&mut harness, "Kicks", Modifiers::NONE);
    select(&mut harness, "Snares", Modifiers::COMMAND);
    select(&mut harness, "Open", Modifiers::COMMAND);
    assert!(shows(&harness, "different colors"));
    click(&mut harness, "Red");
    let red = Some("$4D48E5");
    // The extra byte stays, and so do the other lines.
    let colored = [Some("$FF4D48E5"), red, None, red, None, None];
    assert_eq!(values(&harness, Field::Color), colored);
    assert_eq!(
        library(&harness).nfo(Some(1)).unwrap().text(),
        "Mine=1\nColor=$FF4D48E5\nTip=boom\n"
    );
    click(&mut harness, "Drum 774");
    assert_eq!(values(&harness, Field::IconIndex).iter().flatten().count(), 3);

    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(values(&harness, Field::IconIndex), [None; 6]);
    assert_eq!(values(&harness, Field::Color), colored);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(values(&harness, Field::Color), [Some("$FF102030"), None, None, None, None, None]);
    press(&mut harness, Modifiers::COMMAND, Key::Y);
    assert_eq!(values(&harness, Field::Color), colored);

    // Colors that are tried out quickly are one step.
    click(&mut harness, "Blue");
    pause();
    click(&mut harness, "Green");
    click(&mut harness, "Pink");
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(values(&harness, Field::Color)[1], Some("$F0744C"));

    // Back to different colors, which can be removed together.
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    click(&mut harness, "Remove all colors");
    assert_eq!(values(&harness, Field::Color), [None; 6]);
}

#[test]
fn folders_get_the_same_image() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    let add = |harness: &mut App, name: &str, shade: u8, purpose: ImageUse| {
        let path = dir.path().join(name);
        image::RgbImage::from_pixel(64, 32, image::Rgb([shade, 90, 200])).save(&path).unwrap();
        let count = library(harness).images().len();
        let ctx = harness.ctx.clone();
        harness.state_mut().add_images(vec![path], purpose, &ctx);
        let since = Instant::now();
        while library(harness).images().len() == count {
            assert!(since.elapsed() < Duration::from_secs(10), "{name} was not added");
            std::thread::sleep(Duration::from_millis(10));
            harness.run_steps(1);
        }
        harness.run_steps(4);
    };
    add(&mut harness, "blue.png", 0, ImageUse::Keep);
    add(&mut harness, "red.png", 250, ImageUse::Folder(Some(2)));
    select(&mut harness, "Kicks", Modifiers::NONE);
    select(&mut harness, "Snares", Modifiers::SHIFT);
    assert!(shows(&harness, "different images"));
    click(&mut harness, "Image blue.png");
    let (blue, red) = (Some("blue.png"), Some("red.png"));
    assert_eq!(images(&harness), [blue, blue, None, None, None, None]);
    click(&mut harness, "Remove images");
    assert_eq!(images(&harness), [None; 6]);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(images(&harness), [None, red, None, None, None, None]);

    // A new file goes to the folders it was chosen for, also when others are
    // selected by the time it is there.
    click(&mut harness, "Choose a file…");
    select(&mut harness, "FX", Modifiers::NONE);
    add(&mut harness, "new.png", 90, ImageUse::Selection);
    let new = Some("new.png");
    assert_eq!(images(&harness), [new, new, None, None, None, None]);
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(images(&harness), [None, red, None, None, None, None]);
}

#[test]
fn folders_move_and_disappear_together() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    let start = "Kicks Snares Hats -Open -Closed FX";
    select(&mut harness, "Kicks", Modifiers::NONE);
    select(&mut harness, "Snares", Modifiers::COMMAND);
    drag(&mut harness, "Snares", "FX", 11.0);
    assert_eq!(tree(&harness), "Hats -Open -Closed FX Kicks Snares");
    press(&mut harness, Modifiers::ALT, Key::ArrowUp);
    assert_eq!(tree(&harness), "Hats -Open -Closed Kicks Snares FX");
    drag(&mut harness, "Kicks", "Hats", 0.0);
    assert_eq!(tree(&harness), "Hats -Open -Closed -Kicks -Snares FX");
    // One that is not selected goes alone.
    drag(&mut harness, "FX", "Hats", -11.0);
    assert_eq!(tree(&harness), "FX Hats -Open -Closed -Kicks -Snares");
    click(&mut harness, "Move into");
    click(&mut harness, "The kit itself");
    assert_eq!(tree(&harness), "FX Hats -Open -Closed Kicks Snares");
    for _ in 0..5 {
        press(&mut harness, Modifiers::COMMAND, Key::Z);
    }
    assert_eq!(tree(&harness), start);

    select(&mut harness, "Kicks", Modifiers::NONE);
    select(&mut harness, "Hats", Modifiers::COMMAND);
    select(&mut harness, "Open", Modifiers::COMMAND);
    press(&mut harness, Modifiers::NONE, Key::Delete);
    assert!(shows(&harness, "Delete 3 folders?"));
    click(&mut harness, "Delete folders");
    assert_eq!(tree(&harness), "Snares FX");
    press(&mut harness, Modifiers::COMMAND, Key::Z);
    assert_eq!(tree(&harness), start);
    assert_eq!(values(&harness, Field::Tip)[0], Some("boom"), "with their look");
}

#[test]
fn the_header_selects_collapses_and_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    let there = |harness: &App, label: &str| harness.query_by_label(label).is_some();
    assert!(!shows(&harness, "Delete 1"), "nothing is selected yet");
    click(&mut harness, "Select all");
    assert!(shows(&harness, "6 folders selected") && there(&harness, "Delete 6"));
    click(&mut harness, "Deselect all");
    assert!(!there(&harness, "Delete 6") && there(&harness, "Select all"));

    // What gets hidden hands its selection to the folder around it.
    select(&mut harness, "Open", Modifiers::NONE);
    click(&mut harness, "Collapse all");
    assert!(!there(&harness, "Open, 0 samples"));
    click(&mut harness, "Delete 1");
    assert!(shows(&harness, "Delete “Hats”?"));
    click(&mut harness, "Cancel");
    click(&mut harness, "Expand all");
    assert!(there(&harness, "Open, 0 samples"));

    // From the empty space below, up over two folders.
    let last = row(&harness, "FX");
    let from = last + eframe::egui::vec2(20.0, 90.0);
    let to = row(&harness, "Closed");
    harness.event(Event::PointerMoved(from));
    harness.event(pointer(from, PointerButton::Primary, true, Modifiers::NONE));
    harness.run_steps(2);
    for step in 1..=4 {
        harness.event(Event::PointerMoved(from + (to - from) * (step as f32 / 4.0)));
        harness.run_steps(1);
    }
    harness.event(pointer(to, PointerButton::Primary, false, Modifiers::NONE));
    harness.run_steps(4);
    assert!(shows(&harness, "2 folders selected") && shows(&harness, "Closed, FX"));
    // A click there selects nothing.
    harness.event(pointer(from, PointerButton::Primary, true, Modifiers::NONE));
    harness.event(Event::PointerMoved(from));
    harness.event(pointer(from, PointerButton::Primary, false, Modifiers::NONE));
    harness.run_steps(4);
    assert!(!there(&harness, "Delete 2"));
    // New folders go to the kit then, and into a folder that is selected.
    select(&mut harness, "Kicks", Modifiers::NONE);
    click(&mut harness, "New folder…");
    harness.event(Event::Text("Hard".to_owned()));
    harness.run_steps(2);
    press(&mut harness, Modifiers::NONE, Key::Enter);
    assert_eq!(tree(&harness), "Kicks -Hard Snares Hats -Open -Closed FX");
}
