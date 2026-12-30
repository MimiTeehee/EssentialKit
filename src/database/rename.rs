//! Rename history. A batch is stored before any file is touched and completed
//! afterwards, so an interrupted one can be found and finished.

use rusqlite::{OptionalExtension, params};

use super::{RenameBatch, RenameItem, Result, Store, path_text};

/// The new state of a sample after a rename.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleRename {
    pub sample: i64,
    pub name: String,
    /// Path, as in the sample's location, and the key and origin that go with
    /// it. `None` when the file did not move.
    pub moved: Option<Moved>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub path: std::path::PathBuf,
    /// `None` for copies in the project, which stay tied to their original.
    pub source: Option<(String, String)>,
}

impl Store {
    /// Records what is about to happen. Returns the batch's id.
    pub fn begin_rename(
        &mut self,
        made_at: i64,
        undoes: Option<i64>,
        items: &[RenameItem],
    ) -> Result<i64> {
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO rename_batch (made_at, undoes, pending) VALUES (?1, ?2, 1)",
            params![made_at, undoes],
        )?;
        let batch = tx.last_insert_rowid();
        {
            let mut insert = tx.prepare(
                "INSERT INTO rename_item (batch_id, sample_id, old_name, new_name, old_path, new_path)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for item in items {
                let (old, new) = match &item.paths {
                    Some((old, new)) => (Some(path_text(old)?), Some(path_text(new)?)),
                    None => (None, None),
                };
                insert.execute(params![
                    batch,
                    item.sample,
                    item.old_name,
                    item.new_name,
                    old,
                    new
                ])?;
            }
        }
        tx.commit()?;
        Ok(batch)
    }

    /// Stores the outcome of a batch. A batch that renamed nothing is forgotten.
    pub fn finish_rename(
        &mut self,
        batch: i64,
        renamed: &[SampleRename],
        failed: &[(i64, String)],
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            // Samples can swap paths, so every key is freed before any is set.
            let mut free = tx.prepare("UPDATE sample SET source_key = ?2 WHERE id = ?1")?;
            for SampleRename { sample, moved, .. } in renamed {
                if moved.as_ref().is_some_and(|moved| moved.source.is_some()) {
                    free.execute(params![sample, format!("|{sample}")])?;
                }
            }
            let mut name = tx.prepare("UPDATE sample SET name = ?2 WHERE id = ?1")?;
            let mut path = tx.prepare("UPDATE sample SET path = ?2 WHERE id = ?1")?;
            let mut origin = tx.prepare("UPDATE sample SET origin = ?2 WHERE id = ?1")?;
            // A sample whose own file is gone can still hold the key. The files
            // are renamed by now, so that must not make this fail.
            let mut key =
                tx.prepare("UPDATE OR IGNORE sample SET source_key = ?2 WHERE id = ?1")?;
            for change in renamed {
                name.execute(params![change.sample, change.name])?;
                let Some(moved) = &change.moved else { continue };
                path.execute(params![change.sample, path_text(&moved.path)?])?;
                if let Some((source_key, shown)) = &moved.source {
                    key.execute(params![change.sample, source_key])?;
                    origin.execute(params![change.sample, shown])?;
                }
            }
            let mut fail = tx.prepare(
                "UPDATE rename_item SET error = ?3 WHERE batch_id = ?1 AND sample_id = ?2",
            )?;
            for (sample, error) in failed {
                fail.execute(params![batch, sample, error])?;
            }
        }
        tx.execute("UPDATE rename_batch SET pending = 0 WHERE id = ?1", [batch])?;
        tx.execute(
            "DELETE FROM rename_batch WHERE id = ?1
             AND NOT EXISTS (SELECT 1 FROM rename_item WHERE batch_id = ?1 AND error IS NULL)",
            [batch],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// The batch that was running when the app stopped, if it did not finish.
    pub fn interrupted_rename(&self) -> Result<Option<i64>> {
        let query = "SELECT id FROM rename_batch WHERE pending = 1 ORDER BY id DESC";
        Ok(self.db.query_row(query, [], |row| row.get(0)).optional()?)
    }

    /// Finished batches, newest first.
    pub fn renames(&self) -> Result<Vec<RenameBatch>> {
        let mut query = self.db.prepare(
            "SELECT id, made_at, undoes,
                    (SELECT COUNT(*) FROM rename_item WHERE batch_id = id AND error IS NULL)
             FROM rename_batch WHERE pending = 0 ORDER BY id DESC",
        )?;
        let rows = query.query_map([], |row| {
            Ok(RenameBatch {
                id: row.get(0)?,
                made_at: row.get(1)?,
                undoes: row.get(2)?,
                renamed: row.get::<_, i64>(3)? as usize,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rename_items(&self, batch: i64) -> Result<Vec<RenameItem>> {
        let mut query = self.db.prepare(
            "SELECT sample_id, old_name, new_name, old_path, new_path, error
             FROM rename_item WHERE batch_id = ?1 ORDER BY sample_id",
        )?;
        let rows = query.query_map([batch], |row| {
            let old: Option<String> = row.get(3)?;
            let new: Option<String> = row.get(4)?;
            Ok(RenameItem {
                sample: row.get(0)?,
                old_name: row.get(1)?,
                new_name: row.get(2)?,
                paths: old.zip(new).map(|(old, new)| (old.into(), new.into())),
                error: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
