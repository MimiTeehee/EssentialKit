//! Suggests a category from words in a filename. Plain keyword matching: the
//! result is only a suggestion, and the user can always change it.

use crate::database::models::{Category, CategoryKind};

/// Checked in order, so the more telling word wins: a "hat loop" is a loop, and
/// an "808 clap" is a clap from an 808 kit, not a bass.
const KEYWORDS: &[(CategoryKind, &[&str])] = &[
    (CategoryKind::Loops, &["loop", "loops", "breakbeat", "breakbeats", "stem", "stems"]),
    (
        CategoryKind::Vocals,
        &[
            "vocal", "vocals", "vox", "voice", "chant", "chants", "adlib", "adlibs", "acapella",
            "breath", "breaths", "aye", "hey", "scream", "screams", "choir", "choirs", "laugh",
            "laughs",
        ],
    ),
    (
        CategoryKind::Fx,
        &[
            "riser",
            "risers",
            "transition",
            "transitions",
            "sweep",
            "sweeps",
            "downlifter",
            "downlifters",
            "uplifter",
            "uplifters",
            "whoosh",
            "whooshes",
            "impact",
            "impacts",
            "subdrop",
            "subdrops",
        ],
    ),
    (CategoryKind::Claps, &["clap", "claps", "klap", "klaps", "clp", "handclap", "handclaps"]),
    (CategoryKind::Snares, &["snare", "snares", "snaredrum", "snr", "sd"]),
    (
        CategoryKind::HiHats,
        &[
            "hat",
            "hats",
            "hihat",
            "hihats",
            "openhat",
            "openhats",
            "closedhat",
            "closedhats",
            "pedalhat",
            "hh",
            "ohh",
            "chh",
            "oh",
        ],
    ),
    (
        CategoryKind::Percussion,
        &[
            "perc",
            "percs",
            "percussion",
            "rim",
            "rims",
            "rimshot",
            "rimshots",
            "sidestick",
            "sidesticks",
            "tom",
            "toms",
            "conga",
            "congas",
            "bongo",
            "bongos",
            "shaker",
            "shakers",
            "tamb",
            "tambourine",
            "tambourines",
            "cowbell",
            "cowbells",
            "clave",
            "claves",
            "snap",
            "snaps",
            "fingersnap",
            "crash",
            "crashes",
            "ride",
            "rides",
            "cymbal",
            "cymbals",
            "cym",
            "splash",
            "splashes",
            "china",
            "gong",
            "gongs",
            "triangle",
            "triangles",
            "timbale",
            "timbales",
            "woodblock",
            "woodblocks",
            "chime",
            "chimes",
            "bell",
            "bells",
            "maraca",
            "maracas",
            "cabasa",
            "cabasas",
            "guiro",
            "guiros",
            "agogo",
            "agogos",
            "cajon",
            "cajons",
            "tabla",
            "tablas",
            "djembe",
            "djembes",
            "click",
            "clicks",
            "block",
            "blocks",
            "stab",
            "stabs",
        ],
    ),
    (CategoryKind::Bass808, &["808", "808s", "reese", "subbass", "spinz", "zay", "sub", "subs"]),
    (CategoryKind::Kicks, &["kick", "kicks", "kik", "kck", "bd", "bassdrum", "stomp", "stomps"]),
    (
        CategoryKind::Fx,
        &[
            "fx",
            "sfx",
            "effect",
            "effects",
            "reverse",
            "laser",
            "lasers",
            "zap",
            "zaps",
            "siren",
            "sirens",
            "scratch",
            "scratches",
            "glitch",
            "glitches",
            "texture",
            "textures",
            "sizzle",
            "sizzles",
            "drop",
            "drops",
            "boom",
            "booms",
            "vinyl",
            "foley",
            "ambience",
            "noise",
            "noises",
        ],
    ),
];

/// Picks a category for `name`, falling back to the nearest named `folder`.
/// Returns `None` when nothing matches.
pub fn suggest(name: &str, folder: &str, categories: &[Category]) -> Option<i64> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    std::iter::once(stem)
        .chain(folder.rsplit('/'))
        .filter(|text| !text.is_empty())
        .find_map(|text| suggest_from(text, categories))
}

/// Suggests a built-in [`CategoryKind`] directly from a filename and optional folder path.
pub fn suggest_kind(name: &str, folder: &str) -> Option<CategoryKind> {
    let cats: Vec<Category> = CategoryKind::ALL
        .into_iter()
        .zip(1..)
        .map(|(kind, id)| Category { id, name: kind.default_name().to_owned(), kind: Some(kind) })
        .collect();
    let id = suggest(name, folder, &cats)?;
    cats.into_iter().find(|c| c.id == id).and_then(|c| c.kind)
}

