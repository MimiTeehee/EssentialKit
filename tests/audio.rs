//! Plays samples in the real application shell, on a silent output.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use eframe::egui::{Key, Modifiers, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::{Output, Status},
        audio_trim::Trim,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::Library,
        module::Module,
    },
};

type App = Harness<'static, RumbleApp>;

/// A project with three samples: a.wav and b.mp3 play, c.wav has been deleted.
fn project(root: &Path) -> Settings {
    let kit = root.join("kit");
    fs::create_dir_all(&kit).unwrap();
    for (name, fixture) in [("a.wav", "tone.wav"), ("b.mp3", "tone.mp3"), ("c.wav", "tone.wav")] {
        fs::copy(Path::new("tests/fixtures").join(fixture), kit.join(name)).unwrap();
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
    assert_eq!(library.samples().len(), 3);
    fs::remove_file(kit.join("c.wav")).unwrap();
    Settings {
        open_project: Some(library.file().to_path_buf()),
        last_page: Module::Library,
        ..Settings::default()
    }
}

fn launch(root: &Path, settings: Settings) -> App {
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

fn wait(harness: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let since = Instant::now();
    while !done(harness) {
        assert!(since.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(2));
        harness.step();
    }
    harness.run_steps(2);
}

fn status(harness: &App) -> Status {
    harness.state().audio().player.status()
}

/// Name of the sample that was played last.
fn playing(harness: &App) -> String {
    let id = harness.state().audio().player.sample().expect("nothing was played");
    harness.state().library().unwrap().sample(id).unwrap().info.name.clone()
}

fn press(harness: &mut App, key: Key) {
    harness.key_press(key);
    harness.run_steps(2);
}

#[test]
fn samples_play_from_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut harness = launch(dir.path(), settings);

    harness.get_by_label("a.wav").click();
    harness.run_steps(2);
    wait(&mut harness, "plays when selected", |h| status(h) == Status::Playing);
    assert_eq!(playing(&harness), "a.wav");
    press(&mut harness, Key::Space);
    assert_eq!(status(&harness), Status::Paused);
    let held = harness.state().audio().player.position();
    std::thread::sleep(Duration::from_millis(60));
    let later = harness.state().audio().player.position();
    // The fade out is 5 ms.
    assert!((later - held) < 0.05, "{held} {later}");
    press(&mut harness, Key::Space);
    assert_eq!(status(&harness), Status::Playing);
    wait(&mut harness, "ends by itself", |h| status(h) == Status::Stopped);

    press(&mut harness, Key::ArrowDown);
    assert_eq!(playing(&harness), "b.mp3");
    wait(&mut harness, "plays the next", |h| status(h) == Status::Playing);
    harness.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    harness.run_steps(2);
    assert_eq!(status(&harness), Status::Stopped);

    // The missing one says so.
    press(&mut harness, Key::End);
    wait(&mut harness, "reports a problem", |h| {
        h.query_by_label_contains("c.wav can't be played").is_some()
    });
    press(&mut harness, Key::Home);
    assert_eq!(playing(&harness), "a.wav");
    wait(&mut harness, "the problem is over", |h| {
        h.query_by_label_contains("can't be played").is_none()
    });

    // Typing a space into the search does not play anything.
    harness.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::F);
    harness.run_steps(2);
    press(&mut harness, Key::Space);
    assert_eq!(status(&harness), Status::Stopped);
}

#[test]
fn selecting_is_silent_when_the_user_wants_that() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = project(dir.path());
    settings.audio.play_on_select = false;
    settings.audio.volume = 35;
    let mut harness = launch(dir.path(), settings);
    assert_eq!(harness.state().audio().volume(), 35);
    harness.get_by_label("a.wav").click();
    harness.run_steps(3);
    press(&mut harness, Key::ArrowDown);
    assert_eq!(harness.state().audio().player.sample(), None);
    // The details have their own controls.
    harness.get_by_role_and_label(Role::Button, "Play").click();
    harness.run_steps(2);
    assert_eq!(playing(&harness), "b.mp3");
    wait(&mut harness, "plays", |h| status(h) == Status::Playing);
    harness.get_by_role_and_label(Role::Button, "Stop").click();
    harness.run_steps(2);
    assert_eq!(status(&harness), Status::Stopped);
}

