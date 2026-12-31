//! Drives the real application shell without a window: clicks, shortcuts,
//! and what ends up on disk.

use std::path::Path;

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings, ThemeChoice},
    core::{audio_engine::Output, module::Module},
};

fn launch(data: &Path) -> Harness<'static, RumbleApp> {
    launch_sized(data, [1280.0, 800.0])
}

fn launch_sized(data: &Path, size: [f32; 2]) -> Harness<'static, RumbleApp> {
    let paths = AppPaths::rooted_at(data.to_path_buf());
    let mut app = None;
    Harness::builder().with_size(size).build_ui_state(
        move |ui, state: &mut RumbleApp| {
            // The harness has no creation hook, so fonts and style are set by
            // constructing the app against the harness context on first run.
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
    )
}

/// Runs frames until pending settings have been written.
fn settle(harness: &mut Harness<'_, RumbleApp>) {
    harness.run_steps(2);
    std::thread::sleep(std::time::Duration::from_millis(700));
    harness.run_steps(2);
}

#[test]
fn sidebar_opens_every_module() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    harness.run_steps(3);
    for module in Module::ALL {
        // Start from a page without tiles, so only the sidebar row matches.
        let away = if module == Module::Library { Key::Num3 } else { Key::Num2 };
        harness.key_press_modifiers(Modifiers::COMMAND, away);
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::Button, module.title()).click();
        harness.run_steps(3);
        assert_eq!(harness.state().current(), module);
    }
}

#[test]
fn shortcuts_open_modules_and_collapse_the_sidebar() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    harness.run_steps(3);
    let ctrl = Modifiers::COMMAND;
    let ctrl_shift = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    let keys = [
        (ctrl, Key::Num1),
        (ctrl, Key::L),
        (ctrl_shift, Key::O),
        (ctrl_shift, Key::M),
        (ctrl, Key::K),
        (ctrl, Key::Num2),
        (ctrl, Key::Num3),
        (ctrl, Key::Num4),
        (ctrl, Key::Num5),
        (ctrl, Key::Num6),
        (ctrl, Key::Num7),
        (ctrl, Key::Num8),
        (ctrl, Key::Num9),
        (ctrl, Key::Num0),
    ];
    for ((mods, key), module) in keys.into_iter().zip(Module::ALL).rev() {
        harness.key_press_modifiers(mods, key);
        harness.run_steps(2);
        assert_eq!(harness.state().current(), module);
    }
    // The preview is a part of the Manager.
    harness.key_press_modifiers(ctrl_shift, Key::P);
    harness.run_steps(2);
    assert_eq!(harness.state().current(), Module::FlpManager);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::B);
    harness.run_steps(2);
    assert!(harness.state().settings().sidebar_collapsed);
}

#[test]
fn shortcuts_can_be_changed() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    harness.run_steps(3);
    let press = |harness: &mut Harness<'_, RumbleApp>, modifiers, key| {
        harness.key_press_modifiers(modifiers, key);
        harness.run_steps(3);
    };
    press(&mut harness, Modifiers::COMMAND, Key::Num0);
    harness.get_by_role_and_label(Role::Button, "Shortcuts & Data").click();
    harness.run_steps(3);
    let change = |harness: &mut Harness<'_, RumbleApp>, keys: &str| {
        harness.get_by_role_and_label(Role::Button, keys).scroll_to_me();
        harness.run_steps(20);
        harness.get_by_role_and_label(Role::Button, keys).click();
        harness.run_steps(3);
    };
    // Keys for the sidebar that open the Library now.
    change(&mut harness, "Ctrl+B");
    press(&mut harness, Modifiers::COMMAND, Key::Num2);
    assert_eq!(harness.state().current(), Module::Settings, "the window keeps the keys");
    harness.get_by_label_contains("These are the keys for “Library”");
    harness.get_by_label("Save keys").click();
    harness.run_steps(3);
    press(&mut harness, Modifiers::COMMAND, Key::Num2);
    assert_eq!(harness.state().current(), Module::Settings);
    assert!(harness.state().settings().sidebar_collapsed);
    press(&mut harness, Modifiers::COMMAND, Key::B);
    assert!(harness.state().settings().sidebar_collapsed, "the old keys do nothing");

    // A plain letter works, but not while it is being typed.
    change(&mut harness, "None");
    press(&mut harness, Modifiers::NONE, Key::L);
    harness.get_by_label("Save keys").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Kit Defaults").click();
    harness.run_steps(3);
    let list = harness.get_by_role(Role::MultilineTextInput);
    list.scroll_to_me();
    harness.run_steps(20);
    harness.get_by_role(Role::MultilineTextInput).click();
    harness.run_steps(3);
    press(&mut harness, Modifiers::NONE, Key::L);
    assert_eq!(harness.state().current(), Module::Settings);
    press(&mut harness, Modifiers::NONE, Key::Escape);
    settle(&mut harness);
    drop(harness);

    let mut harness = launch(dir.path());
    harness.run_steps(3);
    press(&mut harness, Modifiers::NONE, Key::L);
    assert_eq!(harness.state().current(), Module::Library);
}

