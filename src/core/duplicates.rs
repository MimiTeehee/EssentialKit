//! Finds samples that sound the same, whatever their names, formats or volume.
//!
//! Every file is decoded and turned into a [`Print`]: how its energy is spread
//! over time and pitch. Prints are cheap to compare, and only choose which
//! samples are worth a closer look. The answer comes from the audio itself: two
//! samples are laid over each other as exactly as possible, and the score is how
//! well the waves match (1 is the same, 0 has nothing in common).

use std::{
    collections::HashMap,
    ops::ControlFlow,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};

use super::audio_file::{self, ProbeError};

/// Everything is compared at this rate. What is above 10 kHz is what formats like
/// MP3 change most, and says little about which sound it is.
const RATE: u32 = 22_050;
/// Only this much of a long file is compared.
const MAX_SECONDS: usize = 60;
/// Pairs that match less are not worth remembering.
pub const LOWEST: f32 = 0.8;
/// From here on it is the same sound: another name, volume, format, or more
/// silence around it. The closest different sounds that got this far were steps of
/// one knob of a drum machine that nobody can hear.
pub const SAME: f32 = 0.985;
/// From here on it is nearly the same: a copy as a small MP3 or OGG, with some EQ or
/// distortion, or the next step of a knob.
pub const SIMILAR: f32 = 0.92;

/// A sample to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub id: i64,
    pub path: PathBuf,
    /// Length of the whole file, if it is known.
    pub duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Pair {
    /// Places in the list of sources, the lower one first.
    a: usize,
    b: usize,
    score: f32,
}

/// What a search found.
#[derive(Debug, Clone, Default)]
pub struct Matches {
    ids: Vec<i64>,
    pairs: Vec<Pair>,
    /// Samples that could not be read.
    pub failed: Vec<i64>,
    /// Samples with no sound in them, which are not compared.
    pub silent: Vec<i64>,
}

/// Samples that sound the same.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The one that came first in the list of sources.
    pub first: i64,
    /// The others, each with how well it matches the first.
    pub others: Vec<(i64, f32)>,
}

impl Matches {
    pub fn compared(&self) -> usize {
        self.ids.len() - self.failed.len() - self.silent.len()
    }

    /// Groups of samples that match with at least `score`. Each sample in a group
    /// matches the first one itself, not only another one that does.
    pub fn groups(&self, score: f32) -> Vec<Group> {
        let mut near: HashMap<usize, Vec<(usize, f32)>> = HashMap::new();
        for pair in self.pairs.iter().filter(|pair| pair.score >= score) {
            near.entry(pair.a).or_default().push((pair.b, pair.score));
        }
        let mut taken = vec![false; self.ids.len()];
        let mut groups = Vec::new();
        for first in 0..self.ids.len() {
            if taken[first] {
                continue;
            }
            let mut others = near.remove(&first).unwrap_or_default();
            others.retain(|(other, _)| !taken[*other]);
            if others.is_empty() {
                continue;
            }
            others.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(&y.0)));
            for (other, _) in &others {
                taken[*other] = true;
            }
            let others = others.into_iter().map(|(other, score)| (self.ids[other], score));
            groups.push(Group { first: self.ids[first], others: others.collect() });
        }
        groups
    }
}

/// Decoded audio without the silence around it, at [`RATE`].
struct Sound {
    left: Vec<f32>,
    /// `None` when it is the same as the left.
    right: Option<Vec<f32>>,
    /// Where it gets loud. The little before that depends on how the file was cut.
    onset: usize,
    /// The file goes on after what was read.
    cut: bool,
}

