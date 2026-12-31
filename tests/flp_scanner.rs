//! End-to-end tests driving the real application shell through the FLP Scanner page
//! into importing selected drum samples into an EssentialKit project.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings},
    core::{audio_engine::Output, flp_parser::CHANNEL_TYPE_SAMPLER, module::Module},
};

fn launch(data: &Path) -> Harness<'static, RumbleApp> {
    let paths = AppPaths::rooted_at(data.to_path_buf());
    let mut app = None;
    Harness::builder().with_size([1280.0, 800.0]).build_ui_state(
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

fn make_flp(sample_paths: &[&str]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend([172, 1]);
    for (idx, path) in sample_paths.iter().enumerate() {
        let iid = idx as u16;
        body.push(64);
        body.extend_from_slice(&iid.to_le_bytes());
        body.extend([21, CHANNEL_TYPE_SAMPLER]);
        body.extend(ev_utf16(203, "Drum"));
        body.extend(ev_utf16(196, path));
    }
    let mut notes = Vec::new();
    for idx in 0..sample_paths.len() {
        let mut rec = [0u8; 24];
        rec[6..8].copy_from_slice(&(idx as u16).to_le_bytes());
        notes.extend_from_slice(&rec);
    }
    body.push(224);
    body.extend(encode_varint(notes.len()));
    body.extend(notes);

    let mut out = Vec::new();
    out.extend_from_slice(b"FLhd");
    out.extend_from_slice(&6u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(sample_paths.len() as u16).to_le_bytes());
    out.extend_from_slice(&96u16.to_le_bytes());
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn wait_until(harness: &mut Harness<'_, RumbleApp>, mut done: impl FnMut(&RumbleApp) -> bool) {
    let start = Instant::now();
    while !done(harness.state()) {
        assert!(start.elapsed() < Duration::from_secs(15), "timed out waiting for background job");
        std::thread::sleep(Duration::from_millis(20));
        harness.run_steps(2);
    }
    harness.run_steps(3);
}

#[test]
fn scans_flp_folder_ranks_samples_and_imports_selected_into_project() {
    let root = tempfile::tempdir().unwrap();
    let app_data = root.path().join("app");
    let flp_dir = root.path().join("flps");
    let drums_dir = root.path().join("drums").join("Kicks");
    fs::create_dir_all(&flp_dir).unwrap();
    fs::create_dir_all(&drums_dir).unwrap();

    // Use a real WAV fixture so the importer validates and imports it cleanly.
    let wav_fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    let kick_wav = drums_dir.join("VEC4 Kick 01.wav");
    fs::copy(&wav_fixture, &kick_wav).unwrap();

    // Two FLP projects reference the moved kick from an old drive letter.
    let flp_bytes = make_flp(&[r"Z:\OldDrums\Kicks\VEC4 Kick 01.wav"]);
    fs::write(flp_dir.join("beat1.flp"), &flp_bytes).unwrap();
    fs::write(flp_dir.join("beat2.flp"), &flp_bytes).unwrap();

    let mut harness = launch(&app_data);
    harness.run_steps(3);

    // Open the dedicated FLP Scanner sidebar page.
    harness.get_by_role_and_label(Role::Button, Module::FlpScanner.title()).click();
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::FlpScanner);

    // Configure the FLP folder and sample search folder (disable real FL registry lookup in tests).
    {
        let cfg = &mut harness.state_mut().settings_mut().flp_scanner;
        cfg.flp_dirs = vec![flp_dir];
        cfg.search_dirs = vec![root.path().join("drums")];
        cfg.auto_discover_fl = false;
    }
    harness.run_steps(2);

    // Click "Scan projects" and wait for the background worker to finish.
    harness.get_by_role_and_label(Role::Button, "Scan projects").click();
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_scanning_flps());

    // One resolved kick should be auto-selected and ready to import!
    assert_eq!(harness.state_mut().flp_scanner_mut().selected_paths().len(), 1);

    // Import selected -> automatically prompts New Project -> type name -> Start import!
    harness.get_by_role_and_label(Role::Button, "Import 1 selected…").click();
    harness.run_steps(3);
    harness.event(Event::Text("Scanned Kit".to_owned()));
    harness.run_steps(2);
    harness.get_by_label("Create project").click();
    harness.run_steps(3);
    harness.get_by_label("Start import").click();
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_importing());

    let lib = harness.state().library().unwrap();
    assert_eq!(lib.samples().len(), 1);
    assert_eq!(lib.samples()[0].info.name, "VEC4 Kick 01.wav");
}
