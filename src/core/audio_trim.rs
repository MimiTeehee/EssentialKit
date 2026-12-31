//! Makes shorter copies of samples.

use std::{
    io::{self, Write},
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::audio_file::{AudioSpec, Depth, ProbeError, decode, probe};

/// The part of a sample that is kept, in microseconds from the start of its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Trim {
    pub start: u64,
    /// Can be after the end of the file.
    pub end: u64,
}

impl Trim {
    /// The least that a trim leaves.
    pub const SHORTEST: u64 = 1000;

    pub fn up_to(length: u64) -> Self {
        Self { start: 0, end: length }
    }

    /// From seconds, with something left between them.
    pub fn from_seconds(start: f64, end: f64) -> Self {
        let micros = |seconds: f64| (seconds.max(0.0) * 1e6).round() as u64;
        let start = micros(start);
        Self { start, end: micros(end).max(start + Self::SHORTEST) }
    }

    pub fn start_seconds(self) -> f64 {
        self.start as f64 / 1e6
    }

    pub fn end_seconds(self) -> f64 {
        self.end as f64 / 1e6
    }
}

/// A trim in frames of one file, with the short fades that keep the cuts from
/// clicking. Playback and the written files both use it, so they sound the same.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frames {
    pub start: u64,
    /// Can be after the end of the file.
    pub end: u64,
    rate: u32,
}

impl Frames {
    pub fn new(trim: Trim, rate: u32) -> Self {
        let frame = |micros: u64| {
            ((u128::from(micros) * u128::from(rate) + 500_000) / 1_000_000) as u64
        };
        Self { start: frame(trim.start), end: frame(trim.end), rate }
    }

    /// The frame itself, or the first one if it was cut off.
    pub fn clamp(self, frame: u64) -> u64 {
        if (self.start..self.end).contains(&frame) { frame } else { self.start }
    }

    /// 5 ms, for the end. The start gets 1 ms, because a drum hit is all attack.
    pub fn longest_fade(self) -> u64 {
        u64::from(self.rate) / 200
    }

    /// How loud a frame inside the trim is. `length` is that of the file. While
    /// that isn't known, more than `longest_fade` frames after this one will do.
    pub fn gain(self, frame: u64, length: u64) -> f32 {
        let half = self.end.min(length).saturating_sub(self.start) / 2;
        let fade_in = if self.start > 0 { (u64::from(self.rate) / 1000).min(half) } else { 0 };
        let fade_out = if length > self.end { self.longest_fade().min(half) } else { 0 };
        let part = |at: u64, fade: u64| if at < fade { at as f32 / fade as f32 } else { 1.0 };
        part(frame.saturating_sub(self.start), fade_in)
            .min(part(self.end.saturating_sub(frame + 1), fade_out))
    }
}

#[derive(Debug, Error)]
pub enum TrimError {
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Read(#[from] ProbeError),
    #[error("the trim leaves nothing of it")]
    Empty,
    #[error("the part that is kept is larger than the 4 GB that a WAV file can have")]
    TooLarge,
    #[error("it changed while it was read")]
    Changed,
    #[error(transparent)]
    Write(io::Error),
}

type Result<T> = std::result::Result<T, TrimError>;

/// A WAV file of the part of a sample that its trim keeps.
// shortcut: loop points and other chunks are left out, carry them over when trimmed loops need them
#[derive(Debug)]
pub struct Wav {
    source: PathBuf,
    part: Frames,
    spec: AudioSpec,
    /// Of the source, in frames. Not counted further than one after the end of the part.
    length: u64,
    header: Vec<u8>,
}

impl Wav {
    /// Reads the source once to find out how much there is, which the header and
    /// the fades depend on. [`Self::write`] reads it again, so that even a long
    /// sample never has to be in memory as a whole.
    pub fn new(source: &Path, trim: Trim, cancel: &AtomicBool) -> Result<Self> {
        let mut found = None;
        let mut length = 0;
        decode(source, |spec, samples| {
            found = Some(spec);
            length += (samples.len() / usize::from(spec.channels)) as u64;
            if length > Frames::new(trim, spec.rate).end || cancel.load(Ordering::Relaxed) {
                return ControlFlow::Break(());
            }
            ControlFlow::Continue(())
        })?;
        if cancel.load(Ordering::Relaxed) {
            return Err(TrimError::Cancelled);
        }
        let spec = found.ok_or(TrimError::Empty)?;
        let part = Frames::new(trim, spec.rate);
        let frames = part.end.min(length).saturating_sub(part.start);
        if frames == 0 {
            return Err(TrimError::Empty);
        }
        let header = header(spec, frames).ok_or(TrimError::TooLarge)?;
        Ok(Self { source: source.to_path_buf(), part, spec, length, header })
    }

