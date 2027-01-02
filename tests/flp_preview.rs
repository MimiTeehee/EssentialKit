//! End-to-end integration tests driving the real application shell through the preview of
//! the Manager: loads a synthetic `.flp` with tempo, MIDI melody, real WAV drum, playlist
//! arrangement, and sibling bounce; verifies instant playback, mode switching, synth timbre
//! cycling, stem macros, and bounce toggle under `Output::Silent`. Also the views of the
//! Manager around it, and what is noted while a project plays.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Rect, Role, pos2, vec2};
use essentialkit::ui::d3d11_backend::D3d11App as _;
use egui_kittest::{
    Harness, Node,
    kittest::{NodeT, Queryable},
};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings},
    core::{
        audio_engine::{Output, Status},
        flp_manager::{Phase, Project},
        flp_midi::export_flp_path_midi_zip,
        flp_parser::{CHANNEL_TYPE_GENERATOR, CHANNEL_TYPE_SAMPLER},
        flp_synth::{PreviewMode, SynthTimbre},
        module::Module,
    },
    ui::{flp_manager::View, flp_preview::SortOrder},
};

fn launch(data: &Path) -> Harness<'static, RumbleApp> {
    launch_sized(data, [1360.0, 860.0])
}

fn launch_sized(data: &Path, size: [f32; 2]) -> Harness<'static, RumbleApp> {
    let paths = AppPaths::rooted_at(data.to_path_buf());
    let mut app = None;
    // Short steps, or two clicks are no double click.
    Harness::builder().with_step_dt(0.05).with_size(size).build_ui_state(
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
    )
}

fn encode_varint(mut n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let b = (n & 0x7F) as u8;
        n >>= 7;
        if n > 0 {
            out.push(b | 0x80);
        } else {
            out.push(b);
            break;
        }
    }
    out
}

fn ev_utf16(ev_id: u8, text: &str) -> Vec<u8> {
    let mut payload = Vec::new();
    for u in text.encode_utf16() {
        payload.extend_from_slice(&u.to_le_bytes());
    }
    payload.extend_from_slice(&0u16.to_le_bytes());
    let mut out = vec![ev_id];
    out.extend(encode_varint(payload.len()));
    out.extend(payload);
    out
}

fn make_rich_flp(kick_path: &str) -> Vec<u8> {
    let mut body = Vec::new();
    // Tempo: 144.0 BPM = 144_000 milli-BPM (ev=156)
    body.push(156);
    body.extend_from_slice(&144_000u32.to_le_bytes());
    // FL version string (ev=199)
    let ver = b"24.1.2\0";
    body.push(199);
    body.extend(encode_varint(ver.len()));
    body.extend_from_slice(ver);
    body.extend([172, 1]);

    // Channel 0: Generator (FL Keys)
    body.push(64);
    body.extend_from_slice(&0u16.to_le_bytes());
    body.extend([21, CHANNEL_TYPE_GENERATOR]);
    body.extend(ev_utf16(201, "FL Keys"));
    body.extend(ev_utf16(203, "Dark Keys"));

    // Channel 1: Sampler (Kick WAV)
    body.push(64);
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend([21, CHANNEL_TYPE_SAMPLER]);
    body.extend(ev_utf16(203, "Punch Kick"));
    body.extend(ev_utf16(196, kick_path));

    // Pattern 1 ("Main Beat") with A-minor triad + kick hits
    body.push(65);
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend(ev_utf16(193, "Main Beat"));
    let mut notes = Vec::new();
    for &(pos, dur, ch, key) in &[
        (0u32, 96u32, 0u16, 57u16),
        (96, 96, 0, 60),
        (192, 96, 0, 64),
        (288, 96, 0, 69),
        (0, 0, 1, 60),
        (192, 0, 1, 60),
    ] {
        let mut rec = [0u8; 24];
        rec[0..4].copy_from_slice(&pos.to_le_bytes());
        rec[6..8].copy_from_slice(&ch.to_le_bytes());
        rec[8..12].copy_from_slice(&dur.to_le_bytes());
        rec[12..14].copy_from_slice(&key.to_le_bytes());
        rec[16] = 120;
        rec[18] = 64;
        rec[19] = 110;
        notes.extend_from_slice(&rec);
    }
    body.push(224);
    body.extend(encode_varint(notes.len()));
    body.extend(notes);

    // Playlist placement (ev=233, stride 56, pbase 0x5000 -> pattern 1 at bar 1 and bar 2)
    let pbase: u16 = 0x5000;
    let mut pl = Vec::new();
    for pos in [0u32, 384u32] {
        let mut rec = [0u8; 56];
        rec[0..4].copy_from_slice(&pos.to_le_bytes());
        rec[4..6].copy_from_slice(&pbase.to_le_bytes());
        rec[6..8].copy_from_slice(&(pbase + 1).to_le_bytes());
        rec[8..12].copy_from_slice(&384u32.to_le_bytes());
        rec[12..16].copy_from_slice(&500u32.to_le_bytes());
        pl.extend_from_slice(&rec);
    }
    body.push(233);
    body.extend(encode_varint(pl.len()));
    body.extend(pl);

    let mut out = Vec::new();
    out.extend_from_slice(b"FLhd");
    out.extend_from_slice(&6u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&96u16.to_le_bytes());
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn wait_until(harness: &mut Harness<'_, RumbleApp>, mut done: impl FnMut(&RumbleApp) -> bool) {
    let start = Instant::now();
    while !done(harness.state()) {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for FLP preview load"
        );
        std::thread::sleep(Duration::from_millis(15));
        harness.run_steps(2);
    }
    harness.run_steps(3);
}

