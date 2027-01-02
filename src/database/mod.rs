//! SQLite storage for one project. Holds metadata only, never audio.
//!
//! The connection keeps an exclusive lock, so a project can be open in only one
//! window at a time and memory never disagrees with the file.

pub mod models;

use std::path::Path;

use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, params};
use thiserror::Error;

use models::{Category, CategoryKind, Location, NewSample, RenameBatch, RenameItem, Sample};

mod folders;
mod images;
mod nfo;
mod rename;

pub use rename::{Moved, SampleRename};

/// Identifies the file as a RUMBLE project ("RMBL").
const APPLICATION_ID: i32 = 0x524D_424C;
const SCHEMA_VERSION: i32 = 6;

/// Version 1. New projects start here and are migrated like old ones, so both
/// always end up with the same tables.
const SCHEMA: &str = "
CREATE TABLE category (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL,
    kind     TEXT,
    position INTEGER NOT NULL
);
CREATE TABLE sample (
    id          INTEGER PRIMARY KEY,
    source_key  TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL,
    managed     INTEGER NOT NULL,
    path        TEXT NOT NULL,
    origin      TEXT NOT NULL,
    folder      TEXT NOT NULL,
    format      TEXT NOT NULL,
    size        INTEGER NOT NULL,
    duration_ms INTEGER,
    category_id INTEGER NOT NULL REFERENCES category(id),
    suggested   INTEGER NOT NULL,
    added_at    INTEGER NOT NULL
);
CREATE INDEX sample_category ON sample(category_id);
";

/// Version 2: renaming. `rename_batch.pending` is set while files are being
/// renamed, and is only still set on opening after a crash.
const ADD_RENAMING: &str = "
ALTER TABLE sample ADD COLUMN original_name TEXT NOT NULL DEFAULT '';
UPDATE sample SET original_name = name;
CREATE TABLE rename_batch (
    id      INTEGER PRIMARY KEY AUTOINCREMENT,
    made_at INTEGER NOT NULL,
    undoes  INTEGER,
    pending INTEGER NOT NULL
);
CREATE TABLE rename_item (
    batch_id  INTEGER NOT NULL REFERENCES rename_batch(id) ON DELETE CASCADE,
    sample_id INTEGER NOT NULL,
    old_name  TEXT NOT NULL,
    new_name  TEXT NOT NULL,
    old_path  TEXT,
    new_path  TEXT,
    error     TEXT,
    PRIMARY KEY (batch_id, sample_id)
) WITHOUT ROWID;
CREATE TABLE setting (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
) WITHOUT ROWID;
";

/// Version 3: the folder structure of the kit. Folder ids are never used twice.
const ADD_FOLDERS: &str = "
CREATE TABLE folder (
    id        INTEGER PRIMARY KEY,
    parent_id INTEGER REFERENCES folder(id) ON DELETE CASCADE,
    name      TEXT NOT NULL,
    position  INTEGER NOT NULL
);
CREATE INDEX folder_parent ON folder(parent_id);
CREATE TABLE folder_category (
    category_id INTEGER PRIMARY KEY REFERENCES category(id) ON DELETE CASCADE,
    folder_id   INTEGER NOT NULL REFERENCES folder(id) ON DELETE CASCADE
);
CREATE INDEX folder_category_folder ON folder_category(folder_id);
-- Samples placed by hand. NULL means left out of the kit.
CREATE TABLE folder_sample (
    sample_id INTEGER PRIMARY KEY REFERENCES sample(id) ON DELETE CASCADE,
    folder_id INTEGER REFERENCES folder(id) ON DELETE CASCADE
);
CREATE INDEX folder_sample_folder ON folder_sample(folder_id);
";

/// Version 4: folder settings for FL Studio. Folder 0 is the kit itself. Rows of
/// deleted folders stay, because undo can bring the folder back.
const ADD_NFO: &str = "
CREATE TABLE nfo (
    folder_id INTEGER PRIMARY KEY,
    text      TEXT NOT NULL
);
";

