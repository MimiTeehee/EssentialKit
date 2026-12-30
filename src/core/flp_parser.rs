//! Read-only binary parser for FL Studio (`.flp`) project files.
//!
//! Extracts channel rack entries (Samplers, Audio Clips, Generators, etc.),
//! referenced sample paths, pattern note counts, and playlist clip placements
//! across FL Studio 12 through FL Studio 2026+.
//!
//! Every offset, length, and varint is bounds-checked so damaged, truncated,
//! or adversarial files return a per-file error and never panic. See
//! `docs/flp-format.md` for what is assumed about the binary format.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

pub const CHANNEL_TYPE_SAMPLER: u8 = 0;
pub const CHANNEL_TYPE_GENERATOR: u8 = 2;
pub const CHANNEL_TYPE_LAYER: u8 = 3;
pub const CHANNEL_TYPE_AUDIO_CLIP: u8 = 4;
pub const CHANNEL_TYPE_AUTOMATION: u8 = 5;

/// Upper bound on an `.flp` file read into memory (256 MiB). Real projects are
/// typically tens of kilobytes to a few megabytes.
const MAX_FLP_BYTES: u64 = 256 * 1024 * 1024;

/// Known playlist item struct sizes across FL Studio versions (newest first).
const PLAYLIST_STRIDES: &[usize] = &[88, 80, 76, 72, 68, 64, 60, 56, 32];

#[derive(Debug, Clone)]
pub struct FlpChannel {
    pub iid: u16,
    pub channel_type: Option<u8>,
    pub enabled: bool,
    pub name: String,
    pub plugin_name: String,
    pub sample_path: String,
    pub note_count: usize,
    pub playlist_count: usize,
}

