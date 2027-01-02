//! Waveform pictures: the loudest points of a file, small enough to keep.
//!
//! Each file is decoded once. The result is stored in the cache folder under a
//! fingerprint of the file, so it survives restarts and renames.

use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, PoisonError,
        mpsc::{Receiver, Sender, channel},
    },
    time::UNIX_EPOCH,
};

use super::audio_file::{self, ProbeError};
use crate::utils::filesystem::write_atomic;

/// Detail of short files. Longer ones get coarser, to stay under `MAX_PEAKS`.
const FINEST: u32 = 32;
const MAX_PEAKS: usize = 32_768;

/// Lowest and highest point of a stretch of audio, from -127 to 127.
type Peak = [i8; 2];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waveform {
    pub frames: u64,
    pub rate: u32,
    frames_per_peak: u32,
    peaks: Vec<Peak>,
}

impl Waveform {
    pub fn read(path: &Path) -> Result<Self, ProbeError> {
        let mut builder = Builder::default();
        audio_file::decode(path, |spec, samples| {
            builder.rate = spec.rate;
            for frame in samples.chunks_exact(spec.channels.into()) {
                builder.add(frame);
            }
            ControlFlow::Continue(())
        })?;
        Ok(builder.finish())
    }

    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.rate.max(1))
    }

    /// The smallest part of the file that is still worth zooming in on.
    pub fn closest_zoom(&self) -> f64 {
        (100.0 * f64::from(self.frames_per_peak) / self.frames.max(1) as f64).min(1.0)
    }

    /// Lowest and highest point between two moments, given as parts of the
    /// whole file, each from -1 to 1.
    pub fn range(&self, from: f64, to: f64) -> (f32, f32) {
        let total = self.frames as f64 / f64::from(self.frames_per_peak);
        let last = self.peaks.len().saturating_sub(1);
        let start = ((from.clamp(0.0, 1.0) * total) as usize).min(last);
        let end = ((to.clamp(0.0, 1.0) * total).ceil() as usize).clamp(start + 1, last + 1);
        let peaks = self.peaks.get(start..end).unwrap_or_default();
        let low = peaks.iter().map(|peak| peak[0]).min().unwrap_or(0);
        let high = peaks.iter().map(|peak| peak[1]).max().unwrap_or(0);
        (f32::from(low) / 127.0, f32::from(high) / 127.0)
    }

    fn bytes(&self) -> usize {
        self.peaks.len() * size_of::<Peak>()
    }
}

struct Builder {
    rate: u32,
    frames: u64,
    frames_per_peak: u32,
    peaks: Vec<Peak>,
    low: f32,
    high: f32,
    /// Frames in `low` and `high` that are not in `peaks` yet.
    open: u32,
}

impl Default for Builder {
    fn default() -> Self {
        let frames_per_peak = FINEST;
        Self {
            rate: 0,
            frames: 0,
            frames_per_peak,
            peaks: Vec::new(),
            low: 0.0,
            high: 0.0,
            open: 0,
        }
    }
}

impl Builder {
    fn add(&mut self, frame: &[f32]) {
        for &sample in frame {
            self.low = self.low.min(sample);
            self.high = self.high.max(sample);
        }
        self.frames += 1;
        self.open += 1;
        if self.open == self.frames_per_peak {
            self.close();
        }
    }

    fn close(&mut self) {
        // Casting saturates, and turns a damaged "not a number" into 0.
        let level = |value: f32| (value.clamp(-1.0, 1.0) * 127.0).round() as i8;
        self.peaks.push([level(self.low), level(self.high)]);
        (self.low, self.high, self.open) = (0.0, 0.0, 0);
        if self.peaks.len() >= MAX_PEAKS {
            let half = self.peaks.len() / 2;
            for index in 0..half {
                let (a, b) = (self.peaks[index * 2], self.peaks[index * 2 + 1]);
                self.peaks[index] = [a[0].min(b[0]), a[1].max(b[1])];
            }
            self.peaks.truncate(half);
            self.frames_per_peak *= 2;
        }
    }

