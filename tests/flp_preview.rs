//! End-to-end integration test driving the real application shell through FLP Preview:
//! loads a synthetic `.flp` with tempo, MIDI melody, real WAV drum, playlist arrangement,
//! and sibling bounce; verifies instant playback, mode switching, synth timbre cycling,
//! stem macros, and bounce toggle under `Output::Silent`.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use eframe::egui::Role;
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings},
    core::{
        audio_engine::{Output, Status},
        flp_midi::export_flp_path_midi_zip,
        flp_parser::{CHANNEL_TYPE_GENERATOR, CHANNEL_TYPE_SAMPLER},
        flp_synth::{PreviewMode, SynthTimbre},
        module::Module,
    },
    ui::flp_preview::SortOrder,
};

fn launch(data: &Path) -> Harness<'static, RumbleApp> {
    let paths = AppPaths::rooted_at(data.to_path_buf());
    let mut app = None;
    Harness::builder().with_size([1360.0, 860.0]).build_ui_state(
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

    assert_eq!(harness.state().current(), Module::FlpPreview);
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

    // Cycle synth timbre from Piano -> Pluck
    harness.get_by_role_and_label(Role::Button, "Synth: Piano").click();
    harness.run_steps(3);
    assert_eq!(harness.state().audio().flp_player.timbre_for(0), SynthTimbre::Pluck);

    // Switch to Pattern mode via segmented glass tab
    harness.get_by_role_and_label(Role::Button, "Pattern").click();
    harness.run_steps(3);
    assert_eq!(harness.state().audio().flp_player.mode(), PreviewMode::Pattern(1));

    // Apply Drums Only stem macro
    harness.get_by_role_and_label(Role::Button, "Drums Only").click();
    harness.run_steps(3);
    assert!(harness.state().audio().flp_player.is_channel_soloed(1));
    assert!(!harness.state().audio().flp_player.is_channel_soloed(0));

    // Switch to sibling Audio Bounce tab
    harness.get_by_role_and_label(Role::Button, "Audio Bounce").click();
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
    let cfg_clone = harness.state().settings().flp_scanner.clone();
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
