//! How a folder shows its image: which part of it, and at what size.
//!
//! FL Studio seems to draw an image at its full size in pixels, so the size of
//! the exported file is the size on the screen. The project's copy of an image is
//! never changed. A [`Fit`] is what the user chose for one folder, and a [`Cut`]
//! is what comes out of it.

use serde::{Deserialize, Serialize};

use super::image_layout::Layout;

/// Images without a size of their own are made at most this high.
pub const HEIGHT: u32 = 160;
/// Longest side that can be asked for.
pub const MAX_SIDE: u32 = 4096;

/// A part of an image, in its own pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// What a drag in the crop window takes hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grip {
    /// The whole part.
    Inside,
    /// Edges, from -1 for left or top to 1 for right or bottom.
    Edges(i8, i8),
    /// Nothing. A new part starts at this pixel.
    New(u32, u32),
}

impl Crop {
    pub const fn whole([width, height]: [u32; 2]) -> Self {
        Self { x: 0, y: 0, width, height }
    }

    pub const fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    /// The same part, moved and made smaller until it is inside the image.
    pub fn inside(self, [width, height]: [u32; 2]) -> Self {
        let (width, height) = (width.max(1), height.max(1));
        let x = self.x.min(width - 1);
        let y = self.y.min(height - 1);
        Self {
            x,
            y,
            width: self.width.clamp(1, width - x),
            height: self.height.clamp(1, height - y),
        }
    }

    /// The part after a drag by this many pixels.
    pub fn dragged(self, grip: Grip, by: [i64; 2], image: [u32; 2]) -> Self {
        let along = |start: u32, length: u32, edge: Option<i8>, by: i64, image: u32| {
            let (start, end, image) =
                (i64::from(start), i64::from(start + length), i64::from(image));
            let (start, end) = match edge {
                None => {
                    let by = by.clamp(-start, (image - end).max(-start));
                    (start + by, end + by)
                }
                Some(-1) => ((start + by).clamp(0, end - 1), end),
                Some(1) => (start, (end + by).clamp(start + 1, image.max(start + 1))),
                Some(_) => (start, end),
            };
            (start as u32, (end - start) as u32)
        };
        let (horizontal, vertical) = match grip {
            Grip::Inside => (None, None),
            Grip::Edges(horizontal, vertical) => (Some(horizontal), Some(vertical)),
            Grip::New(x, y) => {
                let side = |by: i64| Some(if by < 0 { -1 } else { 1 });
                let point = Self { x, y, width: 1, height: 1 }.inside(image);
                return point.dragged_edges(side(by[0]), side(by[1]), by, image, along);
            }
        };
        self.inside(image).dragged_edges(horizontal, vertical, by, image, along)
    }

    fn dragged_edges(
        self,
        horizontal: Option<i8>,
        vertical: Option<i8>,
        by: [i64; 2],
        image: [u32; 2],
        along: impl Fn(u32, u32, Option<i8>, i64, u32) -> (u32, u32),
    ) -> Self {
        let (x, width) = along(self.x, self.width, horizontal, by[0], image[0]);
        let (y, height) = along(self.y, self.height, vertical, by[1], image[1]);
        Self { x, y, width, height }
    }

    /// The width that keeps the shape at this height.
    fn width_at(&self, height: u32) -> u32 {
        scaled(self.width, height, self.height)
    }

    fn height_at(&self, width: u32) -> u32 {
        scaled(self.height, width, self.width)
    }

    /// The size without the user's own: as it is, but not above `height`.
    fn natural(&self, height: Option<u32>) -> [u32; 2] {
        match height {
            Some(height) if height < self.height => [self.width_at(height), height.max(1)],
            _ => self.size(),
        }
    }
}

fn scaled(side: u32, to: u32, from: u32) -> u32 {
    let (side, to, from) = (u64::from(side), u64::from(to), u64::from(from.max(1)));
    ((side * to + from / 2) / from).clamp(1, u64::from(MAX_SIDE)) as u32
}

/// What the user chose for one folder. Nothing is chosen by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fit {
    /// Width and height in FL Studio. `None` follows the project.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,
    /// `None` is the whole image.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
}

