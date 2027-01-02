//! End-to-end tests driving the real application shell through the Manager: it finds
//! projects of several DAWs, and keeps what the user notes about them.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use egui::{DroppedFile, Event, Key, Modifiers, PointerButton, Role, vec2};
use essentialkit::ui::d3d11_backend::D3d11App as _;
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings},
    core::{
        audio_engine::Output,
        flp_manager::{Phase, Project},
        module::Module,
    },
};

type App = Harness<'static, RumbleApp>;

fn launch(data: &Path, size: [f32; 2]) -> App {
    let paths = AppPaths::rooted_at(data.to_path_buf());
    let mut app = None;
    let mut harness = Harness::builder().with_size(size).build_ui_state(
        move |ui, state: &mut RumbleApp| {
            if app.is_none() {
                app = Some(());
                let loaded = Settings::load(&paths.settings_file);
                *state = RumbleApp::new(ui.ctx(), paths.clone(), loaded, Output::Silent);
                ui.ctx().request_discard("fonts installed");
                return;
            }
            state.draw(ui);
        },
        RumbleApp::new(
            &Default::default(),
            AppPaths::rooted_at(data.join("unused")),
            Default::default(),
            Output::Silent,
        ),
    );
    harness.run_steps(3);
    click(&mut harness, Module::FlpManager.title());
    assert_eq!(harness.state().current(), Module::FlpManager);
    harness
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("it is a folder".to_owned())
    }
}

fn drop_folder(harness: &mut App, folder: &Path) {
    harness.input_mut().dropped_files.push(Arc::new(Dropped(folder.to_path_buf())));
    harness.run_steps(2);
    wait_for_scan(harness);
}

fn wait_for_scan(harness: &mut App) {
    let start = Instant::now();
    while harness.state().flp_manager().is_scanning() {
        assert!(start.elapsed() < Duration::from_secs(15), "timed out waiting for the scan");
        std::thread::sleep(Duration::from_millis(20));
        harness.run_steps(2);
    }
    harness.run_steps(3);
}

fn click(harness: &mut App, button: &str) {
    harness.get_by_role_and_label(Role::Button, button).scroll_to_me();
    harness.run_steps(20);
    harness.get_by_role_and_label(Role::Button, button).click();
    harness.run_steps(3);
}

/// Clicks on the name in a row. Left has the Play button; right has the phase menu.
fn open(harness: &mut App, name: &str) {
    let row = harness.get_by_role_and_label(Role::Button, name).rect();
    let pos = row.left_center() + vec2(80.0, 0.0);
    let button = PointerButton::Primary;
    harness.event(Event::PointerMoved(pos));
    for pressed in [true, false] {
        harness.event(Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE });
    }
    harness.run_steps(3);
}

fn choose(harness: &mut App, combo: &str, choice: &str) {
    harness.get_by_role_and_label(Role::ComboBox, combo).click();
    harness.run_steps(3);
    // The phases are also buttons of the project that is open.
    harness.get_all_by_role_and_label(Role::Button, choice).last().unwrap().click();
    harness.run_steps(3);
}

fn fill(harness: &mut App, role: Role, label: &str, text: &str) {
    let field = harness.get_by_role_and_label(role, label);
    field.scroll_to_me();
    harness.run_steps(20);
    harness.get_by_role_and_label(role, label).click();
    harness.run_steps(2);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(2);
    harness.event(Event::Text(text.to_owned()));
    harness.run_steps(3);
}

fn project(harness: &App, name: &str) -> Project {
    let mut projects = harness.state().flp_manager().projects().iter();
    projects.find(|project| project.name() == name).unwrap().clone()
}

fn is_listed(harness: &App, name: &str) -> bool {
    harness.query_by_role_and_label(Role::Button, name).is_some()
}

/// A folder with projects of four DAWs, one of a type that isn't known, and
/// things that are no projects.
fn music(root: &Path) -> PathBuf {
    let folder = root.join("music");
    fs::create_dir_all(folder.join("Album/Backup")).unwrap();
    for name in [
        "Sunrise.flp",
        "Midnight.als",
        "Album/Opener.cpr",
        "Album/Closer.rpp",
        "Strange.xyz",
        "Album/Backup/Sunrise.flp",
        "Sunrise.wav",
    ] {
        fs::write(folder.join(name), name).unwrap();
    }
    folder
}

fn contents(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(contents(&path));
        } else {
            files.push((path.clone(), fs::read(&path).unwrap()));
        }
    }
    files.sort();
    files
}

