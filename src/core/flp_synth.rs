//! Pure-Rust real-time FL Studio (`.flp`) preview engine.
//!
//! Plays back parsed `.flp` projects directly inside `rodio` without opening FL Studio
//! or relying on external MIDI drivers/soundfonts:
//! - Resolved `Sampler` channels play their actual decoded `.wav`/`.mp3`/`.flac`/`.ogg`
//!   audio files pitch-shifted by MIDI note key + fine pitch.
//! - Resolved `AudioClip` playlist items play their actual decoded audio starting at the
//!   clip's beat offset.
//! - Generator/VST channels (and unresolved samplers) play through a clean 4-timbre
//!   polyphonic synth (`Keys`, `Pluck`, `Bass`, `Bell`) sample-locked to the exact same
//!   audio clock as the drums.
//! - Supports `Output::Silent` for deterministic headless testing with no audio hardware.

use std::{
    collections::{HashMap, HashSet},
    f32::consts::TAU,
    io,
    num::NonZero,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use rodio::{
    CpalError, CpalErrorKind, DeviceSinkBuilder, MixerDeviceSink, Source,
    mixer::{Mixer, mixer},
};

use super::{
    audio_engine::{Output, Status},
    audio_file, categorizer,
    flp_parser::{
        CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_AUTOMATION, CHANNEL_TYPE_GENERATOR,
        CHANNEL_TYPE_SAMPLER, FlpChannel, FlpProject, PlaylistClipKind, parse_flp_full,
    },
    flp_resolver::{AUDIO_EXTENSIONS, Resolved, SampleResolver},
};
use crate::database::models::CategoryKind;

/// Internal sample-locked stereo mix rate (Hz).
pub const MIX_RATE: u32 = 44_100;
const CHANNELS: u16 = 2;
/// Maximum duration decoded per single sample (90 seconds stereo @ 44.1 kHz).
const MAX_SAMPLE_FRAMES: usize = MIX_RATE as usize * 90;
/// Total decoded PCM sample budget per loaded project (~128 MiB of `f32`).
const MAX_PROJECT_PCM_SAMPLES: usize = 32 * 1024 * 1024;
const MAX_SYNTH_VOICES: usize = 40;
const MAX_SAMPLE_VOICES: usize = 32;
const CONTROL_BLOCK_FRAMES: usize = 128;
const RAMP_SECONDS: f32 = 0.005;
const IDLE_RELEASE: Duration = Duration::from_secs(30);
const NO_SEEK: i64 = -1;
const ACTIVITY_SLOTS: usize = 128;

/// Built-in synth timbre for generator channels and fallback playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SynthTimbre {
    Keys,
    Pluck,
    Bass,
    Bell,
}

impl SynthTimbre {
    pub const ALL: [Self; 4] = [Self::Keys, Self::Pluck, Self::Bass, Self::Bell];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Keys => "Keys",
            Self::Pluck => "Pluck",
            Self::Bass => "Bass",
            Self::Bell => "Bell",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::Keys => Self::Pluck,
            Self::Pluck => Self::Bass,
            Self::Bass => Self::Bell,
            Self::Bell => Self::Keys,
        }
    }

    /// Choose a musically sensible starting timbre from channel/plugin naming.
    pub fn auto_for_channel(ch: &FlpChannel) -> Self {
        let hay = format!("{} {} {}", ch.name, ch.plugin_name, ch.sample_path).to_ascii_lowercase();
        if ["808", "bass", "sub", "reese", "moog", "boobass", "3x osc"]
            .iter()
            .any(|k| hay.contains(k))
        {
            return Self::Bass;
        }
        if ["pluck", "guitar", "harp", "arp", "kalimba", "koto", "pizz", "marimba", "banjo"]
            .iter()
            .any(|k| hay.contains(k))
        {
            return Self::Pluck;
        }
        if [
            "bell", "pad", "choir", "string", "atmos", "chime", "glock", "celesta", "flute",
            "lead", "vox", "vocal",
        ]
        .iter()
        .any(|k| hay.contains(k))
        {
            return Self::Bell;
        }
        Self::Keys
    }
}

/// Song (full playlist arrangement) vs. single-pattern audition mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreviewMode {
    Song,
    Pattern(u16),
}

/// Quick channel-strip stem isolation macros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StemMacro {
    All,
    DrumsOnly,
    MelodyOnly,
    MuteVocals,
}

/// High-level musical role used for stem macro filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelRole {
    Drums,
    Melody,
    VocalOrAudio,
    Other,
}

/// Honest playback source classification for a channel strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChannelSourceKind {
    Sample(PathBuf),
    AudioClip(PathBuf),
    Synth(SynthTimbre),
    MissingSample,
    Automation,
}

impl ChannelSourceKind {
    pub fn badge(&self) -> &'static str {
        match self {
            Self::Sample(_) => "Sample",
            Self::AudioClip(_) => "Audio Clip",
            Self::Synth(t) => t.label(),
            Self::MissingSample => "Missing",
            Self::Automation => "Auto",
        }
    }
}

/// Pre-decoded stereo 44.1 kHz PCM buffer (`[L0, R0, L1, R1, ...]`).
#[derive(Debug, Clone)]
pub struct DecodedSample {
    pub path: PathBuf,
    /// Interleaved stereo samples at [`MIX_RATE`].
    pub pcm: Arc<[f32]>,
}

impl DecodedSample {
    pub fn frames(&self) -> usize {
        self.pcm.len() / 2
    }
}

/// Metadata prepared for one channel in a loaded `.flp`.
#[derive(Debug, Clone)]
pub struct PreparedChannel {
    pub iid: u16,
    pub display_name: String,
    pub plugin_name: String,
    pub color: Option<[u8; 3]>,
    pub channel_type: Option<u8>,
    pub source: ChannelSourceKind,
    pub role: ChannelRole,
    pub default_timbre: SynthTimbre,
    pub decoded: Option<DecodedSample>,
    pub raw_sample_path: String,
    pub note_count: usize,
    pub playlist_count: usize,
}

/// A fully parsed `.flp` with resolved/decoded samples, inferred key, drop point,
/// and optional sibling bounce audio file ready for instant playback.
#[derive(Debug, Clone)]
pub struct PreparedFlp {
    pub project: FlpProject,
    pub channels: Vec<PreparedChannel>,
    pub channel_by_iid: HashMap<u16, usize>,
    pub inferred_key: Option<String>,
    pub drop_tick: u32,
    pub song_length_ticks: u32,
    pub has_active_playlist: bool,
    pub default_mode: PreviewMode,
    pub sibling_bounce: Option<PathBuf>,
    pub resolved_sample_count: usize,
    pub missing_sample_count: usize,
}

impl PreparedFlp {
    pub fn duration_seconds(&self, mode: PreviewMode) -> f64 {
        let ticks = self.length_ticks(mode);
        let tps = self.project.ticks_per_second().max(1.0);
        f64::from(ticks) / tps
    }

    pub fn length_ticks(&self, mode: PreviewMode) -> u32 {
        match mode {
            PreviewMode::Song => self.song_length_ticks.max(self.project.bar_ticks()),
            PreviewMode::Pattern(id) => self.project.pattern(id).map_or_else(
                || self.project.bar_ticks(),
                |p| p.length_ticks(self.project.bar_ticks()),
            ),
        }
    }

    pub fn bar_of_tick(&self, tick: u32) -> u32 {
        (tick / self.project.bar_ticks().max(1)) + 1
    }

    pub fn channel_info(&self, iid: u16) -> Option<&PreparedChannel> {
        self.channel_by_iid.get(&iid).and_then(|&idx| self.channels.get(idx))
    }

    /// Returns all unique resolved sample file paths referenced by this `.flp`.
    pub fn resolved_sample_paths(&self) -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for ch in &self.channels {
            let path = match &ch.source {
                ChannelSourceKind::Sample(p) | ChannelSourceKind::AudioClip(p) => Some(p),
                _ => None,
            };
            if let Some(p) = path
                && seen.insert(p.to_string_lossy().to_lowercase())
            {
                out.push(p.clone());
            }
        }
        out
    }
}

