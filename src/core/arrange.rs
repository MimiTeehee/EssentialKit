//! The order in which FL Studio's browser shows what is inside one folder. It
//! follows from the `SortGroup` of every row, so all of them are numbered at once.

use super::{
    browser::{Item, Row},
    folder_engine::Structure,
    library::{CoverRow, Library, LibraryError},
    nfo_engine::Field,
    query::natural_order,
};

/// The lowest `SortGroup`, which is the last row that has one.
pub const LOWEST: i32 = 1;

/// The numbers for this many folders from top to bottom. They leave out the one that
/// the image row was given.
pub fn folder_groups(count: usize, cover: Option<i32>) -> Vec<i32> {
    let mut groups: Vec<i32> =
        (LOWEST..).filter(|group| Some(*group) != cover).take(count).collect();
    groups.reverse();
    groups
}

/// `SortGroup` of an image row above everything beside it.
pub fn top_group(beside: impl IntoIterator<Item = i32>) -> i32 {
    beside.into_iter().fold(LOWEST - 1, i32::max).max(LOWEST - 1).saturating_add(1)
}

/// What [`CoverRow::group`] is for a row with this `SortGroup`: nothing if it is above
/// everything beside it.
pub fn cover_group(group: i32, beside: impl IntoIterator<Item = i32>) -> Option<i32> {
    (group < top_group(beside)).then_some(group)
}

/// Turns numbers from before version 0.6.1 around, when 1 was taken to be the first
/// place. The order that RUMBLE showed stays. Gives new numbers to folders with these
/// names and numbers, and to the image row if there is one.
pub fn turned_around(
    folders: &[(&str, i32)],
    cover: Option<Option<i32>>,
) -> (Vec<i32>, Option<i32>) {
    // Without a number, the image was meant to be first.
    let image = cover.map(|group| (group.unwrap_or(i32::MIN), false, String::new(), None));
    let named = folders.iter().enumerate();
    let mut rows: Vec<_> = named
        .map(|(at, (name, group))| (*group, true, name.to_lowercase(), Some(at)))
        .chain(image)
        .collect();
    rows.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then_with(|| natural_order(&a.2, &b.2)));
    let mut groups = vec![LOWEST; folders.len()];
    let mut moved = None;
    for (place, (row, number)) in rows.iter().rev().zip(LOWEST..).enumerate() {
        match row.3 {
            Some(at) => groups[at] = number,
            None => moved = (place + 1 < rows.len()).then_some(number),
        }
    }
    (groups, moved)
}

/// The rows beside one row, itself included, that can change places.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Siblings {
    pub parent: Option<i64>,
    /// Positions in the listing, from top to bottom.
    pub rows: Vec<usize>,
}

impl Siblings {
    /// `None` for the kit itself, samples, and folders that only hold images.
    pub fn of(rows: &[Row], at: usize) -> Option<Self> {
        let is_movable = |row: &Row| matches!(row.item, Item::Folder(Some(_)) | Item::Cover(_));
        let depth = rows.get(at).filter(|row| is_movable(row))?.depth;
        let above = rows[..at].iter().rposition(|row| row.depth < depth)?;
        let Item::Folder(parent) = rows[above].item else { return None };
        let inside = rows.iter().enumerate().skip(above + 1);
        let rows = inside
            .take_while(|(_, row)| row.depth >= depth)
            .filter(|(_, row)| row.depth == depth && is_movable(row))
            .map(|(index, _)| index)
            .collect();
        Some(Self { parent, rows })
    }

    /// Moves some of them, in the order they have, to a gap between the others. Gap
    /// 0 is above all of them. `None` if that changes nothing.
    pub fn moved(&self, rows: &[Row], moving: &[Item], gap: usize) -> Option<Arrangement> {
        let now: Vec<&Item> = self.rows.iter().map(|&index| &rows[index].item).collect();
        let (above, below) = now.split_at(gap.min(now.len()));
        let is_moving = |item: &&&Item| moving.contains(**item);
        let stay = |item: &&&Item| !moving.contains(**item);
        let after: Vec<&Item> = above
            .iter()
            .filter(stay)
            .chain(now.iter().filter(is_moving))
            .chain(below.iter().filter(stay))
            .copied()
            .collect();
        (after != now).then(|| Arrangement::new(self.parent, &after))
    }
}

