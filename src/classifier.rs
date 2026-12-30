//! Name- and folder-based drum/sample & style (EDM vs Trap) classifier for FL Studio projects.
//!
//! Determines drumkit categories (`Kicks`, `808s`, `Snares`, `Claps`, `Hi-Hats`,
//! `Open Hats`, `Percs`, `Rims`, `Toms`, `Cymbals & Crashes`, `FX & Risers`,
//! `Vox & Chants`) and style (`EDM` vs `Trap`) primarily from the audio filename,
//! channel display name, and parent kit folder names.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

/// High-level drumkit style bucket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DrumStyle {
    Trap,
    Edm,
}

impl DrumStyle {
    pub const ALL: &'static [DrumStyle] = &[DrumStyle::Trap, DrumStyle::Edm];

    pub fn as_str(self) -> &'static str {
        match self {
            DrumStyle::Trap => "Trap",
            DrumStyle::Edm => "EDM",
        }
    }
}

impl std::fmt::Display for DrumStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Built-in kit/sample substrings that classify a sound as EDM rather than Trap.
pub const DEFAULT_EDM_KIT_KEYWORDS: &[&str] = &[
    "vengeance",
    "trance sensation",
    "essential clubsounds",
    "essential house",
    "uk garage",
    "ukg",
    "xylarion",
    "aethral",
    "techcore",
    "aets",
    "snail's house",
    "snails house",
    "snail house",
    "omfg",
    "all in rhyx",
    "rhyx",
    "lapix",
    "hitech ninja",
    "kshmr",
    "cymatics",
];

/// Token-level EDM sample prefix codes (e.g. `VEC4`, `VEH2`, `VEP1`, `VES2`, `AETS2`, `HNS1`).
static EDM_PREFIX_CODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:vec|veh|vep|ves|ved|vmh|vts|aets|hns)\s*\d+\b").unwrap()
});

/// Canonical drumkit output categories (in display order).
pub const DRUM_CATEGORIES: &[&str] = &[
    "Kicks",
    "808s",
    "Snares",
    "Claps",
    "Hi-Hats",
    "Open Hats",
    "Percs",
    "Rims",
    "Toms",
    "Cymbals & Crashes",
    "FX & Risers",
    "Vox & Chants",
];

pub const NON_DRUM_CATEGORIES: &[&str] = &["Loops", "Melodic", "Recorded", "Other"];

/// Clean singular base name used when sequentially renaming exported samples
/// (e.g., `808 (1).wav`, `Kick (1).wav`, `Snare (1).wav`, `Hi-Hat (1).wav`).
pub fn category_singular_label(category: &str) -> &str {
    match category {
        "Kicks" => "Kick",
        "808s" => "808",
        "Snares" => "Snare",
        "Claps" => "Clap",
        "Hi-Hats" => "Hi-Hat",
        "Open Hats" => "Open Hat",
        "Percs" => "Perc",
        "Rims" => "Rim",
        "Toms" => "Tom",
        "Cymbals & Crashes" => "Cymbal",
        "FX & Risers" => "FX",
        "Vox & Chants" => "Vox",
        "Loops" => "Loop",
        "Melodic" => "Melodic",
        "Other" => "Sound",
        other => other,
    }
}

/// Format a sequentially numbered export filename (1-indexed: `(1)` is the most used).
pub fn format_numbered_filename(category: &str, rank_1_based: usize, original_filename: &str) -> String {
    let base = category_singular_label(category);
    let ext = match original_filename.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < original_filename.len() => &original_filename[dot..],
        _ => ".wav",
    };
    format!("{base} ({rank_1_based}){ext}")
}

/// Classify whether a sample belongs to EDM or Trap based on its kit path,
/// filename prefixes, and any user-configured extra EDM keywords.
pub fn classify_style(sample_path: &str, extra_edm_keywords: &[String]) -> DrumStyle {
    let lower = sample_path.replace('/', "\\").to_lowercase();

    for kw in DEFAULT_EDM_KIT_KEYWORDS {
        if lower.contains(kw) {
            return DrumStyle::Edm;
        }
    }

    for kw in extra_edm_keywords {
        let trimmed = kw.trim().to_lowercase();
        if !trimmed.is_empty() && lower.contains(&trimmed) {
            return DrumStyle::Edm;
        }
    }

    let basename = lower.rsplit('\\').next().unwrap_or(&lower);
    let norm_name = normalize_text(basename);
    if EDM_PREFIX_CODE.is_match(&norm_name) {
        return DrumStyle::Edm;
    }

    DrumStyle::Trap
}

// Generic folder names that should never be treated as a specific drum category
static STOP_FOLDERS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    HashSet::from([
        "drums",
        "drum",
        "drumkit",
        "drum kit",
        "drumkits",
        "drum kits",
        "kit",
        "kits",
        "packs",
        "patches",
        "data",
        "beats",
        "audio",
        "samples",
        "downloads",
        "desktop",
        "users",
        "documents",
        "music",
        "misc",
        "extra",
        "extras",
        "other",
        "oneshots",
        "one shots",
        "one-shots",
        "drums & essentials",
        "1 - drums & essentials",
        "1 drums",
    ])
});

