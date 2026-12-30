//! Folder settings for FL Studio, as the text of each file.

use std::collections::HashMap;

use rusqlite::params;

use super::{Result, Store};
use crate::core::nfo_engine::Nfo;

impl Store {
    /// The settings of every folder that has any. Folder 0 is the kit.
    pub fn nfos(&self) -> Result<HashMap<i64, Nfo>> {
        let mut query = self.db.prepare("SELECT folder_id, text FROM nfo")?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?.into())))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores changed settings, all or none. `None` removes them. `more` are settings of
    /// the project that belong to the same change.
    pub fn save_nfos<'a>(
        &mut self,
        changes: impl IntoIterator<Item = (i64, Option<&'a Nfo>)>,
        more: &[(&str, &str)],
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        for (folder, nfo) in changes {
            match nfo {
                Some(nfo) => tx.execute(
                    "INSERT INTO nfo (folder_id, text) VALUES (?1, ?2)
                     ON CONFLICT(folder_id) DO UPDATE SET text = excluded.text",
                    params![folder, nfo.text()],
                )?,
                None => tx.execute("DELETE FROM nfo WHERE folder_id = ?1", [folder])?,
            };
        }
        for setting in more {
            tx.execute(
                "INSERT INTO setting (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![setting.0, setting.1],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