/// Find a rendered audio bounce next to the `.flp` (same filename stem, e.g. `MyBeat.mp3`).
pub fn find_sibling_bounce(flp_path: &Path) -> Option<PathBuf> {
    let parent = flp_path.parent()?;
    let stem = flp_path.file_stem()?.to_str()?;
    let entries = std::fs::read_dir(parent).ok()?;
    let mut candidates: Vec<(usize, PathBuf)> = Vec::new();
    let pref = ["wav", "mp3", "flac", "ogg", "aiff", "aif"];
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(p_stem) = p.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !p_stem.eq_ignore_ascii_case(stem) {
            continue;
        }
        let Some(ext) = p.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if let Some(rank) = pref.iter().position(|allowed| ext.eq_ignore_ascii_case(allowed)) {
            candidates.push((rank, p));
        }
    }
    candidates.sort_by_key(|(rank, _)| *rank);
    candidates.into_iter().next().map(|(_, p)| p)
}

/// Try extra project-local locations (`.flp` parent, FL 21+ `data_path`, `Audio/`, `Recorded/`, `Samples/`)
/// before falling back to [`SampleResolver::resolve`].
pub fn resolve_project_sample(
    project: &FlpProject,
    raw_path: &str,
    resolver: &SampleResolver,
) -> Option<PathBuf> {
    if raw_path.trim().is_empty() {
        return None;
    }
    if let Resolved::Found(path) = resolver.resolve(raw_path) {
        return Some(path);
    }

    let normalized = raw_path.replace('/', "\\");
    let basename = normalized.rsplit('\\').next().filter(|s| !s.is_empty())?;
    let mut probe_dirs: Vec<PathBuf> = Vec::new();
    if !project.data_path.trim().is_empty() {
        let dp = PathBuf::from(project.data_path.trim());
        probe_dirs.push(dp.clone());
        probe_dirs.push(dp.join("Audio"));
        probe_dirs.push(dp.join("Recorded"));
        probe_dirs.push(dp.join("Samples"));
    }
    if let Some(parent) = project.path.parent() {
        probe_dirs.push(parent.to_path_buf());
        probe_dirs.push(parent.join("Audio"));
        probe_dirs.push(parent.join("Recorded"));
        probe_dirs.push(parent.join("Samples"));
    }
    for dir in probe_dirs {
        let cand = dir.join(basename);
        if cand.is_file() {
            return Some(cand);
        }
    }

    if let Resolved::Ambiguous(mut paths) = resolver.resolve(raw_path) {
        return paths.drain(..).next();
    }
    None
}

/// Decode any supported audio file into interleaved stereo `f32` PCM at [`MIX_RATE`].
pub fn decode_stereo_44k(path: &Path, max_frames: usize) -> Option<Arc<[f32]>> {
    let mut raw_stereo: Vec<f32> = Vec::new();
    let mut src_rate: Option<u32> = None;

    let res = audio_file::decode(path, |spec, samples| {
        if src_rate.is_none() {
            src_rate = Some(spec.rate);
        }
        let ch = usize::from(spec.channels).max(1);
        let frames_cap = if spec.rate == MIX_RATE {
            max_frames
        } else {
            ((max_frames as u64) * u64::from(spec.rate) / u64::from(MIX_RATE) + 64) as usize
        };
        if ch == 1 {
            for &s in samples {
                if raw_stereo.len() / 2 >= frames_cap {
                    return ControlFlow::Break(());
                }
                let clean = if s.is_finite() { s.clamp(-4.0, 4.0) } else { 0.0 };
                raw_stereo.push(clean);
                raw_stereo.push(clean);
            }
        } else {
            for frame in samples.chunks_exact(ch) {
                if raw_stereo.len() / 2 >= frames_cap {
                    return ControlFlow::Break(());
                }
                let l = if frame[0].is_finite() { frame[0].clamp(-4.0, 4.0) } else { 0.0 };
                let r = if frame[1].is_finite() { frame[1].clamp(-4.0, 4.0) } else { 0.0 };
                raw_stereo.push(l);
                raw_stereo.push(r);
            }
        }
        ControlFlow::Continue(())
    });

    if res.is_err() && raw_stereo.is_empty() {
        return None;
    }
    let rate = src_rate?;
    if raw_stereo.is_empty() {
        return None;
    }
    if rate == MIX_RATE {
        return Some(raw_stereo.into());
    }

    let src_frames = raw_stereo.len() / 2;
    let ratio = f64::from(rate) / f64::from(MIX_RATE);
    let dst_frames = (((src_frames as f64) / ratio).ceil() as usize).min(max_frames);
    let mut out = Vec::with_capacity(dst_frames * 2);
    for i in 0..dst_frames {
        let src_pos = (i as f64) * ratio;
        let idx = (src_pos as usize).min(src_frames.saturating_sub(1));
        let next = (idx + 1).min(src_frames.saturating_sub(1));
        let frac = (src_pos - idx as f64) as f32;
        let l0 = raw_stereo[idx * 2];
        let r0 = raw_stereo[idx * 2 + 1];
        let l1 = raw_stereo[next * 2];
        let r1 = raw_stereo[next * 2 + 1];
        out.push(l0 + (l1 - l0) * frac);
        out.push(r0 + (r1 - r0) * frac);
    }
    Some(out.into())
}

fn classify_channel_role(ch: &FlpChannel) -> ChannelRole {
    match ch.channel_type {
        Some(CHANNEL_TYPE_AUTOMATION) => return ChannelRole::Other,
        Some(CHANNEL_TYPE_AUDIO_CLIP) => return ChannelRole::VocalOrAudio,
        Some(CHANNEL_TYPE_GENERATOR) => return ChannelRole::Melody,
        _ => {}
    }
    let lower = format!("{} {}", ch.name, ch.sample_path).to_ascii_lowercase();
    if lower.contains("recorded")
        || lower.contains("vocal")
        || lower.contains("vox")
        || lower.contains("acapella")
        || lower.contains("recording")
    {
        return ChannelRole::VocalOrAudio;
    }
    let norm = ch.sample_path.replace('\\', "/");
    let (folder, fname) = norm.rsplit_once('/').unwrap_or(("", &norm));
    let name_for_cat = if !fname.is_empty() { fname } else { &ch.name };
    if let Some(kind) = categorizer::suggest_kind(name_for_cat, folder) {
        return match kind {
            CategoryKind::Kicks
            | CategoryKind::Snares
            | CategoryKind::Claps
            | CategoryKind::HiHats
            | CategoryKind::Percussion
            | CategoryKind::Bass808 => ChannelRole::Drums,
            CategoryKind::Vocals => ChannelRole::VocalOrAudio,
            CategoryKind::Loops | CategoryKind::Fx | CategoryKind::Other => ChannelRole::Other,
        };
    }
    if ch.channel_type == Some(CHANNEL_TYPE_SAMPLER) {
        ChannelRole::Drums
    } else {
        ChannelRole::Melody
    }
}