fn suggest_from(text: &str, categories: &[Category]) -> Option<i64> {
    let words = words(text);

    // The user's own categories come first, because they are the most specific.
    let custom = categories.iter().filter(|category| category.kind.is_none()).find(|category| {
        let wanted = self::words(&category.name);
        !wanted.is_empty()
            && words.windows(wanted.len()).any(|run| {
                run.iter().zip(&wanted).all(|(word, wanted)| singular(word) == singular(wanted))
            })
    });
    if let Some(category) = custom {
        return Some(category.id);
    }

    let of_kind = |kind: CategoryKind| {
        categories.iter().find(|category| category.kind == Some(kind)).map(|category| category.id)
    };
    let matching = |test: &dyn Fn(&str, &str) -> bool| {
        KEYWORDS.iter().find_map(|(kind, keywords)| {
            let found = words.iter().any(|word| keywords.iter().any(|key| test(word, key)));
            if found { of_kind(*kind) } else { None }
        })
    };
    // Whole words first, then words run together, such as "hardkick".
    matching(&|word, key| word == key).or_else(|| {
        matching(&|word, key| key.len() >= 4 && (word.starts_with(key) || word.ends_with(key)))
    })
}

pub fn singular(word: &str) -> &str {
    word.strip_suffix('s').filter(|rest| !rest.is_empty()).unwrap_or(word)
}

/// Lowercase words. Common two-word drum names are joined so they match their
/// single-token forms too.
fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> =
        super::words::split(text).into_iter().map(|word| word.text.to_lowercase()).collect();
    let mut index = 0;
    while index + 1 < words.len() {
        let pair = (words[index].as_str(), words[index + 1].as_str());
        let join = matches!(
            pair,
            ("hi" | "open" | "closed" | "pedal", "hat" | "hats")
                | ("sub", "bass" | "drop" | "drops")
                | ("bass" | "snare", "drum" | "drums")
                | ("rim", "shot" | "shots")
                | ("side", "stick" | "sticks")
                | ("finger", "snap" | "snaps")
        );
        if join {
            let next = words.remove(index + 1);
            words[index].push_str(&next);
        }
        index += 1;
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Vec<Category> {
        CategoryKind::ALL
            .into_iter()
            .zip(1..)
            .map(|(kind, id)| Category {
                id,
                name: kind.default_name().to_owned(),
                kind: Some(kind),
            })
            .collect()
    }

    fn kind_of(name: &str, folder: &str) -> Option<CategoryKind> {
        let categories = defaults();
        let id = suggest(name, folder, &categories)?;
        categories.into_iter().find(|category| category.id == id)?.kind
    }

    #[test]
    fn recognizes_common_names() {
        use CategoryKind::*;
        for (name, expected) in [
            ("Clap 1.wav", Some(Claps)),
            ("Diddy Clap Amazing.wav", Some(Claps)),
            ("Fav Klap.wav", Some(Claps)),
            ("Hard Snare 03.wav", Some(Snares)),
            ("Deep 808 Bass.wav", Some(Bass808)),
            ("808s_long.wav", Some(Bass808)),
            ("Dark Reese.wav", Some(Bass808)),
            ("Spinz Sub Bass.wav", Some(Bass808)),
            ("808 Clap.wav", Some(Claps)),
            ("KICK01.wav", Some(Kicks)),
            ("hardkick.wav", Some(Kicks)),
            ("Heavy Stomp.wav", Some(Kicks)),
            ("OpenHat_02.wav", Some(HiHats)),
            ("Hi-Hat closed.wav", Some(HiHats)),
            ("Classic OHH 01.wav", Some(HiHats)),
            ("Tight Sidestick.wav", Some(Percussion)),
            ("Dark Bell Stab.wav", Some(Percussion)),
            ("riser hat transition.wav", Some(Fx)),
            ("Retro Laser Zap.wav", Some(Fx)),
            ("hat loop 140.wav", Some(Loops)),
            ("That thing.wav", None),
            ("Untitled.wav", None),
        ] {
            assert_eq!(kind_of(name, ""), expected, "{name}");
        }
    }

    #[test]
    fn the_name_beats_the_folder_and_the_nearest_folder_wins() {
        assert_eq!(kind_of("01.wav", "My Kit/Snares"), Some(CategoryKind::Snares));
        assert_eq!(kind_of("Clap.wav", "My Kit/Snares"), Some(CategoryKind::Claps));
        assert_eq!(kind_of("01.wav", "Loops/Kicks"), Some(CategoryKind::Kicks));
    }

    #[test]
    fn custom_and_renamed_categories_match() {
        let mut categories = defaults();
        categories[0].name = "Boom".to_owned();
        categories.push(Category { id: 99, name: "Open Hats".to_owned(), kind: None });
        assert_eq!(suggest("kick.wav", "", &categories), Some(1));
        assert_eq!(suggest("Trap Open Hat 4.wav", "", &categories), Some(99));
        categories.remove(0);
        assert_eq!(suggest("kick.wav", "", &categories), None);
    }
}
