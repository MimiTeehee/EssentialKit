//! Turns filenames into new names by rules the user controls.
//!
//! A [`Template`] is an ordered list of rules. The first enabled rule that fits
//! a sample names it. This file only works out names: `rename_plan` checks them
//! against each other and the disk, and `renamer` carries them out.

use std::fmt::Write;

use serde::{Deserialize, Serialize};

use super::{
    categorizer, numbers,
    words::{self, Word},
};
use crate::database::models::{Category, CategoryKind};

/// Stands for the category's own name in a prefix or suffix.
pub const CATEGORY: &str = "{category}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    #[default]
    Upper,
    Lower,
    Title,
    Preserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NumberStyle {
    /// As written, with any leading zeros.
    Original,
    #[default]
    Words,
    Roman,
    /// Numbers are left out.
    Drop,
}

/// Which end of the name words are taken from when only some are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TakeFrom {
    #[default]
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WordOrder {
    #[default]
    WordsThenNumbers,
    NumbersThenWords,
    AsWritten,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Replacement {
    pub from: String,
    pub to: String,
}

/// Lists of words, each of which can also be a phrase. Case is ignored.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Dictionary {
    /// Always kept, on top of the word limit. Digits in them stay digits.
    pub preserve: Vec<String>,
    pub remove: Vec<String>,
    /// Kept before other words when there is a limit. Earlier ones win.
    pub priority: Vec<String>,
    pub replace: Vec<Replacement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub name: String,
    pub enabled: bool,
    /// Name of the category this rule is for. `None` fits every category.
    pub category: Option<String>,
    /// The rule fits only names with one of these words. Empty fits all.
    pub only_with: Vec<String>,
    /// Used as typed, except for [`CATEGORY`].
    pub prefix: String,
    pub suffix: String,
    /// Between the prefix and the rest.
    pub separator: String,
    pub word_separator: String,
    pub case: Case,
    pub numbers: NumberStyle,
    /// Leaves out words that only repeat the category, such as "Clap".
    pub drop_category_words: bool,
    /// The most words to keep, not counting numbers. `None` keeps all.
    pub max_words: Option<u8>,
    pub take_from: TakeFrom,
    pub order: WordOrder,
    pub words: Dictionary,
}

