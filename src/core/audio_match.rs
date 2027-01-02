//! Smart exported audio matching & pure-Rust audio BPM/Key analysis.
//!
//! Links rendered WAV/FLAC/MP3/OGG/AIFF exports back to music projects even when
//! saved in a sibling folder (e.g. `2026/FLP/beat.flp` ↔ `2026/beat.mp3`) or under
//! a slightly different filename (via duration + BPM/Key cross-checking).

use std::{
    collections::{HashMap, HashSet},
    f64::consts::PI,
    ops::ControlFlow,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use super::audio_file;

const AUDIO_EXTS: [&str; 6] = ["wav", "flac", "mp3", "ogg", "aiff", "aif"];
const EXPORT_SUBDIRS: [&str; 10] = [
    "exports", "export", "audio", "mp3", "wav", "bounces", "renders", "finished", "final",
    "masters",
];
const SKIP_DIRS: [&str; 7] =
    ["backup", "backups", "autosave", "samples", "recorded", "drums", "kits"];
const MAX_ANALYSIS_SECONDS: f64 = 45.0;
const MAX_DECODE_CANDIDATES: usize = 6;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioAnalysis {
    pub bpm: Option<f64>,
    /// e.g. `"C# minor"`, `"F major"`
    pub key: Option<String>,
}

/// Reusable per-scan cache so each folder, audio header probe, mtime, and BPM/Key decode
/// is performed at most once across an entire library scan.
#[derive(Debug, Default)]
pub struct ExportMatcherCache {
    dir_audio: HashMap<String, Vec<(usize, PathBuf)>>,
    dir_export_subdirs: HashMap<String, Vec<PathBuf>>,
    mtimes: HashMap<String, i64>,
    durations: HashMap<String, Option<u64>>,
    analyses: HashMap<String, AudioAnalysis>,
}

impl ExportMatcherCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn dir_audio_files(&mut self, dir: &Path) -> Vec<(usize, PathBuf)> {
        let key = path_key(dir);
        if let Some(cached) = self.dir_audio.get(&key) {
            return cached.clone();
        }
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                let Some(ext) = p.extension().and_then(|x| x.to_str()) else {
                    continue;
                };
                if let Some(rank) =
                    AUDIO_EXTS.iter().position(|allowed| ext.eq_ignore_ascii_case(allowed))
                {
                    out.push((rank, p));
                }
            }
        }
        self.dir_audio.insert(key, out.clone());
        out
    }

    fn export_subdirs(&mut self, dir: &Path, skip_blocked: bool) -> Vec<PathBuf> {
        let key = format!("{}:{skip_blocked}", path_key(dir));
        if let Some(cached) = self.dir_export_subdirs.get(&key) {
            return cached.clone();
        }
        let mut out = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                    if (!skip_blocked || !SKIP_DIRS.contains(&name.as_str()))
                        && EXPORT_SUBDIRS.contains(&name.as_str())
                    {
                        out.push(p);
                    }
                }
            }
        }
        self.dir_export_subdirs.insert(key, out.clone());
        out
    }

    fn mtime_secs(&mut self, path: &Path) -> i64 {
        let key = path_key(path);
        if let Some(&cached) = self.mtimes.get(&key) {
            return cached;
        }
        let mtime = file_mtime_secs(path);
        self.mtimes.insert(key, mtime);
        mtime
    }

    pub fn probe_duration_ms(&mut self, path: &Path) -> Option<u64> {
        let key = path_key(path);
        if let Some(&cached) = self.durations.get(&key) {
            return cached;
        }
        let dur = audio_file::probe(path).ok().and_then(|info| info.duration_ms);
        self.durations.insert(key, dur);
        dur
    }

    pub fn analyze_audio(&mut self, path: &Path) -> AudioAnalysis {
        let key = path_key(path);
        if let Some(cached) = self.analyses.get(&key) {
            return cached.clone();
        }
        let analysis = analyze_audio_file(path);
        self.analyses.insert(key, analysis.clone());
        analysis
    }
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Finds the best matching exported audio file for `project_path`.
///
/// Tier 1: Exact or normalized filename stem match across the project folder,
/// parent folder (`FLP/beat.flp` ↔ `beat.mp3`), and common sibling export folders.
///
/// Tier 2: When filenames differ, cross-checks header duration against
/// `midi_duration_secs` and scores BPM/Key agreement (from filename tokens first,
/// then pure-Rust onset-autocorrelation BPM & Krumhansl-Schmuckler Key detection).
pub fn find_matching_export(
    project_path: &Path,
    bpm: Option<f64>,
    key: Option<&str>,
    midi_duration_secs: Option<f64>,
) -> Option<PathBuf> {
    let mut cache = ExportMatcherCache::default();
    find_matching_export_cached(project_path, bpm, key, midi_duration_secs, &mut cache)
}

