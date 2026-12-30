//! Searching, filtering and sorting the library.

use std::{cmp::Ordering, collections::HashMap};

use super::{counting::file_by_value, library::Library};
use crate::database::models::{AudioFormat, Sample};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Name,
    Category,
    Duration,
    Size,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Query {
    /// Words that must all appear in the name or original folder.
    pub text: String,
    pub category: Option<i64>,
    pub format: Option<AudioFormat>,
    pub sort: SortBy,
    pub descending: bool,
}

impl Query {
    /// Returns positions in `library.samples()`, in display order.
    pub fn run(&self, library: &Library) -> Vec<usize> {
        let words: Vec<String> = self.text.split_whitespace().map(str::to_lowercase).collect();
        let samples = library.samples();
        let mut found: Vec<(usize, String)> = samples
            .iter()
            .enumerate()
            .filter(|(_, sample)| {
                self.category.is_none_or(|category| sample.category == category)
                    && self.format.is_none_or(|format| sample.info.format == format)
            })
            .map(|(index, sample)| (index, sample.info.name.to_lowercase()))
            .filter(|(index, name)| {
                words.is_empty() || {
                    let folder = samples[*index].info.folder.to_lowercase();
                    words.iter().all(|word| name.contains(word) || folder.contains(word))
                }
            })
            .map(|(index, _)| (index, file_by_value(&samples[index].info.name)))
            .collect();

        let order: HashMap<i64, usize> = library
            .categories()
            .iter()
            .enumerate()
            .map(|(position, category)| (category.id, position))
            .collect();
        let compare = |a: &Sample, b: &Sample| match self.sort {
            SortBy::Name => Ordering::Equal,
            SortBy::Category => order.get(&a.category).cmp(&order.get(&b.category)),
            SortBy::Duration => a.info.duration_ms.cmp(&b.info.duration_ms),
            SortBy::Size => a.info.size.cmp(&b.info.size),
        };
        found.sort_by(|(a, a_name), (b, b_name)| {
            let main = compare(&samples[*a], &samples[*b]);
            let by_name = natural_order(a_name, b_name).then(a.cmp(b));
            // Names stay A to Z inside equal categories, durations and sizes.
            match (self.sort, self.descending) {
                (SortBy::Name, true) => by_name.reverse(),
                (_, true) => main.reverse().then(by_name),
                (_, false) => main.then(by_name),
            }
        });
        found.into_iter().map(|(index, _)| index).collect()
    }
}

/// Compares text so that "clap 2" comes before "clap 10".
pub fn natural_order(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
        let (a_digits, b_digits) = (digits(a), digits(b));
        if a_digits > 0 && b_digits > 0 {
            let (a_number, a_rest) = a.split_at(a_digits);
            let (b_number, b_rest) = b.split_at(b_digits);
            let (a_value, b_value) =
                (a_number.trim_start_matches('0'), b_number.trim_start_matches('0'));
            let order = a_value.len().cmp(&b_value.len()).then_with(|| a_value.cmp(b_value));
            if order.is_ne() {
                return order;
            }
            (a, b) = (a_rest, b_rest);
            continue;
        }
        let (mut a_chars, mut b_chars) = (a.chars(), b.chars());
        match (a_chars.next(), b_chars.next()) {
            (Some(x), Some(y)) if x == y => (a, b) = (a_chars.as_str(), b_chars.as_str()),
            (x, y) => return x.cmp(&y),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_sort_by_value() {
        let mut names = ["clap 10", "clap 2", "clap", "clap 010b", "808", "clap 1"];
        names.sort_by(|a, b| natural_order(a, b));
        assert_eq!(names, ["808", "clap", "clap 1", "clap 2", "clap 10", "clap 010b"]);
    }
}
