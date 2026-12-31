//! Pure-Rust Standard MIDI File (SMF Type 1) encoder and `.zip` exporter for FL Studio
//! (`.flp`) projects.
//!
//! Exports a clean, DAW-ready `.zip` archive containing:
//! - `<Project> - Full Arrangement.mid`: multi-track Type 1 MIDI file with tempo, time
//!   signature, and one named track per active channel across the playlist arrangement.
//! - `Channels/<NN> - <Channel>.mid`: individual MIDI file per active channel.
//! - `Patterns/<NN> - <Pattern>.mid`: individual MIDI file per non-empty pattern.

use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};

use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

use super::flp_parser::{
    CHANNEL_TYPE_AUTOMATION, FlpNote, FlpProject, PlaylistClipKind, parse_flp_full,
};
use crate::utils::filesystem::safe_component;

/// Summary returned after writing an exported MIDI `.zip` archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MidiExportDone {
    pub archive: PathBuf,
    pub midi_files_written: usize,
    pub channel_files: usize,
    pub pattern_files: usize,
    pub total_notes: usize,
}

#[derive(Debug, Clone)]
struct MidiTrack {
    name: String,
    midi_channel: u8,
    notes: Vec<MidiNote>,
}

#[derive(Debug, Clone, Copy)]
struct MidiNote {
    start_tick: u32,
    duration_ticks: u32,
    key: u8,
    velocity: u8,
}

/// Encode an unsigned integer as a standard MIDI variable-length quantity (VLQ).
pub fn write_vlq(out: &mut Vec<u8>, mut value: u32) {
    let mut buf = [0u8; 5];
    let mut len = 0usize;
    buf[len] = (value & 0x7F) as u8;
    len += 1;
    value >>= 7;
    while value > 0 {
        buf[len] = ((value & 0x7F) as u8) | 0x80;
        len += 1;
        value >>= 7;
    }
    for i in (0..len).rev() {
        out.push(buf[i]);
    }
}

fn push_track_chunk(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

fn push_meta_text(track: &mut Vec<u8>, delta: u32, meta_type: u8, text: &str) {
    let bytes = text.as_bytes();
    let len = bytes.len().min(u16::MAX as usize);
    write_vlq(track, delta);
    track.push(0xFF);
    track.push(meta_type);
    write_vlq(track, len as u32);
    track.extend_from_slice(&bytes[..len]);
}

/// Encode a Tempo + Time Signature conductor track (Track 0 of an SMF Type 1 file).
fn encode_conductor_track(name: &str, bpm: f64, beats_per_bar: u8) -> Vec<u8> {
    let mut trk = Vec::new();
    if !name.is_empty() {
        push_meta_text(&mut trk, 0, 0x03, name);
    }
    // Time Signature: FF 58 04 <nn> <dd=2 (quarter)> <cc=24> <bb=8>
    let nn = beats_per_bar.clamp(1, 32);
    trk.extend_from_slice(&[0x00, 0xFF, 0x58, 0x04, nn, 0x02, 24, 8]);

    // Tempo: FF 51 03 <t2> <t1> <t0> (microseconds per quarter note)
    let us_per_quarter = (60_000_000.0 / bpm.clamp(20.0, 400.0)).round() as u32;
    trk.extend_from_slice(&[
        0x00,
        0xFF,
        0x51,
        0x03,
        ((us_per_quarter >> 16) & 0xFF) as u8,
        ((us_per_quarter >> 8) & 0xFF) as u8,
        (us_per_quarter & 0xFF) as u8,
    ]);

    // End of Track
    trk.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);
    trk
}