impl Sound {
    fn read(path: &Path) -> Result<Option<Self>, ProbeError> {
        let mut channels = [Vec::new(), Vec::new()];
        let (mut rate, mut cut) = (0, false);
        audio_file::decode(path, |spec, samples| {
            rate = spec.rate;
            let limit = MAX_SECONDS * rate as usize;
            let step = usize::from(spec.channels);
            for frame in samples.chunks_exact(step) {
                if channels[0].len() == limit {
                    cut = true;
                    return ControlFlow::Break(());
                }
                // A damaged "not a number" must not spread.
                let level = |value: f32| if value.is_finite() { value } else { 0.0 };
                channels[0].push(level(frame[0]));
                channels[1].push(level(frame[usize::from(step > 1)]));
            }
            ControlFlow::Continue(())
        })?;
        let [left, right] = channels;
        Ok(Self::trimmed(left, right, rate, cut))
    }

    /// `None` when there is nothing to hear.
    fn trimmed(left: Vec<f32>, right: Vec<f32>, rate: u32, cut: bool) -> Option<Self> {
        let loud = |level: f32| move |(l, r): (&f32, &f32)| l.abs().max(r.abs()) > level;
        let peak = left.iter().chain(&right).fold(0.0_f32, |peak, value| peak.max(value.abs()));
        if peak < 1e-4 {
            return None;
        }
        // Silence before the sound doesn't make it another sound. The few
        // milliseconds before the start are kept, in case it starts softly.
        let onset = left.iter().zip(&right).position(loud(peak * 0.05))?;
        let start = onset.saturating_sub(rate as usize / 100);
        let end = left.iter().zip(&right).rposition(loud(peak * 0.001))? + 1;
        let same = left[start..end] == right[start..end];
        Some(Self {
            left: resample(&left[start..end], rate),
            right: (!same).then(|| resample(&right[start..end], rate)),
            onset: ((onset - start) as f64 * f64::from(RATE) / f64::from(rate)) as usize,
            cut,
        })
    }

    fn channels(&self) -> [&[f32]; 2] {
        [&self.left, self.right.as_ref().unwrap_or(&self.left)]
    }

    fn bytes(&self) -> usize {
        (self.left.len() + self.right.as_ref().map_or(0, Vec::len)) * size_of::<f32>()
    }

    /// One channel. The uneven mix keeps sounds whose sides are opposites.
    fn mono(&self) -> Vec<f32> {
        let [left, right] = self.channels();
        left.iter().zip(right).map(|(l, r)| l + 0.6 * r).collect()
    }
}

/// Changes audio to [`RATE`], without what a lower rate can't hold.
fn resample(from: &[f32], rate: u32) -> Vec<f32> {
    /// Zero crossings of the filter on each side.
    const ZEROS: f64 = 12.0;
    const PHASES: usize = 512;
    let step = f64::from(rate) / f64::from(RATE);
    let cutoff = 0.9 / step.max(1.0);
    let half = (ZEROS / cutoff).ceil() as isize;
    let taps = 2 * half as usize;
    let mut table = vec![0.0_f32; (PHASES + 1) * taps];
    for (phase, filter) in table.chunks_exact_mut(taps).enumerate() {
        let shift = phase as f64 / PHASES as f64;
        for (tap, weight) in filter.iter_mut().enumerate() {
            let x = tap as f64 - (half - 1) as f64 - shift;
            let window = 0.5 + 0.5 * (std::f64::consts::PI * x / half as f64).cos();
            let window = if x.abs() < half as f64 { window } else { 0.0 };
            *weight = (cutoff * sinc(cutoff * x) * window) as f32;
        }
    }
    let count = (from.len() as f64 / step).ceil() as usize;
    (0..count)
        .map(|index| {
            let at = index as f64 * step;
            let phase = ((at.fract()) * PHASES as f64).round() as usize;
            let filter = &table[phase * taps..(phase + 1) * taps];
            overlap(from, filter, at as isize - (half - 1))
        })
        .collect()
}

fn sinc(x: f64) -> f64 {
    if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) }
}