impl Default for Rule {
    fn default() -> Self {
        Self {
            name: "New rule".to_owned(),
            enabled: true,
            category: None,
            only_with: Vec::new(),
            prefix: CATEGORY.to_owned(),
            suffix: String::new(),
            separator: " - ".to_owned(),
            word_separator: " ".to_owned(),
            case: Case::Upper,
            numbers: NumberStyle::Words,
            drop_category_words: true,
            max_words: None,
            take_from: TakeFrom::Start,
            order: WordOrder::WordsThenNumbers,
            words: Dictionary::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Template {
    /// Words for every rule. A rule's own words win over these.
    pub words: Dictionary,
    pub rules: Vec<Rule>,
}

impl Default for Template {
    /// The built-in template: "CLAP - DIDDY", "SNARE - HARD THREE".
    fn default() -> Self {
        use CategoryKind::*;
        let short = Some(1);
        let rules = [
            (Kicks, "KICK", short, NumberStyle::Words),
            (Snares, "SNARE", short, NumberStyle::Words),
            (Claps, "CLAP", short, NumberStyle::Words),
            (HiHats, "HAT", short, NumberStyle::Words),
            (Bass808, "808", short, NumberStyle::Words),
            (Percussion, "PERC", short, NumberStyle::Words),
            (Fx, "FX", None, NumberStyle::Words),
            // The number in a loop's name is usually its tempo.
            (Loops, "LOOP", None, NumberStyle::Original),
            (Vocals, "VOX", None, NumberStyle::Words),
            (Other, "", None, NumberStyle::Words),
        ];
        let mut rules: Vec<Rule> = rules
            .into_iter()
            .map(|(kind, prefix, max_words, numbers)| Rule {
                name: kind.default_name().to_owned(),
                category: Some(kind.default_name().to_owned()),
                prefix: prefix.to_owned(),
                max_words,
                numbers,
                ..Rule::default()
            })
            .collect();
        rules.push(Rule { name: "Everything else".to_owned(), ..Rule::default() });
        let machines = ["808", "909", "707", "606"].map(str::to_owned).to_vec();
        Self { words: Dictionary { preserve: machines, ..Dictionary::default() }, rules }
    }
}

impl Rule {
    fn fits_category(&self, category: &Category) -> bool {
        self.category.as_deref().is_none_or(|wanted| same_category(wanted, category))
    }

    /// Whether every name that fits `later` is taken by this rule first.
    pub fn hides(&self, later: &Self) -> bool {
        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        self.enabled
            && phrases(&self.only_with).is_empty()
            && match (&self.category, &later.category) {
                (None, _) => true,
                (Some(own), Some(other)) => same(own, other),
                (Some(_), None) => false,
            }
    }
}

/// A built-in category that was renamed still answers to its first name.
pub fn same_category(name: &str, category: &Category) -> bool {
    let name = name.trim().to_lowercase();
    name == category.name.to_lowercase()
        || category.kind.is_some_and(|kind| kind.default_name().to_lowercase() == name)
}

/// A new name, before it has been checked against others.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Proposal {
    /// Everything before the suffix and extension.
    start: String,
    suffix: String,
    /// With its dot, exactly as it was.
    extension: String,
    word_separator: String,
    case: Case,
    numbers: NumberStyle,
    ends_with_number: bool,
    /// Why a person should look at this name before it is used.
    pub review: Option<String>,
}

impl Proposal {
    pub fn is_empty(&self) -> bool {
        self.start.trim().is_empty() && self.suffix.trim().is_empty()
    }

    pub fn filename(&self) -> String {
        format!("{}{}{}", self.start, self.suffix, self.extension)
    }

    /// The same name with a number added, for telling equal names apart.
    pub fn numbered(&self, number: i64) -> String {
        let number = number_text(number, self.numbers, self.case, &self.word_separator)
            .unwrap_or_else(|| number.to_string());
        let Self { start, suffix, extension, word_separator, .. } = self;
        if self.ends_with_number {
            // "ONE TWO" would read as one number.
            format!("{start}{word_separator}({number}){suffix}{extension}")
        } else {
            format!("{start}{word_separator}{number}{suffix}{extension}")
        }
    }
}

/// Splits "Clap 1.wav" into "Clap 1" and ".wav".
pub fn split_extension(filename: &str) -> (&str, &str) {
    match filename.rfind('.') {
        Some(dot) if dot > 0 => filename.split_at(dot),
        _ => (filename, ""),
    }
}

/// One entry of a word list, split the same way as filenames.
type Phrase = Vec<String>;

fn phrase(text: &str) -> Phrase {
    words::split(text).into_iter().map(|word| word.text.to_lowercase()).collect()
}

fn phrases(list: &[String]) -> Vec<Phrase> {
    let mut phrases: Vec<Phrase> =
        list.iter().map(|text| phrase(text)).filter(|phrase| !phrase.is_empty()).collect();
    // "hard hat" has to be tried before "hard". Stable, so that priority words
    // of equal length keep their order.
    phrases.sort_by_key(|phrase| std::cmp::Reverse(phrase.len()));
    phrases
}

struct Lists {
    preserve: Vec<Phrase>,
    remove: Vec<Phrase>,
    priority: Vec<Phrase>,
    replace: Vec<(Phrase, String)>,
}

impl Lists {
    fn new(dictionary: &Dictionary) -> Self {
        let mut replace: Vec<_> = dictionary
            .replace
            .iter()
            .map(|entry| (phrase(&entry.from), entry.to.trim().to_owned()))
            .filter(|(from, _)| !from.is_empty())
            .collect();
        replace.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        Self {
            preserve: phrases(&dictionary.preserve),
            remove: phrases(&dictionary.remove),
            // Order is the user's ranking here, so it is left alone.
            priority: dictionary.priority.iter().map(|text| phrase(text)).collect(),
            replace,
        }
    }
}

/// A template made ready for naming many samples.
pub struct Namer<'a> {
    shared: Lists,
    rules: Vec<(&'a Rule, Vec<Phrase>, Lists)>,
}

/// A word on its way into the new name.
struct Piece {
    text: String,
    lower: String,
    /// `None` for words, and for digits that are kept as they are.
    number: Option<Number>,
    fate: Fate,
}

#[derive(Clone, Copy)]
struct Number {
    /// `None` when it is too long to be a number we can count with.
    value: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Open,
    Keep,
    Drop,
}

impl Piece {
    fn new(word: Word) -> Self {
        let number = word.is_number().then(|| Number {
            value: word.text.parse::<i64>().ok().map(|n| if word.negative { -n } else { n }),
        });
        let text = if word.negative { format!("-{}", word.text) } else { word.text };
        Self { lower: text.to_lowercase(), text, number, fate: Fate::Open }
    }

    /// Text from the user's own replacement list. Digits in it stay digits.
    fn literal(text: &str) -> Self {
        Self { text: text.to_owned(), lower: text.to_lowercase(), number: None, fate: Fate::Open }
    }
}

impl<'a> Namer<'a> {
    pub fn new(template: &'a Template) -> Self {
        Self {
            shared: Lists::new(&template.words),
            rules: template
                .rules
                .iter()
                .filter(|rule| rule.enabled)
                .map(|rule| (rule, phrases(&rule.only_with), Lists::new(&rule.words)))
                .collect(),
        }
    }

    /// Works out a new name, or `None` when no rule fits.
    pub fn propose(&self, filename: &str, category: &Category) -> Option<Proposal> {
        let (stem, extension) = split_extension(filename);
        let split = words::split(stem);
        let negative = split.iter().any(|word| word.negative);
        let pieces: Vec<Piece> = split.into_iter().map(Piece::new).collect();
        let (rule, _, own) = self.rules.iter().find(|(rule, only_with, _)| {
            rule.fits_category(category)
                && (only_with.is_empty()
                    || only_with.iter().any(|phrase| find(&pieces, phrase, false).next().is_some()))
        })?;

        let mut pieces = replace(pieces, &own.replace, &self.shared.replace);
        // The first list to claim a word decides. A rule's lists go first.
        mark(&mut pieces, &own.preserve, Fate::Keep, false);
        mark(&mut pieces, &own.remove, Fate::Drop, false);
        if rule.drop_category_words {
            mark(&mut pieces, &category_phrases(category), Fate::Drop, true);
        }
        mark(&mut pieces, &self.shared.preserve, Fate::Keep, false);
        mark(&mut pieces, &self.shared.remove, Fate::Drop, false);

        let priority: Vec<&Phrase> = own.priority.iter().chain(&self.shared.priority).collect();
        limit_words(&mut pieces, rule, &priority);
        Some(assemble(rule, category, pieces, extension, negative))
    }
}

/// Start positions of `phrase`, in order and without overlaps.
fn find<'p>(
    pieces: &'p [Piece],
    phrase: &'p [String],
    any_plural: bool,
) -> impl Iterator<Item = usize> + 'p {
    let same = move |piece: &Piece, wanted: &String| {
        piece.lower == *wanted
            || (any_plural && categorizer::singular(&piece.lower) == categorizer::singular(wanted))
    };
    let mut next = 0;
    std::iter::from_fn(move || {
        while !phrase.is_empty() && next + phrase.len() <= pieces.len() {
            let at = next;
            next += 1;
            if pieces[at..].iter().zip(phrase).all(|(piece, wanted)| same(piece, wanted)) {
                next = at + phrase.len();
                return Some(at);
            }
        }
        None
    })
}

