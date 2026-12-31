//! Picks what each plugin in an `.flp` should sound like in the preview: from its
//! name if that says it, or else from its notes.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{
    flp_parser::{
        CHANNEL_TYPE_AUDIO_CLIP, CHANNEL_TYPE_AUTOMATION, FlpChannel, FlpProject, key_of_pitches,
    },
    flp_synth::SynthTimbre,
};

/// Words that tell the sound. A phrase matches whole words, or the start of a word where
/// it ends in `*`. The last match in a name counts ("Bell Pluck" is a pluck), and of two
/// that end together the longer one. `None` is for names that only look like a sound.
const NAMES: &[(Option<SynthTimbre>, &[&str])] = &[
    (
        Some(SynthTimbre::Piano),
        &[
            "piano*",
            "keyscape",
            "keys",
            "keyboard*",
            "the grand",
            "grandeur",
            "the giant",
            "ivory",
            "noire",
            "alicia*",
            "maverick",
            "gentleman",
            "hammersmith*",
            "una corda",
            "ravenscroft",
            "steinway",
            "upright",
            "upright pno",
            "pno",
        ],
    ),
    (
        Some(SynthTimbre::Keys),
        &[
            "epiano",
            "e piano",
            "electric piano",
            "rhodes",
            "wurli*",
            "ep",
            "key",
            "ky",
            "vep",
            "tine",
            "tines",
            "suitcase",
            "mkii",
            "mk2",
            "elektrik",
            "fm tines*",
            "stage 73*",
            "scarbee mark*",
            "scarbee a*",
            "lounge lizard",
            "clav",
            "clavinet",
        ],
    ),
    (
        Some(SynthTimbre::Organ),
        &["organ", "organs", "hammond", "vintage organs", "b3", "accordion*", "harmonica*"],
    ),
    (
        Some(SynthTimbre::Strings),
        &[
            "string",
            "strings",
            "sostrings",
            "orchestra*",
            "symphon*",
            "philharmon*",
            "ensemble*",
            "spitfire",
            "violin*",
            "viola",
            "violas",
            "cello*",
            "celli",
            "mellotron",
        ],
    ),
    (
        Some(SynthTimbre::Brass),
        &[
            "brass",
            "sobrass",
            "horn",
            "horns",
            "session horns*",
            "sax*",
            "trumpet*",
            "tps",
            "trombone*",
            "tuba",
            "tenor",
            "alto",
            "bari",
            "sforzando",
        ],
    ),
    (
        Some(SynthTimbre::Flute),
        &[
            "flute*",
            "panflute*",
            "reed*",
            "oboe*",
            "clarinet*",
            "recorder*",
            "fagotto*",
            "synfagotto*",
            "sowoodwinds",
            "woodwind*",
            "piccolo*",
            "pan flute*",
            "ocarina",
        ],
    ),
    (
        Some(SynthTimbre::Choir),
        &["choir*", "vox", "vocal*", "kwaya", "vocalise", "exhale", "chant"],
    ),
    (
        Some(SynthTimbre::Pad),
        &["pad", "pads", "pd", "chord", "chords", "swelly", "atmo*", "atmosphere", "ambient", "texture*"],
    ),
    (
        Some(SynthTimbre::Sub808),
        &["808", "808s", "spinz 808*", "zay 808*"],
    ),
    (
        Some(SynthTimbre::Bass),
        &[
            "bass",
            "bassline*",
            "synthbass",
            "ba",
            "bs",
            "sub",
            "subs",
            "subbass",
            "sublab",
            "subboombass",
            "reese*",
            "reece*",
            "fretless",
            "slap",
            "fingered",
            "wobble",
            "growl",
            "trilian",
            "trilogy",
            "boobass",
            "tb 303",
            "phoscyon",
            "contrabass",
            "bass guitar",
            "ample bass*",
            "scarbee rickenbacker*",
            "scarbee jay*",
            "scarbee mm*",
            "scarbee pre*",
            "prime bass",
            "trk 01 bass",
            "substance bass",
            "bass pluck",
            "bass lead",
            "bass keys",
            "bass pad",
        ],
    ),
    (
        Some(SynthTimbre::Guitar),
        &[
            "ample guitar*",
            "agm",
            "agl",
            "agp",
            "agt",
            "agtc",
            "agsc",
            "agpf",
            "aglp",
            "agsh",
            "age",
            "agf",
            "agg",
            "guitar*",
            "gtr",
            "odin*",
            "shreddage*",
            "strummed acoustic*",
            "picked acoustic*",
            "electric sunburst*",
            "electric mint*",
            "electric vintage*",
            "session guitarist*",
            "evolution guitar*",
            "strat*",
            "telecaster*",
            "les paul*",
            "nylon*",
        ],
    ),
    (
        Some(SynthTimbre::Lead),
        &[
            "lead",
            "leads",
            "ld",
            "sy",
            "syn",
            "synth",
            "synths",
            "polysynth",
            "monosynth",
            "poly",
            "supersaw",
            "saw",
            "saws",
            "rezsaw",
            "sine",
            "sqr",
            "square",
            "pulse",
            "pls",
            "pwm",
            "pw",
            "acid",
            "303",
            "solo",
            "screamer",
            "super audio cart",
        ],
    ),
    (
        Some(SynthTimbre::Mallet),
        &[
            "mallet*",
            "kalimba*",
            "vibraphone*",
            "vibe",
            "vibes",
            "xylophone*",
            "marimba*",
            "steel drum*",
            "steelpan",
            "steel pan",
        ],
    ),
    (
        Some(SynthTimbre::Pluck),
        &[
            "pluck*",
            "pl",
            "plk",
            "plucked",
            "arp",
            "arps",
            "harp",
            "harps",
            "harpsichord*",
            "koto",
            "sitar*",
            "banjo*",
            "ukulele*",
            "mandolin*",
            "shamisen",
            "cimbalom*",
            "dulcimer*",
            "zither*",
            "pizzicato",
            "pizz",
        ],
    ),
    (
        Some(SynthTimbre::Bell),
        &[
            "bell",
            "bells*",
            "sbell*",
            "bl",
            "tubular*",
            "glock*",
            "celesta*",
            "celeste",
            "chime",
            "chimes",
            "music box",
            "musicbox",
            "cowbell",
            "cowbells",
        ],
    ),
    (
        Some(SynthTimbre::Drumkit),
        &[
            "drum*",
            "drum pad*",
            "bass drum*",
            "bassdrum*",
            "kit",
            "kits",
            "battery",
            "fpc",
            "ezdrummer*",
            "drummer*",
            "damage",
            "action strikes",
            "symphony series percussion*",
            "taiko*",
            "timpani*",
            "bfd",
            "microtonic",
            "punchbox",
            "tr 808",
            "tr 909",
            "kick",
            "kicks",
            "snare*",
            "clap",
            "claps",
            "hat",
            "hats",
            "hihat*",
            "openhat*",
            "closedhat*",
            "rim",
            "rims",
            "rimshot*",
            "tom",
            "toms",
            "conga*",
            "bongo*",
            "shaker*",
            "tambourine*",
            "cymbal*",
            "crash",
            "perc",
            "percs",
            "percussion",
        ],
    ),
    (
        None,
        &[
            "launchpad*",
            "launch pad*",
            "arp 2600",
            "arp odyssey",
            "lead vocal*",
            "lead vox",
        ],
    ),
];

