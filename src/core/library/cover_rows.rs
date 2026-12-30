//! How FL Studio shows the small folder that has the image of a folder.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{Library, Result};
use crate::{core::nfo_engine::Color, database::Store};

pub(super) const KEY: &str = "cover_rows";

/// The row above an image, which FL Studio always draws with its folder icon.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoverRow {
    /// `None` is the color of the folder that the image is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
    /// Shows a name. Without it, only the icon is there.
    pub named: bool,
    /// `SortGroup` of the row, when it isn't above everything in its folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group: Option<i32>,
}

impl CoverRow {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    rows: Vec<StoredRow>,
}

#[derive(Serialize, Deserialize)]
struct StoredRow {
    /// 0 is the kit itself.
    folder: i64,
    row: CoverRow,
}

pub(super) fn stored(store: &Store) -> Result<HashMap<i64, CoverRow>> {
    let stored = store.setting(KEY)?.and_then(|text| {
        toml::from_str::<Stored>(&text)
            .map_err(|error| tracing::error!(%error, "rows of images are not valid"))
            .ok()
    });
    let rows = stored.map(|stored| stored.rows).unwrap_or_default();
    Ok(rows.into_iter().map(|StoredRow { folder, row }| (folder, row)).collect())
}

pub(super) fn text_of(rows: &HashMap<i64, CoverRow>) -> String {
    let mut stored: Vec<_> = rows.iter().map(|(&folder, &row)| StoredRow { folder, row }).collect();
    stored.sort_by_key(|row| row.folder);
    toml::to_string(&Stored { rows: stored }).expect("rows are plain values")
}

impl Library {
    pub fn cover_row(&self, folder: Option<i64>) -> CoverRow {
        self.cover_rows.get(&folder.unwrap_or(0)).copied().unwrap_or_default()
    }

    /// Changes the rows of several folders. Stores all of it or nothing.
    pub fn set_cover_rows(&mut self, rows: &[(Option<i64>, CoverRow)]) -> Result<()> {
        let mut after = self.cover_rows.clone();
        for (folder, row) in rows {
            if row.is_default() {
                after.remove(&folder.unwrap_or(0));
            } else {
                after.insert(folder.unwrap_or(0), *row);
            }
        }
        if after == self.cover_rows {
            return Ok(());
        }
        self.store.set_setting(KEY, &text_of(&after))?;
        self.cover_rows = after;
        self.revision += 1;
        Ok(())
    }
}
