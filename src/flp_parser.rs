//! Zero-copy binary parser for FL Studio (`.flp`) project files.
//!
//! Extracts channel rack entries (Samplers, Audio Clips, Generators, etc.),
//! referenced sample paths, pattern note counts, and playlist clip placements
//! across FL Studio 12 through FL Studio 2026+.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

pub const CHANNEL_TYPE_SAMPLER: u8 = 0;
pub const CHANNEL_TYPE_GENERATOR: u8 = 2;
pub const CHANNEL_TYPE_LAYER: u8 = 3;
pub const CHANNEL_TYPE_AUDIO_CLIP: u8 = 4;
pub const CHANNEL_TYPE_AUTOMATION: u8 = 5;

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

    pub fn type_name(&self) -> String {
        match self.channel_type {
            Some(CHANNEL_TYPE_SAMPLER) => "Sampler".to_string(),
            Some(CHANNEL_TYPE_GENERATOR) => "Generator".to_string(),
            Some(CHANNEL_TYPE_LAYER) => "Layer".to_string(),
            Some(CHANNEL_TYPE_AUDIO_CLIP) => "AudioClip".to_string(),
            Some(CHANNEL_TYPE_AUTOMATION) => "Automation".to_string(),
            Some(other) => format!("Unknown({other})"),
            None => "Unknown".to_string(),
        }
    }

    /// True if triggered by pattern notes or placed on the playlist.
    pub fn is_used(&self) -> bool {
        self.note_count > 0 || self.playlist_count > 0
    }

    pub fn total_hits(&self) -> usize {
        self.note_count + self.playlist_count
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
        self.path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string()
    }
}

#[derive(Debug, Clone, Copy)]
enum EventVal<'a> {
    Int(u32),
    Bytes(&'a [u8]),
}

fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(off..off + 4)?.try_into().ok()?;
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
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            return String::from_utf16_lossy(&units)
                .trim_end_matches('\0')
                .to_string();
        }
    }

    match std::str::from_utf8(raw) {
        Ok(s) => s.trim_end_matches('\0').to_string(),
        Err(_) => raw
            .iter()
            .map(|&b| b as char)
            .collect::<String>()
            .trim_end_matches('\0')
            .to_string(),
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
        let ev = data[pos];
        pos += 1;

        let val = if ev == 172 {
            if pos + event_172_size > end {
                return (false, events);
            }
            let v = match event_172_size {
                1 => EventVal::Int(data[pos] as u32),
                4 => match read_u32_le(data, pos) {
                    Some(n) => EventVal::Int(n),
                    None => return (false, events),
                },
                _ => EventVal::Bytes(&data[pos..pos + event_172_size]),
            };
            pos += event_172_size;
            v
        } else if ev < 64 {
            if pos + 1 > end {
                return (false, events);
            }
            let v = EventVal::Int(data[pos] as u32);
            pos += 1;
            v
        } else if ev < 128 {
            let Some(n) = read_u16_le(data, pos) else {
                return (false, events);
            };
            if pos + 2 > end {
                return (false, events);
            }
            pos += 2;
            EventVal::Int(n as u32)
        } else if ev < 192 {
            let Some(n) = read_u32_le(data, pos) else {
                return (false, events);
            };
            if pos + 4 > end {
                return (false, events);
            }
            pos += 4;
            EventVal::Int(n)
        } else {
            let mut length: usize = 0;
            let mut shift: u32 = 0;
            loop {
                if pos >= end || shift > 35 {
                    return (false, events);
                }
                let b = data[pos];
                pos += 1;
                length |= ((b & 0x7F) as usize) << shift;
                if (b & 0x80) == 0 {
                    break;
                }
                shift += 7;
            }
            if pos.checked_add(length).is_none_or(|next| next > end) {
                return (false, events);
            }
            let slice = &data[pos..pos + length];
            pos += length;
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

    // FL Studio 12+ uses 24-byte note records (channel IID at offset +6).
    // Older versions used 20-byte note records (channel IID at offset +6).
    let stride = if total.is_multiple_of(24) {
        24
    } else if total.is_multiple_of(20) {
        20
    } else {
        return;
    };

    let mut off = 0;
    while off + stride <= total {
        if let Some(ch_id) = read_u16_le(payload, off + 6) {
            *out.entry(ch_id).or_insert(0) += 1;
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
        let all_match = (0..checks).all(|i| read_u16_le(payload, i * cand + 4) == Some(pbase));
        if all_match {
            detected_stride = Some(cand);
            break;
        }
    }

    let Some(stride) = detected_stride else {
        return;
    };

    let mut off = 0;
    while off + stride <= total {
        if let Some(item_id) = read_u16_le(payload, off + 6) {
            // Values below pattern_base reference Audio/Automation channel IIDs;
            // values >= pattern_base reference pattern indices.
            if item_id < pbase {
                *out.entry(item_id).or_insert(0) += 1;
            }
        }
        off += stride;
    }
}

/// Parse an FL Studio `.flp` file from disk.
pub fn parse_flp(path: &Path) -> FlpProject {
    let mut project = FlpProject {
        path: path.to_path_buf(),
        fl_version: String::new(),
        ppq: 96,
        declared_channel_count: 0,
        channels: Vec::new(),
        parse_error: None,
    };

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

/// Parse an FL Studio `.flp` byte buffer into `project`.
pub fn parse_flp_bytes(data: &[u8], project: &mut FlpProject) {
    if data.len() < 22 || &data[..4] != b"FLhd" {
        project.parse_error = Some("Not a valid FLP file (missing FLhd header)".to_string());
        return;
    }

    let hdr_len = read_u32_le(data, 4).unwrap_or(0) as usize;
    if hdr_len < 6 || 8 + hdr_len + 8 > data.len() {
        project.parse_error = Some("Truncated FLP header".to_string());
        return;
    }

    project.declared_channel_count = read_u16_le(data, 10).unwrap_or(0);
    project.ppq = read_u16_le(data, 12).unwrap_or(96);

    let pos = 8 + hdr_len;
    if &data[pos..pos + 4] != b"FLdt" {
        project.parse_error = Some("Missing FLdt data chunk".to_string());
        return;
    }

    let dt_len = read_u32_le(data, pos + 4).unwrap_or(0) as usize;
    let dt_start = pos + 8;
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
        project.parse_error = Some("Failed to parse FLP event stream".to_string());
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
    let lower = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    lower.contains("(autosaved") || lower.contains("(overwritten")
}

/// Discover `.flp` files in a directory.
pub fn find_flp_files(directory: &Path, recursive: bool, include_backups: bool) -> Vec<PathBuf> {
    if !directory.is_dir() {
        return Vec::new();
    }

    let mut flps = Vec::new();
    let max_depth = if recursive { usize::MAX } else { 1 };

    let walker = WalkDir::new(directory)
        .max_depth(max_depth)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            if include_backups || !entry.file_type().is_dir() || entry.depth() == 0 {
                return true;
            }
            !entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.eq_ignore_ascii_case("backup"))
        });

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