#[test]
fn previews_flp_with_synth_and_real_wav_controls_and_sibling_bounce() {
    let root = tempfile::tempdir().unwrap();
    let app_data = root.path().join("app");
    let beats_dir = root.path().join("beats");
    let drums_dir = root.path().join("drums");
    fs::create_dir_all(&beats_dir).unwrap();
    fs::create_dir_all(&drums_dir).unwrap();

    let wav_fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    let kick_wav = drums_dir.join("Punch Kick.wav");
    fs::copy(&wav_fixture, &kick_wav).unwrap();

    let flp_path = beats_dir.join("Midnight_144.flp");
    fs::write(&flp_path, make_rich_flp(&kick_wav.display().to_string())).unwrap();
    let beats_dir_flp = flp_path.clone();
    // Add a matching sibling audio bounce next to the .flp
    fs::copy(&wav_fixture, beats_dir.join("Midnight_144.wav")).unwrap();

    let mut harness = launch(&app_data);
    harness.run_steps(3);

    {
        let cfg = &mut harness.state_mut().settings_mut().flp_scanner;
        cfg.flp_dirs = vec![beats_dir];
        cfg.search_dirs = vec![drums_dir];
        cfg.auto_discover_fl = false;
    }
    let ctx = harness.ctx.clone();
    harness.state_mut().preview_flp(flp_path, &ctx);
    harness.run_steps(2);

    wait_until(&mut harness, |app| app.audio().flp_player.prepared().is_some());

    assert_eq!(harness.state().current(), Module::FlpManager);
    assert_eq!(harness.state().audio().flp_player.status(), Status::Playing);
    assert_eq!(harness.state().audio().flp_player.mode(), PreviewMode::Song);

    // Beat identity & channels render cleanly inside the floating preview window
    assert!(harness.state().flp_preview().is_preview_open());
    harness.get_by_label("144 BPM");
    harness.get_by_label("A min");
    harness.get_by_label("Dark Keys");
    harness.get_by_label("Punch Kick");
    // Decluttered viewer: FL version and drumkit import buttons are gone
    assert!(harness.query_by_label("FL 24.1.2").is_none());
    assert!(harness.query_by_role_and_label(Role::Button, "Add 1 to Kit").is_none());
    assert!(harness.query_by_role_and_label(Role::Button, "Kit").is_none());

    // Cycle synth timbre from Piano -> Guitar
    harness.get_by_role_and_label(Role::Button, "Synth: Piano").click();
    harness.run_steps(3);
    assert_eq!(harness.state().audio().flp_player.timbre_for(0), SynthTimbre::Guitar);

    // Switch to Pattern mode via segmented glass tab
    harness.get_by_role_and_label(Role::Button, "Pattern").click();
    harness.run_steps(3);
    assert_eq!(harness.state().audio().flp_player.mode(), PreviewMode::Pattern(1));

    // Apply Drums Only stem macro
    harness.get_by_role_and_label(Role::Button, "Drums Only").click();
    harness.run_steps(3);
    assert!(harness.state().audio().flp_player.is_channel_soloed(1));
    assert!(!harness.state().audio().flp_player.is_channel_soloed(0));

    // Switch to sibling Audio tab
    harness.get_by_role_and_label(Role::Button, "Audio").click();
    harness.run_steps(4);
    assert_eq!(harness.state().audio().flp_player.status(), Status::Paused);

    // Stop playback cleanly
    harness.get_by_role_and_label(Role::Button, "Stop").click();
    harness.run_steps(3);
    assert_eq!(harness.state().audio().flp_player.status(), Status::Stopped);

    // Export MIDI button is visible and exporting the .flp creates a valid MIDI ZIP archive
    harness.get_by_role_and_label(Role::Button, "Export MIDI…");
    let midi_zip = root.path().join("Midnight_144 MIDI.zip");
    let done = export_flp_path_midi_zip(&beats_dir_flp, &midi_zip).unwrap();
    assert_eq!(done.midi_files_written, 4);
    assert!(midi_zip.is_file());

    // Closing the floating preview window returns to the OpenExplorer file browser
    harness.get_by_role_and_label(Role::Button, "Close").click();
    harness.run_steps(3);
    assert!(!harness.state().flp_preview().is_preview_open());

    // Explorer navigates into subfolders and opens nested `.flp` files in the preview window
    let sub_dir = root.path().join("beats").join("2025");
    fs::create_dir_all(&sub_dir).unwrap();
    let nested_flp = sub_dir.join("Nested_Beat.flp");
    fs::write(&nested_flp, make_rich_flp(&kick_wav.display().to_string())).unwrap();

    // Sorting orders projects by date (Newest/Oldest) and name cleanly
    let older_flp = root.path().join("beats").join("Alpha_Old.flp");
    fs::write(&older_flp, make_rich_flp(&kick_wav.display().to_string())).unwrap();
    let earlier = std::time::SystemTime::now() - Duration::from_secs(86_400 * 30);
    fs::OpenOptions::new().write(true).open(&older_flp).unwrap().set_modified(earlier).unwrap();

    let ctx2 = harness.ctx.clone();
    let cfg_clone = harness.state().settings().clone();
    harness.state_mut().flp_preview_mut().refresh_list(&cfg_clone, &ctx2);
    wait_until(&mut harness, |app| app.flp_preview().entry_names().len() >= 3);
    // Default is NewestFirst -> Alpha_Old is last (30 days old)
    assert_eq!(
        harness.state().flp_preview().entry_names().last().map(String::as_str),
        Some("Alpha_Old")
    );
    harness.state_mut().flp_preview_mut().set_sort_order(SortOrder::OldestFirst);
    assert_eq!(
        harness.state().flp_preview().entry_names().first().map(String::as_str),
        Some("Alpha_Old")
    );
    harness.state_mut().flp_preview_mut().set_sort_order(SortOrder::NameAsc);
    assert_eq!(
        harness.state().flp_preview().entry_names(),
        vec!["Alpha_Old".to_owned(), "Midnight_144".to_owned(), "Nested_Beat".to_owned()]
    );
    harness.state_mut().flp_preview_mut().set_sort_order(SortOrder::NameDesc);
    assert_eq!(
        harness.state().flp_preview().entry_names(),
        vec!["Nested_Beat".to_owned(), "Midnight_144".to_owned(), "Alpha_Old".to_owned()]
    );

    // The shortcut of the page that this was shows the explorer
    harness.key_press_modifiers(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::P);
    harness.run_steps(3);
    assert_eq!(harness.state().flp_manager().view(), View::Folders);

    // Click into the `2025` subfolder in the explorer and click `Nested_Beat` to re-open preview
    harness.get_by_role_and_label(Role::Button, "2025").click();
    harness.run_steps(3);
    assert_eq!(harness.state().flp_preview().current_dir(), Some(sub_dir.as_path()));
    harness.get_by_role_and_label(Role::Button, "Nested_Beat").click();
    harness.run_steps(2);
    wait_until(&mut harness, |app| {
        app.flp_preview().loaded_project().is_some_and(|p| p.project.name() == "Nested_Beat")
    });
    assert!(harness.state().flp_preview().is_preview_open());
}

