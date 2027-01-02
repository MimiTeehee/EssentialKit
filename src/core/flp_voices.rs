//! The voices of the built-in synth in the `.flp` preview: one [`SynthVoice`] for
//! each note that sounds, and [`play`], which starts them.
//!
//! All of this runs in the audio thread. A note costs no allocation, and what fades
//! over time is multiplied down from sample to sample, which is cheaper than `exp()`.

use std::f32::consts::{FRAC_2_PI, FRAC_PI_2, TAU};

use super::flp_synth::{MIX_RATE, SynthTimbre};

pub(super) const MAX_SYNTH_VOICES: usize = 40;
const SAMPLE_SECS: f32 = 1.0 / MIX_RATE as f32;
/// Below this a fading value is silence. Much smaller numbers are slow to compute with.
const SILENCE: f32 = 1e-5;

/// One note for the synth, as the schedule has it.
pub(super) struct SynthTrigger {
    pub channel_iid: u16,
    pub timbre: SynthTimbre,
    pub key: u16,
    pub fine_pitch: u8,
    pub pan: u8,
    pub velocity: u8,
    /// `None` is a hit in the step sequencer, which has no length.
    pub length_secs: Option<f32>,
    /// A short tick in place of a drum sample that is missing.
    pub percussion_click: bool,
}

/// Starts a note. A lead has one voice in each channel, which goes on to the new note.
pub(super) fn play(voices: &mut Vec<SynthVoice>, trigger: &SynthTrigger) {
    let new = SynthVoice::trigger(trigger);
    let mut same_channel = voices.iter_mut().filter(|v| v.channel_iid == new.channel_iid);
    match &new.sound {
        Sound::Lead(_) => {
            if let Some(sounding) = same_channel.find(|v| matches!(v.sound, Sound::Lead(_))) {
                sounding.take_over(new);
                return;
            }
        }
        Sound::Drum(hit) if hit.key == CLOSED_HAT || hit.key == PEDAL_HAT => {
            for v in same_channel {
                if matches!(&v.sound, Sound::Drum(d) if d.key == OPEN_HAT) {
                    v.gate = v.gate.min(v.age);
                }
            }
        }
        _ => {}
    }
    if voices.len() >= MAX_SYNTH_VOICES {
        voices.remove(0);
    }
    voices.push(new);
}

/// A note that sounds. Times are counted in samples: adding up seconds in an `f32`
/// makes a long note end too early.
pub(super) struct SynthVoice {
    pub channel_iid: u16,
    sound: Sound,
    age: u32,
    gate: u32,
    release: u32,
    attack_secs: f32,
    /// The loudness that the attack starts from.
    attack_from: f32,
    loudness: f32,
    gain: [f32; 2],
}

enum Sound {
    Plain(Plain),
    Piano(Piano),
    Guitar(Guitar),
    Keys(Keys),
    Organ(Organ),
    Mallet(Mallet),
    Brass(Brass),
    Flute(Flute),
    Choir(Choir),
    Pad(Pad),
    Sub808(Sub808),
    Lead(Lead),
    Strings(Strings),
    Drum(DrumHit),
}

impl SynthVoice {
    fn trigger(req: &SynthTrigger) -> Self {
        let semitones = f32::from(req.key) - 69.0 + (f32::from(req.fine_pitch) - 120.0) / 100.0;
        let freq = (440.0 * 2.0_f32.powf(semitones / 12.0)).clamp(28.0, 9_500.0);
        let velocity = f32::from(req.velocity.min(128)) / 128.0;
        let angle = f32::from(req.pan.min(128)) / 128.0 * FRAC_PI_2;
        let volume = velocity.powf(1.35) * 0.24;
        let gain = [volume * angle.cos(), volume * angle.sin()];

        let mut gate_secs = req.length_secs.unwrap_or(0.12).max(0.04);
        let (sound, attack_secs, release_secs) = if req.percussion_click {
            (Sound::Plain(Plain::new(Wave::Click, 180.0)), 0.001, 0.055)
        } else {
            match req.timbre {
                SynthTimbre::Piano => (Sound::Piano(Piano::new(freq, velocity)), 0.0015, 0.24),
                SynthTimbre::Guitar => (Sound::Guitar(Guitar::new(freq, velocity)), 0.0012, 0.28),
                SynthTimbre::Keys => (Sound::Keys(Keys::new(freq, velocity)), 0.003, 0.28),
                SynthTimbre::Organ => (Sound::Organ(Organ::new(freq)), 0.004, 0.06),
                SynthTimbre::Pluck => (Sound::Plain(Plain::new(Wave::Pluck, freq)), 0.004, 0.14),
                SynthTimbre::Mallet => (Sound::Mallet(Mallet::new(freq, velocity)), 0.0015, 0.35),
                SynthTimbre::Brass => (Sound::Brass(Brass::new(freq, velocity)), 0.032, 0.16),
                SynthTimbre::Flute => (Sound::Flute(Flute::new(freq)), 0.035, 0.14),
                SynthTimbre::Choir => (Sound::Choir(Choir::new(freq)), 0.12, 0.48),
                SynthTimbre::Pad => (Sound::Pad(Pad::new(freq)), 0.18, 0.65),
                SynthTimbre::Sub808 => {
                    let f = if freq > 180.0 { freq * 0.25 } else if freq > 95.0 { freq * 0.5 } else { freq };
                    (Sound::Sub808(Sub808::new(f)), 0.002, 0.18)
                }
                SynthTimbre::Bass => {
                    let freq = if freq > 320.0 { freq * 0.5 } else { freq };
                    (Sound::Plain(Plain::new(Wave::Bass, freq)), 0.004, 0.12)
                }
                SynthTimbre::Lead => {
                    let lead = Lead::new(freq, gain, req.length_secs.unwrap_or(0.0));
                    (Sound::Lead(lead), 0.006, 0.12)
                }
                SynthTimbre::Strings => (Sound::Strings(Strings::new(freq)), 0.11, 0.6),
                SynthTimbre::Bell => (Sound::Plain(Plain::new(Wave::Bell, freq)), 0.004, 0.55),
                SynthTimbre::Drumkit => {
                    // A drum rings for as long as it does, however short its note is.
                    let hit = DrumHit::new(req.key);
                    gate_secs = hit.drum.ring;
                    (Sound::Drum(hit), 0.0005, 0.008)
                }
            }
        };
        Self {
            channel_iid: req.channel_iid,
            sound,
            age: 0,
            gate: samples(gate_secs),
            release: samples(release_secs),
            attack_secs,
            attack_from: 0.0,
            loudness: 0.0,
            gain,
        }
    }