#[test]
fn choices_survive_a_restart_and_can_be_reset() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    harness.run_steps(3);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num0);
    harness.run_steps(2);
    harness.get_by_label("Light").click();
    harness.run_steps(2);
    settle(&mut harness);
    drop(harness);

    let mut harness = launch(dir.path());
    harness.run_steps(3);
    assert_eq!(harness.state().settings().theme, ThemeChoice::Light);
    assert_eq!(harness.state().current(), Module::Settings);

    harness.get_by_role_and_label(Role::Button, "Shortcuts & Data").click();
    harness.run_steps(3);
    harness.get_by_label("Reset settings…").scroll_to_me();
    harness.run_steps(20);
    harness.get_by_label("Reset settings…").click();
    harness.run_steps(3);
    harness.get_by_label("Reset settings").click();
    settle(&mut harness);
    let on_disk = Settings::load(&dir.path().join("settings.toml")).settings;
    assert_eq!(on_disk.theme, ThemeChoice::Dark);
}

/// Tiling window managers ignore the minimum window size.
#[test]
fn short_windows_keep_every_module_reachable() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch_sized(dir.path(), [944.0, 380.0]);
    harness.run_steps(3);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num2);
    harness.run_steps(2);
    let collapse = harness.get_by_label("Collapse sidebar").rect();
    assert!(collapse.bottom() <= 380.0, "collapse button is off screen: {collapse:?}");
    let settings = harness.get_by_role_and_label(Role::Button, "Settings");
    assert!(
        settings.rect().top() >= collapse.bottom() - 1.0 && settings.rect().bottom() <= 380.0,
        "Settings should sit under the collapse button inside the footer: settings={:?} collapse={:?}",
        settings.rect(),
        collapse
    );
    settings.click();
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::Settings);
}

fn point(harness: &mut Harness<'_, RumbleApp>, at: Pos2) {
    harness.event(Event::PointerMoved(at));
    harness.run_steps(1);
}

fn button(harness: &mut Harness<'_, RumbleApp>, pos: Pos2, pressed: bool, modifiers: Modifiers) {
    harness.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers });
    harness.run_steps(1);
}

fn click_row(harness: &mut Harness<'_, RumbleApp>, name: &str) {
    let at = harness.get_by_label(name).rect().center();
    point(harness, at);
    button(harness, at, true, Modifiers::NONE);
    button(harness, at, false, Modifiers::NONE);
    harness.run_steps(2);
}

fn category_of(harness: &Harness<'_, RumbleApp>, name: &str) -> String {
    let library = harness.state().library().unwrap();
    let sample = library.samples().iter().find(|sample| sample.info.name == name).unwrap();
    library.category(sample.category).unwrap().name.clone()
}