    fn finish(mut self) -> Waveform {
        if self.open > 0 {
            self.close();
        }
        let Self { rate, frames, frames_per_peak, peaks, .. } = self;
        Waveform { frames, rate, frames_per_peak, peaks }
    }
}

/// Tells files apart by size, date and both ends, without their name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fingerprint {
    size: u64,
    modified: u64,
    hash: u64,
}

impl Fingerprint {
    const END: u64 = 4096;

    fn of(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let info = file.metadata()?;
        let size = info.len();
        let modified = info.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        let modified = modified.map_or(0, |since| since.as_nanos() as u64);
        let mut ends = Vec::with_capacity(2 * Self::END as usize);
        (&mut file).take(Self::END).read_to_end(&mut ends)?;
        if size > Self::END {
            file.seek(SeekFrom::Start(size.saturating_sub(Self::END)))?;
            file.take(Self::END).read_to_end(&mut ends)?;
        }
        // FNV-1a. Written out because it has to stay the same between versions.
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for byte in size.to_le_bytes().into_iter().chain(modified.to_le_bytes()).chain(ends) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        Ok(Self { size, modified, hash })
    }

    fn file(&self, cache: &Path) -> PathBuf {
        cache.join(format!("{:016x}.{EXTENSION}", self.hash))
    }
}

const EXTENSION: &str = "waveform";
const MAGIC: &[u8; 8] = b"RUMBLEw1";
const HEADER: usize = 8 + 3 * 8 + 8 + 4 + 4;

fn encode(waveform: &Waveform, of: &Fingerprint) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEADER + waveform.bytes());
    bytes.extend(MAGIC);
    for number in [of.size, of.modified, of.hash, waveform.frames] {
        bytes.extend(number.to_le_bytes());
    }
    bytes.extend(waveform.rate.to_le_bytes());
    bytes.extend(waveform.frames_per_peak.to_le_bytes());
    bytes.extend(waveform.peaks.iter().flatten().map(|level| *level as u8));
    bytes
}

/// `None` when the bytes are damaged or belong to another file.
fn decode(bytes: &[u8], of: &Fingerprint) -> Option<Waveform> {
    let (header, peaks) = bytes.split_at_checked(HEADER)?;
    let long = |at: usize| header[at..at + 8].try_into().map(u64::from_le_bytes).ok();
    let short = |at: usize| header[at..at + 4].try_into().map(u32::from_le_bytes).ok();
    let found = Fingerprint { size: long(8)?, modified: long(16)?, hash: long(24)? };
    let (frames, rate, frames_per_peak) = (long(32)?, short(40)?, short(44)?);
    let whole = peaks.len().is_multiple_of(2)
        && frames_per_peak > 0
        && frames.div_ceil(frames_per_peak.into()) == (peaks.len() / 2) as u64;
    if &header[..8] != MAGIC || found != *of || !whole {
        return None;
    }
    let peaks = peaks.as_chunks().0.iter().map(|&[low, high]| [low as i8, high as i8]).collect();
    Some(Waveform { frames, rate, frames_per_peak, peaks })
}

/// Takes the waveform from the cache, or makes it and puts it there.
fn load(path: &Path, cache: &Path) -> Result<Waveform, ProbeError> {
    let fingerprint = Fingerprint::of(path)?;
    let stored = fingerprint.file(cache);
    if let Ok(bytes) = fs::read(&stored)
        && let Some(waveform) = decode(&bytes, &fingerprint)
    {
        return Ok(waveform);
    }
    let waveform = Waveform::read(path)?;
    if let Err(error) = write_atomic(&stored, &encode(&waveform, &fingerprint)) {
        // Only costs time later.
        tracing::warn!(%error, "waveform not cached");
    }
    Ok(waveform)
}