/// Sum of products. In lanes, so that the compiler can do several at once.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    const LANES: usize = 16;
    let count = a.len().min(b.len());
    let ((a, a_rest), (b, b_rest)) =
        (a[..count].as_chunks::<LANES>(), b[..count].as_chunks::<LANES>());
    let mut sums = [0.0_f32; LANES];
    for (a, b) in a.iter().zip(b) {
        for lane in 0..LANES {
            sums[lane] += a[lane] * b[lane];
        }
    }
    let rest: f32 = a_rest.iter().zip(b_rest).map(|(a, b)| a * b).sum();
    sums.iter().sum::<f32>() + rest
}

/// `dot` of `a`, starting at `lag`, with `b`. Outside of `a` is silence.
fn overlap(a: &[f32], b: &[f32], lag: isize) -> f32 {
    let skip = lag.min(0).unsigned_abs().min(b.len());
    let start = (lag.max(0) as usize).min(a.len());
    dot(&a[start..], &b[skip..])
}

/// How loud each step is compared with the one before. Without this, a deep kick
/// would drown out all that is different in the high sounds over it.
fn steps(audio: &[f32]) -> Vec<f32> {
    let before = std::iter::once(&0.0).chain(audio);
    audio.iter().zip(before).map(|(now, before)| now - before).collect()
}

const BANDS: [f32; 8] = [60.0, 120.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0];
/// Where stretches of time end, in seconds after the start.
const TIMES: [f32; 12] = [0.02, 0.045, 0.08, 0.13, 0.2, 0.32, 0.5, 0.8, 1.5, 3.0, 8.0, 61.0];

/// How the energy of a sound is spread over time and pitch. As a list of numbers
/// with length 1, so that the volume doesn't matter.
#[derive(Clone)]
struct Print([f32; BANDS.len() * TIMES.len()]);

impl Print {
    fn of(sound: &Sound) -> Self {
        let mono = sound.mono();
        let mut print = [0.0_f32; BANDS.len() * TIMES.len()];
        for (band, center) in BANDS.into_iter().enumerate() {
            // A band pass filter one octave wide.
            let turn = std::f32::consts::TAU * center / RATE as f32;
            let alpha = turn.sin() * 0.35;
            let (gain, a1, a2) = (
                alpha / (1.0 + alpha),
                -2.0 * turn.cos() / (1.0 + alpha),
                (1.0 - alpha) / (1.0 + alpha),
            );
            let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
            let mut from = 0;
            for (time, end) in TIMES.into_iter().enumerate() {
                let end = (sound.onset + (end * RATE as f32) as usize).min(mono.len());
                let mut energy = 0.0;
                for &x in &mono[from..end] {
                    let y = gain * (x - x2) - a1 * y1 - a2 * y2;
                    (x2, x1, y2, y1) = (x1, x, y1, y);
                    energy += y * y;
                }
                print[time * BANDS.len() + band] = energy.sqrt();
                from = end;
            }
        }
        let length = dot(&print, &print).sqrt().max(1e-12);
        Self(print.map(|value| value / length))
    }

    fn likeness(&self, other: &Self) -> f32 {
        dot(&self.0, &other.0)
    }
}

/// The start of a sound, to find out how two of them fit over each other.
struct Start {
    print: Print,
    /// Where it gets loud, as in [`Sound`].
    onset: usize,
    /// [`steps`] of its first samples of audio.
    steps: Vec<f32>,
}

/// How far the places can be apart where two copies get loud, in samples of audio.
/// The furthest that an MP3 moved it was 45.
const REACH: isize = 96;
/// How much of a start has to fit.
const LOOK: usize = 1024;

impl Start {
    fn of(sound: &Sound) -> Self {
        let mut steps = steps(&sound.mono());
        steps.truncate(sound.onset + REACH as usize + LOOK);
        Self { print: Print::of(sound), onset: sound.onset, steps }
    }

