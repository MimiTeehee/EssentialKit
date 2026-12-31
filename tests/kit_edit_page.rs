//! Edits a drumkit folder from the app.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use eframe::egui::Role;
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{audio_engine::Output, module::Module},
};

type App = Harness<'static, RumbleApp>;

fn app(root: &Path) -> App {
    app_with_live(root, false)
}

fn app_with_live(root: &Path, live_kit_sync: bool) -> App {
    let paths = AppPaths::rooted_at(root.join("data"));
    let unused = AppPaths::rooted_at(root.join("unused"));
    let blank =
        RumbleApp::new(&Default::default(), unused, LoadedSettings::default(), Output::Silent);
    let settings = Settings { last_page: Module::Kit, live_kit_sync, ..Settings::default() };
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut app = Harness::builder().with_size([1300.0, 800.0]).build_ui_state(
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
    app.run_steps(6);
    app
}

fn wait(app: &mut App) {
    for _ in 0..500 {
        app.run_steps(1);
        if !app.state().is_on_kit() {
            return app.run_steps(6);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the work on the kit does not end");
}

fn click(app: &mut App, label: &str) {
    app.get_by_role_and_label(Role::Button, label).click();
    app.run_steps(4);
}

fn sample(kit: &Path, path: &str) {
    let path = kit.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy("tests/fixtures/tone.wav", path).unwrap();
}

fn kit(root: &Path) -> PathBuf {
    let kit = root.join("packs/Old Kit");
    sample(&kit, "Kicks/Kick 1.wav");
    sample(&kit, "Snares/Snare 1.wav");
    fs::write(kit.join("Kicks/pattern.mid"), "midi").unwrap();
    kit
}

#[test]
fn a_drumkit_folder_is_opened_from_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let kit = kit(dir.path());
    let mut app = app(dir.path());
    assert!(app.query_by_role_and_label(Role::Button, "Edit a drumkit…").is_some());
    let ctx = app.ctx.clone();
    app.state_mut().edit_kit(kit.clone(), &ctx);
    assert!(app.state().is_on_kit());
    wait(&mut app);
    assert_eq!(app.state().current(), Module::Kit);
    let library = app.state().library().unwrap();
    let project = library.file();
    assert_eq!(library.samples().len(), 2);
    assert!(app.query_by_role_and_label(Role::Button, "Save to kit").is_some());

    // Once more goes back to the same project.
    app.state_mut().edit_kit(kit, &ctx);
    wait(&mut app);
    assert_eq!(app.state().library().unwrap().file(), project);

    // A folder that can't be used leaves the open kit alone.
    app.state_mut().edit_kit(dir.path().to_path_buf(), &ctx);
    wait(&mut app);
    assert_eq!(app.state().library().unwrap().file(), project);
    assert!(app.query_by_label_contains("The drumkit was not opened").is_some());
}

#[test]
fn changes_are_shown_before_they_are_saved() {
    let dir = tempfile::tempdir().unwrap();
    let kit = kit(dir.path());
    let mut app = app(dir.path());
    let ctx = app.ctx.clone();
    app.state_mut().edit_kit(kit.clone(), &ctx);
    wait(&mut app);
    let mut structure = app.state().library().unwrap().structure().unwrap().clone();
    let kicks = structure.folders().iter().find(|f| f.name == "Kicks").unwrap().id;
    structure.rename(kicks, "Drums").unwrap();
    app.state_mut().library_mut().unwrap().set_structure(structure).unwrap();
    app.run_steps(4);

    click(&mut app, "Save to kit (1)");
    wait(&mut app);
    assert!(app.query_by_label_contains("Save these changes to “Old Kit”?").is_some());
    assert!(app.query_by_label_contains("Kicks is now Drums").is_some());
    click(&mut app, "Cancel");
    assert!(kit.join("Kicks").is_dir());

    click(&mut app, "Save to kit (1)");
    wait(&mut app);
    let window = app.get_all_by_role_and_label(Role::Button, "Save to kit");
    window.last().unwrap().click();
    app.run_steps(4);
    wait(&mut app);
    assert!(kit.join("Drums/Kick 1.wav").is_file() && kit.join("Drums/pattern.mid").is_file());
    assert!(!kit.join("Kicks").exists());
    assert!(app.query_by_label_contains("Saved to").is_some());
    assert!(app.query_by_role_and_label(Role::Button, "Save to kit").is_some(), "nothing is left");

    click(&mut app, "Save to kit");
    wait(&mut app);
    assert!(app.query_by_label_contains("There is nothing to save").is_some());
}

#[test]
fn live_sync_writes_edits_directly_with_backup() {
    let dir = tempfile::tempdir().unwrap();
    let kit = kit(dir.path());
    let mut app = app_with_live(dir.path(), true);
    let ctx = app.ctx.clone();
    app.state_mut().edit_kit(kit.clone(), &ctx);
    wait(&mut app);

    assert!(app.query_by_role_and_label(Role::Button, "Live Sync: Live").is_some());

    // Edit folder name and NFO color; Live Sync should write them automatically after debounce.
    let mut structure = app.state().library().unwrap().structure().unwrap().clone();
    let kicks = structure.folders().iter().find(|f| f.name == "Kicks").unwrap().id;
    structure.rename(kicks, "Drums").unwrap();
    let library = app.state_mut().library_mut().unwrap();
    library.set_structure(structure).unwrap();
    library.set_nfo(Some(kicks), "Color=$0048E5\nTip=Punchy".into());
    app.run_steps(3);

    // Wait past the 800ms debounce and allow the background Live Sync job to complete.
    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(20));
        app.run_steps(1);
        if kit.join("Drums/Kick 1.wav").is_file() && !app.state().is_on_kit() {
            break;
        }
    }
    app.run_steps(4);

    assert!(kit.join("Drums/Kick 1.wav").is_file());
    assert!(kit.join("Drums/pattern.mid").is_file());
    assert!(!kit.join("Kicks").exists());
    let nfo_path = kit.join("Drums.nfo");
    assert!(nfo_path.is_file(), "expected live-synced NFO file at {}", nfo_path.display());
    assert!(fs::read_to_string(&nfo_path).unwrap().contains("Color="));
    assert!(
        app.query_by_label_contains("Save these changes to").is_none(),
        "safe live sync should apply quietly without a confirmation modal"
    );
}

