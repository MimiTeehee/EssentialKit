//! How the folders looked when the kit was last written for FL Studio. What
//! differs from that is waiting to be applied.

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

use super::{CoverRow, Library, Result};
use crate::{
    core::{bulk_edit::Looks, image_fit::Fit, nfo_engine::Nfo},
    database::Store,
};

const KEY: &str = "applied_looks";

/// The look of one folder: its settings, and its image.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FolderLook {
    /// 0 is the kit itself.
    folder: i64,
    pub nfo: Nfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<i64>,
    #[serde(skip_serializing_if = "Fit::is_default")]
    pub fit: Fit,
    #[serde(skip_serializing_if = "CoverRow::is_default")]
    pub cover: CoverRow,
}

impl FolderLook {
    fn is_plain(&self) -> bool {
        self.nfo.is_blank() && self.image.is_none()
    }
}

/// `None` until the kit is written for the first time.
pub(super) type Applied = Option<HashMap<i64, FolderLook>>;

#[derive(Serialize, Deserialize)]
struct Stored {
    #[serde(default)]
    looks: Vec<FolderLook>,
}

pub(super) fn stored(store: &Store) -> Result<Applied> {
    let stored = store.setting(KEY)?.and_then(|text| {
        toml::from_str::<Stored>(&text)
            .map_err(|error| tracing::error!(%error, "applied looks are not valid"))
            .ok()
    });
    Ok(stored.map(|stored| stored.looks.into_iter().map(|look| (look.folder, look)).collect()))
}

impl Library {
    fn look(&self, folder: Option<i64>) -> FolderLook {
        let image = self.image_of(folder).map(|image| image.id);
        FolderLook {
            folder: folder.unwrap_or(0),
            nfo: self.nfo(folder).cloned().unwrap_or_default(),
            image,
            // It is not there without an image.
            cover: image.map(|_| self.cover_row(folder)).unwrap_or_default(),
            fit: self.image_fit(folder),
        }
    }

    fn all_folders(&self) -> Vec<Option<i64>> {
        let Some(structure) = &self.structure else { return Vec::new() };
        std::iter::once(None).chain(structure.folders().iter().map(|f| Some(f.id))).collect()
    }

    /// Whether the kit was written for FL Studio before.
    pub fn was_applied(&self) -> bool {
        self.applied.is_some()
    }

    /// The folders that look different from when the kit was last written, or
    /// that have a look at all if it never was. `None` is the kit itself.
    pub fn changed_looks(&self) -> BTreeSet<Option<i64>> {
        let changed = |folder: &Option<i64>| {
            let now = self.look(*folder);
            match self.applied.as_ref().and_then(|looks| looks.get(&folder.unwrap_or(0))) {
                Some(then) => *then != now,
                None => !now.is_plain(),
            }
        };
        self.all_folders().into_iter().filter(changed).collect()
    }

    /// Remembers the looks of now. Call it once the kit has been written.
    pub fn mark_applied(&mut self) -> Result<()> {
        let looks: Vec<FolderLook> = self
            .all_folders()
            .into_iter()
            .map(|folder| self.look(folder))
            .filter(|look| !look.is_plain())
            .collect();
        let text = toml::to_string(&Stored { looks: looks.clone() })
            .expect("looks are plain numbers and text");
        self.store.set_setting(KEY, &text)?;
        self.applied = Some(looks.into_iter().map(|look| (look.folder, look)).collect());
        Ok(())
    }

    /// What takes every folder back to how it was last written. `None` if the
    /// kit never was, or nothing changed since.
    pub fn discarded_looks(&self) -> Option<Looks> {
        let applied = self.applied.as_ref()?;
        let changed = self.changed_looks();
        let looks = changed.into_iter().map(|folder| {
            let then = applied.get(&folder.unwrap_or(0)).cloned().unwrap_or_default();
            (folder, then.nfo, then.image.map(|image| (image, then.fit)), then.cover)
        });
        let looks = Looks::whole(looks);
        (!looks.is_empty()).then_some(looks)
    }
}