    /// How much later `other` has to start to fit best. `None` when it doesn't
    /// fit at all, which is by far the most common.
    fn lag(&self, other: &Self) -> Option<isize> {
        let head = &other.steps[..other.steps.len().min(LOOK)];
        let first = self.onset as isize - other.onset as isize - REACH;
        let fits: Vec<f32> =
            (first..=first + 2 * REACH).map(|lag| overlap(&self.steps, head, lag)).collect();
        // High sounds can fit half way between two samples of audio and at neither.
        let half = |near: &[f32]| {
            let pair = |inner: usize| near[inner] + near[7 - inner];
            0.637 * pair(3) - 0.212 * pair(2) + 0.127 * pair(1) - 0.091 * pair(0)
        };
        let between = fits.windows(8).enumerate().map(|(index, near)| (index + 3, half(near)));
        let (place, best) = (fits.iter().copied().enumerate().chain(between))
            .map(|(place, fit)| (place, fit.abs()))
            .fold((0, 0.0), |best, new| if new.1 > best.1 { new } else { best });
        let lag = first + place as isize;
        let end = (lag + head.len() as isize).clamp(0, self.steps.len() as isize) as usize;
        let under = &self.steps[(lag.max(0) as usize).min(end)..end];
        let norm = (dot(under, under) * dot(head, head)).sqrt();
        (norm > 0.0 && best / norm >= 0.7).then_some(lag)
    }
}

/// Prints that are less alike belong to different sounds.
const SAME_PRINT: f32 = 0.97;

/// How well two sounds match, from 0 to 1, if the second starts `lag` later.
fn score(a: &Sound, b: &Sound, lag: isize) -> f32 {
    let start = |sound: &Sound| {
        let mut mono = sound.mono();
        mono.truncate(RATE as usize);
        steps(&mono)
    };
    let (x, y) = (start(a), start(b));
    // A tone fits almost as well a few waves away, so the first look is wide.
    let (lag, _) = best_fit(&x, &y, lag, 8, 4);
    let (lag, part) = best_fit(&x, &y, lag, 1, 32);
    let moved = |audio: &[f32]| shifted(audio, lag, part);
    let left = moved(&b.left);
    let right = b.right.as_deref().map(moved);
    compare(a.channels(), [&left, right.as_ref().unwrap_or(&left)])
}

/// Where `y` fits `x` best, near `lag`: the last whole sample of audio before that,
/// and the part after it. Tries `fine` places for each sample up to `reach` away.
fn best_fit(x: &[f32], y: &[f32], lag: isize, reach: i32, fine: i32) -> (isize, f64) {
    // They fit best somewhere between two samples of audio. A high sound that is
    // off by half of one looks like another sound.
    const SIDE: isize = 20;
    let around: Vec<f32> = (-SIDE..=SIDE).map(|near| overlap(x, y, lag + near)).collect();
    let between = |shift: f64| -> f64 {
        let weigh = |(index, value): (usize, &f32)| {
            let x = shift - (index as isize - SIDE) as f64;
            let edge = (x / (SIDE + 2) as f64).clamp(-1.0, 1.0);
            let window = 0.5 + 0.5 * (std::f64::consts::PI * edge).cos();
            f64::from(*value) * sinc(x) * window
        };
        around.iter().enumerate().map(weigh).sum()
    };
    let (mut shift, mut most) = (0.0, 0.0_f64);
    for step in -reach * fine..=reach * fine {
        let at = f64::from(step) / f64::from(fine);
        let value = between(at).abs();
        if value > most {
            (shift, most) = (at, value);
        }
    }
    let whole = shift.floor();
    (lag + whole as isize, shift - whole)
}

/// Audio that starts `lag` and a part of a sample later.
fn shifted(audio: &[f32], lag: isize, part: f64) -> Vec<f32> {
    const HALF: isize = 12;
    let filter: Vec<f32> = (0..2 * HALF)
        .map(|tap| {
            let x = (tap - HALF) as f64 + part;
            let window = 0.5 + 0.5 * (std::f64::consts::PI * x / (HALF + 1) as f64).cos();
            (sinc(x) * window) as f32
        })
        .collect();
    let count = (audio.len() as isize + lag + 1).max(0);
    if part == 0.0 {
        let silence = std::iter::repeat_n(0.0, lag.max(0) as usize);
        return silence.chain(audio.iter().skip(lag.min(0).unsigned_abs()).copied()).collect();
    }
    (0..count).map(|index| overlap(audio, &filter, index - lag - HALF)).collect()
}