const KEYS: usize = 132;

/// The flag of a slide note. It bends the note that is sounding and is not one of its own.
const SLIDE: u16 = 0x0008;

/// Chord patterns that a bass line in another pattern is compared with, so that a project
/// with thousands of patterns stays fast.
const MAX_CHORD_PATTERNS: usize = 64;

/// The sound of each channel that can be played by a synth, by the id of the channel.
pub fn pick(project: &FlpProject) -> HashMap<u16, SynthTimbre> {
    let ppq = u32::from(project.ppq.max(24));
    let parts = collect_parts(project);
    let mut channels = Vec::new();
    for ch in &project.channels {
        if matches!(ch.channel_type, Some(CHANNEL_TYPE_AUDIO_CLIP | CHANNEL_TYPE_AUTOMATION)) {
            continue;
        }
        let mut shape = Shape::default();
        let mut chords = Vec::new();
        for part in parts.get(&ch.iid).into_iter().flatten() {
            let found = shape.add(&part.notes, ppq);
            if !found.is_empty() {
                chords.push((part.pattern, found));
            }
        }
        channels.push((ch, name_of(ch), shape, chords));
    }

    // The scale to compare a drumkit with comes from the parts that play a melody.
    let mut melodic = project.pitch_weights();
    for (ch, named, shape, _) in &channels {
        if *named == Some(SynthTimbre::Drumkit) || (shape.only_rhythm() && shape.hits_together()) {
            melodic.remove(&ch.iid);
        }
    }
    let melodic_sum = sum(melodic.values());
    let is_drums = |ch: &FlpChannel, shape: &Shape| {
        let own = melodic.get(&ch.iid).copied().unwrap_or_default();
        shape.is_drumkit(&std::array::from_fn(|i| melodic_sum[i] - own[i]))
    };

    let mut sounds = HashMap::new();
    let mut harmony = Harmony { key: key_of_pitches(&melodic_sum), ..Default::default() };
    // The middle key of each part, to tell what is low: of all parts, and of those with chords.
    let mut middles = [0u32; KEYS];
    let mut chord_middles = [0u32; KEYS];
    for (ch, named, shape, chords) in &mut channels {
        if named.is_none() && is_drums(ch, shape) {
            *named = Some(SynthTimbre::Drumkit);
        }
        let has_chords = shape.has_chords() && *named != Some(SynthTimbre::Bass);
        match named {
            // A sampler plays its own file, and that already says if it is a drum.
            Some(SynthTimbre::Drumkit) if !ch.sample_path.trim().is_empty() => {
                *named = Some(SynthTimbre::Piano);
                continue;
            }
            Some(SynthTimbre::Drumkit) => continue,
            _ if has_chords => harmony.add(std::mem::take(chords)),
            _ => {}
        }
        // The keys of a sampler do not tell how high its sample sounds.
        if ch.sample_path.trim().is_empty()
            && let Some(key) = median(&shape.keys)
        {
            middles[key] += 1;
            chord_middles[key] += u32::from(has_chords);
        }
    }
    harmony.measure(project);

    for (ch, named, shape, _) in &channels {
        let sound = named.unwrap_or_else(|| {
            if !shape.is_line() {
                return SynthTimbre::Piano;
            }
            let no_parts = Vec::new();
            let own_parts = parts.get(&ch.iid).unwrap_or(&no_parts);
            let is_low = shape.is_low(middles, &chord_middles);
            if is_low && harmony.is_followed_by(own_parts, shape, ppq) {
                SynthTimbre::Bass
            } else if shape.is_legato() {
                SynthTimbre::Lead
            } else {
                SynthTimbre::Piano
            }
        });
        sounds.insert(ch.iid, sound);
    }
    sounds
}

/// The musical key of a project, without the channels that are drums.
pub fn musical_key(project: &FlpProject, sounds: &HashMap<u16, SynthTimbre>) -> Option<String> {
    let drums: HashSet<u16> = project
        .channels
        .iter()
        .filter(|ch| {
            let sound = sounds.get(&ch.iid).copied();
            sound == Some(SynthTimbre::Drumkit) || name_of(ch) == Some(SynthTimbre::Drumkit)
        })
        .map(|ch| ch.iid)
        .collect();
    project.infer_key_without(&drums)
}

fn sum<'a>(weights: impl Iterator<Item = &'a [f64; 12]>) -> [f64; 12] {
    weights.fold([0.0; 12], |sum, w| std::array::from_fn(|i| sum[i] + w[i]))
}

/// Returns true when the plugin is an Ample Guitar VST (excluding Ample Bass).
fn is_ample_guitar(plugin_name: &str) -> bool {
    let lower = plugin_name.trim().to_ascii_lowercase();
    if lower.is_empty() || lower.contains("bass") {
        return false;
    }
    if lower.contains("ample guitar") {
        return true;
    }
    matches!(
        lower.as_str(),
        "agm" | "agl" | "agp" | "agt" | "agtc" | "agsc" | "agpf" | "aglp" | "agsh" | "age" | "agf" | "agg"
    )
}

/// True when a channel's display name looks like an unedited plugin/generic name
/// (e.g. `"Purity"`, `"Purity #2"`, `"Pianoteq 6 (64-bit)"`, `"Channel 3"`).
fn is_default_channel_name(ch: &FlpChannel) -> bool {
    let raw = ch.name.trim();
    if raw.is_empty() {
        return true;
    }
    let ch_norm = normalize_plugin_label(raw);
    if ch_norm.is_empty() || ch_norm == "channel" || ch_norm == "sampler" {
        return true;
    }
    let pl_norm = normalize_plugin_label(&ch.plugin_name);
    if !pl_norm.is_empty() && (ch_norm == pl_norm || ch_norm.starts_with(&pl_norm)) {
        return true;
    }
    false
}

fn normalize_plugin_label(s: &str) -> String {
    let mut t = s.to_ascii_lowercase();
    for strip in ["(64-bit)", "(64 bit)", "64-bit", "64bit", "vst3", "vst2", "_x64", "x64", "portable"]
    {
        t = t.replace(strip, " ");
    }
    // Strip trailing `#N` instance suffixes and punctuation/whitespace.
    if let Some((head, tail)) = t.rsplit_once('#')
        && tail.trim().chars().all(|c| c.is_ascii_digit())
    {
        t = head.to_owned();
    }
    t.chars().filter(|c| c.is_ascii_alphabetic()).collect()
}

fn preset_sound(preset: &str, plugin_name: &str) -> Option<SynthTimbre> {
    if let Some(t) = preset_prefix_timbre(preset) {
        if let Some(specific) = sound_in_name(preset) {
            return Some(specific);
        }
        return Some(t);
    }
    if let Some(t) = sound_in_name(preset) {
        return Some(t);
    }
    if plugin_name.to_ascii_lowercase().contains("purity") {
        return purity_preset_timbre(preset);
    }
    None
}