/// Valid projects without samples, in a folder of their own.
fn beats(folder: &Path, names: &[&str]) {
    fs::create_dir_all(folder).unwrap();
    for name in names {
        fs::write(folder.join(format!("{name}.flp")), make_rich_flp("")).unwrap();
    }
}

/// Settings as an older version of the app wrote them.
fn write_settings(data: &Path, text: &str) {
    fs::create_dir_all(data).unwrap();
    fs::write(data.join("settings.toml"), text).unwrap();
}

/// The last button with this name: what is in the window comes after the page.
fn button<'a>(harness: &'a Harness<'_, RumbleApp>, name: &'a str) -> Node<'a> {
    harness.get_all_by_role_and_label(Role::Button, name).last().unwrap()
}

fn click(harness: &mut Harness<'_, RumbleApp>, name: &str) {
    button(harness, name).click();
    harness.run_steps(12);
}

fn mouse(harness: &mut Harness<'_, RumbleApp>, pos: Pos2, button: PointerButton, clicks: usize) {
    harness.event(Event::PointerMoved(pos));
    for _ in 0..clicks {
        for pressed in [true, false] {
            let modifiers = Modifiers::NONE;
            harness.event(Event::PointerButton { pos, button, pressed, modifiers });
        }
        // The first click can change what the second one falls on.
        harness.run_steps(2);
    }
    harness.run_steps(1);
}