/// Parse an `.flp` file in full mode, resolve and decode its samples, and build a
/// [`PreparedFlp`] ready for real-time synthesis + sample playback.
pub fn prepare_flp(path: &Path, resolver: &SampleResolver) -> Result<PreparedFlp, String> {
    let project = parse_flp_full(path);
    if let Some(err) = &project.parse_error {
        return Err(err.clone());
    }

    let mut pcm_cache: HashMap<String, Arc<[f32]>> = HashMap::new();
    let mut pcm_budget = MAX_PROJECT_PCM_SAMPLES;
    let mut channels = Vec::with_capacity(project.channels.len());
    let mut channel_by_iid = HashMap::with_capacity(project.channels.len());
    let mut resolved_sample_count = 0usize;
    let mut missing_sample_count = 0usize;

    for ch in &project.channels {
        let default_timbre = SynthTimbre::auto_for_channel(ch);
        let role = classify_channel_role(ch);

        let (source, decoded) = match ch.channel_type {
            Some(CHANNEL_TYPE_AUTOMATION) => (ChannelSourceKind::Automation, None),
            Some(CHANNEL_TYPE_GENERATOR) => (ChannelSourceKind::Synth(default_timbre), None),
            Some(CHANNEL_TYPE_AUDIO_CLIP) => {
                if let Some(found) = resolve_project_sample(&project, &ch.sample_path, resolver) {
                    let dec = load_cached_pcm(&found, &mut pcm_cache, &mut pcm_budget);
                    if dec.is_some() {
                        resolved_sample_count += 1;
                    }
                    (ChannelSourceKind::AudioClip(found), dec)
                } else if !ch.sample_path.is_empty() {
                    missing_sample_count += 1;
                    (ChannelSourceKind::MissingSample, None)
                } else {
                    (ChannelSourceKind::Synth(default_timbre), None)
                }
            }
            _ => {
                // Sampler / Layer / Unknown with optional sample_path
                if !ch.sample_path.is_empty() {
                    if let Some(found) = resolve_project_sample(&project, &ch.sample_path, resolver)
                    {
                        let dec = load_cached_pcm(&found, &mut pcm_cache, &mut pcm_budget);
                        if dec.is_some() {
                            resolved_sample_count += 1;
                        }
                        (ChannelSourceKind::Sample(found), dec)
                    } else {
                        missing_sample_count += 1;
                        (ChannelSourceKind::MissingSample, None)
                    }
                } else {
                    (ChannelSourceKind::Synth(default_timbre), None)
                }
            }
        };

        let idx = channels.len();
        channel_by_iid.insert(ch.iid, idx);
        channels.push(PreparedChannel {
            iid: ch.iid,
            display_name: ch.display_name(),
            plugin_name: ch.plugin_name.clone(),
            color: ch.color,
            channel_type: ch.channel_type,
            source,
            role,
            default_timbre,
            decoded,
            raw_sample_path: ch.sample_path.clone(),
            note_count: ch.note_count,
            playlist_count: ch.playlist_count,
        });
    }

    let inferred_key = project.infer_musical_key();
    let drop_tick = project.find_drop_tick();
    let bar = project.bar_ticks().max(1);

    let active_clips: Vec<_> = project
        .primary_arrangement()
        .map(|arr| arr.clips.iter().filter(|c| !c.muted).collect())
        .unwrap_or_default();
    let has_active_playlist = !active_clips.is_empty();

    let song_length_ticks = if has_active_playlist {
        let max_end =
            active_clips.iter().map(|c| c.pos.saturating_add(c.length)).max().unwrap_or(bar);
        max_end.div_ceil(bar).saturating_mul(bar).max(bar)
    } else {
        project.patterns.iter().find(|p| !p.notes.is_empty()).map_or(bar, |p| p.length_ticks(bar))
    };

    let default_mode = if has_active_playlist {
        PreviewMode::Song
    } else if let Some(pat) = project.patterns.iter().find(|p| !p.notes.is_empty()) {
        PreviewMode::Pattern(pat.id)
    } else {
        PreviewMode::Song
    };

    let sibling_bounce = find_sibling_bounce(path);

    Ok(PreparedFlp {
        project,
        channels,
        channel_by_iid,
        inferred_key,
        drop_tick,
        song_length_ticks,
        has_active_playlist,
        default_mode,
        sibling_bounce,
        resolved_sample_count,
        missing_sample_count,
    })
}

fn load_cached_pcm(
    path: &Path,
    cache: &mut HashMap<String, Arc<[f32]>>,
    budget: &mut usize,
) -> Option<DecodedSample> {
    let key = path.to_string_lossy().to_lowercase();
    if let Some(pcm) = cache.get(&key) {
        return Some(DecodedSample { path: path.to_path_buf(), pcm: Arc::clone(pcm) });
    }
    if *budget < 4096 {
        return None;
    }
    let max_frames = (*budget / 2).min(MAX_SAMPLE_FRAMES);
    let pcm = decode_stereo_44k(path, max_frames)?;
    *budget = budget.saturating_sub(pcm.len());
    cache.insert(key, Arc::clone(&pcm));
    Some(DecodedSample { path: path.to_path_buf(), pcm })
}

/// Asynchronous loader handle so selecting an `.flp` never blocks the GUI thread.
pub struct FlpLoadJob {
    pub path: PathBuf,
    pub receiver: Receiver<Result<Arc<PreparedFlp>, String>>,
    worker: Option<JoinHandle<()>>,
}

impl FlpLoadJob {
    pub fn start(
        path: PathBuf,
        search_dirs: Vec<PathBuf>,
        auto_discover_fl: bool,
        wake: impl Fn() + Send + 'static,
    ) -> io::Result<Self> {
        let (tx, rx) = channel();
        let path_clone = path.clone();
        let worker =
            std::thread::Builder::new().name("flp-preview-load".to_owned()).spawn(move || {
                // Fast direct/local resolution first without walking huge sample libraries
                // unless needed — still uses SampleResolver for moved samples!
                let resolver = SampleResolver::new(&search_dirs, auto_discover_fl);
                let result = prepare_flp(&path_clone, &resolver).map(Arc::new);
                let _ = tx.send(result);
                wake();
            })?;
        Ok(Self { path, receiver: rx, worker: Some(worker) })
    }

    pub fn poll(&mut self) -> Option<Result<Arc<PreparedFlp>, String>> {
        let res = self.receiver.try_recv().ok()?;
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        Some(res)
    }
}

/// A single playback event scheduled in tick time.
#[derive(Debug, Clone)]
pub enum ScheduledEvent {
    Note {
        start_tick: u32,
        duration_ticks: u32,
        channel_iid: u16,
        key: u16,
        fine_pitch: u8,
        pan: u8,
        velocity: u8,
    },
    AudioClip {
        start_tick: u32,
        length_ticks: u32,
        channel_iid: u16,
        offset_beats: f32,
    },
}

impl ScheduledEvent {
    pub fn start_tick(&self) -> u32 {
        match self {
            Self::Note { start_tick, .. } | Self::AudioClip { start_tick, .. } => *start_tick,
        }
    }
}

/// Flatten patterns / playlist arrangement into a sorted schedule of events for playback.
pub fn build_schedule(prepared: &PreparedFlp, mode: PreviewMode) -> (Vec<ScheduledEvent>, u32) {
    let mut events = Vec::new();
    let bar = prepared.project.bar_ticks().max(1);

    let push_pattern_notes =
        |events: &mut Vec<ScheduledEvent>, pat_id: u16, clip_pos: u32, clip_len: Option<u32>| {
            let Some(pat) = prepared.project.pattern(pat_id) else {
                return;
            };
            for note in &pat.notes {
                if let Some(limit) = clip_len
                    && note.pos >= limit
                {
                    continue;
                }
                let duration_ticks = match (note.duration, clip_len) {
                    (0, _) => 0,
                    (d, Some(limit)) => d.min(limit.saturating_sub(note.pos)).max(1),
                    (d, None) => d,
                };
                events.push(ScheduledEvent::Note {
                    start_tick: clip_pos.saturating_add(note.pos),
                    duration_ticks,
                    channel_iid: note.channel_iid,
                    key: note.key,
                    fine_pitch: note.fine_pitch,
                    pan: note.pan,
                    velocity: note.velocity,
                });
            }
        };

    let total_ticks = match mode {
        PreviewMode::Pattern(pat_id) => {
            push_pattern_notes(&mut events, pat_id, 0, None);
            prepared.length_ticks(mode)
        }
        PreviewMode::Song => {
            if let Some(arr) = prepared.project.primary_arrangement()
                && arr.clips.iter().any(|c| !c.muted)
            {
                for clip in arr.clips.iter().filter(|c| !c.muted) {
                    match clip.kind {
                        PlaylistClipKind::Pattern(pat_id) => {
                            let limit = (clip.length > 0).then_some(clip.length);
                            push_pattern_notes(&mut events, pat_id, clip.pos, limit);
                        }
                        PlaylistClipKind::Channel(iid) => {
                            if prepared.channel_info(iid).is_some_and(|ch| ch.decoded.is_some()) {
                                events.push(ScheduledEvent::AudioClip {
                                    start_tick: clip.pos,
                                    length_ticks: clip.length,
                                    channel_iid: iid,
                                    offset_beats: clip.start_offset_beats.unwrap_or(0.0).max(0.0),
                                });
                            }
                        }
                    }
                }
                prepared.song_length_ticks.max(bar)
            } else if let Some(pat) = prepared.project.patterns.iter().find(|p| !p.notes.is_empty())
            {
                push_pattern_notes(&mut events, pat.id, 0, None);
                pat.length_ticks(bar)
            } else {
                bar
            }
        }
    };

    events.sort_by_key(ScheduledEvent::start_tick);
    (events, total_ticks.max(bar))
}

/// Real-time mixer state edited from the GUI and read periodically by the audio callback.
#[derive(Debug, Default, Clone)]
pub struct MixerControls {
    pub muted: HashSet<u16>,
    pub soloed: HashSet<u16>,
    pub timbres: HashMap<u16, SynthTimbre>,
}

impl MixerControls {
    pub fn is_audible(&self, iid: u16) -> bool {
        if !self.soloed.is_empty() {
            self.soloed.contains(&iid)
        } else {
            !self.muted.contains(&iid)
        }
    }
}