#[test]
fn projects_of_any_daw_are_tracked_and_kept() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("app");
    let folder = music(root.path());
    let before = contents(&folder);

    let mut harness = launch(&data, [1280.0, 800.0]);
    harness.get_by_label("Keep track of your music projects");
    drop_folder(&mut harness, &folder);
    let mut found: Vec<_> = harness
        .state()
        .flp_manager()
        .projects()
        .iter()
        .map(|project| (project.name(), project.daw.clone()))
        .collect();
    found.sort();
    let known = [
        ("Closer", "REAPER"),
        ("Midnight", "Ableton Live"),
        ("Opener", "Cubase"),
        ("Sunrise", "FL Studio"),
    ];
    assert_eq!(found, known.map(|(name, daw)| (name.to_owned(), daw.to_owned())));

    choose(&mut harness, "Phase of Midnight: Melody", "Mixing");
    assert_eq!(project(&harness, "Midnight").phase, Phase::Mixing);

    open(&mut harness, "Sunrise");
    click(&mut harness, "Finished");
    assert_eq!(project(&harness, "Sunrise").phase, Phase::Finished);
    click(&mut harness, "Arranging");

    fill(&mut harness, Role::TextInput, "Deadline", "2020-02-30");
    fill(&mut harness, Role::TextInput, "BPM", "fast");
    fill(&mut harness, Role::TextInput, "Key", "f#m");
    harness.get_by_label_contains("Not saved: write YYYY-MM-DD");
    harness.get_by_label_contains("The BPM is not saved");
    let sunrise = project(&harness, "Sunrise");
    assert_eq!((sunrise.deadline, sunrise.own_bpm), (None, None));
    assert_eq!(sunrise.own_key.as_deref(), Some("F# minor"));
    fill(&mut harness, Role::TextInput, "Deadline", "2020-02-28");
    fill(&mut harness, Role::TextInput, "BPM", "141.5");
    harness.get_by_label("Overdue 2020-02-28");

    fill(&mut harness, Role::TextInput, "New to-do", "Louder 808");
    harness.key_press(Key::Enter);
    harness.run_steps(3);
    fill(&mut harness, Role::TextInput, "New to-do", "Second verse");
    click(&mut harness, "Add");
    harness.get_by_role_and_label(Role::CheckBox, "Louder 808").click();
    harness.run_steps(3);
    harness.get_by_label("1/2 to-dos");
    fill(&mut harness, Role::MultilineTextInput, "Notes", "Ask Mia for vocals");

    // Closed right after typing.
    harness.state_mut().on_exit();
    drop(harness);

    let mut harness = launch(&data, [1280.0, 800.0]);
    assert_eq!(project(&harness, "Midnight").phase, Phase::Mixing);
    open(&mut harness, "Sunrise");
    let sunrise = project(&harness, "Sunrise");
    assert_eq!(sunrise.phase, Phase::Arranging);
    assert_eq!(sunrise.deadline.as_deref(), Some("2020-02-28"));
    assert_eq!((sunrise.bpm(), sunrise.key()), (Some(141.5), Some("F# minor")));
    assert_eq!(sunrise.notes, "Ask Mia for vocals");
    let todos: Vec<_> = sunrise.todos.iter().map(|t| (t.text.as_str(), t.done)).collect();
    assert_eq!(todos, [("Louder 808", true), ("Second verse", false)]);
    click(&mut harness, "Remove to-do Louder 808");
    assert_eq!(project(&harness, "Sunrise").todos.len(), 1);

    assert_eq!(contents(&folder), before, "project files are only read");
}

#[test]
fn the_list_is_filtered_and_takes_other_file_types() {
    let root = tempfile::tempdir().unwrap();
    let folder = music(root.path());
    let mut harness = launch(&root.path().join("app"), [1280.0, 800.0]);
    drop_folder(&mut harness, &folder);

    click(&mut harness, "Options");
    fill(&mut harness, Role::TextInput, "Other file types", "*.XYZ");
    click(&mut harness, "Add file type");
    wait_for_scan(&mut harness);
    assert_eq!(project(&harness, "Strange").daw, "XYZ");
    assert_eq!(harness.state().settings().flp_manager.types, ["xyz"]);

    choose(&mut harness, "Phase of Opener: Melody", "Mastering");
    click(&mut harness, "Mastering 1");
    assert!(is_listed(&harness, "Opener") && !is_listed(&harness, "Closer"));
    click(&mut harness, "All 5");
    choose(&mut harness, "Order: Sort: Last modified", "Phase");
    let top = |name| harness.get_by_role_and_label(Role::Button, name).rect().top();
    assert!(top("Closer") < top("Opener"));

    fill(&mut harness, Role::TextInput, "Search projects", "MID");
    assert!(is_listed(&harness, "Midnight") && !is_listed(&harness, "Opener"));
    fill(&mut harness, Role::TextInput, "Search projects", "no such song");
    click(&mut harness, "Show all projects");
    assert!(is_listed(&harness, "Opener"));

    open(&mut harness, "Closer");
    click(&mut harness, "Hide");
    harness.get_by_role_and_label(Role::CheckBox, "Show hidden").click();
    harness.run_steps(3);
    assert!(!is_listed(&harness, "Closer"));
    click(&mut harness, "Show again");
    assert!(is_listed(&harness, "Closer"));

    choose(&mut harness, "DAW: All DAWs", "Cubase");
    assert!(is_listed(&harness, "Opener") && !is_listed(&harness, "Closer"));
}

