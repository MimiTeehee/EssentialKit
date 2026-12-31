//! Trims samples on the audio page of the real application shell.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use eframe::egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2, Rect, Role, TouchPhase, vec2,
};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::{Output, Status},
        audio_trim::Trim,
        folder_engine::Structure,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::{Library, TrimSource},
        module::Module,
    },
    database::models::Sample,
    ui::glass,
};

type App = Harness<'static, RumbleApp>;

const TONE: &str = "tests/fixtures/tone.wav";
const CATEGORY: &str = "Longest in category “Kicks”";
const FOLDER: &str = "Longest in folder “Hard”";

/// Four kicks of half a second. c.wav is in the folder Hard, the others are in
/// Kicks. d.wav has been deleted.
fn project(root: &Path) -> Settings {
    let kit = root.join("kit");
    fs::create_dir_all(&kit).unwrap();
    for name in ["a.wav", "b.wav", "c.wav", "d.wav"] {
        fs::copy(TONE, kit.join(name)).unwrap();
    }
    let mut library = Library::create(root, "Audio", &["Kicks".to_owned()]).unwrap();
    let request = ImportRequest {
        sources: vec![kit.clone()],
        mode: ImportMode::Reference,
        keep_folders: true,
        project_folder: library.folder().to_path_buf(),
        known: library.source_keys(),
    };
    for event in &ImportJob::start(request, || {}).unwrap().events {
        if let ImportEvent::Samples(samples) = event {
            library.add_samples(samples, false).unwrap();
        }
    }
    let kicks = library.categories().iter().find(|c| c.name == "Kicks").unwrap().id;
    library.move_samples(&library.samples().iter().map(|s| s.id).collect(), kicks).unwrap();
    let mut structure = Structure::new("Audio".to_owned());
    let all = structure.add(None, "Kicks").unwrap();
    let hard = structure.add(None, "Hard").unwrap();
    structure.assign(kicks, Some(all));
    structure.place([named(&library, "c.wav").id], Some(hard));
    library.set_structure(structure).unwrap();
    fs::remove_file(kit.join("d.wav")).unwrap();
    let mut settings = Settings {
        open_project: Some(library.file()),
        last_page: Module::AudioPreview,
        ..Settings::default()
    };
    settings.audio.play_on_select = false;
    settings
}

fn named<'a>(library: &'a Library, name: &str) -> &'a Sample {
    library.samples().iter().find(|sample| sample.info.name == name).unwrap()
}

fn launch(root: &Path, settings: Settings, size: [f32; 2]) -> App {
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
    wait(&mut harness, "the waveform is shown", |h| {
        h.query_by_role_and_label(Role::Button, "Zoom in").is_some()
    });
    harness
}

fn wait(harness: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let since = Instant::now();
    while !done(harness) {
        assert!(since.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(2));
        harness.step();
    }
    harness.run_steps(2);
}

fn library(app: &App) -> &Library {
    app.state().library().unwrap()
}

/// Where the trim of a sample comes from, and its end in milliseconds.
fn trim(app: &App, name: &str) -> Option<(TrimSource, u64, u64)> {
    let library = library(app);
    let sample = named(library, name);
    library.trim_of(sample)?;
    let (trim, source) = library.trim_and_source(sample)?;
    Some((source, trim.start / 1000, trim.end / 1000))
}

fn click(app: &mut App, role: Role, label: &str) {
    app.get_by_role_and_label(role, label).click();
    app.run_steps(4);
}

fn waveform(app: &App, name: &str) -> Rect {
    app.get_by_label(&format!("Waveform of {name}")).rect()
}

fn handle(app: &App, name: &str) -> Rect {
    app.get_by_role_and_label(Role::Splitter, name).rect()
}

fn press(app: &mut App, from: Pos2, to: Pos2) {
    app.hover_at(from);
    app.run_steps(1);
    app.drag_at(from);
    app.run_steps(2);
    for part in [0.3, 0.7, 1.0] {
        app.hover_at(from.lerp(to, part));
        app.run_steps(2);
    }
}

fn drag(app: &mut App, from: Pos2, to: Pos2) {
    press(app, from, to);
    app.drop_at(to);
    app.run_steps(3);
}