/// Shared lock-free + try-lock transport control block between GUI and `FlpMixSource`.
pub struct Transport {
    playing: AtomicBool,
    cancelled: AtomicBool,
    ended: AtomicBool,
    looping: AtomicBool,
    playhead_tick: AtomicU32,
    seek_tick: AtomicI64,
    gain_bits: Arc<AtomicU32>,
    controls: Arc<Mutex<MixerControls>>,
    /// Per-channel (`iid % 128`) last triggered tick + 1 (`0` = never triggered).
    last_trigger_tick: Box<[AtomicU32; ACTIVITY_SLOTS]>,
}

impl Transport {
    fn new(
        playing: bool,
        looping: bool,
        start_tick: u32,
        gain_bits: Arc<AtomicU32>,
        controls: Arc<Mutex<MixerControls>>,
    ) -> Self {
        let slots: Vec<AtomicU32> = (0..ACTIVITY_SLOTS).map(|_| AtomicU32::new(0)).collect();
        let last_trigger_tick: Box<[AtomicU32; ACTIVITY_SLOTS]> =
            slots.into_boxed_slice().try_into().expect("fixed size");
        Self {
            playing: AtomicBool::new(playing),
            cancelled: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            looping: AtomicBool::new(looping),
            playhead_tick: AtomicU32::new(start_tick),
            seek_tick: AtomicI64::new(NO_SEEK),
            gain_bits,
            controls,
            last_trigger_tick,
        }
    }

    fn record_trigger(&self, iid: u16, tick: u32) {
        let slot = usize::from(iid) % ACTIVITY_SLOTS;
        self.last_trigger_tick[slot].store(tick.saturating_add(1), Ordering::Relaxed);
    }

    pub fn triggered_recently(&self, iid: u16, current_tick: u32, window_ticks: u32) -> bool {
        let slot = usize::from(iid) % ACTIVITY_SLOTS;
        let stored = self.last_trigger_tick[slot].load(Ordering::Relaxed);
        if stored == 0 {
            return false;
        }
        let trigger_tick = stored - 1;
        current_tick >= trigger_tick && current_tick.saturating_sub(trigger_tick) <= window_ticks
    }
}

/// Active polyphonic synth voice.
#[derive(Debug, Clone)]
struct SynthVoice {
    channel_iid: u16,
    timbre: SynthTimbre,
    phase: f32,
    phase2: f32,
    freq: f32,
    age: f32,
    gate_secs: f32,
    release_secs: f32,
    gain_l: f32,
    gain_r: f32,
    lp_state: f32,
    percussion_click: bool,
}

struct SynthTrigger {
    channel_iid: u16,
    timbre: SynthTimbre,
    key: u16,
    fine_pitch: u8,
    pan: u8,
    velocity: u8,
    gate_secs: f32,
    percussion_click: bool,
}

impl SynthVoice {
    fn trigger(req: SynthTrigger) -> Self {
        let SynthTrigger {
            channel_iid,
            timbre,
            key,
            fine_pitch,
            pan,
            velocity,
            gate_secs,
            percussion_click,
        } = req;
        let semitones = f32::from(key) - 69.0 + (f32::from(fine_pitch) - 120.0) / 100.0;
        let mut freq = 440.0 * 2.0_f32.powf(semitones / 12.0);
        if percussion_click {
            freq = 180.0;
        } else if timbre == SynthTimbre::Bass && freq > 320.0 {
            freq *= 0.5;
        }
        freq = freq.clamp(28.0, 9_500.0);

        let vel = (f32::from(velocity.min(128)) / 128.0).powf(1.35) * 0.24;
        let pan_norm = (f32::from(pan.min(128)) / 128.0).clamp(0.0, 1.0);
        let angle = pan_norm * std::f32::consts::FRAC_PI_2;
        let release_secs = if percussion_click {
            0.055
        } else {
            match timbre {
                SynthTimbre::Keys => 0.24,
                SynthTimbre::Pluck => 0.14,
                SynthTimbre::Bass => 0.12,
                SynthTimbre::Bell => 0.55,
            }
        };
        Self {
            channel_iid,
            timbre,
            phase: 0.0,
            phase2: 0.0,
            freq,
            age: 0.0,
            gate_secs: gate_secs.max(0.04),
            release_secs,
            gain_l: vel * angle.cos(),
            gain_r: vel * angle.sin(),
            lp_state: 0.0,
            percussion_click,
        }
    }

    fn is_done(&self) -> bool {
        self.age >= self.gate_secs + self.release_secs
    }

    fn next_stereo(&mut self, inv_rate: f32) -> (f32, f32) {
        let dt = inv_rate;
        let t = self.age;
        self.age += dt;

        let attack = if self.percussion_click { 0.001 } else { 0.004 };
        let atk_env = (t / attack).min(1.0);
        let rel_env = if t > self.gate_secs {
            (1.0 - (t - self.gate_secs) / self.release_secs).clamp(0.0, 1.0)
        } else {
            1.0
        };

        let sample = if self.percussion_click {
            // Short woody percussive tick for missing sampler files so rhythm stays audible.
            let p_freq = self.freq * (1.0 + 2.2 * (-t * 65.0).exp());
            self.phase = (self.phase + p_freq * dt).fract();
            let env = (-t * 38.0).exp();
            (self.phase * TAU).sin() * env * 0.75
        } else {
            let inc = self.freq * dt;
            self.phase = (self.phase + inc).fract();
            match self.timbre {
                SynthTimbre::Keys => {
                    // Warm Rhodes-style electric piano: fundamental + gentle 2nd/3rd + decaying tine
                    let p = self.phase * TAU;
                    let tine = (-t * 14.0).exp() * 0.25 * (p * 4.0).sin();
                    let body = p.sin() * 0.78 + (p * 2.0).sin() * 0.18 + (p * 3.0).sin() * 0.06;
                    let sustain_decay = (-t * 1.4).exp() * 0.65 + 0.35;
                    let raw = (body + tine) * sustain_decay;
                    self.lp_state += 0.38 * (raw - self.lp_state);
                    self.lp_state
                }
                SynthTimbre::Pluck => {
                    // Bright plucked triangle + filtered sawtooth with snappy filter envelope
                    let saw = 2.0 * self.phase - 1.0;
                    let tri = 4.0 * (self.phase - 0.5).abs() - 1.0;
                    let raw = saw * 0.55 + tri * 0.45;
                    let bright = 0.08 + 0.62 * (-t * 11.0).exp();
                    self.lp_state += bright * (raw - self.lp_state);
                    self.lp_state * ((-t * 3.4).exp() * 0.8 + 0.2)
                }
                SynthTimbre::Bass => {
                    // Punchy warm sub + soft saturated 2nd harmonic
                    let p = self.phase * TAU;
                    let sub = p.sin() * 0.85;
                    let tri = (4.0 * (self.phase - 0.5).abs() - 1.0) * 0.35;
                    let raw = (sub + tri) * 1.35;
                    self.lp_state += 0.22 * (raw - self.lp_state);
                    (self.lp_state * 1.25).tanh() * ((-t * 0.8).exp() * 0.35 + 0.65)
                }
                SynthTimbre::Bell => {
                    // Shimmering FM bell / soft pad
                    self.phase2 = (self.phase2 + self.freq * 2.005 * dt).fract();
                    let mod_index = 1.6 * (-t * 5.0).exp() + 0.15;
                    let carrier = (self.phase * TAU + mod_index * (self.phase2 * TAU).sin()).sin();
                    let shimmer = (self.phase * TAU * 0.5).sin() * 0.25;
                    (carrier * 0.72 + shimmer) * ((-t * 1.8).exp() * 0.7 + 0.3)
                }
            }
        };

        let env = atk_env * rel_env * rel_env;
        let out = sample * env;
        (out * self.gain_l, out * self.gain_r)
    }
}

/// Active decoded sample playback voice (pitch-shifted sampler or playlist audio clip).
struct SampleVoice {
    channel_iid: u16,
    pcm: Arc<[f32]>,
    pos: f64,
    step: f64,
    end_frame: usize,
    gain_l: f32,
    gain_r: f32,
    fade_out_frames: usize,
}