/// Version 5: images. Folder 0 is the kit itself. Folders are not referenced,
/// because their rows are rewritten and undo can bring them back.
const ADD_IMAGES: &str = "
CREATE TABLE image (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    name     TEXT NOT NULL,
    file     TEXT NOT NULL,
    width    INTEGER NOT NULL,
    height   INTEGER NOT NULL,
    size     INTEGER NOT NULL,
    added_at INTEGER NOT NULL
);
CREATE TABLE folder_image (
    folder_id INTEGER PRIMARY KEY,
    image_id  INTEGER NOT NULL REFERENCES image(id) ON DELETE CASCADE
);
CREATE INDEX folder_image_image ON folder_image(image_id);
";

/// Version 6: the part of the image that a folder shows, in pixels of the image,
/// and its size in FL Studio. NULL is the whole image, and the project's size.
const ADD_IMAGE_SIZE: &str = "
ALTER TABLE folder_image ADD COLUMN crop_x INTEGER;
ALTER TABLE folder_image ADD COLUMN crop_y INTEGER;
ALTER TABLE folder_image ADD COLUMN crop_width INTEGER;
ALTER TABLE folder_image ADD COLUMN crop_height INTEGER;
ALTER TABLE folder_image ADD COLUMN width INTEGER;
ALTER TABLE folder_image ADD COLUMN height INTEGER;
";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("this file is not a RUMBLE project")]
    NotAProject,
    #[error("this project was made with a newer version of RUMBLE")]
    TooNew,
    #[error("this project is already open in another window")]
    InUse,
    #[error("the project file has a value RUMBLE does not understand: {0}")]
    BadValue(String),
    #[error("the project file could not be used: {0}")]
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::InUse,
            Some(ErrorCode::NotADatabase) => Self::NotAProject,
            _ => Self::Sqlite(error),
        }
    }
}

type Result<T> = std::result::Result<T, StoreError>;

#[derive(Debug)]
pub struct Store {
    db: Connection,
}

impl Store {
    /// Creates a project file. The caller makes sure nothing exists at `path`.
    pub fn create(path: &Path, categories: &[(String, Option<CategoryKind>)]) -> Result<Self> {
        let mut store = Self { db: Connection::open(path)? };
        store.lock()?;
        let tx = store.db.transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.execute_batch(ADD_RENAMING)?;
        tx.execute_batch(ADD_FOLDERS)?;
        tx.execute_batch(ADD_NFO)?;
        tx.execute_batch(ADD_IMAGES)?;
        tx.execute_batch(ADD_IMAGE_SIZE)?;
        tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        for (position, (name, kind)) in categories.iter().enumerate() {
            insert_category(&tx, name, *kind, position as i64)?;
        }
        tx.commit()?;
        Ok(store)
    }

