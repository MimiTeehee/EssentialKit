//! Read-only binary parser for FL Studio (`.flp`) project files.
//!
//! Extracts channel rack entries (Samplers, Audio Clips, Generators, etc.),
//! referenced sample paths, tempo, time signature, project timestamp, full
//! pattern MIDI notes (`ev=224`), and playlist arrangements (`ev=233`) across
//! FL Studio 12 through FL Studio 2026+.
//!
//! Every offset, length, and varint is bounds-checked so damaged, truncated,
//! or adversarial files return a per-file error and never panic. See
//! `docs/flp-format.md` for what is assumed about the binary format.

use std::collections::{BTreeMap, HashMap, HashSet};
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

/// How much detail to extract from an `.flp` file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParseMode {
    /// Fast summary pass for bulk Scanner (skips note & arrangement vectors).
    #[default]
    Summary,
    /// Full pass extracting patterns, MIDI notes, playlist arrangements, track names & timestamps.
    Full,
}

/// A single MIDI / step-sequencer note decoded from FL Studio `ev=224`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlpNote {
    /// Start position in ticks relative to pattern start (`project.ppq`).
    pub pos: u32,
    /// Duration in ticks (`0` = step-sequencer one-shot).
    pub duration: u32,
    /// Target channel rack IID.
    pub channel_iid: u16,
    /// MIDI note key (`0..=131`, FL C5 = `60`).
    pub key: u16,
    /// Fine pitch (`0..=240`, center `120`, ~10 cents/unit).
    pub fine_pitch: u8,
    /// Pan (`0..=128`, center `64`).
    pub pan: u8,
    /// Velocity (`0..=128`, default `100`).
    pub velocity: u8,
    /// Raw note flags. `0x0008` is a slide note, according to PyFLP.
    pub flags: u16,
}

/// A pattern decoded from `ev=65` / `ev=193` / `ev=150` / `ev=224`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlpPattern {
    pub id: u16,
    pub name: String,
    pub color: Option<[u8; 3]>,
    pub notes: Vec<FlpNote>,
}

impl FlpPattern {
    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() { format!("Pattern {}", self.id) } else { self.name.clone() }
    }

    /// Length of the pattern in ticks (rounded up to at least 1 bar of `bar_ticks`).
    pub fn length_ticks(&self, bar_ticks: u32) -> u32 {
        let bar = bar_ticks.max(1);
        let max_end = self
            .notes
            .iter()
            .map(|n| n.pos.saturating_add(n.duration.max(bar / 16).max(1)))
            .max()
            .unwrap_or(0);
        if max_end == 0 { bar } else { max_end.div_ceil(bar).saturating_mul(bar).max(bar) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistClipKind {
    /// Pattern clip (`1`-indexed pattern ID).
    Pattern(u16),
    /// Audio clip or automation channel IID.
    Channel(u16),
}

/// A single playlist placement decoded from `ev=233`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaylistClip {
    /// Start position in ticks.
    pub pos: u32,
    /// Length in ticks.
    pub length: u32,
    /// 0-indexed playlist track row (top to bottom).
    pub track_index: u32,
    pub kind: PlaylistClipKind,
    /// True when muted in FL Studio (`flags & 0x2000 != 0`).
    pub muted: bool,
    /// Audio start offset in beats (when set on an audio clip).
    pub start_offset_beats: Option<f32>,
}

/// A playlist arrangement (`ev=99` / `ev=241` / `ev=233`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlpArrangement {
    pub id: u16,
    pub name: String,
    pub clips: Vec<PlaylistClip>,
}

#[derive(Debug, Clone)]
pub struct FlpChannel {
    pub iid: u16,
    pub channel_type: Option<u8>,
    pub enabled: bool,
    pub name: String,
    /// For a VST its own name, or "Fruity Wrapper" if the project does not tell it.
    pub plugin_name: String,
    /// Extracted VST or native plugin preset name, when available in `ev=213`.
    pub preset_name: Option<String>,
    /// Extracted library name (e.g. Kontakt library from SNPID or Spectrasonics library).
    pub library_name: Option<String>,
    pub sample_path: String,
    pub color: Option<[u8; 3]>,
    pub note_count: usize,
    pub playlist_count: usize,
    /// Playlist clip placements that are NOT muted (`flags & 0x2000 == 0`).
    pub active_playlist_count: usize,
}