impl SampleVoice {
    fn trigger_sampler(
        channel_iid: u16,
        pcm: Arc<[f32]>,
        key: u16,
        fine_pitch: u8,
        pan: u8,
        velocity: u8,
        max_frames: Option<usize>,
    ) -> Self {
        let total = pcm.len() / 2;
        let semitones = f64::from(key) - 60.0 + (f64::from(fine_pitch) - 120.0) / 100.0;
        let step = 2.0_f64.powf(semitones / 12.0).clamp(0.125, 8.0);
        let vel = (f32::from(velocity.min(128)) / 128.0).powf(1.25) * 0.58;
        let pan_norm = (f32::from(pan.min(128)) / 128.0).clamp(0.0, 1.0);
        let angle = pan_norm * std::f32::consts::FRAC_PI_2;
        let end_frame = max_frames.map_or(total, |m| m.min(total));
        Self {
            channel_iid,
            pcm,
            pos: 0.0,
            step,
            end_frame,
            gain_l: vel * angle.cos() * 1.414,
            gain_r: vel * angle.sin() * 1.414,
            fade_out_frames: 220,
        }
    }

    fn trigger_audio_clip(
        channel_iid: u16,
        pcm: Arc<[f32]>,
        start_frame: usize,
        length_frames: usize,
    ) -> Self {
        let total = pcm.len() / 2;
        let start = start_frame.min(total);
        let end =
            if length_frames == 0 { total } else { start.saturating_add(length_frames).min(total) };
        Self {
            channel_iid,
            pcm,
            pos: start as f64,
            step: 1.0,
            end_frame: end,
            gain_l: 0.52,
            gain_r: 0.52,
            fade_out_frames: 220,
        }
    }

    fn is_done(&self) -> bool {
        (self.pos as usize) >= self.end_frame || self.end_frame == 0
    }

    fn next_stereo(&mut self) -> (f32, f32) {
        let idx = self.pos as usize;
        if idx >= self.end_frame {
            return (0.0, 0.0);
        }
        let next = (idx + 1).min(self.end_frame.saturating_sub(1));
        let frac = (self.pos - idx as f64) as f32;
        let l0 = self.pcm[idx * 2];
        let r0 = self.pcm[idx * 2 + 1];
        let l1 = self.pcm[next * 2];
        let r1 = self.pcm[next * 2 + 1];
        let mut env = 1.0f32;
        let rem = self.end_frame.saturating_sub(idx);
        if rem < self.fade_out_frames {
            env = rem as f32 / self.fade_out_frames.max(1) as f32;
        }
        self.pos += self.step;
        let l = (l0 + (l1 - l0) * frac) * self.gain_l * env;
        let r = (r0 + (r1 - r0) * frac) * self.gain_r * env;
        (l, r)
    }
}

/// Sample-locked stereo `rodio::Source` mixing synth voices and decoded audio samples.
pub struct FlpMixSource {
    prepared: Arc<PreparedFlp>,
    schedule: Vec<ScheduledEvent>,
    total_ticks: u32,
    total_frames: u64,
    ticks_per_sec: f64,
    samples_per_tick: f64,
    transport: Arc<Transport>,
    controls_cache: MixerControls,
    frame: u64,
    next_event: usize,
    synth_voices: Vec<SynthVoice>,
    sample_voices: Vec<SampleVoice>,
    gain: f32,
    gain_step: f32,
    pending_r: Option<f32>,
    control_countdown: usize,
}

impl FlpMixSource {
    pub fn new(
        prepared: Arc<PreparedFlp>,
        mode: PreviewMode,
        start_tick: u32,
        transport: Arc<Transport>,
    ) -> Self {
        let (schedule, total_ticks) = build_schedule(&prepared, mode);
        let ticks_per_sec = prepared.project.ticks_per_second().max(1.0);
        let samples_per_tick = f64::from(MIX_RATE) / ticks_per_sec;
        let total_frames = ((f64::from(total_ticks) * samples_per_tick).ceil() as u64).max(1);
        let clamped_start = start_tick.min(total_ticks.saturating_sub(1));
        let start_frame = (f64::from(clamped_start) * samples_per_tick) as u64;
        let next_event = schedule.partition_point(|e| e.start_tick() < clamped_start);
        let controls_cache =
            transport.controls.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let gain = if transport.playing.load(Ordering::Relaxed) {
            f32::from_bits(transport.gain_bits.load(Ordering::Relaxed))
        } else {
            0.0
        };
        let mut source = Self {
            prepared,
            schedule,
            total_ticks,
            total_frames,
            ticks_per_sec,
            samples_per_tick,
            transport,
            controls_cache,
            frame: start_frame,
            next_event,
            synth_voices: Vec::with_capacity(MAX_SYNTH_VOICES),
            sample_voices: Vec::with_capacity(MAX_SAMPLE_VOICES),
            gain,
            gain_step: 1.0 / (RAMP_SECONDS * MIX_RATE as f32),
            pending_r: None,
            control_countdown: 0,
        };
        source.trigger_overlapping_audio_clips(clamped_start);
        source
    }

    fn trigger_overlapping_audio_clips(&mut self, tick: u32) {
        let beats_per_tick = 1.0 / f64::from(self.prepared.project.ppq.max(24));
        let secs_per_beat = 60.0 / self.prepared.project.bpm().max(1.0);
        let frames_per_beat = secs_per_beat * f64::from(MIX_RATE);
        for ev in &self.schedule {
            if let ScheduledEvent::AudioClip { start_tick, length_ticks, channel_iid, offset_beats } =
                ev
                && *start_tick < tick
                && start_tick.saturating_add(*length_ticks) > tick
                && let Some(ch) = self.prepared.channel_info(*channel_iid)
                && let Some(decoded) = &ch.decoded
            {
                let elapsed_ticks = tick - *start_tick;
                let elapsed_beats = f64::from(elapsed_ticks) * beats_per_tick;
                let start_frame = ((f64::from(*offset_beats) + elapsed_beats) * frames_per_beat)
                    .max(0.0) as usize;
                let rem_ticks = start_tick.saturating_add(*length_ticks) - tick;
                let rem_frames = (f64::from(rem_ticks) * self.samples_per_tick) as usize;
                if self.sample_voices.len() < MAX_SAMPLE_VOICES {
                    self.sample_voices.push(SampleVoice::trigger_audio_clip(
                        *channel_iid,
                        Arc::clone(&decoded.pcm),
                        start_frame,
                        rem_frames,
                    ));
                }
            }
        }
    }

    fn apply_seek(&mut self, tick: u32) {
        let clamped = tick.min(self.total_ticks.saturating_sub(1));
        self.frame = (f64::from(clamped) * self.samples_per_tick) as u64;
        self.next_event = self.schedule.partition_point(|e| e.start_tick() < clamped);
        self.synth_voices.clear();
        self.sample_voices.clear();
        self.transport.playhead_tick.store(clamped, Ordering::Relaxed);
        self.trigger_overlapping_audio_clips(clamped);
    }

    fn fire_event(&mut self, ev: &ScheduledEvent) {
        match ev {
            ScheduledEvent::Note {
                start_tick,
                duration_ticks,
                channel_iid,
                key,
                fine_pitch,
                pan,
                velocity,
            } => {
                self.transport.record_trigger(*channel_iid, *start_tick);
                let Some(ch) = self.prepared.channel_info(*channel_iid) else {
                    return;
                };
                if ch.source == ChannelSourceKind::Automation {
                    return;
                }
                if let Some(decoded) = &ch.decoded {
                    let max_frames = if *duration_ticks == 0 {
                        None
                    } else {
                        // Add a natural release tail on pitched sampler notes (like 808s/keys).
                        let gate = f64::from(*duration_ticks) * self.samples_per_tick;
                        Some((gate + f64::from(MIX_RATE) * 0.14) as usize)
                    };
                    if self.sample_voices.len() >= MAX_SAMPLE_VOICES {
                        self.sample_voices.remove(0);
                    }
                    self.sample_voices.push(SampleVoice::trigger_sampler(
                        *channel_iid,
                        Arc::clone(&decoded.pcm),
                        *key,
                        *fine_pitch,
                        *pan,
                        *velocity,
                        max_frames,
                    ));
                } else {
                    let timbre = self
                        .controls_cache
                        .timbres
                        .get(channel_iid)
                        .copied()
                        .unwrap_or(ch.default_timbre);
                    let percussion_click = ch.source == ChannelSourceKind::MissingSample
                        && ch.role == ChannelRole::Drums;
                    let gate_secs = if *duration_ticks == 0 {
                        0.12
                    } else {
                        (f64::from(*duration_ticks) / self.ticks_per_sec) as f32
                    };
                    if self.synth_voices.len() >= MAX_SYNTH_VOICES {
                        self.synth_voices.remove(0);
                    }
                    self.synth_voices.push(SynthVoice::trigger(SynthTrigger {
                        channel_iid: *channel_iid,
                        timbre,
                        key: *key,
                        fine_pitch: *fine_pitch,
                        pan: *pan,
                        velocity: *velocity,
                        gate_secs,
                        percussion_click,
                    }));
                }
            }
            ScheduledEvent::AudioClip { start_tick, length_ticks, channel_iid, offset_beats } => {
                self.transport.record_trigger(*channel_iid, *start_tick);
                let Some(ch) = self.prepared.channel_info(*channel_iid) else {
                    return;
                };
                let Some(decoded) = &ch.decoded else {
                    return;
                };
                let secs_per_beat = 60.0 / self.prepared.project.bpm().max(1.0);
                let start_frame =
                    (f64::from(*offset_beats) * secs_per_beat * f64::from(MIX_RATE)) as usize;
                let len_frames = (f64::from(*length_ticks) * self.samples_per_tick) as usize;
                if self.sample_voices.len() >= MAX_SAMPLE_VOICES {
                    self.sample_voices.remove(0);
                }
                self.sample_voices.push(SampleVoice::trigger_audio_clip(
                    *channel_iid,
                    Arc::clone(&decoded.pcm),
                    start_frame,
                    len_frames,
                ));
            }
        }
    }

