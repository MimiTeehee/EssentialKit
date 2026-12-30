//! Gives many samples one name and a number each, such as "Open-Hat (1).wav".

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

use super::{
    counting::{Counted, file_by_value},
    library::{Library, NameSource, Naming},
    naming_engine::split_extension,
    numbers,
    query::natural_order,
    rename_plan::{self, Choice, DiskNames, Plan, Request, Scope, Status},
    renamer::key,
};
use crate::database::models::{AudioFormat, Location, Sample};

/// How the number is written after the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Numbering {
    #[default]
    Brackets,
    Plain,
    /// With zeros in front, so all numbers are equally long.
    Padded,
    Words,
}

impl Numbering {
    pub const ALL: [Self; 4] = [Self::Brackets, Self::Plain, Self::Padded, Self::Words];

    /// The name with this number, out of `count`. Has no extension.
    pub fn apply(self, name: &str, number: usize, count: usize) -> String {
        match self {
            Self::Brackets => format!("{name} ({number})"),
            Self::Plain => format!("{name} {number}"),
            Self::Padded => {
                let width = count.to_string().len().max(2);
                format!("{name} {number:0width$}")
            }
            Self::Words => {
                let capitals = !name.chars().any(char::is_lowercase);
                format!("{name} {}", words(number, capitals))
            }
        }
    }
}