/// Cached variant of [`find_matching_export`] backed by [`ExportMatcherCache`].
pub fn find_matching_export_cached(
    project_path: &Path,
    bpm: Option<f64>,
    key: Option<&str>,
    midi_duration_secs: Option<f64>,
    cache: &mut ExportMatcherCache,
) -> Option<PathBuf> {
    let proj_stem = project_path.file_stem()?.to_str()?;
    let norm_proj = normalize_stem(proj_stem);
    let proj_mtime = cache.mtime_secs(project_path);
    let candidates = collect_candidate_audio_files(project_path, cache);
    if candidates.is_empty() {
        return None;
    }

    let proj_parent = project_path.parent();
    // Tier 1: Exact or strong normalized stem match (instant, zero audio decoding).
    let mut stem_matches: Vec<(usize, PathBuf)> = Vec::new();
    for (rank, path) in &candidates {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem.eq_ignore_ascii_case(proj_stem) {
            stem_matches.push((*rank, path.clone()));
        } else if norm_proj.len() >= 4
            && !is_generic_stem(&norm_proj)
            && normalize_stem(stem) == norm_proj
        {
            let same_dir = path.parent() == proj_parent;
            let close_month = (cache.mtime_secs(path) - proj_mtime).abs() <= 30 * 86_400;
            if same_dir || norm_proj.len() >= 6 || close_month {
                stem_matches.push((*rank + 10, path.clone()));
            }
        }
    }
    if !stem_matches.is_empty() {
        stem_matches.sort_by_key(|(rank, _)| *rank);
        return stem_matches.into_iter().next().map(|(_, p)| p);
    }

    // Tier 2: High-confidence duration + timestamp + BPM/Key cross-check when filenames differ.
    let target_dur = midi_duration_secs.filter(|&d| d >= 20.0)?;
    let proj_tokens = significant_tokens(proj_stem);

    let mut dur_candidates: Vec<(f64, i64, usize, PathBuf)> = Vec::new();
    for (rank, path) in candidates {
        let signed_dt = cache.mtime_secs(&path) - proj_mtime;
        // Reject audio exports edited more than 7 days away from the project file.
        if proj_mtime > 0 && signed_dt.abs() > 7 * 86_400 {
            continue;
        }
        let Some(dur_ms) = cache.probe_duration_ms(&path) else {
            continue;
        };
        let audio_dur = dur_ms as f64 / 1000.0;
        if audio_dur < 15.0 {
            continue;
        }
        // Account tightly for reverb/delay tail after the last MIDI clip.
        let tol_hi = (target_dur * 0.045).max(8.0);
        let tol_lo = (target_dur * 0.03).max(2.0);
        if audio_dur < target_dur - tol_lo || audio_dur > target_dur + tol_hi {
            continue;
        }
        let diff = (audio_dur - target_dur).abs();
        if diff > 4.0 {
            continue;
        }
        dur_candidates.push((diff, signed_dt, rank, path));
    }

    dur_candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.abs().cmp(&b.1.abs())));
    dur_candidates.truncate(MAX_DECODE_CANDIDATES);

    let mut best: Option<(i32, usize, PathBuf)> = None;
    for (dur_diff, signed_dt, rank, path) in dur_candidates {
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let cand_tokens = significant_tokens(stem);
        let shared_tokens = proj_tokens.intersection(&cand_tokens).count();
        let within_1h = proj_mtime > 0 && (-300..=3600).contains(&signed_dt);
        let within_24h = proj_mtime > 0 && (-600..=86_400).contains(&signed_dt);
        let within_48h = proj_mtime > 0 && (-600..=48 * 3600).contains(&signed_dt);

        // Check filename tokens first before decoding audio
        let fn_bpm = parse_bpm_token(stem);
        let fn_key = parse_key_token(stem);
        let mut bpm_matched = false;
        let mut key_matched = false;
        let mut strict_bpm_matched = false;

        if let (Some(want), Some(got)) = (bpm, fn_bpm) {
            if bpm_matches_strict(want, got) {
                bpm_matched = true;
                strict_bpm_matched = true;
            } else if bpm_matches_half_double(want, got) {
                bpm_matched = true;
            }
        }
        if let (Some(want), Some(got)) = (key, fn_key.as_deref())
            && key_matches(want, got)
        {
            key_matched = true;
        }

        // Decode audio only if we still need BPM or Key confirmation
        if (!strict_bpm_matched && bpm.is_some()) || (!key_matched && key.is_some()) {
            let analysis = cache.analyze_audio(&path);
            if !strict_bpm_matched
                && let (Some(want), Some(got)) = (bpm, analysis.bpm)
            {
                if bpm_matches_strict(want, got) {
                    bpm_matched = true;
                    strict_bpm_matched = true;
                } else if bpm_matches_half_double(want, got) {
                    bpm_matched = true;
                }
            }
            if !key_matched
                && let (Some(want), Some(got)) = (key, analysis.key.as_deref())
                && key_matches(want, got)
            {
                key_matched = true;
            }
        }

        // Require high combined confidence — never match on BPM + duration alone.
        let rule1 = (strict_bpm_matched || (bpm_matched && within_24h)) && key_matched && within_24h;
        let rule2 = strict_bpm_matched && shared_tokens >= 1 && within_48h;
        let rule3 = strict_bpm_matched && dur_diff <= 2.0 && within_1h;
        let rule4 = key_matched && shared_tokens >= 1 && dur_diff <= 2.5 && within_24h;

        if rule1 || rule2 || rule3 || rule4 {
            let score = i32::from(strict_bpm_matched) * 4
                + i32::from(key_matched) * 4
                + (shared_tokens.min(3) as i32) * 3
                + if within_1h { 4 } else if within_24h { 2 } else { 1 };
            let cand = (score, std::cmp::Reverse(rank).0, path);
            if best.as_ref().is_none_or(|b| cand.0 > b.0 || (cand.0 == b.0 && cand.1 < b.1)) {
                best = Some(cand);
            }
        }
    }

    best.map(|(_, _, p)| p)
}