impl FlpChannel {
    fn new(iid: u16) -> Self {
        Self {
            iid,
            channel_type: None,
            enabled: true,
            name: String::new(),
            plugin_name: String::new(),
            preset_name: None,
            library_name: None,
            sample_path: String::new(),
            color: None,
            note_count: 0,
            playlist_count: 0,
            active_playlist_count: 0,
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

    pub fn display_name(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.clone();
        }
        if !self.plugin_name.trim().is_empty() {
            return self.plugin_name.clone();
        }
        if !self.sample_path.trim().is_empty()
            && let Some(stem) = Path::new(&self.sample_path).file_stem().and_then(|s| s.to_str())
        {
            return stem.to_owned();
        }
        format!("Channel {}", self.iid + 1)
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
    pub tempo_bpm: Option<f64>,
    pub beats_per_bar: u8,
    pub steps_per_beat: u8,
    pub data_path: String,
    pub created_year: Option<u16>,
    pub created_unix_secs: Option<i64>,
    pub declared_channel_count: u16,
    pub channels: Vec<FlpChannel>,
    pub patterns: Vec<FlpPattern>,
    pub arrangements: Vec<FlpArrangement>,
    pub track_names: BTreeMap<u32, String>,
    pub fx_plugins: Vec<String>,
    pub parse_error: Option<String>,
}

impl FlpProject {
    pub(crate) fn blank(path: PathBuf) -> Self {
        Self {
            path,
            fl_version: String::new(),
            ppq: 96,
            tempo_bpm: None,
            beats_per_bar: 4,
            steps_per_beat: 4,
            data_path: String::new(),
            created_year: None,
            created_unix_secs: None,
            declared_channel_count: 0,
            channels: Vec::new(),
            patterns: Vec::new(),
            arrangements: Vec::new(),
            track_names: BTreeMap::new(),
            fx_plugins: Vec::new(),
            parse_error: None,
        }
    }

    pub fn name(&self) -> String {
        self.path.file_stem().and_then(|s| s.to_str()).unwrap_or("unknown").to_owned()
    }

    pub fn bpm(&self) -> f64 {
        self.tempo_bpm.unwrap_or(130.0)
    }

    pub fn bar_ticks(&self) -> u32 {
        u32::from(self.ppq.max(24)).saturating_mul(u32::from(self.beats_per_bar.max(1)))
    }

    pub fn ticks_per_second(&self) -> f64 {
        (self.bpm() / 60.0) * f64::from(self.ppq.max(24))
    }

    pub fn channel(&self, iid: u16) -> Option<&FlpChannel> {
        self.channels.iter().find(|ch| ch.iid == iid)
    }

    pub fn pattern(&self, id: u16) -> Option<&FlpPattern> {
        self.patterns.iter().find(|p| p.id == id)
    }

    pub fn primary_arrangement(&self) -> Option<&FlpArrangement> {
        self.arrangements.iter().find(|a| !a.clips.is_empty()).or_else(|| self.arrangements.first())
    }

    /// Rough musical key estimation (e.g. `"F# min"`, `"C maj"`) over melodic notes.
    /// Returns `None` if too few distinct pitches exist.
    pub fn infer_musical_key(&self) -> Option<String> {
        self.infer_key_without(&HashSet::new())
    }

    /// The same without the notes of these channels: drums have no key.
    pub fn infer_key_without(&self, drums: &HashSet<u16>) -> Option<String> {
        const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
        let mut all = [0.0; 12];
        for (iid, weights) in self.pitch_weights() {
            if drums.contains(&iid) {
                continue;
            }
            for (sum, weight) in all.iter_mut().zip(weights) {
                *sum += weight;
            }
        }
        let (root, minor) = key_of_pitches(&all)?;
        Some(format!("{} {}", NAMES[root], if minor { "min" } else { "maj" }))
    }

    /// How long each of the 12 pitches sounds, for each channel that carries a melody:
    /// generators, and samplers played on more than one key.
    pub fn pitch_weights(&self) -> HashMap<u16, [f64; 12]> {
        struct Part {
            first_key: u16,
            melodic: bool,
            weights: [f64; 12],
        }
        let types: HashMap<u16, Option<u8>> =
            self.channels.iter().map(|ch| (ch.iid, ch.channel_type)).collect();
        let mut parts: HashMap<u16, Part> = HashMap::new();
        for note in self.patterns.iter().flat_map(|pat| &pat.notes) {
            let Some(channel_type) = types.get(&note.channel_iid) else {
                continue;
            };
            let part = parts.entry(note.channel_iid).or_insert_with(|| Part {
                first_key: note.key,
                melodic: *channel_type == Some(CHANNEL_TYPE_GENERATOR),
                weights: [0.0; 12],
            });
            part.melodic |= note.key != part.first_key;
            part.weights[usize::from(note.key % 12)] += f64::from(note.duration.clamp(24, 1920));
        }
        parts.retain(|_, part| part.melodic);
        parts.into_iter().map(|(iid, part)| (iid, part.weights)).collect()
    }

    /// Finds the first bar where drums and melodic channels overlap in the playlist
    /// ("Smart-Start at the Drop"), falling back to the earliest active bar.
    pub fn find_drop_tick(&self) -> u32 {
        let bar = self.bar_ticks();
        let Some(arr) = self.primary_arrangement() else {
            return 0;
        };
        let mut first_active_bar: Option<u32> = None;
        let mut bar_flags: BTreeMap<u32, (bool, bool)> = BTreeMap::new();
        for clip in &arr.clips {
            if clip.muted {
                continue;
            }
            let start_bar = clip.pos / bar;
            let end_bar = clip.pos.saturating_add(clip.length.max(1)).div_ceil(bar);
            let span_end = end_bar.min(start_bar.saturating_add(64));
            let (has_drums, has_melody) = match clip.kind {
                PlaylistClipKind::Pattern(pat_id) => {
                    let mut d = false;
                    let mut m = false;
                    if let Some(pat) = self.pattern(pat_id) {
                        for n in &pat.notes {
                            match self.channel(n.channel_iid).and_then(|c| c.channel_type) {
                                Some(CHANNEL_TYPE_GENERATOR) => m = true,
                                Some(CHANNEL_TYPE_SAMPLER) => d = true,
                                _ => d = true,
                            }
                        }
                    }
                    (d, m)
                }
                PlaylistClipKind::Channel(iid) => {
                    let is_audio = self
                        .channel(iid)
                        .is_some_and(|c| c.channel_type == Some(CHANNEL_TYPE_AUDIO_CLIP));
                    (false, is_audio)
                }
            };
            if has_drums || has_melody {
                first_active_bar =
                    Some(first_active_bar.map_or(start_bar, |prev| prev.min(start_bar)));
                for b in start_bar..span_end {
                    let entry = bar_flags.entry(b).or_insert((false, false));
                    entry.0 |= has_drums;
                    entry.1 |= has_melody;
                }
            }
        }
        if let Some((&drop_bar, _)) = bar_flags.iter().find(|&(_, &(d, m))| d && m) {
            return drop_bar.saturating_mul(bar);
        }
        first_active_bar.unwrap_or(0).saturating_mul(bar)
    }
}

/// The key that fits these pitch weights best, as its root (`0` = C) and whether it is minor:
/// Krumhansl-Schmuckler pitch-class correlation. `None` if too few distinct pitches exist.
pub fn key_of_pitches(hist: &[f64; 12]) -> Option<(usize, bool)> {
    const MAJOR: [f64; 12] =
        [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f64; 12] =
        [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

    if hist.iter().filter(|&&w| w > 0.0).count() < 3 {
        return None;
    }
    let mean_h = hist.iter().sum::<f64>() / 12.0;
    let corr = |profile: &[f64; 12], shift: usize| -> f64 {
        let mean_p: f64 = profile.iter().sum::<f64>() / 12.0;
        let (mut num, mut den_h, mut den_p) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let dh = hist[(i + shift) % 12] - mean_h;
            let dp = profile[i] - mean_p;
            num += dh * dp;
            den_h += dh * dh;
            den_p += dp * dp;
        }
        if den_h <= 1e-9 || den_p <= 1e-9 { 0.0 } else { num / (den_h * den_p).sqrt() }
    };
    let mut best = (f64::NEG_INFINITY, 0usize, false);
    for root in 0..12 {
        let r_maj = corr(&MAJOR, root);
        if r_maj > best.0 {
            best = (r_maj, root, false);
        }
        let r_min = corr(&MINOR, root);
        if r_min > best.0 {
            best = (r_min, root, true);
        }
    }
    (best.0 >= 0.25).then_some((best.1, best.2))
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

fn read_f32_le(data: &[u8], off: usize) -> Option<f32> {
    let end = off.checked_add(4)?;
    let bytes: [u8; 4] = data.get(off..end)?.try_into().ok()?;
    Some(f32::from_le_bytes(bytes))
}

fn read_f64_le(data: &[u8], off: usize) -> Option<f64> {
    let end = off.checked_add(8)?;
    let bytes: [u8; 8] = data.get(off..end)?.try_into().ok()?;
    Some(f64::from_le_bytes(bytes))
}

/// Decodes Windows `COLORREF` (`0x00BBGGRR`) into RGB.
const fn decode_colorref(raw: u32) -> [u8; 3] {
    [(raw & 0xFF) as u8, ((raw >> 8) & 0xFF) as u8, ((raw >> 16) & 0xFF) as u8]
}

/// Converts a Delphi `TDateTime` (days since 1899-12-30) into `(year, unix_secs)` if plausible.
fn decode_delphi_timestamp(raw: &[u8]) -> Option<(u16, i64)> {
    let days = read_f64_le(raw, 0)?;
    if !days.is_finite() || !(36_526.0..=50_000.0).contains(&days) {
        return None;
    }
    let unix_days = (days - 25_569.0).floor() as i64;
    let unix_secs = ((days - 25_569.0) * 86_400.0).round() as i64;
    // Howard Hinnant's civil-from-days algorithm (pure integer, zero deps).
    let z = unix_days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    if (2000..=2035).contains(&year) { Some((year as u16, unix_secs)) } else { None }
}

fn fl_major_version(version: &str) -> u32 {
    version.split('.').next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0)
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

/// True if FL Studio only names the wrapper that every VST runs in, not the VST itself.
fn is_wrapper(plugin_name: &str) -> bool {
    plugin_name.trim().eq_ignore_ascii_case("fruity wrapper")
}

/// The name of the VST inside a "Fruity Wrapper", from the wrapper's saved state (`ev=213`):
/// a `u32` version, then records of `u32 id, u64 length, bytes`.
#[cfg(test)]
fn wrapped_plugin_name(state: &[u8]) -> Option<String> {
    const PLUGIN_NAME: u32 = 54;
    let mut rest = state.get(4..)?;
    while let Some((head, tail)) = rest.split_first_chunk::<12>() {
        let length = u64::from_le_bytes(head[4..].try_into().ok()?);
        let (value, after) = tail.split_at_checked(usize::try_from(length).ok()?)?;
        if read_u32_le(head, 0) == Some(PLUGIN_NAME) {
            let name = decode_flp_string(value.get(..512).unwrap_or(value)).trim().to_owned();
            return (!name.is_empty() && !name.chars().any(char::is_control)).then_some(name);
        }
        rest = after;
    }
    None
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

/// Extract pattern notes (and per-channel note counts) from event `224`.
/// Guards the `LCM(24, 20) = 120` ambiguity using FL major version and field sanity checks.
fn extract_pattern_notes(
    payload: &[u8],
    fl_major: u32,
    counts: &mut HashMap<u16, usize>,
    mut out_notes: Option<&mut Vec<FlpNote>>,
) {
    let total = payload.len();
    if total == 0 {
        return;
    }

    let valid_24 = total.is_multiple_of(24) && {
        let mut ok = true;
        let mut off = 0;
        let mut checked = 0;
        while off + 24 <= total && checked < 16 {
            let key = read_u16_le(payload, off + 12).unwrap_or(999);
            let pan = payload[off + 20];
            let vel = payload[off + 21];
            if key > 131 || pan > 128 || vel > 128 {
                ok = false;
                break;
            }
            off += 24;
            checked += 1;
        }
        ok
    };

    let stride =
        if total.is_multiple_of(24) && (fl_major >= 11 || valid_24 || !total.is_multiple_of(20)) {
            24
        } else if total.is_multiple_of(20) {
            20
        } else {
            return;
        };

    let mut off: usize = 0;
    while off.checked_add(stride).is_some_and(|end| end <= total) {
        let Some(ch_id) = read_u16_le(payload, off + 6) else {
            break;
        };
        let entry = counts.entry(ch_id).or_insert(0);
        *entry = entry.saturating_add(1);

        if let Some(notes) = out_notes.as_deref_mut() {
            let pos = read_u32_le(payload, off).unwrap_or(0);
            let flags = read_u16_le(payload, off + 4).unwrap_or(0);
            let duration = read_u32_le(payload, off + 8).unwrap_or(0);
            // The shorter records have a one-byte key, with the fine pitch in the byte after it.
            let key_mask = if stride == 24 { 0xFFFF } else { 0xFF };
            let key = (read_u16_le(payload, off + 12).unwrap_or(60) & key_mask).min(131);
            let (fine_pitch, pan, velocity) = if stride == 24 {
                (payload[off + 16], payload[off + 20].min(128), payload[off + 21].min(128))
            } else {
                (120, 64, 100)
            };
            notes.push(FlpNote {
                pos,
                duration,
                channel_iid: ch_id,
                key,
                fine_pitch,
                pan,
                velocity,
                flags,
            });
        }
        off += stride;
    }
}

/// Extract playlist clips (and per-channel clip counts, distinguishing muted clips) from event `233`.
fn extract_playlist_clips(
    payload: &[u8],
    fl_major: u32,
    counts: &mut HashMap<u16, usize>,
    active_counts: &mut HashMap<u16, usize>,
    mut out_clips: Option<&mut Vec<PlaylistClip>>,
) {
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

    let default_max_tracks: u32 = if fl_major >= 20 || fl_major == 0 {
        500
    } else if fl_major >= 12 {
        199
    } else {
        99
    };

    let mut max_seen_rvidx: u32 = 0;
    if stride >= 16 {
        let mut scan: usize = 0;
        while scan.checked_add(stride).is_some_and(|end| end <= total) {
            if let Some(rv) = read_u32_le(payload, scan + 12)
                && rv <= 1000
            {
                max_seen_rvidx = max_seen_rvidx.max(rv);
            }
            scan += stride;
        }
    }
    let track_ceiling = default_max_tracks.max(max_seen_rvidx);

    let mut off: usize = 0;
    while off.checked_add(stride).is_some_and(|end| end <= total) {
        let Some(item_id) = read_u16_le(payload, off + 6) else {
            break;
        };
        let muted = stride >= 20
            && read_u16_le(payload, off + 18).is_some_and(|flags| (flags & 0x2000) != 0);

        let kind = if item_id < pbase {
            let entry = counts.entry(item_id).or_insert(0);
            *entry = entry.saturating_add(1);
            if !muted {
                let active = active_counts.entry(item_id).or_insert(0);
                *active = active.saturating_add(1);
            }
            Some(PlaylistClipKind::Channel(item_id))
        } else {
            let pat_id = item_id - pbase;
            (pat_id > 0).then_some(PlaylistClipKind::Pattern(pat_id))
        };

        if let (Some(clips), Some(kind)) = (out_clips.as_deref_mut(), kind) {
            let pos = read_u32_le(payload, off).unwrap_or(0);
            let length = read_u32_le(payload, off + 8).unwrap_or(0);
            let track_index = if stride >= 16 {
                let rv = read_u32_le(payload, off + 12).unwrap_or(track_ceiling);
                track_ceiling.saturating_sub(rv.min(track_ceiling))
            } else {
                0
            };
            let start_offset_beats = if matches!(kind, PlaylistClipKind::Channel(_)) && stride >= 28
            {
                read_f32_le(payload, off + 24).filter(|v| v.is_finite() && *v >= 0.0)
            } else {
                None
            };
            clips.push(PlaylistClip { pos, length, track_index, kind, muted, start_offset_beats });
        }
        off += stride;
    }
}

/// Parse an FL Studio `.flp` file from disk in fast `Summary` mode (read-only).
pub fn parse_flp(path: &Path) -> FlpProject {
    parse_flp_with_mode(path, ParseMode::Summary)
}

/// Parse an FL Studio `.flp` file from disk with full pattern notes & playlist arrangements.
pub fn parse_flp_full(path: &Path) -> FlpProject {
    parse_flp_with_mode(path, ParseMode::Full)
}

/// Parse an FL Studio `.flp` file from disk with the chosen [`ParseMode`] (read-only).
pub fn parse_flp_with_mode(path: &Path, mode: ParseMode) -> FlpProject {
    let mut project = FlpProject::blank(path.to_path_buf());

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

    parse_flp_bytes_with_mode(&data, &mut project, mode);
    project
}

/// Parse an FL Studio `.flp` byte buffer into `project` in `Summary` mode. Never panics.
pub fn parse_flp_bytes(data: &[u8], project: &mut FlpProject) {
    parse_flp_bytes_with_mode(data, project, ParseMode::Summary);
}

/// Parse an FL Studio `.flp` byte buffer into `project` with the chosen [`ParseMode`]. Never panics.
pub fn parse_flp_bytes_with_mode(data: &[u8], project: &mut FlpProject, mode: ParseMode) {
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
    project.ppq = read_u16_le(data, 12).unwrap_or(96).max(24);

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
    let mut patterns: BTreeMap<u16, FlpPattern> = BTreeMap::new();
    let mut arrangements: BTreeMap<u16, FlpArrangement> = BTreeMap::new();
    let mut current_iid: Option<u16> = None;
    let mut current_pattern: u16 = 1;
    let mut current_arrangement: u16 = 0;
    let mut current_track_index: Option<u32> = None;
    let mut note_counts: HashMap<u16, usize> = HashMap::new();
    let mut playlist_counts: HashMap<u16, usize> = HashMap::new();
    let mut active_playlist_counts: HashMap<u16, usize> = HashMap::new();
    let mut fl_major: u32 = 0;

    for (ev, val) in events {
        match (ev, val) {
            (199, EventVal::Bytes(raw)) if project.fl_version.is_empty() => {
                project.fl_version = decode_flp_string(raw);
                fl_major = fl_major_version(&project.fl_version);
            }
            (156, EventVal::Int(n)) => {
                let bpm = f64::from(n) / 1000.0;
                if (10.0..=999.0).contains(&bpm) {
                    project.tempo_bpm = Some(bpm);
                }
            }
            (66, EventVal::Int(n)) if project.tempo_bpm.is_none() => {
                if (10..=999).contains(&n) {
                    project.tempo_bpm = Some(f64::from(n));
                }
            }
            (17, EventVal::Int(n)) => {
                if (1..=16).contains(&n) {
                    project.beats_per_bar = n as u8;
                }
            }
            (18, EventVal::Int(n)) => {
                if (1..=16).contains(&n) {
                    project.steps_per_beat = n as u8;
                }
            }
            (202, EventVal::Bytes(raw)) if project.data_path.is_empty() => {
                project.data_path = decode_flp_string(raw);
            }
            (237, EventVal::Bytes(raw)) if project.created_year.is_none() => {
                if let Some((year, unix)) = decode_delphi_timestamp(raw) {
                    project.created_year = Some(year);
                    project.created_unix_secs = Some(unix);
                }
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
            (128, EventVal::Int(n)) => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                    && ch.color.is_none()
                {
                    ch.color = Some(decode_colorref(n));
                }
            }
            (201, EventVal::Bytes(raw)) => {
                let decoded = decode_flp_string(raw);
                if !decoded.is_empty() {
                    if let Some(iid) = current_iid
                        && let Some(ch) = channels.get_mut(&iid)
                        && ch.plugin_name.is_empty()
                    {
                        ch.plugin_name = decoded;
                    } else if !project.fx_plugins.iter().any(|p| p.eq_ignore_ascii_case(&decoded)) {
                        project.fx_plugins.push(decoded);
                    }
                }
            }
            (213, EventVal::Bytes(raw)) if mode == ParseMode::Full => {
                if let Some(iid) = current_iid
                    && let Some(ch) = channels.get_mut(&iid)
                {
                    if is_wrapper(&ch.plugin_name) {
                        let info = super::vst_inspect::inspect_wrapper_state(raw);
                        if let Some(name) = info.plugin_name {
                            ch.plugin_name = name;
                        }
                        if ch.preset_name.is_none() {
                            ch.preset_name = info.preset_name;
                        }
                        if ch.library_name.is_none() {
                            ch.library_name = info.library_name;
                        }
                    } else if ch.preset_name.is_none() && !ch.plugin_name.is_empty() {
                        ch.preset_name =
                            super::vst_inspect::inspect_native_state(&ch.plugin_name, raw);
                    }
                }
            }
            // The mixer starts here: its effects must not end up on the last channel.
            (236, _) => current_iid = None,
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
            (65, EventVal::Int(n)) => {
                current_pattern = (n as u16).max(1);
                if mode == ParseMode::Full {
                    patterns.entry(current_pattern).or_insert_with(|| FlpPattern {
                        id: current_pattern,
                        ..FlpPattern::default()
                    });
                }
            }
            (193, EventVal::Bytes(raw)) if mode == ParseMode::Full => {
                let name = decode_flp_string(raw);
                if !name.is_empty() {
                    let pat = patterns.entry(current_pattern).or_insert_with(|| FlpPattern {
                        id: current_pattern,
                        ..FlpPattern::default()
                    });
                    if pat.name.is_empty() {
                        pat.name = name;
                    }
                }
            }
            (150, EventVal::Int(n)) if mode == ParseMode::Full => {
                let pat = patterns
                    .entry(current_pattern)
                    .or_insert_with(|| FlpPattern { id: current_pattern, ..FlpPattern::default() });
                pat.color = Some(decode_colorref(n));
            }
            (99, EventVal::Int(n)) if mode == ParseMode::Full => {
                current_arrangement = n as u16;
                arrangements.entry(current_arrangement).or_insert_with(|| FlpArrangement {
                    id: current_arrangement,
                    name: format!("Arrangement {}", current_arrangement + 1),
                    clips: Vec::new(),
                });
            }
            (241, EventVal::Bytes(raw)) if mode == ParseMode::Full => {
                let name = decode_flp_string(raw);
                if !name.is_empty() {
                    let arr =
                        arrangements.entry(current_arrangement).or_insert_with(|| FlpArrangement {
                            id: current_arrangement,
                            name: String::new(),
                            clips: Vec::new(),
                        });
                    arr.name = name;
                }
            }
            (238, EventVal::Bytes(raw)) if mode == ParseMode::Full => {
                if let Some(track_no) = read_u32_le(raw, 0)
                    && track_no > 0
                    && track_no <= 1000
                {
                    current_track_index = Some(track_no - 1);
                }
            }
            (239, EventVal::Bytes(raw)) if mode == ParseMode::Full => {
                if let Some(idx) = current_track_index {
                    let name = decode_flp_string(raw);
                    if !name.is_empty() {
                        project.track_names.insert(idx, name);
                    }
                }
            }
            (224, EventVal::Bytes(raw)) => {
                let pat_notes = if mode == ParseMode::Full {
                    let pat = patterns.entry(current_pattern).or_insert_with(|| FlpPattern {
                        id: current_pattern,
                        ..FlpPattern::default()
                    });
                    Some(&mut pat.notes)
                } else {
                    None
                };
                extract_pattern_notes(raw, fl_major, &mut note_counts, pat_notes);
            }
            (233, EventVal::Bytes(raw)) => {
                let arr_clips = if mode == ParseMode::Full {
                    let arr =
                        arrangements.entry(current_arrangement).or_insert_with(|| FlpArrangement {
                            id: current_arrangement,
                            name: format!("Arrangement {}", current_arrangement + 1),
                            clips: Vec::new(),
                        });
                    Some(&mut arr.clips)
                } else {
                    None
                };
                extract_playlist_clips(
                    raw,
                    fl_major,
                    &mut playlist_counts,
                    &mut active_playlist_counts,
                    arr_clips,
                );
            }
            _ => {}
        }
    }

    for (iid, ch) in &mut channels {
        ch.note_count = note_counts.get(iid).copied().unwrap_or(0);
        ch.playlist_count = playlist_counts.get(iid).copied().unwrap_or(0);
        ch.active_playlist_count = active_playlist_counts.get(iid).copied().unwrap_or(0);
    }

    project.channels = channels.into_values().collect();
    if mode == ParseMode::Full {
        project.patterns = patterns.into_values().collect();
        project.arrangements = arrangements.into_values().collect();
    }
}

pub fn is_backup_flp(path: &Path) -> bool {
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
    let notes: Vec<FlpNote> = note_channel_ids
        .iter()
        .enumerate()
        .map(|(i, &ch)| FlpNote {
            pos: (i as u32) * 96,
            duration: 96,
            channel_iid: ch,
            key: 60,
            fine_pitch: 120,
            pan: 64,
            velocity: 100,
            flags: 0,
        })
        .collect();
    let clips: Vec<(u32, u16, u32, u16)> = playlist_channel_ids
        .iter()
        .enumerate()
        .map(|(i, &ch)| ((i as u32) * 384, ch, 384, 0))
        .collect();
    build_rich_synthetic_flp(
        version,
        event_172_mode,
        140.0,
        channels,
        &[(1, "Main Pattern", &notes)],
        &clips,
        playlist_stride,
        "",
    )
}

/// Rich synthetic `.flp` builder for unit & integration tests (tempo, patterns, full notes,
/// playlist pattern & audio clips, mute flags, and FL 21+ `DataPath`).
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub(crate) fn build_rich_synthetic_flp(
    version: &str,
    event_172_mode: usize,
    bpm: f64,
    channels: &[(u16, u8, &str, &str)],
    patterns: &[(u16, &str, &[FlpNote])],
    playlist_items: &[(u32, u16, u32, u16)], // (pos, raw_item_id, length, flags)
    playlist_stride: usize,
    data_path: &str,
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
    // Fine tempo ev=156 (bpm * 1000)
    body.push(156);
    body.extend_from_slice(&((bpm * 1000.0).round() as u32).to_le_bytes());
    if !data_path.is_empty() {
        body.extend(ev_text_utf16(202, data_path));
    }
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

    for &(pat_id, pat_name, notes) in patterns {
        body.push(65);
        body.extend_from_slice(&pat_id.to_le_bytes());
        if !pat_name.is_empty() {
            body.extend(ev_text_utf16(193, pat_name));
        }
        if !notes.is_empty() {
            let mut notes_blob = Vec::with_capacity(notes.len() * 24);
            for n in notes {
                let mut rec = [0u8; 24];
                rec[0..4].copy_from_slice(&n.pos.to_le_bytes());
                rec[4..6].copy_from_slice(&n.flags.to_le_bytes());
                rec[6..8].copy_from_slice(&n.channel_iid.to_le_bytes());
                rec[8..12].copy_from_slice(&n.duration.to_le_bytes());
                rec[12..14].copy_from_slice(&n.key.to_le_bytes());
                rec[16] = n.fine_pitch;
                rec[20] = n.pan;
                rec[21] = n.velocity;
                notes_blob.extend_from_slice(&rec);
            }
            body.extend(ev_bytes(224, &notes_blob));
        }
    }

    if !playlist_items.is_empty() {
        let mut pl_blob = Vec::new();
        let pbase: u16 = 0x5000;
        for &(pos, raw_item, length, flags) in playlist_items {
            let mut rec = vec![0u8; playlist_stride];
            rec[0..4].copy_from_slice(&pos.to_le_bytes());
            rec[4..6].copy_from_slice(&pbase.to_le_bytes());
            rec[6..8].copy_from_slice(&raw_item.to_le_bytes());
            if playlist_stride >= 12 {
                rec[8..12].copy_from_slice(&length.to_le_bytes());
            }
            if playlist_stride >= 16 {
                rec[12..16].copy_from_slice(&500u32.to_le_bytes());
            }
            if playlist_stride >= 20 {
                rec[18..20].copy_from_slice(&flags.to_le_bytes());
            }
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
        assert_eq!(proj.tempo_bpm, Some(140.0));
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
    fn full_mode_decodes_tempo_patterns_notes_playlist_and_key() {
        let melody = [
            FlpNote {
                pos: 0,
                duration: 96,
                channel_iid: 0,
                key: 57,
                fine_pitch: 120,
                pan: 64,
                velocity: 100,
                flags: 0,
            },
            FlpNote {
                pos: 96,
                duration: 96,
                channel_iid: 0,
                key: 60,
                fine_pitch: 120,
                pan: 64,
                velocity: 95,
                flags: 0,
            },
            FlpNote {
                pos: 192,
                duration: 96,
                channel_iid: 0,
                key: 64,
                fine_pitch: 120,
                pan: 64,
                velocity: 105,
                flags: 0,
            },
            FlpNote {
                pos: 288,
                duration: 96,
                channel_iid: 0,
                key: 69,
                fine_pitch: 120,
                pan: 64,
                velocity: 100,
                flags: 0,
            },
        ];
        let drums = [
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
        ];
        let pbase: u16 = 0x5000;
        let raw = build_rich_synthetic_flp(
            "24.2.1.4400",
            1,
            148.5,
            &[
                (0, CHANNEL_TYPE_GENERATOR, "FL Keys", ""),
                (1, CHANNEL_TYPE_SAMPLER, "Kick", r"C:\Drums\Kick.wav"),
                (2, CHANNEL_TYPE_AUDIO_CLIP, "Vocal Take", r"Audio\Recorded\Vox_1.wav"),
            ],
            &[(1, "Intro Chords", &melody), (2, "Drums", &drums)],
            &[
                (0, pbase + 1, 384, 0),
                (384, pbase + 1, 384, 0),
                (384, pbase + 2, 384, 0),
                (0, 2, 768, 0x2000), // muted audio clip!
            ],
            88,
            r"D:\FL Projects\2025\SongA",
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("full.flp");
        fs::write(&path, &raw).unwrap();

        let proj = parse_flp_full(&path);
        assert!(proj.parse_error.is_none());
        assert_eq!(proj.tempo_bpm, Some(148.5));
        assert_eq!(proj.data_path, r"D:\FL Projects\2025\SongA");
        assert_eq!(proj.patterns.len(), 2);
        assert_eq!(proj.patterns[0].display_name(), "Intro Chords");
        assert_eq!(proj.patterns[0].notes.len(), 4);
        assert_eq!(proj.patterns[1].notes[0].duration, 0);
        // Channel 2 had 1 playlist clip, which was muted (0x2000).
        assert_eq!(proj.channel(2).unwrap().playlist_count, 1);
        assert_eq!(proj.channel(2).unwrap().active_playlist_count, 0);
        // Drop starts at bar 2 (tick 384) where melody + drums overlap!
        assert_eq!(proj.find_drop_tick(), 384);
        assert_eq!(proj.infer_musical_key().as_deref(), Some("A min"));
    }

    /// An event with data shorter than 128 bytes.
    fn data_event(id: u8, data: &[u8]) -> Vec<u8> {
        [&[id, data.len() as u8], data].concat()
    }

    /// What a "Fruity Wrapper" saves: a version, then records of id, length and bytes.
    fn wrapper_state(records: &[(u32, &[u8])]) -> Vec<u8> {
        let mut state = 10u32.to_le_bytes().to_vec();
        for (id, bytes) in records {
            state.extend(id.to_le_bytes());
            state.extend((bytes.len() as u64).to_le_bytes());
            state.extend(*bytes);
        }
        state
    }

    fn file_with(events: &[Vec<u8>]) -> Vec<u8> {
        let body = events.concat();
        let mut file = b"FLhd\x06\x00\x00\x00\x00\x00\x01\x00\x60\x00FLdt".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        file
    }

    fn parse_bytes(file: &[u8], mode: ParseMode) -> FlpProject {
        let mut project = FlpProject::blank(PathBuf::from("test.flp"));
        parse_flp_bytes_with_mode(file, &mut project, mode);
        project
    }

    #[test]
    fn a_vst_has_its_own_name_and_mixer_effects_stay_out_of_the_channels() {
        let vst = wrapper_state(&[(1, &[0; 20]), (54, b"Pianoteq 8"), (56, b"Modartt")]);
        let effect = wrapper_state(&[(54, b"Some Reverb")]);
        let old = [&[4, 0, 0, 0][..], &[0xFF; 60]].concat();
        let wrapper = data_event(201, b"Fruity Wrapper\0");
        let file = file_with(&[
            data_event(199, b"20.8.4.2576\0"),
            vec![64, 0, 0],
            wrapper.clone(),
            data_event(203, b"My intro\0"),
            data_event(213, &vst),
            vec![64, 1, 0],
            wrapper.clone(),
            data_event(213, &old),
            vec![64, 2, 0],
            data_event(236, &[0; 12]),
            wrapper,
            data_event(203, b"Hall\0"),
            data_event(213, &effect),
        ]);
        for mode in [ParseMode::Summary, ParseMode::Full] {
            let p = parse_bytes(&file, mode);
            let names: Vec<_> =
                p.channels.iter().map(|c| (c.name.as_str(), c.plugin_name.as_str())).collect();
            let expected_vst = if mode == ParseMode::Full { "Pianoteq 8" } else { "Fruity Wrapper" };
            assert_eq!(names, [("My intro", expected_vst), ("", "Fruity Wrapper"), ("", "")]);
            assert_eq!(p.fx_plugins, ["Fruity Wrapper"]);
        }
        for len in 0..file.len() {
            parse_bytes(&file[..len], ParseMode::Full);
        }
    }

    #[test]
    fn damaged_wrapper_states_have_no_name() {
        let good = wrapper_state(&[(54, b"Serum")]);
        assert_eq!(wrapped_plugin_name(&good).as_deref(), Some("Serum"));
        for len in 0..good.len() {
            assert_eq!(wrapped_plugin_name(&good[..len]), None);
        }
        let mut huge = good.clone();
        huge[8..16].fill(0xFF);
        assert_eq!(wrapped_plugin_name(&huge), None);
        assert_eq!(wrapped_plugin_name(&wrapper_state(&[(54, b"")])), None);
        assert_eq!(wrapped_plugin_name(&wrapper_state(&[(54, b"\x01\x02\x03")])), None);
    }

    #[test]
    fn old_note_records_have_a_one_byte_key() {
        // As in files of FL Studio 7: key 60 with a fine pitch of 120 after it.
        let mut record = [0u8; 20];
        record[8] = 24;
        record[12] = 60;
        record[13] = 120;
        let file = file_with(&[
            data_event(199, b"7.0.0\0"),
            vec![64, 0, 0],
            vec![65, 1, 0],
            data_event(224, &record),
        ]);
        assert_eq!(parse_bytes(&file, ParseMode::Full).patterns[0].notes[0].key, 60);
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
        for len in 0..=valid.len() {
            for mode in [ParseMode::Summary, ParseMode::Full] {
                let mut proj = FlpProject::blank(PathBuf::from("trunc.flp"));
                parse_flp_bytes_with_mode(&valid[..len], &mut proj, mode);
            }
        }

        let mut crafted =
            b"FLhd\xff\xff\xff\xff000000FLdt\xff\xff\xff\xff\xc0\xff\xff\xff\xff\xff".to_vec();
        let mut proj = FlpProject::blank(PathBuf::from("bad.flp"));
        parse_flp_bytes_with_mode(&crafted, &mut proj, ParseMode::Full);
        assert!(proj.parse_error.is_some());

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
            let mut p = FlpProject::blank(PathBuf::from("fuzz.flp"));
            parse_flp_bytes_with_mode(&crafted, &mut p, ParseMode::Full);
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
