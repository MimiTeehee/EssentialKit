//! Finds and removes samples that sound the same, in the real shell.

use std::{
    f32::consts::TAU,
    fs,
    path::Path,
    time::{Duration, Instant},
};

use eframe::egui::{Role, accesskit::Toggled};
use egui_kittest::{Harness, kittest::NodeT, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::Library,
        module::Module,
    },
};

type App = Harness<'static, RumbleApp>;

fn wav(path: &Path, audio: impl Iterator<Item = f32>) {
    let data: Vec<u8> = audio.flat_map(|value| ((value * 32_000.0) as i16).to_le_bytes()).collect();
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data.len() as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend(44_100_u32.to_le_bytes());
    bytes.extend(88_200_u32.to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    fs::write(path, bytes).unwrap();
}

/// A kick that falls from 200 Hz to `end`.
fn kick(end: f32, volume: f32) -> impl Iterator<Item = f32> {
    let mut turn = 0.0;
    (0..13_000).map(move |index| {
        let time = index as f32 / 44_100.0;
        turn += TAU * (end + (200.0 - end) * (-time * 30.0).exp()) / 44_100.0;
        turn.sin() * (-time * 12.0).exp() * volume
    })
}

/// "Kicks" has a kick and a quieter copy, "Other" a copy after some silence, and
/// two sounds of their own.
fn launch(root: &Path) -> App {
    let kit = root.join("kit");
    fs::create_dir_all(&kit).unwrap();
    wav(&kit.join("Kick A.wav"), kick(50.0, 0.9).chain((0..4000).map(|_| 0.0)));
    wav(&kit.join("Kick B.wav"), kick(50.0, 0.4));
    wav(&kit.join("Boom.wav"), (0..900).map(|_| 0.0).chain(kick(50.0, 0.7)));
    wav(&kit.join("Kick C.wav"), kick(90.0, 0.9));
    fs::copy("tests/fixtures/tone.wav", kit.join("Tone.wav")).unwrap();
    let mut library =
        Library::create(root, "Copies", &["Kicks".to_owned(), "Other".to_owned()]).unwrap();
    let request = ImportRequest {
        sources: vec![kit],
        mode: ImportMode::Reference,
        keep_folders: true,
        project_folder: library.folder().to_path_buf(),
        known: library.source_keys(),
    };
    for event in &ImportJob::start(request, || {}).unwrap().events {
        if let ImportEvent::Samples(samples) = event {
            library.add_samples(samples, true).unwrap();
        }
    }
    assert_eq!(library.samples().len(), 5);
    let settings = Settings {
        open_project: Some(library.file()),
        last_page: Module::Library,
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

fn click(harness: &mut App, name: &str) {
    harness.get_by_role_and_label(Role::Button, name).click();
    harness.run_steps(3);
}

fn wait_for(harness: &mut App, text: &str) {
    let since = Instant::now();
    while harness.query_by_label_contains(text).is_none() {
        assert!(since.elapsed() < Duration::from_secs(20), "{text}");
        std::thread::sleep(Duration::from_millis(5));
        harness.step();
    }
    harness.run_steps(3);
}

fn ticked(harness: &App, name: &str) -> bool {
    let node = harness.get_by_role_and_label(Role::CheckBox, name);
    node.accesskit_node().toggled() == Some(Toggled::True)
}

fn names(harness: &App) -> Vec<String> {
    let library = harness.state().library().unwrap();
    let mut names: Vec<_> =
        library.samples().iter().map(|sample| sample.info.name.clone()).collect();
    names.sort();
    names
}

#[test]
fn copies_are_found_and_removed_from_the_project_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    click(&mut harness, "Find duplicates");
    wait_for(&mut harness, "1 sound is there more than once");
    // The largest file is the one to keep.
    let boxes = ["Kick A.wav", "Kick B.wav", "Boom.wav"].map(|name| ticked(&harness, name));
    assert_eq!(boxes, [false, true, true]);
    assert!(harness.query_by_role_and_label(Role::CheckBox, "Kick C.wav").is_none());
    assert!(harness.query_by_role_and_label(Role::CheckBox, "Tone.wav").is_none());

    // It says so when nothing would be left.
    harness.get_by_role_and_label(Role::CheckBox, "Kick A.wav").click();
    harness.run_steps(3);
    assert!(harness.query_by_label_contains("none of them would stay").is_some());
    click(&mut harness, "Untick all");
    assert!(harness.query_by_label_contains("none of them would stay").is_none());
    assert!(harness.query_by_label_contains("Remove 3").is_none());
    click(&mut harness, "Tick all copies");
    assert_eq!(names(&harness).len(), 5);
    click(&mut harness, "Remove 2 samples from project");
    assert_eq!(names(&harness), ["Kick A.wav", "Kick C.wav", "Tone.wav"]);
    assert!(harness.query_by_label_contains("2 samples removed from the project").is_some());
    assert!(harness.query_by_label("Tick all copies").is_none(), "the window is closed");
    assert_eq!(fs::read_dir(dir.path().join("kit")).unwrap().count(), 5, "files stay");

    click(&mut harness, "Find duplicates");
    wait_for(&mut harness, "No duplicates among the 3 samples");
    click(&mut harness, "Close");
    assert_eq!(names(&harness).len(), 3);
}

#[test]
fn one_category_can_be_searched_and_copies_can_be_played() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    harness.get_by_role_and_label(Role::Button, "Kicks, 3").click_secondary();
    harness.run_steps(3);
    click(&mut harness, "Find duplicates in it");
    wait_for(&mut harness, "1 sound is there more than once");
    assert!(harness.query_by_label("Duplicates in “Kicks”").is_some());
    assert!(harness.query_by_role_and_label(Role::CheckBox, "Boom.wav").is_none());

    let play = harness.get_all_by_role_and_label(Role::Button, "Play");
    play.last().unwrap().click();
    harness.run_steps(3);
    let id = harness.state().audio().player.sample().expect("something plays");
    let name = &harness.state().library().unwrap().sample(id).unwrap().info.name;
    assert_eq!(name, "Kick B.wav");

    harness.get_by_label("Nearly the same too").click();
    harness.run_steps(3);
    assert!(ticked(&harness, "Kick B.wav"));
    click(&mut harness, "Close");
    assert_eq!(names(&harness).len(), 5, "closing removes nothing");
}