fn file_mtime_secs(path: &Path) -> i64 {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0i64, |d| d.as_secs() as i64)
}

fn is_generic_stem(norm: &str) -> bool {
    matches!(
        norm,
        "beat"
            | "song"
            | "track"
            | "loop"
            | "untitled"
            | "new"
            | "test"
            | "draft"
            | "melody"
            | "mix"
            | "master"
            | "final"
            | "flp"
            | "audio"
    )
}

fn significant_tokens(stem: &str) -> HashSet<String> {
    normalize_stem(stem)
        .split_whitespace()
        .filter(|t| t.len() >= 3 && !is_generic_stem(t))
        .map(str::to_owned)
        .collect()
}

fn collect_candidate_audio_files(
    project_path: &Path,
    cache: &mut ExportMatcherCache,
) -> Vec<(usize, PathBuf)> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut seen_dirs = HashSet::new();
    let mut push_dir = |d: PathBuf| {
        if d.is_dir() {
            let k = path_key(&d);
            if seen_dirs.insert(k) {
                dirs.push(d);
            }
        }
    };

    if let Some(parent) = project_path.parent() {
        push_dir(parent.to_path_buf());
        for sub in cache.export_subdirs(parent, false) {
            push_dir(sub);
        }
        // Check grandparent layout (e.g. `2026/FLP/beat.flp` <-> `2026/beat.mp3` or `2026/MP3/`)
        if let Some(grand) = parent.parent() {
            push_dir(grand.to_path_buf());
            for sub in cache.export_subdirs(grand, true) {
                push_dir(sub);
            }
        }
    }

    let mut out = Vec::new();
    for dir in dirs {
        out.extend(cache.dir_audio_files(&dir));
    }
    out
}