/// Parses Serum / Sylenth1 / Spire style shorthand category prefixes and bracket/underscore tags
/// (e.g. `"SY - Dotted Flicker"`, `"71. PL Expectation"`, `"Kazuma_BS_Reese"`, `"PD Whisper [FN]"`).
fn preset_prefix_timbre(preset: &str) -> Option<SynthTimbre> {
    let map_tok = |tok: &str| -> Option<SynthTimbre> {
        match tok {
            "sy" | "syn" | "synth" | "ld" | "lead" => Some(SynthTimbre::Lead),
            "pl" | "plk" | "pluck" | "ar" | "arp" | "sq" | "seq" => Some(SynthTimbre::Pluck),
            "pd" | "pad" | "at" | "atm" | "chd" | "chord" => Some(SynthTimbre::Pad),
            "ba" | "bs" | "bass" => Some(SynthTimbre::Bass),
            "808" => Some(SynthTimbre::Sub808),
            "ky" | "key" | "keys" | "ep" | "vep" => Some(SynthTimbre::Keys),
            "pn" | "pno" | "piano" => Some(SynthTimbre::Piano),
            "bl" | "bell" => Some(SynthTimbre::Bell),
            "gt" | "gtr" => Some(SynthTimbre::Guitar),
            "br" | "brs" => Some(SynthTimbre::Brass),
            "fl" | "flt" => Some(SynthTimbre::Flute),
            "st" | "str" => Some(SynthTimbre::Strings),
            "or" | "org" => Some(SynthTimbre::Organ),
            "ch" | "chr" | "vx" | "vox" => Some(SynthTimbre::Choir),
            "ml" | "mal" => Some(SynthTimbre::Mallet),
            "dr" | "drm" | "kit" => Some(SynthTimbre::Drumkit),
            _ => None,
        }
    };

    let lower = preset.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return None;
    }

    // 1. Check explicit bracketed tags like `[BASS]`, `[PL]`, `[SY]`.
    let mut rest = lower.as_str();
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        let Some(close) = after.find(']') else { break };
        let inner = after[..close].trim();
        if let Some(t) = map_tok(inner) {
            return Some(t);
        }
        rest = &after[close + 1..];
    }

    // 2. Strip leading track numbers (`"71. "`, `"01 - "`, `"004 "`) and leading `[TAG] `.
    let mut s = lower.as_str();
    loop {
        s = s.trim_start();
        let after_digits = s.trim_start_matches(|c: char| c.is_ascii_digit());
        if after_digits.len() < s.len() {
            let trimmed = after_digits.trim_start_matches(['.', '-', '_', ' ', ':']);
            if trimmed.len() < after_digits.len() {
                s = trimmed;
                continue;
            }
        }
        if let Some(after_open) = s.strip_prefix('[')
            && let Some(close) = after_open.find(']')
        {
            s = after_open[close + 1..].trim_start_matches(['-', '_', ' ', ':']);
            continue;
        }
        break;
    }

    // 3. Check leading token before separator.
    let first_tok = s.split([' ', '-', '_', ':', '.', ']', ')']).next().unwrap_or("");
    if let Some(t) = map_tok(first_tok) {
        return Some(t);
    }

    // 4. Check underscore-delimited internal category tags (e.g. `"Kazuma_BS_Reese"`, `"spire_ld_4"`).
    for part in s.split('_').skip(1) {
        let tok = part.trim();
        if let Some(t) = map_tok(tok) {
            return Some(t);
        }
    }
    None
}

/// Curated mapping for well-known SonicCat Purity factory presets whose names don't
/// directly contain an instrument keyword.
fn purity_preset_timbre(preset: &str) -> Option<SynthTimbre> {
    let lower = preset.trim().to_ascii_lowercase();
    let has = |list: &[&str]| list.iter().any(|needle| lower.contains(needle));
    if has(&[
        "1st impression",
        "air in dimension",
        "late shine",
        "slow 5th",
        "rainy silktek",
        "fairytek",
        "pantasia",
        "morning star",
        "autumn",
        "lovely japanese girl",
    ]) {
        return Some(SynthTimbre::Pad);
    }
    if has(&[
        "pw for president",
        "why va",
        "super jp",
        "fat draken",
        "lucky emerson",
        "glide gas",
        "analogus",
        "nitro",
        "hysteria",
        "temp 1osc",
        "temp 2osc",
    ]) {
        return Some(SynthTimbre::Lead);
    }
    if has(&["legato hall", "short section"]) {
        return Some(SynthTimbre::Strings);
    }
    if has(&["gbsn pha", "mute & harm", "clean pha dly"]) {
        return Some(SynthTimbre::Guitar);
    }
    if has(&["dew drops"]) {
        return Some(SynthTimbre::Bell);
    }
    if has(&["o-wa"]) {
        return Some(SynthTimbre::Choir);
    }
    if has(&["naruse attack"]) {
        return Some(SynthTimbre::Pluck);
    }
    None
}

/// The sound that the name of the channel tells, or else its preset, library, plugin, or sample.
/// When the channel still has its default/plugin name, the loaded preset & library take priority
/// (e.g. Purity `"Simple Saw"` -> `Lead`, Pianoteq `"Concert Harp Recording"` -> `Pluck`).
fn name_of(ch: &FlpChannel) -> Option<SynthTimbre> {
    if is_ample_guitar(&ch.plugin_name) {
        return Some(SynthTimbre::Guitar);
    }
    let file = ch.sample_path.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let preset = ch.preset_name.as_deref().unwrap_or("");
    let lib = ch.library_name.as_deref().unwrap_or("");

    if is_default_channel_name(ch) {
        return preset_sound(preset, &ch.plugin_name)
            .or_else(|| sound_in_name(lib))
            .or_else(|| preset_prefix_timbre(lib))
            .or_else(|| sound_in_name(&ch.name))
            .or_else(|| sound_in_name(&ch.plugin_name))
            .or_else(|| sound_in_name(stem));
    }

    sound_in_name(&ch.name)
        .or_else(|| preset_sound(preset, &ch.plugin_name))
        .or_else(|| sound_in_name(lib))
        .or_else(|| preset_prefix_timbre(lib))
        .or_else(|| sound_in_name(&ch.plugin_name))
        .or_else(|| sound_in_name(stem))
}

fn names(ch: &FlpChannel) -> [&str; 5] {
    let file = ch.sample_path.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    [
        &ch.name,
        ch.preset_name.as_deref().unwrap_or(""),
        ch.library_name.as_deref().unwrap_or(""),
        &ch.plugin_name,
        stem,
    ]
}

/// The General MIDI key of the drum in the name of a channel, if it names a single one.
/// Such a channel plays that drum on any key, and most often on C5.
pub fn drum_key(ch: &FlpChannel) -> Option<u16> {
    let name = names(ch).into_iter().find(|name| sound_in_name(name).is_some())?;
    let words = words(name, true);
    let has = |starts: &[&str]| {
        words.iter().any(|word| starts.iter().any(|start| word.starts_with(start)))
    };
    if has(&["kit", "drums"]) {
        return None;
    }
    let hat = if has(&["open"]) { 46 } else { 42 };
    let drums = [
        (36, has(&["kick", "bassdrum"]) || (has(&["bass"]) && has(&["drum"]))),
        (37, has(&["rim"])),
        (38, has(&["snare"])),
        (39, has(&["clap"])),
        (hat, has(&["hat", "hihat", "openhat", "closedhat"])),
        (49, has(&["crash", "cymbal"])),
        (54, has(&["shaker", "tambourine"])),
    ];
    let mut named = drums.into_iter().filter(|(_, is_named)| *is_named);
    let (key, _) = named.next()?;
    named.next().is_none().then_some(key)
}