impl Fit {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// What comes out for an image of this size. `height` is the project's limit.
    pub fn cut(&self, image: [u32; 2], height: Option<u32>) -> Cut {
        let crop = self.crop.unwrap_or(Crop::whole(image)).inside(image);
        let size = self.size.map(|size| size.map(|side| side.clamp(1, MAX_SIDE)));
        Cut { crop, size: size.unwrap_or_else(|| crop.natural(height)) }
    }

    /// The choice for another image in the same folder: as high as before, in
    /// the shape of the new one.
    pub fn for_other(&self, image: [u32; 2]) -> Self {
        let size = self.size.map(|[_, height]| [Crop::whole(image).width_at(height), height]);
        Self { size, crop: None }
    }
}

/// A part of an image and the size it gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cut {
    pub crop: Crop,
    pub size: [u32; 2],
}

impl Cut {
    /// Whether the result differs from an image of this size.
    pub fn changes(&self, image: [u32; 2]) -> bool {
        self.crop != Crop::whole(image) || self.size != image
    }
}

/// A [`Fit`] while it is being changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FitEditor {
    image: [u32; 2],
    height: Option<u32>,
    crop: Crop,
    size: [u32; 2],
    automatic: bool,
    locked: bool,
}

impl FitEditor {
    pub fn new(fit: Fit, image: [u32; 2], height: Option<u32>) -> Self {
        let Cut { crop, size } = fit.cut(image, height);
        // Off by a pixel is still the same shape.
        let locked = crop.width_at(size[1]).abs_diff(size[0]) <= 1
            || crop.height_at(size[0]).abs_diff(size[1]) <= 1;
        Self { image, height, crop, size, automatic: fit.size.is_none(), locked }
    }

    pub fn fit(&self) -> Fit {
        Fit {
            size: (!self.automatic).then_some(self.size),
            crop: (self.crop != Crop::whole(self.image)).then_some(self.crop),
        }
    }

    pub const fn cut(&self) -> Cut {
        Cut { crop: self.crop, size: self.size }
    }

    pub const fn image(&self) -> [u32; 2] {
        self.image
    }

    /// Whether both are for an image of the same size, in the same project.
    pub fn is_like(&self, other: &Self) -> bool {
        (self.image, self.height) == (other.image, other.height)
    }

    /// Whether the size follows the project.
    pub const fn is_automatic(&self) -> bool {
        self.automatic
    }

    pub const fn is_locked(&self) -> bool {
        self.locked
    }

    pub fn set_locked(&mut self, locked: bool) {
        self.locked = locked;
        if locked && !self.automatic {
            self.size[0] = self.crop.width_at(self.size[1]);
        }
    }

    pub fn set_width(&mut self, width: u32) {
        self.automatic = false;
        self.size[0] = width.clamp(1, MAX_SIDE);
        if self.locked {
            self.size[1] = self.crop.height_at(self.size[0]);
        }
    }

    pub fn set_height(&mut self, height: u32) {
        self.automatic = false;
        self.size[1] = height.clamp(1, MAX_SIDE);
        if self.locked {
            self.size[0] = self.crop.width_at(self.size[1]);
        }
    }

    pub fn set_automatic(&mut self) {
        self.automatic = true;
        self.locked = true;
        self.size = self.crop.natural(self.height);
    }

    /// The ready-made layout it has now, if it has one.
    pub fn layout(&self) -> Option<Layout> {
        Layout::of(self.fit(), self.image)
    }

    pub fn set_layout(&mut self, layout: Layout) {
        let fit = layout.fit(self.image, Some(self.crop));
        Cut { crop: self.crop, size: self.size } = fit.cut(self.image, self.height);
        self.automatic = false;
        self.locked = true;
    }