/// On the name in a row of the list. Left has the Play button; right has the phase menu.
fn on_row(harness: &Harness<'_, RumbleApp>, name: &str) -> Pos2 {
    button(harness, name).rect().left_center() + vec2(80.0, 0.0)
}

fn wait_for_scan(harness: &mut Harness<'_, RumbleApp>) {
    wait_until(harness, |app| !app.flp_manager().is_scanning());
}

fn wait_for_project(harness: &mut Harness<'_, RumbleApp>, name: &str) {
    wait_until(harness, |app| {
        app.flp_preview().loaded_project().is_some_and(|p| p.project.name() == name)
            && app.audio().flp_player.status() == Status::Playing
    });
    assert!(harness.state().flp_preview().is_preview_open());
}

fn project(harness: &Harness<'_, RumbleApp>, name: &str) -> Project {
    let mut projects = harness.state().flp_manager().projects().iter();
    projects.find(|project| project.name() == name).unwrap().clone()
}

#[test]
fn projects_are_noted_on_and_stepped_through_while_they_play() {
    let root = tempfile::tempdir().unwrap();
    let (data, folder) = (root.path().join("app"), root.path().join("beats"));
    beats(&folder, &["Amber", "Birch", "Cedar", "Dune"]);
    // Not played, so it is no part of what the window goes through.
    fs::write(folder.join("Live Set.als"), "als").unwrap();
    write_settings(&data, &format!("[flp_manager]\nfolders = ['{}']\n", folder.display()));

    let mut harness = launch(&data);
    click(&mut harness, "Manager");
    assert_eq!(harness.state().flp_manager().view(), View::Projects);
    click(&mut harness, "Scan projects");
    wait_for_scan(&mut harness);
    harness.get_by_role_and_label(Role::ComboBox, "Order: Sort: Last modified").click();
    harness.run_steps(3);
    click(&mut harness, "Name");

    // The menu of the phase in a row still works, and takes this one out of the filter.
    harness.get_by_role_and_label(Role::ComboBox, "Phase of Cedar: Melody").click();
    harness.run_steps(3);
    click(&mut harness, "Mastering");
    assert_eq!(project(&harness, "Cedar").phase, Phase::Mastering);
    assert!(!harness.state().flp_preview().is_preview_open());
    click(&mut harness, "Melody 4");

    // One click selects, two play.
    let row = on_row(&harness, "Amber");
    mouse(&mut harness, row, PointerButton::Primary, 1);
    harness.get_by_role_and_label(Role::MultilineTextInput, "Notes");
    assert!(!harness.state().flp_preview().is_preview_open());
    harness.run_steps(12);
    mouse(&mut harness, row, PointerButton::Primary, 2);
    wait_for_project(&mut harness, "Amber");
    assert_eq!(harness.state().flp_manager().view(), View::Projects);

    click(&mut harness, "Notes");
    assert!(harness.query_by_role_and_label(Role::Button, "Drums Only").is_none());
    click(&mut harness, "Mixing");
    assert_eq!(project(&harness, "Amber").phase, Phase::Mixing);

    harness.get_all_by_role_and_label(Role::MultilineTextInput, "Notes").last().unwrap().click();
    harness.run_steps(3);
    harness.event(Event::Text("new".to_owned()));
    harness.key_press(Key::Space);
    harness.event(Event::Text(" ".to_owned()));
    harness.event(Event::Text("hook".to_owned()));
    harness.key_press(Key::ArrowDown);
    harness.key_press(Key::Escape);
    harness.run_steps(3);
    assert_eq!(project(&harness, "Amber").notes, "new hook");
    wait_for_project(&mut harness, "Amber");

    // Amber is not among the ideas any more, but the window goes on from it.
    harness.key_press(Key::ArrowDown);
    harness.run_steps(2);
    wait_for_project(&mut harness, "Birch");
    click(&mut harness, "Arranging");
    assert_eq!(project(&harness, "Birch").phase, Phase::Arranging);
    assert_eq!(project(&harness, "Amber").phase, Phase::Mixing);
    click(&mut harness, "Next beat");
    wait_for_project(&mut harness, "Dune");
    click(&mut harness, "Next beat");
    wait_for_project(&mut harness, "Amber");
    click(&mut harness, "Previous beat");
    wait_for_project(&mut harness, "Dune");
    harness.key_press(Key::Space);
    harness.run_steps(2);
    assert_eq!(harness.state().audio().flp_player.status(), Status::Paused);

    // Back to the same list, with what played last beside it.
    harness.key_press(Key::Escape);
    harness.run_steps(12);
    assert!(!harness.state().flp_preview().is_preview_open());
    assert_eq!(harness.state().flp_manager().view(), View::Projects);
    harness.get_by_role_and_label(Role::Button, "Melody 2");
    assert!(harness.query_by_role_and_label(Role::Button, "Birch").is_none());
    harness.get_by_label(&folder.join("Dune.flp").display().to_string());
    let row = on_row(&harness, "Dune");
    mouse(&mut harness, row, PointerButton::Secondary, 1);
    click(&mut harness, "Preview");
    wait_for_project(&mut harness, "Dune");

    harness.state_mut().on_exit();
    drop(harness);
    let harness = launch(&data);
    let amber = project(&harness, "Amber");
    assert_eq!((amber.phase, amber.notes.as_str()), (Phase::Mixing, "new hook"));
}

