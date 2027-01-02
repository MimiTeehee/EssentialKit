//! Plays one sample at a time on the system's default output.
//!
//! A thread of its own opens the device and decodes the file into memory.
//! Playing starts as soon as the first part is there. The sound card reads from
//! a [`Voice`], which the GUI controls through atomics, so neither ever waits
//! for the other.

use std::{
    error::Error,
    io,
    num::NonZero,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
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
    audio_file::{self, AudioSpec},
    audio_trim::{Frames, Trim},
};

const CHUNK_FRAMES: usize = 8192;
/// The most audio kept in memory: 45 minutes of CD-quality stereo, 900 MB. Far
/// more than any drumkit sample.
const MAX_SAMPLES: usize = 45 * 60 * 44_100 * 2;
/// The device is given back after this long without sound. Opening it again
/// also picks up a new default output, such as headphones.
const IDLE: Duration = Duration::from_secs(30);
/// Outputs swallow the first moments after they were opened, which would take the
/// attack off a drum hit. So they get this much silence first.
const LEAD_IN: Duration = Duration::from_millis(200);
/// Pausing and volume changes take this long, so they don't click.
const RAMP_SECONDS: f32 = 0.005;
const MAX_MOVES: u32 = 4;
const NO_SEEK: u64 = u64::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Stopped,
    /// Opening the device or the file.
    Loading,
    Playing,
    Paused,
}

/// Where the sound goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// The default output of the system.
    System,
    /// Nowhere, but at the same speed. For tests, which run on computers
    /// without a sound card and should not make noise on others.
    Silent,
}

/// Decoded audio that can be read while it still grows.
#[derive(Default)]
struct Clip {
    spec: OnceLock<AudioSpec>,
    /// Each has [`CHUNK_FRAMES`] frames, except for the last.
    chunks: RwLock<Vec<Arc<[f32]>>>,
    frames: AtomicU64,
    complete: AtomicBool,
}

impl Clip {
    fn push(&self, chunk: &[f32], channels: usize) {
        let frames = (chunk.len() / channels) as u64;
        self.chunks.write().unwrap_or_else(PoisonError::into_inner).push(chunk.into());
        self.frames.fetch_add(frames, Ordering::Release);
    }
}

/// One playing of one file.
struct Voice {
    clip: Clip,
    playing: AtomicBool,
    /// Not wanted any more. Stops decoding and playing.
    cancelled: AtomicBool,
    /// Played to its end, or failed.
    ended: AtomicBool,
    /// In frames.
    position: AtomicU64,
    seek: AtomicU64,
    /// Where to begin, in seconds, until the rate is known.
    start: f64,
    /// The part of the file that is played.
    trim: Option<Trim>,
    /// How often it was taken to another device.
    moves: AtomicU32,
    /// Bits of an `f32`. Shared by all voices.
    gain: Arc<AtomicU32>,
    error: Mutex<Option<String>>,
}

impl Voice {
    fn part(&self, spec: AudioSpec) -> Option<Frames> {
        self.trim.map(|trim| Frames::new(trim, spec.rate))
    }

    /// The frame at a time in the file. What was cut off leads to the start.
    fn frame_at(&self, seconds: f64, spec: AudioSpec) -> u64 {
        let frame = (seconds.max(0.0) * f64::from(spec.rate)) as u64;
        self.part(spec).map_or(frame, |part| part.clamp(frame))
    }

    fn fail(&self, error: String) {
        tracing::warn!(error, "not played");
        *self.error.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
        self.ended.store(true, Ordering::Release);
    }
}

/// What the mixer reads from.
struct Reader {
    voice: Arc<Voice>,
    spec: AudioSpec,
    frame: u64,
    channel: usize,
    chunk: Option<(usize, Arc<[f32]>)>,
    gain: f32,
    step: f32,
    part: Option<Frames>,
    /// Of this frame, at the ends of `part`.
    fade: f32,
    /// Frames of silence before anything else.
    lead_in: u64,
    /// This frame is played, not silence.
    sounding: bool,
}