/// An order for what is inside one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrangement {
    parent: Option<i64>,
    /// The folders as the project lists them.
    order: Vec<i64>,
    /// `SortGroup` of each folder.
    groups: Vec<(i64, Option<String>)>,
    cover: Option<i32>,
}

impl Arrangement {
    fn new(parent: Option<i64>, items: &[&Item]) -> Self {
        let mut made = Self { parent, order: Vec::new(), groups: Vec::new(), cover: None };
        // FL Studio shows the highest number first.
        let numbers = folder_groups(items.len(), None);
        for (place, (item, number)) in items.iter().zip(numbers).enumerate() {
            match item {
                Item::Folder(Some(id)) => {
                    made.order.push(*id);
                    made.groups.push((*id, Some(number.to_string())));
                }
                Item::Cover(_) => made.cover = (place > 0).then_some(number),
                _ => {}
            }
        }
        made
    }

    /// Puts the folders in this order, here and in FL Studio. Returns what takes it
    /// back. Folders that are gone are left out, and new ones stay behind the others.
    pub fn apply(self, library: &mut Library) -> Result<Self, LibraryError> {
        let Some(structure) = library.structure() else { return Ok(self) };
        let is_there = |id: &i64| structure.folder(*id).is_some();
        let group = |id: i64| library.nfo(Some(id))?.get(Field::SortGroup).map(str::to_owned);
        let groups: Vec<_> = self.groups.into_iter().filter(|(id, _)| is_there(id)).collect();
        let row = library.cover_row(self.parent);
        let before = Self {
            parent: self.parent,
            order: structure.children(self.parent).map(|folder| folder.id).collect(),
            groups: groups.iter().map(|(id, _)| (*id, group(*id))).collect(),
            cover: row.group,
        };
        let mut after = structure.clone();
        after.reorder(self.parent, &self.order);
        if after != *structure {
            library.set_structure(after)?;
        }
        let row = CoverRow { group: self.cover, ..row };
        library.set_cover_rows(&[(self.parent, row)])?;
        for (id, group) in groups {
            let mut nfo = library.nfo(Some(id)).cloned().unwrap_or_default();
            match group {
                Some(group) => nfo.set(Field::SortGroup, &group),
                None => nfo.remove(Field::SortGroup),
            }
            library.set_nfo(Some(id), nfo);
        }
        Ok(before)
    }
}