#[test]
fn an_unknown_project_is_added_from_the_window() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("inbox");
    beats(&folder, &["Stray"]);
    let mut harness = launch(&root.path().join("app"));
    let ctx = harness.ctx.clone();
    harness.state_mut().preview_flp(folder.join("Stray.flp"), &ctx);
    harness.run_steps(2);
    wait_for_project(&mut harness, "Stray");

    click(&mut harness, "Notes");
    harness.get_by_label("“Stray” is not in the Manager yet.");
    click(&mut harness, "Add its folder");
    wait_for_scan(&mut harness);
    assert_eq!(harness.state().settings().flp_manager.folders, [folder.clone()]);
    click(&mut harness, "Finished");
    assert_eq!(project(&harness, "Stray").phase, Phase::Finished);
    wait_for_project(&mut harness, "Stray");

    // A file that came after the scan. Its folder is there already.
    beats(&folder, &["Fresh"]);
    harness.state_mut().preview_flp(folder.join("Fresh.flp"), &ctx);
    harness.run_steps(2);
    wait_for_project(&mut harness, "Fresh");
    // The page behind the window says it too.
    assert_eq!(harness.query_all_by_label("“Fresh” is not in the list yet.").count(), 2);
    click(&mut harness, "Scan again");
    wait_for_scan(&mut harness);
    click(&mut harness, "Mixing");
    assert_eq!(project(&harness, "Fresh").phase, Phase::Mixing);
    assert_eq!(harness.state().settings().flp_manager.folders, [folder]);
}

#[test]
fn settings_of_the_old_page_open_the_manager() {
    let root = tempfile::tempdir().unwrap();
    let (data, folder) = (root.path().join("app"), root.path().join("beats"));
    beats(&folder, &["Amber"]);
    let text = format!(
        "last_page = \"flp_preview\"\nscale_percent = 90\n[flp_scanner]\nflp_dirs = ['{}']\n\
         [shortcuts]\nflp_preview = \"Ctrl+Shift+U\"\n",
        folder.display()
    );
    write_settings(&data, &text);
    let mut harness = launch(&data);
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::FlpManager);
    assert_eq!(harness.state().flp_manager().view(), View::Projects);
    let settings = harness.state().settings();
    assert_eq!((settings.scale_percent, settings.flp_scanner.flp_dirs.len()), (90, 1));
    assert!(!data.join("settings.toml.invalid").exists());

    // The folders of the Scanner are there to browse, as they were.
    let keys = Modifiers::COMMAND.plus(Modifiers::SHIFT);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num2);
    harness.key_press_modifiers(keys, Key::U);
    harness.run_steps(12);
    assert_eq!(harness.state().current(), Module::FlpManager);
    assert_eq!(harness.state().flp_manager().view(), View::Folders);
    assert_eq!(harness.state().flp_preview().current_dir(), Some(folder.as_path()));
    assert!(harness.state().settings().flp_manager.folders.is_empty());
    click(&mut harness, "Amber");
    wait_for_project(&mut harness, "Amber");
    click(&mut harness, "Close");
    assert_eq!(harness.state().flp_manager().view(), View::Folders);
    harness.get_by_label("“Amber” is not in the Manager yet.");
    // Leaves the page and comes back to the same view.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Num2);
    harness.key_press_modifiers(keys, Key::M);
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::FlpManager);
    assert_eq!(harness.state().flp_manager().view(), View::Folders);
}