impl Reader {
    fn new(voice: Arc<Voice>, spec: AudioSpec, lead_in: Duration) -> Self {
        let lead_in = (lead_in.as_secs_f64() * f64::from(spec.rate)) as u64;
        // Full volume from the first sample: a drum hit is all attack.
        let gain = f32::from_bits(voice.gain.load(Ordering::Relaxed));
        let step = 1.0 / (RAMP_SECONDS * spec.rate as f32);
        let frame = voice.position.load(Ordering::Relaxed);
        let part = voice.part(spec);
        Self {
            voice,
            spec,
            frame,
            channel: 0,
            chunk: None,
            gain,
            step,
            part,
            fade: 1.0,
            lead_in,
            sounding: false,
        }
    }

    /// Prepares the next frame. Returns `false` at the end.
    fn advance(&mut self) -> bool {
        let voice = &self.voice;
        let cancelled = voice.cancelled.load(Ordering::Relaxed);
        let playing = voice.playing.load(Ordering::Relaxed) && !cancelled;
        if self.lead_in > 0 && !cancelled {
            self.lead_in -= 1;
            self.sounding = false;
            return true;
        }
        let target = if playing { f32::from_bits(voice.gain.load(Ordering::Relaxed)) } else { 0.0 };
        self.gain += (target - self.gain).clamp(-self.step, self.step);
        if !playing && self.gain <= 0.0 {
            self.sounding = false;
            self.take_seek();
            return !cancelled;
        }
        self.take_seek();
        if let Some(part) = self.part {
            if self.frame >= part.end {
                return false;
            }
            let complete = self.voice.clip.complete.load(Ordering::Acquire);
            let frames = self.voice.clip.frames.load(Ordering::Acquire);
            if !complete && frames <= self.frame + part.longest_fade() {
                // Not known yet if there is more after it, so if it fades.
                self.sounding = false;
                return true;
            }
            self.fade = part.gain(self.frame, frames);
        }
        let index = (self.frame / CHUNK_FRAMES as u64) as usize;
        if self.chunk.as_ref().is_none_or(|(current, _)| *current != index) {
            let voice = &self.voice;
            // Read first: what is complete now has all of its chunks.
            let complete = voice.clip.complete.load(Ordering::Acquire);
            // Never waits. The writer holds the lock for a moment only.
            let chunk = voice.clip.chunks.try_read().ok().map(|chunks| chunks.get(index).cloned());
            self.chunk = match chunk {
                Some(Some(chunk)) => Some((index, chunk)),
                Some(None) if complete => return false,
                // Not decoded yet.
                _ => {
                    self.sounding = false;
                    return true;
                }
            };
        }
        let within = (self.frame % CHUNK_FRAMES as u64) as usize * usize::from(self.spec.channels);
        self.sounding = self.chunk.as_ref().is_some_and(|(_, chunk)| within < chunk.len());
        // Only the last chunk is shorter.
        self.sounding
    }

    fn take_seek(&mut self) {
        let wanted = self.voice.seek.swap(NO_SEEK, Ordering::Relaxed);
        if wanted != NO_SEEK {
            self.frame = wanted;
            self.voice.position.store(wanted, Ordering::Relaxed);
        }
    }
}

impl Iterator for Reader {
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        if self.channel == 0 && !self.advance() {
            self.voice.ended.store(true, Ordering::Release);
            return None;
        }
        let channels = usize::from(self.spec.channels);
        let mut sample = 0.0;
        if self.sounding
            && let Some((_, chunk)) = &self.chunk
        {
            let within = (self.frame % CHUNK_FRAMES as u64) as usize * channels;
            sample = chunk.get(within + self.channel).copied().unwrap_or(0.0);
            sample *= self.gain * self.fade;
            // Damaged files can hold values that are not numbers.
            if !sample.is_finite() {
                sample = 0.0;
            }
        }
        self.channel += 1;
        if self.channel == channels {
            self.channel = 0;
            if self.sounding {
                self.frame += 1;
                self.voice.position.store(self.frame, Ordering::Relaxed);
            }
        }
        Some(sample)
    }
}

