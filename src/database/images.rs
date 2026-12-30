//! Images and the folders they belong to.

use std::collections::HashMap;

use rusqlite::{Connection, params};

use super::{
    Result, Store,
    models::{Image, NewImage},
};
use crate::core::image_fit::{Crop, Fit};

/// The kit itself has no row in `folder`.
const KIT: i64 = 0;

impl Store {
    pub fn images(&self) -> Result<Vec<Image>> {
        let mut query = self.db.prepare(
            "SELECT id, name, file, width, height, size, added_at FROM image ORDER BY id",
        )?;
        let rows = query.query_map([], |row| {
            Ok(Image {
                id: row.get(0)?,
                info: NewImage {
                    name: row.get(1)?,
                    file: row.get(2)?,
                    width: row.get(3)?,
                    height: row.get(4)?,
                    size: row.get::<_, i64>(5)?.max(0) as u64,
                    added_at: row.get(6)?,
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Image of each folder and how it shows it, also of folders that undo may
    /// bring back.
    pub fn folder_images(&self) -> Result<HashMap<Option<i64>, (i64, Fit)>> {
        let mut query = self.db.prepare(
            "SELECT folder_id, image_id, width, height, crop_x, crop_y, crop_width, crop_height
             FROM folder_image",
        )?;
        let rows = query.query_map([], |row| {
            let folder: i64 = row.get(0)?;
            let number = |at| row.get::<_, Option<u32>>(at);
            let size = number(2)?.zip(number(3)?).map(|(width, height)| [width, height]);
            let crop = match (number(4)?, number(5)?, number(6)?, number(7)?) {
                (Some(x), Some(y), Some(width), Some(height)) => Some(Crop { x, y, width, height }),
                _ => None,
            };
            Ok(((folder != KIT).then_some(folder), (row.get(1)?, Fit { size, crop })))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_image(&self, image: &NewImage) -> Result<i64> {
        self.db.execute(
            "INSERT INTO image (name, file, width, height, size, added_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                image.name,
                image.file,
                image.width,
                image.height,
                image.size as i64,
                image.added_at
            ],
        )?;
        Ok(self.db.last_insert_rowid())
    }

    /// Puts another file in the place of an image. Folders keep it, and show it as
    /// `fits` says. All or nothing.
    pub fn replace_image(
        &mut self,
        id: i64,
        image: &NewImage,
        fits: &[(Option<i64>, Fit)],
    ) -> Result<()> {
        let tx = self.db.transaction()?;
        tx.execute(
            "UPDATE image SET name = ?2, file = ?3, width = ?4, height = ?5, size = ?6,
                              added_at = ?7
             WHERE id = ?1",
            params![
                id,
                image.name,
                image.file,
                image.width,
                image.height,
                image.size as i64,
                image.added_at
            ],
        )?;
        for (folder, fit) in fits {
            set_folder_image(&tx, *folder, id, fit)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Folders that use it have no image afterwards.
    pub fn remove_image(&self, id: i64) -> Result<()> {
        self.db.execute("DELETE FROM image WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn set_folder_image(
        &self,
        folder: Option<i64>,
        image: Option<i64>,
        fit: &Fit,
    ) -> Result<()> {
        match image {
            Some(image) => set_folder_image(&self.db, folder, image, fit),
            None => {
                let folder = folder.unwrap_or(KIT);
                self.db.execute("DELETE FROM folder_image WHERE folder_id = ?1", [folder])?;
                Ok(())
            }
        }
    }

    /// Changes how several folders show their images, all or none.
    pub fn set_image_fits(&self, fits: &[(Option<i64>, i64, Fit)]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for (folder, image, fit) in fits {
            set_folder_image(&tx, *folder, *image, fit)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Changes the images of several folders, all or none.
    pub fn set_folder_images(&self, changes: &[(i64, Option<(i64, Fit)>)]) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        for &(folder, image) in changes {
            let (image, fit) = image.unzip();
            self.set_folder_image(Some(folder), image, &fit.unwrap_or_default())?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn set_folder_image(db: &Connection, folder: Option<i64>, image: i64, fit: &Fit) -> Result<()> {
    let (size, crop) = (fit.size, fit.crop);
    db.execute(
        "INSERT OR REPLACE INTO folder_image
             (folder_id, image_id, width, height, crop_x, crop_y, crop_width, crop_height)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            folder.unwrap_or(KIT),
            image,
            size.map(|[width, _]| width),
            size.map(|[_, height]| height),
            crop.map(|crop| crop.x),
            crop.map(|crop| crop.y),
            crop.map(|crop| crop.width),
            crop.map(|crop| crop.height),
        ],
    )?;
    Ok(())
}