#[test]
fn a_project_from_elsewhere_goes_on_with_those_beside_it() {
    let root = tempfile::tempdir().unwrap();
    let (data, folder) = (root.path().join("app"), root.path().join("beats"));
    beats(&folder, &["Amber", "Birch"]);
    fs::write(folder.join("Broken.flp"), "no project").unwrap();
    let mut harness = launch(&data);
    let ctx = harness.ctx.clone();
    harness.state_mut().preview_flp(folder.join("Amber.flp"), &ctx);
    harness.run_steps(2);
    wait_for_project(&mut harness, "Amber");
    for _ in 0..2 {
        click(&mut harness, "Next beat");
        wait_until(&mut harness, |app| {
            app.flp_preview().loaded_project().is_none_or(|p| p.project.name() != "Amber")
        });
        if harness.state().flp_preview().loaded_project().is_some() {
            break;
        }
    }
    wait_for_project(&mut harness, "Birch");

    // What played before does not go on behind the message.
    harness.state_mut().preview_flp(folder.join("Broken.flp"), &ctx);
    harness.run_steps(2);
    wait_until(&mut harness, |app| app.flp_preview().loaded_project().is_none());
    assert_ne!(harness.state().audio().flp_player.status(), Status::Playing);

    // The page comes back after a restart.
    harness.state_mut().on_exit();
    drop(harness);
    let mut harness = launch(&data);
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::FlpManager);
}

#[test]
fn nothing_that_was_typed_beside_the_browser_gets_lost() {
    let root = tempfile::tempdir().unwrap();
    let (data, folder) = (root.path().join("app"), root.path().join("beats"));
    beats(&folder, &["Amber", "Birch"]);
    beats(&folder.join("History"), &["Old"]);
    write_settings(&data, &format!("[flp_manager]\nfolders = ['{}']\n", folder.display()));
    let mut harness = launch(&data);
    click(&mut harness, "Manager");
    click(&mut harness, "Scan projects");
    wait_for_scan(&mut harness);
    let row = on_row(&harness, "Amber");
    mouse(&mut harness, row, PointerButton::Primary, 1);

    // A to-do without Enter goes to the project it was typed for.
    harness.get_by_role_and_label(Role::TextInput, "New to-do").click();
    harness.run_steps(3);
    harness.event(Event::Text("louder hat".to_owned()));
    harness.run_steps(2);
    let row = on_row(&harness, "Birch");
    mouse(&mut harness, row, PointerButton::Primary, 1);
    assert_eq!(project(&harness, "Amber").todos[0].text, "louder hat");
    assert!(project(&harness, "Birch").todos.is_empty());

    // Escape in the notes leaves the search alone, and in the search it clears it.
    click(&mut harness, "Folders");
    let ctx = harness.ctx.clone();
    let search = egui::Id::unique("flp_preview_search");
    ctx.memory_mut(|memory| memory.request_focus(search));
    harness.run_steps(3);
    harness.event(Event::Text("amb".to_owned()));
    harness.run_steps(3);
    assert!(harness.query_by_role_and_label(Role::Button, "Birch").is_none());
    let notes = harness.get_by_role_and_label(Role::MultilineTextInput, "Notes");
    notes.scroll_to_me();
    harness.run_steps(5);
    harness.get_by_role_and_label(Role::MultilineTextInput, "Notes").click();
    harness.run_steps(3);
    harness.key_press(Key::Escape);
    harness.run_steps(3);
    assert!(harness.query_by_role_and_label(Role::Button, "Birch").is_none());
    ctx.memory_mut(|memory| memory.request_focus(search));
    harness.run_steps(3);
    harness.key_press(Key::Escape);
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Birch");

    // A scan never finds what is in a backup folder.
    harness.state_mut().preview_flp(folder.join("History/Old.flp"), &ctx);
    harness.run_steps(2);
    wait_for_project(&mut harness, "Old");
    click(&mut harness, "Notes");
    assert!(harness.query_by_role_and_label(Role::Button, "Scan again").is_none());
    let text = "“Old” is a backup. The Manager leaves those out.";
    assert_eq!(harness.query_all_by_label(text).count(), 2);
}