impl Source for Reader {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(self.spec.channels).unwrap_or(NonZero::<u16>::MIN)
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(self.spec.rate).unwrap_or(NonZero::<u32>::MIN)
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

struct Request {
    path: PathBuf,
    voice: Arc<Voice>,
}

/// Controls playback. Belongs to the GUI thread and never blocks it.
pub struct Player {
    requests: Option<Sender<Request>>,
    worker: Option<JoinHandle<()>>,
    gain: Arc<AtomicU32>,
    current: Option<(i64, Arc<Voice>)>,
}

impl Player {
    /// `wake` is called when something changes that the GUI should show.
    pub fn new(output: Output, wake: impl Fn() + Send + 'static) -> Self {
        let (sender, requests) = channel();
        let worker = std::thread::Builder::new().name("audio".to_owned()).spawn(move || {
            Engine { requests, output, device: None, broken: Arc::default() }.run(&wake);
        });
        if let Err(error) = &worker {
            tracing::error!(%error, "no audio thread, so nothing can be played");
        }
        Self {
            requests: Some(sender),
            worker: worker.ok(),
            gain: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            current: None,
        }
    }

    /// Plays a file from `start` seconds on, instead of what was playing.
    pub fn play(&mut self, sample: i64, path: &Path, start: f64) {
        self.play_part(sample, path, start, None);
    }

    /// The same for only a part of the file. A `start` outside of it is its
    /// beginning. Times are still those of the whole file.
    pub fn play_part(&mut self, sample: i64, path: &Path, start: f64, trim: Option<Trim>) {
        self.stop();
        let voice = Arc::new(Voice {
            clip: Clip::default(),
            playing: AtomicBool::new(true),
            cancelled: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            position: AtomicU64::new(0),
            seek: AtomicU64::new(NO_SEEK),
            start,
            trim,
            moves: AtomicU32::new(0),
            gain: Arc::clone(&self.gain),
            error: Mutex::new(None),
        });
        let request = Request { path: path.to_path_buf(), voice: Arc::clone(&voice) };
        let sent = self.requests.as_ref().is_some_and(|requests| requests.send(request).is_ok());
        if !sent || self.worker.is_none() {
            voice.fail("audio is not available".to_owned());
        }
        self.current = Some((sample, voice));
    }

    /// Stops the sound and releases the voice reference so decoded PCM frees promptly.
    pub fn stop(&mut self) {
        if let Some((_, voice)) = self.current.take() {
            voice.cancelled.store(true, Ordering::Relaxed);
        }
    }

    /// Stops the sound and forgets the sample.
    pub fn clear(&mut self) {
        self.stop();
    }

    /// Holds the sound where it is, or goes on after that.
    pub fn set_paused(&mut self, paused: bool) {
        if let Some((_, voice)) = &self.current {
            voice.playing.store(!paused, Ordering::Relaxed);
        }
    }

    /// Moves to a time in seconds, if something is playing or paused.
    pub fn seek(&mut self, seconds: f64) {
        if let Some((_, voice)) = &self.current
            && let Some(spec) = voice.clip.spec.get()
        {
            voice.seek.store(voice.frame_at(seconds, *spec), Ordering::Relaxed);
        }
    }

    /// Volume from 0 to 100, at once and for everything played later.
    pub fn set_volume(&mut self, percent: u8) {
        // Squared, because ears judge loudness that way more evenly.
        let part = f32::from(percent.min(100)) / 100.0;
        self.gain.store((part * part).to_bits(), Ordering::Relaxed);
    }

    pub fn status(&self) -> Status {
        let Some((_, voice)) = &self.current else { return Status::Stopped };
        if voice.cancelled.load(Ordering::Relaxed) || voice.ended.load(Ordering::Acquire) {
            Status::Stopped
        } else if voice.clip.frames.load(Ordering::Acquire) == 0 {
            Status::Loading
        } else if voice.playing.load(Ordering::Relaxed) {
            Status::Playing
        } else {
            Status::Paused
        }
    }

