//! The icons that `IconIndex` in an `.nfo` file can name, with words to find them.
//!
//! FL Studio draws its browser icons with its own icon font. `IconIndex` counts
//! characters from [`FIRST`], so any character has a number, also those that come
//! before it, whose numbers are negative. How sure that is: `docs/nfo-format.md`.
//!
//! The font belongs to Image-Line, so RUMBLE only reads the one that is installed.

use skrifa::{
    FontRef, GlyphNames, MetadataProvider,
    instance::{LocationRef, Size},
};

/// The character with number 0.
const FIRST: i32 = 0xF100;
/// Characters in this range look different in every font.
const PRIVATE: std::ops::RangeInclusive<char> = '\u{E000}'..='\u{F8FF}';
/// How far a picture may reach to the right, in font sizes. FL Studio doesn't
/// shrink icons: measured in FL Studio 2026, the name starts at about 1.2 of them.
const WIDEST: f32 = 1.2;
/// The same for the height. The rows are 21 pixels apart, and icons 16 in size.
const TALLEST: f32 = 1.31;

const NAMES: &str = include_str!("icon_names.txt");
const SYMBOLS: &str = include_str!("icon_symbols.txt");

pub fn char_of(index: i32) -> Option<char> {
    let code = FIRST.checked_add(index)?;
    char::from_u32(u32::try_from(code).ok()?).filter(|c| !c.is_control())
}

pub const fn index_of(character: char) -> i32 {
    character as i32 - FIRST
}