/// Compares the waves of sounds that start at the same moment.
fn compare(a: [&[f32]; 2], b: [&[f32]; 2]) -> f32 {
    #[derive(Default, Clone, Copy)]
    struct Sums {
        ab: f32,
        aa: f32,
        bb: f32,
    }
    impl Sums {
        fn add(&mut self, a: &[f32], b: &[f32]) {
            self.ab += dot(a, b);
            self.aa += dot(a, a);
            self.bb += dot(b, b);
        }
        fn score(&self) -> f32 {
            let norm = (self.aa * self.bb).sqrt();
            if norm > 0.0 { self.ab.abs() / norm } else { 0.0 }
        }
    }
    /// A tenth of a second.
    const PIECE: usize = RATE as usize / 10;
    let mut worst = 1.0_f32;
    let detail = a.map(steps);
    let other = b.map(steps);
    for (a, b) in [(a, b), ([&detail[0], &detail[1]], [&other[0], &other[1]])] {
        let pieces = a[0].len().max(b[0].len()).div_ceil(PIECE);
        let mut sums = vec![Sums::default(); pieces];
        for (a, b) in a.into_iter().zip(b) {
            for (piece, sums) in sums.iter_mut().enumerate() {
                let part = |audio: &'_ [f32]| {
                    let end = audio.len().min((piece + 1) * PIECE);
                    end.min(piece * PIECE)..end
                };
                let (a, b) = (&a[part(a)], &b[part(b)]);
                sums.add(a, b);
            }
        }
        let mut all = Sums::default();
        for piece in &sums {
            all.ab += piece.ab;
            all.aa += piece.aa;
            all.bb += piece.bb;
        }
        worst = worst.min(all.score());
        // A loop with one other hit in it is another loop, even if all the rest
        // is the same. Pieces that are nearly silent don't count.
        let loudest = sums.iter().map(|piece| piece.aa.max(piece.bb)).fold(0.0, f32::max);
        let gain = all.bb / all.aa.max(f32::MIN_POSITIVE);
        for piece in sums.iter().filter(|piece| piece.aa.max(piece.bb) > loudest * 0.02) {
            // The volume can differ between the files, but not from piece to piece.
            let (aa, bb) = (piece.aa * gain, piece.bb);
            let volume = (2.0 * (aa * bb).sqrt() / (aa + bb).max(f32::MIN_POSITIVE)).min(1.0);
            // A little is forgiven, because pieces are easier to upset.
            worst = worst.min(piece.score() * volume + 0.04);
        }
    }
    worst.clamp(0.0, 1.0)
}

/// How far a search is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub done: usize,
    pub total: usize,
    /// All files are read, and the ones that are alike are compared.
    pub comparing: bool,
}

/// A running search. Dropping it stops the workers.
pub struct Search {
    shared: Arc<Shared>,
    result: Receiver<Matches>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    done: AtomicUsize,
    total: AtomicUsize,
    comparing: AtomicBool,
}

impl Search {
    /// Compares all `sources` with each other. In a group, the one that comes
    /// first in this list is the first. `wake` is called when there is news.
    pub fn start(
        sources: Vec<Source>,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared::default());
        shared.total.store(sources.len(), Ordering::Relaxed);
        let (sender, result) = channel();
        let work = {
            let shared = Arc::clone(&shared);
            move || run(&sources, &shared, &sender, &wake)
        };
        let worker = std::thread::Builder::new().name("duplicates".to_owned()).spawn(work)?;
        Ok(Self { shared, result, worker: Some(worker) })
    }

    pub fn progress(&self) -> Progress {
        Progress {
            done: self.shared.done.load(Ordering::Relaxed),
            total: self.shared.total.load(Ordering::Relaxed),
            comparing: self.shared.comparing.load(Ordering::Relaxed),
        }
    }

    /// The result, once. `Err` when the search broke off.
    pub fn poll(&self) -> Option<Result<Matches, ()>> {
        use std::sync::mpsc::TryRecvError;
        match self.result.try_recv() {
            Ok(matches) => Some(Ok(matches)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(())),
        }
    }
}