    /// Lets this lead go on to the note of `new`: it glides there if the notes overlap,
    /// and starts again if they don't.
    fn take_over(&mut self, new: Self) {
        let (Sound::Lead(lead), Sound::Lead(next)) = (&mut self.sound, new.sound) else {
            return;
        };
        let same_moment = self.age == 0;
        if same_moment && next.target <= lead.target {
            return; // In a chord the highest note is the melody.
        }
        // One note that ends where the next begins can be a sample too long by rounding.
        let overlap = if same_moment { lead.accent < ACCENT } else { self.age + 2 < lead.written };

        let held = if overlap {
            [Some(Held { freq: lead.target, samples: self.gate }), lead.held]
                .into_iter()
                .flatten()
                .map(|held| Held { samples: held.samples.saturating_sub(self.age), ..held })
                .find(|held| held.samples > new.gate)
        } else {
            None
        };
        let accent = if overlap { lead.accent } else { next.accent };
        self.attack_from = self.loudness * (0.75 + lead.accent) / (0.75 + accent);
        *lead = Lead {
            freq: if overlap { lead.freq } else { next.freq },
            accent,
            held,
            phase: lead.phase,
            filtered: lead.filtered,
            ..next
        };
        self.age = 0;
        self.gate = new.gate;
    }

    pub fn is_done(&self) -> bool {
        self.age >= self.gate.saturating_add(self.release)
    }

    pub fn next_stereo(&mut self) -> (f32, f32) {
        if self.age == self.gate
            && let Sound::Lead(lead) = &mut self.sound
            && let Some(held) = lead.held.take()
        {
            lead.target = held.freq;
            lead.written = held.samples;
            self.gate = held.samples;
        }
        let t = self.age as f32 * SAMPLE_SECS;
        self.loudness = 1.0;
        if t < self.attack_secs {
            self.loudness = self.attack_from + (1.0 - self.attack_from) * t / self.attack_secs;
        }
        if self.age > self.gate {
            let released = (self.age - self.gate) as f32 / self.release as f32;
            self.loudness *= (1.0 - released) * (1.0 - released);
        }
        self.age += 1;

        let (l, r) = match &mut self.sound {
            Sound::Plain(plain) => mono(plain.next(t)),
            Sound::Piano(piano) => mono(piano.next(self.age)),
            Sound::Guitar(guitar) => guitar.next(self.age),
            Sound::Keys(keys) => keys.next(t),
            Sound::Organ(organ) => organ.next(t),
            Sound::Mallet(mallet) => mono(mallet.next(t)),
            Sound::Brass(brass) => mono(brass.next(t)),
            Sound::Flute(flute) => mono(flute.next(t)),
            Sound::Choir(choir) => choir.next(),
            Sound::Pad(pad) => pad.next(t),
            Sound::Sub808(sub) => mono(sub.next(t)),
            Sound::Lead(lead) => mono(lead.next(t, &mut self.gain)),
            Sound::Strings(strings) => strings.next(),
            Sound::Drum(hit) => mono(hit.next(t)),
        };
        (l * self.loudness * self.gain[0], r * self.loudness * self.gain[1])
    }
}

fn mono(sample: f32) -> (f32, f32) {
    (sample, sample)
}

fn samples(secs: f32) -> u32 {
    (secs * MIX_RATE as f32).round() as u32
}

/// What to multiply with at each sample to fade by `e` for `rate` times in a second.
fn fade(rate: f32) -> f32 {
    (-rate * SAMPLE_SECS).exp()
}

/// The step of a one-pole low-pass filter at `hz`.
fn low_pass(hz: f32) -> f32 {
    1.0 - fade(TAU * hz)
}

/// Moves `phase` (0 to 1) on by `step`, which is less than 1.
fn advance(phase: &mut f32, step: f32) {
    *phase += step;
    if *phase >= 1.0 {
        *phase -= 1.0;
    }
}

/// A saw wave. Its jump is rounded off (PolyBLEP), or high notes sound out of tune.
fn saw(phase: f32, step: f32) -> f32 {
    let mut wave = 2.0 * phase - 1.0;
    if phase < step {
        let x = 1.0 - phase / step;
        wave += x * x;
    } else if phase > 1.0 - step {
        let x = 1.0 - (1.0 - phase) / step;
        wave -= x * x;
    }
    wave
}

enum Wave {
    Pluck,
    Bass,
    Bell,
    Click,
}

struct Plain {
    wave: Wave,
    freq: f32,
    phase: f32,
    phase2: f32,
    filtered: f32,
    env: f32,
    env_mul: f32,
    mod_env: f32,
    mod_mul: f32,
    bright: f32,
    ctrl_countdown: u8,
}

impl Plain {
    fn new(wave: Wave, freq: f32) -> Self {
        let (env_mul, mod_mul) = match wave {
            Wave::Click => (fade(38.0), fade(65.0)),
            Wave::Pluck => (fade(3.4), fade(11.0)),
            Wave::Bass => (fade(0.8), 1.0),
            Wave::Bell => (fade(1.8), fade(5.0)),
        };
        Self {
            wave,
            freq,
            phase: 0.0,
            phase2: 0.0,
            filtered: 0.0,
            env: 1.0,
            env_mul,
            mod_env: 1.0,
            mod_mul,
            bright: 0.70,
            ctrl_countdown: 0,
        }
    }