    fn frames(&self) -> u64 {
        self.part.end.min(self.length) - self.part.start
    }

    /// Of the whole file, in bytes.
    pub fn size(&self) -> u64 {
        let data = self.frames() * frame_bytes(self.spec);
        self.header.len() as u64 + data.next_multiple_of(2)
    }

    pub fn write(&self, to: &mut impl Write, cancel: &AtomicBool) -> Result<()> {
        to.write_all(&self.header).map_err(TrimError::Write)?;
        let Self { part, spec, length, .. } = *self;
        let mut frame = 0;
        let mut written = 0;
        let mut bytes = Vec::new();
        let mut result = Ok(());
        decode(&self.source, |now, samples| {
            if cancel.load(Ordering::Relaxed) {
                result = Err(TrimError::Cancelled);
                return ControlFlow::Break(());
            }
            if now != spec {
                return ControlFlow::Break(());
            }
            bytes.clear();
            for audio in samples.chunks_exact(spec.channels.into()) {
                if (part.start..part.end).contains(&frame) {
                    let gain = part.gain(frame, length);
                    audio.iter().for_each(|sample| put(&mut bytes, sample * gain, spec.depth));
                    written += 1;
                }
                frame += 1;
            }
            if let Err(error) = to.write_all(&bytes) {
                result = Err(TrimError::Write(error));
                return ControlFlow::Break(());
            }
            if frame >= part.end { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        })?;
        result?;
        if written != self.frames() {
            return Err(TrimError::Changed);
        }
        if (written * frame_bytes(spec)) % 2 == 1 {
            to.write_all(&[0]).map_err(TrimError::Write)?;
        }
        Ok(())
    }
}

/// About how large the WAV file will be, or why the source can't be read.
/// Decodes only the start of it.
pub fn estimate(source: &Path, trim: Trim) -> Result<u64> {
    let mut found = None;
    decode(source, |spec, _| {
        found = Some(spec);
        ControlFlow::Break(())
    })?;
    let spec = found.ok_or(TrimError::Empty)?;
    let length = probe(source)?.duration_ms.map_or(trim.end, |ms| ms.saturating_mul(1000));
    let part = Frames::new(Trim { end: trim.end.min(length), ..trim }, spec.rate);
    Ok(part.end.saturating_sub(part.start).saturating_mul(frame_bytes(spec)))
}

fn frame_bytes(spec: AudioSpec) -> u64 {
    let sample = match spec.depth {
        Depth::Int16 => 2,
        Depth::Int24 => 3,
        Depth::Float32 => 4,
    };
    u64::from(spec.channels) * sample
}

fn put(bytes: &mut Vec<u8>, sample: f32, depth: Depth) {
    // Integers come back exactly, because they were divided by the same number.
    let whole = |most: f32| (sample * most).round().clamp(-most, most - 1.0) as i32;
    match depth {
        Depth::Int16 => bytes.extend((whole(32_768.0) as i16).to_le_bytes()),
        Depth::Int24 => bytes.extend(&whole(8_388_608.0).to_le_bytes()[..3]),
        // Damaged files can hold values that are not numbers.
        Depth::Float32 => {
            bytes.extend(if sample.is_finite() { sample } else { 0.0 }.to_le_bytes());
        }
    }
}

/// Everything before the audio. `None` if the sizes don't fit in a WAV file.
fn header(spec: AudioSpec, frames: u64) -> Option<Vec<u8>> {
    const EXTENSIBLE: u16 = 0xFFFE;
    let AudioSpec { rate, channels, depth } = spec;
    let kind: u16 = if depth == Depth::Float32 { 3 } else { 1 };
    let block = u16::try_from(frame_bytes(spec)).ok()?;
    let bits = block / channels * 8;
    let data = frames.checked_mul(block.into())?;

    let mut format = Vec::new();
    format.extend(if channels > 2 { EXTENSIBLE } else { kind }.to_le_bytes());
    format.extend(channels.to_le_bytes());
    format.extend(rate.to_le_bytes());
    format.extend(rate.checked_mul(block.into())?.to_le_bytes());
    format.extend(block.to_le_bytes());
    format.extend(bits.to_le_bytes());
    if channels > 2 {
        format.extend(22_u16.to_le_bytes());
        format.extend(bits.to_le_bytes());
        // Which speakers they are for is not known here.
        format.extend(0_u32.to_le_bytes());
        format.extend(kind.to_le_bytes());
        format.extend([0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71]);
    } else if depth == Depth::Float32 {
        format.extend(0_u16.to_le_bytes());
    }

    let mut inside = b"WAVEfmt ".to_vec();
    inside.extend((format.len() as u32).to_le_bytes());
    inside.extend(format);
    if depth == Depth::Float32 {
        inside.extend(b"fact\x04\0\0\0");
        inside.extend(u32::try_from(frames).ok()?.to_le_bytes());
    }
    inside.extend(b"data");
    inside.extend(u32::try_from(data).ok()?.to_le_bytes());
    let size = u32::try_from(inside.len() as u64 + data.next_multiple_of(2)).ok()?;
    Some([b"RIFF", &size.to_le_bytes()[..], &inside].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    static NEVER: AtomicBool = AtomicBool::new(false);
    const RATE: u32 = 48_000;

    fn spec(channels: u16, depth: Depth) -> AudioSpec {
        AudioSpec { rate: RATE, channels, depth }
    }

    /// A file with these bytes of audio, and something behind them.
    fn file(folder: &Path, spec: AudioSpec, data: &[u8]) -> PathBuf {
        let path = folder.join("source.wav");
        let frames = data.len() as u64 / frame_bytes(spec);
        let mut bytes = header(spec, frames).unwrap();
        bytes.extend(data);
        bytes.resize(bytes.len().next_multiple_of(2), 0);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// From frame to frame.
    fn trim(start: u64, end: u64) -> Trim {
        let micros = |frame: u64| (frame * 1_000_000).div_ceil(RATE.into());
        Trim { start: micros(start), end: micros(end) }
    }

    fn make(source: &Path, trim: Trim) -> Result<Vec<u8>> {
        let wav = Wav::new(source, trim, &NEVER)?;
        let mut bytes = Vec::new();
        wav.write(&mut bytes, &NEVER)?;
        assert_eq!(bytes.len() as u64, wav.size());
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize, bytes.len() - 8);
        Ok(bytes)
    }

    /// Without a pattern, so that a frame in the wrong place shows.
    fn noise(bytes: usize) -> Vec<u8> {
        let mut state = 7_u32;
        let mut next = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        (0..bytes).map(|_| next()).collect()
    }

    #[test]
    fn whole_numbers_stay_exact_between_the_fades() {
        let dir = tempfile::tempdir().unwrap();
        for depth in [Depth::Int16, Depth::Int24] {
            for channels in [1, 2, 3, 6] {
                let spec = spec(channels, depth);
                let block = frame_bytes(spec) as usize;
                let data = noise(20_000 * block);
                let source = file(dir.path(), spec, &data);
                // An odd number of frames, across several packets.
                let made = make(&source, trim(1_001, 15_002)).unwrap();
                let head = header(spec, 14_001).unwrap();
                assert_eq!(made[..head.len()], head);
                let audio = &made[head.len()..];
                assert_eq!(audio.len(), (14_001 * block).next_multiple_of(2));
                let (start, end) = (48 * block, (14_001 - 240) * block);
                assert!(audio[start..end] == data[1_001 * block..][start..end], "{spec:?}");
                assert!(audio[..block].iter().all(|byte| *byte == 0), "starts silent");
                assert!(audio[14_000 * block..].iter().all(|byte| *byte == 0), "ends silent");

                // Nothing was cut off on this side, so there is no fade.
                let made = make(&source, Trim { end: u64::MAX, ..trim(5_000, 0) }).unwrap();
                assert!(made.ends_with(&data[5_048 * block..]), "{spec:?}");
                let made = make(&source, trim(0, 5_000)).unwrap();
                let head = header(spec, 5_000).unwrap().len();
                assert!(made[head..][..4_760 * block] == data[..4_760 * block], "{spec:?}");
                let made = make(&source, trim(0, 20_000)).unwrap();
                assert!(made == std::fs::read(&source).unwrap(), "{spec:?}");
            }
        }
    }

    #[test]
    fn float_stays_float() {
        let dir = tempfile::tempdir().unwrap();
        let values: Vec<f32> = (0..4_000).map(|at| (at as f32 / 7.0).sin() * 1.5).collect();
        let data: Vec<u8> = values.iter().flat_map(|value| value.to_le_bytes()).collect();
        for channels in [1, 4] {
            let source = file(dir.path(), spec(channels, Depth::Float32), &data);
            let made = make(&source, Trim { end: u64::MAX, ..trim(10, 0) }).unwrap();
            assert!(made.ends_with(&data[(10 + 48) * 4 * usize::from(channels)..]));
            std::fs::write(&source, made).unwrap();
            let mut read = None;
            decode(&source, |spec, _| {
                read = Some(spec);
                ControlFlow::Break(())
            })
            .unwrap();
            assert_eq!(read, Some(spec(channels, Depth::Float32)));
        }
    }

    #[test]
    fn the_fades_are_straight_and_fit_in_tiny_parts() {
        let part = Frames { start: 100, end: 10_100, rate: RATE };
        assert_eq!(part.gain(100, 20_000), 0.0);
        assert_eq!(part.gain(124, 20_000), 0.5);
        assert_eq!((part.gain(148, 20_000), part.gain(9_859, 20_000)), (1.0, 1.0));
        assert_eq!(part.gain(9_979, 20_000), 0.5);
        assert_eq!((part.gain(10_099, 20_000), part.gain(10_099, 10_100)), (0.0, 1.0));
        let tiny = Frames { start: 100, end: 148, rate: RATE };
        let gains: Vec<f32> = (100..148).map(|frame| tiny.gain(frame, 1_000)).collect();
        assert_eq!((gains[0], gains[24], gains[47]), (0.0, 23.0 / 24.0, 0.0));
        assert_eq!(Frames { start: 5, end: 6, rate: RATE }.gain(5, 9), 1.0);
        assert_eq!(Frames::new(Trim::from_seconds(0.5, 1.0), 44_100).start, 22_050);
        assert_eq!(part.clamp(99), 100);
        assert_eq!((part.clamp(500), part.clamp(10_100)), (500, 100));
    }

    #[test]
    fn every_format_becomes_a_wav_that_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        for (name, depth) in [
            ("tone.wav", Depth::Int16),
            ("tone.aiff", Depth::Int16),
            ("tone.flac", Depth::Int16),
            ("tone.mp3", Depth::Int24),
            ("tone.ogg", Depth::Int24),
        ] {
            let source = Path::new("tests/fixtures").join(name);
            let trim = Trim::from_seconds(0.1, 0.3);
            let made = make(&source, trim).unwrap();
            let about = estimate(&source, trim).unwrap();
            assert!(about.abs_diff(made.len() as u64) < 100, "{name}: {about} {}", made.len());
            let path = dir.path().join("made.wav");
            std::fs::write(&path, made).unwrap();
            assert_eq!(probe(&path).unwrap().duration_ms, Some(200), "{name}");
            decode(&path, |spec, _| {
                assert_eq!(spec.depth, depth, "{name}");
                ControlFlow::Break(())
            })
            .unwrap();
        }
    }

    #[test]
    fn what_can_not_be_trimmed_says_why() {
        let tone = Path::new("tests/fixtures/tone.wav");
        let result = make(tone, Trim::from_seconds(5.0, 6.0));
        assert!(matches!(result, Err(TrimError::Empty)));
        assert!(matches!(make(tone, Trim::up_to(0)), Err(TrimError::Empty)));
        assert!(matches!(
            Wav::new(tone, Trim::up_to(1000), &AtomicBool::new(true)),
            Err(TrimError::Cancelled)
        ));
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.wav");
        std::fs::write(&bad, "not audio at all").unwrap();
        for path in [&bad, &dir.path().join("gone.wav")] {
            assert!(matches!(make(path, Trim::up_to(1000)), Err(TrimError::Read(_))));
            assert!(estimate(path, Trim::up_to(1000)).is_err());
        }
        assert!(header(spec(2, Depth::Int16), u64::from(u32::MAX) / 4 - 20).is_some());
        assert_eq!(header(spec(2, Depth::Int16), u64::from(u32::MAX) / 4), None);

        // Another file in the same place, between the two times that it's read.
        let path = dir.path().join("swapped.wav");
        std::fs::copy(tone, &path).unwrap();
        let wav = Wav::new(&path, Trim::from_seconds(0.1, 0.4), &NEVER).unwrap();
        file(dir.path(), spec(1, Depth::Int16), &[0; 200]);
        std::fs::copy(dir.path().join("source.wav"), &path).unwrap();
        assert!(matches!(wav.write(&mut Vec::new(), &NEVER), Err(TrimError::Changed)));
    }
}