fn mark(pieces: &mut [Piece], phrases: &[Phrase], fate: Fate, any_plural: bool) {
    for phrase in phrases {
        let found: Vec<usize> = find(pieces, phrase, any_plural).collect();
        for at in found {
            for piece in &mut pieces[at..at + phrase.len()] {
                if piece.fate == Fate::Open {
                    piece.fate = fate;
                    if fate == Fate::Keep {
                        piece.number = None;
                    }
                }
            }
        }
    }
}

/// One pass over the name, so text that was put in is not replaced again.
fn replace(
    pieces: Vec<Piece>,
    own: &[(Phrase, String)],
    shared: &[(Phrase, String)],
) -> Vec<Piece> {
    let Some(longest) = own.iter().chain(shared).map(|(from, _)| from.len()).max() else {
        return pieces;
    };
    let mut result = Vec::with_capacity(pieces.len());
    let mut rest = pieces.into_iter().peekable();
    let mut upcoming: std::collections::VecDeque<Piece> = std::collections::VecDeque::new();
    loop {
        while upcoming.len() < longest && rest.peek().is_some() {
            upcoming.extend(rest.next());
        }
        let found = own.iter().chain(shared).find(|(from, _)| {
            from.len() <= upcoming.len()
                && from.iter().zip(&upcoming).all(|(wanted, piece)| piece.lower == *wanted)
        });
        if let Some((from, to)) = found {
            upcoming.drain(..from.len());
            result.extend(to.split_whitespace().map(Piece::literal));
        } else if let Some(piece) = upcoming.pop_front() {
            result.push(piece);
        } else {
            return result;
        }
    }
}