/// Strips trailing export tags (`_master`, `- final`, `(v2)`, `140bpm`, etc.) for stem comparison.
fn normalize_stem(stem: &str) -> String {
    let lower = stem.to_ascii_lowercase();
    let mut cleaned = String::with_capacity(lower.len());
    for ch in lower.chars() {
        if ch.is_ascii_alphanumeric() {
            cleaned.push(ch);
        } else {
            cleaned.push(' ');
        }
    }
    let noise = [
        "master", "mastered", "final", "mix", "mixed", "bounce", "render", "export", "prod",
        "demo", "rough", "unmastered", "tagged", "untagged", "mp3", "wav", "beat",
    ];
    let tokens: Vec<&str> = cleaned
        .split_whitespace()
        .filter(|t| {
            if noise.contains(t) {
                return false;
            }
            if t.starts_with('v') && t[1..].bytes().all(|b| b.is_ascii_digit()) && t.len() <= 3 {
                return false;
            }
            if t.ends_with("bpm") && t[..t.len() - 3].bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            true
        })
        .collect();
    tokens.join(" ")
}

fn parse_bpm_token(stem: &str) -> Option<f64> {
    let lower = stem.to_ascii_lowercase();
    for tok in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if let Some(num) = tok.strip_suffix("bpm")
            && let Ok(v) = num.parse::<f64>()
            && (55.0..=220.0).contains(&v)
        {
            return Some(v);
        }
        if tok.len() == 3
            && tok.bytes().all(|b| b.is_ascii_digit())
            && let Ok(v) = tok.parse::<f64>()
            && (65.0..=200.0).contains(&v)
        {
            return Some(v);
        }
    }
    None
}

fn parse_key_token(stem: &str) -> Option<String> {
    let tokens: Vec<&str> = stem.split([' ', '_', '-', '(', ')', '[', ']']).filter(|t| !t.is_empty()).collect();
    for (i, tok) in tokens.iter().enumerate() {
        if let Some(k) = normalize_key_str(tok) {
            return Some(k);
        }
        if i + 1 < tokens.len() {
            let joined = format!("{} {}", tok, tokens[i + 1]);
            if let Some(k) = normalize_key_str(&joined) {
                return Some(k);
            }
        }
    }
    None
}

fn bpm_matches_strict(want: f64, got: f64) -> bool {
    (want - got).abs() <= 1.5
}

fn bpm_matches_half_double(want: f64, got: f64) -> bool {
    (want - got * 2.0).abs() <= 1.8 || (want * 2.0 - got).abs() <= 1.8
}

fn normalize_key_str(s: &str) -> Option<String> {
    let s = s.trim();
    let mut chars = s.chars();
    let note = chars.next()?.to_ascii_uppercase();
    if !('A'..='G').contains(&note) {
        return None;
    }
    let rest = chars.as_str();
    let (acc, mode_raw) = if let Some(r) = rest.strip_prefix(['#', '♯']) {
        ("#", r)
    } else if let Some(r) = rest.strip_prefix(['b', '♭']) {
        ("b", r)
    } else {
        ("", rest)
    };
    let mode = match mode_raw.trim().to_ascii_lowercase().as_str() {
        "m" | "min" | "minor" => "minor",
        "maj" | "major" => "major",
        _ => return None,
    };
    Some(format!("{note}{acc} {mode}"))
}