/// Encode one note track (`MTrk` payload) with stable Note-Off-before-Note-On ordering.
fn encode_note_track(track: &MidiTrack) -> Vec<u8> {
    let mut trk = Vec::new();
    if !track.name.is_empty() {
        push_meta_text(&mut trk, 0, 0x03, &track.name);
    }

    // (tick, kind: 0 = NoteOff, 1 = NoteOn, key, velocity)
    let mut events: Vec<(u32, u8, u8, u8)> = Vec::with_capacity(track.notes.len() * 2);
    for n in &track.notes {
        let start = n.start_tick;
        let end = start.saturating_add(n.duration_ticks.max(1));
        events.push((start, 1, n.key, n.velocity));
        events.push((end, 0, n.key, 0));
    }
    events.sort_by_key(|&(tick, kind, key, _)| (tick, kind, key));

    let ch = track.midi_channel & 0x0F;
    let mut last_tick = 0u32;
    for (tick, kind, key, vel) in events {
        let delta = tick.saturating_sub(last_tick);
        last_tick = tick;
        write_vlq(&mut trk, delta);
        if kind == 1 {
            trk.push(0x90 | ch);
            trk.push(key & 0x7F);
            trk.push(vel.clamp(1, 127));
        } else {
            trk.push(0x80 | ch);
            trk.push(key & 0x7F);
            trk.push(0);
        }
    }

    // End of Track
    trk.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);
    trk
}

/// Encode a Standard MIDI File (Format 1) from conductor info and note tracks.
fn encode_smf(title: &str, bpm: f64, beats_per_bar: u8, ppq: u16, tracks: &[MidiTrack]) -> Vec<u8> {
    let division = ppq.clamp(24, 960);
    let track_count = (1 + tracks.len()).min(u16::MAX as usize) as u16;
    let mut out = Vec::with_capacity(256 + tracks.len() * 128);
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&track_count.to_be_bytes());
    out.extend_from_slice(&division.to_be_bytes());

    let conductor = encode_conductor_track(title, bpm, beats_per_bar);
    push_track_chunk(&mut out, &conductor);
    for t in tracks {
        let payload = encode_note_track(t);
        push_track_chunk(&mut out, &payload);
    }
    out
}

fn convert_flp_note(
    note: &FlpNote,
    offset_ticks: u32,
    max_clip_len: Option<u32>,
    ppq: u16,
) -> Option<MidiNote> {
    if let Some(limit) = max_clip_len
        && note.pos >= limit
    {
        return None;
    }
    let step_default = (u32::from(ppq.max(24)) / 4).max(1);
    let duration_ticks = match (note.duration, max_clip_len) {
        (0, Some(limit)) => step_default.min(limit.saturating_sub(note.pos)).max(1),
        (0, None) => step_default,
        (d, Some(limit)) => d.min(limit.saturating_sub(note.pos)).max(1),
        (d, None) => d,
    };
    Some(MidiNote {
        start_tick: offset_ticks.saturating_add(note.pos),
        duration_ticks,
        key: note.key.min(127) as u8,
        velocity: note.velocity.clamp(1, 127),
    })
}

fn channel_name_for(project: &FlpProject, iid: u16) -> String {
    project
        .channel(iid)
        .map(|ch| ch.display_name())
        .unwrap_or_else(|| format!("Channel {}", iid + 1))
}

fn is_automation(project: &FlpProject, iid: u16) -> bool {
    project.channel(iid).is_some_and(|ch| ch.channel_type == Some(CHANNEL_TYPE_AUTOMATION))
}

/// Collect full-arrangement MIDI tracks grouped by channel IID.
/// Falls back to concatenating non-empty patterns sequentially if no playlist clips exist.
fn collect_arranged_tracks(project: &FlpProject) -> Vec<MidiTrack> {
    let mut by_channel: BTreeMap<u16, Vec<MidiNote>> = BTreeMap::new();
    let ppq = project.ppq.max(24);

    let has_active_pattern_clips = project.primary_arrangement().is_some_and(|arr| {
        arr.clips.iter().any(|c| !c.muted && matches!(c.kind, PlaylistClipKind::Pattern(_)))
    });

    if has_active_pattern_clips {
        if let Some(arr) = project.primary_arrangement() {
            for clip in arr.clips.iter().filter(|c| !c.muted) {
                if let PlaylistClipKind::Pattern(pat_id) = clip.kind
                    && let Some(pat) = project.pattern(pat_id)
                {
                    let limit = (clip.length > 0).then_some(clip.length);
                    for note in &pat.notes {
                        if is_automation(project, note.channel_iid) {
                            continue;
                        }
                        if let Some(mn) = convert_flp_note(note, clip.pos, limit, ppq) {
                            by_channel.entry(note.channel_iid).or_default().push(mn);
                        }
                    }
                }
            }
        }
    } else {
        let bar = project.bar_ticks().max(1);
        let mut cursor = 0u32;
        for pat in &project.patterns {
            if pat.notes.is_empty() {
                continue;
            }
            for note in &pat.notes {
                if is_automation(project, note.channel_iid) {
                    continue;
                }
                if let Some(mn) = convert_flp_note(note, cursor, None, ppq) {
                    by_channel.entry(note.channel_iid).or_default().push(mn);
                }
            }
            cursor = cursor.saturating_add(pat.length_ticks(bar));
        }
    }

    by_channel
        .into_iter()
        .enumerate()
        .filter(|(_, (_, notes))| !notes.is_empty())
        .map(|(idx, (iid, notes))| MidiTrack {
            name: channel_name_for(project, iid),
            midi_channel: (idx % 16) as u8,
            notes,
        })
        .collect()
}