/// The whole of phase 2 as a user does it.
#[test]
fn a_folder_becomes_an_organized_project() {
    let dir = tempfile::tempdir().unwrap();
    let kit = dir.path().join("Night Kit");
    std::fs::create_dir(&kit).unwrap();
    let tone = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    for name in ["Kick 1.wav", "Kick 2.wav", "Clap 1.wav", "Strange.wav"] {
        std::fs::copy(&tone, kit.join(name)).unwrap();
    }
    std::fs::write(kit.join("notes.txt"), "hi").unwrap();
    let data = dir.path().join("data");

    let mut harness = launch(&data);
    harness.run_steps(3);
    harness.state_mut().offer_import(vec![kit.clone()]);
    harness.run_steps(3);
    // The name comes from the folder.
    harness.get_by_label("Create project").click();
    harness.run_steps(3);
    harness.get_by_label("Start import").click();
    harness.run_steps(3);
    for _ in 0..200 {
        if !harness.state().is_importing() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        harness.run_steps(1);
    }
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::Library);
    assert_eq!(harness.state().library().unwrap().name(), "Night Kit");
    assert_eq!(harness.state().library().unwrap().samples().len(), 4);
    assert_eq!(category_of(&harness, "Kick 1.wav"), "Kicks");
    harness.get_by_label("4 samples imported, 1 not supported.");
    harness.get_by_label("Show details").click();
    harness.run_steps(3);
    harness.get_by_label("Close").click();
    harness.run_steps(3);

    // Drag a sample onto a category.
    let from = harness.get_by_label("Strange.wav").rect().center();
    let to = harness.get_by_label("FX, 0").rect().center();
    point(&mut harness, from);
    button(&mut harness, from, true, Modifiers::NONE);
    point(&mut harness, from.lerp(to, 0.5));
    point(&mut harness, to);
    button(&mut harness, to, false, Modifiers::NONE);
    harness.run_steps(2);
    assert_eq!(category_of(&harness, "Strange.wav"), "FX");

    // Filter, select everything shown, and remove it.
    harness.get_by_label("Kicks, 2").click();
    harness.run_steps(3);
    assert!(harness.query_by_label("Clap 1.wav").is_none());
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(2);
    harness.key_press(Key::Delete);
    harness.run_steps(3);
    assert_eq!(harness.state().library().unwrap().samples().len(), 4, "asks first");
    harness.get_by_label("Remove").click();
    harness.run_steps(3);
    assert_eq!(harness.state().library().unwrap().samples().len(), 2);
    assert_eq!(std::fs::read_dir(&kit).unwrap().count(), 5, "originals are untouched");

    harness.get_by_label("All samples, 2").click();
    harness.run_steps(2);
    click_row(&mut harness, "Clap 1.wav");
    harness.get_by_label("Original file, not copied");

    // Everything is there after a restart, without saving.
    settle(&mut harness);
    drop(harness);
    let mut harness = launch(&data);
    harness.run_steps(3);
    assert_eq!(harness.state().library().unwrap().samples().len(), 2);
    assert_eq!(category_of(&harness, "Strange.wav"), "FX");
}

/// Runs frames until imports, renames and folder checks are done.
fn wait(harness: &mut Harness<'_, RumbleApp>) {
    for _ in 0..300 {
        std::thread::sleep(std::time::Duration::from_millis(5));
        harness.run_steps(1);
        if !harness.state().is_importing() && !harness.state().is_renaming() {
            break;
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(60));
    harness.run_steps(4);
}

fn name_of(harness: &Harness<'_, RumbleApp>, original: &str) -> String {
    let library = harness.state().library().unwrap();
    let sample = library.samples().iter().find(|s| s.original_name == original).unwrap();
    sample.info.name.clone()
}

/// Opens an app with a project of samples copied from a folder.
fn launch_with(dir: &Path, names: &[&str], size: [f32; 2]) -> Harness<'static, RumbleApp> {
    let kit = dir.join("Night Kit");
    std::fs::create_dir(&kit).unwrap();
    let tone = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    for name in names {
        std::fs::copy(&tone, kit.join(name)).unwrap();
    }
    let mut harness = launch_sized(&dir.join("data"), size);
    harness.run_steps(3);
    harness.state_mut().offer_import(vec![kit]);
    harness.run_steps(3);
    harness.get_by_label("Create project").click();
    harness.run_steps(3);
    harness.get_by_label("Start import").click();
    harness.run_steps(3);
    wait(&mut harness);
    assert_eq!(harness.state().library().unwrap().samples().len(), names.len());
    harness
}