fn key_to_pitch_mode(s: &str) -> Option<(usize, bool)> {
    let s = s.trim();
    let mut chars = s.chars();
    let letter = chars.next()?.to_ascii_uppercase();
    let mut pc: i32 = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let mut rest = chars.as_str();
    if let Some(r) = rest.strip_prefix(['#', '♯']) {
        pc += 1;
        rest = r;
    } else if let Some(r) = rest.strip_prefix(['b', '♭']) {
        pc -= 1;
        rest = r;
    }
    let m = rest.trim().to_ascii_lowercase();
    let is_minor = if m == "m" || m.starts_with("min") {
        true
    } else if m.is_empty() || m.starts_with("maj") {
        false
    } else {
        return None;
    };
    Some((pc.rem_euclid(12) as usize, is_minor))
}

fn key_matches(a: &str, b: &str) -> bool {
    let (Some((pa, ma)), Some((pb, mb))) = (key_to_pitch_mode(a), key_to_pitch_mode(b)) else {
        return false;
    };
    if pa == pb && ma == mb {
        return true;
    }
    // Accept relative major/minor (e.g. A minor <-> C major)
    (ma && !mb && (pa + 3) % 12 == pb) || (!ma && mb && (pa + 9) % 12 == pb)
}

/// Decodes up to 45 seconds of `path` and detects BPM + Key using pure-Rust DSP
/// (onset-autocorrelation BPM + chromagram Krumhansl-Schmuckler key, matching OpenSound).
pub fn analyze_audio_file(path: &Path) -> AudioAnalysis {
    let mut mono: Vec<f32> = Vec::new();
    let mut sample_rate: Option<u32> = None;

    let _ = audio_file::decode(path, |spec, samples| {
        if sample_rate.is_none() {
            sample_rate = Some(spec.rate);
        }
        let ch = usize::from(spec.channels).max(1);
        let max_frames = (f64::from(spec.rate) * MAX_ANALYSIS_SECONDS) as usize;
        if ch == 1 {
            for &s in samples {
                if mono.len() >= max_frames {
                    return ControlFlow::Break(());
                }
                mono.push(if s.is_finite() { s } else { 0.0 });
            }
        } else {
            for frame in samples.chunks_exact(ch) {
                if mono.len() >= max_frames {
                    return ControlFlow::Break(());
                }
                let sum: f32 = frame.iter().copied().filter(|x| x.is_finite()).sum();
                mono.push(sum / ch as f32);
            }
        }
        ControlFlow::Continue(())
    });

    let Some(sr) = sample_rate else {
        return AudioAnalysis::default();
    };
    analyze_mono(&mono, sr)
}

pub fn analyze_mono(samples: &[f32], sample_rate: u32) -> AudioAnalysis {
    if samples.is_empty() || sample_rate < 8_000 {
        return AudioAnalysis::default();
    }
    let decim = (sample_rate / 22_050).max(1) as usize;
    let (mono, eff_sr) = if decim > 1 {
        let inv = 1.0 / decim as f32;
        let out: Vec<f32> =
            samples.chunks_exact(decim).map(|c| c.iter().sum::<f32>() * inv).collect();
        (out, f64::from(sample_rate) / decim as f64)
    } else {
        (samples.to_vec(), f64::from(sample_rate))
    };
    AudioAnalysis {
        bpm: detect_bpm_internal(&mono, eff_sr),
        key: detect_key_internal(&mono, eff_sr),
    }
}