/// Export all MIDI data from `project` into a `.zip` archive at `destination_zip`.
/// Writes to a temporary file first and renames atomically so no partial `.zip` is left behind.
pub fn export_project_midi_zip(
    project: &FlpProject,
    destination_zip: &Path,
) -> Result<MidiExportDone, String> {
    let arranged_tracks = collect_arranged_tracks(project);
    let non_empty_patterns: Vec<_> = project
        .patterns
        .iter()
        .filter(|p| p.notes.iter().any(|n| !is_automation(project, n.channel_iid)))
        .collect();

    if arranged_tracks.is_empty() && non_empty_patterns.is_empty() {
        return Err("This project has no MIDI notes to export.".to_owned());
    }

    if let Some(parent) = destination_zip.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create folder: {e}"))?;
    }

    let tmp_name = format!(
        "~{}.{}.tmp",
        destination_zip.file_name().and_then(|n| n.to_str()).unwrap_or("midi.zip"),
        std::process::id()
    );
    let temp_path = destination_zip.with_file_name(tmp_name);

    let bpm = project.bpm();
    let beats_per_bar = project.beats_per_bar;
    let ppq = project.ppq.max(24);
    let project_name = safe_component(&project.name());

    let write_res = (|| -> io::Result<(usize, usize, usize, usize)> {
        let file = File::create(&temp_path)?;
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut used_paths: HashSet<String> = HashSet::new();
        let mut unique_entry = |candidate: String| -> String {
            if used_paths.insert(candidate.to_lowercase()) {
                return candidate;
            }
            let (base, ext) = candidate.rsplit_once('.').unwrap_or((&candidate, ""));
            let mut n = 2usize;
            loop {
                let next = if ext.is_empty() {
                    format!("{base} ({n})")
                } else {
                    format!("{base} ({n}).{ext}")
                };
                if used_paths.insert(next.to_lowercase()) {
                    return next;
                }
                n += 1;
            }
        };

        let mut midi_files = 0usize;
        let mut channel_files = 0usize;
        let mut pattern_files = 0usize;
        let total_notes: usize = arranged_tracks.iter().map(|t| t.notes.len()).sum();

        // 1. Full multi-track arrangement MIDI
        if !arranged_tracks.is_empty() {
            let full_bytes = encode_smf(&project.name(), bpm, beats_per_bar, ppq, &arranged_tracks);
            let entry_name = unique_entry(format!("{project_name} - Full Arrangement.mid"));
            zip.start_file(entry_name, opts).map_err(io::Error::other)?;
            zip.write_all(&full_bytes)?;
            midi_files += 1;

            // 2. Individual per-channel MIDI files (`Channels/01 - Piano.mid`)
            for (i, track) in arranged_tracks.iter().enumerate() {
                let single = MidiTrack { midi_channel: 0, ..track.clone() };
                let bytes = encode_smf(&track.name, bpm, beats_per_bar, ppq, &[single]);
                let ch_file = safe_component(&track.name);
                let entry_name = unique_entry(format!("Channels/{:02} - {ch_file}.mid", i + 1));
                zip.start_file(entry_name, opts).map_err(io::Error::other)?;
                zip.write_all(&bytes)?;
                midi_files += 1;
                channel_files += 1;
            }
        }

        // 3. Individual per-pattern MIDI files (`Patterns/01 - Main Beat.mid`)
        for (i, pat) in non_empty_patterns.iter().enumerate() {
            let mut pat_by_ch: BTreeMap<u16, Vec<MidiNote>> = BTreeMap::new();
            for note in &pat.notes {
                if is_automation(project, note.channel_iid) {
                    continue;
                }
                if let Some(mn) = convert_flp_note(note, 0, None, ppq) {
                    pat_by_ch.entry(note.channel_iid).or_default().push(mn);
                }
            }
            let pat_tracks: Vec<MidiTrack> = pat_by_ch
                .into_iter()
                .enumerate()
                .map(|(ci, (iid, notes))| MidiTrack {
                    name: channel_name_for(project, iid),
                    midi_channel: (ci % 16) as u8,
                    notes,
                })
                .collect();
            if pat_tracks.is_empty() {
                continue;
            }
            let pat_title = pat.display_name();
            let bytes = encode_smf(&pat_title, bpm, beats_per_bar, ppq, &pat_tracks);
            let pat_file = safe_component(&pat_title);
            let entry_name = unique_entry(format!("Patterns/{:02} - {pat_file}.mid", i + 1));
            zip.start_file(entry_name, opts).map_err(io::Error::other)?;
            zip.write_all(&bytes)?;
            midi_files += 1;
            pattern_files += 1;
        }

        zip.finish().map_err(io::Error::other)?;
        Ok((midi_files, channel_files, pattern_files, total_notes))
    })();

    let (midi_files_written, channel_files, pattern_files, total_notes) = match write_res {
        Ok(stats) => stats,
        Err(err) => {
            let _ = fs::remove_file(&temp_path);
            return Err(format!("Could not write MIDI archive: {err}"));
        }
    };

    if let Err(err) = fs::rename(&temp_path, destination_zip) {
        let _ = fs::remove_file(&temp_path);
        return Err(format!("Could not finalize MIDI archive: {err}"));
    }

    Ok(MidiExportDone {
        archive: destination_zip.to_path_buf(),
        midi_files_written,
        channel_files,
        pattern_files,
        total_notes,
    })
}