    fn render_frame(&mut self) -> Option<(f32, f32)> {
        let cancelled = self.transport.cancelled.load(Ordering::Relaxed);
        let playing = self.transport.playing.load(Ordering::Relaxed) && !cancelled;

        if self.control_countdown == 0 {
            self.control_countdown = CONTROL_BLOCK_FRAMES;
            if let Ok(guard) = self.transport.controls.try_lock() {
                self.controls_cache = guard.clone();
            }
            let tick = ((self.frame as f64 / self.samples_per_tick) as u32).min(self.total_ticks);
            self.transport.playhead_tick.store(tick, Ordering::Relaxed);
        } else {
            self.control_countdown -= 1;
        }

        let wanted_seek = self.transport.seek_tick.swap(NO_SEEK, Ordering::Relaxed);
        if wanted_seek >= 0 {
            self.apply_seek(wanted_seek as u32);
        }

        let target_gain = if playing {
            f32::from_bits(self.transport.gain_bits.load(Ordering::Relaxed))
        } else {
            0.0
        };
        self.gain += (target_gain - self.gain).clamp(-self.gain_step, self.gain_step);

        if !playing && self.gain <= 0.0001 {
            if cancelled {
                self.transport.ended.store(true, Ordering::Release);
                return None;
            }
            return Some((0.0, 0.0));
        }

        if self.frame >= self.total_frames {
            if self.transport.looping.load(Ordering::Relaxed) && !cancelled {
                self.frame = 0;
                self.next_event = 0;
                self.synth_voices.clear();
                self.sample_voices.clear();
                self.transport.playhead_tick.store(0, Ordering::Relaxed);
            } else {
                self.transport.ended.store(true, Ordering::Release);
                return None;
            }
        }

        while self.next_event < self.schedule.len() {
            let ev_frame = (f64::from(self.schedule[self.next_event].start_tick())
                * self.samples_per_tick) as u64;
            if ev_frame > self.frame {
                break;
            }
            let ev = self.schedule[self.next_event].clone();
            self.next_event += 1;
            self.fire_event(&ev);
        }

        let inv_rate = 1.0 / MIX_RATE as f32;
        let (mut sum_l, mut sum_r) = (0.0f32, 0.0f32);

        let mut i = 0;
        while i < self.synth_voices.len() {
            let v = &mut self.synth_voices[i];
            let (l, r) = v.next_stereo(inv_rate);
            if self.controls_cache.is_audible(v.channel_iid) {
                sum_l += l;
                sum_r += r;
            }
            if v.is_done() {
                self.synth_voices.swap_remove(i);
            } else {
                i += 1;
            }
        }

        let mut j = 0;
        while j < self.sample_voices.len() {
            let v = &mut self.sample_voices[j];
            let (l, r) = v.next_stereo();
            if self.controls_cache.is_audible(v.channel_iid) {
                sum_l += l;
                sum_r += r;
            }
            if v.is_done() {
                self.sample_voices.swap_remove(j);
            } else {
                j += 1;
            }
        }

        self.frame += 1;
        // Soft saturation prevents harsh digital clipping on loud mixes.
        let out_l = (sum_l * 0.85).tanh() * self.gain;
        let out_r = (sum_r * 0.85).tanh() * self.gain;
        Some((out_l, out_r))
    }
}

impl Iterator for FlpMixSource {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if let Some(r) = self.pending_r.take() {
            return Some(r);
        }
        let (l, r) = self.render_frame()?;
        self.pending_r = Some(r);
        Some(l)
    }
}

impl Source for FlpMixSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(CHANNELS).expect("2 channels")
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(MIX_RATE).expect("44100 Hz")
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

enum SynthDevice {
    System(MixerDeviceSink),
    Silent(Mixer, #[expect(dead_code, reason = "keeps silent thread alive")] Sender<()>),
}

impl SynthDevice {
    fn silent() -> io::Result<Self> {
        let (mixer, mut source) = mixer(
            NonZero::new(CHANNELS).expect("2 channels"),
            NonZero::new(MIX_RATE).expect("44100 Hz"),
        );
        let (open, closed) = channel();
        std::thread::Builder::new().name("flp-synth-silent".to_owned()).spawn(move || {
            let step = Duration::from_millis(10);
            let samples_per_step = (MIX_RATE as usize * usize::from(CHANNELS)) / 100;
            while closed.recv_timeout(step) == Err(RecvTimeoutError::Timeout) {
                source.by_ref().take(samples_per_step).for_each(drop);
            }
        })?;
        Ok(Self::Silent(mixer, open))
    }