impl Drop for Search {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // Stops after the files it is at. Nothing has to wait for that.
        drop(self.worker.take());
    }
}

/// Decoded sounds that are kept, so that they aren't decoded again to be compared.
const MAX_KEPT: usize = 384 * 1024 * 1024;

enum Heard {
    Failed,
    Silent,
    Sound(Box<Start>, Option<Arc<Sound>>),
}

fn run(
    sources: &[Source],
    shared: &Shared,
    sender: &Sender<Matches>,
    wake: &(impl Fn() + Clone + Send + Sync),
) {
    let kept = AtomicUsize::new(0);
    let heard =
        in_parallel(sources.len(), shared, wake, |index| match Sound::read(&sources[index].path) {
            Err(error) => {
                let path = sources[index].path.display();
                tracing::warn!(%error, %path, "not compared");
                Heard::Failed
            }
            Ok(None) => Heard::Silent,
            Ok(Some(sound)) => {
                let start = Box::new(Start::of(&sound));
                let bytes = sound.bytes();
                let keep = kept.fetch_add(bytes, Ordering::Relaxed) + bytes <= MAX_KEPT;
                Heard::Sound(start, keep.then(|| Arc::new(sound)))
            }
        });
    let of = |wanted: fn(&Heard) -> bool| {
        let found =
            heard.iter().zip(sources).filter(|(heard, _)| heard.as_ref().is_some_and(wanted));
        found.map(|(_, source)| source.id).collect::<Vec<_>>()
    };
    let failed = of(|heard| matches!(heard, Heard::Failed));
    let silent = of(|heard| matches!(heard, Heard::Silent));
    let sound = |index: usize| match &heard[index] {
        Some(Heard::Sound(start, kept)) => Some((start, kept)),
        _ => None,
    };
    let load = |index: usize| -> Option<Arc<Sound>> {
        let (_, kept) = sound(index)?;
        // The file can be gone by now. Then there is nothing to say about it.
        kept.clone().or_else(|| Sound::read(&sources[index].path).ok().flatten().map(Arc::new))
    };

    shared.done.store(0, Ordering::Relaxed);
    shared.comparing.store(true, Ordering::Relaxed);
    let pairs = in_parallel(sources.len(), shared, wake, |a| {
        let mut pairs = Vec::new();
        let Some((start, _)) = sound(a) else { return pairs };
        let mut first = None;
        for b in a + 1..sources.len() {
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
            let Some((other, _)) = sound(b) else { continue };
            if start.print.likeness(&other.print) < SAME_PRINT {
                continue;
            }
            let Some(lag) = start.lag(other) else { continue };
            if first.is_none() {
                first = load(a);
            }
            let (Some(one), Some(two)) = (&first, load(b)) else { continue };
            // What comes after the part that was read can't be compared, but its
            // length can.
            let lengths = (sources[a].duration_ms, sources[b].duration_ms);
            if one.cut != two.cut
                || one.cut && !matches!(lengths, (Some(a), Some(b)) if a.abs_diff(b) < 500)
            {
                continue;
            }
            let score = score(one, &two, lag);
            if score >= LOWEST {
                pairs.push(Pair { a, b, score });
            }
        }
        pairs
    });
    if shared.stop.load(Ordering::Relaxed) {
        return;
    }
    let pairs = pairs.into_iter().flatten().flatten().collect();
    let ids = sources.iter().map(|source| source.id).collect();
    // Fails only when nobody waits for the result any more.
    let _ = sender.send(Matches { ids, pairs, failed, silent });
    wake();
}