/// Convenience helper: parses an `.flp` file in full mode and exports its MIDI `.zip`.
pub fn export_flp_path_midi_zip(
    flp_path: &Path,
    destination_zip: &Path,
) -> Result<MidiExportDone, String> {
    let project = parse_flp_full(flp_path);
    if let Some(err) = &project.parse_error {
        return Err(err.clone());
    }
    export_project_midi_zip(&project, destination_zip)
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use zip::ZipArchive;

    use super::*;
    use crate::core::flp_parser::{
        CHANNEL_TYPE_GENERATOR, CHANNEL_TYPE_SAMPLER, FlpArrangement, FlpChannel, FlpPattern,
        PlaylistClip,
    };

    #[test]
    fn vlq_encodes_midi_boundaries_accurately() {
        for (val, expected) in [
            (0u32, vec![0x00]),
            (0x7F, vec![0x7F]),
            (0x80, vec![0x81, 0x00]),
            (0x3FFF, vec![0xFF, 0x7F]),
            (0x4000, vec![0x81, 0x80, 0x00]),
        ] {
            let mut out = Vec::new();
            write_vlq(&mut out, val);
            assert_eq!(out, expected, "vlq({val:#x})");
        }
    }

    #[test]
    fn exports_valid_smf_midi_zip_with_arrangement_channels_and_patterns() {
        let dir = tempfile::tempdir().unwrap();
        let out_zip = dir.path().join("Midnight MIDI.zip");

        let project = FlpProject {
            path: PathBuf::from("Midnight.flp"),
            fl_version: "24.1.0".to_owned(),
            ppq: 96,
            tempo_bpm: Some(140.0),
            beats_per_bar: 4,
            steps_per_beat: 4,
            data_path: String::new(),
            created_year: Some(2025),
            created_unix_secs: None,
            declared_channel_count: 2,
            channels: vec![
                FlpChannel {
                    iid: 0,
                    channel_type: Some(CHANNEL_TYPE_GENERATOR),
                    enabled: true,
                    name: "Grand Piano".to_owned(),
                    plugin_name: "FL Keys".to_owned(),
                    preset_name: None,
                    library_name: None,
                    sample_path: String::new(),
                    color: None,
                    note_count: 2,
                    playlist_count: 0,
                    active_playlist_count: 0,
                },
                FlpChannel {
                    iid: 1,
                    channel_type: Some(CHANNEL_TYPE_SAMPLER),
                    enabled: true,
                    name: "Trap Kick".to_owned(),
                    plugin_name: "Sampler".to_owned(),
                    preset_name: None,
                    library_name: None,
                    sample_path: String::new(),
                    color: None,
                    note_count: 2,
                    playlist_count: 0,
                    active_playlist_count: 0,
                },
            ],
            patterns: vec![FlpPattern {
                id: 1,
                name: "Main Loop".to_owned(),
                color: None,
                notes: vec![
                    FlpNote {
                        pos: 0,
                        duration: 96,
                        channel_iid: 0,
                        key: 60,
                        fine_pitch: 120,
                        pan: 64,
                        velocity: 100,
                        flags: 0,
                    },
                    FlpNote {
                        pos: 96,
                        duration: 96,
                        channel_iid: 0,
                        key: 64,
                        fine_pitch: 120,
                        pan: 64,
                        velocity: 95,
                        flags: 0,
                    },
                    // Step-sequencer hit (`duration == 0`) -> should become valid positive duration
                    FlpNote {
                        pos: 0,
                        duration: 0,
                        channel_iid: 1,
                        key: 60,
                        fine_pitch: 120,
                        pan: 64,
                        velocity: 120,
                        flags: 0,
                    },
                    FlpNote {
                        pos: 192,
                        duration: 0,
                        channel_iid: 1,
                        key: 60,
                        fine_pitch: 120,
                        pan: 64,
                        velocity: 115,
                        flags: 0,
                    },
                ],
            }],
            arrangements: vec![FlpArrangement {
                id: 0,
                name: "Arrangement 1".to_owned(),
                clips: vec![PlaylistClip {
                    pos: 0,
                    length: 384,
                    track_index: 0,
                    kind: PlaylistClipKind::Pattern(1),
                    muted: false,
                    start_offset_beats: None,
                }],
            }],
            track_names: Default::default(),
            fx_plugins: Vec::new(),
            parse_error: None,
        };

        let done = export_project_midi_zip(&project, &out_zip).unwrap();
        assert_eq!(done.midi_files_written, 4); // Full + 2 channels + 1 pattern
        assert_eq!(done.channel_files, 2);
        assert_eq!(done.pattern_files, 1);
        assert_eq!(done.total_notes, 4);

        let file = File::open(&out_zip).unwrap();
        let mut archive = ZipArchive::new(file).unwrap();
        assert_eq!(archive.len(), 4);

        let mut names = Vec::new();
        for i in 0..archive.len() {
            let mut entry = archive.by_index(i).unwrap();
            let entry_name = entry.name().unwrap().into_owned();
            names.push(entry_name.clone());
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            assert_eq!(&bytes[0..4], b"MThd", "valid SMF header for {entry_name}");
            assert_eq!(&bytes[4..8], &6u32.to_be_bytes());
            assert_eq!(&bytes[8..10], &1u16.to_be_bytes());
            assert_eq!(&bytes[12..14], &96u16.to_be_bytes());
            // Walk every MTrk chunk and ensure exact length + End-of-Track marker
            let declared_tracks = u16::from_be_bytes([bytes[10], bytes[11]]) as usize;
            let mut off = 14usize;
            for _ in 0..declared_tracks {
                assert_eq!(&bytes[off..off + 4], b"MTrk");
                let len = u32::from_be_bytes(bytes[off + 4..off + 8].try_into().unwrap()) as usize;
                let end = off + 8 + len;
                assert!(end <= bytes.len());
                assert_eq!(&bytes[end - 3..end], &[0xFF, 0x2F, 0x00]);
                off = end;
            }
            assert_eq!(off, bytes.len());
        }
        assert!(names.contains(&"Midnight - Full Arrangement.mid".to_owned()));
        assert!(names.contains(&"Channels/01 - Grand Piano.mid".to_owned()));
        assert!(names.contains(&"Channels/02 - Trap Kick.mid".to_owned()));
        assert!(names.contains(&"Patterns/01 - Main Loop.mid".to_owned()));
    }

    #[test]
    fn reads_bpm_and_key_from_smf_midi() {
        // Tempo 140 BPM (428571 us/qn) + A minor chord notes on channel 0 + drum hits on ch 9
        let mut trk = Vec::new();
        let mpqn: u32 = (60_000_000.0 / 140.0) as u32;
        trk.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03]);
        trk.extend_from_slice(&mpqn.to_be_bytes()[1..4]);
        // A minor triad (A4=69, C5=72, E5=76) + F# on drum ch 9 (ignored!)
        for key in [69u8, 72, 76, 64, 57, 60] {
            trk.extend_from_slice(&[0x00, 0x90, key, 100]);
            trk.extend_from_slice(&[0x60, 0x80, key, 0]);
        }
        trk.extend_from_slice(&[0x00, 0x99, 42, 100, 0x30, 0x89, 42, 0]);
        trk.extend_from_slice(&[0x00, 0xFF, 0x2F, 0x00]);

        let mut smf = Vec::new();
        smf.extend_from_slice(b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x00\x60");
        smf.extend_from_slice(b"MTrk");
        smf.extend_from_slice(&(trk.len() as u32).to_be_bytes());
        smf.extend_from_slice(&trk);

        let (bpm, key) = read_midi_metadata(&smf);
        assert_eq!(bpm, Some(140.0));
        assert_eq!(key.as_deref(), Some("A minor"));

        // Key signature meta event FF 59 02 (sf=2 sharps, mi=1 minor -> B minor)
        let mut ks = Vec::new();
        ks.extend_from_slice(&[0x00, 0xFF, 0x59, 0x02, 2, 1, 0x00, 0xFF, 0x2F, 0x00]);
        let mut smf_ks = Vec::new();
        smf_ks.extend_from_slice(b"MThd\x00\x00\x00\x06\x00\x00\x00\x01\x00\x60MTrk");
        smf_ks.extend_from_slice(&(ks.len() as u32).to_be_bytes());
        smf_ks.extend_from_slice(&ks);
        let (_, ks_key) = read_midi_metadata(&smf_ks);
        assert_eq!(ks_key.as_deref(), Some("B minor"));

        // Truncated/garbage inputs never panic
        for len in 0..16 {
            let _ = read_midi_metadata(&smf[..len]);
        }
    }
}