fn drag_handle(app: &mut App, name: &str, to: Pos2) {
    let from = handle(app, name).center();
    drag(app, from, to);
}

/// Types into the number that belongs to a label.
fn type_number(app: &mut App, label: &str, text: &str) {
    app.get_by_role_and_label(Role::SpinButton, label).focus();
    app.run_steps(2);
    app.key_press_modifiers(Modifiers::COMMAND, Key::A);
    app.event(Event::Text(text.to_owned()));
    app.run_steps(1);
    app.key_press(Key::Enter);
    app.run_steps(4);
}

#[test]
fn dragging_a_handle_trims_the_sample_but_not_its_file() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut app = launch(dir.path(), settings, [1280.0, 800.0]);
    let wave = waveform(&app, "a.wav");
    let grip = handle(&app, "Trim end").center();
    let before = library(&app).revision();
    let to = wave.lerp_inside(vec2(0.4, 0.5));
    press(&mut app, grip, to);
    // It is visible, but only stored when the mouse is released.
    assert!(handle(&app, "Trim end").contains(to));
    app.get_by_label("0.20 s");
    assert_eq!((trim(&app, "a.wav"), library(&app).revision()), (None, before));
    app.drop_at(to);
    app.run_steps(4);
    assert_eq!(library(&app).revision(), before + 1);
    let (source, start, end) = trim(&app, "a.wav").unwrap();
    assert_eq!((source, start), (TrimSource::Sample, 0));
    assert!((197..=203).contains(&end), "{end}");
    // Neither the waveform nor playback noticed.
    assert_eq!(app.state().audio().player.sample(), None);
    assert_eq!(waveform(&app, "a.wav"), wave);

    drag_handle(&mut app, "Trim start", wave.lerp_inside(vec2(0.1, 0.5)));
    let (_, start, after) = trim(&app, "a.wav").unwrap();
    assert!((47..=53).contains(&start) && after == end, "{start} {after}");
    // The end can't go past the start.
    drag_handle(&mut app, "Trim end", wave.left_center());
    let (_, still, end) = trim(&app, "a.wav").unwrap();
    assert_eq!((still, end), (start, start + 1));
    assert_eq!(fs::read(dir.path().join("kit/a.wav")).unwrap(), fs::read(TONE).unwrap());

    // Back at the ends of the file, there is no trim.
    drag_handle(&mut app, "Trim start", wave.left_center() - vec2(30.0, 0.0));
    drag_handle(&mut app, "Trim end", wave.right_center() + vec2(30.0, 0.0));
    let sample = named(library(&app), "a.wav");
    assert_eq!(library(&app).trim_and_source(sample), None);
}

#[test]
fn everything_else_on_the_waveform_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut app = launch(dir.path(), settings, [1280.0, 800.0]);
    let id = named(library(&app), "a.wav").id;
    click(&mut app, Role::Button, "Waveform of a.wav");
    wait(&mut app, "plays", |app| app.state().audio().status(id) == Status::Playing);
    let position = app.state().audio().player.position();
    assert!((0.24..0.45).contains(&position), "{position}");
    click(&mut app, Role::Button, "Stop");

    // Zoomed in, only the handles that are in view are there.
    let wave = waveform(&app, "a.wav");
    app.hover_at(wave.center());
    app.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, 300.0),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    app.run_steps(20);
    let handles = |app: &App| {
        let named = |name| app.query_by_role_and_label(Role::Splitter, name).is_some();
        ["Trim start", "Trim end"].map(named)
    };
    assert_eq!(handles(&app), [false, false]);
    // Dragging moves the waveform, to its end.
    for _ in 0..3 {
        drag(&mut app, wave.lerp_inside(vec2(0.95, 0.5)), wave.lerp_inside(vec2(0.05, 0.5)));
    }
    assert_eq!(handles(&app), [false, true]);
    assert_eq!(trim(&app, "a.wav"), None);
    drag_handle(&mut app, "Trim end", wave.center());
    let (_, _, end) = trim(&app, "a.wav").unwrap();
    assert!((300..490).contains(&end), "{end}");
}