/// Every button and text field that is inside `area`, or partly.
fn controls_in(harness: &Harness<'_, RumbleApp>, area: Rect) -> Vec<(String, Rect)> {
    let is_control = |role| {
        matches!(role, Role::Button | Role::ComboBox | Role::TextInput | Role::MultilineTextInput)
    };
    let nodes = harness.query_all_by(|node| is_control(node.role()));
    nodes
        .map(|node| (node.accesskit_node().label().unwrap_or_default(), node.rect()))
        .filter(|(_, rect)| rect.intersects(area))
        .collect()
}

#[test]
fn both_views_and_the_window_fit_into_small_windows() {
    let long = "Late Summer Feeling with Mia (new hook, vocals v3, final final mix)";
    for size in [[1280.0, 800.0], [1000.0, 700.0], [880.0, 540.0]] {
        let root = tempfile::tempdir().unwrap();
        let (data, folder) = (root.path().join("app"), root.path().join("beats"));
        beats(&folder, &["Amber", long]);
        write_settings(&data, &format!("[flp_manager]\nfolders = ['{}']\n", folder.display()));
        let mut harness = launch_sized(&data, size);
        click(&mut harness, "Manager");
        click(&mut harness, "Scan projects");
        wait_for_scan(&mut harness);
        let page = Rect::from_min_max(pos2(240.0, 0.0), pos2(size[0], size[1]));
        let is_narrow = size[0] < 1100.0;

        let check = |harness: &Harness<'_, RumbleApp>, what: &str| {
            let all = controls_in(harness, page);
            for (at, (name, rect)) in all.iter().enumerate() {
                assert!(rect.right() <= size[0] - 12.0, "{what} at {size:?}: {name} {rect}");
                for (other, place) in &all[at + 1..] {
                    // Fields and menus are inside their row.
                    let inside = rect.contains_rect(*place) || place.contains_rect(*rect);
                    let both = rect.shrink(1.0).intersect(place.shrink(1.0));
                    assert!(
                        inside || !both.is_positive(),
                        "{what} at {size:?}: {name} {rect}, {other} {place}"
                    );
                }
            }
        };
        check(&harness, "projects");

        // The second click falls on what the first one has put there.
        let row = on_row(&harness, long);
        mouse(&mut harness, row, PointerButton::Primary, 2);
        wait_for_project(&mut harness, long);
        assert_eq!(project(&harness, long).phase, Phase::Melody);
        click(&mut harness, "Notes");
        click(&mut harness, "Mixing");
        assert_eq!(project(&harness, long).phase, Phase::Mixing);
        click(&mut harness, "Close");
        harness.get_by_role_and_label(Role::ComboBox, &format!("Phase of {long}: Mixing"));
        // Verify the persistent global playbar buttons fit cleanly inside the window without overlapping each other.
        let playbar_top = harness
            .get_by_role_and_label(Role::Button, "Toggle playback")
            .rect()
            .top()
            - 10.0;
        let bar_controls: Vec<(String, Rect)> =
            ["Toggle playback", "Stop playback", "Preview", "Open Preview"]
                .into_iter()
                .filter_map(|lbl| {
                    harness
                        .query_all_by_role_and_label(Role::Button, lbl)
                        .find(|n| n.rect().top() >= playbar_top)
                        .map(|n| (lbl.to_owned(), n.rect()))
                })
                .collect();
        assert!(bar_controls.len() >= 3, "expected global playbar controls at {size:?}");
        for (at, (name, rect)) in bar_controls.iter().enumerate() {
            assert!(rect.right() <= size[0] - 12.0, "playbar at {size:?}: {name} {rect}");
            for (other, place) in &bar_controls[at + 1..] {
                let both = rect.shrink(1.0).intersect(place.shrink(1.0));
                assert!(!both.is_positive(), "playbar at {size:?}: {name} {rect}, {other} {place}");
            }
        }
        // Stop playback before checking scrolled Inspector controls below the fold.
        click(&mut harness, "Stop playback");

        // One click shows the project, instead of the list if there is no room for both.
        let row = on_row(&harness, "Amber");
        mouse(&mut harness, row, PointerButton::Primary, 1);
        harness.run_steps(12);
        check(&harness, "a project");
        harness.get_by_role_and_label(Role::TextInput, "Deadline");
        assert_eq!(harness.query_by_role_and_label(Role::Button, long).is_none(), is_narrow);

        click(&mut harness, "Folders");
        check(&harness, "folders");
        click(&mut harness, long);
        wait_for_project(&mut harness, long);
        click(&mut harness, "Close");
        // Back at the files, and the notes are one click away.
        assert!(button(&harness, "Amber").rect().is_positive());
        if is_narrow {
            click(&mut harness, "Notes on the selected project");
            if harness.query_by_role_and_label(Role::Button, "Stop playback").is_some() {
                click(&mut harness, "Stop playback");
            }
            check(&harness, "a project of a folder");
            click(&mut harness, "Mastering");
            assert_eq!(project(&harness, long).phase, Phase::Mastering);
            click(&mut harness, "Back to the folders");
        }
        button(&harness, "Amber");
    }
}

