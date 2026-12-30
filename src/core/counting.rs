//! Numbers inside names, in digits or in words: sorting by them, and counting on
//! from the highest one.

use super::numbers;

/// Names of drum machines, which look like numbers but don't count anything.
const MACHINES: [&str; 5] = ["505", "606", "707", "808", "909"];
/// More digits than this are a date or an ID.
const MAX_DIGITS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Letters {
    Upper,
    Lower,
    Title,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Written {
    /// At least this many digits.
    Digits(usize),
    /// With this between the words.
    Words(Letters, char),
}

/// A name that ends with a number: "KICK - FORTY FIVE", "Kick 45", "Kick (45)".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    start: String,
    pub number: i64,
    written: Written,
    /// The closing bracket, if there is one.
    end: &'static str,
}

impl Counted {
    /// Reads a name without its extension.
    pub fn read(stem: &str) -> Option<Self> {
        let (inner, end) = match stem.strip_suffix(')') {
            // Only a number of its own in brackets, not "(hard 2)".
            Some(inner) => {
                let open = inner.rfind('(')?;
                let number = Self::read_open(&inner[open + 1..])?;
                if !number.start.is_empty() {
                    return None;
                }
                (inner, ")")
            }
            None => (stem, ""),
        };
        let found = Self::read_open(inner)?;
        // A name that is only a number has nothing to count.
        found.start.contains(char::is_alphanumeric).then_some(Self { end, ..found })
    }

    fn read_open(text: &str) -> Option<Self> {
        let digits = text.bytes().rev().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let (start, number) = text.split_at(text.len() - digits);
            if digits > MAX_DIGITS || MACHINES.contains(&number) {
                return None;
            }
            let written = Written::Digits(digits);
            return Some(Self {
                start: start.to_owned(),
                number: number.parse().ok()?,
                written,
                end: "",
            });
        }
        // The longest run of words at the end that is one number.
        let words = words_of(text);
        if words.last()?.1 != text.len() {
            return None;
        }
        let mut found = None;
        for first in (0..words.len()).rev() {
            if first + 1 < words.len() && !is_joined(text, words[first].1, words[first + 1].0) {
                break;
            }
            let run: Vec<&str> = words[first..].iter().map(|&(a, b)| &text[a..b]).collect();
            if let Some(number) = numbers::from_words(&run) {
                found = Some((first, number));
            }
        }
        let (first, number) = found?;
        let at = words[first].0;
        let joint = match words.get(first + 1) {
            Some(_) => text[words[first].1..].chars().next(),
            None => text[..at].chars().next_back().filter(|c| matches!(c, '_' | '-')),
        };
        let shown = &text[at..];
        let letters = if !shown.contains(char::is_lowercase) {
            Letters::Upper
        } else if shown.contains(char::is_uppercase) {
            Letters::Title
        } else {
            Letters::Lower
        };
        let written = Written::Words(letters, joint.unwrap_or(' '));
        Some(Self { start: text[..at].to_owned(), number, written, end: "" })
    }

    /// Reads "KICK - ONE (TWO)", the second one called "KICK - ONE", as
    /// "KICK - ONE" and 2.
    pub fn read_copy(stem: &str) -> Option<(Self, i64)> {
        let inner = stem.strip_suffix(')')?;
        let (name, copy) = inner.rsplit_once('(')?;
        let copy = Self::read_open(copy).filter(|copy| copy.start.is_empty())?;
        Some((Self::read(name.trim_end())?, copy.number))
    }

    /// The same name with another number.
    pub fn with(&self, number: i64) -> String {
        let text = match self.written {
            Written::Digits(width) => format!("{number:0width$}"),
            Written::Words(letters, joint) => match numbers::to_words(number) {
                None => number.to_string(),
                Some(words) => {
                    let words = words.into_iter().map(|word| match letters {
                        Letters::Upper => word.to_uppercase(),
                        Letters::Lower => word.to_owned(),
                        Letters::Title => word[..1].to_uppercase() + &word[1..],
                    });
                    words.collect::<Vec<_>>().join(&joint.to_string())
                }
            },
        };
        format!("{}{text}{}", self.start, self.end)
    }

    /// Equal for names that are counted together.
    pub fn family(&self) -> String {
        format!("{}#{}", self.start.to_lowercase(), self.end)
    }
}

