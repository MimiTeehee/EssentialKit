//! What FL Studio's browser will list for a kit, worked out from the same tree
//! that the export writes. Draws nothing.
//!
//! What FL Studio does is only partly known; `docs/nfo-format.md` says how well.
//! Each assumption has one place here or in `ui/nfo_preview.rs`.

use std::{cmp::Reverse, collections::BTreeSet};

use super::{
    export_engine::{Finding, Kit, KitFolder, sample_names},
    naming_engine::split_extension,
    nfo_engine::{Nfo, sort_key},
    query::natural_order,
};

/// How the browser is set to sort: View > Sort files by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Group,
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Item {
    /// A folder by its id, or the kit for `None`.
    Folder(Option<i64>),
    /// The small folder that has the image of a folder.
    Cover(Option<i64>),
    /// A folder that only holds images, by its path.
    Images(String),
    Sample(i64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub depth: usize,
    pub item: Item,
    pub name: String,
    pub nfo: Nfo,
    /// It holds no samples and the export leaves it out.
    pub left_out: bool,
    /// Whether something is inside.
    pub opens: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Listing {
    /// Everything in the kit, as if all folders were open.
    pub rows: Vec<Row>,
    /// Folders come in another order than in the project.
    pub reordered: bool,
    /// Folders that are left out because they are empty.
    pub left_out: usize,
}

/// Lists a kit. It has to be built with its empty folders, so that they can be
/// shown; `keeps_empty` says whether the export has them too. In a kit that has
/// no samples yet, no folder counts as left out.
pub fn list(kit: &Kit, sort: Sort, keeps_empty: bool) -> Listing {
    let mut images = BTreeSet::new();
    if !kit.hides_images {
        let folders = kit.images.iter().filter_map(|image| image.path.rsplit_once('/'));
        images.extend(folders.map(|(folder, _)| folder.to_owned()));
    }
    let keeps_empty = keeps_empty || !has_samples(&kit.root);
    let mut lister =
        Lister { kit, sort, keeps_empty, images, listing: Listing::default(), findings: vec![] };
    lister.folder(&kit.root, "", 0);
    lister.listing
}

struct Lister<'a> {
    kit: &'a Kit,
    sort: Sort,
    keeps_empty: bool,
    images: BTreeSet<String>,
    listing: Listing,
    /// Problems with names, which the Export Studio shows.
    findings: Vec<Finding>,
}

enum Inner<'a> {
    Folder(&'a KitFolder, Nfo),
    /// Name and path.
    Images(String, String),
}

impl Inner<'_> {
    fn name(&self) -> &str {
        match self {
            Self::Folder(folder, _) => &folder.name,
            Self::Images(name, _) => name,
        }
    }

    fn group(&self) -> (bool, Reverse<i32>) {
        match self {
            Self::Folder(_, nfo) => sort_key(Some(nfo)),
            Self::Images(..) => sort_key(None),
        }
    }
}

fn nfo_of(folder: &KitFolder) -> Nfo {
    folder.nfo.as_deref().map(Nfo::from_bytes).unwrap_or_default()
}

/// `Visible=False` hides a folder. Seen in FL Studio.
pub(super) fn is_hidden(nfo: &Nfo) -> bool {
    nfo.text().lines().filter_map(|line| line.split_once('=')).any(|(key, value)| {
        key.trim().eq_ignore_ascii_case("Visible") && value.trim().eq_ignore_ascii_case("False")
    })
}

fn has_samples(folder: &KitFolder) -> bool {
    !folder.samples.is_empty() || folder.folders.iter().any(has_samples)
}

impl Lister<'_> {
    /// `path` is inside the kit and ends with `/`, unless it is empty.
    fn folder(&mut self, folder: &KitFolder, path: &str, depth: usize) {
        let left_out = depth > 0 && !folder.cover && !self.keeps_empty && !has_samples(folder);
        self.listing.left_out += usize::from(left_out);
        let mut inside: Vec<Inner<'_>> =
            folder.folders.iter().map(|inner| Inner::Folder(inner, nfo_of(inner))).collect();
        inside.retain(|inner| !matches!(inner, Inner::Folder(_, nfo) if is_hidden(nfo)));
        let order = |inside: &[Inner<'_>]| -> Vec<String> {
            let folders =
                inside.iter().filter(|inner| matches!(inner, Inner::Folder(f, _) if !f.cover));
            folders.map(|inner| inner.name().to_owned()).collect()
        };
        let planned = order(&inside);
        for images in &self.images {
            if let Some(name) = images.strip_prefix(path)
                && !name.contains('/')
                && !inside.iter().any(|inner| inner.name().eq_ignore_ascii_case(name))
            {
                inside.push(Inner::Images(name.to_owned(), images.clone()));
            }
        }
        inside.sort_by(|a, b| {
            let names = natural_order(&a.name().to_lowercase(), &b.name().to_lowercase());
            match self.sort {
                Sort::Group => a.group().cmp(&b.group()).then(names),
                Sort::Name => names,
            }
        });
        self.listing.reordered |= order(&inside) != planned;

        self.listing.rows.push(Row {
            depth,
            item: if folder.cover { Item::Cover(folder.id) } else { Item::Folder(folder.id) },
            name: folder.name.clone(),
            nfo: nfo_of(folder),
            left_out,
            opens: !inside.is_empty() || !folder.samples.is_empty(),
        });
        for inner in inside {
            match inner {
                Inner::Folder(inner, _) => {
                    self.folder(inner, &format!("{path}{}/", inner.name), depth + 1);
                }
                Inner::Images(name, images) => self.listing.rows.push(Row {
                    depth: depth + 1,
                    item: Item::Images(images),
                    name,
                    nfo: Nfo::default(),
                    left_out: false,
                    opens: false,
                }),
            }
        }
        let names = sample_names(self.kit, folder, path, &mut self.findings);
        // The browser hides extensions unless it is told to show them.
        let names = names.iter().map(|name| split_extension(name).0.to_owned());
        let mut samples: Vec<_> = folder.samples.iter().map(|s| s.id).zip(names).collect();
        // A number that was added can change the order.
        samples.sort_by_cached_key(|(id, name)| (Natural(name.to_lowercase()), *id));
        self.listing.rows.extend(samples.into_iter().map(|(id, name)| Row {
            depth: depth + 1,
            item: Item::Sample(id),
            name,
            nfo: Nfo::default(),
            left_out: false,
            opens: false,
        }));
    }
}