#[test]
fn numbers_and_keys_trim_and_reset_takes_it_away() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut app = launch(dir.path(), settings.clone(), [1280.0, 800.0]);
    let disabled = |app: &App| {
        app.get_by_role_and_label(Role::Button, "Reset").accesskit_node().is_disabled()
    };
    assert!(disabled(&app));
    type_number(&mut app, "End in milliseconds", "250");
    type_number(&mut app, "Start in milliseconds", "100");
    assert_eq!(trim(&app, "a.wav"), Some((TrimSource::Sample, 100, 250)));
    // Past the end.
    type_number(&mut app, "Start in milliseconds", "9999");
    assert_eq!(trim(&app, "a.wav"), Some((TrimSource::Sample, 249, 250)));
    type_number(&mut app, "Start in milliseconds", "100");
    app.get_by_role_and_label(Role::Splitter, "Trim end").focus();
    app.run_steps(2);
    for _ in 0..3 {
        app.key_press(Key::ArrowLeft);
        app.run_steps(2);
    }
    assert_eq!(trim(&app, "a.wav"), Some((TrimSource::Sample, 100, 247)));
    drop(app);

    // It is part of the project.
    let mut app = launch(dir.path(), settings, [1280.0, 800.0]);
    assert_eq!(trim(&app, "a.wav"), Some((TrimSource::Sample, 100, 247)));
    app.get_by_role_and_label(Role::Button, "a.wav").hover();
    app.run_steps(3);
    assert!(!disabled(&app));
    click(&mut app, Role::Button, "Reset");
    assert_eq!(trim(&app, "a.wav"), None);
    assert!(disabled(&app));
}

#[test]
fn a_length_for_the_category_or_folder_applies_to_all_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut app = launch(dir.path(), settings, [1280.0, 800.0]);
    let kicks = named(library(&app), "a.wav").category;
    let by_category = TrimSource::Category(kicks);
    click(&mut app, Role::CheckBox, CATEGORY);
    // It starts with what is kept now, which shortens nothing yet.
    assert!(library(&app).category_length(kicks).is_some_and(|length| length >= 500_000));
    app.get_by_label("shortens 0 of 4");
    type_number(&mut app, CATEGORY, "200");
    for name in ["a.wav", "b.wav", "c.wav"] {
        assert_eq!(trim(&app, name), Some((by_category, 0, 200)), "{name}");
    }
    app.get_by_label("shortens 4 of 4");
    app.get_by_label_contains("From the category “Kicks”.");
    // Its row says so.
    app.get_by_role_and_label(Role::Button, "b.wav");
    assert_eq!(app.get_all_by_label("0.20 s").count(), 5);

    // The folder goes before the category.
    click(&mut app, Role::Button, "c.wav");
    wait(&mut app, "the other waveform is shown", |app| {
        app.query_by_role_and_label(Role::Splitter, "Trim end").is_some()
    });
    click(&mut app, Role::CheckBox, FOLDER);
    type_number(&mut app, FOLDER, "300");
    let hard = library(&app).structure().unwrap().folder_of(named(library(&app), "c.wav"));
    let by_folder = TrimSource::Folder(hard.unwrap());
    assert_eq!(trim(&app, "c.wav"), Some((by_folder, 0, 300)));
    assert_eq!(trim(&app, "a.wav"), Some((by_category, 0, 200)));
    app.get_by_label("shortens 3 of 4");
    app.get_by_label("shortens 1 of 1");
    app.get_by_label_contains("From the folder “Hard”.");

    // Its own trim goes before both, also if that keeps everything.
    let wave = waveform(&app, "c.wav");
    drag_handle(&mut app, "Trim end", wave.right_center() + vec2(30.0, 0.0));
    let c = named(library(&app), "c.wav");
    assert_eq!(trim(&app, "c.wav"), None);
    let own = library(&app).trim_and_source(c);
    assert!(matches!(own, Some((Trim { start: 0, .. }, TrimSource::Sample))), "{own:?}");
    app.get_by_label("shortens 0 of 1");
    click(&mut app, Role::Button, "Reset");
    assert_eq!(trim(&app, "c.wav"), Some((by_folder, 0, 300)));

    click(&mut app, Role::CheckBox, FOLDER);
    assert_eq!(trim(&app, "c.wav"), Some((by_category, 0, 200)));
    click(&mut app, Role::CheckBox, CATEGORY);
    assert_eq!(trim(&app, "c.wav"), None);
}