/// The heart of phase 3 as a user does it.
#[test]
fn samples_are_renamed_by_rules_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["Clap 1.wav", "Diddy Clap Amazing.wav", "Hard Snare 03.wav", "Clap.wav"];
    let mut harness = launch_with(dir.path(), &names, [1280.0, 900.0]);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num3);
    wait(&mut harness);
    harness.get_by_label("CLAP - DIDDY.wav");
    harness.get_by_label("Needs review 1");
    harness.get_by_role_and_label(Role::Button, "Rename 3 samples").click();
    harness.run_steps(2);
    wait(&mut harness);
    assert_eq!(name_of(&harness, "Clap 1.wav"), "CLAP - ONE.wav");
    assert_eq!(name_of(&harness, "Diddy Clap Amazing.wav"), "CLAP - DIDDY.wav");
    assert_eq!(name_of(&harness, "Hard Snare 03.wav"), "SNARE - HARD THREE.wav");
    assert_eq!(name_of(&harness, "Clap.wav"), "Clap.wav", "left for review");
    harness.get_by_label("3 samples renamed.");
    let mut on_disk: Vec<_> = std::fs::read_dir(dir.path().join("Night Kit"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    on_disk.sort();
    let mut originals = names.to_vec();
    originals.sort_unstable();
    assert_eq!(on_disk, originals, "originals are untouched");

    // Undo with the keyboard, which asks first.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run_steps(3);
    assert_eq!(name_of(&harness, "Clap 1.wav"), "CLAP - ONE.wav");
    harness.get_by_label("Undo rename").click();
    harness.run_steps(3);
    wait(&mut harness);
    assert_eq!(name_of(&harness, "Clap 1.wav"), "Clap 1.wav");

    // Redo from the history.
    harness.get_by_role_and_label(Role::Button, "History").click();
    harness.run_steps(2);
    harness.get_by_label("Redo…").click();
    harness.run_steps(3);
    harness.get_by_label("Undo rename").click();
    harness.run_steps(3);
    wait(&mut harness);
    assert_eq!(name_of(&harness, "Clap 1.wav"), "CLAP - ONE.wav");
}

#[test]
fn rules_and_names_can_be_edited() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["Clap 1.wav", "Clap.wav", "Kick 5.wav"];
    let mut harness = launch_with(dir.path(), &names, [1280.0, 900.0]);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num3);
    wait(&mut harness);

    // Open the progressive-disclosure Rules drawer and change the prefix of the clap rule.
    harness.get_by_role_and_label(Role::Button, "Rules").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Claps").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::TextInput, "Prefix").scroll_to_me();
    harness.run_steps(20);
    harness.get_by_role_and_label(Role::TextInput, "Prefix").click();
    harness.run_steps(2);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(Event::Text("CLP".to_owned()));
    harness.run_steps(4);
    harness.get_by_label("CLP - ONE.wav");
    harness.get_by_label("Template: RUMBLE default (changed)");

    // Switch the kick rule off: the general rule takes over.
    harness.get_by_label("Use rule 1: Kicks").scroll_to_me();
    harness.run_steps(20);
    harness.get_by_label("Use rule 1: Kicks").click();
    harness.run_steps(4);
    harness.get_by_label("KICKS - FIVE.wav");

    // Type a name for the one that needs review.
    let at = harness.get_by_label("CLP.wav").rect().center();
    point(&mut harness, at);
    button(&mut harness, at, true, Modifiers::NONE);
    button(&mut harness, at, false, Modifiers::NONE);
    harness.key_press(Key::F2);
    harness.run_steps(3);
    harness.event(Event::Text("Special".to_owned()));
    harness.run_steps(1);
    harness.key_press(Key::Enter);
    harness.run_steps(4);
    harness.get_by_label("Special.wav");

    // Save the rules as a template.
    harness.get_by_label("Save as…").scroll_to_me();
    harness.run_steps(20);
    harness.get_by_label("Save as…").click();
    harness.run_steps(3);
    harness.event(Event::Text("My names".to_owned()));
    harness.run_steps(1);
    harness.key_press(Key::Enter);
    harness.run_steps(4);
    assert!(dir.path().join("data/templates/naming/My names.toml").is_file());
    harness.get_by_label("Template: My names");

    harness.get_by_role_and_label(Role::Button, "Rename 3 samples").click();
    harness.run_steps(2);
    wait(&mut harness);
    assert_eq!(name_of(&harness, "Clap.wav"), "Special.wav");

    // The rules belong to the project and survive a restart.
    settle(&mut harness);
    drop(harness);
    let mut harness = launch(&dir.path().join("data"));
    harness.run_steps(3);
    wait(&mut harness);
    assert_eq!(harness.state().current(), Module::BulkRenamer);
    harness.get_by_label("Template: My names");
    harness.get_by_label("CLP - ONE.wav");

    // The template shows up on its page and can be deleted there.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num8);
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "My names").click();
    harness.run_steps(3);
    harness.get_by_label("Delete…").click();
    harness.run_steps(3);
    harness.get_by_label("Delete template").click();
    harness.run_steps(3);
    assert!(!dir.path().join("data/templates/naming/My names.toml").exists());
}

#[test]
fn one_sample_is_renamed_from_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch_with(dir.path(), &["Clap 1.wav", "Clap 2.wav"], [1280.0, 800.0]);
    click_row(&mut harness, "Clap 1.wav");
    harness.key_press(Key::F2);
    harness.run_steps(3);
    for (typed, right) in [("Clap 2.wav", false), ("Boom", false), ("Boom.wav", true)] {
        harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        harness.event(Event::Text(typed.to_owned()));
        harness.run_steps(2);
        harness.get_by_role_and_label(Role::Button, "Rename").click();
        harness.run_steps(4);
        assert_eq!(name_of(&harness, "Clap 1.wav") == "Boom.wav", right, "{typed}");
    }
    // Both selected: the renamer opens with just these.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(2);
    harness.key_press(Key::F2);
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::BulkRenamer);
    harness.get_by_label("Rename: 2 samples selected");
}