#[derive(PartialEq, Eq)]
struct Natural(String);

impl Ord for Natural {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        natural_order(&self.0, &other.0).then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for Natural {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::export_engine::{KitImage, KitSample};

    fn folder(id: i64, name: &str, nfo: &str, samples: &[&str]) -> KitFolder {
        let samples = samples.iter().zip(id * 10..).map(|(name, id)| KitSample {
            id,
            source: name.into(),
            name: (*name).to_owned(),
            proposal: None,
            trim: None,
            or_whole: false,
        });
        KitFolder {
            id: Some(id),
            name: name.to_owned(),
            nfo: (!nfo.is_empty()).then(|| nfo.as_bytes().to_vec()),
            samples: samples.collect(),
            ..KitFolder::default()
        }
    }

    fn kit() -> Kit {
        let mut hats = folder(2, "Hats", "SortGroup=2", &[]);
        hats.folders.push(folder(3, "Open", "", &["b 10.wav", "b 2.wav"]));
        let kicks = folder(1, "Kicks", "SortGroup=1", &["a.wav", "a.wav"]);
        let folders = vec![kicks, hats, folder(4, "Empty", "", &[])];
        let root = KitFolder { name: "KIT".to_owned(), folders, ..KitFolder::default() };
        let image = |path: &str| KitImage { path: path.to_owned(), source: path.into(), cut: None };
        let images = vec![image("images/kicks.png"), image("Hats/images/open.png")];
        Kit { root, images, number_repeats: true, ..Kit::default() }
    }

    fn names(listing: &Listing) -> Vec<String> {
        let rows = listing.rows.iter();
        rows.map(|row| format!("{}{}", "-".repeat(row.depth), row.name)).collect()
    }

    #[test]
    fn folders_come_by_group_and_then_by_name() {
        let found = list(&kit(), Sort::Group, false);
        let wanted = [
            "KIT", "-Hats", "--images", "--Open", "---b 2", "---b 10", "-Kicks", "--a", "--a (2)",
            "-Empty", "-images",
        ];
        assert_eq!(names(&found), wanted);
        assert!(found.reordered);
        assert_eq!(found.left_out, 1);
        assert!(found.rows[9].left_out && !found.rows[9].opens);
        assert!(!found.rows[1].left_out, "a folder inside has samples");
        assert_eq!(list(&kit(), Sort::Group, true).left_out, 0);
        let mut bare = kit();
        bare.root.folders.clear();
        bare.root.folders.push(folder(4, "Empty", "", &[]));
        assert_eq!(list(&bare, Sort::Group, false).left_out, 0, "nothing is in the kit yet");

        let found = list(&kit(), Sort::Name, false);
        let top: Vec<_> = found.rows.iter().filter(|row| row.depth == 1).collect();
        let top: Vec<_> = top.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(top, ["Empty", "Hats", "images", "Kicks"]);
    }

    #[test]
    fn a_folder_can_be_hidden() {
        let mut kit = kit();
        kit.root.folders[1].nfo = Some(b"visible = false\r\n".to_vec());
        let found = names(&list(&kit, Sort::Group, true));
        assert_eq!(found, ["KIT", "-Kicks", "--a", "--a (2)", "-Empty", "-images"]);
    }

    #[test]
    fn an_order_that_stays_is_not_reported() {
        let mut kit = kit();
        for (index, folder) in kit.root.folders.iter_mut().enumerate() {
            folder.nfo = Some(format!("SortGroup={}", 9 - index).into_bytes());
        }
        assert!(!list(&kit, Sort::Group, false).reordered);
        assert!(list(&kit, Sort::Name, false).reordered);
    }
}
