//! The folder structure of the kit.

use rusqlite::{OptionalExtension, params};

use super::{Result, Store};
use crate::core::folder_engine::{Folder, Structure};

const KIT_NAME: &str = "kit_name";
const NEXT_ID: &str = "next_folder_id";

impl Store {
    /// The stored structure, or `None` when the user has not started one.
    pub fn structure(&self) -> Result<Option<Structure>> {
        let Some(kit_name) = self
            .db
            .query_row("SELECT value FROM setting WHERE key = ?1", [KIT_NAME], |row| row.get(0))
            .optional()?
        else {
            return Ok(None);
        };
        let mut query =
            self.db.prepare("SELECT id, parent_id, name FROM folder ORDER BY position")?;
        let folders = query
            .query_map([], |row| {
                Ok(Folder { id: row.get(0)?, parent: row.get(1)?, name: row.get(2)? })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut query = self.db.prepare("SELECT category_id, folder_id FROM folder_category")?;
        let categories = query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut query = self.db.prepare("SELECT sample_id, folder_id FROM folder_sample")?;
        let samples = query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let next_id = self.setting(NEXT_ID)?.and_then(|id| id.parse().ok()).unwrap_or(1);
        Ok(Some(Structure::from_parts(kit_name, folders, categories, samples, next_id)))
    }

    /// Replaces the stored structure. Every folder row is written anew, so other
    /// tables must not refer to `folder` with ON DELETE CASCADE.
    pub fn save_structure(&mut self, structure: &Structure) -> Result<()> {
        let tx = self.db.transaction()?;
        for (key, value) in
            [(KIT_NAME, &structure.kit_name), (NEXT_ID, &structure.next_id().to_string())]
        {
            tx.execute(
                "INSERT INTO setting (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                [key, value],
            )?;
        }
        tx.execute_batch(
            "DELETE FROM folder_sample; DELETE FROM folder_category; DELETE FROM folder;",
        )?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO folder (id, parent_id, name, position) VALUES (?1, ?2, ?3, ?4)",
            )?;
            // Positions follow the list, but parents have to be there first.
            let mut positions: Vec<(usize, i64)> =
                structure.folders().iter().enumerate().map(|(at, f)| (at, f.id)).collect();
            positions.sort_by_key(|(_, id)| *id);
            for (_, folder) in structure.walk() {
                let found = positions.binary_search_by_key(&folder.id, |(_, id)| *id);
                let position = found.map_or(0, |at| positions[at].0);
                insert.execute(params![folder.id, folder.parent, folder.name, position as i64])?;
            }
            let mut insert =
                tx.prepare("INSERT INTO folder_category (category_id, folder_id) VALUES (?1, ?2)")?;
            for (category, folder) in structure.categories() {
                insert.execute([category, folder])?;
            }
            let mut insert =
                tx.prepare("INSERT INTO folder_sample (sample_id, folder_id) VALUES (?1, ?2)")?;
            for (sample, folder) in structure.placed() {
                insert.execute(params![sample, folder])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}