fn sound_in_name(name: &str) -> Option<SynthTimbre> {
    // "PianoTeq" and "EZdrummer" are one word, "BooBass" and "DarkBass" are two.
    last_match(&words(name, false)).or_else(|| last_match(&words(name, true))).flatten()
}

fn last_match(words: &[String]) -> Option<Option<SynthTimbre>> {
    let mut best = None;
    for (sound, phrases) in NAMES {
        for phrase in *phrases {
            let length = phrase.split(' ').count();
            let end = words.windows(length).rposition(|part| {
                phrase.split(' ').zip(part).all(|(want, word)| match want.strip_suffix('*') {
                    Some(start) => word.starts_with(start),
                    None => word == want,
                })
            });
            let Some(rank) = end.map(|start| (start + length, length)) else {
                continue;
            };
            if best.is_none_or(|(other, _)| rank > other) {
                best = Some((rank, *sound));
            }
        }
    }
    best.map(|(_, sound)| sound)
}

/// The words of a name in small letters. Digits are words of their own.
fn words(name: &str, split_capitals: bool) -> Vec<String> {
    let mut words = vec![String::new()];
    let mut previous = ' ';
    for c in name.chars().take(256) {
        let new_word = !c.is_alphanumeric()
            || c.is_numeric() != previous.is_numeric()
            || (split_capitals && c.is_uppercase() && previous.is_lowercase());
        if new_word {
            words.push(String::new());
        }
        if c.is_alphanumeric()
            && let Some(word) = words.last_mut()
        {
            word.extend(c.to_lowercase());
        }
        previous = c;
    }
    words.retain(|word| !word.is_empty());
    words
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Note {
    pos: u32,
    key: u8,
    duration: u32,
    flags: u16,
}

impl Note {
    fn end(&self) -> u64 {
        u64::from(self.pos) + u64::from(self.duration)
    }
}

/// The notes of one channel in one pattern, in the order they are played.
struct Part {
    pattern: usize,
    notes: Vec<Note>,
}

/// The parts of each channel. Patterns with the same notes count once.
fn collect_parts(project: &FlpProject) -> HashMap<u16, Vec<Part>> {
    let mut parts: HashMap<u16, Vec<Part>> = HashMap::new();
    for (pattern, pat) in project.patterns.iter().enumerate() {
        let mut by_channel: BTreeMap<u16, Vec<Note>> = BTreeMap::new();
        for n in &pat.notes {
            by_channel.entry(n.channel_iid).or_default().push(Note {
                pos: n.pos,
                key: n.key.min(KEYS as u16 - 1) as u8,
                duration: n.duration,
                flags: n.flags,
            });
        }
        for (iid, mut notes) in by_channel {
            notes.sort_unstable();
            parts.entry(iid).or_default().push(Part { pattern, notes });
        }
    }
    for parts in parts.values_mut() {
        let mut seen = HashSet::new();
        let first: Vec<bool> = parts.iter().map(|part| seen.insert(&part.notes)).collect();
        let mut first = first.into_iter();
        parts.retain(|_| first.next().unwrap_or(false));
    }
    parts
}

/// The roots (a bit for each of the 12 pitches) of the chord that starts at a position.
type Chord = (u32, u16);

/// What the notes of a channel look like, over all its patterns.
struct Shape {
    notes: usize,
    /// How often each key is played.
    keys: [u32; KEYS],
    /// Moments where notes start, and how many of those start 2 or 3 different pitches.
    starts: usize,
    pairs: usize,
    triads: usize,
    chords: usize,
    chord_notes: usize,
    /// Notes that start over another one that goes on: two voices, not one line.
    held_over: usize,
    /// Notes that start just before the one before them ends, and slides.
    legato: usize,
    short: usize,
    on_step: usize,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            notes: 0,
            keys: [0; KEYS],
            starts: 0,
            pairs: 0,
            triads: 0,
            chords: 0,
            chord_notes: 0,
            held_over: 0,
            legato: 0,
            short: 0,
            on_step: 0,
        }
    }
}

impl Shape {
    /// Adds the notes of one pattern and returns its chords.
    fn add(&mut self, notes: &[Note], ppq: u32) -> Vec<Chord> {
        let step = (ppq / 4).max(1);
        // Notes of a strummed chord start within a 32nd note.
        let strum = (ppq / 8).max(1);
        self.legato += notes.iter().filter(|n| n.flags & SLIDE != 0).count();
        let notes: Vec<Note> = notes.iter().filter(|n| n.flags & SLIDE == 0).copied().collect();

        let mut chords = Vec::new();
        let mut ends = [0u64; KEYS];
        let mut rest = notes.as_slice();
        while let Some(first) = rest.first() {
            let (group, after) = rest.split_at(rest.partition_point(|n| n.pos - first.pos < strum));
            rest = after;
            self.starts += 1;
            self.notes += group.len();

            let start = group.last().map_or(0, |n| u64::from(n.pos));
            let (mut pitches, mut lowest, mut together, mut longest) = (0u16, KEYS, 0, 0);
            for n in group {
                let key = usize::from(n.key);
                self.keys[key] += 1;
                self.short += usize::from(n.duration <= ppq);
                let off = n.pos % step;
                self.on_step += usize::from(off.min(step - off) <= ppq / 24);
                longest = longest.max(u64::from(n.duration));
                // Fast notes after each other are not a chord: they have to sound together.
                if n.end() >= start && (n.end() - start) * 2 >= u64::from(n.duration) {
                    pitches |= 1 << (key % 12);
                    lowest = lowest.min(key);
                    together += 1;
                }
            }

            // Notes from before that still sound.
            let mut held = 0u16;
            let mut overlap = 0;
            for (key, &end) in ends.iter().enumerate() {
                if end > start && pitches & (1 << (key % 12)) == 0 {
                    overlap = overlap.max(end - start);
                    if (end - start) * 2 >= longest {
                        held |= 1 << (key % 12);
                        lowest = lowest.min(key);
                    }
                }
            }

            self.pairs += usize::from(pitches.count_ones() >= 2);
            self.triads += usize::from(pitches.count_ones() >= 3);
            if pitches.count_ones() >= 2 || (pitches | held).count_ones() >= 3 {
                self.chords += 1;
                self.chord_notes += together;
                chords.push((first.pos, chord_roots(pitches | held, lowest)));
            } else if overlap * 3 > longest * 2 {
                self.held_over += 1;
            } else if overlap > u64::from(ppq / 48) {
                self.legato += 1;
            }
            for n in group {
                let end = &mut ends[usize::from(n.key)];
                *end = n.end().max(*end);
            }
        }
        chords
    }

    /// A quarter of the notes are in chords, and it is not one chord in a melody.
    fn has_chords(&self) -> bool {
        self.chord_notes > 0
            && self.chord_notes * 4 >= self.notes
            && (self.chords >= 2 || self.chord_notes * 2 >= self.notes)
    }

    fn is_line(&self) -> bool {
        self.notes >= 2 && !self.has_chords() && self.held_over * 4 < self.starts
    }