/// What to draw for a character. The wide letters look like ordinary ones.
pub fn drawn_as(character: char) -> char {
    match character {
        '！'..='～' => char::from_u32(character as u32 - 0xFEE0).unwrap_or(character),
        _ => character,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    /// A choice from FL Studio's icons. They are in `FlStudio` as well.
    Drumkits,
    FlStudio,
    Letters,
    Latin,
    Greek,
    Circled,
    Numbers,
    Units,
    Math,
    Arrows,
    Lines,
    Blocks,
    Shapes,
    Symbols,
    Dingbats,
    Technical,
}

impl Group {
    pub const ALL: [Self; 16] = [
        Self::Drumkits,
        Self::FlStudio,
        Self::Letters,
        Self::Latin,
        Self::Greek,
        Self::Circled,
        Self::Numbers,
        Self::Units,
        Self::Math,
        Self::Arrows,
        Self::Lines,
        Self::Blocks,
        Self::Shapes,
        Self::Symbols,
        Self::Dingbats,
        Self::Technical,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::Drumkits => "For drumkits",
            Self::FlStudio => "FL Studio",
            Self::Letters => "Letters",
            Self::Latin => "Accents",
            Self::Greek => "Greek",
            Self::Circled => "Circled",
            Self::Numbers => "Numbers",
            Self::Units => "Units",
            Self::Math => "Math",
            Self::Arrows => "Arrows",
            Self::Lines => "Lines",
            Self::Blocks => "Blocks",
            Self::Shapes => "Shapes",
            Self::Symbols => "Symbols",
            Self::Dingbats => "Dingbats",
            Self::Technical => "Technical",
        }
    }

    /// As in the headings of the list of symbols.
    fn from_heading(text: &str) -> Option<Self> {
        match text {
            "Latin" => Some(Self::Latin),
            _ => Self::ALL.into_iter().find(|group| group.title() == text),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    pub index: i32,
    pub character: char,
    pub name: String,
    pub group: Group,
    /// Whether it is in [`Group::Drumkits`] too.
    pub for_drumkits: bool,
    /// Covers the folder's name or the rows beside it in FL Studio, so it is not
    /// offered. Its number still has a name.
    pub too_large: bool,
    /// Name and other words, in lower case.
    words: String,
}

impl Icon {
    pub fn is_in(&self, group: Group) -> bool {
        self.group == group || (group == Group::Drumkits && self.for_drumkits)
    }

    /// How well it fits, lowest first, or `None` if it doesn't.
    fn rank(&self, search: &Search) -> Option<u8> {
        if search.number == Some(self.index) || search.character == Some(self.character) {
            return Some(0);
        }
        // A mark such as “!” has no words, and only finds itself.
        if search.words.is_empty() {
            return None;
        }
        let mut worst = 0;
        for wanted in &search.words {
            let mut words = self.words.split_whitespace();
            worst = worst.max(if words.clone().any(|word| word == wanted) {
                1
            } else if words.any(|word| word.starts_with(wanted.as_str())) {
                2
            } else if wanted.chars().count() > 2 && self.words.contains(wanted.as_str()) {
                3
            } else {
                return None;
            });
        }
        Some(worst)
    }
}

struct Search {
    words: Vec<String>,
    number: Option<i32>,
    character: Option<char>,
}

impl Search {
    fn new(text: &str) -> Self {
        let text = text.trim();
        let mut characters = text.chars();
        let character = characters.next().filter(|_| characters.next().is_none());
        Self {
            words: words(text).split_whitespace().map(str::to_owned).collect(),
            number: text.trim_start_matches('#').parse().ok(),
            // A letter that is typed means the wide one, which FL Studio's font
            // has no picture for.
            character: character.map(|c| match c {
                '!'..='~' => char::from_u32(c as u32 + 0xFEE0).unwrap_or(c),
                _ => c,
            }),
        }
    }
}

/// Lower case, with a space for everything that is not part of a word.
fn words(text: &str) -> String {
    let lower = text.to_lowercase();
    // “hi-hat” is found as hi, hat and hihat.
    let joined: String = lower
        .split_whitespace()
        .filter(|word| word.contains('-'))
        .fold(String::new(), |all, w| all + " " + &w.replace(|c: char| !c.is_alphanumeric(), ""));
    lower.replace(|c: char| !c.is_alphanumeric(), " ") + &joined
}

/// A picture in FL Studio's icon font, and what the font calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Glyph {
    pub character: char,
    pub name: String,
    /// See [`Icon::too_large`].
    pub too_large: bool,
}

/// The pictures in an icon font, in the order of their characters. Empty places
/// are left out. `None` if this is not a font.
pub fn read_font(bytes: &[u8]) -> Option<Vec<Glyph>> {
    let font = FontRef::from_index(bytes, 0).ok()?;
    let names = GlyphNames::new(&font);
    let metrics = font.glyph_metrics(Size::new(1.0), LocationRef::default());
    let mut glyphs: Vec<Glyph> = font
        .charmap()
        .mappings()
        .filter_map(|(code, id)| {
            let character = char::from_u32(code).filter(|c| !c.is_control())?;
            let bounds = metrics.bounds(id)?;
            let (width, height) = (bounds.x_max - bounds.x_min, bounds.y_max - bounds.y_min);
            if width <= 0.0 || height <= 0.0 {
                return None;
            }
            let name = names.get(id).map(|name| name.as_str().to_owned()).unwrap_or_default();
            let too_large = bounds.x_max > WIDEST || height > TALLEST;
            Some(Glyph { character, name, too_large })
        })
        .collect();
    glyphs.sort_by_key(|glyph| glyph.character);
    glyphs.dedup_by_key(|glyph| glyph.character);
    Some(glyphs)
}

/// Turns a name like `EQ2_LowPass` into “EQ2 low pass”.
fn readable(name: &str) -> String {
    let mut text = String::new();
    let mut before = ' ';
    let mut parts = name.split('_').filter(|part| !part.is_empty()).peekable();
    // Where the picture is used in FL Studio, in short.
    let place = match parts.peek().copied() {
        Some("sb" | "pb" | "hint") => Some(""),
        Some("PR") => Some("Piano roll"),
        Some("PL") => Some("Playlist"),
        Some("EE" | "Edison") => Some("Edison"),
        Some("Env") => Some("Envelope"),
        Some("MEArp") => Some("Arpeggio"),
        Some("PlugTab") => Some("Plugin tab"),
        Some("DW") => Some("DirectWave"),
        Some("CR") => Some("Control"),
        _ => None,
    };
    if let Some(place) = place {
        parts.next();
        text.push_str(place);
    }
    for part in parts {
        if !text.is_empty() {
            text.push(' ');
        }
        for c in part.chars() {
            if c.is_uppercase() && before.is_lowercase() {
                text.push(' ');
            }
            text.push(c);
            before = c;
        }
        before = ' ';
    }
    // Only the first word starts with a capital, except for short forms.
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let short = word.chars().filter(|c| c.is_uppercase()).count() > 1;
        out.push(if short { word.to_owned() } else { word.to_lowercase() });
    }
    capital(&out.join(" "))
}

fn capital(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |c| c.to_uppercase().chain(characters).collect())
}

/// A line that starts with a character's number.
fn entry(line: &str) -> Option<(char, &str)> {
    let (code, text) = line.split_once(' ')?;
    Some((char::from_u32(u32::from_str_radix(code, 16).ok()?)?, text))
}

/// Every icon that can be offered on this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Catalog {
    icons: Vec<Icon>,
}