#[test]
fn persistent_playback_position_preserving_switch_and_no_stale_audio() {
    let root = tempfile::tempdir().unwrap();
    let app_data = root.path().join("app");
    let beats_dir = root.path().join("beats");
    fs::create_dir_all(&beats_dir).unwrap();

    let wav_fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    let with_audio_flp = beats_dir.join("WithAudio.flp");
    let no_audio_flp = beats_dir.join("NoAudio.flp");
    fs::write(&with_audio_flp, make_rich_flp("")).unwrap();
    fs::write(&no_audio_flp, make_rich_flp("")).unwrap();
    fs::copy(&wav_fixture, beats_dir.join("WithAudio.wav")).unwrap();

    let mut harness = launch(&app_data);
    harness.run_steps(3);
    let ctx = harness.ctx.clone();

    // Open project with sibling bounce -> starts playing MIDI.
    harness.state_mut().preview_flp(with_audio_flp.clone(), &ctx);
    harness.run_steps(2);
    wait_until(&mut harness, |app| app.audio().flp_player.prepared().is_some());
    assert_eq!(harness.state().audio().flp_player.status(), Status::Playing);

    // Seek MIDI forward to ~1 second, then switch to Audio -> Audio should NOT reset to 0.
    let mid_tick = harness.state().audio().flp_player.total_ticks() / 2;
    let mid_secs = {
        let p = harness.state().flp_preview().loaded_project().unwrap();
        f64::from(mid_tick) / p.project.ticks_per_second().max(1.0)
    };
    harness.state_mut().audio_mut().flp_player.seek_tick(mid_tick);
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Audio").click();
    harness.run_steps(4);
    assert!(harness.state().flp_preview().is_audio_mode());
    assert!(harness.state().audio().player.status() == Status::Playing);
    assert!(harness.state().audio().player.position() >= (mid_secs - 0.5).max(0.0));

    // Close Preview -> playback MUST keep going, global playbar stays visible on other pages.
    harness.get_by_role_and_label(Role::Button, "Close").click();
    harness.run_steps(3);
    assert!(!harness.state().flp_preview().is_preview_open());
    assert_eq!(harness.state().audio().player.status(), Status::Playing);
    harness.state_mut().navigate(Module::Dashboard);
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Toggle playback");

    // Space outside Preview pauses and resumes playback.
    harness.key_press(Key::Space);
    harness.run_steps(3);
    assert_eq!(harness.state().audio().player.status(), Status::Paused);
    harness.key_press(Key::Space);
    harness.run_steps(3);
    assert_eq!(harness.state().audio().player.status(), Status::Playing);

    // Re-opening Preview for the SAME project keeps playing Audio without restarting.
    harness.state_mut().preview_flp(with_audio_flp, &ctx);
    harness.run_steps(3);
    assert!(harness.state().flp_preview().is_preview_open());
    assert!(harness.state().flp_preview().is_audio_mode());
    assert_eq!(harness.state().audio().player.status(), Status::Playing);

    // Switch to a project with NO audio export -> stops old Audio and plays the new FLP!
    harness.state_mut().preview_flp(no_audio_flp, &ctx);
    harness.run_steps(2);
    wait_until(&mut harness, |app| {
        app.flp_preview().loaded_project().is_some_and(|p| p.project.name() == "NoAudio")
    });
    assert!(!harness.state().flp_preview().is_audio_mode());
    assert_eq!(harness.state().audio().player.status(), Status::Stopped);
    assert_eq!(harness.state().audio().flp_player.status(), Status::Playing);
}