    fn next(&mut self, _t: f32) -> f32 {
        let env = self.env;
        let mod_env = self.mod_env;
        self.env = (self.env * self.env_mul).max(SILENCE);
        self.mod_env = (self.mod_env * self.mod_mul).max(SILENCE);

        if matches!(self.wave, Wave::Click) {
            // Short woody tick for missing sampler files so rhythm stays audible.
            let freq = self.freq * (1.0 + 2.2 * mod_env);
            advance(&mut self.phase, freq * SAMPLE_SECS);
            return (self.phase * TAU).sin() * env * 0.75;
        }
        advance(&mut self.phase, self.freq * SAMPLE_SECS);
        let triangle = 4.0 * (self.phase - 0.5).abs() - 1.0;
        match self.wave {
            Wave::Pluck => {
                // Bright plucked triangle + filtered sawtooth with snappy filter envelope
                if self.ctrl_countdown == 0 {
                    self.ctrl_countdown = 15;
                    self.bright = 0.08 + 0.62 * mod_env;
                } else {
                    self.ctrl_countdown -= 1;
                }
                let raw = (2.0 * self.phase - 1.0) * 0.55 + triangle * 0.45;
                self.filtered += self.bright * (raw - self.filtered);
                self.filtered * (env * 0.8 + 0.2)
            }
            Wave::Bass => {
                // Punchy warm sub + soft saturated 2nd harmonic
                let raw = ((self.phase * TAU).sin() * 0.85 + triangle * 0.35) * 1.35;
                self.filtered += 0.22 * (raw - self.filtered);
                (self.filtered * 1.25).tanh() * (env * 0.35 + 0.65)
            }
            Wave::Bell | Wave::Click => {
                // Shimmering FM bell
                advance(&mut self.phase2, self.freq * 2.005 * SAMPLE_SECS);
                let mod_index = 1.6 * mod_env + 0.15;
                let carrier = (self.phase * TAU + mod_index * (self.phase2 * TAU).sin()).sin();
                // Half a sine for each turn is never negative: without its mean it has no offset.
                let shimmer = ((self.phase * TAU * 0.5).sin() - FRAC_2_PI) * 0.25;
                (carrier * 0.72 + shimmer) * (env * 0.7 + 0.3)
            }
        }
    }
}

const PARTIALS: usize = 16;
const STRIKE_FADE: f32 = 1.0 - 10.0 * SAMPLE_SECS;

/// A sine that fades: a point that turns around zero and is pulled in, which takes four
/// multiplications and no `sin()`.
#[derive(Clone, Copy, Default)]
struct Partial {
    x: f32,
    y: f32,
    turn_x: f32,
    turn_y: f32,
}

/// A struck string: partials that fade each at their own speed.
struct Piano {
    partials: [Partial; PARTIALS],
    /// How many partials can still be heard.
    sounding: usize,
    /// The first moment, in which the string is loudest and the hammer knocks.
    strike: f32,
    knock: f32,
    noise: Noise,
}

impl Piano {
    fn new(freq: f32, velocity: f32) -> Self {
        let mut piano = Self {
            partials: [Partial::default(); PARTIALS],
            sounding: 0,
            strike: 1.0,
            knock: 0.0,
            noise: Noise::new(),
        };
        let height = freq / 261.6;
        // Higher and softer notes have weaker overtones.
        let dullness = 2.2 - 1.3 * velocity + 0.35 * height.log2().clamp(-2.0, 3.0);
        // Strings are stiff, so their overtones are a little too high.
        let stiffness = 0.0004 * height.powf(1.2).max(0.3);
        let fade_rate = 0.65 * height.powf(0.75);
        let mut power = 0.0;
        for i in 0..PARTIALS {
            let n = i as f32 + 1.0;
            let partial = freq * n * ((1.0 + stiffness * n * n) / (1.0 + stiffness)).sqrt();
            if partial > 14_000.0 {
                break;
            }
            // The hammer hits at an eighth of the string, where the 8th partial stands still.
            let level = (n * FRAC_PI_2 * 0.25).sin().abs().max(0.05) * n.powf(-dullness);
            power += level * level;
            let shrink = fade(fade_rate * (1.0 + 0.3 * i as f32));
            let (sin, cos) = (TAU * partial * SAMPLE_SECS).sin_cos();
            // All in step they would add up to a spike.
            piano.partials[i] = Partial {
                x: if i % 4 < 2 { level } else { -level },
                y: 0.0,
                turn_x: cos * shrink,
                turn_y: sin * shrink,
            };
            piano.sounding = i + 1;
        }
        let even = 0.85 / power.sqrt();
        piano.partials.iter_mut().for_each(|p| p.x *= even);
        piano
    }

    fn next(&mut self, age: u32) -> f32 {
        if age.is_multiple_of(256) {
            while let Some(last) = self.partials[..self.sounding].last()
                && last.x.abs() + last.y.abs() < 1e-4
            {
                self.sounding -= 1;
            }
        }
        let mut string = 0.0;
        for p in &mut self.partials[..self.sounding] {
            let x = p.x * p.turn_x - p.y * p.turn_y;
            p.y = p.x * p.turn_y + p.y * p.turn_x;
            p.x = x;
            string += p.y;
        }
        self.strike = (self.strike * STRIKE_FADE).max(SILENCE);
        self.knock += 0.12 * (self.noise.next() - self.knock);
        let hammer = self.strike * self.strike * self.strike;
        string * (0.7 + 0.5 * self.strike) + self.knock * hammer * hammer * 0.5
    }
}

const GUITAR_PARTIALS: usize = 14;
const PICK_FADE: f32 = 1.0 - 18.0 * SAMPLE_SECS;

/// A plucked guitar string: pick-position comb shaping at ~1/5 string length,
/// warm body resonance, crisp pick transient, and progressive high-partial decay.
struct Guitar {
    partials: [Partial; GUITAR_PARTIALS],
    sounding: usize,
    pick: f32,
    body_lp: f32,
    noise: Noise,
}

impl Guitar {
    fn new(freq: f32, velocity: f32) -> Self {
        let mut g = Self {
            partials: [Partial::default(); GUITAR_PARTIALS],
            sounding: 0,
            pick: 1.0,
            body_lp: 0.0,
            noise: Noise::new(),
        };
        let height = freq / 196.0; // relative to open G3
        let brightness = 1.55 - 0.65 * velocity + 0.25 * height.log2().clamp(-1.5, 2.5);
        let base_fade = 0.85 * height.powf(0.65);
        let pick_pos = 0.19_f32; // bridge-neck sweet spot
        let mut power = 0.0;
        for i in 0..GUITAR_PARTIALS {
            let n = i as f32 + 1.0;
            let partial = freq * n * (1.0 + 0.00015 * n * n).sqrt();
            if partial > 12_000.0 {
                break;
            }
            let comb = (std::f32::consts::PI * n * pick_pos).sin().abs().max(0.08);
            let level = comb * n.powf(-brightness);
            power += level * level;
            let shrink = fade(base_fade * (1.0 + 0.42 * i as f32));
            let (sin, cos) = (TAU * partial * SAMPLE_SECS).sin_cos();
            g.partials[i] = Partial {
                x: if i % 2 == 0 { level } else { -level },
                y: 0.0,
                turn_x: cos * shrink,
                turn_y: sin * shrink,
            };
            g.sounding = i + 1;
        }
        let norm = 0.88 / power.max(1e-6).sqrt();
        g.partials.iter_mut().for_each(|p| p.x *= norm);
        g
    }

