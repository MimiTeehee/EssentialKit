//! How much of each sample the kit gets. The audio files never change: playback
//! and the files that an export or a save makes follow these settings.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{Library, Result};
use crate::{
    core::audio_trim::Trim,
    database::{Store, models::Sample},
};

const KEY: &str = "trims";

/// What decides how much of a sample is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimSource {
    Sample,
    Folder(i64),
    Category(i64),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Trims {
    samples: HashMap<i64, Trim>,
    /// The longest that samples in a folder of the kit can be, in microseconds.
    folders: BTreeMap<i64, u64>,
    /// The same for a category.
    categories: BTreeMap<i64, u64>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    samples: Vec<StoredTrim>,
    folders: Vec<StoredLength>,
    categories: Vec<StoredLength>,
}

#[derive(Serialize, Deserialize)]
struct StoredTrim {
    id: i64,
    trim: Trim,
}

#[derive(Serialize, Deserialize)]
struct StoredLength {
    id: i64,
    length: u64,
}

pub(super) fn stored(store: &Store) -> Result<Trims> {
    let stored = store.setting(KEY)?.and_then(|text| {
        toml::from_str::<Stored>(&text)
            .map_err(|error| tracing::error!(%error, "stored trims are not valid"))
            .ok()
    });
    let Stored { samples, folders, categories } = stored.unwrap_or_default();
    let lengths = |stored: Vec<StoredLength>| stored.into_iter().map(|l| (l.id, l.length));
    Ok(Trims {
        samples: samples.into_iter().map(|stored| (stored.id, stored.trim)).collect(),
        folders: lengths(folders).collect(),
        categories: lengths(categories).collect(),
    })
}

fn text_of(trims: &Trims) -> String {
    let mut samples: Vec<_> =
        trims.samples.iter().map(|(&id, &trim)| StoredTrim { id, trim }).collect();
    samples.sort_by_key(|stored| stored.id);
    let lengths = |lengths: &BTreeMap<i64, u64>| {
        lengths.iter().map(|(&id, &length)| StoredLength { id, length }).collect()
    };
    let (folders, categories) = (lengths(&trims.folders), lengths(&trims.categories));
    toml::to_string(&Stored { samples, folders, categories }).expect("trims are plain numbers")
}

impl Library {
    /// The part of a sample that is played and written. `None` is all of it. Its
    /// own trim goes before that of its folder, and that before its category's.
    pub fn trim_of(&self, sample: &Sample) -> Option<Trim> {
        let (trim, _) = self.trim_and_source(sample)?;
        // Longer than the file is no trim.
        let whole = sample.info.duration_ms.is_some_and(|ms| trim.end >= (ms + 1) * 1000);
        (trim.start > 0 || !whole).then_some(trim)
    }

    /// The trim that is set for a sample, also if the file is shorter, and where.
    pub fn trim_and_source(&self, sample: &Sample) -> Option<(Trim, TrimSource)> {
        if let Some(trim) = self.trims.samples.get(&sample.id) {
            return Some((*trim, TrimSource::Sample));
        }
        let folder = self.structure.as_ref().and_then(|structure| structure.folder_of(sample));
        let by_folder = folder.and_then(|folder| {
            let length = self.trims.folders.get(&folder)?;
            Some((Trim::up_to(*length), TrimSource::Folder(folder)))
        });
        by_folder.or_else(|| {
            let length = self.trims.categories.get(&sample.category)?;
            Some((Trim::up_to(*length), TrimSource::Category(sample.category)))
        })
    }

    pub fn folder_length(&self, folder: i64) -> Option<u64> {
        self.trims.folders.get(&folder).copied()
    }

    pub fn category_length(&self, category: i64) -> Option<u64> {
        self.trims.categories.get(&category).copied()
    }

    /// Gives a sample a trim of its own, or takes it away.
    pub fn set_trim(&mut self, sample: i64, trim: Option<Trim>) -> Result<()> {
        let mut after = self.trims.clone();
        match trim {
            Some(trim) => after.samples.insert(sample, trim),
            None => after.samples.remove(&sample),
        };
        self.store_trims(after)
    }

    /// Sets the longest that the samples right inside a folder of the kit can be.
    pub fn set_folder_length(&mut self, folder: i64, length: Option<u64>) -> Result<()> {
        let mut after = self.trims.clone();
        match length {
            Some(length) => after.folders.insert(folder, length),
            None => after.folders.remove(&folder),
        };
        self.store_trims(after)
    }

    /// The same for all samples of a category.
    pub fn set_category_length(&mut self, category: i64, length: Option<u64>) -> Result<()> {
        let mut after = self.trims.clone();
        match length {
            Some(length) => after.categories.insert(category, length),
            None => after.categories.remove(&category),
        };
        self.store_trims(after)
    }

    /// Ids of samples and categories can be given out again.
    pub(super) fn forget_trims(
        &mut self,
        samples: &HashSet<i64>,
        category: Option<i64>,
    ) -> Result<()> {
        let mut after = self.trims.clone();
        after.samples.retain(|id, _| !samples.contains(id));
        after.categories.retain(|id, _| Some(*id) != category);
        self.store_trims(after)
    }

    fn store_trims(&mut self, after: Trims) -> Result<()> {
        if after == self.trims {
            return Ok(());
        }
        self.store.set_setting(KEY, &text_of(&after))?;
        self.trims = after;
        self.revision += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_survive_being_stored() {
        let trims = Trims {
            samples: HashMap::from([(7, Trim { start: 1500, end: 90_000 })]),
            folders: BTreeMap::from([(2, 500_000)]),
            categories: BTreeMap::from([(1, 250_000)]),
        };
        let stored: Stored = toml::from_str(&text_of(&trims)).unwrap();
        assert_eq!(stored.samples[0].trim, trims.samples[&7]);
        assert_eq!((stored.folders[0].id, stored.folders[0].length), (2, 500_000));
        assert_eq!((stored.categories[0].id, stored.categories[0].length), (1, 250_000));
    }
}