fn words(number: usize, capitals: bool) -> String {
    let words = i64::try_from(number).ok().and_then(numbers::to_words);
    let Some(words) = words else { return number.to_string() };
    let words = words.into_iter().map(|word| {
        let (first, rest) = word.split_at(1);
        if capitals { word.to_uppercase() } else { first.to_uppercase() + rest }
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The name as typed, without spaces around it or the extension of an audio file.
fn clean(name: &str) -> &str {
    let name = name.trim();
    let (stem, extension) = split_extension(name);
    match AudioFormat::from_extension(extension.trim_start_matches('.')) {
        Some(_) => stem.trim_end(),
        None => name,
    }
}

/// Works out the new names, or says why there are none. Only names in the project
/// and its own copies change, never the user's original files.
///
/// Samples that have the name already come first and stay in order, so doing this
/// again after adding some gives the new ones the numbers at the end.
pub fn plan(
    library: &Library,
    scope: &Scope,
    name: &str,
    numbering: Numbering,
    disk: &DiskNames,
) -> Result<Plan, String> {
    let name = clean(name);
    if name.is_empty() {
        return Err("Type a name.".to_owned());
    }
    let mut samples: Vec<&Sample> =
        library.samples().iter().filter(|s| scope.includes(s) && !is_gone(library, s)).collect();
    sort(&mut samples, name);
    settle(library, &samples, disk, |is_taken| number(&samples, name, numbering, is_taken))
}

/// A copy that is gone can't be renamed, so it gets no number either.
fn is_gone(library: &Library, sample: &Sample) -> bool {
    library.is_missing(sample.id) && matches!(sample.info.location, Location::Managed(_))
}

/// Samples whose name repeats a numbered one in the same category: the second
/// "KICK - ONE", and "KICK - ONE (TWO)". In the order they should be numbered.
pub fn repeats(library: &Library) -> Vec<i64> {
    let mut samples: Vec<&Sample> = library.samples().iter().collect();
    samples.sort_by_key(|sample| sample.id);
    let mut names = HashSet::new();
    let mut found = Vec::new();
    for sample in samples {
        let name = sample.info.name.to_lowercase();
        let stem = split_extension(&sample.info.name).0;
        let is_new = names.insert((sample.category, name));
        let copy = Counted::read_copy(stem);
        let place = match &copy {
            Some((name, copy)) => (name.number, *copy),
            None if is_new => continue,
            None => match Counted::read(stem) {
                Some(name) => (name.number, 1),
                None => continue,
            },
        };
        found.push((sample.category, place, sample.id));
    }
    found.sort_unstable();
    found.into_iter().map(|(_, _, id)| id).collect()
}

/// Gives [`repeats`] the numbers after the highest one in their category, so that
/// "KICK - ONE (TWO)" becomes "KICK - FORTY SIX". Nothing else changes.
pub fn plan_repeats(library: &Library, scope: &Scope, disk: &DiskNames) -> Result<Plan, String> {
    let samples: Vec<&Sample> = repeats(library)
        .into_iter()
        .filter_map(|id| library.sample(id))
        .filter(|sample| scope.includes(sample) && !is_gone(library, sample))
        .collect();
    let read = |sample: &Sample| {
        let stem = split_extension(&sample.info.name).0;
        Counted::read_copy(stem).map(|(name, _)| name).or_else(|| Counted::read(stem))
    };
    let mut highest: HashMap<(i64, String), i64> = HashMap::new();
    for sample in library.samples() {
        if let Some(name) = read(sample) {
            let number = highest.entry((sample.category, name.family())).or_insert(1);
            *number = name.number.max(*number);
        }
    }
    settle(library, &samples, disk, |is_taken| {
        let mut highest = highest.clone();
        let mut choices = HashMap::new();
        for sample in &samples {
            let Some(name) = read(sample) else { continue };
            let extension = split_extension(&sample.info.name).1;
            let number = highest.entry((sample.category, name.family())).or_insert(1);
            let new_name = loop {
                *number += 1;
                let new_name = name.with(*number) + extension;
                if !is_taken(sample, &new_name) {
                    break new_name;
                }
            };
            choices.insert(sample.id, Choice { name: Some(new_name), included: Some(true) });
        }
        choices
    })
}

/// Has names chosen for the samples until none is taken by something else.
fn settle(
    library: &Library,
    samples: &[&Sample],
    disk: &DiskNames,
    choose: impl Fn(&dyn Fn(&Sample, &str) -> bool) -> HashMap<i64, Choice>,
) -> Result<Plan, String> {
    let ids: HashSet<i64> = samples.iter().map(|sample| sample.id).collect();
    let others = library.samples().iter().filter(|sample| !ids.contains(&sample.id));
    let mut taken_names: HashSet<(i64, String)> =
        others.map(|other| (other.category, other.info.name.to_lowercase())).collect();
    let leaving: HashSet<String> = samples
        .iter()
        .filter(|sample| matches!(sample.info.location, Location::Managed(_)))
        .map(|sample| key(&library.path_of(sample)))
        .collect();
    let naming = Naming { source: NameSource::Current, ..Naming::default() };
    let scope = Scope::Samples(ids);
    loop {
        let choices = choose(&|sample, new_name| {
            let own_file = matches!(sample.info.location, Location::Managed(_));
            let file = key(&library.path_of(sample).with_file_name(new_name));
            taken_names.contains(&(sample.category, new_name.to_lowercase()))
                || own_file && disk.has(&file) && !leaving.contains(&file)
        });
        let plan = rename_plan::build(&Request {
            library,
            naming: &naming,
            scope: &scope,
            choices: &choices,
            rename_originals: false,
            disk,
        });
        // A sample that keeps its name also keeps its file, and that one can be
        // called differently. Its number is skipped then.
        let before = taken_names.len();
        for row in plan.rows.iter().filter(|row| row.status == Status::Conflict) {
            if let Some(sample) = library.sample(row.sample) {
                taken_names.insert((sample.category, row.new_name.to_lowercase()));
            }
        }
        if taken_names.len() > before {
            continue;
        }
        let invalid = plan.rows.iter().find(|row| row.status == Status::Invalid);
        return match invalid {
            Some(row) if plan.rows.iter().all(|row| row.change.is_none()) => Err(row.note.clone()),
            _ => Ok(plan),
        };
    }
}

/// The next free number for each sample. One sample alone needs none.
fn number(
    samples: &[&Sample],
    name: &str,
    numbering: Numbering,
    is_taken: &dyn Fn(&Sample, &str) -> bool,
) -> HashMap<i64, Choice> {
    let count = samples.len();
    let mut next = 1;
    let mut choices = HashMap::new();
    for sample in samples {
        let extension = split_extension(&sample.info.name).1;
        let mut new_name = format!("{name}{extension}");
        if count > 1 || is_taken(sample, &new_name) {
            loop {
                new_name = numbering.apply(name, next, count) + extension;
                next += 1;
                if !is_taken(sample, &new_name) {
                    break;
                }
            }
        }
        choices.insert(sample.id, Choice { name: Some(new_name), included: Some(true) });
    }
    choices
}

fn sort(samples: &mut [&Sample], name: &str) {
    let name = name.to_lowercase();
    let spelled: HashMap<String, usize> =
        (1..=samples.len().max(100)).map(|n| (words(n, false).to_lowercase(), n)).collect();
    // The number a sample has after this name already, however it is written.
    let current = |sample: &Sample| -> Option<usize> {
        let stem = split_extension(&sample.info.name).0.to_lowercase();
        let rest = stem.strip_prefix(&name)?.trim();
        let digits = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')')).unwrap_or(rest);
        digits.parse().ok().or_else(|| spelled.get(rest).copied())
    };
    let mut keyed: Vec<_> = samples
        .iter()
        .map(|&sample| {
            (current(sample).unwrap_or(usize::MAX), file_by_value(&sample.info.name), sample)
        })
        .collect();
    keyed.sort_by(|a, b| -> Ordering {
        a.0.cmp(&b.0).then_with(|| natural_order(&a.1, &b.1)).then_with(|| a.2.id.cmp(&b.2.id))
    });
    for (place, (_, _, sample)) in samples.iter_mut().zip(keyed) {
        *place = sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_written_in_every_style() {
        let names = |name: &str| Numbering::ALL.map(|style| style.apply(name, 23, 97));
        assert_eq!(names("Clap"), ["Clap (23)", "Clap 23", "Clap 23", "Clap Twenty Three"]);
        assert_eq!(names("CLAP -")[3], "CLAP - TWENTY THREE");
        assert_eq!(Numbering::Padded.apply("Clap", 7, 20), "Clap 07");
        assert_eq!(Numbering::Padded.apply("Clap", 7, 120), "Clap 007");
    }

    #[test]
    fn typed_names_are_tidied() {
        assert_eq!(clean("  Open-Hat.WAV "), "Open-Hat");
        assert_eq!(clean("Kit v1.5"), "Kit v1.5");
        assert_eq!(clean(" "), "");
    }
}