    fn is_legato(&self) -> bool {
        self.legato * 5 >= self.notes
    }

    /// Below C4 in FL Studio, or up to C5 and a fifth below the chords, because an 808 is
    /// often written that high. Without chords the other parts count.
    fn is_low(&self, mut middles: [u32; KEYS], chord_middles: &[u32; KEYS]) -> bool {
        let Some(own) = median(&self.keys) else {
            return false;
        };
        middles[own] = middles[own].saturating_sub(1);
        let others = median(chord_middles).or_else(|| median(&middles));
        own < 48 || (own <= 60 && others.is_some_and(|others| own + 7 <= others))
    }

    /// Short hits on the steps, of a few keys that come back a lot, one of them most.
    fn only_rhythm(&self) -> bool {
        let used = self.keys.iter().filter(|&&n| n > 0).count();
        let most = self.keys.iter().max().map_or(0, |&n| n as usize);
        self.notes >= 8
            && used <= 10
            && self.notes * 2 >= used * 5
            && most * 10 >= self.notes * 3
            && self.short * 4 >= self.notes * 3
            && self.on_step * 10 >= self.notes * 6
            // A kick, a clap and a hat at once now and then, but not all the time.
            && self.triads * 3 <= self.starts
    }

    /// Two different keys at once now and then, as a kick with a hat.
    fn hits_together(&self) -> bool {
        self.pairs * 10 >= self.starts
    }

    /// The keys of a General MIDI drumkit, with a kick, a snare and many hats or rides.
    /// Some kits are an octave higher, where a chord like D7 has the same keys: then half
    /// of the notes have to be hats.
    fn on_drum_keys(&self) -> bool {
        [(0, 4), (12, 2)].into_iter().any(|(up, share)| {
            let hits = |keys: &[usize]| -> usize {
                keys.iter().map(|&key| self.keys[key + up] as usize).sum()
            };
            self.keys[35 + up..=59 + up].iter().sum::<u32>() as usize == self.notes
                && hits(&[35, 36]) > 0
                && hits(&[37, 38, 39, 40]) > 0
                && hits(&[42, 44, 46, 51, 59]) * share >= self.notes
        })
    }

    /// `rest` is how much each pitch is used in the melodies of the project.
    fn is_drumkit(&self, rest: &[f64; 12]) -> bool {
        if !self.only_rhythm() {
            return false;
        }
        if self.hits_together() && self.on_drum_keys() {
            return true;
        }
        let Some((root, minor)) = key_of_pitches(rest) else {
            return false;
        };
        let scale: &[usize] = if minor { &[0, 2, 3, 5, 7, 8, 10] } else { &[0, 2, 4, 5, 7, 9, 11] };
        let total: f64 = rest.iter().sum();
        let outside: usize = (0..KEYS)
            .filter(|key| {
                let pitch = key % 12;
                !scale.contains(&((pitch + 12 - root) % 12)) && rest[pitch] < total * 0.02
            })
            .map(|key| self.keys[key] as usize)
            .sum();
        // A line of single notes needs more proof: a riff can lean on a strange note too.
        outside * 5 >= self.notes * if self.hits_together() { 1 } else { 2 }
    }
}

fn median(counts: &[u32; KEYS]) -> Option<usize> {
    let half = counts.iter().map(|&n| u64::from(n)).sum::<u64>().div_ceil(2);
    let mut seen = 0;
    counts.iter().position(|&n| {
        seen += u64::from(n);
        n > 0 && seen >= half
    })
}

/// The pitches that can be the root: the lowest, and each with its third and fifth above it.
fn chord_roots(pitches: u16, lowest: usize) -> u16 {
    let has = |pitch: usize| pitches & (1 << (pitch % 12)) != 0;
    (0..12)
        .filter(|&p| p == lowest % 12 || (has(p) && has(p + 7) && (has(p + 3) || has(p + 4))))
        .fold(0, |roots, p| roots | 1 << p)
}

/// What a bass can follow: the chords of each pattern, or else the key.
#[derive(Default)]
struct Harmony {
    key: Option<(usize, bool)>,
    /// By pattern: its length, and its chords in order.
    patterns: BTreeMap<usize, (u32, Vec<Chord>)>,
}

impl Harmony {
    fn add(&mut self, chords: Vec<(usize, Vec<Chord>)>) {
        for (pattern, chords) in chords {
            self.patterns.entry(pattern).or_default().1.extend(chords);
        }
    }

    fn measure(&mut self, project: &FlpProject) {
        for (pattern, (length, chords)) in &mut self.patterns {
            chords.sort_unstable();
            *length = project.patterns[*pattern].length_ticks(project.bar_ticks());
        }
    }

    /// True if at least half of the notes are roots. A fifth counts for half.
    fn is_followed_by(&self, parts: &[Part], shape: &Shape, ppq: u32) -> bool {
        if self.patterns.is_empty() {
            let few = (0..12).filter(|p| shape.keys.iter().skip(*p).step_by(12).any(|&n| n > 0));
            return few.count() <= 3
                || self.key.is_some_and(|(root, _)| {
                    let points: usize = shape
                        .keys
                        .iter()
                        .enumerate()
                        .map(|(key, &n)| n as usize * root_points(1 << root, key))
                        .sum();
                    points >= shape.notes
                });
        }
        let points: usize = parts
            .iter()
            .map(|part| match self.patterns.get(&part.pattern) {
                Some(own) => points_over(&part.notes, own, ppq),
                // Chords and bass often have a pattern each, that start together.
                None => self
                    .patterns
                    .values()
                    .take(MAX_CHORD_PATTERNS)
                    .map(|other| points_over(&part.notes, other, ppq))
                    .max()
                    .unwrap_or(0),
            })
            .sum();
        points >= shape.notes
    }
}

fn root_points(roots: u16, key: usize) -> usize {
    if roots & (1 << (key % 12)) != 0 {
        2
    } else {
        usize::from(roots & (1 << ((key + 5) % 12)) != 0)
    }
}