#[test]
fn live_sync_pauses_when_disk_changed_externally() {
    let dir = tempfile::tempdir().unwrap();
    let kit = kit(dir.path());
    let mut app = app_with_live(dir.path(), true);
    let ctx = app.ctx.clone();
    app.state_mut().edit_kit(kit.clone(), &ctx);
    wait(&mut app);

    // Simulate an external tool adding a file inside the kit folder after opening.
    fs::write(kit.join("external_notes.txt"), "edited outside").unwrap();

    // Now make a look edit in EssentialKit and let Live Sync attempt to sync.
    let kicks = app
        .state()
        .library()
        .unwrap()
        .structure()
        .unwrap()
        .folders()
        .iter()
        .find(|f| f.name == "Kicks")
        .unwrap()
        .id;
    app.state_mut().library_mut().unwrap().set_nfo(Some(kicks), "Tip=LiveEdit".into());
    app.run_steps(3);

    for _ in 0..200 {
        std::thread::sleep(Duration::from_millis(20));
        app.run_steps(1);
        if app.query_by_label_contains("Save these changes to “Old Kit”?").is_some() {
            break;
        }
    }
    assert!(
        app.query_by_label_contains("Save these changes to “Old Kit”?").is_some(),
        "external modification must pause Live Sync and ask for confirmation"
    );
    assert!(!kit.join("Kicks.nfo").exists(), "conflict must not write before user approval");
    assert_eq!(app.state().live_sync_state(), essentialkit::ui::kit_edit::LiveSyncState::Conflict);
}