    /// Keeps the height, which is what counts in the browser.
    pub fn set_crop(&mut self, crop: Crop) {
        let before = self.crop;
        self.crop = crop.inside(self.image);
        if self.crop.size() == before.size() {
            // Only moved. Rounding must not change the size.
            return;
        }
        if self.automatic {
            self.size = self.crop.natural(self.height);
        } else if self.locked {
            self.size[0] = self.crop.width_at(self.size[1]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn crop(x: u32, y: u32, width: u32, height: u32) -> Crop {
        Crop { x, y, width, height }
    }

    #[test]
    fn images_are_only_made_smaller_by_themselves() {
        let size = |image, height| Fit::default().cut(image, height).size;
        assert_eq!(size([1000, 500], Some(160)), [320, 160]);
        assert_eq!(size([94, 21], Some(160)), [94, 21]);
        assert_eq!(size([1000, 500], None), [1000, 500]);
        assert_eq!(size([1, 8000], Some(160)), [1, 160]);
        assert!(!Fit::default().cut([94, 21], Some(160)).changes([94, 21]));
        // The user may ask for more.
        let fit = Fit { size: Some([200, 9000]), crop: None };
        assert_eq!(fit.cut([10, 10], Some(160)).size, [200, MAX_SIDE]);
    }

    #[test]
    fn a_part_stays_inside_the_image() {
        let image = [100, 50];
        assert_eq!(crop(90, 90, 40, 40).inside(image), crop(90, 49, 10, 1));
        let part = crop(10, 10, 20, 20);
        let edges = Grip::Edges;
        for (grip, by, expected) in [
            (Grip::Inside, [5, -3], crop(15, 7, 20, 20)),
            (Grip::Inside, [500, -500], crop(80, 0, 20, 20)),
            (edges(-1, 0), [5, 9], crop(15, 10, 15, 20)),
            (edges(-1, -1), [-500, 500], crop(0, 29, 30, 1)),
            (edges(1, 1), [500, 500], crop(10, 10, 90, 40)),
            (edges(1, 0), [-500, 0], crop(10, 10, 1, 20)),
            (Grip::New(40, 20), [10, 5], crop(40, 20, 11, 6)),
            (Grip::New(40, 20), [-10, -500], crop(30, 0, 11, 21)),
        ] {
            assert_eq!(part.dragged(grip, by, image), expected, "{grip:?} {by:?}");
        }
    }

    #[test]
    fn the_size_follows_the_crop() {
        let mut editor = FitEditor::new(Fit::default(), [400, 200], Some(160));
        assert!(editor.is_automatic() && editor.is_locked());
        assert_eq!(editor.cut().size, [320, 160]);
        editor.set_crop(crop(0, 0, 100, 100));
        assert_eq!(editor.cut().size, [100, 100]);
        assert_eq!(editor.fit(), Fit { size: None, crop: Some(crop(0, 0, 100, 100)) });
        editor.set_height(40);
        assert_eq!(editor.cut().size, [40, 40]);
        editor.set_crop(crop(0, 0, 200, 100));
        assert_eq!(editor.cut().size, [80, 40]);
        editor.set_locked(false);
        editor.set_width(200);
        assert_eq!(editor.cut().size, [200, 40]);
        let stretched = FitEditor::new(editor.fit(), [400, 200], Some(160));
        assert_eq!(stretched, editor);
        editor.set_locked(true);
        assert_eq!(editor.cut().size, [80, 40]);
        editor.set_crop(Crop::whole([400, 200]));
        editor.set_automatic();
        assert!(editor.fit().is_default());
    }

    #[test]
    fn a_layout_keeps_its_size_while_the_part_moves() {
        let mut editor = FitEditor::new(Fit::default(), [100, 90], Some(160));
        assert_eq!(editor.layout(), None);
        editor.set_layout(Layout::Banner);
        let part = editor.cut().crop;
        assert_eq!((part, editor.cut().size), (crop(0, 29, 100, 33), [300, 100]));
        editor.set_crop(part.dragged(Grip::Inside, [0, -40], [100, 90]));
        assert_eq!(editor.cut(), Cut { crop: crop(0, 0, 100, 33), size: [300, 100] });
        assert_eq!(editor.layout(), Some(Layout::Banner));
        editor.set_crop(crop(0, 0, 100, 80));
        assert_eq!(editor.layout(), None);
        editor.set_automatic();
        assert_eq!(editor.layout(), None);
    }

    #[test]
    fn another_image_keeps_the_height() {
        let fit = Fit { size: Some([90, 60]), crop: Some(crop(1, 1, 3, 2)) };
        assert_eq!(fit.for_other([100, 50]), Fit { size: Some([120, 60]), crop: None });
        assert!(Fit::default().for_other([100, 50]).is_default());
    }
}