impl FlpChannel {
    fn new(iid: u16) -> Self {
        Self {
            iid,
            channel_type: None,
            enabled: true,
            name: String::new(),
            plugin_name: String::new(),
            sample_path: String::new(),
            note_count: 0,
            playlist_count: 0,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self.channel_type {
            Some(CHANNEL_TYPE_SAMPLER) => "Sampler",
            Some(CHANNEL_TYPE_GENERATOR) => "Generator",
            Some(CHANNEL_TYPE_LAYER) => "Layer",
            Some(CHANNEL_TYPE_AUDIO_CLIP) => "AudioClip",
            Some(CHANNEL_TYPE_AUTOMATION) => "Automation",
            _ => "Unknown",
        }
    }

    /// True if triggered by pattern notes or placed on the playlist.
    pub fn is_used(&self) -> bool {
        self.note_count > 0 || self.playlist_count > 0
    }

    pub fn total_hits(&self) -> usize {
        self.note_count.saturating_add(self.playlist_count)
    }
}

#[derive(Debug, Clone)]
pub struct FlpProject {
    pub path: PathBuf,
    pub fl_version: String,
    pub ppq: u16,
    pub declared_channel_count: u16,
    pub channels: Vec<FlpChannel>,
    pub parse_error: Option<String>,
}

impl FlpProject {
    pub fn name(&self) -> String {
        self.path.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown").to_owned()
    }
}

#[derive(Debug, Clone, Copy)]
enum EventVal<'a> {
    Int(u32),
    Bytes(&'a [u8]),
}

fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    let end = off.checked_add(2)?;
    let bytes: [u8; 2] = data.get(off..end)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    let bytes: [u8; 4] = data.get(off..end)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

/// Decode an FLP text payload (UTF-16LE in FL 11.5+, ASCII/UTF-8 in older versions).
fn decode_flp_string(raw: &[u8]) -> String {
    if raw.is_empty() {
        return String::new();
    }

    if raw.len() >= 2 && raw.len().is_multiple_of(2) {
        let odd_zeros = raw.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
        if odd_zeros > raw.len() / 4 {
            let units: Vec<u16> =
                raw.as_chunks::<2>().0.iter().map(|&c| u16::from_le_bytes(c)).collect();
            return String::from_utf16_lossy(&units).trim_end_matches('\0').to_owned();
        }
    }

    match std::str::from_utf8(raw) {
        Ok(s) => s.trim_end_matches('\0').to_owned(),
        Err(_) => {
            raw.iter().map(|&b| b as char).collect::<String>().trim_end_matches('\0').to_owned()
        }
    }
}

/// Parse raw FLdt events without copying large binary payloads.
/// Returns `(reached_exact_end, events)`.
fn parse_event_stream<'a>(
    data: &'a [u8],
    start: usize,
    end: usize,
    event_172_size: usize,
) -> (bool, Vec<(u8, EventVal<'a>)>) {
    let mut pos = start;
    let mut events = Vec::new();

    while pos < end {
        let Some(&ev) = data.get(pos) else {
            return (false, events);
        };
        pos += 1;

        let val = if ev == 172 {
            let Some(next) = pos.checked_add(event_172_size) else {
                return (false, events);
            };
            if next > end {
                return (false, events);
            }
            let v = match event_172_size {
                1 => match data.get(pos) {
                    Some(&b) => EventVal::Int(u32::from(b)),
                    None => return (false, events),
                },
                4 => match read_u32_le(data, pos) {
                    Some(n) => EventVal::Int(n),
                    None => return (false, events),
                },
                _ => match data.get(pos..next) {
                    Some(slice) => EventVal::Bytes(slice),
                    None => return (false, events),
                },
            };
            pos = next;
            v
        } else if ev < 64 {
            let Some(&b) = data.get(pos) else {
                return (false, events);
            };
            pos += 1;
            EventVal::Int(u32::from(b))
        } else if ev < 128 {
            let Some(next) = pos.checked_add(2) else {
                return (false, events);
            };
            if next > end {
                return (false, events);
            }
            let Some(n) = read_u16_le(data, pos) else {
                return (false, events);
            };
            pos = next;
            EventVal::Int(u32::from(n))
        } else if ev < 192 {
            let Some(next) = pos.checked_add(4) else {
                return (false, events);
            };
            if next > end {
                return (false, events);
            }
            let Some(n) = read_u32_le(data, pos) else {
                return (false, events);
            };
            pos = next;
            EventVal::Int(n)
        } else {
            let mut length: usize = 0;
            let mut shift: u32 = 0;
            loop {
                if pos >= end || shift > 28 {
                    return (false, events);
                }
                let Some(&b) = data.get(pos) else {
                    return (false, events);
                };
                pos += 1;
                let part = usize::from(b & 0x7F);
                let Some(shifted) = part.checked_shl(shift) else {
                    return (false, events);
                };
                length |= shifted;
                if (b & 0x80) == 0 {
                    break;
                }
                shift += 7;
            }
            let Some(next) = pos.checked_add(length) else {
                return (false, events);
            };
            if next > end {
                return (false, events);
            }
            let Some(slice) = data.get(pos..next) else {
                return (false, events);
            };
            pos = next;
            EventVal::Bytes(slice)
        };

        events.push((ev, val));
    }

    (pos == end, events)
}

/// Count pattern notes per channel IID from event 224.
fn extract_pattern_note_counts(payload: &[u8], out: &mut HashMap<u16, usize>) {
    let total = payload.len();
    if total == 0 {
        return;
    }

    let stride = if total.is_multiple_of(24) {
        24
    } else if total.is_multiple_of(20) {
        20
    } else {
        return;
    };

    let mut off: usize = 0;
    while off.checked_add(stride).is_some_and(|end| end <= total) {
        if let Some(ch_id) = read_u16_le(payload, off + 6) {
            let entry = out.entry(ch_id).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        off += stride;
    }
}

/// Count playlist clip placements per channel IID from event 233.
fn extract_playlist_channel_counts(payload: &[u8], out: &mut HashMap<u16, usize>) {
    let total = payload.len();
    if total < 8 {
        return;
    }

    let Some(pbase) = read_u16_le(payload, 4) else {
        return;
    };
    if pbase == 0 {
        return;
    }

    let mut detected_stride = None;
    for &cand in PLAYLIST_STRIDES {
        if !total.is_multiple_of(cand) {
            continue;
        }
        let item_count = total / cand;
        if item_count == 1 {
            detected_stride = Some(cand);
            break;
        }
        let checks = item_count.min(8);
        let all_match = (0..checks).all(|i| {
            i.checked_mul(cand)
                .and_then(|base| base.checked_add(4))
                .and_then(|off| read_u16_le(payload, off))
                == Some(pbase)
        });
        if all_match {
            detected_stride = Some(cand);
            break;
        }
    }

    let Some(stride) = detected_stride else {
        return;
    };

    let mut off: usize = 0;
    while off.checked_add(stride).is_some_and(|end| end <= total) {
        if let Some(item_id) = read_u16_le(payload, off + 6)
            && item_id < pbase
        {
            let entry = out.entry(item_id).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        off += stride;
    }
}

/// Parse an FL Studio `.flp` file from disk (read-only).
pub fn parse_flp(path: &Path) -> FlpProject {
    let mut project = FlpProject {
        path: path.to_path_buf(),
        fl_version: String::new(),
        ppq: 96,
        declared_channel_count: 0,
        channels: Vec::new(),
        parse_error: None,
    };

    match fs::metadata(path) {
        Ok(meta) if meta.len() > MAX_FLP_BYTES => {
            project.parse_error = Some("File is too large to be an FL Studio project".to_owned());
            return project;
        }
        Ok(_) => {}
        Err(err) => {
            project.parse_error = Some(format!("Could not read file: {err}"));
            return project;
        }
    }

    let data = match fs::read(path) {
        Ok(d) => d,
        Err(err) => {
            project.parse_error = Some(format!("Could not read file: {err}"));
            return project;
        }
    };

    parse_flp_bytes(&data, &mut project);
    project
}

/// Parse an FL Studio `.flp` byte buffer into `project`. Never panics.
pub fn parse_flp_bytes(data: &[u8], project: &mut FlpProject) {
    if data.len() < 22 || data.get(..4) != Some(b"FLhd".as_slice()) {
        project.parse_error = Some("Not a valid FLP file (missing FLhd header)".to_owned());
        return;
    }

    let hdr_len = read_u32_le(data, 4).unwrap_or(0) as usize;
    let Some(pos) = 8usize.checked_add(hdr_len) else {
        project.parse_error = Some("Invalid FLP header length".to_owned());
        return;
    };
    let Some(dt_start) = pos.checked_add(8) else {
        project.parse_error = Some("Invalid FLP data chunk offset".to_owned());
        return;
    };
    if hdr_len < 6 || dt_start > data.len() {
        project.parse_error = Some("Truncated FLP header".to_owned());
        return;
    }

    project.declared_channel_count = read_u16_le(data, 10).unwrap_or(0);
    project.ppq = read_u16_le(data, 12).unwrap_or(96);

    if data.get(pos..pos + 4) != Some(b"FLdt".as_slice()) {
        project.parse_error = Some("Missing FLdt data chunk".to_owned());
        return;
    }

    let dt_len = read_u32_le(data, pos + 4).unwrap_or(0) as usize;
    let dt_end = data.len().min(dt_start.saturating_add(dt_len));

    // FL Studio 2024/2025/2026 writes event 172 as a 1-byte field, whereas
    // classic FL Studio versions used 4 bytes. Try 1-byte first, then 4-byte.
    let (mut ok, mut events) = parse_event_stream(data, dt_start, dt_end, 1);
    if !ok {
        let (ok4, events4) = parse_event_stream(data, dt_start, dt_end, 4);
        if ok4 || events4.len() > events.len() {
            ok = ok4;
            events = events4;
        }
    }

    if !ok && events.is_empty() {
        project.parse_error = Some("Failed to parse FLP event stream".to_owned());
        return;
    }

    let mut channels: BTreeMap<u16, FlpChannel> = BTreeMap::new();
    let mut current_iid: Option<u16> = None;
    let mut note_counts: HashMap<u16, usize> = HashMap::new();
    let mut playlist_counts: HashMap<u16, usize> = HashMap::new();

    for (ev, val) in events {
        match (ev, val) {
            (199, EventVal::Bytes(raw)) if project.fl_version.is_empty() => {
                project.fl_version = decode_flp_string(raw);
            }
            (64, EventVal::Int(n)) => {
                let iid = n as u16;
                channels.entry(iid).or_insert_with(|| FlpChannel::new(iid));
                current_iid = Some(iid);
            }
            (21, EventVal::Int(n)) => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                {
                    ch.channel_type = Some(n as u8);
                }
            }
            (0, EventVal::Int(n)) => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                {
                    ch.enabled = n != 0;
                }
            }
            (201, EventVal::Bytes(raw)) => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                    && ch.plugin_name.is_empty()
                {
                    ch.plugin_name = decode_flp_string(raw);
                }
            }
            (203, EventVal::Bytes(raw)) => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                    && ch.name.is_empty()
                {
                    ch.name = decode_flp_string(raw);
                }
            }
            (192, EventVal::Bytes(raw)) => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                    && ch.name.is_empty()
                {
                    let decoded = decode_flp_string(raw);
                    if !decoded.is_empty() && decoded.chars().all(|c| !c.is_control()) {
                        ch.name = decoded;
                    }
                }
            }
            (196, EventVal::Bytes(raw)) => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                {
                    let sample = decode_flp_string(raw);
                    if !sample.is_empty() {
                        ch.sample_path = sample;
                    }
                }
            }
            (224, EventVal::Bytes(raw)) => {
                extract_pattern_note_counts(raw, &mut note_counts);
            }
            (233, EventVal::Bytes(raw)) => {
                extract_playlist_channel_counts(raw, &mut playlist_counts);
            }
            _ => {}
        }
    }

    for (iid, ch) in &mut channels {
        ch.note_count = note_counts.get(iid).copied().unwrap_or(0);
        ch.playlist_count = playlist_counts.get(iid).copied().unwrap_or(0);
    }

    project.channels = channels.into_values().collect();
}

