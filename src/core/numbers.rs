//! Writes whole numbers as words or Roman numerals.

/// Largest number that is written as words, up or down from zero: one below a
/// quadrillion. Anything larger is an ID or a date, not a take number.
pub const MAX_WORDS: i64 = 999_999_999_999_999;
/// Roman numerals have no zero, no negatives, and no standard form past this.
pub const MAX_ROMAN: i64 = 3999;

const SMALL: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] =
    ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const SCALES: [(i64, &str); 4] = [
    (1_000_000_000_000, "trillion"),
    (1_000_000_000, "billion"),
    (1_000_000, "million"),
    (1000, "thousand"),
];

/// Lowercase words for a number from -[`MAX_WORDS`] to [`MAX_WORDS`], such as
/// `["twenty", "three"]`. Returns `None` outside that range.
pub fn to_words(number: i64) -> Option<Vec<&'static str>> {
    if !(-MAX_WORDS..=MAX_WORDS).contains(&number) {
        return None;
    }
    let mut words = Vec::new();
    if number < 0 {
        words.push("minus");
    }
    let mut rest = number.abs();
    if rest == 0 {
        words.push(SMALL[0]);
    }
    for (scale, name) in SCALES {
        if rest >= scale {
            below_thousand(rest / scale, &mut words);
            words.push(name);
            rest %= scale;
        }
    }
    below_thousand(rest, &mut words);
    Some(words)
}

fn below_thousand(mut number: i64, words: &mut Vec<&'static str>) {
    if number >= 100 {
        words.push(SMALL[(number / 100) as usize]);
        words.push("hundred");
        number %= 100;
    }
    if number >= 20 {
        words.push(TENS[(number / 10) as usize]);
        number %= 10;
    }
    if number > 0 {
        words.push(SMALL[number as usize]);
    }
}

pub fn is_number_word(word: &str) -> bool {
    let is = |known: &str| known.eq_ignore_ascii_case(word);
    !word.is_empty()
        && (SMALL.iter().chain(&TENS).any(|known| is(known))
            || is("hundred")
            || SCALES.iter().any(|(_, name)| is(name)))
}

/// The opposite of [`to_words`], in any case. Only takes what that would write, so
/// "one two" is no number. Knows no negative numbers.
pub fn from_words(words: &[&str]) -> Option<i64> {
    let (mut total, mut part) = (0_i64, 0_i64);
    for word in words {
        let word = word.to_ascii_lowercase();
        let place = |list: &[&str]| list.iter().position(|w| !w.is_empty() && **w == word);
        if let Some(small) = place(&SMALL) {
            part = part.checked_add(small as i64)?;
        } else if let Some(tens) = place(&TENS) {
            part = part.checked_add(tens as i64 * 10)?;
        } else if word == "hundred" {
            part = part.checked_mul(100)?;
        } else {
            let (scale, _) = SCALES.iter().find(|(_, name)| *name == word)?;
            total = total.checked_add(part.checked_mul(*scale)?)?;
            part = 0;
        }
    }
    let number = total.checked_add(part)?;
    let same = to_words(number)?;
    let same =
        same.len() == words.len() && same.iter().zip(words).all(|(a, b)| a.eq_ignore_ascii_case(b));
    same.then_some(number)
}

/// Roman numerals for 1 to [`MAX_ROMAN`]. Returns `None` outside that range.
pub fn to_roman(number: i64) -> Option<String> {
    const NUMERALS: [(i64, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    if !(1..=MAX_ROMAN).contains(&number) {
        return None;
    }
    let mut rest = number;
    let mut roman = String::new();
    for (value, numeral) in NUMERALS {
        while rest >= value {
            roman.push_str(numeral);
            rest -= value;
        }
    }
    Some(roman)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_become_words() {
        for (number, expected) in [
            (0, "zero"),
            (1, "one"),
            (10, "ten"),
            (13, "thirteen"),
            (20, "twenty"),
            (23, "twenty three"),
            (45, "forty five"),
            (100, "one hundred"),
            (101, "one hundred one"),
            (808, "eight hundred eight"),
            (1000, "one thousand"),
            (1_000_001, "one million one"),
            (12_345, "twelve thousand three hundred forty five"),
            (2_000_000_000_000, "two trillion"),
            (-7, "minus seven"),
        ] {
            assert_eq!(to_words(number).unwrap().join(" "), expected);
            let words: Vec<&str> = expected.split(' ').collect();
            assert_eq!(from_words(&words), (number >= 0).then_some(number));
        }
        let largest = to_words(MAX_WORDS).unwrap();
        assert_eq!(largest[..2], ["nine", "hundred"]);
        assert_eq!(to_words(-MAX_WORDS).unwrap().len(), largest.len() + 1);
        for outside in [MAX_WORDS + 1, -MAX_WORDS - 1, i64::MAX, i64::MIN] {
            assert_eq!(to_words(outside), None);
        }
    }

    #[test]
    fn numbers_become_roman_numerals() {
        for (number, expected) in [
            (1, "I"),
            (4, "IV"),
            (9, "IX"),
            (14, "XIV"),
            (23, "XXIII"),
            (40, "XL"),
            (90, "XC"),
            (400, "CD"),
            (1994, "MCMXCIV"),
            (3999, "MMMCMXCIX"),
        ] {
            assert_eq!(to_roman(number).unwrap(), expected);
        }
        for outside in [0, -1, 4000, i64::MIN] {
            assert_eq!(to_roman(outside), None);
        }
    }
}
