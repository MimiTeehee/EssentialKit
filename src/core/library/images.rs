//! The images of a project and the folders they are for.

use std::path::PathBuf;

use super::{Library, Result};
use crate::{
    core::{
        gradient,
        image_engine::{self, IMAGES_DIR, KitImage, KnownImage},
        image_fit::{Cut, Fit, HEIGHT},
        image_layout::Layout,
    },
    database::{
        Store,
        models::{Image, NewImage},
    },
};

const HEIGHT_KEY: &str = "image_height";
const LAYOUT_KEY: &str = "image_layout";

pub(super) fn stored_height(store: &Store) -> Result<Option<u32>> {
    // 0 is no limit. Projects from before this setting have none stored.
    let height = store.setting(HEIGHT_KEY)?.and_then(|text| text.parse().ok());
    Ok(Some(height.unwrap_or(HEIGHT)).filter(|&height| height > 0))
}

pub(super) fn stored_layout(store: &Store) -> Result<Option<Layout>> {
    Ok(store.setting(LAYOUT_KEY)?.and_then(|key| Layout::from_key(&key)))
}

impl Library {
    pub fn images(&self) -> &[Image] {
        &self.images
    }

    pub fn image(&self, id: i64) -> Option<&Image> {
        self.images.iter().find(|image| image.id == id)
    }

    pub fn image_path(&self, image: &Image) -> PathBuf {
        self.folder.join(IMAGES_DIR).join(&image.info.file)
    }

    /// The image of a folder. `None` asks for the kit itself.
    pub fn image_of(&self, folder: Option<i64>) -> Option<&Image> {
        self.image(self.folder_images.get(&folder)?.0)
    }

    /// What the user chose for the image of a folder.
    pub fn image_fit(&self, folder: Option<i64>) -> Fit {
        self.folder_images.get(&folder).map(|(_, fit)| *fit).unwrap_or_default()
    }

    /// The part of its image that a folder shows, and its size in FL Studio.
    pub fn image_cut(&self, folder: Option<i64>) -> Option<Cut> {
        let image = self.image_of(folder)?;
        Some(self.image_fit(folder).cut(image.info.dimensions(), self.image_height))
    }

    /// Images without a size of their own are at most this high in the kit.
    /// `None` leaves them as they are.
    pub fn image_height(&self) -> Option<u32> {
        self.image_height
    }

    pub fn set_image_height(&mut self, height: Option<u32>) -> Result<()> {
        let height = height.filter(|&height| height > 0);
        self.store.set_setting(HEIGHT_KEY, &height.unwrap_or(0).to_string())?;
        self.image_height = height;
        self.revision += 1;
        Ok(())
    }

    /// The layout that a folder's first image gets. `None` is the automatic size.
    pub fn image_layout(&self) -> Option<Layout> {
        self.image_layout
    }

    pub fn set_image_layout(&mut self, layout: Option<Layout>) -> Result<()> {
        self.store.set_setting(LAYOUT_KEY, layout.map_or("", Layout::key))?;
        self.image_layout = layout;
        self.revision += 1;
        Ok(())
    }

    /// Every folder whose image can have a layout. Gradient bars are drawn at the
    /// size they need. `None` is the kit itself.
    pub fn folders_for_layout(&self) -> Vec<Option<i64>> {
        let Some(structure) = &self.structure else { return Vec::new() };
        std::iter::once(None)
            .chain(structure.walk().into_iter().map(|(_, folder)| Some(folder.id)))
            .filter(|&folder| {
                self.image_of(folder).is_some_and(|image| !gradient::is_bar(&image.info.name))
            })
            .collect()
    }

    /// Gives the images of all folders this layout, and those that are added
    /// later. Stores all of it or nothing.
    pub fn use_layout_everywhere(&mut self, layout: Layout) -> Result<()> {
        let fits: Vec<_> = self
            .folders_for_layout()
            .into_iter()
            .filter_map(|folder| {
                let image = self.image_of(folder)?;
                let fit = layout.fit(image.info.dimensions(), self.image_fit(folder).crop);
                Some((folder, image.id, fit))
            })
            .collect();
        self.store.set_image_fits(&fits)?;
        self.folder_images
            .extend(fits.into_iter().map(|(folder, image, fit)| (folder, (image, fit))));
        self.set_image_layout(Some(layout))
    }

    /// Chooses the part and the size of a folder's image. Does nothing for a
    /// folder without one.
    pub fn set_image_fit(&mut self, folder: Option<i64>, fit: Fit) -> Result<()> {
        if let Some((image, old)) = self.folder_images.get_mut(&folder)
            && *old != fit
        {
            self.store.set_folder_image(folder, Some(*image), &fit)?;
            *old = fit;
            self.revision += 1;
        }
        Ok(())
    }

    /// The folders that show an image. `None` is the kit itself.
    pub fn folders_with(&self, image: i64) -> Vec<Option<i64>> {
        let Some(structure) = &self.structure else { return Vec::new() };
        std::iter::once(None)
            .chain(structure.walk().into_iter().map(|(_, folder)| Some(folder.id)))
            .filter(|folder| self.folder_images.get(folder).is_some_and(|(id, _)| *id == image))
            .collect()
    }