/// The points of notes over the chords of a pattern that is repeated.
fn points_over(notes: &[Note], (length, chords): &(u32, Vec<Chord>), ppq: u32) -> usize {
    notes
        .iter()
        .filter(|n| n.flags & SLIDE == 0)
        .map(|n| {
            // A bass can be a little early for its chord.
            let pos = (n.pos % (*length).max(1)).saturating_add(ppq / 8);
            let after = chords.partition_point(|chord| chord.0 <= pos);
            let chord = after.checked_sub(1).map_or(chords.last(), |i| chords.get(i));
            chord.map_or(0, |chord| root_points(chord.1, usize::from(n.key)))
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::flp_parser::{
        CHANNEL_TYPE_GENERATOR, CHANNEL_TYPE_SAMPLER, FlpNote, FlpPattern,
    };

    /// A 16th note at 96 ticks per beat.
    const STEP: u32 = 24;
    const BAR: u32 = 16 * STEP;

    /// `(step, length in ticks, key)`.
    type Hit = (u32, u32, u16);

    fn note(iid: u16, pos: u32, duration: u32, key: u16) -> FlpNote {
        FlpNote {
            pos,
            duration,
            channel_iid: iid,
            key,
            fine_pitch: 120,
            pan: 64,
            velocity: 100,
            flags: 0x4000,
        }
    }

    fn channel(iid: u16, name: &str, plugin: &str) -> FlpChannel {
        FlpChannel {
            iid,
            channel_type: Some(CHANNEL_TYPE_GENERATOR),
            enabled: true,
            name: name.to_owned(),
            plugin_name: plugin.to_owned(),
            preset_name: None,
            library_name: None,
            sample_path: String::new(),
            color: None,
            note_count: 0,
            playlist_count: 0,
            active_playlist_count: 0,
        }
    }

    /// A project with a channel "Channel 1", "Channel 2"... for each list of notes. All are
    /// in one pattern, or each has its own.
    fn project(parts: &[Vec<Hit>], own_patterns: bool) -> FlpProject {
        let mut project = FlpProject::blank("test.flp".into());
        for (i, hits) in parts.iter().enumerate() {
            let iid = i as u16;
            project.channels.push(channel(iid, &format!("Channel {}", i + 1), "Purity"));
            if own_patterns || i == 0 {
                project.patterns.push(FlpPattern { id: iid + 1, ..Default::default() });
            }
            let notes = hits.iter().map(|&(step, len, key)| note(iid, step * STEP, len, key));
            project.patterns.last_mut().unwrap().notes.extend(notes);
        }
        project
    }

    fn sound(parts: &[Vec<Hit>], iid: u16) -> SynthTimbre {
        let together = pick(&project(parts, false))[&iid];
        let apart = pick(&project(parts, true))[&iid];
        assert_eq!(together, apart, "the same notes in one pattern and in a pattern each");
        together
    }

    /// Cm, Ab, Eb and Bb, one bar each, around C5.
    fn chords() -> Vec<Hit> {
        [[60, 63, 67], [56, 60, 63], [58, 63, 67], [58, 62, 65]]
            .iter()
            .zip(0..)
            .flat_map(|(chord, bar)| chord.map(|key| (bar * 16, BAR, key)))
            .collect()
    }

    /// The roots of `chords()`, in a rhythm, with a fifth here and there.
    fn bass(up: u16) -> Vec<Hit> {
        [36, 32, 39, 34]
            .iter()
            .zip(0..)
            .flat_map(|(&root, bar)| {
                [(0, 0), (6, 0), (10, 7), (12, 0)].map(|(s, k)| (bar * 16 + s, 48, root + k + up))
            })
            .collect()
    }

    /// A kick, snare and hat in two bars, on the keys that are given.
    fn beat(kick: u16, snare: u16, hat: u16) -> Vec<Hit> {
        let mut hits = vec![(4, 12, snare), (12, 12, snare), (20, 12, snare), (28, 12, snare)];
        hits.extend([0, 6, 10, 16, 23, 26].map(|step| (step, 12, kick)));
        hits.extend((0..16).map(|i| (i * 2, 12, hat)));
        hits
    }

    /// A tune in C minor above the chords, without overlaps.
    fn tune(length: u32) -> Vec<Hit> {
        [72, 75, 79, 77, 75, 74, 72, 70, 72, 75, 80, 79, 77, 74, 75, 72]
            .iter()
            .zip(0..)
            .map(|(&key, i)| (i * 4, length, key))
            .collect()
    }

    #[test]
    fn a_channel_with_the_name_of_one_drum_plays_that_drum() {
        for (name, plugin, key) in [
            ("Snare", "Drumaxx", Some(38)),
            ("Hi-Hat", "Drumaxx", Some(42)),
            ("Open Hat 2", "", Some(46)),
            ("Clap", "", Some(39)),
            ("Bass Drum", "", Some(36)),
            ("Lofi", "Kick", Some(36)),
            ("Snare Kit", "", None),
            ("Kick + Snare", "", None),
            ("Percussion", "Purity", None),
            ("Piano", "Kick", None),
        ] {
            assert_eq!(drum_key(&channel(0, name, plugin)), key, "{name} {plugin}");
        }
    }

    #[test]
    fn names_tell_the_sound() {
        use SynthTimbre::{Bass, Bell, Brass, Drumkit, Flute, Guitar, Lead, Mallet, Organ, Pad, Piano, Pluck, Strings, Sub808};
        for (name, sound) in [
            ("Pianoteq 8", Piano),
            ("BASSLINE 2", Bass),
            ("synthbass", Bass),
            ("PianoTeq 8", Piano),
            ("FL Keys", Piano),
            ("Addictive Keys", Piano),
            ("Keyscape", Piano),
            ("Una Corda", Piano),
            ("Rock Organ #2", Organ),
            ("SRX ORCHESTRA", Strings),
            ("Session Strings Pro 2", Strings),
            ("BBC Symphony Orchestra", Strings),
            ("Soft_Pad", Pad),
            ("SubLab", Bass),
            ("808", Sub808),
            ("Spinz 808s", Sub808),
            ("Dark_Bass2", Bass),
            ("DarkBass", Bass),
            ("BooBass", Bass),
            ("Trilian", Bass),
            ("Bass Guitar", Bass),
            ("Monster Bass", Bass),
            ("Synth Lead 3", Lead),
            ("Ample Guitar", Guitar),
            ("Ample Guitar SC", Guitar),
            ("Hemisphere Guitars", Guitar),
            ("Noire", Piano),
            ("Mallet Flux", Mallet),
            ("Symphony Series Percussion", Drumkit),
            ("Super Audio Cart", Lead),
            ("AX Alto Sax", Brass),
            ("Smooth Tps", Brass),
            ("Double Flute", Flute),
            ("Reed Duet", Flute),
            ("Bell Pluck", Pluck),
            ("Harp", Pluck),
            ("Music Box", Bell),
            ("808 Bells", Bell),
            ("Steel Drums", Mallet),
            ("MT-PowerDrumKit", Drumkit),
            ("Addictive Drums 2", Drumkit),
            ("EZdrummer", Drumkit),
            ("Battery 4", Drumkit),
            ("FPC", Drumkit),
            ("BassDrum", Drumkit),
            ("HIHAT382(OPEN)", Drumkit),
            ("808 Clap", Drumkit),
        ] {
            assert_eq!(sound_in_name(name), Some(sound), "{name}");
        }
    }

    #[test]
    fn names_that_can_be_anything_tell_nothing() {
        let names = "Channel 3, Sampler #2, Subida 02, Bassoon, Sharp, Launchpad, LaunchPad X, \
            ARP 2600, Organic, Keygen, Clapton, Purity, TRITON, Nexus, Omnisphere, \
            Kontakt 7, Serum, Sytrus, Harmor, Massive X, Vital, Sylenth1, ElectraX, 3x Osc, \
            Hybrid 3, SRX WORLD, Minimoog, Fruity Wrapper, Lead Vocal";
        for name in names.split(", ").chain([""]) {
            assert_eq!(sound_in_name(name), None, "{name}");
        }
    }

    #[test]
    fn the_name_of_the_channel_wins_then_the_plugin_then_the_notes() {
        let mut p = project(&[chords()], false);
        p.channels[0] = channel(0, "Dark Bass", "Pianoteq 8");
        assert_eq!(pick(&p)[&0], SynthTimbre::Bass);
        p.channels[0] = channel(0, "Channel 1", "SRX ORCHESTRA");
        assert_eq!(pick(&p)[&0], SynthTimbre::Strings);
        p.channels[0] = channel(0, "Intro", "Purity");
        assert_eq!(pick(&p)[&0], SynthTimbre::Piano);
        // Ample Guitar VST always maps to Guitar even if channel is renamed
        p.channels[0] = channel(0, "Main Chords", "Ample Guitar SC");
        assert_eq!(pick(&p)[&0], SynthTimbre::Guitar);
        // Kontakt library_name drives instrument guess instead of falling back to Piano
        let mut kontakt = channel(0, "Kontakt Portable x64", "Kontakt");
        kontakt.library_name = Some("Symphony Series Percussion".to_owned());
        p.channels[0] = kontakt;
        assert_eq!(pick(&p)[&0], SynthTimbre::Drumkit);
        // VST preset name drives instrument guess
        let mut omni = channel(0, "Omnisphere", "Omnisphere");
        omni.preset_name = Some("Age of Illumination Bass".to_owned());
        p.channels[0] = omni;
        assert_eq!(pick(&p)[&0], SynthTimbre::Bass);
    }

    #[test]
    fn purity_presets_and_vst_prefixes_drive_instrument_choice() {
        use SynthTimbre::{Bass, Bell, Brass, Flute, Guitar, Keys, Lead, Pad, Pluck, Strings};

        // Purity factory presets on default "Purity" channel names
        for (preset, expected) in [
            ("Simple Sine", Lead),
            ("Simple Saw", Lead),
            ("Simple Sqr", Lead),
            ("Desolate solo", Lead),
            ("PW for president", Lead),
            ("1st Impression", Pad),
            ("Panflute", Flute),
            ("Pretty Suitcase", Keys),
            ("Legato Hall", Strings),
            ("Solo Tenor", Brass),
            ("VEP+SBell", Bell),
            ("Glockenspiel", Bell),
            ("Gbsn Pha", Guitar),
            ("Naruse Attack", Pluck),
        ] {
            let mut p = project(&[chords()], false);
            let mut ch = channel(0, "Purity #2", "Purity");
            ch.preset_name = Some(preset.to_owned());
            p.channels[0] = ch;
            assert_eq!(pick(&p)[&0], expected, "Purity preset {preset:?}");
        }

        // Serum / Sylenth1 / Spire preset prefixes
        for (plugin, preset, expected) in [
            ("Serum2", "SY - Dotted Flicker", Lead),
            ("Spire", "71. PL Expectation", Pluck),
            ("Sylenth1", "LD Hands up Detroit", Lead),
            ("Sylenth1", "Kazuma_BS_Reese", Bass),
            ("Serum", "PD Whispering Voice [FN]", Pad),
            ("Serum", "KY Fairytales", Keys),
            ("Serum", "BL Brittle Bell", Bell),
            ("Sylenth1", "ARP Northern Light", Pluck),
            ("Serum", "XOXO - [BASS] $0FTZY", Bass),
        ] {
            let mut p = project(&[chords()], false);
            let mut ch = channel(0, plugin, plugin);
            ch.preset_name = Some(preset.to_owned());
            p.channels[0] = ch;
            assert_eq!(pick(&p)[&0], expected, "{plugin} preset {preset:?}");
        }

        // Default plugin channel name yields to preset instrument
        let mut p = project(&[chords()], false);
        let mut pt = channel(0, "Pianoteq 6 (64-bit)", "Pianoteq 6");
        pt.preset_name = Some("Concert Harp Recording".to_owned());
        p.channels[0] = pt;
        assert_eq!(pick(&p)[&0], Pluck);

        let mut p = project(&[chords()], false);
        let mut ks = channel(0, "Keyscape", "Keyscape");
        ks.preset_name = Some("Celeste - Staccato Soft Church".to_owned());
        p.channels[0] = ks;
        assert_eq!(pick(&p)[&0], Bell);
    }

    #[test]
    fn samplers_clips_and_automation_do_not_become_drums() {
        let mut p = project(&[tune(48)], false);
        p.channels.push(FlpChannel {
            channel_type: Some(CHANNEL_TYPE_SAMPLER),
            sample_path: r"C:\Kits\Vocal Perc.wav".to_owned(),
            ..channel(1, "Vocal Perc", "")
        });
        p.channels.push(FlpChannel {
            channel_type: Some(CHANNEL_TYPE_SAMPLER),
            sample_path: r"C:\Kits\808 Spinz.wav".to_owned(),
            ..channel(2, "", "")
        });
        p.channels.push(FlpChannel {
            channel_type: Some(CHANNEL_TYPE_AUTOMATION),
            ..channel(3, "Kick - Volume", "")
        });
        let sounds = pick(&p);
        assert_eq!(sounds.get(&1), Some(&SynthTimbre::Piano));
        assert_eq!(sounds.get(&2), Some(&SynthTimbre::Sub808));
        assert_eq!(sounds.get(&3), None);
    }

    #[test]
    fn chords_are_a_piano() {
        assert_eq!(sound(&[chords()], 0), SynthTimbre::Piano);
        // Strummed by hand, and with a melody on top.
        let mut p = project(&[chords(), tune(48)], false);
        for (n, late) in p.patterns[0].notes.iter_mut().zip([0, 5, 9].into_iter().cycle()) {
            n.pos += late;
            n.channel_iid = 0;
        }
        assert_eq!(pick(&p)[&0], SynthTimbre::Piano);
        let mut shape = Shape::default();
        shape.add(&collect_parts(&p)[&0][0].notes, 96);
        assert!(shape.has_chords());
        // Built up note by note and held.
        let held = (0..4).flat_map(|bar| {
            [60, 63, 67, 72].iter().zip(0..).map(move |(&k, i)| (bar * 16 + i * 2, 300, k))
        });
        let mut shape = Shape::default();
        shape.add(&collect_parts(&project(&[held.collect()], false))[&0][0].notes, 96);
        assert!(shape.has_chords());
    }

    #[test]
    fn a_low_line_on_the_roots_is_a_bass() {
        assert_eq!(sound(&[chords(), bass(0)], 1), SynthTimbre::Bass);
        // As an 808 is often written: an octave up, and still below the rest.
        assert_eq!(sound(&[chords(), bass(12)], 1), SynthTimbre::Bass);
        // Also when more basses play it than there are other parts.
        let layers = [chords(), bass(12), bass(12), bass(12)];
        assert_eq!(sound(&layers, 2), SynthTimbre::Bass);
        // Overlaps do not make it a lead.
        let slurred: Vec<Hit> = bass(0).iter().map(|&(s, _, k)| (s, 110, k)).collect();
        assert_eq!(sound(&[chords(), slurred], 1), SynthTimbre::Bass);
        // Octaves are not chords.
        let octaves = bass(0).iter().flat_map(|&(s, l, k)| [(s, l, k), (s, l, k + 12)]).collect();
        assert_eq!(sound(&[chords(), octaves], 1), SynthTimbre::Bass);
        // Without chords: on the root and the fifth of the key.
        let root_and_fifth = vec![(0, 90, 36), (8, 90, 43), (12, 90, 36)];
        assert_eq!(sound(&[tune(48), root_and_fifth], 1), SynthTimbre::Bass);
    }

    #[test]
    fn a_line_that_is_high_or_leaves_the_roots_is_no_bass() {
        assert_eq!(sound(&[chords(), bass(36)], 1), SynthTimbre::Piano);
        let low: Vec<Hit> = tune(48).iter().map(|&(s, l, k)| (s, l, k - 36)).collect();
        assert_eq!(sound(&[chords(), low], 1), SynthTimbre::Piano);
    }

    #[test]
    fn a_line_with_overlaps_is_a_lead() {
        assert_eq!(sound(&[chords(), tune(120)], 1), SynthTimbre::Lead);
        assert_eq!(sound(&[chords(), tune(96)], 1), SynthTimbre::Piano);
        // Slide notes glide, also without an overlap. They are no chord with their note.
        let mut p = project(&[chords(), tune(96)], false);
        for n in p.patterns[0].notes.iter_mut().skip(13).step_by(2) {
            n.flags |= 0x0008;
        }
        assert_eq!(pick(&p)[&1], SynthTimbre::Lead);
        // A low note held under a tune is two voices.
        let mut two = tune(120);
        two.extend((0..4).map(|bar| (bar * 16, BAR, 48)));
        assert_eq!(sound(&[two], 0), SynthTimbre::Piano);
    }

    #[test]
    fn step_sequencer_hits_have_no_overlap() {
        assert_eq!(sound(&[chords(), tune(0)], 1), SynthTimbre::Piano);
    }

    #[test]
    fn a_rhythm_with_notes_outside_the_scale_is_a_drumkit() {
        // C minor has no F#. The keys of General MIDI, and keys of a kit of its own.
        assert_eq!(sound(&[chords(), bass(0), beat(36, 38, 42)], 2), SynthTimbre::Drumkit);
        assert_eq!(sound(&[chords(), bass(0), beat(60, 61, 66)], 2), SynthTimbre::Drumkit);
        // Step sequencer hits, and two kits at once.
        let steps: Vec<Hit> = beat(60, 61, 66).iter().map(|&(s, _, k)| (s, 0, k)).collect();
        let parts = [chords(), bass(0), steps, beat(48, 49, 54)];
        assert_eq!(sound(&parts, 2), SynthTimbre::Drumkit);
        assert_eq!(sound(&parts, 3), SynthTimbre::Drumkit);
        assert_eq!(sound(&parts, 0), SynthTimbre::Piano);
        assert_eq!(sound(&parts, 1), SynthTimbre::Bass);
    }

    #[test]
    fn drums_do_not_count_for_the_key() {
        let key = |project: &FlpProject| musical_key(project, &pick(project));
        let melody = project(&[chords(), bass(0), tune(48)], false);
        let loud: Vec<Hit> = beat(36, 38, 42).iter().map(|&(s, _, k)| (s, 96, k)).collect();
        let with_drums = project(&[chords(), bass(0), tune(48), loud], false);
        assert!(key(&melody).is_some());
        assert_ne!(with_drums.infer_musical_key(), key(&melody));
        assert_eq!(key(&with_drums), key(&melody));
        assert_eq!(key(&project(&[beat(36, 38, 42)], false)), None);
        // A sampler with a snare that is played on more keys.
        let mut snare = project(&[tune(48)], false);
        snare.channels[0].channel_type = Some(CHANNEL_TYPE_SAMPLER);
        snare.channels[0].name = "Snare 4".to_owned();
        assert_eq!(key(&snare), None);
    }

    #[test]
    fn a_rhythm_without_a_key_needs_the_drum_keys() {
        assert_eq!(sound(&[beat(36, 38, 42)], 0), SynthTimbre::Drumkit);
        // An octave higher, and with a clap on every snare and hat.
        let mut full = beat(48, 50, 54);
        full.extend([4, 12, 20, 28].map(|step| (step, 12, 51)));
        assert_eq!(sound(&[full], 0), SynthTimbre::Drumkit);
        assert_eq!(sound(&[beat(60, 61, 66)], 0), SynthTimbre::Piano);
    }

    #[test]
    fn strange_notes_alone_do_not_make_a_drumkit() {
        // A chromatic tune.
        let run = (0..32).map(|i| (i, 24, [60, 61, 62, 63, 64, 66, 65, 63][i as usize % 8]));
        assert_eq!(sound(&[chords(), run.collect()], 1), SynthTimbre::Piano);
        // A riff of few keys that leans on F#.
        let riff = (0..32).map(|i| (i, 20, [72, 72, 78, 72, 75, 72, 78, 72][i as usize % 8]));
        assert_eq!(sound(&[chords(), riff.collect()], 1), SynthTimbre::Piano);
        // A bass with a passing note.
        let mut walking = bass(0);
        walking.extend([(14, 24, 33), (30, 24, 38), (46, 24, 35)]);
        assert_eq!(sound(&[chords(), walking], 1), SynthTimbre::Bass);
        // Short chords, one of them borrowed (Db minor).
        let stabs = (0..32u32).flat_map(|i| {
            let chord = if i % 8 < 6 { [60, 63, 67] } else { [61, 64, 68] };
            chord.map(|key| (i * 2, 20, key))
        });
        assert_eq!(sound(&[bass(0), tune(48), stabs.collect()], 2), SynthTimbre::Piano);
    }

    #[test]
    fn copies_of_a_pattern_count_once() {
        let mut p = project(&[chords(), tune(96), tune(120)], true);
        p.patterns[2].notes.iter_mut().for_each(|n| n.channel_iid = 1);
        for id in 10..30 {
            p.patterns.push(FlpPattern { id, ..p.patterns[1].clone() });
        }
        assert_eq!(pick(&p)[&1], SynthTimbre::Lead);
    }

    #[test]
    fn odd_projects_are_fast_and_do_not_panic() {
        assert!(pick(&FlpProject::blank("empty.flp".into())).is_empty());
        assert_eq!(sound(&[vec![]], 0), SynthTimbre::Piano);
        assert_eq!(sound(&[vec![(0, 96, 36)]], 0), SynthTimbre::Piano);

        let mut p = project(&[vec![], vec![], vec![], vec![]], true);
        p.ppq = 0;
        p.patterns.push(FlpPattern::default());
        for i in 0..100_000u32 {
            let key = (i % 140) as u16;
            p.patterns[0].notes.push(note(0, 0, u32::MAX, key));
            p.patterns[1].notes.push(note(1, u32::MAX - i, u32::MAX, key));
            p.patterns[2].notes.push(note(2, i * 7, 9_000, 40 + key % 20));
            p.patterns[3].notes.push(note(3, i * 24, 0, 36));
        }
        // Many small patterns with chords, and a channel that no list knows.
        for i in 0..2_000u16 {
            let notes = [0, 4, 7].map(|k| note(i % 3, u32::from(i), 96, 40 + i % 50 + k));
            p.patterns.push(FlpPattern { id: 10 + i, notes: notes.into(), ..Default::default() });
            p.patterns.push(FlpPattern {
                id: 5_000 + i,
                notes: vec![note(3, u32::from(i), 96, 30), note(999, 5, 96, 30)],
                ..Default::default()
            });
        }
        let start = std::time::Instant::now();
        assert_eq!(pick(&p).len(), 4);
        let seconds = start.elapsed().as_secs_f32();
        println!("picked in {seconds} s");
        assert!(seconds < 20.0, "took {seconds} s");
    }
}