    fn mixer(&self) -> &Mixer {
        match self {
            Self::System(d) => d.mixer(),
            Self::Silent(m, _) => m,
        }
    }
}

struct StartRequest {
    prepared: Arc<PreparedFlp>,
    mode: PreviewMode,
    start_tick: u32,
    transport: Arc<Transport>,
}

struct SynthEngine {
    requests: Receiver<StartRequest>,
    output: Output,
    device: Option<SynthDevice>,
    broken: Arc<AtomicBool>,
}

impl SynthEngine {
    fn run(mut self, wake: &dyn Fn()) {
        let mut current: Option<Arc<Transport>> = None;
        let mut last_active = Instant::now();
        loop {
            let next = if self.device.is_some() {
                self.requests.recv_timeout(Duration::from_millis(200))
            } else {
                self.requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            let is_done = |t: &Arc<Transport>| {
                t.cancelled.load(Ordering::Relaxed) || t.ended.load(Ordering::Acquire)
            };
            match next {
                Ok(req) => {
                    last_active = Instant::now();
                    if req.transport.cancelled.load(Ordering::Relaxed) {
                        continue;
                    }
                    if self.broken.load(Ordering::Relaxed) {
                        self.device = None;
                    }
                    if self.device.is_none() {
                        match self.open_device() {
                            Ok(dev) => self.device = Some(dev),
                            Err(err) => {
                                tracing::error!(%err, "flp preview audio device failed");
                                req.transport.ended.store(true, Ordering::Release);
                                wake();
                                continue;
                            }
                        }
                    }
                    if let Some(dev) = &self.device {
                        let source = FlpMixSource::new(
                            req.prepared,
                            req.mode,
                            req.start_tick,
                            Arc::clone(&req.transport),
                        );
                        dev.mixer().add(source);
                        current = Some(req.transport);
                        wake();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if self.broken.load(Ordering::Relaxed) {
                        self.device = None;
                        if let Some(t) = current.take() {
                            t.ended.store(true, Ordering::Release);
                            wake();
                        }
                    } else if !current.as_ref().is_none_or(is_done) {
                        last_active = Instant::now();
                    } else if last_active.elapsed() > IDLE_RELEASE {
                        self.device = None;
                        current = None;
                    }
                }
            }
        }
    }

    fn open_device(&mut self) -> Result<SynthDevice, Box<dyn std::error::Error>> {
        if self.output == Output::Silent {
            return Ok(SynthDevice::silent()?);
        }
        self.broken = Arc::default();
        let broken = Arc::clone(&self.broken);
        let on_error = move |error: CpalError| match error.kind() {
            CpalErrorKind::Xrun | CpalErrorKind::RealtimeDenied | CpalErrorKind::DeviceChanged => {}
            _ => {
                broken.store(true, Ordering::Relaxed);
            }
        };
        let mut dev = DeviceSinkBuilder::from_default_device()?
            .with_error_callback(on_error)
            .open_sink_or_fallback()?;
        dev.log_on_drop(false);
        Ok(SynthDevice::System(dev))
    }
}

/// High-level GUI-thread controller for instant `.flp` playback.
pub struct FlpPlayer {
    requests: Option<Sender<StartRequest>>,
    worker: Option<JoinHandle<()>>,
    gain_bits: Arc<AtomicU32>,
    volume: u8,
    looping: bool,
    controls: Arc<Mutex<MixerControls>>,
    prepared: Option<Arc<PreparedFlp>>,
    mode: PreviewMode,
    current: Option<Arc<Transport>>,
}

impl FlpPlayer {
    pub fn new(output: Output, volume: u8, wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let worker =
            std::thread::Builder::new().name("flp-synth-audio".to_owned()).spawn(move || {
                SynthEngine { requests: rx, output, device: None, broken: Arc::default() }
                    .run(&wake);
            });
        if let Err(err) = &worker {
            tracing::error!(%err, "could not spawn flp preview audio thread");
        }
        let mut player = Self {
            requests: Some(tx),
            worker: worker.ok(),
            gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            volume,
            looping: true,
            controls: Arc::new(Mutex::new(MixerControls::default())),
            prepared: None,
            mode: PreviewMode::Song,
            current: None,
        };
        player.set_volume(volume);
        player
    }

    pub fn load(
        &mut self,
        prepared: Arc<PreparedFlp>,
        mode: PreviewMode,
        start_tick: u32,
        autoplay: bool,
    ) {
        self.stop();
        {
            let mut ctrl = self.controls.lock().unwrap_or_else(PoisonError::into_inner);
            ctrl.muted.clear();
            ctrl.soloed.clear();
            ctrl.timbres.clear();
            for ch in &prepared.channels {
                ctrl.timbres.insert(ch.iid, ch.default_timbre);
            }
        }
        self.mode = mode;
        self.prepared = Some(prepared);
        if autoplay {
            self.start_at(start_tick, true);
        }
    }

    pub fn prepared(&self) -> Option<&Arc<PreparedFlp>> {
        self.prepared.as_ref()
    }

    pub fn mode(&self) -> PreviewMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: PreviewMode, start_tick: u32) {
        let was_playing = self.status() == Status::Playing;
        self.mode = mode;
        self.stop();
        if self.prepared.is_some() {
            self.start_at(start_tick, was_playing);
        }
    }

    fn start_at(&mut self, start_tick: u32, playing: bool) {
        self.stop();
        let Some(prepared) = self.prepared.clone() else {
            return;
        };
        let transport = Arc::new(Transport::new(
            playing,
            self.looping,
            start_tick,
            Arc::clone(&self.gain_bits),
            Arc::clone(&self.controls),
        ));
        if let Some(tx) = &self.requests {
            let _ = tx.send(StartRequest {
                prepared,
                mode: self.mode,
                start_tick,
                transport: Arc::clone(&transport),
            });
        }
        self.current = Some(transport);
    }

    pub fn play(&mut self) {
        if let Some(t) = &self.current
            && !t.cancelled.load(Ordering::Relaxed)
            && !t.ended.load(Ordering::Acquire)
        {
            t.playing.store(true, Ordering::Relaxed);
            return;
        }
        self.start_at(0, true);
    }

    pub fn play_from(&mut self, tick: u32) {
        if let Some(t) = &self.current
            && !t.cancelled.load(Ordering::Relaxed)
            && !t.ended.load(Ordering::Acquire)
        {
            t.seek_tick.store(i64::from(tick), Ordering::Relaxed);
            t.playhead_tick.store(tick, Ordering::Relaxed);
            t.playing.store(true, Ordering::Relaxed);
            return;
        }
        self.start_at(tick, true);
    }

    pub fn pause(&mut self) {
        if let Some(t) = &self.current {
            t.playing.store(false, Ordering::Relaxed);
        }
    }

    pub fn toggle_play(&mut self) {
        match self.status() {
            Status::Playing => self.pause(),
            Status::Paused | Status::Stopped | Status::Loading => self.play(),
        }
    }

    pub fn stop(&mut self) {
        if let Some(t) = self.current.take() {
            t.cancelled.store(true, Ordering::Relaxed);
        }
    }

    pub fn seek_tick(&mut self, tick: u32) {
        let clamped = tick.min(self.total_ticks().saturating_sub(1));
        if let Some(t) = &self.current
            && !t.cancelled.load(Ordering::Relaxed)
            && !t.ended.load(Ordering::Acquire)
        {
            t.seek_tick.store(i64::from(clamped), Ordering::Relaxed);
            t.playhead_tick.store(clamped, Ordering::Relaxed);
        } else if self.prepared.is_some() {
            self.start_at(clamped, false);
        }
    }

    pub fn looping(&self) -> bool {
        self.looping
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
        if let Some(t) = &self.current {
            t.looping.store(looping, Ordering::Relaxed);
        }
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn set_volume(&mut self, percent: u8) {
        self.volume = percent.min(100);
        let part = f32::from(self.volume) / 100.0;
        self.gain_bits.store((part * part).to_bits(), Ordering::Relaxed);
    }

    pub fn status(&self) -> Status {
        let Some(t) = &self.current else {
            return Status::Stopped;
        };
        if t.cancelled.load(Ordering::Relaxed) || t.ended.load(Ordering::Acquire) {
            Status::Stopped
        } else if t.playing.load(Ordering::Relaxed) {
            Status::Playing
        } else {
            Status::Paused
        }
    }

    pub fn playhead_tick(&self) -> u32 {
        let Some(t) = &self.current else {
            return 0;
        };
        if t.cancelled.load(Ordering::Relaxed) || t.ended.load(Ordering::Acquire) {
            return 0;
        }
        t.playhead_tick.load(Ordering::Relaxed)
    }

    pub fn total_ticks(&self) -> u32 {
        self.prepared.as_ref().map_or(384, |p| p.length_ticks(self.mode))
    }

    pub fn channel_triggered_recently(&self, iid: u16) -> bool {
        if self.status() != Status::Playing {
            return false;
        }
        let Some(t) = &self.current else {
            return false;
        };
        let window = self.prepared.as_ref().map_or(48, |p| u32::from(p.project.ppq.max(24)) / 2);
        t.triggered_recently(iid, t.playhead_tick.load(Ordering::Relaxed), window)
    }

    pub fn is_channel_muted(&self, iid: u16) -> bool {
        self.controls.lock().unwrap_or_else(PoisonError::into_inner).muted.contains(&iid)
    }

    pub fn is_channel_soloed(&self, iid: u16) -> bool {
        self.controls.lock().unwrap_or_else(PoisonError::into_inner).soloed.contains(&iid)
    }

    pub fn toggle_mute(&mut self, iid: u16) {
        let mut ctrl = self.controls.lock().unwrap_or_else(PoisonError::into_inner);
        if !ctrl.muted.remove(&iid) {
            ctrl.muted.insert(iid);
        }
    }

    pub fn toggle_solo(&mut self, iid: u16) {
        let mut ctrl = self.controls.lock().unwrap_or_else(PoisonError::into_inner);
        if !ctrl.soloed.remove(&iid) {
            ctrl.soloed.insert(iid);
        }
    }

    pub fn timbre_for(&self, iid: u16) -> SynthTimbre {
        if let Some(t) =
            self.controls.lock().unwrap_or_else(PoisonError::into_inner).timbres.get(&iid).copied()
        {
            return t;
        }
        self.prepared
            .as_ref()
            .and_then(|p| p.channel_info(iid))
            .map_or(SynthTimbre::Keys, |ch| ch.default_timbre)
    }

    pub fn cycle_timbre(&mut self, iid: u16) -> SynthTimbre {
        let mut ctrl = self.controls.lock().unwrap_or_else(PoisonError::into_inner);
        let current = ctrl.timbres.get(&iid).copied().unwrap_or_else(|| {
            self.prepared
                .as_ref()
                .and_then(|p| p.channel_info(iid))
                .map_or(SynthTimbre::Keys, |ch| ch.default_timbre)
        });
        let next = current.next();
        ctrl.timbres.insert(iid, next);
        next
    }

    pub fn apply_stem_macro(&mut self, macro_kind: StemMacro) {
        let Some(prepared) = &self.prepared else {
            return;
        };
        let mut ctrl = self.controls.lock().unwrap_or_else(PoisonError::into_inner);
        ctrl.muted.clear();
        ctrl.soloed.clear();
        match macro_kind {
            StemMacro::All => {}
            StemMacro::DrumsOnly => {
                for ch in &prepared.channels {
                    if ch.role == ChannelRole::Drums {
                        ctrl.soloed.insert(ch.iid);
                    }
                }
            }
            StemMacro::MelodyOnly => {
                for ch in &prepared.channels {
                    if ch.role == ChannelRole::Melody {
                        ctrl.soloed.insert(ch.iid);
                    }
                }
            }
            StemMacro::MuteVocals => {
                for ch in &prepared.channels {
                    if ch.role == ChannelRole::VocalOrAudio {
                        ctrl.muted.insert(ch.iid);
                    }
                }
            }
        }
    }
}

impl Drop for FlpPlayer {
    fn drop(&mut self) {
        self.stop();
        self.requests = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Convenience helper for verifying whether a path is a supported audio bounce.
pub fn is_audio_bounce(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| AUDIO_EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::flp_parser::{FlpArrangement, FlpNote, FlpPattern, PlaylistClip};

    fn synthetic_prepared(with_wav: Option<PathBuf>) -> Arc<PreparedFlp> {
        let decoded = with_wav.as_ref().and_then(|p| {
            decode_stereo_44k(p, MAX_SAMPLE_FRAMES)
                .map(|pcm| DecodedSample { path: p.clone(), pcm })
        });
        let synth_ch = FlpChannel {
            iid: 0,
            channel_type: Some(CHANNEL_TYPE_GENERATOR),
            enabled: true,
            name: "Grand Piano".to_owned(),
            plugin_name: "FL Keys".to_owned(),
            sample_path: String::new(),
            color: Some([90, 150, 255]),
            note_count: 4,
            playlist_count: 0,
            active_playlist_count: 0,
        };
        let drum_ch = FlpChannel {
            iid: 1,
            channel_type: Some(CHANNEL_TYPE_SAMPLER),
            enabled: true,
            name: "Trap Kick".to_owned(),
            plugin_name: "Sampler".to_owned(),
            sample_path: with_wav.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
            color: Some([255, 110, 90]),
            note_count: 2,
            playlist_count: 0,
            active_playlist_count: 0,
        };
        let pat1 = FlpPattern {
            id: 1,
            name: "Main Loop".to_owned(),
            color: None,
            notes: vec![
                FlpNote {
                    pos: 0,
                    duration: 96,
                    channel_iid: 0,
                    key: 57,
                    fine_pitch: 120,
                    pan: 64,
                    velocity: 110,
                    flags: 0,
                },
                FlpNote {
                    pos: 96,
                    duration: 96,
                    channel_iid: 0,
                    key: 60,
                    fine_pitch: 120,
                    pan: 64,
                    velocity: 105,
                    flags: 0,
                },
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
                    velocity: 120,
                    flags: 0,
                },
            ],
        };
        let arr = FlpArrangement {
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
        };
        let project = FlpProject {
            path: PathBuf::from("test_beat.flp"),
            fl_version: "24.1.0".to_owned(),
            ppq: 96,
            tempo_bpm: Some(140.0),
            beats_per_bar: 4,
            steps_per_beat: 4,
            data_path: String::new(),
            created_year: Some(2025),
            created_unix_secs: None,
            declared_channel_count: 2,
            channels: vec![synth_ch.clone(), drum_ch.clone()],
            patterns: vec![pat1],
            arrangements: vec![arr],
            track_names: Default::default(),
            fx_plugins: Vec::new(),
            parse_error: None,
        };
        let channels = vec![
            PreparedChannel {
                iid: 0,
                display_name: "Grand Piano".to_owned(),
                plugin_name: "FL Keys".to_owned(),
                color: synth_ch.color,
                channel_type: synth_ch.channel_type,
                source: ChannelSourceKind::Synth(SynthTimbre::Keys),
                role: ChannelRole::Melody,
                default_timbre: SynthTimbre::Keys,
                decoded: None,
                raw_sample_path: String::new(),
                note_count: 4,
                playlist_count: 0,
            },
            PreparedChannel {
                iid: 1,
                display_name: "Trap Kick".to_owned(),
                plugin_name: "Sampler".to_owned(),
                color: drum_ch.color,
                channel_type: drum_ch.channel_type,
                source: with_wav
                    .clone()
                    .map_or(ChannelSourceKind::MissingSample, ChannelSourceKind::Sample),
                role: ChannelRole::Drums,
                default_timbre: SynthTimbre::Bass,
                decoded,
                raw_sample_path: String::new(),
                note_count: 2,
                playlist_count: 0,
            },
        ];
        let mut channel_by_iid = HashMap::new();
        channel_by_iid.insert(0, 0);
        channel_by_iid.insert(1, 1);
        Arc::new(PreparedFlp {
            project,
            channels,
            channel_by_iid,
            inferred_key: Some("A min".to_owned()),
            drop_tick: 0,
            song_length_ticks: 384,
            has_active_playlist: true,
            default_mode: PreviewMode::Song,
            sibling_bounce: None,
            resolved_sample_count: usize::from(with_wav.is_some()),
            missing_sample_count: usize::from(with_wav.is_none()),
        })
    }

    #[test]
    fn renders_audible_stereo_mix_with_real_wav_and_synth() {
        let wav = PathBuf::from("tests/fixtures/tone.wav");
        let prepared = synthetic_prepared(Some(wav));
        let transport = Arc::new(Transport::new(
            true,
            false,
            0,
            Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            Arc::new(Mutex::new(MixerControls::default())),
        ));
        let src = FlpMixSource::new(prepared, PreviewMode::Song, 0, Arc::clone(&transport));
        let samples: Vec<f32> = src.take(MIX_RATE as usize * 2).collect();
        assert_eq!(samples.len(), MIX_RATE as usize * 2);
        let peak = samples.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak > 0.08 && peak <= 1.0, "expected audible bounded stereo PCM, peak={peak}");
        assert!(samples.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn muting_all_channels_silences_mix_and_solo_isolates() {
        let prepared = synthetic_prepared(None);
        let mut ctrl = MixerControls::default();
        ctrl.muted.insert(0);
        ctrl.muted.insert(1);
        let transport = Arc::new(Transport::new(
            true,
            false,
            0,
            Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            Arc::new(Mutex::new(ctrl)),
        ));
        let src = FlpMixSource::new(Arc::clone(&prepared), PreviewMode::Pattern(1), 0, transport);
        let peak = src.take(8_000).fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak < 1e-6, "muted mix should be silent, got {peak}");

        // Solo channel 0 (synth melody) should produce non-zero audio.
        let mut solo_ctrl = MixerControls::default();
        solo_ctrl.soloed.insert(0);
        let t2 = Arc::new(Transport::new(
            true,
            false,
            0,
            Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            Arc::new(Mutex::new(solo_ctrl)),
        ));
        let src2 = FlpMixSource::new(prepared, PreviewMode::Pattern(1), 0, t2);
        let peak2 = src2.take(16_000).fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak2 > 0.05, "soloed synth should be audible, got {peak2}");
    }

    #[test]
    fn silent_player_controls_seek_pause_and_stem_macros() {
        let prepared = synthetic_prepared(Some(PathBuf::from("tests/fixtures/tone.wav")));
        let mut player = FlpPlayer::new(Output::Silent, 80, || ());
        player.load(prepared, PreviewMode::Song, 0, true);
        assert_eq!(player.status(), Status::Playing);
        player.seek_tick(192);
        assert_eq!(player.playhead_tick(), 192);
        player.pause();
        assert_eq!(player.status(), Status::Paused);
        player.apply_stem_macro(StemMacro::DrumsOnly);
        assert!(player.is_channel_soloed(1));
        assert!(!player.is_channel_soloed(0));
        let next = player.cycle_timbre(0);
        assert_eq!(next, SynthTimbre::Pluck);
        player.stop();
        assert_eq!(player.status(), Status::Stopped);
    }

    #[test]
    fn finds_matching_sibling_bounce() {
        let dir = tempfile::tempdir().unwrap();
        let flp = dir.path().join("DarkTrap_140.flp");
        let mp3 = dir.path().join("DarkTrap_140.mp3");
        std::fs::write(&flp, b"FLhd").unwrap();
        std::fs::write(&mp3, b"ID3").unwrap();
        assert_eq!(find_sibling_bounce(&flp), Some(mp3));
    }
}