    /// For [`ImageRequest`](image_engine::ImageRequest).
    pub fn known_images(&self) -> Vec<KnownImage> {
        self.images
            .iter()
            .map(|image| KnownImage {
                id: image.id,
                path: self.image_path(image),
                size: image.info.size,
            })
            .collect()
    }

    /// Every folder image with its file and its place in the finished kit.
    pub fn kit_images(&self) -> Vec<KitImage> {
        self.structure.as_ref().map_or_else(Vec::new, |structure| {
            image_engine::kit_images(structure, &self.folder, |folder| self.placed(folder))
        })
    }

    /// For [`kit_images`](image_engine::kit_images).
    pub fn placed(&self, folder: Option<i64>) -> Option<(&Image, Cut)> {
        self.image_of(folder).zip(self.image_cut(folder))
    }

    /// The same for one folder. `None` is the kit itself.
    pub fn kit_image(&self, folder: Option<i64>) -> Option<KitImage> {
        self.kit_images().into_iter().find(|image| image.folder == folder)
    }

    /// Adds an image that was copied into the project folder.
    pub fn add_image(&mut self, info: NewImage) -> Result<i64> {
        let id = self.store.add_image(&info).inspect_err(|_| self.discard(&info))?;
        self.images.push(Image { id, info });
        self.revision += 1;
        Ok(id)
    }

    /// Puts another copied file in the place of an image, in every folder. They
    /// show the same part of it if it has the same size.
    pub fn replace_image(&mut self, id: i64, info: NewImage) -> Result<()> {
        let size = info.dimensions();
        let before = self.image(id).map_or(size, |old| old.info.dimensions());
        let uses = self.folder_images.iter().filter(|(_, (image, _))| *image == id);
        let fits: Vec<_> = uses
            .map(|(folder, (_, fit))| {
                (*folder, if before == size { *fit } else { carried(*fit, before, size) })
            })
            .collect();
        self.store.replace_image(id, &info, &fits).inspect_err(|_| self.discard(&info))?;
        self.folder_images.extend(fits.into_iter().map(|(folder, fit)| (folder, (id, fit))));
        let old = self.images.iter_mut().find(|image| image.id == id);
        // Without one it was deleted in the meantime, and nothing uses the file.
        let unused = old.map_or(info.clone(), |old| std::mem::replace(&mut old.info, info));
        self.discard(&unused);
        self.revision += 1;
        Ok(())
    }

    /// Deletes an image and the project's copy of it, not the original.
    pub fn delete_image(&mut self, id: i64) -> Result<()> {
        self.store.remove_image(id)?;
        if let Some(position) = self.images.iter().position(|image| image.id == id) {
            let image = self.images.remove(position);
            self.discard(&image.info);
        }
        self.folder_images.retain(|_, (image, _)| *image != id);
        self.revision += 1;
        Ok(())
    }

    /// Gives a folder an image, or takes it away with `None`. Another image is as
    /// high as the one before, if the user chose that.
    pub fn set_image(&mut self, folder: Option<i64>, image: Option<i64>) -> Result<()> {
        let fit = self.fit_for(folder, image);
        self.store.set_folder_image(folder, image, &fit)?;
        match image {
            Some(image) => self.folder_images.insert(folder, (image, fit)),
            None => self.folder_images.remove(&folder),
        };
        self.revision += 1;
        Ok(())
    }

    /// The same for several folders. Stores all of it or nothing.
    pub fn set_images(&mut self, changes: &[(i64, Option<i64>)]) -> Result<()> {
        let fitted = |&(folder, image): &(i64, Option<i64>)| {
            (folder, image.map(|image| (image, self.fit_for(Some(folder), Some(image)))))
        };
        let changes: Vec<_> = changes.iter().map(fitted).collect();
        self.store.set_folder_images(&changes)?;
        for (folder, image) in changes {
            match image {
                Some(image) => self.folder_images.insert(Some(folder), image),
                None => self.folder_images.remove(&Some(folder)),
            };
        }
        self.revision += 1;
        Ok(())
    }

    fn fit_for(&self, folder: Option<i64>, image: Option<i64>) -> Fit {
        let fit = self.image_fit(folder);
        let Some(new) = image.and_then(|id| self.image(id)) else { return fit };
        let size = new.info.dimensions();
        match (self.image_of(folder), self.image_layout) {
            (Some(old), _) if old == new => fit,
            _ if gradient::is_bar(&new.info.name) => fit.for_other(size),
            (Some(old), _) => carried(fit, old.info.dimensions(), size),
            (None, Some(layout)) => layout.fit(size, None),
            (None, None) => fit,
        }
    }

    /// Deletes a copy, unless an image still refers to it. When a lost file was
    /// replaced, the new one can have the same name.
    fn discard(&self, image: &NewImage) {
        if self.images.iter().any(|other| other.info.file.eq_ignore_ascii_case(&image.file)) {
            return;
        }
        let path = self.folder.join(IMAGES_DIR).join(&image.file);
        if let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %path.display(), "unused image was not deleted");
        }
    }
}

/// The choice for an image, made for another one: in the same layout, or else as
/// high as before.
fn carried(fit: Fit, from: [u32; 2], to: [u32; 2]) -> Fit {
    Layout::of(fit, from).map_or_else(|| fit.for_other(to), |layout| layout.fit(to, None))
}
