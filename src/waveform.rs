//! Fast asynchronous audio waveform peak extractor & monochrome renderer.
//!
//! Uses a zero-overhead native RIFF/WAVE reader (PCM 8/16/24/32-bit, IEEE float,
//! and `WAVE_FORMAT_EXTENSIBLE`) for instant `.wav` peak extraction, with automatic
//! fallback to `rodio::Decoder` for `.mp3`/`.ogg`/`.flac`/compressed formats.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use egui::{Color32, CornerRadius, Painter, Pos2, Rect, Stroke, Vec2};
use rodio::{Decoder, Source};

pub const WAVEFORM_BARS: usize = 44;

/// Max frames sampled per file (~15 s at 48 kHz) so huge stems never stall extraction.
const MAX_ANALYZED_FRAMES: usize = 720_000;

#[derive(Debug, Clone)]
pub struct WaveformData {
    /// Normalized bar heights in `0..=255` across `WAVEFORM_BARS` time buckets.
    pub peaks: [u8; WAVEFORM_BARS],
    /// Approximate duration in seconds (for smooth live playhead sync).
    pub duration_secs: f32,
}

#[derive(Debug, Clone)]
pub enum WaveformState {
    Loading,
    Ready(WaveformData),
    Failed,
}

struct WaveformReq {
    key: String,
    path: PathBuf,
    ctx: egui::Context,
}

pub struct WaveformCache {
    entries: Arc<Mutex<HashMap<String, WaveformState>>>,
    tx: mpsc::Sender<WaveformReq>,
}

impl WaveformCache {
    pub fn new() -> Self {
        let entries = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = mpsc::channel::<WaveformReq>();
        let entries_bg = Arc::clone(&entries);

        thread::Builder::new()
            .name("essentialkit-wf".to_string())
            .spawn(move || waveform_worker_loop(rx, entries_bg))
            .ok();

        Self { entries, tx }
    }

    /// Clear cached entries (e.g. if user rescans from scratch).
    #[allow(dead_code)]
    pub fn clear(&self) {
        if let Ok(mut map) = self.entries.lock() {
            map.clear();
        }
    }

    /// Look up waveform data for `key`; queues background extraction on first miss.
    pub fn get_or_request(
        &self,
        key: &str,
        path: &Path,
        ctx: &egui::Context,
    ) -> WaveformState {
        let mut map = match self.entries.lock() {
            Ok(g) => g,
            Err(_) => return WaveformState::Failed,
        };
        if let Some(existing) = map.get(key) {
            return existing.clone();
        }
        map.insert(key.to_string(), WaveformState::Loading);
        drop(map);

        let _ = self.tx.send(WaveformReq {
            key: key.to_string(),
            path: path.to_path_buf(),
            ctx: ctx.clone(),
        });
        WaveformState::Loading
    }

    /// Read already-cached waveform data without queuing extraction.
    #[allow(dead_code)]
    pub fn get_ready(&self, key: &str) -> Option<WaveformData> {
        let map = self.entries.lock().ok()?;
        match map.get(key) {
            Some(WaveformState::Ready(wf)) => Some(wf.clone()),
            _ => None,
        }
    }
}

fn waveform_worker_loop(
    rx: mpsc::Receiver<WaveformReq>,
    entries: Arc<Mutex<HashMap<String, WaveformState>>>,
) {
    let mut seen_batch = HashSet::new();
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        // Drain any immediately queued requests so we repaint once per batch (zero flicker).
        while batch.len() < 16 {
            match rx.try_recv() {
                Ok(req) => batch.push(req),
                Err(_) => break,
            }
        }

        seen_batch.clear();
        let mut notify_ctx: Option<egui::Context> = None;

        for req in batch {
            if !seen_batch.insert(req.key.clone()) {
                continue;
            }
            notify_ctx = Some(req.ctx);
            let result = match extract_waveform(&req.path) {
                Some(wf) => WaveformState::Ready(wf),
                None => WaveformState::Failed,
            };
            if let Ok(mut map) = entries.lock() {
                map.insert(req.key, result);
            }
        }

        if let Some(ctx) = notify_ctx {
            ctx.request_repaint();
        }
    }
}

