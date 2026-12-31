//! End-to-end tests driving the real application shell through creating and restoring
//! project, drumkit, and settings backups.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, Settings},
    core::audio_engine::Output,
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
fn backs_up_open_project_with_referenced_samples_and_restores_through_shell() {
    let root = tempfile::tempdir().unwrap();
    let app_data = root.path().join("app");
    let ext_dir = root.path().join("ext_samples");
    fs::create_dir_all(&ext_dir).unwrap();

    let wav_fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
    let ext_wav = ext_dir.join("Hero Kick.wav");
    fs::copy(&wav_fixture, &ext_wav).unwrap();

    let mut harness = launch(&app_data);
    harness.run_steps(3);

    // Offer import of the external WAV -> prompts New Project -> type name -> Reference import!
    harness.state_mut().offer_import(vec![ext_wav.clone()]);
    harness.run_steps(3);
    harness.event(Event::Text("Backed Up Kit".to_owned()));
    harness.run_steps(2);
    harness.get_by_label("Create project").click();
    harness.run_steps(3);
    harness.get_by_label("Start import").click();
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_importing());
    assert_eq!(harness.state().library().unwrap().samples().len(), 1);

    // Navigate back to Dashboard and open Backups modal.
    harness.get_by_role_and_label(Role::Button, "Dashboard").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Backups…").click();
    harness.run_steps(3);
    harness.get_by_label("Include referenced external audio files (self-contained backup)").click();
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Back up project").click();
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_backing_up());

    // Find the created backup archive in `app/backups/`.
    let backups_dir = app_data.join("backups");
    let archive = fs::read_dir(&backups_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "zip"))
        .expect("project backup zip should exist");

    // Delete the original external sample to prove the restored backup is self-contained.
    fs::remove_file(&ext_wav).unwrap();

    // Restore the backup through the real shell and verify it opens with the sample intact!
    let ctx = harness.ctx.clone();
    harness.state_mut().start_restore_project(archive, &ctx);
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_backing_up());

    let lib = harness.state().library().unwrap();
    assert_eq!(lib.samples().len(), 1);
    let restored_wav = lib.path_of(&lib.samples()[0]);
    assert!(restored_wav.is_file(), "bundled sample should be restored and relinked");
}

#[test]
fn backs_up_and_restores_settings_and_templates_through_shell() {
    let root = tempfile::tempdir().unwrap();
    let app_data = root.path().join("app");
    let mut harness = launch(&app_data);
    harness.run_steps(3);

    harness.state_mut().settings_mut().scale_percent = 125;
    let ctx = harness.ctx.clone();
    harness.state_mut().start_settings_backup(&ctx);
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_backing_up());

    let backups_dir = app_data.join("backups");
    let archive = fs::read_dir(&backups_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "zip"))
        .expect("settings backup zip should exist");

    // Change scale back to 100, then restore the backup and verify 125 returns!
    harness.state_mut().settings_mut().scale_percent = 100;
    harness.state_mut().start_restore_settings(archive, &ctx);
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_backing_up());
    assert_eq!(harness.state().settings().scale_percent, 125);
}