fn detect_bpm_internal(mono: &[f32], sr: f64) -> Option<f64> {
    const WIN: usize = 1024;
    const HOP: usize = 512;
    if mono.len() < WIN * 4 {
        return None;
    }

    let n_frames = (mono.len() - WIN) / HOP + 1;
    let hann: Vec<f32> =
        (0..WIN).map(|i| (0.5 * (1.0 - (2.0 * PI * i as f64 / (WIN - 1) as f64).cos())) as f32).collect();

    let mut log_energy = Vec::with_capacity(n_frames);
    let mut max_rms = 0.0f64;
    for f in 0..n_frames {
        let start = f * HOP;
        let mut sq = 0.0f64;
        for i in 0..WIN {
            let v = f64::from(mono[start + i] * hann[i]);
            sq += v * v;
        }
        let rms = (sq / WIN as f64).sqrt();
        max_rms = max_rms.max(rms);
        log_energy.push(rms);
    }
    if max_rms < 1e-5 {
        return None;
    }
    let inv_max = 1.0 / max_rms;
    for e in &mut log_energy {
        *e = (1.0 + 18.0 * (*e * inv_max)).ln();
    }

    let mut raw_onset = vec![0.0f64; n_frames];
    for i in 1..n_frames {
        raw_onset[i] = (log_energy[i] - log_energy[i - 1]).max(0.0);
    }

    const RADIUS: usize = 8;
    let mut onset = vec![0.0f64; n_frames];
    let mut onset_energy = 0.0f64;
    for i in 0..n_frames {
        let lo = i.saturating_sub(RADIUS);
        let hi = (i + RADIUS + 1).min(n_frames);
        let mean = raw_onset[lo..hi].iter().sum::<f64>() / (hi - lo) as f64;
        let v = (raw_onset[i] - mean * 0.85).max(0.0);
        onset[i] = v;
        onset_energy += v * v;
    }
    if onset_energy < 1e-7 {
        return None;
    }

    let frame_rate = sr / HOP as f64;
    let min_lag = ((60.0 * frame_rate) / 190.0).floor().max(2.0) as usize;
    let max_lag = ((60.0 * frame_rate) / 60.0).ceil() as usize;
    if max_lag + 2 >= n_frames {
        return None;
    }

    let acf_len = (max_lag * 3 + 2).min(n_frames - 1);
    let mut acf = vec![0.0f64; acf_len + 1];
    for lag in min_lag..=acf_len {
        let count = n_frames - lag;
        if count < 8 {
            break;
        }
        let mut sum = 0.0f64;
        for i in 0..count {
            sum += onset[i] * onset[i + lag];
        }
        acf[lag] = sum / count as f64;
    }

    let mut best_lag = min_lag;
    let mut best_score = -1.0f64;
    for lag in min_lag..=max_lag {
        let mut comb = acf[lag];
        if lag * 2 <= acf_len {
            comb += 0.5 * acf[lag * 2];
        }
        if lag * 3 <= acf_len {
            comb += 0.25 * acf[lag * 3];
        }
        let cand_bpm = (60.0 * frame_rate) / lag as f64;
        let prior = (-(cand_bpm - 122.0).powi(2) / (2.0 * 42.0_f64.powi(2))).exp();
        let score = comb * (0.72 + 0.28 * prior);
        if score > best_score {
            best_score = score;
            best_lag = lag;
        }
    }

    let mut refined = best_lag as f64;
    if best_lag > min_lag && best_lag < max_lag {
        let y0 = acf[best_lag - 1];
        let y1 = acf[best_lag];
        let y2 = acf[best_lag + 1];
        let denom = y0 - 2.0 * y1 + y2;
        if denom.abs() > 1e-12 {
            refined += (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5);
        }
    }

    let mut bpm = (60.0 * frame_rate) / refined;
    if !(50.0..=220.0).contains(&bpm) {
        return None;
    }
    while bpm < 75.0 {
        bpm *= 2.0;
    }
    while bpm > 175.0 {
        bpm *= 0.5;
    }
    Some(bpm.round())
}