#[test]
fn a_missing_file_has_no_editor() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut app = launch(dir.path(), settings, [1280.0, 800.0]);
    click(&mut app, Role::Button, "d.wav");
    wait(&mut app, "the file can't be read", |app| {
        app.query_by_label("This file is missing. It was moved or deleted.").is_some()
            && app.query_by_role_and_label(Role::Button, "Zoom in").is_none()
    });
    assert!(app.query_by_label("Trim end").is_none());
    assert!(app.query_by_label("End in milliseconds").is_none());
    // There is no length to start with.
    click(&mut app, Role::CheckBox, CATEGORY);
    let kicks = named(library(&app), "d.wav").category;
    assert_eq!(library(&app).category_length(kicks), None);
}

/// The boxes of the page end where the sidebar does.
fn assert_nothing_is_pushed_out(app: &App) {
    let sheets = glass::sheets(&app.ctx);
    let (first, last) = (sheets.first().unwrap(), sheets.last().unwrap());
    assert!((first.bottom() - last.bottom()).abs() < 0.6, "{sheets:?}");
}

#[test]
fn the_editor_fits_in_every_window() {
    for (size, least, rows) in [([880.0, 540.0], 80.0, 2), ([1280.0, 800.0], 250.0, 4)] {
        let dir = tempfile::tempdir().unwrap();
        let settings = project(dir.path());
        let mut app = launch(dir.path(), settings, size);
        click(&mut app, Role::CheckBox, CATEGORY);
        click(&mut app, Role::CheckBox, "Longest in folder “Kicks”");
        let wave = waveform(&app, "a.wav");
        assert!(wave.height() >= least, "{size:?}: {wave:?}");
        let mut places = vec![wave];
        for (role, label) in [
            (Role::Button, "Zoom in"),
            (Role::Button, "Show all"),
            (Role::SpinButton, "Start in milliseconds"),
            (Role::SpinButton, "End in milliseconds"),
            (Role::Button, "Reset"),
            (Role::CheckBox, CATEGORY),
            (Role::SpinButton, CATEGORY),
            (Role::CheckBox, "Longest in folder “Kicks”"),
            (Role::SpinButton, "Longest in folder “Kicks”"),
            (Role::Button, "Play"),
            (Role::CheckBox, "Play when selected"),
        ] {
            places.push(app.get_by_role_and_label(role, label).rect());
        }
        for name in ["a.wav", "b.wav", "c.wav", "d.wav"].into_iter().take(rows) {
            places.push(app.get_by_role_and_label(Role::Button, name).rect());
        }
        assert_nothing_is_pushed_out(&app);
        // The test window has a frame of 8 around the app, and a page of 12.
        let page = Rect::from_min_max(wave.min, [size[0] - 20.0, size[1] - 20.0].into());
        for (at, a) in places.iter().enumerate() {
            assert!(page.expand(10.0).contains_rect(*a), "{size:?}: {a:?} in {page:?}");
            for b in &places[at + 1..] {
                assert!(!a.shrink(0.5).intersects(*b), "{size:?}: {a:?} and {b:?}");
            }
        }
    }
}

#[test]
fn a_small_window_has_room_for_a_notice() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut app = launch(dir.path(), settings, [880.0, 540.0]);
    app.key_press(Key::End);
    app.run_steps(2);
    app.key_press(Key::Space);
    wait(&mut app, "reports a problem", |app| {
        app.query_by_label_contains("d.wav can't be played").is_some()
    });
    app.run_steps(10);
    assert!(waveform(&app, "d.wav").height() >= 40.0);
    assert_nothing_is_pushed_out(&app);
    // A file that can be read has more controls. The notice is still there.
    app.key_press(Key::Home);
    app.run_steps(10);
    app.get_by_label_contains("d.wav can't be played");
    assert!(waveform(&app, "a.wav").height() >= 40.0);
    assert_nothing_is_pushed_out(&app);
}