static DRUM_RULES: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        (
            "FX & Risers",
            Regex::new(
                r"(?i)\b(?:risers?|transitions?|sweeps?|downlifters?|uplifters?|whoosh(?:es)?|impacts?|sub\s*drops?)\b",
            )
            .unwrap(),
        ),
        (
            "Open Hats",
            Regex::new(r"(?i)\b(?:open\s*hi?\s*hats?|openhats?|op\s*hats?|ohh|oh)\b").unwrap(),
        ),
        (
            "Hi-Hats",
            Regex::new(
                r"(?i)\b(?:hi\s*hats?|hihats?|closed\s*hi?\s*hats?|pedal\s*hats?|chh|hh|hats?)\b",
            )
            .unwrap(),
        ),
        (
            "Cymbals & Crashes",
            Regex::new(r"(?i)\b(?:crashes?|crash|cymbals?|cym|rides?|splash(?:es)?|china|gongs?)\b")
                .unwrap(),
        ),
        (
            "Rims",
            Regex::new(r"(?i)\b(?:rim\s*shots?|rimshots?|rims?|side\s*sticks?|sidesticks?)\b")
                .unwrap(),
        ),
        (
            "Claps",
            Regex::new(r"(?i)\b(?:claps?|klaps?|clp|handclaps?)\b").unwrap(),
        ),
        (
            "Snares",
            Regex::new(r"(?i)(?:\b(?:snares?|snare\s*drums?|sd)|snr)\b").unwrap(),
        ),
        (
            "808s",
            Regex::new(r"(?i)\b(?:808s?|reese|sub\s*bass|subbass|spinz|zay|subs?)\b").unwrap(),
        ),
        (
            "Kicks",
            Regex::new(r"(?i)\b(?:kicks?|kck|bd|bass\s*drums?|bassdrums?|stomps?)\b").unwrap(),
        ),
        (
            "Toms",
            Regex::new(r"(?i)\b(?:toms?|floor\s*toms?|rack\s*toms?)\b").unwrap(),
        ),
        (
            "Percs",
            Regex::new(
                r"(?i)\b(?:percs?|percussion|shakers?|tamb(?:ourines?)?|congas?|bongos?|cowbells?|triangles?|woodblocks?|claves?|snaps?|finger\s*snaps?|chimes?|bells?|maracas?|cabasas?|guiros?|agogos?|timbales?|cajons?|tablas?|djembes?|clicks?|blocks?|stabs?)\b",
            )
            .unwrap(),
        ),
        (
            "Vox & Chants",
            Regex::new(r"(?i)\b(?:vox|vocals?|chants?|breaths?|aye|hey|screams?|choirs?|laughs?)\b")
                .unwrap(),
        ),
        (
            "FX & Risers",
            Regex::new(
                r"(?i)\b(?:sfx|fx|reverse|lasers?|zaps?|sirens?|scratch(?:es)?|glitch(?:es)?|textures?|sizzles?|drops?|booms?|vinyl|foley|ambience|noises?|raise)\b",
            )
            .unwrap(),
        ),
    ]
});

static BASS_RULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bbass\b").unwrap());
static OH_HI_RULE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\boh\s*hi\b|\bhi\s*oh\b").unwrap());

static LOOP_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:loops?|drum\s*loops?|perc\s*loops?|top\s*loops?|breakbeats?|amen\s*breaks?|stems?|instrumental|acapella|starter\s*\d*|\d{2,3}\s*bpm)\b",
    )
    .unwrap()
});

static BOUNCE_PREFIX_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\s*\(\s*(?:beat|mel|melody|demo|stem|full|mix|master)\s*\)").unwrap()
});

static MELODIC_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:brass|piano|keys?|synths?|leads?|pads?|plucks?|chords?|guitars?|flutes?|violins?|strings?|organs?|arps?|acids?|bass\s*shots?|acid\s*shots?|one\s*shots?|melod(?:y|ies)|harps?|horns?|saxes?|sax)\b",
    )
    .unwrap()
});

static EXPLICIT_DRUM_OVERRIDE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:808s?|kick|snare|clap|hi\s*hat|open\s*hat|perc|crash|rim)\b").unwrap()
});

static RECORDED_FILE_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:_record\.wav$|_consolidated|^\s*untitled_\d{4}-\d{2}-\d{2})").unwrap()
});

const RECORDED_PATH_MARKERS: &[&str] = &[
    r"\audio\recorded\",
    r"\audio\rendered\",
    r"\audio\sliced audio\",
    r"\audio\consolidated\",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Classification {
    pub category: &'static str,
    pub is_drum: bool,
    pub matched_by: &'static str,
}