fn detect_key_internal(mono: &[f32], sr: f64) -> Option<String> {
    const WIN: usize = 2048;
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    if mono.len() < WIN * 2 {
        return None;
    }

    let max_windows = 36usize;
    let total_possible = mono.len() / WIN;
    let hop_windows = (total_possible / max_windows).max(1);
    let hann: Vec<f64> =
        (0..WIN).map(|i| 0.5 * (1.0 - (2.0 * PI * i as f64 / (WIN - 1) as f64).cos())).collect();

    // Goertzel coefficients for MIDI pitches 48 (C3) ..= 83 (B5)
    let coeffs: Vec<(usize, f64)> = (48..=83)
        .map(|midi| {
            let freq = 440.0 * 2.0_f64.powf((f64::from(midi) - 69.0) / 12.0);
            let w = 2.0 * PI * freq / sr;
            ((midi % 12) as usize, 2.0 * w.cos())
        })
        .collect();

    let mut chroma = [0.0f64; 12];
    let mut win_idx = 0usize;
    while win_idx * WIN + WIN <= mono.len() {
        let start = win_idx * WIN;
        let frame = &mono[start..start + WIN];
        for &(pc, coeff) in &coeffs {
            let (mut s1, mut s2) = (0.0f64, 0.0f64);
            for i in 0..WIN {
                let s0 = f64::from(frame[i]) * hann[i] + coeff * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let power = (s1 * s1 + s2 * s2 - coeff * s1 * s2).max(0.0);
            chroma[pc] += power.sqrt();
        }
        win_idx += hop_windows;
    }

    let (root, minor) = super::flp_parser::key_of_pitches(&chroma)?;
    Some(format!("{} {}", NAMES[root], if minor { "minor" } else { "major" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_stems_and_matches_bpm_key() {
        assert_eq!(normalize_stem("Dark_Trap_Final_Master_v2"), "dark trap");
        assert_eq!(normalize_stem("Midnight 140bpm (Mix)"), "midnight");
        assert!(bpm_matches_strict(140.0, 141.5));
        assert!(!bpm_matches_strict(140.0, 142.0));
        assert!(bpm_matches_half_double(140.0, 70.0));
        assert!(!bpm_matches_strict(140.0, 118.0));
        assert!(key_matches("A minor", "C major"));
        assert!(key_matches("C# min", "C# minor"));
        assert!(!key_matches("C major", "F# major"));
        assert!(is_generic_stem("beat"));
        assert!(!is_generic_stem("midnight"));
    }

    #[test]
    fn finds_exact_and_parent_folder_exports() {
        let dir = tempfile::tempdir().unwrap();
        let flp_dir = dir.path().join("FLP");
        std::fs::create_dir_all(&flp_dir).unwrap();
        let flp = flp_dir.join("Midnight.flp");
        std::fs::write(&flp, b"FLhd").unwrap();
        let mp3 = dir.path().join("Midnight_Master.mp3");
        std::fs::write(&mp3, b"ID3").unwrap();
        assert_eq!(find_matching_export(&flp, Some(140.0), Some("A minor"), Some(120.0)), Some(mp3));
    }

    #[test]
    fn rejects_generic_parent_stem_and_short_oneshot() {
        let dir = tempfile::tempdir().unwrap();
        let flp = dir.path().join("Song.flp");
        std::fs::write(&flp, b"FLhd").unwrap();
        let wav = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.wav");
        std::fs::copy(&wav, dir.path().join("unrelated_kick.wav")).unwrap();
        assert_eq!(find_matching_export(&flp, Some(140.0), Some("A minor"), Some(120.0)), None);

        // Generic single-word stem like "beat.flp" must not match "beat_master.mp3" in parent dir.
        let flp_dir = dir.path().join("FLP");
        std::fs::create_dir_all(&flp_dir).unwrap();
        let generic = flp_dir.join("beat.flp");
        std::fs::write(&generic, b"FLhd").unwrap();
        std::fs::write(dir.path().join("beat_master.mp3"), b"ID3").unwrap();
        assert_eq!(find_matching_export(&generic, Some(140.0), None, Some(120.0)), None);
    }
}