/// Words that say no more than the category itself does.
fn category_phrases(category: &Category) -> Vec<Phrase> {
    use CategoryKind::*;
    let known: &[&str] = match category.kind {
        Some(Kicks) => &["kick", "kik", "bass drum", "bd"],
        Some(Snares) => &["snare", "snr", "sd"],
        Some(Claps) => &["clap", "clp"],
        Some(HiHats) => &["hi hat", "hihat", "hat", "hh"],
        Some(Bass808) => &["808"],
        Some(Percussion) => &["percussion", "perc"],
        Some(Fx) => &["sound effect", "effect", "sfx", "fx"],
        Some(Loops) => &["loop"],
        Some(Vocals) => &["vocal", "vox"],
        Some(Other) | None => &[],
    };
    std::iter::once(phrase(&category.name))
        .chain(known.iter().map(|text| phrase(text)))
        .filter(|phrase| !phrase.is_empty())
        .collect()
}

fn limit_words(pieces: &mut [Piece], rule: &Rule, priority: &[&Phrase]) {
    let Some(limit) = rule.max_words else { return };
    let mut left = usize::from(limit);
    let is_open_word = |piece: &Piece| piece.fate == Fate::Open && piece.number.is_none();
    let mut chosen = vec![false; pieces.len()];
    for phrase in priority {
        for at in find(pieces, phrase, false) {
            for index in at..at + phrase.len() {
                if left > 0 && !chosen[index] && is_open_word(&pieces[index]) {
                    chosen[index] = true;
                    left -= 1;
                }
            }
        }
    }
    let mut order: Vec<usize> = (0..pieces.len()).collect();
    if rule.take_from == TakeFrom::End {
        order.reverse();
    }
    for index in order {
        if left > 0 && !chosen[index] && is_open_word(&pieces[index]) {
            chosen[index] = true;
            left -= 1;
        }
    }
    for (piece, chosen) in pieces.iter_mut().zip(chosen) {
        if piece.fate == Fate::Open && piece.number.is_none() && !chosen {
            piece.fate = Fate::Drop;
        }
    }
}