/// Reads tempo (BPM) and musical key (`"C# minor"`, `"F major"`, etc.) from a
/// Standard MIDI File (`.mid` / `.midi`). Ignores channel 9 (GM drums) for pitch
/// histogram analysis. Never panics on malformed or truncated bytes.
pub fn read_midi_metadata(bytes: &[u8]) -> (Option<f64>, Option<String>) {
    if bytes.len() < 14 || &bytes[0..4] != b"MThd" {
        return (None, None);
    }
    let hdr_len = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if hdr_len < 6 || 8 + hdr_len > bytes.len() {
        return (None, None);
    }
    let tracks = u16::from_be_bytes([bytes[10], bytes[11]]) as usize;
    let division = u16::from_be_bytes([bytes[12], bytes[13]]);
    if division == 0 || (division & 0x8000) != 0 {
        // SMPTE timecode not needed for key detection; still scan tempo/keysig below
    }

    let mut pos = 8 + hdr_len;
    let mut bpm: Option<f64> = None;
    let mut meta_key: Option<String> = None;
    let mut pitch_weights = [0.0f64; 12];
    let mut tracks_seen = 0usize;

    while pos + 8 <= bytes.len() && tracks_seen < tracks.min(64) {
        if &bytes[pos..pos + 4] != b"MTrk" {
            break;
        }
        let trk_len =
            u32::from_be_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
                as usize;
        pos += 8;
        let end = pos.saturating_add(trk_len).min(bytes.len());
        let mut cur = pos;
        let mut running_status: u8 = 0;
        let mut tick: u64 = 0;
        let mut active: [[Option<u64>; 128]; 16] = [[None; 128]; 16];

        let mut events_guard = 0usize;
        while cur < end && events_guard < 250_000 {
            events_guard += 1;
            let Some((delta, next_cur)) = read_vlq(bytes, cur, end) else {
                break;
            };
            tick = tick.saturating_add(u64::from(delta));
            cur = next_cur;
            if cur >= end {
                break;
            }
            let status_byte = bytes[cur];
            let status = if status_byte & 0x80 != 0 {
                cur += 1;
                if status_byte < 0xF0 {
                    running_status = status_byte;
                }
                status_byte
            } else if running_status != 0 {
                running_status
            } else {
                break;
            };

            match status {
                0xFF => {
                    if cur >= end {
                        break;
                    }
                    let meta_type = bytes[cur];
                    cur += 1;
                    let Some((len, dstart)) = read_vlq(bytes, cur, end) else {
                        break;
                    };
                    let len = len as usize;
                    let Some(dend) = dstart.checked_add(len).filter(|&e| e <= end) else {
                        break;
                    };
                    let data = &bytes[dstart..dend];
                    if meta_type == 0x51 && data.len() == 3 && bpm.is_none() {
                        let mpqn =
                            (u32::from(data[0]) << 16) | (u32::from(data[1]) << 8) | u32::from(data[2]);
                        if mpqn > 0 {
                            let val = 60_000_000.0 / f64::from(mpqn);
                            if (10.0..=999.0).contains(&val) {
                                bpm = Some((val * 100.0).round() / 100.0);
                            }
                        }
                    } else if meta_type == 0x59 && data.len() == 2 && meta_key.is_none() {
                        let sf = data[0] as i8;
                        let mi = data[1];
                        if (-7..=7).contains(&sf) && mi <= 1 {
                            // Circle of fifths: C major is sf=0
                            let major_pc = ((i32::from(sf) * 7).rem_euclid(12)) as usize;
                            let root = if mi == 1 { (major_pc + 9) % 12 } else { major_pc };
                            const SHARPS: [&str; 12] =
                                ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
                            const FLATS: [&str; 12] =
                                ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];
                            let name = if sf < 0 { FLATS[root] } else { SHARPS[root] };
                            let mode = if mi == 1 { "minor" } else { "major" };
                            // Ignore default C major meta if notes suggest another key later
                            if sf != 0 || mi != 0 {
                                meta_key = Some(format!("{name} {mode}"));
                            }
                        }
                    } else if meta_type == 0x2F {
                        break;
                    }
                    cur = dend;
                }
                0xF0 | 0xF7 => {
                    let Some((len, dstart)) = read_vlq(bytes, cur, end) else {
                        break;
                    };
                    let Some(dend) = dstart.checked_add(len as usize).filter(|&e| e <= end) else {
                        break;
                    };
                    cur = dend;
                }
                0x80..=0xEF => {
                    let kind = status & 0xF0;
                    let ch = usize::from(status & 0x0F);
                    let data_len = if matches!(kind, 0xC0 | 0xD0) { 1 } else { 2 };
                    if cur + data_len > end {
                        break;
                    }
                    let d1 = bytes[cur];
                    let d2 = if data_len == 2 { bytes[cur + 1] } else { 0 };
                    cur += data_len;
                    if ch != 9 {
                        let k = usize::from(d1 & 0x7F);
                        if kind == 0x90 && d2 > 0 {
                            active[ch][k] = Some(tick);
                        } else if kind == 0x80 || (kind == 0x90 && d2 == 0) {
                            if let Some(start) = active[ch][k].take() {
                                let dur = tick.saturating_sub(start).clamp(24, 1920) as f64;
                                pitch_weights[k % 12] += dur;
                            }
                        }
                    }
                }
                _ => break,
            }
        }

        // Flush still-held notes
        for ch_arr in &active {
            for (k, start) in ch_arr.iter().enumerate() {
                if start.is_some() {
                    pitch_weights[k % 12] += 96.0;
                }
            }
        }
        pos = end;
        tracks_seen += 1;
    }

    let key = meta_key.or_else(|| {
        const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
        let (root, minor) = super::flp_parser::key_of_pitches(&pitch_weights)?;
        Some(format!("{} {}", NAMES[root], if minor { "minor" } else { "major" }))
    });
    (bpm, key)
}

fn read_vlq(bytes: &[u8], mut pos: usize, end: usize) -> Option<(u32, usize)> {
    let mut val: u32 = 0;
    for _ in 0..4 {
        if pos >= end {
            return None;
        }
        let b = bytes[pos];
        pos += 1;
        val = (val << 7) | u32::from(b & 0x7F);
        if b & 0x80 == 0 {
            return Some((val, pos));
        }
    }
    None
}