    fn next(&mut self, age: u32) -> (f32, f32) {
        if age.is_multiple_of(256) {
            while let Some(last) = self.partials[..self.sounding].last()
                && last.x.abs() + last.y.abs() < 1e-4
            {
                self.sounding -= 1;
            }
        }
        let mut string = 0.0;
        for p in &mut self.partials[..self.sounding] {
            let x = p.x * p.turn_x - p.y * p.turn_y;
            p.y = p.x * p.turn_y + p.y * p.turn_x;
            p.x = x;
            string += p.y;
        }
        self.pick = (self.pick * PICK_FADE).max(SILENCE);
        let transient = self.noise.next() * self.pick * self.pick * 0.28;
        // Subtle body warmth
        self.body_lp += 0.18 * (string - self.body_lp);
        let main = string * 0.78 + self.body_lp * 0.32 + transient;
        // Very slight stereo width
        (main * 1.02, main * 0.96 + self.body_lp * 0.06)
    }
}

/// Electric piano / Rhodes: warm sine body + soft FM tine strike + gentle stereo tremolo.
struct Keys {
    freq: f32,
    phase: f32,
    tine_phase: f32,
    tine_amt: f32,
    tine_env: f32,
    tine_mul: f32,
    decay_env: f32,
    decay_mul: f32,
}

impl Keys {
    fn new(freq: f32, velocity: f32) -> Self {
        Self {
            freq,
            phase: 0.0,
            tine_phase: 0.0,
            tine_amt: 0.55 + 0.65 * velocity,
            tine_env: 1.0,
            tine_mul: fade(14.0),
            decay_env: 1.0,
            decay_mul: fade(1.15),
        }
    }

    fn next(&mut self, t: f32) -> (f32, f32) {
        let step = self.freq * SAMPLE_SECS;
        advance(&mut self.phase, step);
        advance(&mut self.tine_phase, (self.freq * 7.0).min(12_000.0) * SAMPLE_SECS);
        let (s1, c1) = (self.phase * TAU).sin_cos();
        let body = s1 * 0.72 + (2.0 * s1 * c1) * 0.22;
        let tine = (self.tine_phase * TAU).sin() * self.tine_env * 0.16 * self.tine_amt;
        let decay = self.decay_env * 0.55 + 0.45;
        self.tine_env = (self.tine_env * self.tine_mul).max(SILENCE);
        self.decay_env = (self.decay_env * self.decay_mul).max(SILENCE);
        let pan_lfo = (t * 4.2 * TAU).sin() * 0.16;
        let sig = (body + tine) * decay * 0.85;
        (sig * (1.0 - pan_lfo), sig * (1.0 + pan_lfo))
    }
}

/// Hammond-style tonewheel organ: drawbars 1, 2, 3, 4, 6, 8 computed via Chebyshev
/// recurrence from a single `sin_cos()` + subtle stereo rotary shimmer.
struct Organ {
    freq: f32,
    phase: f32,
}

impl Organ {
    fn new(freq: f32) -> Self {
        Self { freq, phase: 0.0 }
    }

    fn next(&mut self, t: f32) -> (f32, f32) {
        advance(&mut self.phase, self.freq * SAMPLE_SECS);
        let (s1, c1) = (self.phase * TAU).sin_cos();
        let s2 = 2.0 * s1 * c1;
        let c2 = 2.0 * c1 * c1 - 1.0;
        let s3 = 2.0 * s2 * c1 - s1;
        let c3 = 2.0 * c2 * c1 - c1;
        let s4 = 2.0 * s2 * c2;
        let c4 = 2.0 * c2 * c2 - 1.0;
        let s6 = 2.0 * s3 * c3;
        let s8 = 2.0 * s4 * c4;
        let s = (s1 * 0.42 + s2 * 0.26 + s3 * 0.18 + s4 * 0.10 + s6 * 0.06 + s8 * 0.04) * 1.12;
        let rot = (t * 5.8 * TAU).sin() * 0.14;
        (s * (1.0 - rot), s * (1.0 + rot))
    }
}

/// Marimba / Vibraphone / Kalimba: rounded fundamental + fast-decaying ~3.98x woody overtone.
struct Mallet {
    freq: f32,
    phase: f32,
    over_phase: f32,
    bright: f32,
    body_env: f32,
    body_mul: f32,
    bar_env: f32,
    bar_mul: f32,
    knock_env: f32,
    knock_mul: f32,
    noise: Noise,
}

impl Mallet {
    fn new(freq: f32, velocity: f32) -> Self {
        Self {
            freq,
            phase: 0.0,
            over_phase: 0.0,
            bright: 0.4 + 0.5 * velocity,
            body_env: 1.0,
            body_mul: fade(3.6),
            bar_env: 1.0,
            bar_mul: fade(16.0),
            knock_env: 1.0,
            knock_mul: fade(95.0),
            noise: Noise::new(),
        }
    }

    fn next(&mut self, _t: f32) -> f32 {
        advance(&mut self.phase, self.freq * SAMPLE_SECS);
        advance(&mut self.over_phase, (self.freq * 3.98).min(13_000.0) * SAMPLE_SECS);
        let body = (self.phase * TAU).sin() * self.body_env;
        let bar = (self.over_phase * TAU).sin() * self.bar_env * 0.34 * self.bright;
        let knock = self.noise.next() * self.knock_env * 0.12;
        self.body_env = (self.body_env * self.body_mul).max(SILENCE);
        self.bar_env = (self.bar_env * self.bar_mul).max(SILENCE);
        self.knock_env = (self.knock_env * self.knock_mul).max(SILENCE);
        (body * 0.86 + bar + knock) * 1.05
    }
}

/// Warm brass / horns: detuned saw+pulse with swelling low-pass filter envelope (control-rate cutoff).
struct Brass {
    left: Saw,
    right: Saw,
    filtered: [f32; 2],
    base_lp: f32,
    open_amt: f32,
    lp_a: f32,
    env: f32,
    env_mul: f32,
    ctrl_countdown: u8,
}