/// Extract normalized symmetric waveform peaks + duration from an audio file.
pub fn extract_waveform(path: &Path) -> Option<WaveformData> {
    if let Some(wf) = extract_wav_fast(path) {
        return Some(wf);
    }
    extract_via_rodio(path)
}

/// Fast native RIFF/WAVE peak extractor supporting PCM (8/16/24/32-bit), IEEE float (32/64-bit),
/// and `WAVE_FORMAT_EXTENSIBLE` (very common for FL Studio 24-bit/32-bit drum samples).
fn extract_wav_fast(path: &Path) -> Option<WaveformData> {
    let data = std::fs::read(path).ok()?;
    if data.len() < 44 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return None;
    }

    let mut pos = 12usize;
    let mut audio_format: u16 = 0;
    let mut channels: u16 = 0;
    let mut sample_rate: u32 = 0;
    let mut bits_per_sample: u16 = 0;
    let mut pcm_slice: Option<&[u8]> = None;

    while pos + 8 <= data.len() {
        let chunk_id = &data[pos..pos + 4];
        let chunk_len = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().ok()?) as usize;
        let payload_start = pos + 8;
        let payload_end = payload_start.saturating_add(chunk_len).min(data.len());
        let payload = &data[payload_start..payload_end];

        if chunk_id == b"fmt " && payload.len() >= 16 {
            let mut fmt_tag = u16::from_le_bytes([payload[0], payload[1]]);
            channels = u16::from_le_bytes([payload[2], payload[3]]);
            sample_rate = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
            bits_per_sample = u16::from_le_bytes([payload[14], payload[15]]);

            // WAVE_FORMAT_EXTENSIBLE (0xFFFE): subformat GUID starts at byte 24 (first u16 = 1 PCM / 3 Float)
            if fmt_tag == 0xFFFE && payload.len() >= 26 {
                fmt_tag = u16::from_le_bytes([payload[24], payload[25]]);
            }
            audio_format = fmt_tag;
        } else if chunk_id == b"data" {
            pcm_slice = Some(payload);
            if audio_format != 0 {
                break;
            }
        }

        // RIFF chunks are word-aligned (padded to even byte boundary)
        let advance = chunk_len.saturating_add(chunk_len & 1);
        pos = payload_start.saturating_add(advance);
    }

    let raw = pcm_slice?;
    if channels == 0 || sample_rate == 0 {
        return None;
    }

    let bytes_per_sample = (bits_per_sample / 8) as usize;
    if bytes_per_sample == 0 {
        return None;
    }
    let frame_stride = bytes_per_sample.checked_mul(channels as usize)?;
    if frame_stride == 0 {
        return None;
    }

    let total_frames = raw.len() / frame_stride;
    if total_frames == 0 {
        return None;
    }

    let duration_secs = total_frames as f32 / sample_rate as f32;
    let analyze_frames = total_frames.min(MAX_ANALYZED_FRAMES);
    let step = (analyze_frames / (WAVEFORM_BARS * 96)).max(1);

    let mut bucket_peaks = [0.0f32; WAVEFORM_BARS];

    let read_sample_abs = |chunk: &[u8]| -> Option<f32> {
        match (audio_format, bits_per_sample) {
            (1, 8) => Some(((chunk[0] as f32 - 128.0) / 128.0).abs()),
            (1, 16) => {
                let s = i16::from_le_bytes([chunk[0], chunk[1]]) as f32;
                Some((s / 32768.0).abs())
            }
            (1, 24) => {
                let raw24 = ((chunk[0] as i32)
                    | ((chunk[1] as i32) << 8)
                    | ((chunk[2] as i32) << 16))
                    << 8;
                let s = (raw24 >> 8) as f32;
                Some((s / 8_388_608.0).abs())
            }
            (1, 32) => {
                let s = i32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) as f32;
                Some((s / 2_147_483_648.0).abs())
            }
            (3, 32) => {
                let v = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                Some(if v.is_finite() { v.abs().min(4.0) } else { 0.0 })
            }
            (3, 64) => {
                let v = f64::from_le_bytes([
                    chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
                ]);
                Some(if v.is_finite() {
                    (v.abs().min(4.0)) as f32
                } else {
                    0.0
                })
            }
            _ => None,
        }
    };

    // Validate format is supported before looping
    read_sample_abs(&raw[..bytes_per_sample])?;

    let ch_count = channels as usize;
    let mut frame_idx = 0usize;
    while frame_idx < analyze_frames {
        let bucket = (frame_idx * WAVEFORM_BARS) / analyze_frames;
        let base = frame_idx * frame_stride;
        let mut frame_max = 0.0f32;
        for c in 0..ch_count {
            let off = base + c * bytes_per_sample;
            if let Some(v) = read_sample_abs(&raw[off..off + bytes_per_sample])
                && v > frame_max
            {
                frame_max = v;
            }
        }
        if frame_max > bucket_peaks[bucket] {
            bucket_peaks[bucket] = frame_max;
        }
        frame_idx += step;
    }

    Some(finalize_peaks(&bucket_peaks, duration_secs))
}