    /// The sample that was played last.
    pub fn sample(&self) -> Option<i64> {
        self.current.as_ref().map(|(sample, _)| *sample)
    }

    /// Seconds from the start. Zero when stopped.
    pub fn position(&self) -> f64 {
        let Some((_, voice)) = &self.current else { return 0.0 };
        match (self.status(), voice.clip.spec.get()) {
            (Status::Playing | Status::Paused, Some(spec)) => {
                let seek = voice.seek.load(Ordering::Relaxed);
                let position = voice.position.load(Ordering::Relaxed);
                let frame = if seek == NO_SEEK { position } else { seek };
                frame as f64 / f64::from(spec.rate)
            }
            _ => 0.0,
        }
    }

    /// Why the current sample could not be played. Returned once.
    pub fn take_error(&mut self) -> Option<String> {
        let (_, voice) = self.current.as_ref()?;
        voice.error.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
        self.requests = None;
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the audio thread panicked");
        }
    }
}

enum Device {
    System(MixerDeviceSink),
    /// Closes when this is dropped.
    Silent(Mixer, #[expect(dead_code, reason = "only held")] Sender<()>),
}

impl Device {
    fn silent() -> io::Result<Self> {
        let rate = 48_000;
        let (mixer, mut source) = mixer(NonZero::<u16>::MIN, NonZero::new(rate).expect("not 0"));
        let (open, closed) = channel();
        std::thread::Builder::new().name("silent output".to_owned()).spawn(move || {
            let step = Duration::from_millis(10);
            while closed.recv_timeout(step) == Err(RecvTimeoutError::Timeout) {
                source.by_ref().take(rate as usize / 100).for_each(drop);
            }
        })?;
        Ok(Self::Silent(mixer, open))
    }