impl Brass {
    fn new(freq: f32, velocity: f32) -> Self {
        let step = freq * SAMPLE_SECS;
        let base_lp = (freq * 1.8).clamp(450.0, 2600.0);
        Self {
            left: Saw { phase: 0.0, step: step * 0.9975 },
            right: Saw { phase: 0.41, step: step * 1.0025 },
            filtered: [0.0; 2],
            base_lp,
            open_amt: 0.55 + 0.45 * velocity,
            lp_a: low_pass(base_lp),
            env: 1.0,
            env_mul: fade(1.4),
            ctrl_countdown: 0,
        }
    }

    fn next(&mut self, t: f32) -> f32 {
        if self.ctrl_countdown == 0 {
            self.ctrl_countdown = 31;
            let swell = (t / 0.065).min(1.0) * (self.env * 0.65 + 0.35);
            let cutoff = (self.base_lp + 3600.0 * swell * self.open_amt).min(9500.0);
            self.lp_a = low_pass(cutoff);
        } else {
            self.ctrl_countdown -= 1;
        }
        self.env = (self.env * self.env_mul).max(SILENCE);
        let raw = (self.left.next() + self.right.next()) * 0.48;
        self.filtered[0] += self.lp_a * (raw - self.filtered[0]);
        self.filtered[1] += self.lp_a * (self.filtered[0] - self.filtered[1]);
        self.filtered[1] * 1.65
    }
}

/// Flute / woodwind: clean fundamental + soft 2nd/3rd harmonics + subtle breath chiff + vibrato.
struct Flute {
    freq: f32,
    phase: f32,
    breath_lp: f32,
    chiff_env: f32,
    chiff_mul: f32,
    noise: Noise,
}

impl Flute {
    fn new(freq: f32) -> Self {
        Self {
            freq,
            phase: 0.0,
            breath_lp: 0.0,
            chiff_env: 1.0,
            chiff_mul: fade(18.0),
            noise: Noise::new(),
        }
    }

    fn next(&mut self, t: f32) -> f32 {
        let vib = if t > 0.18 {
            ((t - 0.18) / 0.25).min(1.0) * 0.006 * ((t - 0.18) * 5.2 * TAU).sin()
        } else {
            0.0
        };
        advance(&mut self.phase, self.freq * (1.0 + vib) * SAMPLE_SECS);
        let (s1, c1) = (self.phase * TAU).sin_cos();
        let s2 = 2.0 * s1 * c1;
        let s3 = 2.0 * s2 * c1 - s1;
        let tone = s1 * 0.78 + s2 * 0.18 + s3 * 0.06;
        self.breath_lp += 0.18 * (self.noise.next() - self.breath_lp);
        let chiff = self.breath_lp * (self.chiff_env * 0.16 + 0.03);
        self.chiff_env = (self.chiff_env * self.chiff_mul).max(SILENCE);
        (tone + chiff) * 0.92
    }
}

/// Stereo choir / vocal formant synth using dual bandpass-like formant poles.
struct Choir {
    left: Saw,
    right: Saw,
    f1: [f32; 2],
    f2: [f32; 2],
    f1_a: f32,
    f2_a: f32,
}

impl Choir {
    fn new(freq: f32) -> Self {
        let step = freq * SAMPLE_SECS;
        Self {
            left: Saw { phase: 0.12, step: step * 0.996 },
            right: Saw { phase: 0.63, step: step * 1.004 },
            f1: [0.0; 2],
            f2: [0.0; 2],
            f1_a: low_pass(720.0),
            f2_a: low_pass(1280.0),
        }
    }

    fn next(&mut self) -> (f32, f32) {
        let l_raw = self.left.next();
        let r_raw = self.right.next();
        self.f1[0] += self.f1_a * (l_raw - self.f1[0]);
        self.f2[0] += self.f2_a * (self.f1[0] - self.f2[0]);
        self.f1[1] += self.f1_a * (r_raw - self.f1[1]);
        self.f2[1] += self.f2_a * (self.f1[1] - self.f2[1]);
        let l = (self.f1[0] * 0.45 + self.f2[0] * 0.55) * 1.22;
        let r = (self.f1[1] * 0.45 + self.f2[1] * 0.55) * 1.22;
        (l, r)
    }
}

/// Lush detuned ambient stereo pad with gentle low-pass movement (control-rate cutoff).
struct Pad {
    a: Saw,
    b: Saw,
    c: Saw,
    lp: [f32; 4],
    base_hz: f32,
    lp_a: f32,
    ctrl_countdown: u8,
}

impl Pad {
    fn new(freq: f32) -> Self {
        let step = freq * SAMPLE_SECS;
        let base_hz = (950.0 + freq * 1.4).min(3800.0);
        Self {
            a: Saw { phase: 0.0, step: step * 0.994 },
            b: Saw { phase: 0.33, step },
            c: Saw { phase: 0.67, step: step * 1.006 },
            lp: [0.0; 4],
            base_hz,
            lp_a: low_pass(base_hz),
            ctrl_countdown: 0,
        }
    }

    fn next(&mut self, t: f32) -> (f32, f32) {
        if self.ctrl_countdown == 0 {
            self.ctrl_countdown = 31;
            self.lp_a = low_pass((self.base_hz + 600.0 * (t * 0.7 * TAU).sin()).max(320.0));
        } else {
            self.ctrl_countdown -= 1;
        }
        let mid = self.b.next() * 0.55;
        let l = self.a.next() * 0.45 + mid;
        let r = self.c.next() * 0.45 + mid;
        let a = self.lp_a;
        self.lp[0] += a * (l - self.lp[0]);
        self.lp[1] += a * (self.lp[0] - self.lp[1]);
        self.lp[2] += a * (r - self.lp[2]);
        self.lp[3] += a * (self.lp[2] - self.lp[3]);
        (self.lp[1] * 1.15, self.lp[3] * 1.15)
    }
}

/// Pitched 808 sub bass: clean sine body with punchy initial pitch drop + gentle soft-clip.
struct Sub808 {
    freq: f32,
    phase: f32,
    pitch_env: f32,
    pitch_mul: f32,
    amp_env: f32,
    amp_mul: f32,
}

