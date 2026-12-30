//! Ready-made shapes and sizes for the images in FL Studio's browser.
//!
//! FL Studio draws an image at its size in pixels, so a layout is that size. None
//! is wider than [`WIDTH`]: images of 300 pixels were seen whole in a browser of
//! about 430, where a folder inside a folder starts about 58 pixels in.

use super::image_fit::{Crop, Fit};

/// The widest image of a layout.
pub const WIDTH: u32 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// Nothing is cut off, and nothing is enlarged.
    Whole,
    Banner,
    Strip,
    Wide,
    Square,
    Poster,
    Badge,
}

impl Layout {
    pub const ALL: [Self; 7] = [
        Self::Banner,
        Self::Strip,
        Self::Wide,
        Self::Square,
        Self::Poster,
        Self::Badge,
        Self::Whole,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Whole => "Whole",
            Self::Banner => "Banner",
            Self::Strip => "Slim",
            Self::Wide => "Wide",
            Self::Square => "Square",
            Self::Poster => "Poster",
            Self::Badge => "Badge",
        }
    }

    pub const fn hint(self) -> &'static str {
        match self {
            Self::Whole => "Nothing is cut off. For logos and lettering.",
            Self::Banner => "A header for a kit or a folder. The safest one to start with.",
            Self::Strip => "About two rows high, so every folder can have one.",
            Self::Wide => "The shape of a video or a screenshot.",
            Self::Square => "The shape of cover art.",
            Self::Poster => "Taller than wide, for photos taken upright.",
            Self::Badge => "A small mark that leaves room for the list.",
        }
    }

    /// Width and height in FL Studio, the largest ones for [`Self::Whole`].
    pub const fn size(self) -> [u32; 2] {
        match self {
            Self::Whole => [WIDTH, 160],
            Self::Banner => [WIDTH, 100],
            Self::Strip => [WIDTH, 50],
            Self::Wide => [WIDTH, 169],
            Self::Square => [200, 200],
            Self::Poster => [160, 240],
            Self::Badge => [80, 80],
        }
    }

    /// How a folder shows an image of this size in this layout. It keeps the
    /// middle of the part that it showed before.
    pub fn fit(self, image: [u32; 2], before: Option<Crop>) -> Fit {
        let [width, height] = self.size();
        if self == Self::Whole {
            let [across, down] = image.map(|side| side.max(1));
            // As a share of the image: the tighter side decides.
            let (to, from) =
                if u64::from(width) * u64::from(down) <= u64::from(height) * u64::from(across) {
                    (width, across)
                } else {
                    (height, down)
                };
            let size = if to < from { image.map(|side| share(side, to, from)) } else { image };
            return Fit { size: Some(size), crop: None };
        }
        let [across, down] = self.part(image);
        let old = before.unwrap_or(Crop::whole(image)).inside(image);
        let start = |start: u32, length: u32, part: u32, image: u32| {
            (start + length / 2).saturating_sub(part / 2).min(image.saturating_sub(part))
        };
        let crop = Crop {
            x: start(old.x, old.width, across, image[0]),
            y: start(old.y, old.height, down, image[1]),
            width: across,
            height: down,
        };
        Fit { size: Some([width, height]), crop: (crop != Crop::whole(image)).then_some(crop) }
    }

    /// The largest part of an image that has the shape of this layout.
    fn part(self, image: [u32; 2]) -> [u32; 2] {
        let [width, height] = self.size();
        let [across, down] = image.map(|side| side.max(1));
        if u64::from(across) * u64::from(height) > u64::from(down) * u64::from(width) {
            [share(down, width, height).min(across), down]
        } else {
            [across, share(across, height, width).min(down)]
        }
    }

    /// The layout that a folder's image has now, also when another part of the
    /// image was moved into it.
    pub fn of(fit: Fit, image: [u32; 2]) -> Option<Self> {
        let size = fit.size?;
        let crop = fit.crop.unwrap_or(Crop::whole(image)).inside(image);
        Self::ALL.into_iter().find(|&layout| match layout {
            Self::Whole => fit == layout.fit(image, None),
            _ => {
                let [width, height] = layout.size();
                // A pixel off comes from rounding.
                let same_shape = share(crop.height, width, height).abs_diff(crop.width) <= 1
                    || share(crop.width, height, width).abs_diff(crop.height) <= 1;
                size == [width, height] && same_shape
            }
        })
    }

    /// For the project file.
    pub const fn key(self) -> &'static str {
        match self {
            Self::Whole => "whole",
            Self::Banner => "banner",
            Self::Strip => "strip",
            Self::Wide => "wide",
            Self::Square => "square",
            Self::Poster => "poster",
            Self::Badge => "badge",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|layout| layout.key() == key)
    }
}

fn share(side: u32, to: u32, from: u32) -> u32 {
    let (side, to, from) = (u64::from(side), u64::from(to), u64::from(from.max(1)));
    ((side * to + from / 2) / from).clamp(1, u64::from(u32::MAX)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGES: [[u32; 2]; 8] =
        [[1000, 1000], [1920, 1080], [600, 2000], [94, 21], [300, 100], [7, 5], [1, 1], [8000, 3]];

    #[test]
    fn every_layout_fits_the_browser_and_is_recognized() {
        for layout in Layout::ALL {
            assert!(layout.size()[0] <= WIDTH);
            assert_eq!(Layout::from_key(layout.key()), Some(layout));
            for image in IMAGES {
                let fit = layout.fit(image, None);
                let cut = fit.cut(image, None);
                assert_eq!(cut.crop, cut.crop.inside(image), "{layout:?} {image:?}");
                assert!(cut.size[0] <= WIDTH && cut.size[1] <= 240, "{layout:?} {image:?}");
                let found = Layout::of(fit, image).unwrap();
                assert_eq!(found.fit(image, fit.crop), fit, "{layout:?} {image:?}");
            }
        }
        assert_eq!(Layout::of(Fit::default(), [300, 100]), None);
    }

    #[test]
    fn the_middle_of_the_image_is_shown() {
        let fit = Layout::Banner.fit([900, 900], None);
        assert_eq!(fit.size, Some([300, 100]));
        assert_eq!(fit.crop, Some(Crop { x: 0, y: 300, width: 900, height: 300 }));
        // The part that was chosen stays in the middle, up to the edge.
        let top = Crop { x: 0, y: 0, width: 900, height: 300 };
        let square = Layout::Square.fit([900, 1200], Some(top));
        assert_eq!(square.crop, Some(Crop { x: 0, y: 0, width: 900, height: 900 }));
        assert_eq!(Layout::Banner.fit([1200, 400], None).crop, None);
    }

    #[test]
    fn a_layout_stays_when_the_part_is_moved() {
        let moved = Crop { x: 0, y: 17, width: 900, height: 300 };
        let fit = Fit { size: Some([300, 100]), crop: Some(moved) };
        assert_eq!(Layout::of(fit, [900, 900]), Some(Layout::Banner));
        let bent = Fit { crop: Some(Crop { height: 400, ..moved }), ..fit };
        assert_eq!(Layout::of(bent, [900, 900]), None);
    }

    #[test]
    fn a_whole_image_is_never_cut_or_enlarged() {
        let size = |image| {
            let fit = Layout::Whole.fit(image, None);
            assert_eq!(fit.crop, None);
            fit.size.unwrap()
        };
        assert_eq!(size([1000, 500]), [300, 150]);
        assert_eq!(size([500, 1000]), [80, 160]);
        assert_eq!(size([64, 32]), [64, 32]);
    }
}