/// Does `work` for every number below `count`, on most of the processor. What was
/// not done because of a stop is `None`.
fn in_parallel<T: Send>(
    count: usize,
    shared: &Shared,
    wake: &(impl Fn() + Sync),
    work: impl Fn(usize) -> T + Sync,
) -> Vec<Option<T>> {
    let mut results: Vec<Option<T>> = Vec::new();
    results.resize_with(count, || None);
    let results = Mutex::new(results);
    let next = AtomicUsize::new(0);
    // One is left for the window and for playing.
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(1));
    let one = || {
        while !shared.stop.load(Ordering::Relaxed) {
            let index = next.fetch_add(1, Ordering::Relaxed);
            if index >= count {
                break;
            }
            let result = work(index);
            results.lock().unwrap_or_else(PoisonError::into_inner)[index] = Some(result);
            shared.done.fetch_add(1, Ordering::Relaxed);
            wake();
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..workers.clamp(1, 8) {
            scope.spawn(one);
        }
    });
    results.into_inner().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::{fs, time::Duration};

    use super::*;

    /// Noise that is the same every time, from -1 to 1.
    fn noise(seed: u32) -> impl FnMut() -> f32 {
        let mut state = seed.wrapping_mul(0x9e37_79b9) | 1;
        move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as f32 / u32::MAX as f32 * 2.0 - 1.0
        }
    }

    fn hat(seed: u32) -> Vec<f32> {
        let mut noise = noise(seed);
        (0..11_025).map(|i| 0.8 * noise() * (-(i as f32) / 1500.0).exp()).collect()
    }

    fn kick(pitch: f32) -> Vec<f32> {
        let mut turn = 0.0;
        let wave = (0..22_050).map(|i| {
            let time = i as f32 / 44_100.0;
            turn += std::f32::consts::TAU * pitch * (1.0 + 4.0 * (-time * 40.0).exp()) / 44_100.0;
            0.9 * turn.sin() * (-time * 9.0).exp()
        });
        wave.collect()
    }

    /// A bar with a hat on every eighth, and kicks where they are asked for.
    fn bar(kicks: &[usize]) -> Vec<f32> {
        let mut bar = vec![0.0; 8 * 9000 + 22_050];
        let hits = (0..8).map(|beat| (beat, hat(1))).chain(kicks.iter().map(|&k| (k, kick(50.0))));
        for (beat, hit) in hits {
            for (to, from) in bar[beat * 9000..].iter_mut().zip(hit) {
                *to += from * 0.5;
            }
        }
        bar
    }

    fn sound(audio: &[f32]) -> Sound {
        Sound::trimmed(audio.to_vec(), audio.to_vec(), 44_100, false).unwrap()
    }

    fn match_of(a: &[f32], b: &[f32]) -> f32 {
        let (a, b) = (sound(a), sound(b));
        let (one, two) = (Start::of(&a), Start::of(&b));
        if one.print.likeness(&two.print) < SAME_PRINT {
            return 0.0;
        }
        one.lag(&two).map_or(0.0, |lag| score(&a, &b, lag))
    }

    fn wav(audio: &[f32], channels: u16, rate: u32) -> Vec<u8> {
        let size = audio.len() as u32 * 2 * u32::from(channels);
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((36 + size).to_le_bytes());
        bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0");
        bytes.extend(channels.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 2 * u32::from(channels)).to_le_bytes());
        bytes.extend((2 * channels).to_le_bytes());
        bytes.extend(b"\x10\0data");
        bytes.extend(size.to_le_bytes());
        for value in audio {
            for _ in 0..channels {
                bytes.extend(((value * 32_000.0) as i16).to_le_bytes());
            }
        }
        bytes
    }

    fn wait(search: &Search) -> Matches {
        for _ in 0..3000 {
            if let Some(result) = search.poll() {
                return result.unwrap();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no result");
    }

    #[test]
    fn copies_match_and_other_sounds_do_not() {
        for original in [hat(1), kick(50.0), bar(&[0, 3])] {
            let quieter: Vec<f32> = original.iter().map(|value| value * -0.3).collect();
            // An odd number, so that it is half a sample off at the lower rate.
            let later = [vec![0.0; 2205], original.clone()].concat();
            for copy in [&original, &quieter, &later] {
                let score = match_of(&original, copy);
                assert!(score >= SAME, "{score}");
            }
        }
        for (a, b) in [
            (hat(1), hat(2)),
            (kick(50.0), kick(53.0)),
            (kick(50.0), hat(1)),
            // The same loop with one more hit, or with one in another place.
            (bar(&[0, 3]), bar(&[0, 3, 6])),
            (bar(&[0, 3]), bar(&[0, 4])),
        ] {
            let score = match_of(&a, &b);
            assert!(score < SIMILAR, "{score}");
        }
    }

    #[test]
    fn sides_that_are_opposites_still_have_a_sound() {
        let left = hat(1);
        let right: Vec<f32> = left.iter().map(|value| -value).collect();
        let wide = || Sound::trimmed(left.clone(), right.clone(), 44_100, false).unwrap();
        let start = Start::of(&wide());
        assert_eq!(start.lag(&start), Some(0));
        assert!(score(&wide(), &wide(), 0) >= SAME);
        // With both sides alike it is another sound.
        assert!(score(&wide(), &sound(&left), 0) < SIMILAR);
    }

    #[test]
    fn everybody_in_a_group_matches_its_first() {
        let pair = |a, b, score| Pair { a, b, score };
        let matches = Matches {
            ids: vec![10, 11, 12, 13, 14],
            pairs: vec![pair(0, 1, 0.95), pair(1, 2, 0.99), pair(0, 3, 1.0), pair(2, 4, 0.93)],
            ..Matches::default()
        };
        // 12 is like 11, but not like 10.
        assert_eq!(
            matches.groups(0.94),
            [Group { first: 10, others: vec![(13, 1.0), (11, 0.95)] }]
        );
        assert_eq!(
            matches.groups(0.98),
            [
                Group { first: 10, others: vec![(13, 1.0)] },
                Group { first: 11, others: vec![(12, 0.99)] },
            ]
        );
        assert_eq!(matches.groups(0.9).len(), 2);
    }

    #[test]
    fn a_search_finds_copies_among_files() {
        let dir = tempfile::tempdir().unwrap();
        let files = [
            ("other.wav", wav(&hat(2), 1, 44_100)),
            ("hat.wav", wav(&hat(1), 1, 44_100)),
            ("silent.wav", wav(&[0.0; 4000], 1, 44_100)),
            ("broken.wav", b"not audio".to_vec()),
            ("copy.wav", wav(&[vec![0.0; 3000], hat(1)].concat(), 2, 44_100)),
        ];
        let mut sources = Vec::new();
        for (id, (name, bytes)) in (1..).zip(files) {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            sources.push(Source { id, path, duration_ms: None });
        }
        sources.push(Source { id: 6, path: dir.path().join("gone.wav"), duration_ms: None });
        let search = Search::start(sources, || {}).unwrap();
        let matches = wait(&search);
        assert_eq!((matches.failed.as_slice(), matches.silent.as_slice()), (&[4, 6][..], &[3][..]));
        assert_eq!(matches.compared(), 3);
        let groups = matches.groups(SAME);
        assert_eq!(groups.len(), 1);
        assert_eq!((groups[0].first, groups[0].others[0].0), (2, 5));
        assert!(search.progress().comparing);
        assert_eq!(wait(&Search::start(Vec::new(), || {}).unwrap()).groups(LOWEST), []);
    }

    #[test]
    fn a_search_that_is_dropped_stops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hat.wav");
        fs::write(&path, wav(&hat(1), 1, 44_100)).unwrap();
        let source = |id| Source { id, path: path.clone(), duration_ms: None };
        let search = Search::start((0..100_000).map(source).collect(), || {}).unwrap();
        let shared = Arc::downgrade(&search.shared);
        drop(search);
        for _ in 0..1000 {
            if shared.strong_count() == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("still running");
    }
}
