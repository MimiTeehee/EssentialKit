use std::fs::{self, FileTimes};
use std::path::PathBuf;
use std::time::{Duration, UNIX_EPOCH};

use tempfile::TempDir;

use essentialkit::analyzer::{AnalyzeOptions, SimpleDate, analyze_directories};
use essentialkit::classifier::{
    DrumStyle, classify_sample, classify_style, format_numbered_filename,
};
use essentialkit::flp_parser::{
    CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_SAMPLER, parse_flp,
};
use essentialkit::kit_builder::{BuildOptions, build_drumkit, is_existing_kit};
use essentialkit::resolver::{
    SampleResolver, suggest_kit_output_dir, suggest_kit_output_dir_multi,
};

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

fn ev_text_utf16(ev_id: u8, text: &str) -> Vec<u8> {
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

fn ev_text_ascii(ev_id: u8, text: &str) -> Vec<u8> {
    let mut payload = text.as_bytes().to_vec();
    payload.push(0);
    let mut out = vec![ev_id];
    out.extend(encode_varint(payload.len()));
    out.extend(payload);
    out
}

fn ev_bytes(ev_id: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![ev_id];
    out.extend(encode_varint(payload.len()));
    out.extend_from_slice(payload);
    out
}

fn make_synthetic_flp(
    version: &str,
    event_172_mode: usize,
    channels: &[(u16, u8, &str, &str)],
    note_channel_ids: &[u16],
    playlist_channel_ids: &[u16],
    playlist_stride: usize,
) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend(ev_text_ascii(199, version));

    if event_172_mode == 1 {
        body.extend([172, 1]);
    } else {
        body.push(172);
        body.extend_from_slice(&123_456u32.to_le_bytes());
    }

    for &(iid, ch_type, name, sample_path) in channels {
        body.push(64);
        body.extend_from_slice(&iid.to_le_bytes());
        body.extend([21, ch_type]);
        body.extend(ev_text_utf16(203, name));
        if !sample_path.is_empty() {
            body.extend(ev_text_utf16(196, sample_path));
        }
    }

    if !note_channel_ids.is_empty() {
        let mut notes_blob = Vec::new();
        for &ch_id in note_channel_ids {
            let mut rec = [0u8; 24];
            rec[6..8].copy_from_slice(&ch_id.to_le_bytes());
            notes_blob.extend_from_slice(&rec);
        }
        body.extend(ev_bytes(224, &notes_blob));
    }

    if !playlist_channel_ids.is_empty() {
        let mut pl_blob = Vec::new();
        let pbase: u16 = 0x5000;
        for &ch_id in playlist_channel_ids {
            let mut rec = vec![0u8; playlist_stride];
            rec[4..6].copy_from_slice(&pbase.to_le_bytes());
            rec[6..8].copy_from_slice(&ch_id.to_le_bytes());
            pl_blob.extend(rec);
        }
        body.extend(ev_bytes(233, &pl_blob));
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

#[test]
fn parses_fl26_event_172_one_byte() {
    let raw = make_synthetic_flp(
        "26.1.7.5653",
        1,
        &[
            (0, CHANNEL_TYPE_SAMPLER, "Kick 1", r"C:\Drums\Kicks\Kick 1.wav"),
            (1, CHANNEL_TYPE_SAMPLER, "Unused Hat", r"C:\Drums\Hats\Unused.wav"),
            (2, CHANNEL_TYPE_AUDIO_CLIP, "Crash", r"C:\Drums\FX\Big Crash.wav"),
        ],
        &[0, 0, 0],
        &[2],
        88,
    );

    let td = TempDir::new().unwrap();
    let flp_path = td.path().join("beat.flp");
    fs::write(&flp_path, raw).unwrap();

    let proj = parse_flp(&flp_path);
    assert!(proj.parse_error.is_none());
    assert_eq!(proj.fl_version, "26.1.7.5653");
    assert_eq!(proj.channels.len(), 3);

    assert_eq!(proj.channels[0].sample_path, r"C:\Drums\Kicks\Kick 1.wav");
    assert_eq!(proj.channels[0].note_count, 3);
    assert!(proj.channels[0].is_used());

    assert_eq!(proj.channels[1].note_count, 0);
    assert!(!proj.channels[1].is_used());

    assert_eq!(proj.channels[2].playlist_count, 1);
    assert!(proj.channels[2].is_used());
}

#[test]
fn parses_classic_event_172_four_bytes_fallback() {
    let raw = make_synthetic_flp(
        "20.8.4.2576",
        4,
        &[(0, CHANNEL_TYPE_SAMPLER, "Snare", r"C:\Drums\Snares\Tight Snare.wav")],
        &[0, 0],
        &[],
        32,
    );

    let td = TempDir::new().unwrap();
    let flp_path = td.path().join("old.flp");
    fs::write(&flp_path, raw).unwrap();

    let proj = parse_flp(&flp_path);
    assert!(proj.parse_error.is_none());
    assert_eq!(proj.fl_version, "20.8.4.2576");
    assert_eq!(proj.channels.len(), 1);
    assert_eq!(proj.channels[0].sample_path, r"C:\Drums\Snares\Tight Snare.wav");
    assert_eq!(proj.channels[0].note_count, 2);
}

#[test]
fn classifies_filenames_and_kit_folders() {
    let cases = [
        (r"C:\Drums\Kicks\AETS2 Tech Kick 08.wav", "Kicks", true),
        (r"C:\Drums\Kit\1 ♯ drums\hihat\1 ♯ sochi.wav", "Hi-Hats", true),
        (r"C:\Drums\Kit\1 ♯ drums\oh\1 ♯ sochi.wav", "Open Hats", true),
        (r"C:\Drums\Kit\1 ♯ drums\clap\ken ♯ sochi.wav", "Claps", true),
        (r"C:\Drums\Kit\1 ♯ drums\808 + reese\slow bpm ♯ sochi.wav", "808s", true),
        (r"C:\Drums\Kit\｢03｣ ⊰ Snares ⊱\╰┈┈⋗ Soft\softy.wav", "Snares", true),
        (r"C:\Drums\Kit\percs\[iv]junglesnr.wav", "Snares", true),
        (r"C:\Drums\Kit\Klaps\Fav Klap.wav", "Claps", true),
        (r"C:\Drums\Kit\hihat\riser hat transition ♯ sochi.wav", "FX & Risers", true),
        (r"C:\Drums\Kit\Open Hats\[tumfy] crash - special.wav", "Cymbals & Crashes", true),
        (r"C:\Drums\Kit\Percussion\Perc Loop 20 - 128 BPM.wav", "Loops", false),
        (r"C:\Users\Producer\Downloads\@conz.xo - fs brass (mid).wav", "Melodic", false),
        (r"%FLStudioUserData%\Audio\Recorded\untitled_2026-12-04_Record.wav", "Recorded", false),
    ];

    for (path, expected_cat, expected_drum) in cases {
        let cls = classify_sample(path, "");
        assert_eq!(cls.category, expected_cat, "failed on {path}");
        assert_eq!(cls.is_drum, expected_drum, "failed on {path}");
    }
}

#[test]
fn classifies_edm_vs_trap_kits_and_numbered_names() {
    let edm_paths = [
        r"C:\Drums\Vengeance - Essential Clubsounds Vol.4\VEC4 Kicks\VEC4 Kick 01.wav",
        r"C:\Drums\Vengeance - Essential House Vol.2\VEH2 Open Hihats - 074.wav",
        r"C:\Drums\UK GARAGE\Percs\ukg_perc_1.wav",
        r"C:\Drums\Xylarion - Aethral Essential Techcore Sounds Vol.2\AETS2 Tech Kick 08.wav",
        r"C:\Drums\Snail's House Sounds Vol.1 β\Kicks\kawaii_kick.wav",
        r"C:\Drums\OMFG Style Sample Pack\Snares\snare1.wav",
        r"C:\Drums\ALL IN RHYX Vol.6-VIP VERSION\Percs\hit.wav",
        r"C:\Drums\lapix HiTECH NINJA SAMPLES Bundle\HNS1 Clap 07.wav",
        r"C:\Drums\KSHMR Volume 3\Kicks\kick.wav",
        r"C:\Drums\SomePack\Cymatics Perc 01.wav",
    ];
    for p in edm_paths {
        assert_eq!(classify_style(p, &[]), DrumStyle::Edm, "expected EDM for {p}");
    }

    let trap_paths = [
        r"C:\Drums\-- ♯ sochi archangel kit --\1 ♯ drums\clap\ken ♯ sochi.wav",
        r"C:\Drums\! ∼⊰ oiwa renaissance kit ⊱∽\｢03｣ ⊰ Snares ⊱\Bounce.wav",
        r"C:\Drums\Ginseng Trauma Drumkit\KICK\KICK - Final Track [Ginseng].wav",
        r"C:\Drums\( ^-^)♪ @inno1k rebirth kit ★,｡･･ﾟ\1 - drums & essentials\bass\[t] (bass) winner 808.wav",
    ];
    for p in trap_paths {
        assert_eq!(classify_style(p, &[]), DrumStyle::Trap, "expected Trap for {p}");
    }

    // Custom extra EDM keyword override
    assert_eq!(
        classify_style(r"C:\Drums\Dylan Brady Drum Pack\kick.wav", &["dylan brady".to_string()]),
        DrumStyle::Edm
    );

    // Numbered filename formatting
    assert_eq!(format_numbered_filename("808s", 1, "[t] (bass) winner 808.wav"), "808 (1).wav");
    assert_eq!(format_numbered_filename("Kicks", 3, "AETS2 Tech Kick 08.wav"), "Kick (3).wav");
    assert_eq!(format_numbered_filename("Hi-Hats", 2, "ez hat.WAV"), "Hi-Hat (2).WAV");
    assert_eq!(format_numbered_filename("Percs", 1, "perc.wav"), "Perc (1).wav");
}

#[test]
fn resolver_disambiguates_duplicate_filenames_by_parent_folder() {
    let td = TempDir::new().unwrap();
    let f1 = td.path().join("KitOne").join("Snares").join("hit.wav");
    let f2 = td.path().join("KitTwo").join("Kicks").join("hit.wav");
    fs::create_dir_all(f1.parent().unwrap()).unwrap();
    fs::create_dir_all(f2.parent().unwrap()).unwrap();
    fs::write(&f1, b"SNARE").unwrap();
    fs::write(&f2, b"KICK").unwrap();

    let resolver = SampleResolver::new(&[td.path().to_path_buf()], false);
    let r1 = resolver.resolve(r"D:\Old\KitOne\Snares\hit.wav").unwrap();
    let r2 = resolver.resolve(r"D:\Old\KitTwo\Kicks\hit.wav").unwrap();

    assert_eq!(fs::read(r1).unwrap(), b"SNARE");
    assert_eq!(fs::read(r2).unwrap(), b"KICK");
}

#[test]
fn end_to_end_edm_trap_split_and_numbered_renaming() {
    let td = TempDir::new().unwrap();
    let flp_dir = td.path().join("flps");
    let drums_dir = td.path().join("moved_drums");
    let out_dir = td.path().join("out_kit");

    fs::create_dir_all(&flp_dir).unwrap();
    fs::create_dir_all(drums_dir.join("Sochi Kit").join("808")).unwrap();
    fs::create_dir_all(drums_dir.join("Xylarion - Aethral Techcore").join("Kicks")).unwrap();

    let trap_808_top = drums_dir.join("Sochi Kit").join("808").join("winner_808.wav");
    let trap_808_second = drums_dir.join("Sochi Kit").join("808").join("spinz_808.wav");
    let edm_kick = drums_dir
        .join("Xylarion - Aethral Techcore")
        .join("Kicks")
        .join("AETS2 Tech Kick 08.wav");
    fs::write(&trap_808_top, b"TOP_808").unwrap();
    fs::write(&trap_808_second, b"SECOND_808").unwrap();
    fs::write(&edm_kick, b"EDM_KICK").unwrap();

    // Project 1 uses winner_808, spinz_808, and EDM kick (from old F:\OldDrums path)
    let p1 = make_synthetic_flp(
        "26.1.4.5589",
        1,
        &[
            (0, CHANNEL_TYPE_SAMPLER, "808a", r"F:\OldDrums\Sochi Kit\808\winner_808.wav"),
            (1, CHANNEL_TYPE_SAMPLER, "808b", r"F:\OldDrums\Sochi Kit\808\spinz_808.wav"),
            (2, CHANNEL_TYPE_SAMPLER, "k", r"F:\OldDrums\Xylarion - Aethral Techcore\Kicks\AETS2 Tech Kick 08.wav"),
        ],
        &[0, 0, 1, 2, 2],
        &[],
        88,
    );
    // Project 2 also uses winner_808 (from moved C:\Desktop\Drums path) -> makes winner_808 rank #1 (2 projs)
    let p2 = make_synthetic_flp(
        "25.2.5.5319",
        1,
        &[(0, CHANNEL_TYPE_SAMPLER, "808a", r"C:\Desktop\Drums\Sochi Kit\808\winner_808.wav")],
        &[0, 0, 0],
        &[],
        80,
    );
    fs::write(flp_dir.join("beat1.flp"), p1).unwrap();
    fs::write(flp_dir.join("beat2.flp"), p2).unwrap();

    let opts = AnalyzeOptions {
        search_dirs: vec![drums_dir],
        auto_discover_fl: false,
        ..Default::default()
    };
    let analysis = analyze_directories(&[flp_dir], &opts);
    assert_eq!(analysis.parsed_flps, 2);
    assert_eq!(analysis.samples.len(), 3);

    // Default BuildOptions: split_by_style = true, rename_sequential = true
    let build = build_drumkit(
        &analysis,
        &out_dir,
        &BuildOptions {
            per_category: 5,
            ..Default::default()
        },
    )
    .unwrap();

    assert_eq!(build.copied.len(), 3);
    // Trap/808s/808 (1).wav must be winner_808 (2 projects), 808 (2).wav must be spinz_808 (1 project)
    assert_eq!(
        fs::read(out_dir.join("Trap").join("808s").join("808 (1).wav")).unwrap(),
        b"TOP_808"
    );
    assert_eq!(
        fs::read(out_dir.join("Trap").join("808s").join("808 (2).wav")).unwrap(),
        b"SECOND_808"
    );
    // EDM/Kicks/Kick (1).wav must be the Xylarion Tech Kick
    assert_eq!(
        fs::read(out_dir.join("EDM").join("Kicks").join("Kick (1).wav")).unwrap(),
        b"EDM_KICK"
    );

    let report_text = fs::read_to_string(out_dir.join("kit_report.json")).unwrap();
    let report: serde_json::Value = serde_json::from_str(&report_text).unwrap();
    assert_eq!(report["copied_count"], 3);
    assert_eq!(report["split_by_style"], true);
    assert_eq!(report["rename_sequential"], true);
    assert_eq!(
        PathBuf::from(report["output_dir"].as_str().unwrap()),
        out_dir
    );
    assert!(is_existing_kit(&out_dir));

    // Place a custom user file inside out_dir and run an update with only 1 sound per category:
    // Update should replace old numbered category files cleanly while keeping custom user files!
    let custom_note = out_dir.join("my_notes.txt");
    fs::write(&custom_note, b"keep me").unwrap();

    let updated = build_drumkit(
        &analysis,
        &out_dir,
        &BuildOptions {
            per_category: 1,
            update_existing: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(updated.was_update);
    assert_eq!(updated.copied.len(), 2); // 1 Trap 808 + 1 EDM Kick
    assert!(out_dir.join("Trap").join("808s").join("808 (1).wav").is_file());
    assert!(!out_dir.join("Trap").join("808s").join("808 (2).wav").exists());
    assert_eq!(fs::read(&custom_note).unwrap(), b"keep me");
}

#[test]
fn defaults_output_to_user_drums_extra_search_folder() {
    let td = TempDir::new().unwrap();
    let flps = td.path().join("Beats").join("2026").join("FLPS");
    let drums = td.path().join("Beats").join("Drums");
    let other = td.path().join("Downloads");
    fs::create_dir_all(&flps).unwrap();
    fs::create_dir_all(&drums).unwrap();
    fs::create_dir_all(&other).unwrap();

    let out = suggest_kit_output_dir(&[other, drums.clone()], &flps);
    assert_eq!(out, drums.join("EssentialKit_2026"));

    let flps_2025 = td.path().join("Beats").join("2025").join("FLPS");
    fs::create_dir_all(&flps_2025).unwrap();
    let out_multi = suggest_kit_output_dir_multi(std::slice::from_ref(&drums), &[flps_2025, flps]);
    assert_eq!(out_multi, drums.join("EssentialKit_2025_2026"));
}

#[test]
fn simple_date_parsing_and_calendar_math() {
    let d = SimpleDate::parse("2024-02-29").unwrap();
    assert_eq!(d.to_string(), "2024-02-29");
    let epoch_days = d.to_days_since_epoch();
    assert_eq!(SimpleDate::from_days_since_epoch(epoch_days), d);

    assert!(SimpleDate::parse("2025-02-29").is_err());
    assert_eq!(
        SimpleDate::parse("2026-06").unwrap(),
        SimpleDate::new(2026, 6, 1).unwrap()
    );
    assert_eq!(
        SimpleDate::parse_upper("2026-02").unwrap(),
        SimpleDate::new(2026, 2, 28).unwrap()
    );
    assert_eq!(
        SimpleDate::parse_upper("2024-02").unwrap(),
        SimpleDate::new(2024, 2, 29).unwrap()
    );
    assert_eq!(
        SimpleDate::parse_upper("2026").unwrap(),
        SimpleDate::new(2026, 12, 31).unwrap()
    );
}

#[test]
fn filters_flps_by_date_range_and_scans_multiple_folders() {
    let td = TempDir::new().unwrap();
    let dir_a = td.path().join("2025_FLPS");
    let dir_b = td.path().join("2026_FLPS");
    let drums_dir = td.path().join("Drums").join("Kicks");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();
    fs::create_dir_all(&drums_dir).unwrap();

    let old_kick = drums_dir.join("old_kick.wav");
    let new_kick = drums_dir.join("new_kick.wav");
    fs::write(&old_kick, b"OLD").unwrap();
    fs::write(&new_kick, b"NEW").unwrap();

    let flp_old_raw = make_synthetic_flp(
        "26.1.4.5589",
        1,
        &[(0, CHANNEL_TYPE_SAMPLER, "k", old_kick.to_str().unwrap())],
        &[0],
        &[],
        88,
    );
    let flp_new_raw = make_synthetic_flp(
        "26.1.4.5589",
        1,
        &[(0, CHANNEL_TYPE_SAMPLER, "k", new_kick.to_str().unwrap())],
        &[0],
        &[],
        88,
    );

    let set_mtime = |path: &std::path::Path, date: SimpleDate| {
        let secs = (date.to_days_since_epoch() as u64) * 86_400 + 43_200;
        let st = UNIX_EPOCH + Duration::from_secs(secs);
        let f = fs::File::options().write(true).open(path).unwrap();
        f.set_times(FileTimes::new().set_modified(st)).unwrap();
    };

    let p_old = dir_a.join("old_beat.flp");
    let p_mid = dir_a.join("mid_beat.flp");
    let p_new = dir_b.join("new_beat.flp");
    fs::write(&p_old, &flp_old_raw).unwrap();
    fs::write(&p_mid, &flp_new_raw).unwrap();
    fs::write(&p_new, &flp_new_raw).unwrap();

    set_mtime(&p_old, SimpleDate::new(2025, 3, 15).unwrap());
    set_mtime(&p_mid, SimpleDate::new(2026, 2, 10).unwrap());
    set_mtime(&p_new, SimpleDate::new(2026, 9, 20).unwrap());

    // Multi-folder scan without date filter includes all 3 FLPs across both folders
    let all = analyze_directories(
        &[dir_a.clone(), dir_b.clone()],
        &AnalyzeOptions {
            auto_discover_fl: false,
            ..Default::default()
        },
    );
    assert_eq!(all.parsed_flps, 3);
    assert_eq!(all.total_flps_before_date_filter, 3);
    assert_eq!(all.skipped_by_date, 0);
    assert_eq!(all.oldest_flp_date, SimpleDate::new(2025, 3, 15));
    assert_eq!(all.newest_flp_date, SimpleDate::new(2026, 9, 20));
    assert_eq!(all.samples.len(), 2);

    // Date-filtered multi-folder scan (only 2026 projects) excludes old_beat.flp before parsing
    let only_2026 = analyze_directories(
        &[dir_a, dir_b],
        &AnalyzeOptions {
            auto_discover_fl: false,
            date_since: SimpleDate::new(2026, 1, 1),
            date_until: SimpleDate::new(2026, 12, 31),
            ..Default::default()
        },
    );
    assert_eq!(only_2026.total_flps_before_date_filter, 3);
    assert_eq!(only_2026.skipped_by_date, 1);
    assert_eq!(only_2026.parsed_flps, 2);
    assert_eq!(only_2026.samples.len(), 1);
    assert_eq!(only_2026.samples[0].filename, "new_kick.wav");
    assert_eq!(only_2026.samples[0].project_count, 2);
}