#[test]
fn notes_of_a_removed_file_stay_until_they_are_removed() {
    let root = tempfile::tempdir().unwrap();
    let folder = music(root.path());
    // Too narrow for the list and a project beside each other.
    let mut harness = launch(&root.path().join("app"), [860.0, 800.0]);
    drop_folder(&mut harness, &folder);

    open(&mut harness, "Midnight");
    fill(&mut harness, Role::MultilineTextInput, "Notes", "Never lose this");
    fs::remove_file(folder.join("Midnight.als")).unwrap();
    fs::remove_file(folder.join("Album/Closer.rpp")).unwrap();
    click(&mut harness, "Open in Ableton Live");
    harness.get_by_label_contains("The project file is not there any more");
    assert!(project(&harness, "Midnight").missing);

    click(&mut harness, "Scan projects");
    wait_for_scan(&mut harness);
    let midnight = project(&harness, "Midnight");
    assert!(midnight.missing);
    assert_eq!(midnight.notes, "Never lose this");
    assert_eq!(harness.state().flp_manager().projects().len(), 3, "nothing was noted on Closer");

    click(&mut harness, "All projects");
    harness.get_by_label("File missing");
    open(&mut harness, "Midnight");
    click(&mut harness, "Remove from list");
    assert!(!is_listed(&harness, "Midnight") && is_listed(&harness, "Opener"));

    // A scan would find this one again, unless its folder is not looked through any more.
    choose(&mut harness, "Phase of Opener: Melody", "Mixing");
    open(&mut harness, "Opener");
    assert!(!is_listed(&harness, "Remove from list"));
    click(&mut harness, "All projects");
    click(&mut harness, "music");
    wait_for_scan(&mut harness);
    open(&mut harness, "Opener");
    assert!(!project(&harness, "Opener").missing);
    click(&mut harness, "Remove from list");
    assert!(harness.state().flp_manager().projects().is_empty());
    assert!(folder.join("Album/Opener.cpr").is_file());
}

#[test]
fn a_second_window_says_that_it_keeps_no_notes() {
    let root = tempfile::tempdir().unwrap();
    let folder = music(root.path());
    let data = root.path().join("app");
    let mut first = launch(&data, [1280.0, 800.0]);
    drop_folder(&mut first, &folder);
    assert!(first.query_by_label_contains("made here are not saved").is_none());
    let second = launch(&data, [1280.0, 800.0]);
    second.get_by_label_contains("The app is open in another window");
    second.get_by_label_contains("made here are not saved");
}

#[test]
fn folders_come_from_the_scanner_and_broken_notes_are_reported() {
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("app");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("flp-manager.toml"), "projects = [broken").unwrap();
    // Settings of a version that didn't have this page.
    let folder = music(root.path());
    let settings = format!("[flp_scanner]\nflp_dirs = ['{}']\n", folder.display());
    fs::write(data.join("settings.toml"), settings).unwrap();

    let mut harness = launch(&data, [1280.0, 800.0]);
    harness.get_by_label_contains("The Manager's notes could not be understood");
    click(&mut harness, "Use my Scanner folders");
    wait_for_scan(&mut harness);
    assert_eq!(harness.state().settings().flp_manager.folders, [folder]);
    assert_eq!(harness.state().flp_manager().projects().len(), 4);

    // A folder in the way of the file: the notes are not saved, and the user hears about it.
    let file = data.join("flp-manager.toml");
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    choose(&mut harness, "Phase of Opener: Melody", "Mixing");
    std::thread::sleep(Duration::from_millis(700));
    harness.run_steps(3);
    harness.get_by_label_contains("Your project notes were not saved");
    fs::remove_dir(&file).unwrap();
    harness.state_mut().on_exit();
    drop(harness);
    let harness = launch(&data, [1280.0, 800.0]);
    assert_eq!(project(&harness, "Opener").phase, Phase::Mixing);
}
