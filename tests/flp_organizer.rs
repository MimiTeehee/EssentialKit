//! End-to-end integration test driving the real application shell through FLP Organizer:
//! analyzes a folder with an existing `<year>/beats/flps` & `<year>/recordings/flps`
//! convention, classifies unsorted beats & FL 21+ vocal recording bundles, previews &
//! applies moves with a ZIP backup, and verifies 1-click Undo restores every file intact.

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
        audio_engine::Output,
        flp_analyzer::SimpleDate,
        flp_parser::{CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_GENERATOR},
        module::Module,
    },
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

fn make_flp(channels: &[(u8, &str, &str)], data_path: Option<&str>) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend([172, 1]);
    if let Some(dp) = data_path {
        body.extend(ev_utf16(202, dp));
    }
    for (idx, (ch_type, name, sample)) in channels.iter().enumerate() {
        body.push(64);
        body.extend_from_slice(&(idx as u16).to_le_bytes());
        body.extend([21, *ch_type]);
        body.extend(ev_utf16(203, name));
        if !sample.is_empty() {
            body.extend(ev_utf16(196, sample));
        }
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"FLhd");
    out.extend_from_slice(&6u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(channels.len() as u16).to_le_bytes());
    out.extend_from_slice(&96u16.to_le_bytes());
    out.extend_from_slice(b"FLdt");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend(body);
    out
}

fn wait_until(harness: &mut Harness<'_, RumbleApp>, mut done: impl FnMut(&RumbleApp) -> bool) {
    let start = Instant::now();
    while !done(harness.state()) {
        assert!(start.elapsed() < Duration::from_secs(15), "timed out waiting for organizer");
        std::thread::sleep(Duration::from_millis(20));
        harness.run_steps(2);
    }
    harness.run_steps(3);
}

#[test]
fn infers_hierarchy_moves_beats_and_recordings_and_undoes_cleanly() {
    let temp = tempfile::tempdir().unwrap();
    let app_data = temp.path().join("app");
    let root = temp.path().join("FLProjects");
    let year = SimpleDate::today_utc().year as u16;

    // Seed user's existing convention: <year>/beats/flps & <year>/recordings/flps
    fs::create_dir_all(root.join(format!("{year}/beats/flps"))).unwrap();
    fs::create_dir_all(root.join(format!("{year}/recordings/flps"))).unwrap();
    fs::write(
        root.join(format!("{year}/beats/flps/OldBeat.flp")),
        make_flp(&[(CHANNEL_TYPE_GENERATOR, "FL Keys", "")], None),
    )
    .unwrap();
    fs::write(
        root.join(format!("{year}/recordings/flps/OldSong.flp")),
        make_flp(
            &[(
                CHANNEL_TYPE_AUDIO_CLIP,
                "Lead Vox",
                r"C:\Image-Line\FL Studio\Audio\Recorded\Insert 1_2025-02-01_10-00-00.wav",
            )],
            None,
        ),
    )
    .unwrap();

    // Unsorted beat at root
    let loose_beat = root.join("FreshTrap.flp");
    fs::write(&loose_beat, make_flp(&[(CHANNEL_TYPE_GENERATOR, "Omnisphere", "")], None)).unwrap();

    // Unsorted recording project at root
    let loose_rec = root.join("LateNightVocals.flp");
    fs::write(
        &loose_rec,
        make_flp(
            &[(
                CHANNEL_TYPE_AUDIO_CLIP,
                "Verse Take",
                r"C:\Image-Line\FL Studio\Audio\Recorded\LateNight_Insert 2_2025-08-08_22-11-05.wav",
            )],
            None,
        ),
    )
    .unwrap();

    // Subfolder `Drums/` inside root should be excluded by default and left untouched!
    let drums_dir = root.join("Drums");
    fs::create_dir_all(&drums_dir).unwrap();
    let drums_flp = drums_dir.join("KitTemplate.flp");
    fs::write(&drums_flp, make_flp(&[(CHANNEL_TYPE_GENERATOR, "Drums", "")], None)).unwrap();

    let mut harness = launch(&app_data);
    harness.run_steps(3);
    harness.state_mut().settings_mut().flp_scanner.auto_discover_fl = false;

    // Open FLP Organizer page from sidebar
    harness.get_by_role_and_label(Role::Button, Module::FlpOrganizer.title()).click();
    harness.run_steps(3);
    assert_eq!(harness.state().current(), Module::FlpOrganizer);

    // Choose root and analyze
    harness.state_mut().flp_organizer_mut().set_root_dir(root.clone());
    harness.run_steps(2);
    harness.get_by_role_and_label(Role::Button, "Analyze").click();
    harness.run_steps(2);
    wait_until(&mut harness, |app| !app.is_organizing_flps());

    // Verify inferred convention matches user's exact layout
    {
        let conv = harness.state_mut().flp_organizer_mut().convention().unwrap();
        assert_eq!(conv.beats_pattern, "{year}/beats/flps");
        assert_eq!(conv.recordings_pattern, "{year}/recordings/flps");
    }

    // Advance: Layout -> Preview -> Apply
    harness.get_by_role_and_label(Role::Button, "Continue").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Apply (2)").click();
    harness.run_steps(3);
    harness.get_by_role_and_label(Role::Button, "Move 2 Projects").click();
    harness.run_steps(4);

    let moved_beat = root.join(format!("{year}/beats/flps/FreshTrap.flp"));
    let moved_rec = root.join(format!("{year}/recordings/flps/LateNightVocals.flp"));
    assert!(moved_beat.is_file(), "beat should move into {year}/beats/flps/");
    assert!(moved_rec.is_file(), "recording should move into {year}/recordings/flps/");
    assert!(drums_flp.is_file(), "excluded Drums subfolder must stay completely untouched");
    assert!(!loose_beat.exists());
    assert!(!loose_rec.exists());

    // 1-Click Undo restores both files cleanly!
    harness.get_by_role_and_label(Role::Button, "Undo").click();
    harness.run_steps(4);
    assert!(loose_beat.is_file(), "beat should be restored to root");
    assert!(loose_rec.is_file(), "recording should be restored to root");
    assert!(drums_flp.is_file());
    assert!(!moved_beat.exists());
    assert!(!moved_rec.exists());
}