impl Catalog {
    /// `font` has the pictures of FL Studio's icon font. Without it, the icons
    /// that RUMBLE knows by name are offered. `width` tells how wide one of the
    /// other characters is, in font sizes, or `None` if no font has it.
    pub fn new(font: Option<&[Glyph]>, mut width: impl FnMut(char) -> Option<f32>) -> Self {
        let known: Vec<(char, bool, &str, &str)> = NAMES
            .lines()
            .filter_map(|line| {
                let (character, text) = entry(line)?;
                let (name, more) = text.split_once('|').unwrap_or((text, ""));
                let picked = name.starts_with('*');
                Some((character, picked, name.trim_start_matches('*'), more))
            })
            .collect();
        let icon = |character, group, name: String, more: &str, for_drumkits| Icon {
            index: index_of(character),
            character,
            words: words(&format!("{name} {more}")),
            name,
            group,
            for_drumkits,
            too_large: font.is_some_and(|font| {
                font.iter().any(|glyph| glyph.character == character && glyph.too_large)
            }),
        };
        let mut icons = Vec::new();
        // The choice for drumkits comes in the order of the list.
        let has = |character| {
            font.is_none_or(|font| font.iter().any(|glyph| glyph.character == character))
        };
        for &(character, picked, name, more) in &known {
            if (picked || font.is_none()) && has(character) {
                icons.push(icon(character, Group::FlStudio, name.to_owned(), more, picked));
            }
        }
        let mut rest: Vec<&Glyph> = font.unwrap_or_default().iter().collect();
        // Icons of the browser and of channels first, then those of its windows.
        rest.sort_by_key(|glyph| {
            let place = match glyph.character {
                '\u{F400}'.. => 0,
                '\u{F100}'.. => 1,
                '\u{F000}'.. => 2,
                _ => 3,
            };
            (place, glyph.character)
        });
        for glyph in rest {
            match known.iter().find(|(character, ..)| *character == glyph.character) {
                Some((_, true, ..)) => {}
                Some((character, _, name, more)) => {
                    icons.push(icon(*character, Group::FlStudio, (*name).to_owned(), more, false));
                }
                None => {
                    let code = u32::from(glyph.character);
                    let nameless = glyph.name.is_empty() || glyph.name == format!("uni{code:04X}");
                    let name = if nameless {
                        format!("Icon {}", index_of(glyph.character))
                    } else {
                        readable(&glyph.name)
                    };
                    icons.push(icon(glyph.character, Group::FlStudio, name, &glyph.name, false));
                }
            }
        }
        let mut group = Group::Letters;
        for line in SYMBOLS.lines() {
            if let Some(heading) = line.strip_prefix("# ") {
                group = Group::from_heading(heading).unwrap_or(group);
            } else if let Some((character, name)) = entry(line)
                && !font.is_some_and(|font| font.iter().any(|g| g.character == character))
                && width(drawn_as(character)).is_some_and(|width| width <= WIDEST)
            {
                icons.push(icon(character, group, capital(name), group.title(), false));
            }
        }
        Self { icons }
    }

    pub fn icons(&self) -> &[Icon] {
        &self.icons
    }

    pub fn get(&self, index: i32) -> Option<&Icon> {
        self.icons.iter().find(|icon| icon.index == index)
    }

    /// The icons that have every word of the text, the best first. Also finds an
    /// icon by its number, and a character by itself.
    pub fn find(&self, text: &str) -> Vec<&Icon> {
        let icons = self.icons.iter().filter(|icon| !icon.too_large);
        if text.trim().is_empty() {
            return icons.collect();
        }
        let search = Search::new(text);
        let mut found: Vec<(u8, &Icon)> =
            icons.filter_map(|icon| Some((icon.rank(&search)?, icon))).collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, icon)| icon).collect()
    }
}