fn assemble(
    rule: &Rule,
    category: &Category,
    pieces: Vec<Piece>,
    extension: &str,
    negative: bool,
) -> Proposal {
    let mut kept: Vec<Piece> = pieces.into_iter().filter(|p| p.fate != Fate::Drop).collect();
    if rule.numbers == NumberStyle::Drop {
        kept.retain(|piece| piece.number.is_none());
    }
    // Stable sorts: both groups keep their own order.
    match rule.order {
        WordOrder::WordsThenNumbers => kept.sort_by_key(|piece| piece.number.is_some()),
        WordOrder::NumbersThenWords => kept.sort_by_key(|piece| piece.number.is_none()),
        WordOrder::AsWritten => {}
    }

    let mut review = None;
    let mut look = |reason: String| {
        review.get_or_insert(reason);
    };
    if kept.iter().filter(|piece| piece.number.is_some()).count() > 1 {
        look("It has more than one number.".to_owned());
    }
    let ends_with_number = kept.last().is_some_and(|piece| {
        piece.number.is_some() || piece.text.ends_with(|c: char| c.is_ascii_digit())
    });
    let mut body = String::new();
    for piece in &kept {
        if !body.is_empty() {
            body.push_str(&rule.word_separator);
        }
        match piece.number {
            None => body.push_str(&in_case(&piece.text, rule.case)),
            Some(_) if rule.numbers == NumberStyle::Original => body.push_str(&piece.text),
            Some(number) => {
                let written = number.value.and_then(|value| {
                    number_text(value, rule.numbers, rule.case, &rule.word_separator)
                });
                if written.is_none() {
                    let what =
                        if rule.numbers == NumberStyle::Roman { "Roman numerals" } else { "words" };
                    look(format!("{} can't be written in {what}, so it stays.", piece.text));
                }
                body.push_str(&written.unwrap_or_else(|| piece.text.clone()));
            }
        }
    }
    if negative && rule.numbers != NumberStyle::Drop {
        look("A dash before a number was read as a minus sign.".to_owned());
    }
    if body.is_empty() {
        look("No word or number was left to tell it apart.".to_owned());
    }

    let fill = |text: &str| text.replace(CATEGORY, &in_case(&category.name, rule.case));
    let mut start = fill(&rule.prefix);
    if !start.is_empty() && !body.is_empty() {
        start.push_str(&rule.separator);
    }
    start.push_str(&body);
    Proposal {
        start,
        suffix: fill(&rule.suffix),
        extension: extension.to_owned(),
        word_separator: rule.word_separator.clone(),
        case: rule.case,
        numbers: rule.numbers,
        ends_with_number,
        review,
    }
}

/// `None` when the style has no way to write this number.
fn number_text(value: i64, style: NumberStyle, case: Case, separator: &str) -> Option<String> {
    match style {
        NumberStyle::Original | NumberStyle::Drop => Some(value.to_string()),
        NumberStyle::Roman => numbers::to_roman(value).map(|roman| match case {
            Case::Lower => roman.to_lowercase(),
            _ => roman,
        }),
        NumberStyle::Words => {
            // There is no written original to preserve.
            let case = if case == Case::Preserve { Case::Title } else { case };
            let words = numbers::to_words(value)?;
            let words: Vec<String> = words.into_iter().map(|word| in_case(word, case)).collect();
            Some(words.join(separator))
        }
    }
}

fn in_case(text: &str, case: Case) -> String {
    match case {
        Case::Preserve => text.to_owned(),
        Case::Upper => text.to_uppercase(),
        Case::Lower => text.to_lowercase(),
        Case::Title => {
            let mut titled = String::with_capacity(text.len());
            let mut starts = true;
            for c in text.chars() {
                if starts {
                    titled.extend(c.to_uppercase());
                } else {
                    titled.extend(c.to_lowercase());
                }
                // "Don't" is one word, "Hi-Hats" is two.
                starts = !c.is_alphanumeric() && !matches!(c, '\'' | '’');
            }
            titled
        }
    }
}