    fn mixer(&self) -> &Mixer {
        match self {
            Self::System(device) => device.mixer(),
            Self::Silent(mixer, _) => mixer,
        }
    }
}

/// The audio thread.
struct Engine {
    requests: Receiver<Request>,
    output: Output,
    device: Option<Device>,
    /// Set when the device stops working, for example when it is unplugged.
    broken: Arc<AtomicBool>,
}

impl Engine {
    fn run(mut self, wake: &dyn Fn()) {
        let mut current: Option<Arc<Voice>> = None;
        let mut last_active = Instant::now();
        loop {
            // Without a device there is nothing to look after.
            let next = if self.device.is_some() {
                self.requests.recv_timeout(Duration::from_millis(200))
            } else {
                self.requests.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            let silent = |voice: &Arc<Voice>| {
                voice.cancelled.load(Ordering::Relaxed) || voice.ended.load(Ordering::Acquire)
            };
            match next {
                Ok(request) => {
                    last_active = Instant::now();
                    if !request.voice.cancelled.load(Ordering::Relaxed) {
                        current = Some(Arc::clone(&request.voice));
                        self.play(&request, wake);
                        wake();
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if self.broken.load(Ordering::Relaxed) {
                        self.device = None;
                        if let Some(voice) = current.take().filter(|voice| !silent(voice)) {
                            if self.move_to_new_device(&voice) {
                                current = Some(voice);
                            } else {
                                voice.fail("the sound output stopped working".to_owned());
                                wake();
                            }
                        }
                    } else if !current.as_ref().is_none_or(silent) {
                        last_active = Instant::now();
                    } else {
                        // Drop cancelled/silent voice immediately while keeping Device warm for IDLE.
                        current = None;
                        if last_active.elapsed() > IDLE {
                            self.device = None;
                        }
                    }
                }
            }
        }
    }

    fn play(&mut self, request: &Request, wake: &dyn Fn()) {
        let Request { path, voice } = request;
        if self.broken.load(Ordering::Relaxed) {
            self.device = None;
        }
        let mut lead_in = Duration::ZERO;
        if self.device.is_none() {
            lead_in = LEAD_IN;
            match self.open_device() {
                Ok(device) => self.device = Some(device),
                Err(error) => {
                    tracing::error!(%error, "no audio device");
                    return voice.fail(format!("no sound output could be opened ({error})"));
                }
            }
        }
        let Some(device) = &self.device else { return };
        let start = |spec: AudioSpec| {
            device.mixer().add(Reader::new(Arc::clone(voice), spec, lead_in));
        };
        if let Err(error) = load(path, voice, start, wake) {
            voice.fail(error);
        }
    }

    /// Goes on where the last device broke off, for example after headphones were
    /// unplugged. Gives up on a voice when device after device breaks.
    fn move_to_new_device(&mut self, voice: &Arc<Voice>) -> bool {
        let Some(spec) = voice.clip.spec.get().copied() else { return false };
        if voice.moves.fetch_add(1, Ordering::Relaxed) >= MAX_MOVES {
            return false;
        }
        match self.open_device() {
            Ok(device) => {
                device.mixer().add(Reader::new(Arc::clone(voice), spec, LEAD_IN));
                self.device = Some(device);
                true
            }
            Err(error) => {
                tracing::error!(%error, "no other audio device");
                false
            }
        }
    }

    fn open_device(&mut self) -> Result<Device, Box<dyn Error>> {
        if self.output == Output::Silent {
            return Ok(Device::silent()?);
        }
        // Its own flag, so that errors of the last device are not taken for its own.
        self.broken = Arc::default();
        let broken = Arc::clone(&self.broken);
        let on_error = move |error: CpalError| match error.kind() {
            // Playing goes on after these.
            CpalErrorKind::Xrun | CpalErrorKind::RealtimeDenied | CpalErrorKind::DeviceChanged => {
                tracing::debug!(%error, "audio device");
            }
            _ => {
                // Comes many times a second.
                if !broken.swap(true, Ordering::Relaxed) {
                    tracing::warn!(%error, "audio device lost");
                }
            }
        };
        let mut device = DeviceSinkBuilder::from_default_device()?
            .with_error_callback(on_error)
            .open_sink_or_fallback()?;
        device.log_on_drop(false);
        Ok(Device::System(device))
    }
}

/// Decodes a file into its voice. `start` is called once there is enough to
/// begin with.
fn load(
    path: &Path,
    voice: &Voice,
    start: impl FnOnce(AudioSpec),
    wake: &dyn Fn(),
) -> Result<(), String> {
    let clip = &voice.clip;
    let mut start = Some(start);
    let mut waiting: Vec<f32> = Vec::new();
    let mut total = 0;
    let mut too_long = false;
    let result = audio_file::decode(path, |spec, samples| {
        if voice.cancelled.load(Ordering::Relaxed) {
            return ControlFlow::Break(());
        }
        let frame = voice.frame_at(voice.start, spec);
        if clip.spec.set(spec).is_ok() && frame > 0 {
            voice.position.store(frame, Ordering::Relaxed);
            // Unless the user has moved on already.
            let _ =
                voice.seek.compare_exchange(NO_SEEK, frame, Ordering::Relaxed, Ordering::Relaxed);
        }
        total += samples.len();
        if total > MAX_SAMPLES {
            too_long = true;
            return ControlFlow::Break(());
        }
        waiting.extend_from_slice(samples);
        let size = CHUNK_FRAMES * usize::from(spec.channels);
        let full = waiting.len() / size * size;
        for chunk in waiting[..full].chunks_exact(size) {
            clip.push(chunk, spec.channels.into());
        }
        waiting.drain(..full);
        if full > 0
            && let Some(start) = start.take()
        {
            start(spec);
            wake();
        }
        // The rest is never heard. That there is some decides on the fade.
        let frames = (total / usize::from(spec.channels)) as u64;
        if voice.part(spec).is_some_and(|part| frames > part.end) {
            return ControlFlow::Break(());
        }
        ControlFlow::Continue(())
    });
    if voice.cancelled.load(Ordering::Relaxed) {
        return Ok(());
    }
    if too_long {
        return Err("it is longer than RUMBLE can preview, which is about 45 minutes".to_owned());
    }
    let Some(spec) = clip.spec.get().copied() else {
        return Err(result.err().map_or("it has no audio in it".to_owned(), |e| e.to_string()));
    };
    if !waiting.is_empty() {
        clip.push(&waiting, spec.channels.into());
    }
    clip.complete.store(true, Ordering::Release);
    if clip.frames.load(Ordering::Acquire) == 0 {
        return Err("it has no audio in it".to_owned());
    }
    // Shorter than one chunk, like most drum hits.
    if let Some(start) = start.take() {
        start(spec);
    }
    // An error after a good part of the file was played is not worth a message.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{audio_file::Depth, audio_trim::Wav};

    fn voice(start: f64) -> Arc<Voice> {
        Arc::new(Voice {
            clip: Clip::default(),
            playing: AtomicBool::new(true),
            cancelled: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            position: AtomicU64::new(0),
            seek: AtomicU64::new(NO_SEEK),
            start,
            trim: None,
            moves: AtomicU32::new(0),
            gain: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            error: Mutex::new(None),
        })
    }

    /// Loads a fixture without a sound card. Returns what would be played.
    fn reader(name: &str, start: f64) -> Reader {
        let voice = voice(start);
        let mut spec = None;
        let path = Path::new("tests/fixtures").join(name);
        load(&path, &voice, |found| spec = Some(found), &|| ()).unwrap();
        Reader::new(voice, spec.unwrap(), Duration::ZERO)
    }

    /// A stereo ramp that says at every point which frame it is.
    fn ramp(frames: usize) -> Reader {
        let voice = voice(0.0);
        let spec = AudioSpec { rate: 1000, channels: 2, depth: Depth::Float32 };
        voice.clip.spec.set(spec).unwrap();
        let samples: Vec<f32> = (0..frames).flat_map(|f| [f as f32, -(f as f32)]).collect();
        for chunk in samples.chunks(CHUNK_FRAMES * 2) {
            voice.clip.push(chunk, 2);
        }
        voice.clip.complete.store(true, Ordering::Release);
        Reader::new(voice, spec, Duration::ZERO)
    }

    #[test]
    fn every_format_is_played_to_its_end() {
        for name in ["tone.wav", "tone.mp3", "tone.flac", "tone.ogg", "tone.aiff"] {
            let reader = reader(name, 0.0);
            let (spec, voice) = (reader.spec, Arc::clone(&reader.voice));
            let samples: Vec<f32> = reader.collect();
            let seconds = samples.len() as f64 / f64::from(spec.rate) / f64::from(spec.channels);
            assert!((0.49..0.62).contains(&seconds), "{name}: {seconds}");
            let loudest = samples.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
            assert!((0.05..=1.01).contains(&loudest), "{name}: {loudest}");
            assert!(voice.ended.load(Ordering::Relaxed));
        }
        let whole = reader("tone.wav", 0.0).count();
        let half = reader("tone.wav", 0.25).count();
        assert!(half.abs_diff(whole / 2) < 20, "{half} of {whole}");
        assert_eq!(reader("tone.wav", 100.0).count(), 0);
    }

    /// What is heard of a part of a fixture.
    fn part_of(path: &Path, trim: Trim, start: f64) -> Vec<f32> {
        let mut voice = voice(start);
        Arc::get_mut(&mut voice).unwrap().trim = Some(trim);
        let mut spec = None;
        load(path, &voice, |found| spec = Some(found), &|| ()).unwrap();
        Reader::new(voice, spec.unwrap(), Duration::ZERO).collect()
    }

    #[test]
    fn a_part_sounds_like_the_file_that_is_written_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let made = dir.path().join("made.wav");
        for name in ["tone.wav", "tone.mp3", "tone.flac", "tone.ogg", "tone.aiff"] {
            let path = Path::new("tests/fixtures").join(name);
            for (start, end) in [(0.0, 0.2), (0.1, 0.2), (0.1, 9.0), (0.1, 0.102), (0.0, 9.0)] {
                let trim = Trim::from_seconds(start, end);
                let never = AtomicBool::new(false);
                let mut file = std::fs::File::create(&made).unwrap();
                Wav::new(&path, trim, &never).unwrap().write(&mut file, &never).unwrap();
                let mut written = Vec::new();
                audio_file::decode(&made, |_, samples| {
                    written.extend_from_slice(samples);
                    ControlFlow::Continue(())
                })
                .unwrap();
                let heard = part_of(&path, trim, 0.0);
                assert_eq!(heard.len(), written.len(), "{name} {trim:?}");
                let same = heard.iter().zip(&written).all(|(a, b)| (a - b).abs() < 2e-5);
                assert!(same, "{name} {trim:?}");
            }
        }
        let tone = Path::new("tests/fixtures/tone.wav");
        let trim = Trim::from_seconds(0.1, 0.3);
        let whole = part_of(tone, trim, 0.0);
        assert_eq!(part_of(tone, trim, 0.05), whole, "what was cut off leads to the start");
        assert_eq!(part_of(tone, trim, 0.4), whole);
        let half = part_of(tone, trim, 0.2);
        assert!(half.len().abs_diff(whole.len() / 2) < 5);
        assert!(whole.ends_with(&half));
    }

    #[test]
    fn a_part_waits_until_it_is_known_how_it_ends() {
        let Reader { mut voice, spec, .. } = ramp(CHUNK_FRAMES);
        voice.clip.complete.store(false, Ordering::Relaxed);
        let end = CHUNK_FRAMES as u64;
        // One frame is a millisecond here.
        Arc::get_mut(&mut voice).unwrap().trim = Some(Trim { start: 0, end: end * 1000 });
        let mut reader = Reader::new(Arc::clone(&voice), spec, Duration::ZERO);
        let heard = reader.by_ref().take(CHUNK_FRAMES * 2 + 40).filter(|s| *s != 0.0).count();
        assert_eq!(heard, (CHUNK_FRAMES - 5 - 1) * 2);
        voice.clip.push(&[9.0; 2], 2);
        voice.clip.complete.store(true, Ordering::Relaxed);
        let rest: Vec<f32> = reader.step_by(2).collect();
        let last = (end - 5) as f32;
        let faded = [0.8, 0.6, 0.4, 0.2, 0.0];
        let wanted: Vec<f32> =
            faded.iter().zip(0..).map(|(fade, at)| (last + at as f32) * fade).collect();
        assert_eq!(rest, wanted);
    }

    #[test]
    fn audio_comes_out_in_order_across_chunks() {
        let frames = CHUNK_FRAMES * 2 + 10;
        let samples: Vec<f32> = ramp(frames).collect();
        assert_eq!(samples.len(), frames * 2);
        for (frame, pair) in samples.chunks(2).enumerate() {
            assert_eq!(pair, [frame as f32, -(frame as f32)]);
        }
    }

    #[test]
    fn pausing_holds_the_place_and_seeking_moves_it() {
        let mut reader = ramp(CHUNK_FRAMES * 3);
        let voice = Arc::clone(&reader.voice);
        let left = |reader: &mut Reader| {
            let sample = reader.next().unwrap();
            reader.next();
            sample
        };
        for _ in 0..100 {
            left(&mut reader);
        }
        voice.playing.store(false, Ordering::Relaxed);
        // Fades out within 5 ms and then stays silent, in one place.
        let faded: Vec<f32> = (0..20).map(|_| left(&mut reader)).collect();
        assert!(faded[0] > 0.0 && faded[6..].iter().all(|sample| *sample == 0.0), "{faded:?}");
        let held = voice.position.load(Ordering::Relaxed);
        assert!((100..106).contains(&held), "{held}");

        let target = CHUNK_FRAMES as u64 + 5;
        voice.seek.store(target, Ordering::Relaxed);
        left(&mut reader);
        assert_eq!(voice.position.load(Ordering::Relaxed), target, "also while paused");
        voice.playing.store(true, Ordering::Relaxed);
        for _ in 0..10 {
            left(&mut reader);
        }
        assert_eq!(left(&mut reader), target as f32 + 10.0);

        voice.cancelled.store(true, Ordering::Relaxed);
        assert!(reader.count() < 30, "stopping ends it");
        assert!(voice.ended.load(Ordering::Relaxed));
    }

    #[test]
    fn a_new_output_gets_silence_first_and_then_every_sample() {
        let Reader { voice, spec, .. } = ramp(100);
        let samples: Vec<f32> = Reader::new(voice, spec, Duration::from_millis(30)).collect();
        assert!(samples[..60].iter().all(|sample| *sample == 0.0));
        assert_eq!(samples[60..64], [0.0, -0.0, 1.0, -1.0]);
        assert_eq!(samples.len(), 2 * 130);
    }

    #[test]
    fn audio_that_is_not_there_yet_is_waited_for() {
        let mut reader = ramp(CHUNK_FRAMES);
        reader.voice.clip.complete.store(false, Ordering::Relaxed);
        let all: Vec<f32> = reader.by_ref().take(CHUNK_FRAMES * 2 + 50).collect();
        assert!(all[CHUNK_FRAMES * 2..].iter().all(|sample| *sample == 0.0));
        assert_eq!(reader.voice.position.load(Ordering::Relaxed), CHUNK_FRAMES as u64);
        reader.voice.clip.push(&[0.5; 20], 2);
        reader.voice.clip.complete.store(true, Ordering::Relaxed);
        assert_eq!(reader.filter(|sample| *sample == 0.5).count(), 20);
    }

    fn wait_for(player: &Player, status: Status) {
        let since = Instant::now();
        while player.status() != status {
            assert!(since.elapsed() < Duration::from_secs(5), "never {status:?}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_player_plays_pauses_and_stops() {
        let tone = Path::new("tests/fixtures/tone.wav");
        let mut player = Player::new(Output::Silent, || ());
        assert_eq!((player.status(), player.position()), (Status::Stopped, 0.0));
        player.play(7, tone, 0.1);
        wait_for(&player, Status::Playing);
        player.set_paused(true);
        assert_eq!((player.status(), player.sample()), (Status::Paused, Some(7)));
        assert!(player.position() >= 0.1, "{}", player.position());
        player.seek(0.2);
        assert!((player.position() - 0.2).abs() < 0.001);
        player.set_paused(false);
        wait_for(&player, Status::Stopped);
        assert_eq!((player.sample(), player.position()), (Some(7), 0.0), "played to the end");

        player.play_part(7, tone, 0.0, Some(Trim::from_seconds(0.2, 0.4)));
        wait_for(&player, Status::Playing);
        player.set_paused(true);
        assert!(player.position() >= 0.2, "in the whole file: {}", player.position());
        for (to, at) in [(0.3, 0.3), (0.1, 0.2), (0.45, 0.2)] {
            player.seek(to);
            assert!((player.position() - at).abs() < 0.001, "{to}: {}", player.position());
        }

        player.play(7, tone, 0.0);
        player.play(8, Path::new("gone.wav"), 0.0);
        wait_for(&player, Status::Stopped);
        assert!(player.take_error().is_some());
        assert_eq!(player.take_error(), None, "told once");
        player.play(9, tone, 0.0);
        wait_for(&player, Status::Playing);
        player.stop();
        assert_eq!((player.status(), player.sample()), (Status::Stopped, None));
    }

    #[test]
    fn broken_files_say_why() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.wav");
        std::fs::write(&bad, "not audio at all").unwrap();
        for path in [bad, dir.path().join("gone.wav")] {
            let voice = voice(0.0);
            let error = load(&path, &voice, |_| panic!("nothing to play"), &|| ()).unwrap_err();
            assert!(!error.is_empty());
        }
    }
}