impl Sub808 {
    fn new(freq: f32) -> Self {
        Self {
            freq: freq.clamp(28.0, 140.0),
            phase: 0.0,
            pitch_env: 1.0,
            pitch_mul: fade(36.0),
            amp_env: 1.0,
            amp_mul: fade(0.75),
        }
    }

    fn next(&mut self, _t: f32) -> f32 {
        let pitch = 1.0 + 1.85 * self.pitch_env;
        let amp = self.amp_env * 0.3 + 0.7;
        self.pitch_env = (self.pitch_env * self.pitch_mul).max(SILENCE);
        self.amp_env = (self.amp_env * self.amp_mul).max(SILENCE);
        advance(&mut self.phase, self.freq * pitch * SAMPLE_SECS);
        let raw = (self.phase * TAU).sin() * 1.32;
        raw.tanh() * amp * 0.9
    }
}

/// How much louder a lead note starts than it goes on.
const ACCENT: f32 = 0.25;
const ACCENT_FADE: f32 = 1.0 - 9.0 * SAMPLE_SECS;
/// How far a lead moves in one sample towards the note it glides to.
const GLIDE: f32 = SAMPLE_SECS / 0.015;
const GAIN_GLIDE: f32 = SAMPLE_SECS / 0.004;

/// A lead that plays one note at a time.
struct Lead {
    freq: f32,
    target: f32,
    target_gain: [f32; 2],
    /// The length of the note in samples, zero for a step hit.
    written: u32,
    /// A longer note under this one, to go back to.
    held: Option<Held>,
    accent: f32,
    phase: f32,
    brightness: f32,
    filtered: [f32; 2],
}

#[derive(Clone, Copy)]
struct Held {
    freq: f32,
    samples: u32,
}

impl Lead {
    fn new(freq: f32, gain: [f32; 2], length_secs: f32) -> Self {
        Self {
            freq,
            target: freq,
            target_gain: gain,
            written: samples(length_secs),
            held: None,
            accent: ACCENT,
            phase: 0.0,
            brightness: low_pass((1_300.0 + 3.0 * freq).min(9_000.0)),
            filtered: [0.0; 2],
        }
    }

    fn next(&mut self, t: f32, gain: &mut [f32; 2]) -> f32 {
        for (gain, target) in gain.iter_mut().zip(self.target_gain) {
            *gain += GAIN_GLIDE * (target - *gain);
        }
        self.freq += GLIDE * (self.target - self.freq);
        let mut freq = self.freq;
        if t > 0.3 {
            let depth = ((t - 0.3) / 0.4).min(1.0) * 0.007;
            freq *= 1.0 + depth * ((t - 0.3) * 5.3 * TAU).sin();
        }
        let step = freq * SAMPLE_SECS;
        advance(&mut self.phase, step);
        let mut half_turn = self.phase;
        advance(&mut half_turn, 0.5);
        let wave = saw(self.phase, step);
        let square = wave - saw(half_turn, step);

        let open = (self.brightness + self.accent).min(0.95);
        self.filtered[0] += open * (wave * 0.6 + square * 0.4 - self.filtered[0]);
        self.filtered[1] += open * (self.filtered[0] - self.filtered[1]);
        let level = 0.75 + self.accent;
        self.accent = (self.accent * ACCENT_FADE).max(SILENCE);
        self.filtered[1] * level
    }
}

/// A string section: three saws a little out of tune, one of them left and one right.
struct Strings {
    left: Saw,
    middle: Saw,
    right: Saw,
    brightness: f32,
    filtered: [f32; 4],
}

struct Saw {
    phase: f32,
    step: f32,
}

impl Saw {
    fn next(&mut self) -> f32 {
        advance(&mut self.phase, self.step);
        saw(self.phase, self.step)
    }
}

impl Strings {
    fn new(freq: f32) -> Self {
        let step = freq * SAMPLE_SECS;
        Self {
            left: Saw { phase: 0.0, step: step * 0.9962 },
            middle: Saw { phase: 0.37, step },
            right: Saw { phase: 0.71, step: step * 1.0041 },
            brightness: low_pass((1_500.0 + 2.0 * freq).min(8_000.0)),
            filtered: [0.0; 4],
        }
    }

    fn next(&mut self) -> (f32, f32) {
        let middle = self.middle.next() * 0.72;
        let left = self.left.next() * 0.38 + middle;
        let right = self.right.next() * 0.38 + middle;
        let state = &mut self.filtered;
        state[0] += self.brightness * (left - state[0]);
        state[1] += self.brightness * (state[0] - state[1]);
        state[2] += self.brightness * (right - state[2]);
        state[3] += self.brightness * (state[2] - state[3]);
        (state[1], state[3])
    }
}

const CLOSED_HAT: u16 = 42;
const PEDAL_HAT: u16 = 44;
const OPEN_HAT: u16 = 46;

/// What a drum is made of: a tone, noise, or both.
#[derive(Clone, Copy)]
struct Drum {
    tone: Tone,
    noise: Hiss,
    /// Seconds until it can't be heard any more.
    ring: f32,
}

#[derive(Clone, Copy)]
struct Tone {
    level: f32,
    hz: f32,
    /// A second, weaker tone, as a multiple of `hz`.
    overtone: f32,
    fade: f32,
    /// How much higher it starts, as a multiple of `hz`, and how fast that is over.
    drop: f32,
    drop_fade: f32,
}

/// Noise between two frequencies.
#[derive(Clone, Copy)]
struct Hiss {
    level: f32,
    from: f32,
    to: f32,
    fade: f32,
    /// Several hands or jingles, which don't hit at the very same moment.
    scattered: bool,
}

const fn tone(level: f32, hz: f32, overtone: f32, fade: f32) -> Tone {
    Tone { level, hz, overtone, fade, drop: 0.0, drop_fade: 0.0 }
}

const fn hiss(level: f32, from: f32, to: f32, fade: f32) -> Hiss {
    Hiss { level, from, to, fade, scattered: false }
}

const NO_TONE: Tone = tone(0.0, 0.0, 0.0, 0.0);
const NO_HISS: Hiss = hiss(0.0, 0.0, 0.0, 0.0);