/// General fallback extractor via `rodio::Decoder` (handles MP3, OGG, FLAC, AIFF, compressed WAV).
fn extract_via_rodio(path: &Path) -> Option<WaveformData> {
    let file = File::open(path).ok()?;
    let decoder = Decoder::new(BufReader::new(file)).ok()?;
    let channels = decoder.channels().max(1) as usize;
    let sample_rate = decoder.sample_rate().max(1) as f32;
    let est_duration = decoder.total_duration().map(|d| d.as_secs_f32());

    let max_samples = MAX_ANALYZED_FRAMES.saturating_mul(channels);
    let mut samples: Vec<f32> = Vec::with_capacity(65_536);

    for (idx, s) in decoder.convert_samples::<f32>().enumerate() {
        if idx >= max_samples {
            break;
        }
        samples.push(s.abs());
    }

    let total_frames = samples.len() / channels;
    if total_frames == 0 {
        return None;
    }

    let duration_secs = est_duration.unwrap_or_else(|| total_frames as f32 / sample_rate);
    let mut bucket_peaks = [0.0f32; WAVEFORM_BARS];
    let step = (total_frames / (WAVEFORM_BARS * 96)).max(1);

    let mut frame_idx = 0usize;
    while frame_idx < total_frames {
        let bucket = (frame_idx * WAVEFORM_BARS) / total_frames;
        let base = frame_idx * channels;
        let mut frame_max = 0.0f32;
        for c in 0..channels {
            let v = samples[base + c];
            if v > frame_max {
                frame_max = v;
            }
        }
        if frame_max > bucket_peaks[bucket] {
            bucket_peaks[bucket] = frame_max;
        }
        frame_idx += step;
    }

    Some(finalize_peaks(&bucket_peaks, duration_secs))
}