/// One line that says what a rule does, for lists and summaries.
pub fn describe(rule: &Rule) -> String {
    let mut text = format!("{}{}", rule.prefix, rule.separator);
    let mut parts = Vec::new();
    match rule.max_words {
        None => parts.push("all words".to_owned()),
        Some(0) => {}
        Some(1) => parts.push("1 word".to_owned()),
        Some(count) => parts.push(format!("{count} words")),
    }
    match rule.numbers {
        NumberStyle::Original => parts.push("number as written".to_owned()),
        NumberStyle::Words => parts.push("number in words".to_owned()),
        NumberStyle::Roman => parts.push("Roman number".to_owned()),
        NumberStyle::Drop => {}
    }
    if rule.prefix.is_empty() {
        text.clear();
    }
    let _ = write!(text, "{}", parts.join(", "));
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn category(kind: CategoryKind) -> Category {
        Category { id: 1, name: kind.default_name().to_owned(), kind: Some(kind) }
    }

    fn custom(name: &str) -> Category {
        Category { id: 2, name: name.to_owned(), kind: None }
    }

    fn propose(template: &Template, name: &str, category: &Category) -> Proposal {
        Namer::new(template).propose(name, category).unwrap()
    }

    /// Names `name` as a clap, with one rule changed by `change`.
    fn clap(name: &str, change: impl FnOnce(&mut Rule)) -> String {
        let mut rule = Rule { prefix: "CLAP".to_owned(), ..Rule::default() };
        change(&mut rule);
        let template = Template { rules: vec![rule], ..Template::default() };
        propose(&template, name, &category(CategoryKind::Claps)).filename()
    }

    #[test]
    fn the_default_template_names_the_examples() {
        use CategoryKind::*;
        let template = Template::default();
        for (name, kind, expected) in [
            ("Clap 1.wav", Claps, "CLAP - ONE.wav"),
            ("Diddy Clap Amazing.wav", Claps, "CLAP - DIDDY.wav"),
            ("Clap 23.wav", Claps, "CLAP - TWENTY THREE.wav"),
            ("Clap 45.wav", Claps, "CLAP - FORTY FIVE.wav"),
            ("Hard Snare 03.wav", Snares, "SNARE - HARD THREE.wav"),
            ("Deep 808 Bass.wav", Bass808, "808 - DEEP.wav"),
            // And what the examples do not cover.
            ("KICK_01.WAV", Kicks, "KICK - ONE.WAV"),
            ("808 Kick 2.wav", Kicks, "KICK - 808 TWO.wav"),
            ("Closed Hi-Hat 3.flac", HiHats, "HAT - CLOSED THREE.flac"),
            ("OpenHat_02.wav", HiHats, "HAT - OPEN TWO.wav"),
            ("Rim Dry.wav", Percussion, "PERC - RIM.wav"),
            ("dark loop 140.mp3", Loops, "LOOP - DARK 140.mp3"),
            ("Glass break 2.wav", Other, "GLASS BREAK TWO.wav"),
        ] {
            let proposal = propose(&template, name, &category(kind));
            assert_eq!(proposal.filename(), expected, "{name}");
            assert_eq!(proposal.review, None, "{name}");
        }
        let subs = propose(&template, "Reese Bass long 4.wav", &custom("Reese Bass"));
        assert_eq!(subs.filename(), "REESE BASS - LONG FOUR.wav");
    }

    #[test]
    fn a_renamed_category_keeps_its_rule() {
        let boom = Category { id: 1, name: "Boom".to_owned(), kind: Some(CategoryKind::Kicks) };
        let proposal = propose(&Template::default(), "Boom kick fat.wav", &boom);
        assert_eq!(proposal.filename(), "KICK - FAT.wav");
    }

    #[test]
    fn case_and_number_styles() {
        assert_eq!(
            clap("dirty Clap 23.wav", |r| r.case = Case::Lower),
            "CLAP - dirty twenty three.wav"
        );
        assert_eq!(
            clap("dirty Clap 23.wav", |r| r.case = Case::Title),
            "CLAP - Dirty Twenty Three.wav"
        );
        assert_eq!(
            clap("DIRty Clap 23.wav", |r| r.case = Case::Preserve),
            "CLAP - DIRty Twenty Three.wav"
        );
        assert_eq!(clap("Clap 023.wav", |r| r.numbers = NumberStyle::Original), "CLAP - 023.wav");
        assert_eq!(clap("Clap 23.wav", |r| r.numbers = NumberStyle::Roman), "CLAP - XXIII.wav");
        assert_eq!(clap("Dry Clap 23.wav", |r| r.numbers = NumberStyle::Drop), "CLAP - DRY.wav");
        assert_eq!(clap("Clap 0.wav", |_| ()), "CLAP - ZERO.wav");
        assert_eq!(
            clap("Clap 12345.wav", |r| r.word_separator = "_".into()),
            "CLAP - TWELVE_THOUSAND_THREE_HUNDRED_FORTY_FIVE.wav"
        );
    }

    #[test]
    fn prefixes_suffixes_and_separators() {
        assert_eq!(
            clap("Dry Clap 2.wav", |r| {
                r.prefix = "clp".into();
                r.separator = "_".into();
                r.word_separator = "-".into();
                r.suffix = " (My Kit)".into();
            }),
            "clp_DRY-TWO (My Kit).wav"
        );
        assert_eq!(clap("Dry Clap.wav", |r| r.prefix = "".into()), "DRY.wav");
        assert_eq!(clap("Dry Clap.wav", |r| r.prefix = CATEGORY.into()), "CLAPS - DRY.wav");
    }

    #[test]
    fn word_lists() {
        let list = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
        let limited = |change: &dyn Fn(&mut Rule)| {
            clap("Fat Dirty Clap Vinyl One Shot 7.wav", |rule| {
                rule.max_words = Some(1);
                change(rule);
            })
        };
        assert_eq!(limited(&|_| ()), "CLAP - FAT SEVEN.wav");
        assert_eq!(limited(&|r| r.take_from = TakeFrom::End), "CLAP - SHOT SEVEN.wav");
        assert_eq!(
            limited(&|r| r.words.priority = list(&["vinyl", "dirty"])),
            "CLAP - VINYL SEVEN.wav"
        );
        assert_eq!(limited(&|r| r.words.remove = list(&["FAT"])), "CLAP - DIRTY SEVEN.wav");
        assert_eq!(
            limited(&|r| r.words.preserve = list(&["one shot"])),
            "CLAP - FAT ONE SHOT SEVEN.wav"
        );
        assert_eq!(limited(&|r| r.max_words = Some(0)), "CLAP - SEVEN.wav");
        assert_eq!(limited(&|r| r.drop_category_words = false), "CLAP - FAT SEVEN.wav");
        assert_eq!(
            clap("Fat Clap One Shot.wav", |r| {
                r.words.remove = list(&["one shot"]);
                r.words.replace = vec![
                    Replacement { from: "fat".into(), to: "Phat 2".into() },
                    Replacement { from: "phat".into(), to: "never".into() },
                ];
            }),
            "CLAP - PHAT 2.wav"
        );
        // An order the user picked.
        let ordered = |order| clap("3 Fat Clap Dry.wav", |r| r.order = order);
        assert_eq!(ordered(WordOrder::WordsThenNumbers), "CLAP - FAT DRY THREE.wav");
        assert_eq!(ordered(WordOrder::NumbersThenWords), "CLAP - THREE FAT DRY.wav");
        assert_eq!(ordered(WordOrder::AsWritten), "CLAP - THREE FAT DRY.wav");
    }

    #[test]
    fn a_rules_own_words_win_over_the_shared_ones() {
        let mut template = Template::default();
        template.words.remove = vec!["dry".into(), "wet".into()];
        template.rules[2].words.preserve = vec!["dry".into()];
        let claps = category(CategoryKind::Claps);
        let proposal = propose(&template, "Wet Dry Clap.wav", &claps);
        assert_eq!(proposal.filename(), "CLAP - DRY.wav");
        // "808" is preserved for all, but says nothing in the 808 category.
        let bass = category(CategoryKind::Bass808);
        assert_eq!(propose(&template, "808 Long.wav", &bass).filename(), "808 - LONG.wav");
    }

    #[test]
    fn the_first_enabled_rule_that_fits_is_used() {
        let mut template = Template::default();
        let open = Rule {
            category: Some("hi-hats".into()),
            only_with: vec!["open".into()],
            prefix: "OPEN HAT".into(),
            words: Dictionary { remove: vec!["open".into()], ..Dictionary::default() },
            ..Rule::default()
        };
        assert!(!open.hides(&template.rules[3]));
        assert!(template.rules[3].hides(&open));
        template.rules.insert(0, open);
        let hats = category(CategoryKind::HiHats);
        assert_eq!(propose(&template, "Open Hat 1.wav", &hats).filename(), "OPEN HAT - ONE.wav");
        assert_eq!(propose(&template, "Tight Hat 1.wav", &hats).filename(), "HAT - TIGHT ONE.wav");
        template.rules[0].enabled = false;
        assert_eq!(propose(&template, "Open Hat 1.wav", &hats).filename(), "HAT - OPEN ONE.wav");
        template.rules.clear();
        assert_eq!(Namer::new(&template).propose("Open Hat.wav", &hats), None);
    }

    #[test]
    fn unclear_names_ask_for_review() {
        let claps = category(CategoryKind::Claps);
        let template = Template::default();
        for name in [
            "Clap 1 2.wav",
            "Clap.wav",
            "Clap -5.wav",
            "Clap 9999999999999999.wav",
            "Clap 99999999999999999999.wav",
        ] {
            assert!(propose(&template, name, &claps).review.is_some(), "{name}");
        }
        let mut roman = Template::default();
        roman.rules[2].numbers = NumberStyle::Roman;
        for name in ["Clap 0.wav", "Clap 4000.wav"] {
            assert!(propose(&roman, name, &claps).review.is_some(), "{name}");
        }
        assert_eq!(propose(&template, "Clap -5.wav", &claps).filename(), "CLAP - MINUS FIVE.wav");
    }

    #[test]
    fn repeated_names_can_be_numbered() {
        let claps = category(CategoryKind::Claps);
        let mut template = Template::default();
        template.rules[2].suffix = " X".into();
        assert_eq!(propose(&template, "Diddy.wav", &claps).numbered(2), "CLAP - DIDDY TWO X.wav");
        assert_eq!(propose(&template, "Clap 1.wav", &claps).numbered(2), "CLAP - ONE (TWO) X.wav");
    }

    #[test]
    fn odd_filenames_do_not_break_anything() {
        let other = category(CategoryKind::Other);
        let template = Template::default();
        for (name, expected) in [
            ("", ""),
            (".wav", "WAV"),
            ("noext", "NOEXT"),
            ("a.b.wav", "A B.wav"),
            ("---.wav", ".wav"),
        ] {
            assert_eq!(propose(&template, name, &other).filename(), expected, "{name:?}");
        }
        assert!(propose(&template, "---.wav", &other).is_empty());
    }

    #[test]
    fn templates_survive_toml() {
        let mut template = Template::default();
        template.rules[0].max_words = None;
        template.rules[1].words.replace = vec![Replacement { from: "a".into(), to: "b".into() }];
        let text = toml::to_string_pretty(&template).unwrap();
        assert_eq!(toml::from_str::<Template>(&text).unwrap(), template);
    }
}