/// Where the runs of letters are.
fn words_of(text: &str) -> Vec<(usize, usize)> {
    let mut words = Vec::new();
    let mut start = None;
    for (at, c) in text.char_indices() {
        // A word that has digits in it is not a number word.
        match (start, c.is_alphanumeric()) {
            (None, true) => start = Some(at),
            (Some(from), false) => {
                words.push((from, at));
                start = None;
            }
            _ => {}
        }
    }
    words.extend(start.map(|from| (from, text.len())));
    words
}

fn is_joined(text: &str, end: usize, start: usize) -> bool {
    matches!(&text[end..start], " " | "_" | "-")
}

/// Text to sort by with `natural_order`: lowercase, with number words as digits,
/// so that ONE, TWO and TEN come in that order.
pub fn by_value(text: &str) -> String {
    let text = text.to_lowercase();
    let words = words_of(&text);
    let mut sorted = String::with_capacity(text.len());
    let (mut copied, mut first) = (0, 0);
    while first < words.len() {
        let mut found = None;
        let mut run = Vec::new();
        for (last, &(start, end)) in words.iter().enumerate().skip(first) {
            if last > first && !is_joined(&text, words[last - 1].1, start) {
                break;
            }
            run.push(&text[start..end]);
            if !numbers::is_number_word(&text[start..end]) {
                break;
            }
            if let Some(number) = numbers::from_words(&run) {
                found = Some((last, number));
            }
        }
        if let Some((last, number)) = found {
            sorted.push_str(&text[copied..words[first].0]);
            sorted.push_str(&number.to_string());
            copied = words[last].1;
            first = last;
        }
        first += 1;
    }
    sorted.push_str(&text[copied..]);
    sorted
}

/// [`by_value`] of a filename, without its extension.
pub fn file_by_value(name: &str) -> String {
    by_value(super::naming_engine::split_extension(name).0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::query::natural_order;

    #[test]
    fn number_words_sort_by_value() {
        let mut names = [
            "808 - EIGHT",
            "808 - EIGHTEEN",
            "808 - FIFTY",
            "808 - FIFTY FIVE",
            "808 - ONE (TWO)",
            "808 - ONE",
            "808 - HARD",
            "808 - TWO",
            "808 - ONE HUNDRED",
            "808 - 9",
        ];
        names.sort_by(|a, b| natural_order(&by_value(a), &by_value(b)));
        let expected = [
            "808 - ONE",
            "808 - ONE (TWO)",
            "808 - TWO",
            "808 - EIGHT",
            "808 - 9",
            "808 - EIGHTEEN",
            "808 - FIFTY",
            "808 - FIFTY FIVE",
            "808 - ONE HUNDRED",
            "808 - HARD",
        ];
        assert_eq!(names, expected);
        assert_eq!(by_value("Someone Often Tone"), "someone often tone");
        assert_eq!(by_value("(╯✧▽✧)╯808 - Twenty-One_x"), "(╯✧▽✧)╯808 - 21_x");
        assert_eq!(by_value("one two hundred"), "1 200");
    }

    #[test]
    fn names_count_on() {
        for (name, number, next) in [
            ("KICK - ONE", 1, "KICK - FORTY SIX"),
            ("Kick - Forty Five", 45, "Kick - Forty Six"),
            ("kick_one", 1, "kick_forty_six"),
            ("Kick 7", 7, "Kick 46"),
            ("Kick 007", 7, "Kick 046"),
            ("Cymbal (1)", 1, "Cymbal (46)"),
            ("(╯✧▽✧)╯808 - FIVE", 5, "(╯✧▽✧)╯808 - FORTY SIX"),
        ] {
            let counted = Counted::read(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!((counted.number, counted.with(46).as_str()), (number, next), "{name}");
            assert_eq!(counted.with(number), name);
        }
        for name in ["KICK 808", "KICK", "12", "ONE", "Take 20240131", "Snare (hard 2)", "Tone", ""]
        {
            assert_eq!(Counted::read(name), None, "{name}");
        }
        let family = |name: &str| Counted::read(name).unwrap().family();
        assert_eq!(family("KICK - ONE"), family("Kick - 12"));
    }

    #[test]
    fn copies_are_recognized() {
        for (name, base, copy) in [
            ("KICK - ONE (TWO)", 1, 2),
            ("Kick 5 (3)", 5, 3),
            ("Cymbal (1) (2)", 1, 2),
            ("KICK - FORTY FIVE (TWO)", 45, 2),
        ] {
            let (found, number) = Counted::read_copy(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!((found.number, number), (base, copy), "{name}");
        }
        for name in ["KICK - ONE", "Cymbal (1)", "KICK 808 (2)", "KICK - ONE (HARD)"] {
            assert_eq!(Counted::read_copy(name), None, "{name}");
        }
    }
}