/// Tiled windows can be narrow. Rules then have a tab of their own.
#[test]
fn the_renamer_works_in_a_narrow_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch_with(dir.path(), &["Clap 1.wav"], [820.0, 540.0]);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num3);
    wait(&mut harness);
    harness.get_by_label("CLAP - ONE.wav");
    let rename = harness.get_by_role_and_label(Role::Button, "Rename 1 sample").rect();
    assert!(rename.right() <= 820.0, "{rename:?}");
    harness.get_by_role_and_label(Role::Button, "Rules").click();
    harness.run_steps(3);
    harness.get_by_label("Add rule").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "New rule");
}

#[test]
fn a_category_is_renamed_from_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["Clap 1.wav", "Clap 2.wav", "Fat Clap.wav", "Kick 1.wav"];
    let mut harness = launch_with(dir.path(), &names, [1280.0, 800.0]);
    assert!(harness.query_by_label_contains("Rename all").is_none(), "no category is open");
    harness.get_by_label("Claps, 3").click();
    harness.run_steps(3);
    harness.get_by_label("Rename all 3…").click();
    harness.run_steps(3);
    // The name of the category is there already, and typing replaces it.
    harness.get_by_label("Claps (3).wav");
    harness.event(Event::Text("Bad?".to_owned()));
    harness.run_steps(2);
    harness.get_by_label_contains("Windows doesn't allow ?");
    harness.key_press(Key::Enter);
    harness.run_steps(3);
    assert_eq!(name_of(&harness, "Clap 1.wav"), "Clap 1.wav");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(Event::Text("Snap".to_owned()));
    harness.run_steps(2);
    harness.get_by_label("Snap (3).wav");
    harness.key_press(Key::Enter);
    harness.run_steps(3);
    wait(&mut harness);
    assert_eq!(name_of(&harness, "Clap 1.wav"), "Snap (1).wav");
    assert_eq!(name_of(&harness, "Fat Clap.wav"), "Snap (3).wav");
    assert_eq!(name_of(&harness, "Kick 1.wav"), "Kick 1.wav");

    // Only what is selected.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.run_steps(2);
    let first = harness.get_by_label("Snap (1).wav").rect().center();
    point(&mut harness, first);
    harness.get_by_label("Snap (1).wav").click_modifiers(Modifiers::COMMAND);
    harness.run_steps(2);
    harness.get_by_label("Rename 2 selected…").click();
    harness.run_steps(3);
    harness.event(Event::Text("Clack".to_owned()));
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Rename all").click();
    harness.run_steps(3);
    wait(&mut harness);
    assert_eq!(name_of(&harness, "Clap 1.wav"), "Snap (1).wav");
    assert_eq!(name_of(&harness, "Clap 2.wav"), "Clack (1).wav");
}

#[test]
fn repeated_names_are_numbered_from_the_library() {
    let dir = tempfile::tempdir().unwrap();
    let names = ["KICK - ONE.wav", "KICK - ONE (TWO).wav", "KICK - EIGHT.wav", "KICK - TWO.wav"];
    let mut harness = launch_with(dir.path(), &names, [1280.0, 800.0]);
    // Sorted by value.
    let top = |label: &str| harness.get_by_label(label).rect().top();
    let order = ["KICK - ONE.wav", "KICK - ONE (TWO).wav", "KICK - TWO.wav", "KICK - EIGHT.wav"];
    assert!(order.map(top).is_sorted(), "{:?}", order.map(top));
    harness.get_by_label("Number 1 repeat…").click();
    harness.run_steps(3);
    harness.get_by_label("KICK - NINE.wav");
    harness.key_press(Key::Enter);
    harness.run_steps(3);
    wait(&mut harness);
    assert_eq!(name_of(&harness, "KICK - ONE (TWO).wav"), "KICK - NINE.wav");
    assert_eq!(name_of(&harness, "KICK - ONE.wav"), "KICK - ONE.wav");
    assert!(harness.query_by_label_contains("repeat").is_none());
}

#[test]
fn updates_card_shows_in_settings_without_network() {
    let dir = tempfile::tempdir().unwrap();
    let mut harness = launch(dir.path());
    harness.run_steps(3);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num0);
    harness.run_steps(3);
    harness.get_by_label("Updates");
    harness.get_by_label_contains(&format!("Current version: v{}", env!("CARGO_PKG_VERSION")));
    harness.get_by_role_and_label(Role::Button, "Check for updates");
}