fn is_backup_flp(path: &Path) -> bool {
    let lower = path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    lower.contains("(autosaved") || lower.contains("(overwritten")
}

/// Discover `.flp` files in a directory without modifying anything.
pub fn find_flp_files(directory: &Path, recursive: bool, include_backups: bool) -> Vec<PathBuf> {
    if !directory.is_dir() {
        return Vec::new();
    }

    let mut flps = Vec::new();
    let max_depth = if recursive { usize::MAX } else { 1 };

    let walker =
        WalkDir::new(directory).max_depth(max_depth).sort_by_file_name().into_iter().filter_entry(
            |entry| {
                if include_backups || !entry.file_type().is_dir() || entry.depth() == 0 {
                    return true;
                }
                !entry.file_name().to_str().is_some_and(|name| name.eq_ignore_ascii_case("backup"))
            },
        );

    for entry in walker.flatten() {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let is_flp = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("flp"));
        if is_flp && (include_backups || !is_backup_flp(path)) {
            flps.push(path.to_path_buf());
        }
    }

    flps
}

/// Helper for tests across modules to build synthetic `.flp` byte buffers.
#[cfg(test)]
pub(crate) fn build_synthetic_flp(
    version: &str,
    event_172_mode: usize,
    channels: &[(u16, u8, &str, &str)],
    note_channel_ids: &[u16],
    playlist_channel_ids: &[u16],
    playlist_stride: usize,
) -> Vec<u8> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fl26_event_172_one_byte_and_classic_four_byte() {
        let raw26 = build_synthetic_flp(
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
        let dir = tempfile::tempdir().unwrap();
        let p26 = dir.path().join("beat.flp");
        fs::write(&p26, &raw26).unwrap();

        let proj = parse_flp(&p26);
        assert!(proj.parse_error.is_none());
        assert_eq!(proj.fl_version, "26.1.7.5653");
        assert_eq!(proj.channels.len(), 3);
        assert_eq!(proj.channels[0].note_count, 3);
        assert!(proj.channels[0].is_used());
        assert!(!proj.channels[1].is_used());
        assert_eq!(proj.channels[2].playlist_count, 1);

        let raw20 = build_synthetic_flp(
            "20.8.4.2576",
            4,
            &[(0, CHANNEL_TYPE_SAMPLER, "Snare", r"C:\Drums\Snares\Tight Snare.wav")],
            &[0, 0],
            &[],
            32,
        );
        let p20 = dir.path().join("old.flp");
        fs::write(&p20, &raw20).unwrap();
        let proj20 = parse_flp(&p20);
        assert!(proj20.parse_error.is_none());
        assert_eq!(proj20.fl_version, "20.8.4.2576");
        assert_eq!(proj20.channels[0].note_count, 2);
    }

    #[test]
    fn truncated_and_hostile_bytes_never_panic() {
        let valid = build_synthetic_flp(
            "26.1.7.5653",
            1,
            &[(0, CHANNEL_TYPE_SAMPLER, "Kick", r"C:\Drums\Kick.wav")],
            &[0],
            &[0],
            88,
        );
        // Every possible truncation prefix must not panic.
        for len in 0..=valid.len() {
            let mut proj = FlpProject {
                path: PathBuf::from("trunc.flp"),
                fl_version: String::new(),
                ppq: 96,
                declared_channel_count: 0,
                channels: Vec::new(),
                parse_error: None,
            };
            parse_flp_bytes(&valid[..len], &mut proj);
        }

        // Crafted overflow headers and huge varints must not panic.
        let mut crafted =
            b"FLhd\xff\xff\xff\xff000000FLdt\xff\xff\xff\xff\xc0\xff\xff\xff\xff\xff".to_vec();
        let mut proj = FlpProject {
            path: PathBuf::from("bad.flp"),
            fl_version: String::new(),
            ppq: 96,
            declared_channel_count: 0,
            channels: Vec::new(),
            parse_error: None,
        };
        parse_flp_bytes(&crafted, &mut proj);
        assert!(proj.parse_error.is_some());

        // Deterministic PRNG fuzzing (500 malformed inputs).
        let mut state: u64 = 0x5EED_CAFE_BABE_1234;
        let mut next_u8 = || -> u8 {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 56) as u8
        };
        for i in 0..500usize {
            crafted.clear();
            if i % 2 == 0 {
                crafted.extend_from_slice(b"FLhd\x06\x00\x00\x00\x00\x00\x01\x00\x60\x00FLdt");
                let body_len = (i % 128) as u32;
                crafted.extend_from_slice(&body_len.to_le_bytes());
                for _ in 0..body_len {
                    crafted.push(next_u8());
                }
            } else {
                for _ in 0..(i % 96) {
                    crafted.push(next_u8());
                }
            }
            let mut p = FlpProject {
                path: PathBuf::from("fuzz.flp"),
                fl_version: String::new(),
                ppq: 96,
                declared_channel_count: 0,
                channels: Vec::new(),
                parse_error: None,
            };
            parse_flp_bytes(&crafted, &mut p);
        }
    }

    #[test]
    fn skips_backup_folders_and_autosaves_by_default() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("Backup")).unwrap();
        fs::write(dir.path().join("beat.flp"), b"").unwrap();
        fs::write(dir.path().join("beat (autosaved at 12h00).flp"), b"").unwrap();
        fs::write(dir.path().join("Backup").join("old.flp"), b"").unwrap();

        let without = find_flp_files(dir.path(), true, false);
        assert_eq!(without.len(), 1);
        let with = find_flp_files(dir.path(), true, true);
        assert_eq!(with.len(), 3);
    }
}