    pub fn open(path: &Path) -> Result<Self> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let mut store = Self { db: Connection::open_with_flags(path, flags)? };
        // Checked before locking, which would write to a file that is not ours.
        if store.pragma("application_id")? != APPLICATION_ID {
            return Err(StoreError::NotAProject);
        }
        if store.pragma("user_version")? > SCHEMA_VERSION {
            return Err(StoreError::TooNew);
        }
        store.lock()?;
        store.migrate()?;
        Ok(store)
    }

    fn pragma(&self, name: &str) -> Result<i32> {
        Ok(self.db.pragma_query_value(None, name, |row| row.get(0))?)
    }

    /// Brings a project from an older version up to date, all or nothing.
    fn migrate(&mut self) -> Result<()> {
        let version = self.pragma("user_version")?;
        if version == SCHEMA_VERSION {
            return Ok(());
        }
        let tx = self.db.transaction()?;
        if version < 2 {
            tx.execute_batch(ADD_RENAMING)?;
        }
        if version < 3 {
            tx.execute_batch(ADD_FOLDERS)?;
        }
        if version < 4 {
            tx.execute_batch(ADD_NFO)?;
        }
        if version < 5 {
            tx.execute_batch(ADD_IMAGES)?;
        }
        if version < 6 {
            tx.execute_batch(ADD_IMAGE_SIZE)?;
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        tracing::info!(from = version, to = SCHEMA_VERSION, "project file updated");
        Ok(())
    }

    /// A value that belongs to the project as a whole.
    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        let value = self
            .db
            .query_row("SELECT value FROM setting WHERE key = ?1", [key], |row| row.get(0))
            .optional()?;
        Ok(value)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.db.execute(
            "INSERT INTO setting (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Writes a consistent, standalone SQLite copy of this open project database to `dest`.
    /// Uses SQLite's `VACUUM INTO` so it succeeds even while this connection holds an
    /// exclusive lock. `dest` must not already exist.
    pub fn snapshot_to(&self, dest: &Path) -> Result<()> {
        let path = dest.to_str().ok_or_else(|| StoreError::BadValue(dest.display().to_string()))?;
        self.db.execute("VACUUM INTO ?1", [path])?;
        Ok(())
    }

    fn lock(&self) -> Result<()> {
        self.db.busy_timeout(std::time::Duration::from_millis(250))?;
        self.db.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        self.db.pragma_update(None, "foreign_keys", true)?;
        self.db.execute_batch(
            "PRAGMA cache_size = -1024; PRAGMA synchronous = NORMAL; PRAGMA temp_store = MEMORY;",
        )?;
        // In exclusive mode the lock taken here is kept until the file closes.
        self.db.execute_batch("BEGIN EXCLUSIVE; COMMIT;")?;
        Ok(())
    }

    pub fn categories(&self) -> Result<Vec<Category>> {
        let mut query =
            self.db.prepare("SELECT id, name, kind FROM category ORDER BY position, id")?;
        let rows = query.query_map([], |row| {
            let kind: Option<String> = row.get(2)?;
            Ok(Category {
                id: row.get(0)?,
                name: row.get(1)?,
                kind: kind.as_deref().and_then(CategoryKind::from_key),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn samples(&self) -> Result<Vec<Sample>> {
        let mut query = self.db.prepare(
            "SELECT id, source_key, name, managed, path, origin, folder, format, size,
                    duration_ms, category_id, suggested, added_at, original_name
             FROM sample ORDER BY id",
        )?;
        let mut rows = query.query([])?;
        let mut samples = Vec::new();
        while let Some(row) = rows.next()? {
            let path = row.get::<_, String>(4)?.into();
            let format: String = row.get(7)?;
            samples.push(Sample {
                id: row.get(0)?,
                category: row.get(10)?,
                suggested: row.get(11)?,
                original_name: row.get(13)?,
                info: NewSample {
                    source_key: row.get(1)?,
                    name: row.get(2)?,
                    location: if row.get(3)? {
                        Location::Managed(path)
                    } else {
                        Location::Reference(path)
                    },
                    origin: row.get(5)?,
                    folder: row.get(6)?,
                    format: format.parse().map_err(|()| StoreError::BadValue(format))?,
                    size: row.get::<_, i64>(8)?.max(0) as u64,
                    duration_ms: row.get::<_, Option<i64>>(9)?.map(|ms| ms.max(0) as u64),
                    added_at: row.get(12)?,
                },
            });
        }
        Ok(samples)
    }

    /// The highest id that a sample has, or had when it was renamed.
    pub fn last_sample(&self) -> Result<i64> {
        Ok(self.db.query_row(
            "SELECT MAX(COALESCE((SELECT MAX(id) FROM sample), 0),
                        COALESCE((SELECT MAX(sample_id) FROM rename_item), 0))",
            [],
            |row| row.get(0),
        )?)
    }

    /// Stores samples in one transaction. Each is paired with its category and
    /// whether that category was only suggested. Their ids follow `last`, because
    /// SQLite would give out that of a removed sample again. Returns the stored
    /// rows.
    pub fn insert_samples(
        &mut self,
        samples: Vec<(NewSample, i64, bool)>,
        mut last: i64,
    ) -> Result<Vec<Sample>> {
        let tx = self.db.transaction()?;
        let mut stored = Vec::with_capacity(samples.len());
        {
            let mut insert = tx.prepare(
                "INSERT INTO sample (source_key, name, managed, path, origin, folder, format,
                                     size, duration_ms, category_id, suggested, added_at,
                                     original_name, id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?2, ?13)
                 ON CONFLICT(source_key) DO NOTHING",
            )?;
            for (info, category, suggested) in samples {
                let (managed, path) = match &info.location {
                    Location::Reference(path) => (false, path),
                    Location::Managed(path) => (true, path),
                };
                let path = path_text(path)?;
                let changed = insert.execute(params![
                    info.source_key,
                    info.name,
                    managed,
                    path,
                    info.origin,
                    info.folder,
                    info.format.label(),
                    info.size as i64,
                    info.duration_ms.map(|ms| ms as i64),
                    category,
                    suggested,
                    info.added_at,
                    last + 1,
                ])?;
                if changed == 1 {
                    last += 1;
                    let original_name = info.name.clone();
                    stored.push(Sample { id: last, category, suggested, original_name, info });
                }
            }
        }
        tx.commit()?;
        Ok(stored)
    }

    pub fn add_category(&self, name: &str) -> Result<i64> {
        let position = self.db.query_row(
            "SELECT COALESCE(MAX(position), 0) + 1 FROM category",
            [],
            |row| row.get(0),
        )?;
        insert_category(&self.db, name, None, position)
    }

    pub fn rename_category(&self, id: i64, name: &str) -> Result<()> {
        self.db.execute("UPDATE category SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    /// Deletes a category after moving its samples to `fallback`.
    pub fn delete_category(&mut self, id: i64, fallback: i64) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE sample SET category_id = ?2, suggested = 0 WHERE category_id = ?1",
            params![id, fallback],
        )?;
        tx.execute("DELETE FROM category WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Sets the category of each sample, as `(sample, category, suggested)`.
    pub fn assign(&mut self, changes: &[(i64, i64, bool)]) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut update =
                tx.prepare("UPDATE sample SET category_id = ?2, suggested = ?3 WHERE id = ?1")?;
            for (sample, category, suggested) in changes {
                update.execute(params![sample, category, suggested])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn remove_samples(&mut self, ids: &[i64]) -> Result<()> {
        let tx = self.db.transaction()?;
        {
            let mut delete = tx.prepare("DELETE FROM sample WHERE id = ?1")?;
            for id in ids {
                delete.execute([id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

fn path_text(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| StoreError::BadValue(format!("the path {}", path.display())))
}

fn insert_category(
    db: &Connection,
    name: &str,
    kind: Option<CategoryKind>,
    position: i64,
) -> Result<i64> {
    db.execute(
        "INSERT INTO category (name, kind, position) VALUES (?1, ?2, ?3)",
        params![name, kind.map(CategoryKind::key), position],
    )?;
    Ok(db.last_insert_rowid())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_from_version_1_are_updated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project.rumble");
        let old = Connection::open(&path).unwrap();
        old.execute_batch(SCHEMA).unwrap();
        old.pragma_update(None, "application_id", APPLICATION_ID).unwrap();
        old.pragma_update(None, "user_version", 1).unwrap();
        old.execute_batch(
            "INSERT INTO category VALUES (1, 'Claps', 'claps', 0);
             INSERT INTO sample VALUES
                (7, 'k', 'Clap 1.wav', 0, '/a/Clap 1.wav', '/a/Clap 1.wav', '', 'WAV', 9, 5, 1, 0, 3);",
        )
        .unwrap();
        drop(old);

        for _ in 0..2 {
            let store = Store::open(&path).unwrap();
            let samples = store.samples().unwrap();
            assert_eq!(samples.len(), 1);
            assert_eq!(samples[0].original_name, "Clap 1.wav");
            assert_eq!(store.pragma("user_version").unwrap(), SCHEMA_VERSION);
            store.set_setting("a", "1").unwrap();
            store.set_setting("a", "2").unwrap();
            assert_eq!(store.setting("a").unwrap().as_deref(), Some("2"));
            assert_eq!(store.setting("b").unwrap(), None);
            assert_eq!(store.structure().unwrap(), None);
            assert!(store.nfos().unwrap().is_empty());
            assert!(store.images().unwrap().is_empty());
            assert!(store.folder_images().unwrap().is_empty());
        }
    }

    #[test]
    fn snapshot_to_works_while_exclusively_locked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project.rumble");
        let store =
            Store::create(&path, &[("Kicks".to_owned(), Some(CategoryKind::Kicks))]).unwrap();
        store.set_setting("marker", "ok").unwrap();

        let copy = dir.path().join("snapshot.rumble");
        store.snapshot_to(&copy).unwrap();

        // While the original is still open and exclusively locked, the snapshot can be opened.
        let reopened = Store::open(&copy).unwrap();
        assert_eq!(reopened.setting("marker").unwrap().as_deref(), Some("ok"));
        assert_eq!(reopened.categories().unwrap().len(), 1);
    }
}