/// Whether the look of this character depends on having FL Studio's own font.
pub fn is_private(character: char) -> bool {
    PRIVATE.contains(&character)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph(character: char, name: &str) -> Glyph {
        Glyph { character, name: name.to_owned(), too_large: false }
    }

    fn names(catalog: &Catalog, text: &str) -> Vec<String> {
        catalog.find(text).iter().map(|icon| icon.name.clone()).collect()
    }

    #[test]
    fn numbers_and_characters_match() {
        assert_eq!(char_of(772), Some('\u{F404}'));
        assert_eq!(char_of(-101), Some('\u{F09B}'));
        assert_eq!(index_of('\u{F134}'), 52);
        assert_eq!(index_of('★'), 0x2605 - 0xF100);
        for index in [i32::MIN, i32::MAX, -0xF101, -0xF100, 0x11_0000] {
            assert_eq!(char_of(index), None, "{index}");
        }
    }

    #[test]
    fn every_line_of_the_lists_can_be_read() {
        for line in NAMES.lines().chain(SYMBOLS.lines()) {
            let heading = line.strip_prefix("# ");
            assert!(heading.is_some() || entry(line).is_some(), "{line}");
        }
        for heading in SYMBOLS.lines().filter_map(|line| line.strip_prefix("# ")) {
            assert!(Group::from_heading(heading).is_some(), "{heading}");
        }
        let mut seen = std::collections::HashSet::new();
        let all = Catalog::new(None, |_| Some(1.0));
        for icon in all.icons() {
            assert!(seen.insert(icon.index), "{} is there twice", icon.name);
            assert_eq!(char_of(icon.index), Some(icon.character));
        }
        assert!(all.icons().len() > 2000);
        for group in Group::ALL {
            assert!(all.icons().iter().any(|icon| icon.is_in(group)), "{group:?} is empty");
        }
    }

    #[test]
    fn letters_avoid_the_pictures_in_fl_studios_font() {
        let font = [glyph('A', "A"), glyph('\u{F405}', "Kick_drum")];
        let catalog = Catalog::new(Some(&font), |_| Some(1.0));
        let letter = catalog.find("A").into_iter().next().unwrap();
        assert_eq!((letter.character, letter.group), ('Ａ', Group::Letters));
        assert_eq!(drawn_as(letter.character), 'A');
        assert_eq!(catalog.get(index_of('A')).unwrap().name, "Keypad and piano");
    }

    #[test]
    fn search_finds_words_numbers_and_characters() {
        let font = [
            glyph('\u{F405}', "Kick_drum"),
            glyph('\u{F4EF}', "Hi_Hat"),
            glyph('\u{F0B3}', "Edison_Norm"),
            glyph('\u{F0D3}', "uniF0D3"),
        ];
        let catalog = Catalog::new(Some(&font), |_| Some(1.0));
        assert_eq!(names(&catalog, "kick")[0], "Kick drum");
        assert_eq!(names(&catalog, " 808 KICKS "), ["Kick drum"]);
        for text in ["hihat", "hi-hat", "hi hat", "Hats"] {
            assert_eq!(names(&catalog, text)[0], "Hi-hat", "{text}");
        }
        assert_eq!(names(&catalog, "773")[0], "Kick drum");
        assert_eq!(names(&catalog, "-77")[0], "Edison norm");
        assert_eq!(names(&catalog, "-45")[0], "Icon -45");
        assert_eq!(names(&catalog, "★"), ["Black star"]);
        assert_eq!(names(&catalog, "!"), ["Exclamation mark"]);
        assert!(names(&catalog, "arrow right")[0].to_lowercase().contains("arrow"));
        assert!(names(&catalog, "no such icon").is_empty());
        assert!(names(&catalog, "?!").is_empty());
        assert_eq!(catalog.find("").len(), catalog.icons().len());
    }

    #[test]
    fn only_what_can_be_drawn_is_offered() {
        let catalog = Catalog::new(Some(&[]), |c| (c == '★').then_some(1.0));
        assert_eq!(catalog.icons().len(), 1);
        let without_font = Catalog::new(None, |_| None);
        assert_eq!(without_font.get(773).unwrap().name, "Kick drum");
    }

    #[test]
    fn icons_that_cover_the_name_are_not_offered() {
        let wide = Glyph { too_large: true, ..glyph('A', "A") };
        let font = [wide, glyph('\u{F405}', "Kick_drum")];
        let catalog = Catalog::new(Some(&font), |c| Some(if c == '⟵' { 1.6 } else { 1.0 }));
        assert!(names(&catalog, "keypad").is_empty());
        assert!(catalog.find("").iter().all(|icon| !icon.too_large));
        // A file that has the number already still gets its name.
        let icon = catalog.get(index_of('A')).unwrap();
        assert!(icon.too_large && icon.name == "Keypad and piano");
        assert_eq!(catalog.get(index_of('⟵')), None);
    }

    #[test]
    fn names_from_the_font_are_readable() {
        for (name, expected) in [
            ("EQ2_LowPass", "EQ2 low pass"),
            ("PR_mono_brush", "Piano roll mono brush"),
            ("sb_mp3", "Mp3"),
            ("Drum_machine", "Drum machine"),
            ("Piano__keyboard", "Piano keyboard"),
            ("LFO_sine", "LFO sine"),
        ] {
            assert_eq!(readable(name), expected);
        }
    }

    #[test]
    fn what_is_not_a_font_is_refused() {
        assert_eq!(read_font(b"not a font"), None);
    }
}