#[test]
fn the_audio_page_plays_seeks_and_zooms() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = project(dir.path());
    settings.last_page = Module::AudioPreview;
    let mut harness = launch(dir.path(), settings);
    let cache = dir.path().join("data/waveforms");
    wait(&mut harness, "the waveforms are cached", |_| {
        fs::read_dir(&cache).is_ok_and(|files| files.count() == 2)
    });
    wait(&mut harness, "the waveform is shown", |h| {
        h.query_by_role_and_label(Role::Button, "Zoom in").is_some()
    });
    // A click in the middle starts there.
    harness.get_by_label("Waveform of a.wav").click();
    harness.run_steps(2);
    wait(&mut harness, "plays", |h| status(h) == Status::Playing);
    let position = harness.state().audio().player.position();
    assert!((0.24..0.45).contains(&position), "{position}");
    press(&mut harness, Key::Space);
    assert_eq!(status(&harness), Status::Paused);
    for _ in 0..12 {
        harness.get_by_role_and_label(Role::Button, "Zoom in").click();
        harness.run_steps(2);
    }
    harness.get_by_role_and_label(Role::Button, "Show all").click();
    harness.run_steps(2);

    harness.get_by_role_and_label(Role::Button, "Next").click();
    harness.run_steps(2);
    assert_eq!(playing(&harness), "b.mp3");
    harness.get_by_role_and_label(Role::Button, "a.wav").click();
    harness.run_steps(2);
    assert_eq!(playing(&harness), "a.wav");

    // Closing the project ends playback.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num2);
    harness.run_steps(2);
    harness.get_by_label("Project").click();
    harness.run_steps(2);
    harness.get_by_label("Close project").click();
    harness.run_steps(2);
    assert_eq!(harness.state().audio().player.sample(), None);
}

#[test]
fn the_pads_of_the_dashboard_play_one_sample_after_another() {
    let dir = tempfile::tempdir().unwrap();
    let settings = Settings { last_page: Module::Dashboard, ..project(dir.path()) };
    let mut harness = launch(dir.path(), settings);
    let level = |harness: &App| harness.state().audio().level();
    assert_eq!(level(&harness), 0.0);

    // Everything is in the same category here, so there is one pad.
    harness.get_by_label("Pad Other").click();
    harness.run_steps(2);
    let first = playing(&harness);
    wait(&mut harness, "the pad lights up", |h| level(h) > 0.0);
    wait(&mut harness, "goes out after the sound", |h| {
        status(h) == Status::Stopped && level(h) == 0.0
    });
    harness.get_by_label("Pad Other").click();
    harness.run_steps(2);
    // The deleted c.wav is not among them.
    let mut both = [first, playing(&harness)];
    both.sort();
    assert_eq!(both, ["a.wav", "b.mp3"]);
}

#[test]
fn a_trimmed_sample_plays_only_what_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let settings = project(dir.path());
    let mut library = Library::open(settings.open_project.as_ref().unwrap()).unwrap();
    let id = library.samples().iter().find(|sample| sample.info.name == "a.wav").unwrap().id;
    library.set_trim(id, Some(Trim::from_seconds(0.1, 0.4))).unwrap();
    drop(library);
    let mut harness = launch(dir.path(), settings);
    harness.get_by_label("a.wav").click();
    harness.run_steps(2);
    wait(&mut harness, "plays when selected", |h| status(h) == Status::Playing);
    press(&mut harness, Key::Space);
    assert_eq!(status(&harness), Status::Paused);
    let position = harness.state().audio().player.position();
    assert!((0.1..0.4).contains(&position), "{position}");
    assert!(harness.query_by_label_contains(" s / 0.30 s").is_some(), "the clock");
    press(&mut harness, Key::Space);
    wait(&mut harness, "ends by itself", |h| status(h) == Status::Stopped);
}