/// Keeps the cache folder from growing for ever: past `limit` bytes, the oldest
/// half goes.
fn prune(cache: &Path, limit: u64) {
    let Ok(entries) = fs::read_dir(cache) else { return };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|e| e == EXTENSION))
        .filter_map(|entry| {
            let info = entry.metadata().ok()?;
            Some((info.modified().ok()?, info.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
    if total <= limit {
        return;
    }
    files.sort();
    for (_, size, path) in files {
        if total <= limit / 2 {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total -= size;
        }
    }
}

/// What is known about a file's waveform.
#[derive(Debug, Clone)]
pub enum Loaded {
    Pending,
    Ready(Arc<Waveform>),
    /// Why there is none.
    Failed(String),
}

struct Entry {
    loaded: Loaded,
    last_used: u64,
}

#[derive(Default)]
struct Queue {
    /// Newest last, and taken first: that is what is on screen now.
    paths: Vec<PathBuf>,
    closed: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;
type Answer = (PathBuf, Result<Waveform, String>);

/// Loads waveforms in the background and remembers them.
pub struct Waveforms {
    entries: HashMap<PathBuf, Entry>,
    queue: Shared,
    answers: Receiver<Answer>,
    /// Spawns background workers lazily on the first `.get()` request.
    starter: Option<Box<dyn FnOnce() + Send>>,
    /// Counts calls of [`poll`](Self::poll), one for each frame.
    clock: u64,
    bytes: usize,
}

const WORKERS: usize = 2;
/// Requests past this are for rows that were scrolled away long ago.
const MAX_WAITING: usize = 200;
const MAX_MEMORY: usize = 16 * 1024 * 1024;
const MAX_CACHE: u64 = 512 * 1024 * 1024;

impl Waveforms {
    /// `wake` is called when a waveform is ready. Workers are spawned lazily on first `.get()`.
    pub fn new(cache: PathBuf, wake: impl Fn() + Clone + Send + 'static) -> Self {
        let queue = Shared::default();
        let (sender, answers) = channel();
        let q_init = Arc::clone(&queue);
        let starter: Box<dyn FnOnce() + Send> = Box::new(move || {
            for number in 0..WORKERS {
                let (queue, sender) = (Arc::clone(&q_init), sender.clone());
                let (cache, wake) = (cache.clone(), wake.clone());
                let spawned =
                    std::thread::Builder::new().name(format!("waveforms {number}")).spawn(move || {
                        if number == 0 {
                            prune(&cache, MAX_CACHE);
                        }
                        work(&queue, &sender, &cache, wake);
                    });
                if let Err(error) = spawned {
                    tracing::error!(%error, "a waveform worker did not start");
                }
            }
        });
        Self {
            entries: HashMap::new(),
            queue,
            answers,
            starter: Some(starter),
            clock: 0,
            bytes: 0,
        }
    }

    /// The waveform of a file, which is loaded if it was not asked for before.
    pub fn get(&mut self, path: &Path) -> Loaded {
        if let Some(starter) = self.starter.take() {
            starter();
        }
        if let Some(entry) = self.entries.get_mut(path) {
            entry.last_used = self.clock;
            return entry.loaded.clone();
        }
        let entry = Entry { loaded: Loaded::Pending, last_used: self.clock };
        self.entries.insert(path.to_path_buf(), entry);
        let mut queue = self.queue.0.lock().unwrap_or_else(PoisonError::into_inner);
        queue.paths.push(path.to_path_buf());
        if queue.paths.len() > MAX_WAITING {
            // Asked for again if it comes back into view.
            let dropped = queue.paths.remove(0);
            self.entries.remove(&dropped);
        }
        drop(queue);
        self.queue.1.notify_one();
        Loaded::Pending
    }

    /// Takes in finished waveforms. Call once in every frame.
    pub fn poll(&mut self) {
        self.clock += 1;
        while let Ok((path, result)) = self.answers.try_recv() {
            let loaded = match result {
                Ok(waveform) => {
                    self.bytes += waveform.bytes();
                    Loaded::Ready(Arc::new(waveform))
                }
                Err(error) => Loaded::Failed(error),
            };
            self.entries.insert(path, Entry { loaded, last_used: self.clock });
        }
        if self.bytes > MAX_MEMORY {
            let recent = self.clock.saturating_sub(2);
            self.entries.retain(|_, entry| match &entry.loaded {
                Loaded::Ready(waveform) if entry.last_used < recent => {
                    self.bytes -= waveform.bytes();
                    false
                }
                _ => true,
            });
        }
    }

    /// Tries files again that had no waveform, after files may have changed.
    pub fn retry_failed(&mut self) {
        self.entries.retain(|_, entry| !matches!(entry.loaded, Loaded::Failed(_)));
    }
}

impl Drop for Waveforms {
    fn drop(&mut self) {
        self.queue.0.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
        self.queue.1.notify_all();
    }
}

fn work(queue: &Shared, sender: &Sender<Answer>, cache: &Path, wake: impl Fn()) {
    loop {
        let mut waiting = queue.0.lock().unwrap_or_else(PoisonError::into_inner);
        let path = loop {
            if waiting.closed {
                return;
            }
            match waiting.paths.pop() {
                Some(path) => break path,
                None => {
                    waiting = queue.1.wait(waiting).unwrap_or_else(PoisonError::into_inner);
                }
            }
        };
        drop(waiting);
        let result = load(&path, cache).map_err(|error| error.to_string());
        if let Err(error) = &result {
            tracing::warn!(error, path = %path.display(), "no waveform");
        }
        if sender.send((path, result)).is_err() {
            return;
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn built(frames: usize, level: impl Fn(usize) -> f32) -> Waveform {
        let mut builder = Builder { rate: 100, ..Builder::default() };
        for frame in 0..frames {
            builder.add(&[level(frame), 0.0]);
        }
        builder.finish()
    }

    #[test]
    fn loud_points_are_where_they_should_be() {
        // Long enough to be made coarser several times.
        for frames in [100, 5_000, 3_000_001] {
            let half = frames / 2;
            let waveform = built(frames, |f| if f < half { 0.5 } else { -1.0 });
            assert_eq!(waveform.frames, frames as u64);
            assert!(waveform.peaks.len() <= MAX_PEAKS);
            assert_eq!(waveform.range(0.0, 0.3), (0.0, 64.0 / 127.0), "{frames}");
            assert_eq!(waveform.range(0.9, 1.0), (-1.0, 0.0), "{frames}");
            assert_eq!(waveform.range(0.0, 1.0), (-1.0, 64.0 / 127.0), "{frames}");
        }
        assert_eq!(built(0, |_| 1.0).range(0.0, 1.0), (0.0, 0.0));
        assert_eq!(built(1, |_| f32::NAN).range(0.5, 0.5), (0.0, 0.0));
    }

    #[test]
    fn a_waveform_is_cached_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        let first = dir.path().join("a.wav");
        fs::copy("tests/fixtures/tone.wav", &first).unwrap();
        let waveform = load(&first, &cache).unwrap();
        assert!((waveform.seconds() - 0.5).abs() < 0.01, "{}", waveform.seconds());
        let (low, high) = waveform.range(0.0, 1.0);
        assert!(low < -0.05 && high > 0.05, "{low} {high}");

        // Marked, to tell the cached one from one that is made again.
        let fingerprint = Fingerprint::of(&first).unwrap();
        let stored = fingerprint.file(&cache);
        let marked = Waveform { rate: 7, ..waveform.clone() };
        fs::write(&stored, encode(&marked, &fingerprint)).unwrap();
        let renamed = dir.path().join("b.wav");
        fs::rename(&first, &renamed).unwrap();
        assert_eq!(load(&renamed, &cache).unwrap(), marked);

        // Damaged cache files are replaced.
        for damage in [&b""[..], b"RUMBLEw1 and then something else", &[0; HEADER + 3]] {
            fs::write(&stored, damage).unwrap();
            assert_eq!(load(&renamed, &cache).unwrap(), waveform);
        }
        prune(&cache, 1);
        assert_eq!(fs::read_dir(&cache).unwrap().count(), 0);
        assert!(load(&dir.path().join("gone.wav"), &cache).is_err());
    }
}