/// The drum on a key of the General MIDI drum map, which goes from 35 to 59.
fn drum_on(key: u16) -> Drum {
    match key {
        // Kick
        35 | 36 => Drum {
            tone: Tone { drop: 4.0, drop_fade: 38.0, ..tone(1.3, 48.0, 2.0, 9.0) },
            noise: hiss(0.3, 800.0, 4_000.0, 160.0),
            ring: 0.6,
        },
        // Rim
        37 => Drum {
            tone: tone(1.0, 480.0, 3.5, 70.0),
            noise: hiss(0.5, 1_500.0, 16_000.0, 110.0),
            ring: 0.1,
        },
        // Snare
        38 | 40 => {
            let hz = if key == 38 { 185.0 } else { 215.0 };
            Drum {
                tone: Tone { drop: 0.6, drop_fade: 45.0, ..tone(0.8, hz, 1.78, 22.0) },
                noise: hiss(1.0, 1_200.0, 9_000.0, 15.0),
                ring: 0.45,
            }
        }
        // Clap
        39 => Drum {
            tone: NO_TONE,
            noise: Hiss { scattered: true, ..hiss(2.0, 900.0, 3_500.0, 17.0) },
            ring: 0.4,
        },
        // Toms
        41 | 43 | 45 | 47 | 48 | 50 => {
            let hz = 80.0 * 2.0_f32.powf(f32::from(key - 41) / 7.0);
            Drum {
                tone: Tone { drop: 0.7, drop_fade: 22.0, ..tone(1.1, hz, 1.5, 7.5) },
                noise: hiss(0.2, 500.0, 4_000.0, 60.0),
                ring: 0.8,
            }
        }
        CLOSED_HAT | PEDAL_HAT => {
            Drum { tone: NO_TONE, noise: hiss(1.5, 8_000.0, 16_000.0, 55.0), ring: 0.13 }
        }
        OPEN_HAT => Drum { tone: NO_TONE, noise: hiss(1.5, 8_000.0, 16_000.0, 8.0), ring: 0.8 },
        // Crash, china and splash
        49 | 52 | 55 | 57 => {
            Drum { tone: NO_TONE, noise: hiss(1.1, 4_500.0, 16_000.0, 3.2), ring: 2.0 }
        }
        // Ride
        51 | 53 | 59 => Drum {
            tone: tone(0.4, 3_150.0, 1.47, 4.0),
            noise: hiss(0.7, 7_000.0, 16_000.0, 6.0),
            ring: 1.6,
        },
        // Cowbell
        56 => Drum {
            tone: tone(1.0, 555.0, 1.52, 13.0),
            noise: NO_HISS,
            ring: 0.5,
        },
        // Tambourine
        _ => Drum {
            tone: NO_TONE,
            noise: Hiss { scattered: true, ..hiss(1.3, 6_000.0, 16_000.0, 20.0) },
            ring: 0.35,
        },
    }
}

struct DrumHit {
    key: u16,
    drum: Drum,
    phases: [f32; 2],
    tone: f32,
    tone_fade: f32,
    drop_env: f32,
    drop_mul: f32,
    noise_env: f32,
    noise_mul: f32,
    rumble: f32,
    rumble_step: f32,
    filtered: f32,
    filter_step: f32,
    noise: Noise,
}

impl DrumHit {
    fn new(key: u16) -> Self {
        // Kits are also laid out some octaves up or down: the same note is the same drum.
        let key = if (35..=59).contains(&key) { key } else { 36 + key % 12 };
        let drum = drum_on(key);
        Self {
            key,
            drum,
            phases: [0.0; 2],
            tone: drum.tone.level,
            tone_fade: fade(drum.tone.fade),
            drop_env: 1.0,
            drop_mul: fade(drum.tone.drop_fade),
            noise_env: 1.0,
            noise_mul: fade(drum.noise.fade),
            rumble: 0.0,
            rumble_step: low_pass(drum.noise.from),
            filtered: 0.0,
            filter_step: low_pass(drum.noise.to),
            noise: Noise::new(),
        }
    }

    fn next(&mut self, t: f32) -> f32 {
        let Drum { tone, noise, .. } = &self.drum;
        let mut out = 0.0;
        if tone.level > 0.0 {
            let hz = tone.hz * (1.0 + tone.drop * self.drop_env);
            self.drop_env = (self.drop_env * self.drop_mul).max(SILENCE);
            advance(&mut self.phases[0], hz * SAMPLE_SECS);
            advance(&mut self.phases[1], hz * tone.overtone * SAMPLE_SECS);
            let [low, high] = self.phases.map(|phase| (phase * TAU).sin());
            out += (low * 0.7 + high * 0.3) * self.tone;
            self.tone = (self.tone * self.tone_fade).max(SILENCE);
        }
        if noise.level > 0.0 {
            self.filtered += self.filter_step * (self.noise.next() - self.filtered);
            self.rumble += self.rumble_step * (self.filtered - self.rumble);
            // Three quick hits, and the last of them rings.
            let env = if noise.scattered && t < 0.03 {
                (-(t % 0.01 * 8.0) * noise.fade).exp()
            } else {
                let e = self.noise_env;
                self.noise_env = (self.noise_env * self.noise_mul).max(SILENCE);
                e
            };
            out += (self.filtered - self.rumble) * noise.level * env;
        }
        out
    }
}

/// White noise that is the same each time a project is played.
struct Noise(u32);

impl Noise {
    fn new() -> Self {
        Self(0x9E37_79B9)
    }

    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0 as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [SynthTimbre; 16] = SynthTimbre::ALL;

    fn note(timbre: SynthTimbre, key: u16, length_secs: Option<f32>) -> SynthTrigger {
        SynthTrigger {
            channel_iid: 0,
            timbre,
            key,
            fine_pitch: 120,
            pan: 64,
            velocity: 100,
            length_secs,
            percussion_click: false,
        }
    }

    /// Plays on for `secs` as the mixer does, and gives the left side.
    fn render(voices: &mut Vec<SynthVoice>, secs: f32) -> Vec<f32> {
        (0..samples(secs))
            .map(|_| {
                let left = voices.iter_mut().map(|v| v.next_stereo().0).sum();
                voices.retain(|v| !v.is_done());
                left
            })
            .collect()
    }

    fn peak(sound: &[f32]) -> f32 {
        sound.iter().fold(0.0, |most, x| most.max(x.abs()))
    }

    fn rms(sound: &[f32]) -> f32 {
        (sound.iter().map(|x| x * x).sum::<f32>() / sound.len() as f32).sqrt()
    }

