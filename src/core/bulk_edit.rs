//! Changes to several folders of the kit at once: their place, and their look in
//! FL Studio. Each one can be taken back as a whole.

use std::collections::HashSet;

use super::{
    folder_engine::{FolderError, Spot, Structure},
    image_fit::Fit,
    library::{CoverRow, Library, LibraryError},
    nfo_engine::{Color, Field, Nfo},
};

impl Structure {
    /// These folders from top to bottom, without those that are inside another
    /// one of them and go with it anyway.
    pub fn outermost(&self, ids: &HashSet<i64>) -> Vec<i64> {
        let within = |parent: Option<i64>| {
            parent.is_some_and(|parent| ids.iter().any(|&id| self.is_within(parent, id)))
        };
        self.walk()
            .into_iter()
            .filter(|(_, folder)| ids.contains(&folder.id) && !within(folder.parent))
            .map(|(_, folder)| folder.id)
            .collect()
    }

    /// Moves folders next to each other, in the order they have now. Moves all
    /// of them or none.
    pub fn move_folders(&mut self, ids: &HashSet<i64>, to: Spot) -> Result<(), FolderError> {
        let mut after = self.clone();
        let mut spot = to;
        for id in self.outermost(ids) {
            after.move_folder(id, spot)?;
            spot = Spot::After(id);
        }
        *self = after;
        Ok(())
    }

    /// Moves folders one place up or down among their neighbours. Those that
    /// are at the end already stay there, and the others close up to them.
    pub fn nudge_folders(&mut self, ids: &HashSet<i64>, down: bool) {
        let mut moving = self.outermost(ids);
        if down {
            moving.reverse();
        }
        let mut stuck = HashSet::new();
        for id in moving {
            let Some(parent) = self.folder(id).map(|folder| folder.parent) else { continue };
            let row: Vec<i64> = self.children(parent).map(|folder| folder.id).collect();
            let at = row.iter().position(|&other| other == id).unwrap_or(0);
            let next = if down { row.get(at + 1) } else { at.checked_sub(1).map(|at| &row[at]) };
            if next.is_none_or(|next| stuck.contains(next)) {
                stuck.insert(id);
            } else {
                self.nudge(id, down);
            }
        }
    }

    /// Takes folders and everything inside them out of the kit.
    pub fn remove_folders(&mut self, ids: &HashSet<i64>) {
        for id in self.outermost(ids) {
            self.remove(id);
        }
    }
}

/// One part of how a folder looks. `None` takes it away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    /// The value of a line in the folder's `.nfo` file.
    Line(Field, Option<String>),
    /// An image of the project, and the part and size of it that is shown. Without
    /// a fit, the one that the folder has is made to suit the image.
    Image(Option<i64>, Option<Fit>),
    /// The row above the image.
    Cover(CoverRow),
    /// Every line of the file at once, also those RUMBLE doesn't know.
    File(Nfo),
}

/// New looks for folders, or the ones they had before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Looks(Vec<(Option<i64>, Look)>);

impl Looks {
    /// Gives every folder the same value for a line.
    pub fn line(library: &Library, folders: &[i64], field: Field, value: Option<&str>) -> Self {
        let color = value.filter(|_| field == Field::Color).and_then(Color::from_nfo);
        let looks = folders.iter().map(|&id| {
            let value = match (color, library.nfo(Some(id))) {
                // Keeps what else the file has in that line.
                (Some(color), Some(nfo)) => {
                    let mut nfo = nfo.clone();
                    nfo.set_color(color);
                    nfo.get(field).map(str::to_owned)
                }
                _ => value.map(str::to_owned),
            };
            (Some(id), Look::Line(field, value))
        });
        Self(looks.collect())
    }

    /// Gives every folder the same image.
    pub fn image(folders: &[i64], image: Option<i64>) -> Self {
        Self(folders.iter().map(|&id| (Some(id), Look::Image(image, None))).collect())
    }

    /// Gives each folder its own color. `None` takes the color away.
    pub fn colors(
        library: &Library,
        colors: impl IntoIterator<Item = (i64, Option<Color>)>,
    ) -> Self {
        let looks = colors.into_iter().flat_map(|(id, color)| {
            let value = color.map(Color::to_nfo);
            Self::line(library, &[id], Field::Color, value.as_deref()).0
        });
        Self(looks.collect())
    }

    /// Changes the row above the image of each folder.
    pub fn cover_rows(
        library: &Library,
        folders: &[i64],
        change: impl Fn(CoverRow) -> CoverRow,
    ) -> Self {
        let look = |&id: &i64| (Some(id), Look::Cover(change(library.cover_row(Some(id)))));
        Self(folders.iter().map(look).collect())
    }

