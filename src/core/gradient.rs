//! Gradients for the folders of a kit.
//!
//! An `.nfo` file has room for one `Color`, so one folder name can't fade from
//! one color to another in FL Studio. A gradient is therefore spread over several
//! folders, each a step further along, or drawn as a small image for one folder.

use image::{Rgba, RgbaImage};

use super::{
    folder_engine::Structure,
    nfo_engine::{Color, Nfo, sort_key},
    query::natural_order,
};

/// Size in pixels of the image. FL Studio's browser is narrow, and seems to draw
/// images at the size they have.
pub const BAR: (u32, u32) = (160, 18);
/// Names of images made here start with this.
const BAR_NAME: &str = "gradient ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gradient {
    pub start: Color,
    pub end: Color,
}

impl Gradient {
    pub const fn new(start: Color, end: Color) -> Self {
        Self { start, end }
    }

    pub const fn reversed(self) -> Self {
        Self { start: self.end, end: self.start }
    }

    /// The color at a place from 0 to 1. Mixed in OKLab, so that the middle is
    /// not darker or grayer than the ends make you expect.
    pub fn at(self, place: f32) -> Color {
        let place = place.clamp(0.0, 1.0);
        let (a, b) = (to_oklab(self.start), to_oklab(self.end));
        from_oklab(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * place))
    }

    /// One color for each of `count` folders. The first and last are the ends.
    pub fn steps(self, count: usize) -> Vec<Color> {
        let last = count.saturating_sub(1).max(1) as f32;
        (0..count).map(|step| self.at(step as f32 / last)).collect()
    }

    /// File name of the image, which tells the colors.
    pub fn bar_name(self) -> String {
        let hex = |color: Color| color.to_hex().trim_start_matches('#').to_owned();
        format!("{BAR_NAME}{} {}.png", hex(self.start), hex(self.end))
    }

    /// A bar with round ends that fades from left to right.
    pub fn bar(self) -> RgbaImage {
        let (width, height) = BAR;
        let radius = height as f32 / 2.0;
        let columns = self.steps(width as usize);
        RgbaImage::from_fn(width, height, |x, y| {
            let Color { red, green, blue } = columns[x as usize];
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let middle = px.clamp(radius, width as f32 - radius);
            let distance = (px - middle).hypot(py - radius);
            let cover = (radius - distance + 0.5).clamp(0.0, 1.0);
            Rgba([red, green, blue, (cover * 255.0).round() as u8])
        })
    }
}

/// Whether an image of a project was made by [`Gradient::bar`].
pub fn is_bar(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(BAR_NAME).and_then(|rest| rest.strip_suffix(".png")) else {
        return false;
    };
    let parts: Vec<&str> = rest.split(' ').collect();
    parts.len() == 2 && parts.iter().all(|part| part.len() == 6 && Color::from_hex(part).is_some())
}

/// Every folder with its depth, from top to bottom as FL Studio's browser shows
/// them when it sorts by group.
pub fn browser_order<'a>(
    kit: &Structure,
    nfo: impl Fn(i64) -> Option<&'a Nfo>,
) -> Vec<(usize, i64)> {
    let inside = |parent| {
        let mut folders: Vec<_> = kit.children(parent).collect();
        folders.sort_by(|a, b| {
            let groups = sort_key(nfo(a.id)).cmp(&sort_key(nfo(b.id)));
            groups.then_with(|| natural_order(&a.name.to_lowercase(), &b.name.to_lowercase()))
        });
        folders.into_iter().rev().map(|folder| folder.id).collect::<Vec<_>>()
    };
    let mut found = Vec::new();
    let mut waiting: Vec<(usize, i64)> = inside(None).into_iter().map(|id| (0, id)).collect();
    while let Some((depth, id)) = waiting.pop() {
        found.push((depth, id));
        waiting.extend(inside(Some(id)).into_iter().map(|id| (depth + 1, id)));
    }
    found
}

fn to_oklab(color: Color) -> [f32; 3] {
    let linear = |value: u8| {
        let value = f32::from(value) / 255.0;
        if value <= 0.040_45 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
    };
    let [r, g, b] = [color.red, color.green, color.blue].map(linear);
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn from_oklab([light, a, b]: [f32; 3]) -> Color {
    let l = (light + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (light - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (light - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let byte = |value: f32| {
        let value = value.clamp(0.0, 1.0);
        let value = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (value * 255.0).round() as u8
    };
    Color::new(
        byte(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        byte(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s),
        byte(-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PINK: Color = Color::new(0xFF, 0x4F, 0xA3);
    const BLUE: Color = Color::new(0x4C, 0x74, 0xF0);

    #[test]
    fn colors_survive_the_way_there_and_back() {
        for red in (0..=255).step_by(15) {
            for green in (0..=255).step_by(15) {
                for blue in (0..=255).step_by(15) {
                    let color = Color::new(red, green, blue);
                    assert_eq!(from_oklab(to_oklab(color)), color);
                }
            }
        }
    }

    #[test]
    fn steps_go_from_one_end_to_the_other() {
        let gradient = Gradient::new(PINK, BLUE);
        assert_eq!(gradient.steps(0), []);
        assert_eq!(gradient.steps(1), [PINK]);
        assert_eq!(gradient.steps(2), [PINK, BLUE]);
        let steps = gradient.steps(9);
        assert_eq!((steps[0], steps[8]), (PINK, BLUE));
        assert!(steps.windows(2).all(|pair| pair[0].red > pair[1].red), "{steps:?}");
        let mut back = gradient.reversed().steps(9);
        back.reverse();
        assert_eq!(back, steps);
    }

    #[test]
    fn the_bar_fades_and_has_round_ends() {
        let gradient = Gradient::new(PINK, BLUE);
        let bar = gradient.bar();
        assert_eq!(bar.dimensions(), BAR);
        assert_eq!(bar.get_pixel(0, 0)[3], 0, "the corner is clear");
        let (left, right) = (bar.get_pixel(0, 9), bar.get_pixel(BAR.0 - 1, 9));
        assert_eq!(left.0[..3], [0xFF, 0x4F, 0xA3]);
        assert_eq!(right.0[..3], [0x4C, 0x74, 0xF0]);
        assert!(left[3] > 200);
        assert_eq!(gradient.bar_name(), "gradient FF4FA3 4C74F0.png");
        assert!(is_bar(&gradient.bar_name()));
        for other in ["gradient.png", "gradient sky.png", "gradient my photo.png", "kicks.png"] {
            assert!(!is_bar(other), "{other}");
        }
    }

    #[test]
    fn folders_come_in_the_order_of_the_browser() {
        let mut kit = Structure::new("Kit".to_owned());
        let snares = kit.add(None, "Snares").unwrap();
        let hats = kit.add(None, "Hats").unwrap();
        let ten = kit.add(Some(hats), "Hat 10").unwrap();
        let two = kit.add(Some(hats), "Hat 2").unwrap();
        let last = kit.add(None, "Zaps").unwrap();
        let first = Nfo::from("SortGroup=1");
        let order = browser_order(&kit, |id| (id == last).then_some(&first));
        assert_eq!(order, [(0, last), (0, hats), (1, two), (1, ten), (0, snares)]);
    }
}
