//! Splits filenames into words. Used to suggest categories and to build names.

/// Characters that belong to a word when they follow a letter: "Don't", "C#",
/// "A$AP".
const INSIDE_WORDS: [char; 5] = ['\'', '’', '#', '$', '&'];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    /// As written, without the minus sign of a negative number.
    pub text: String,
    /// A number with a minus sign right before it, as in "Tone -5". The sign in
    /// "Tone-5" is a separator.
    pub negative: bool,
}

impl Word {
    pub fn is_number(&self) -> bool {
        !self.text.is_empty() && self.text.bytes().all(|byte| byte.is_ascii_digit())
    }
}

/// Splits at punctuation, between letters and digits, and at camelCase humps.
/// "808s" and "2nd" stay whole.
pub fn split(text: &str) -> Vec<Word> {
    let chars: Vec<char> = text.chars().collect();
    let is_inside =
        |i: usize| INSIDE_WORDS.contains(&chars[i]) && i > 0 && chars[i - 1].is_alphabetic();
    let mut words: Vec<Word> = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        if !chars[start].is_alphanumeric() {
            start += 1;
            continue;
        }
        let mut end = start + 1;
        while end < chars.len() && (chars[end].is_alphanumeric() || is_inside(end)) {
            let (p, c) = (chars[end - 1], chars[end]);
            let joined = is_inside(end)
                || if p.is_numeric() || c.is_numeric() {
                    p.is_numeric()
                        && (c.is_numeric() || ends_a_number(&chars[start..], end - start))
                } else {
                    // Also joins letters that follow a symbol.
                    !(p.is_lowercase() && c.is_uppercase())
                };
            if !joined {
                break;
            }
            end += 1;
        }
        let word: String = chars[start..end].iter().collect();
        let sign = start > 0 && chars[start - 1] == '-';
        let opens = start < 2 || !(chars[start - 2].is_alphanumeric() || chars[start - 2] == '-');
        words.push(Word {
            negative: sign && opens && chars[start].is_ascii_digit(),
            // A closing quote is not part of the word, but the sharp of "C#" is.
            text: word.trim_end_matches(['\'', '’', '$', '&']).to_owned(),
        });
        start = end;
    }
    words
}

/// Whether the letters from `at` are the ending of a number: "s", "nd".
fn ends_a_number(chars: &[char], at: usize) -> bool {
    let letters: String = chars[at..]
        .iter()
        .take_while(|c| c.is_alphabetic())
        .take(3)
        .flat_map(|c| c.to_lowercase())
        .collect();
    let starts_with_digits = chars[..at].iter().all(|c| c.is_numeric());
    // Inside the ending itself, only its last letter is left.
    if starts_with_digits {
        matches!(letters.as_str(), "s" | "st" | "nd" | "rd" | "th")
    } else {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<String> {
        split(text).into_iter().map(|word| word.text).collect()
    }

    #[test]
    fn words_are_found_in_messy_names() {
        for (name, expected) in [
            ("Diddy Clap Amazing", vec!["Diddy", "Clap", "Amazing"]),
            ("KICK01", vec!["KICK", "01"]),
            ("OpenHat_02", vec!["Open", "Hat", "02"]),
            ("808s_long", vec!["808s", "long"]),
            ("808sub", vec!["808", "sub"]),
            ("the 2nd-take(3)", vec!["the", "2nd", "take", "3"]),
            ("Don't Stop", vec!["Don't", "Stop"]),
            ("A$AP C# R&B rock & roll'", vec!["A$AP", "C#", "R&B", "rock", "roll"]),
            ("C#4", vec!["C#", "4"]),
            ("Été déjàVu", vec!["Été", "déjà", "Vu"]),
            (" -- ", vec![]),
        ] {
            assert_eq!(texts(name), expected, "{name}");
        }
    }

    #[test]
    fn a_minus_sign_counts_only_when_it_stands_apart() {
        let negative = |name: &str| split(name).last().unwrap().negative;
        assert!(negative("Tone -5"));
        assert!(negative("-5"));
        assert!(!negative("Tone-5"));
        assert!(!negative("Tone - 5"));
        assert!(!negative("Tone --5"));
        assert!(!negative("Tone -five"));
    }
}
