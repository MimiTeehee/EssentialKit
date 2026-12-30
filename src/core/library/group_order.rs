//! Projects from before version 0.6.1 took `SortGroup=1` for the first place. FL Studio
//! shows the highest number first, so they are turned around once.

use super::{Library, Result, cover_rows};
use crate::core::{
    arrange::{LOWEST, cover_group, turned_around},
    folder_engine::Structure,
    nfo_engine::{Field, Nfo, sort_key},
    query::natural_order,
};

const KEY: &str = "group_order";
const HIGHEST_FIRST: &str = "highest first";

impl Library {
    pub(super) fn turn_groups_around(&mut self) -> Result<()> {
        if self.store.setting(KEY)?.as_deref() == Some(HIGHEST_FIRST) {
            return Ok(());
        }
        let Some(structure) = self.structure.clone() else {
            return Ok(self.store.set_setting(KEY, HIGHEST_FIRST)?);
        };
        let untouched = self.edited.as_ref().is_some_and(|edited| !edited.was_saved())
            && self.changed_looks().is_empty();
        if untouched {
            // The numbers are those of the kit on the disk, only the list was wrong.
            self.follow_groups(structure)?;
            return Ok(self.store.set_setting(KEY, HIGHEST_FIRST)?);
        }
        let mut nfos = Vec::new();
        let mut rows = self.cover_rows.clone();
        for parent in parents(&structure) {
            let numbered: Vec<_> = structure
                .children(parent)
                .filter_map(|folder| Some((folder, self.group_of(folder.id)?)))
                .collect();
            let row = self.cover_row(parent);
            if numbered.is_empty() {
                continue;
            }
            let cover = self.image_of(parent).map(|_| row.group);
            let folders: Vec<_> =
                numbered.iter().map(|(folder, group)| (folder.name.as_str(), *group)).collect();
            let (groups, group) = turned_around(&folders, cover);
            for ((folder, _), group) in numbered.iter().zip(groups) {
                let mut nfo = self.nfo(Some(folder.id)).cloned().unwrap_or_default();
                nfo.set(Field::SortGroup, &group.to_string());
                nfos.push((folder.id, nfo));
            }
            let row = cover_rows::CoverRow { group, ..row };
            if row.is_default() {
                rows.remove(&parent.unwrap_or(0));
            } else {
                rows.insert(parent.unwrap_or(0), row);
            }
        }
        // All at once: doing it twice would undo it.
        let text = cover_rows::text_of(&rows);
        let settings = [(cover_rows::KEY, text.as_str()), (KEY, HIGHEST_FIRST)];
        self.store.save_nfos(nfos.iter().map(|(id, nfo)| (*id, Some(nfo))), &settings)?;
        self.nfos.extend(nfos);
        self.cover_rows = rows;
        Ok(())
    }

    fn group_of(&self, folder: i64) -> Option<i32> {
        self.nfo(Some(folder)).and_then(|nfo: &Nfo| nfo.number(Field::SortGroup))
    }

    /// Lists the folders as FL Studio does.
    fn follow_groups(&mut self, mut structure: Structure) -> Result<()> {
        let mut rows = Vec::new();
        for parent in parents(&structure) {
            let mut inside: Vec<_> = structure.children(parent).cloned().collect();
            inside.sort_by(|a, b| {
                let key = |id| sort_key(self.nfo(Some(id)));
                let names = natural_order(&a.name.to_lowercase(), &b.name.to_lowercase());
                key(a.id).cmp(&key(b.id)).then(names)
            });
            let ids: Vec<i64> = inside.iter().map(|folder| folder.id).collect();
            if self.export.images_inside && self.image_of(parent).is_some() {
                let row = self.cover_row(parent);
                let beside = ids.iter().filter_map(|&id| self.group_of(id));
                let group = cover_group(row.group.unwrap_or(LOWEST), beside);
                rows.push((parent, cover_rows::CoverRow { group, ..row }));
            }
            structure.reorder(parent, &ids);
        }
        self.set_structure(structure)?;
        self.set_cover_rows(&rows)?;
        self.mark_applied()
    }
}

fn parents(structure: &Structure) -> Vec<Option<i64>> {
    std::iter::once(None).chain(structure.folders().iter().map(|f| Some(f.id))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{core::library::CoverRow, database::models::NewImage};

    #[test]
    fn old_projects_keep_their_order_and_are_turned_around_once() {
        let dir = tempfile::tempdir().unwrap();
        let mut library = Library::create(dir.path(), "Kit", &["Kicks".to_owned()]).unwrap();
        let mut kit = Structure::new("Kit".to_owned());
        let [a, b, c] = ["A", "B", "C"].map(|name| kit.add(None, name).unwrap());
        let inner = kit.add(Some(a), "Inner").unwrap();
        library.set_structure(kit).unwrap();
        library.set_nfo(Some(b), "Tip=x\nSortGroup=2".into());
        library.set_nfo(Some(a), "SortGroup=4".into());
        library.set_nfo(Some(inner), "SortGroup=2".into());
        let (name, file) = ("a.png".to_owned(), "a.png".to_owned());
        let image = NewImage { name, file, width: 1, height: 1, size: 1, added_at: 0 };
        let image = library.add_image(image).unwrap();
        library.set_image(None, Some(image)).unwrap();
        let row = CoverRow { group: Some(3), named: true, color: None };
        library.set_cover_rows(&[(None, row)]).unwrap();
        library.store_nfos(true).unwrap();
        library.store.set_setting(KEY, "").unwrap();
        let file = library.file();
        drop(library);
        for _ in 0..2 {
            let library = Library::open(&file).unwrap();
            // B, the image, A.
            let groups = [a, b, c, inner].map(|id| library.group_of(id));
            assert_eq!(groups, [Some(1), Some(3), None, Some(1)]);
            assert_eq!(library.nfo(Some(b)).unwrap().text(), "Tip=x\nSortGroup=3\n");
            assert_eq!(library.cover_row(None), CoverRow { group: Some(2), ..row });
        }
    }
}