/// Turn stylized producer names/folders into clean space-separated alphanumeric tokens.
fn normalize_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut prev_alnum: Option<char> = None;

    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            if let Some(p) = prev_alnum {
                let split_camel = p.is_ascii_lowercase() && c.is_ascii_uppercase();
                let split_alpha_digit = p.is_ascii_alphabetic() && c.is_ascii_digit();
                let split_digit_alpha = p.is_ascii_digit() && c.is_ascii_alphabetic();
                if (split_camel || split_alpha_digit || split_digit_alpha) && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            out.push(c);
            prev_alnum = Some(c);
        } else {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            prev_alnum = None;
        }
    }

    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn match_drum_rules(text: &str, allow_bass_as_808: bool) -> Option<&'static str> {
    let norm = normalize_text(text);
    if norm.is_empty() {
        return None;
    }
    for (category, regex) in DRUM_RULES.iter() {
        if regex.is_match(&norm) {
            return Some(*category);
        }
    }
    if allow_bass_as_808 && BASS_RULE.is_match(&norm) {
        return Some("808s");
    }
    None
}

fn is_recorded_or_rendered(path: &str) -> bool {
    let norm = path.replace('/', "\\").to_lowercase();
    if RECORDED_PATH_MARKERS.iter().any(|m| norm.contains(m)) {
        return true;
    }
    let basename = norm.rsplit('\\').next().unwrap_or(&norm);
    RECORDED_FILE_PATTERN.is_match(basename)
}

fn split_stem(basename: &str) -> &str {
    match basename.rfind('.') {
        Some(idx) if idx > 0 => &basename[..idx],
        _ => basename,
    }
}

fn folder_ancestors(path: &str, max_levels: usize) -> Vec<String> {
    let norm = path.replace('/', "\\");
    let parts: Vec<&str> = norm.split('\\').filter(|s| !s.is_empty()).collect();
    if parts.len() <= 1 {
        return Vec::new();
    }

    parts[..parts.len() - 1]
        .iter()
        .rev()
        .take(max_levels)
        .filter(|seg| !seg.ends_with(':'))
        .map(|s| (*s).to_string())
        .collect()
}

/// Classify a sample by filename, channel name, and parent folders.
pub fn classify_sample(sample_path: &str, channel_name: &str) -> Classification {
    if is_recorded_or_rendered(sample_path) {
        return Classification {
            category: "Recorded",
            is_drum: false,
            matched_by: "path_filter",
        };
    }

    let norm_path = sample_path.replace('/', "\\");
    let basename = norm_path.rsplit('\\').next().unwrap_or(&norm_path);
    let stem = split_stem(basename);
    let norm_stem = normalize_text(stem);

    // 1. Catch full beats, stems, and loops before one-shot drum matching
    if BOUNCE_PREFIX_PATTERN.is_match(stem) || LOOP_PATTERN.is_match(&norm_stem) {
        return Classification {
            category: "Loops",
            is_drum: false,
            matched_by: "filename",
        };
    }

    // 2. Catch explicit melodic/instrument one-shots unless a drum tag is present
    if MELODIC_PATTERN.is_match(&norm_stem) && !EXPLICIT_DRUM_OVERRIDE.is_match(&norm_stem) {
        return Classification {
            category: "Melodic",
            is_drum: false,
            matched_by: "filename",
        };
    }

    // 3. Filename stem match (highest priority for drum categories)
    if let Some(cat) = match_drum_rules(stem, false) {
        return Classification {
            category: cat,
            is_drum: true,
            matched_by: "filename",
        };
    }

    // 4. Channel rack display name (in case the user renamed the channel)
    if !channel_name.trim().is_empty()
        && !channel_name.trim().eq_ignore_ascii_case(stem.trim())
        && let Some(cat) = match_drum_rules(channel_name, false)
    {
        return Classification {
            category: cat,
            is_drum: true,
            matched_by: "channel_name",
        };
    }

    // 5. Parent / grandparent / great-grandparent folder names from the kit path
    let ancestors = folder_ancestors(sample_path, 3);
    for (idx, folder) in ancestors.iter().enumerate() {
        let norm_folder = normalize_text(folder).to_lowercase();
        if norm_folder.is_empty() || STOP_FOLDERS.contains(norm_folder.as_str()) {
            continue;
        }

        if LOOP_PATTERN.is_match(&norm_folder) {
            return Classification {
                category: "Loops",
                is_drum: false,
                matched_by: "parent_folder",
            };
        }
        if MELODIC_PATTERN.is_match(&norm_folder) && match_drum_rules(folder, false).is_none() {
            return Classification {
                category: "Melodic",
                is_drum: false,
                matched_by: "parent_folder",
            };
        }

        // Combined folders like "⊰ OhHi⊱" (Open Hats + Hi-Hats)
        if OH_HI_RULE.is_match(&norm_folder) {
            return Classification {
                category: "Hi-Hats",
                is_drum: true,
                matched_by: if idx == 0 {
                    "parent_folder"
                } else {
                    "ancestor_folder"
                },
            };
        }

        // Inside a drumkit, a folder named "bass" (not matched as melodic) is 808/bass
        if let Some(cat) = match_drum_rules(folder, idx <= 1) {
            return Classification {
                category: cat,
                is_drum: true,
                matched_by: if idx == 0 {
                    "parent_folder"
                } else {
                    "ancestor_folder"
                },
            };
        }
    }

    Classification {
        category: "Other",
        is_drum: false,
        matched_by: "fallback",
    }
}