impl Structure {
    /// Puts the folders inside `parent` in this order. Those that are not in it come
    /// last, in the order they have.
    pub fn reorder(&mut self, parent: Option<i64>, order: &[i64]) {
        let mut inside: Vec<i64> = self.children(parent).map(|folder| folder.id).collect();
        inside.sort_by_key(|id| order.iter().position(|o| o == id).unwrap_or(usize::MAX));
        self.set_order(parent, &inside);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::nfo_engine::Nfo;

    fn row(depth: usize, item: Item) -> Row {
        let name = format!("{item:?}");
        Row { depth, item, name, nfo: Nfo::default(), left_out: false, opens: false }
    }

    /// The kit with an image, 1 (with 3 and a sample inside), 2, and its images.
    fn rows() -> Vec<Row> {
        vec![
            row(0, Item::Folder(None)),
            row(1, Item::Cover(None)),
            row(1, Item::Folder(Some(1))),
            row(2, Item::Folder(Some(3))),
            row(3, Item::Sample(9)),
            row(1, Item::Folder(Some(2))),
            row(1, Item::Images("images".to_owned())),
        ]
    }

    #[test]
    fn rows_change_places_with_their_neighbours_only() {
        let rows = rows();
        let top = Siblings::of(&rows, 5).unwrap();
        assert_eq!(top, Siblings { parent: None, rows: vec![1, 2, 5] });
        assert_eq!(Siblings::of(&rows, 3).unwrap(), Siblings { parent: Some(1), rows: vec![3] });
        for at in [0, 4, 6, 99] {
            assert_eq!(Siblings::of(&rows, at), None);
        }
    }

    #[test]
    fn every_row_gets_a_number_of_its_own() {
        let rows = rows();
        let top = Siblings::of(&rows, 1).unwrap();
        let groups = |made: &Arrangement| -> Vec<(i64, i32)> {
            let number = |group: &Option<String>| group.as_ref().unwrap().parse().unwrap();
            made.groups.iter().map(|(id, group)| (*id, number(group))).collect()
        };
        let two = [Item::Folder(Some(2))];
        let made = top.moved(&rows, &two, 1).unwrap();
        assert_eq!((groups(&made), made.cover), (vec![(2, 2), (1, 1)], None));
        // Above the image, which then needs a number.
        let made = top.moved(&rows, &two, 0).unwrap();
        assert_eq!((groups(&made), made.cover), (vec![(2, 3), (1, 1)], Some(2)));
        // Next to itself is where it was.
        assert_eq!(top.moved(&rows, &two, 2), None);
        assert_eq!(top.moved(&rows, &two, 3), None);
        let both = [Item::Folder(Some(2)), Item::Cover(None)];
        let made = top.moved(&rows, &both, 3).unwrap();
        assert_eq!((groups(&made), made.cover), (vec![(1, 3), (2, 1)], Some(2)));
        assert_eq!(folder_groups(3, Some(2)), [4, 3, 1]);
        assert_eq!((top_group([]), top_group([-4, 3])), (1, 4));
        assert_eq!((cover_group(4, [3]), cover_group(1, [1])), (None, Some(1)));
    }

    #[test]
    fn old_numbers_keep_the_order_that_was_shown() {
        let folders = [("BASS", 3), ("808s", 2), ("Kick 10", 4), ("Kick 2", 4)];
        assert_eq!(turned_around(&folders, None), (vec![3, 4, 1, 2], None));
        assert_eq!(turned_around(&folders, Some(None)), (vec![3, 4, 1, 2], None));
        assert_eq!(turned_around(&folders[..2], Some(Some(4))), (vec![2, 3], Some(1)));
    }

    #[test]
    fn it_can_be_taken_back_after_folders_came_and_went() {
        let dir = tempfile::tempdir().unwrap();
        let mut library = Library::create(dir.path(), "Kit", &["Kicks".to_owned()]).unwrap();
        let mut kit = Structure::new("Kit".to_owned());
        let [a, b, c] = ["A", "B", "C"].map(|name| kit.add(None, name).unwrap());
        library.set_structure(kit).unwrap();
        library.set_nfo(Some(a), "Tip=x\nSortGroup=7".into());
        let items = [Item::Folder(Some(c)), Item::Cover(None), Item::Folder(Some(a))];
        let items: Vec<&Item> = items.iter().collect();
        let back = Arrangement::new(None, &items).apply(&mut library).unwrap();
        let order = |library: &Library| -> Vec<i64> {
            library.structure().unwrap().children(None).map(|folder| folder.id).collect()
        };
        assert_eq!(order(&library), [c, a, b]);
        assert_eq!(library.nfo(Some(a)).unwrap().text(), "Tip=x\nSortGroup=1\n");
        assert_eq!(library.cover_row(None).group, Some(2));

        let mut kit = library.structure().unwrap().clone();
        kit.remove(c);
        let d = kit.add(None, "D").unwrap();
        library.set_structure(kit).unwrap();
        let again = back.apply(&mut library).unwrap();
        assert_eq!(order(&library), [a, b, d]);
        assert_eq!(library.nfo(Some(a)).unwrap().text(), "Tip=x\nSortGroup=7\n");
        assert!(library.cover_row(None).is_default());
        again.apply(&mut library).unwrap();
        assert_eq!(library.cover_row(None).group, Some(2));
    }
}