    fn biggest_jump(sound: &[f32]) -> f32 {
        sound.windows(2).fold(0.0, |most, pair| most.max((pair[1] - pair[0]).abs()))
    }

    /// How often the sound swings up through zero in a second.
    fn swings(sound: &[f32]) -> f32 {
        let ups = sound.windows(2).filter(|pair| pair[0] < 0.0 && pair[1] >= 0.0).count();
        ups as f32 / (sound.len() as f32 * SAMPLE_SECS)
    }

    fn lead_hz(voices: &[SynthVoice]) -> f32 {
        assert_eq!(voices.len(), 1, "a lead plays one note at a time");
        match &voices[0].sound {
            Sound::Lead(lead) => lead.freq,
            _ => panic!("not a lead"),
        }
    }

    #[test]
    fn a_lead_plays_one_note_at_a_time_and_glides_only_when_notes_overlap() {
        let (low, high) = (261.6, 392.0);
        for (length, glides) in [(0.6, true), (0.5, false), (0.45, false)] {
            let mut voices = Vec::new();
            play(&mut voices, &note(SynthTimbre::Lead, 60, Some(length)));
            let mut sound = render(&mut voices, 0.5);
            let steady = biggest_jump(&sound);
            play(&mut voices, &note(SynthTimbre::Lead, 67, Some(0.5)));
            sound.extend(render(&mut voices, 0.01));
            let hz = lead_hz(&voices);
            if glides {
                assert!(hz > low + 20.0 && hz < high - 20.0, "{hz} is not on its way");
            } else {
                assert!((hz - high).abs() < 1.0, "{hz} should be there at once");
            }
            sound.extend(render(&mut voices, 0.2));
            assert!((lead_hz(&voices) - high).abs() < 1.0);
            assert!(biggest_jump(&sound) < steady * 1.2, "the new note clicks");
            render(&mut voices, 1.0);
            assert!(voices.is_empty());
        }
    }

    #[test]
    fn a_lead_goes_back_to_a_longer_note_and_plays_the_top_of_a_chord() {
        let mut voices = Vec::new();
        play(&mut voices, &note(SynthTimbre::Lead, 60, Some(1.0)));
        render(&mut voices, 0.2);
        play(&mut voices, &note(SynthTimbre::Lead, 67, Some(0.2)));
        render(&mut voices, 0.15);
        assert!((lead_hz(&voices) - 392.0).abs() < 1.0);
        render(&mut voices, 0.25);
        assert!((lead_hz(&voices) - 261.6).abs() < 1.0);

        let mut voices = Vec::new();
        for key in [60, 67, 64] {
            play(&mut voices, &note(SynthTimbre::Lead, key, Some(1.0)));
        }
        assert!((lead_hz(&voices) - 392.0).abs() < 1.0);
    }

    #[test]
    fn another_sound_or_channel_does_not_take_a_note_away() {
        let mut voices = Vec::new();
        play(&mut voices, &note(SynthTimbre::Piano, 60, Some(1.0)));
        play(&mut voices, &note(SynthTimbre::Lead, 64, Some(1.0)));
        play(&mut voices, &SynthTrigger { channel_iid: 1, ..note(SynthTimbre::Lead, 67, None) });
        assert_eq!(voices.len(), 3);
        for key in 0..100 {
            play(&mut voices, &note(SynthTimbre::Strings, key, Some(9.0)));
        }
        assert_eq!(voices.len(), MAX_SYNTH_VOICES);
    }

    #[test]
    fn the_key_picks_the_drum_and_a_step_hit_rings_out() {
        let hit = |key| {
            let mut voices = Vec::new();
            play(&mut voices, &note(SynthTimbre::Drumkit, key, None));
            render(&mut voices, 3.0)
        };
        let (kick, snare, hat) = (hit(36), hit(38), hit(42));
        let start = samples(0.08) as usize;
        let [kick_hz, snare_hz, hat_hz] = [&kick, &snare, &hat].map(|s| swings(&s[..start]));
        assert!(kick_hz * 4.0 < snare_hz && snare_hz * 1.3 < hat_hz);
        for octave in [12, 24, 60, 72] {
            assert_eq!(hit(octave), kick);
            assert_eq!(hit(octave + 2), snare);
            assert_eq!(hit(octave + 6), hat);
        }

        // A crash still sounds a second after a hit that has no length.
        let crash = hit(49);
        assert!(rms(&crash[samples(1.0) as usize..samples(1.1) as usize]) > 0.0005);
        assert_eq!(crash.last(), Some(&0.0));
    }

    #[test]
    fn a_closed_hat_stops_an_open_one() {
        let mut voices = Vec::new();
        play(&mut voices, &note(SynthTimbre::Drumkit, OPEN_HAT, None));
        render(&mut voices, 0.1);
        play(&mut voices, &note(SynthTimbre::Drumkit, CLOSED_HAT, None));
        render(&mut voices, 0.01);
        assert_eq!(voices.len(), 1);
    }

    #[test]
    fn all_sounds_are_clean_and_about_equally_loud() {
        for timbre in ALL {
            for key in [36, 48, 60, 72] {
                let mut voices = Vec::new();
                play(&mut voices, &note(timbre, key, Some(0.5)));
                let sound = render(&mut voices, 3.0);
                let what = format!("{timbre:?} on {key}");
                assert!(voices.is_empty(), "{what} never ends");
                assert!(sound.iter().all(|x| x.is_finite()), "{what}");
                let peak = peak(&sound);
                assert!((0.08..0.35).contains(&peak), "{what} has a peak of {peak}");
                let offset = sound.iter().sum::<f32>() / sound.len() as f32;
                assert!(offset.abs() < 0.0005, "{what} is off center by {offset}");
                if timbre != SynthTimbre::Drumkit {
                    let loudness = rms(&sound[..samples(0.5) as usize]);
                    assert!((0.025..0.1).contains(&loudness), "{what} has a loudness of {loudness}");
                }
            }
            for key in [0, 20, 100, 131, u16::MAX] {
                let mut voices = Vec::new();
                play(&mut voices, &note(timbre, key, None));
                let sound = render(&mut voices, 0.3);
                assert!(sound.iter().all(|x| x.is_finite()) && peak(&sound) < 0.6);
            }
        }
    }
}