fn finalize_peaks(raw: &[f32; WAVEFORM_BARS], duration_secs: f32) -> WaveformData {
    let max_peak = raw.iter().copied().fold(0.0f32, f32::max);
    let mut peaks = [0u8; WAVEFORM_BARS];
    if max_peak > 1e-6 {
        for (dst, &v) in peaks.iter_mut().zip(raw.iter()) {
            let norm = (v / max_peak).clamp(0.0, 1.0);
            // Gentle perceptual curve keeps punchy attacks & soft 808/hi-hat tails both legible
            let shaped = norm.powf(0.72);
            *dst = (shaped * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    WaveformData {
        peaks,
        duration_secs: duration_secs.max(0.02),
    }
}

/// Render a crisp monochrome Apple/DAW-style centered bar waveform with optional live playhead.
pub fn paint_waveform(
    painter: &Painter,
    rect: Rect,
    state: Option<&WaveformState>,
    bar_color: Color32,
    played_color: Color32,
    baseline_color: Color32,
    progress: Option<f32>,
) {
    if rect.width() < 16.0 || rect.height() < 6.0 {
        return;
    }

    let cy = rect.center().y;

    let Some(WaveformState::Ready(wf)) = state else {
        // Subtle monochrome center hairline while loading or when sample is missing
        painter.line_segment(
            [Pos2::new(rect.left() + 2.0, cy), Pos2::new(rect.right() - 2.0, cy)],
            Stroke::new(1.0, baseline_color),
        );
        return;
    };

    // Fit bar count gracefully to available pixel width (~2.5–3.5 px pitch)
    let bar_count = ((rect.width() / 2.8).floor() as usize).clamp(16, WAVEFORM_BARS);
    let pitch = rect.width() / bar_count as f32;
    let bar_w = (pitch * 0.58).clamp(1.2, 2.6);
    let max_half_h = (rect.height() * 0.46).max(2.0);
    let min_half_h = (max_half_h * 0.08).clamp(0.9, 1.5);
    let radius = CornerRadius::same((bar_w * 0.5).ceil() as u8);
    let prog = progress.map(|p| p.clamp(0.0, 1.0));

    for i in 0..bar_count {
        // Downsample 44 buckets smoothly into `bar_count` visual bars (max within range)
        let s0 = (i * WAVEFORM_BARS) / bar_count;
        let s1 = (((i + 1) * WAVEFORM_BARS) / bar_count).max(s0 + 1).min(WAVEFORM_BARS);
        let peak_u8 = wf.peaks[s0..s1].iter().copied().max().unwrap_or(0);
        let frac = peak_u8 as f32 / 255.0;
        let half_h = (min_half_h + frac * (max_half_h - min_half_h)).min(max_half_h);

        let cx = rect.left() + (i as f32 + 0.5) * pitch;
        let bar_rect = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(bar_w, half_h * 2.0));

        let bar_t = (i as f32 + 0.5) / bar_count as f32;
        let col = if let Some(p) = prog
            && bar_t <= p
        {
            played_color
        } else {
            bar_color
        };

        painter.rect_filled(bar_rect, radius, col);
    }

    if let Some(p) = prog {
        let px = rect.left() + p * rect.width();
        painter.line_segment(
            [
                Pos2::new(px, rect.top() + 1.0),
                Pos2::new(px, rect.bottom() - 1.0),
            ],
            Stroke::new(1.25, played_color),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_pcm16_wav(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_bytes = (samples.len() * 2) as u32;
        let mut out = Vec::with_capacity(44 + data_bytes as usize);
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
        out.extend_from_slice(b"WAVE");
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // Mono
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_bytes.to_le_bytes());
        for &s in samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    #[test]
    fn fast_wav_extractor_captures_transient_envelope() {
        let dir = std::env::temp_dir().join("essentialkit_wf_test");
        let _ = std::fs::create_dir_all(&dir);
        let wav_path = dir.join("kick_env.wav");

        // Decaying drum hit (~0.25 s at 44.1 kHz): loud at start, quiet at tail
        let n = 11_025usize;
        let mut samples = Vec::with_capacity(n);
        for i in 0..n {
            let env = 1.0 - (i as f32 / n as f32);
            let s = ((i as f32 * 0.12).sin() * env * 30_000.0) as i16;
            samples.push(s);
        }
        std::fs::write(&wav_path, make_pcm16_wav(44_100, &samples)).unwrap();

        let wf = extract_wav_fast(&wav_path).expect("should parse PCM16 WAV");
        let _ = std::fs::remove_file(&wav_path);

        assert!((wf.duration_secs - 0.25).abs() < 0.01);
        assert!(wf.peaks[0] >= 240, "attack transient should peak near 255");
        assert!(
            wf.peaks[0] > wf.peaks[WAVEFORM_BARS - 1] + 100,
            "tail should decay significantly below attack"
        );
    }
}