    /// Takes these lines, and the images with their rows if `images`, away from folders.
    pub fn without(folders: &[i64], fields: &[Field], images: bool) -> Self {
        let lines = folders
            .iter()
            .flat_map(|&id| fields.iter().map(move |&field| (Some(id), Look::Line(field, None))));
        let images = folders.iter().filter(|_| images).flat_map(|&id| {
            [Look::Image(None, None), Look::Cover(CoverRow::default())].map(|look| (Some(id), look))
        });
        Self(lines.chain(images).collect())
    }

    /// The whole file, the image and its row of each folder. `None` is the kit
    /// itself.
    pub fn whole(
        looks: impl Iterator<Item = (Option<i64>, Nfo, Option<(i64, Fit)>, CoverRow)>,
    ) -> Self {
        let all = |(id, nfo, image, row): (_, _, Option<(i64, Fit)>, _)| {
            let (image, fit) = image.unzip();
            [(id, Look::File(nfo)), (id, Look::Image(image, fit)), (id, Look::Cover(row))]
        };
        Self(looks.flat_map(all).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether this changes the same lines of the same folders as `other`.
    /// Images never count, because each choice of one stands for itself.
    pub fn continues(&self, other: &Self) -> bool {
        self.0.len() == other.0.len()
            && self.0.iter().zip(&other.0).all(|(a, b)| match (&a.1, &b.1) {
                (Look::Line(one, _), Look::Line(two, _)) => a.0 == b.0 && one == two,
                (Look::Cover(one), Look::Cover(two)) => a.0 == b.0 && one.named == two.named,
                _ => false,
            })
    }

    /// Makes the change. Returns the looks from before, or `None` when nothing
    /// is different.
    pub fn apply(self, library: &mut Library) -> Result<Option<Self>, LibraryError> {
        let before = Self(
            self.0
                .iter()
                .map(|(id, look)| {
                    let look = match look {
                        Look::Line(field, _) => {
                            let value = library.nfo(*id).and_then(|nfo| nfo.get(*field));
                            Look::Line(*field, value.map(str::to_owned))
                        }
                        Look::Image(..) => {
                            let image = library.image_of(*id).map(|image| image.id);
                            Look::Image(image, image.map(|_| library.image_fit(*id)))
                        }
                        Look::Cover(_) => Look::Cover(library.cover_row(*id)),
                        Look::File(_) => Look::File(library.nfo(*id).cloned().unwrap_or_default()),
                    };
                    (*id, look)
                })
                .collect(),
        );
        let same = self.0.iter().zip(&before.0).all(|((_, new), (_, old))| match (new, old) {
            (Look::Image(new, None), Look::Image(old, _)) => new == old,
            _ => new == old,
        });
        if same {
            return Ok(None);
        }
        let images: Vec<(Option<i64>, Option<i64>)> = self
            .0
            .iter()
            .filter_map(|(id, look)| match look {
                // It may have been deleted since.
                Look::Image(image, _) => Some((*id, image.filter(|&i| library.image(i).is_some()))),
                Look::Line(..) | Look::Cover(_) | Look::File(_) => None,
            })
            .collect();
        // First, because this is what can fail.
        if !images.is_empty() {
            let folders: Vec<(i64, Option<i64>)> =
                images.iter().filter_map(|&(id, image)| Some((id?, image))).collect();
            library.set_images(&folders)?;
            if let Some(&(kit, image)) = images.iter().find(|(id, _)| id.is_none()) {
                library.set_image(kit, image)?;
            }
        }
        let rows: Vec<(Option<i64>, CoverRow)> = self
            .0
            .iter()
            .filter_map(|(id, look)| match look {
                Look::Cover(row) => Some((*id, *row)),
                _ => None,
            })
            .collect();
        library.set_cover_rows(&rows)?;
        for (id, look) in self.0 {
            let nfo = match look {
                Look::Image(_, fit) => {
                    if let Some(fit) = fit {
                        library.set_image_fit(id, fit)?;
                    }
                    continue;
                }
                Look::Cover(_) => continue,
                Look::File(nfo) => nfo,
                Look::Line(field, value) => {
                    let mut nfo = library.nfo(id).cloned().unwrap_or_default();
                    match value {
                        Some(value) => nfo.set(field, &value),
                        None => nfo.remove(field),
                    }
                    nfo
                }
            };
            library.set_nfo(id, nfo);
        }
        Ok(Some(before))
    }
}

/// What several folders have in common.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shared {
    /// The lines that are the same for all of them.
    pub nfo: Nfo,
    /// Lines that at least one has, and that are not the same everywhere.
    pub mixed: Vec<Field>,
    /// The image, when all of them have the same one.
    pub image: Option<i64>,
    pub mixed_images: bool,
    /// The rows above the images, when they are the same but for their place.
    /// Folders without an image don't count.
    pub cover: Option<CoverRow>,
}

impl Shared {
    pub fn of(library: &Library, folders: &[i64]) -> Self {
        let mut shared = Self::default();
        // The image is not kept as a line.
        for field in Field::ALL.into_iter().filter(|field| *field != Field::Bitmap) {
            let value = |id: &i64| library.nfo(Some(*id))?.get(field).map(str::trim);
            match same(folders.iter().map(value)) {
                Some(Some(value)) => shared.nfo.set(field, value),
                Some(None) => {}
                None => shared.mixed.push(field),
            }
        }
        let image = |id: &i64| library.image_of(Some(*id)).map(|image| image.id);
        match same(folders.iter().map(image)) {
            Some(image) => shared.image = image,
            None => shared.mixed_images = true,
        }
        let mut rows = folders
            .iter()
            .filter(|id| library.image_of(Some(**id)).is_some())
            .map(|id| CoverRow { group: None, ..library.cover_row(Some(*id)) });
        shared.cover = rows.next().filter(|first| rows.all(|row| row == *first));
        shared
    }
}

/// The value that all have, or `None` when they differ.
fn same<T: PartialEq>(mut values: impl Iterator<Item = Option<T>>) -> Option<Option<T>> {
    let first = values.next().flatten();
    values.all(|value| value == first).then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A, B with B1 and B2, C, D. Ids are 1, 2, 3, 4, 5, 6.
    fn kit() -> Structure {
        let mut kit = Structure::new("KIT".to_owned());
        kit.add(None, "A").unwrap();
        let b = kit.add(None, "B").unwrap();
        kit.add(Some(b), "B1").unwrap();
        kit.add(Some(b), "B2").unwrap();
        kit.add(None, "C").unwrap();
        kit.add(None, "D").unwrap();
        kit
    }

    fn shown(kit: &Structure) -> String {
        let line = |(depth, folder): (usize, &crate::core::folder_engine::Folder)| {
            "-".repeat(depth) + &folder.name
        };
        kit.walk().into_iter().map(line).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn folders_inside_selected_ones_go_with_them() {
        let mut kit = kit();
        assert_eq!(kit.outermost(&HashSet::from([6, 4, 2])), [2, 6]);
        kit.remove_folders(&HashSet::from([6, 4, 2]));
        assert_eq!(shown(&kit), "A C");
    }

    #[test]
    fn folders_move_together_and_keep_their_order() {
        let mut moved = kit();
        moved.move_folders(&HashSet::from([6, 1]), Spot::Inside(Some(2))).unwrap();
        assert_eq!(shown(&moved), "B -B1 -B2 -A -D C");
        moved.move_folders(&HashSet::from([4, 1, 6]), Spot::Before(2)).unwrap();
        assert_eq!(shown(&moved), "B2 A D B -B1 C");
        // Next to one of themselves, they gather there.
        let mut gathered = kit();
        gathered.move_folders(&HashSet::from([1, 5, 6]), Spot::Before(5)).unwrap();
        assert_eq!(shown(&gathered), "B -B1 -B2 A C D");
        let mut gathered = kit();
        gathered.move_folders(&HashSet::from([1, 2, 6]), Spot::After(2)).unwrap();
        assert_eq!(shown(&gathered), "A B -B1 -B2 D C");
    }

    #[test]
    fn a_move_that_fails_changes_nothing() {
        let mut kit = kit();
        kit.add(Some(2), "D").unwrap();
        let before = kit.clone();
        let taken = kit.move_folders(&HashSet::from([1, 6]), Spot::Inside(Some(2)));
        assert_eq!(taken, Err(FolderError::Exists("D".to_owned())));
        let inside = kit.move_folders(&HashSet::from([1, 2]), Spot::Inside(Some(3)));
        assert_eq!(inside, Err(FolderError::IntoItself));
        assert_eq!(kit, before);
    }

    #[test]
    fn folders_step_up_and_down_together() {
        let mut kit = kit();
        let some = HashSet::from([5, 6]);
        kit.nudge_folders(&some, false);
        assert_eq!(shown(&kit), "A C D B -B1 -B2");
        kit.nudge_folders(&some, false);
        kit.nudge_folders(&some, false);
        assert_eq!(shown(&kit), "C D A B -B1 -B2", "the first stays first");
        let ends = HashSet::from([5, 2]);
        kit.nudge_folders(&ends, true);
        assert_eq!(shown(&kit), "D C A B -B1 -B2");
        for _ in 0..3 {
            kit.nudge_folders(&ends, true);
        }
        assert_eq!(shown(&kit), "D A C B -B1 -B2", "they close up at the end");
    }
}
