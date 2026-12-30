//! FL Studio `.nfo` files, which set how a folder looks in its browser.
//!
//! An [`Nfo`] is the text of the file. Fields are read from the text and written
//! into it, so the form and the raw editor can't disagree, and lines RUMBLE does
//! not know stay as they are.
//!
//! Image-Line documents only `SortGroup`. What is known about the rest, and how
//! well, is in `docs/nfo-format.md`.

use std::cmp::Reverse;

use std::fmt;

use serde::{Deserialize, Serialize};

pub const EXTENSION: &str = "nfo";
/// Larger files are not folder settings.
pub const MAX_BYTES: u64 = 64 * 1024;
/// In a template's tooltip, stands for the name of the folder.
const FOLDER: &str = "{folder}";
const FOLDER_UPPER: &str = "{FOLDER}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Field {
    Color,
    IconIndex,
    HeightOfs,
    SortGroup,
    Tip,
    Bitmap,
}

impl Field {
    /// In the order that new files use.
    pub const ALL: [Self; 6] =
        [Self::Color, Self::IconIndex, Self::HeightOfs, Self::SortGroup, Self::Tip, Self::Bitmap];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Color => "Color",
            Self::IconIndex => "IconIndex",
            Self::HeightOfs => "HeightOfs",
            Self::SortGroup => "SortGroup",
            Self::Tip => "Tip",
            Self::Bitmap => "Bitmap",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|field| field.key().eq_ignore_ascii_case(key.trim()))
    }

    const fn is_number(self) -> bool {
        matches!(self, Self::IconIndex | Self::HeightOfs | Self::SortGroup)
    }
}

/// A color as people know it. The file has blue first: `$BBGGRR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Color {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
}

impl Color {
    pub const fn new(red: u8, green: u8, blue: u8) -> Self {
        Self { red, green, blue }
    }

    /// Reads the value of a `Color=` line. A fourth, leading byte is allowed.
    pub fn from_nfo(value: &str) -> Option<Self> {
        let [_, blue, green, red] = nfo_number(value)?.to_be_bytes();
        Some(Self { red, green, blue })
    }

    pub fn to_nfo(self) -> String {
        format!("${:02X}{:02X}{:02X}", self.blue, self.green, self.red)
    }

    /// Reads `#RRGGBB`, `RRGGBB` or `#RGB`, as used everywhere else.
    pub fn from_hex(text: &str) -> Option<Self> {
        let digits = text.trim().trim_start_matches('#');
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let long: String = match digits.len() {
            3 => digits.chars().flat_map(|digit| [digit, digit]).collect(),
            6 => digits.to_owned(),
            _ => return None,
        };
        let [_, red, green, blue] = u32::from_str_radix(&long, 16).ok()?.to_be_bytes();
        Some(Self { red, green, blue })
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.red, self.green, self.blue)
    }
}

/// `$` and six or eight hexadecimal digits.
fn nfo_number(value: &str) -> Option<u32> {
    let digits = value.trim().strip_prefix('$')?;
    let valid = matches!(digits.len(), 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| u32::from_str_radix(digits, 16).ok()).flatten()
}

/// The text of one file, with `\n` between lines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Nfo {
    text: String,
}

impl From<String> for Nfo {
    fn from(text: String) -> Self {
        let text =
            if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text };
        Self { text }
    }
}

impl From<&str> for Nfo {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

impl From<Nfo> for String {
    fn from(nfo: Nfo) -> Self {
        nfo.text
    }
}

/// Key and value of a line, or `None` when it is not a setting.
fn split(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    (!key.trim().is_empty()).then_some((key, value))
}

fn field_of(line: &str) -> Option<Field> {
    split(line).and_then(|(key, _)| Field::from_key(key))
}

impl Nfo {
    /// Reads a file in any of the encodings that Windows programs write.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let wide = |bytes: &[u8], unit: fn([u8; 2]) -> u16| {
            let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|&pair| unit(pair)).collect();
            String::from_utf16_lossy(&units)
        };
        let text = match bytes {
            [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
            [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
            [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
            _ => match std::str::from_utf8(bytes) {
                Ok(text) => text.to_owned(),
                Err(_) => bytes.iter().map(|&byte| from_windows_1252(byte)).collect(),
            },
        };
        text.into()
    }

    /// The file as it is written: Windows line ends, and UTF-8.
    pub fn to_file_text(&self) -> String {
        let mut text = self.text.trim_end_matches('\n').replace('\n', "\r\n");
        if !text.is_empty() {
            text.push_str("\r\n");
        }
        text
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether there is nothing to write.
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    /// The value of a field. If it is there twice, the first one counts.
    pub fn get(&self, field: Field) -> Option<&str> {
        self.text.lines().find_map(|line| {
            let (key, value) = split(line)?;
            (Field::from_key(key) == Some(field)).then_some(value)
        })
    }

    pub fn number(&self, field: Field) -> Option<i32> {
        self.get(field)?.trim().parse().ok()
    }

    pub fn color(&self) -> Option<Color> {
        Color::from_nfo(self.get(Field::Color)?)
    }

    /// Sets a color. An extra leading byte in the file is kept.
    pub fn set_color(&mut self, color: Color) {
        let old = self.get(Field::Color).map(str::trim).filter(|old| nfo_number(old).is_some());
        let extra = old.filter(|old| old.len() == 9).map(|old| old[1..3].to_owned());
        let value = match extra {
            Some(extra) => format!("${extra}{}", &color.to_nfo()[1..]),
            None => color.to_nfo(),
        };
        self.set(Field::Color, &value);
    }

    /// Changes the line of a field, or adds one. Every other line stays.
    pub fn set(&mut self, field: Field, value: &str) {
        let value: String = value.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let mut lines: Vec<String> = self.text.lines().map(str::to_owned).collect();
        if let Some(line) = lines.iter_mut().find(|line| field_of(line) == Some(field)) {
            let key = split(line).map_or(field.key(), |(key, _)| key);
            *line = format!("{key}={value}");
        } else {
            let place = |field| Field::ALL.iter().position(|other| *other == field);
            // After the last field that belongs before it, else before the first other.
            let after =
                lines.iter().rposition(|l| field_of(l).is_some_and(|f| place(f) < place(field)));
            let before = lines.iter().position(|line| field_of(line).is_some());
            let at = after.map(|at| at + 1).or(before).unwrap_or(lines.len());
            lines.insert(at, format!("{}={value}", field.key()));
        }
        self.join(&lines);
    }

    /// Removes a field, also when it is there more than once.
    pub fn remove(&mut self, field: Field) {
        let lines: Vec<String> = self
            .text
            .lines()
            .filter(|line| field_of(line) != Some(field))
            .map(str::to_owned)
            .collect();
        self.join(&lines);
    }

    fn join(&mut self, lines: &[String]) {
        self.text = lines.join("\n");
        if !self.text.is_empty() {
            self.text.push('\n');
        }
    }

    /// The text with the path of the folder's image, if it has one.
    pub fn with_bitmap(&self, bitmap: Option<&str>) -> Self {
        let mut nfo = self.clone();
        if let Some(bitmap) = bitmap
            && nfo.get(Field::Bitmap) != Some(bitmap)
        {
            nfo.set(Field::Bitmap, bitmap);
        }
        nfo
    }

    /// What to store: without the image path, when the project has it already.
    pub fn without_bitmap(mut self, bitmap: Option<&str>) -> Self {
        if bitmap.is_some() && self.get(Field::Bitmap).map(str::trim) == bitmap {
            self.remove(Field::Bitmap);
        }
        self
    }

    /// Settings that fit any folder: without the image, and optionally with a
    /// stand-in where the tooltip has the folder's name.
    pub fn to_template(&self, folder: Option<&str>) -> Self {
        let mut nfo = self.clone();
        nfo.remove(Field::Bitmap);
        let tip = nfo.get(Field::Tip).map(str::to_owned);
        if let (Some(folder), Some(tip)) = (folder.filter(|name| !name.is_empty()), tip) {
            let upper = folder.to_uppercase();
            let general = if tip.contains(folder) {
                tip.replace(folder, FOLDER)
            } else {
                tip.replace(&upper, FOLDER_UPPER)
            };
            if general != tip {
                nfo.set(Field::Tip, &general);
            }
        }
        nfo
    }

    /// Whether `to_template` would find the folder's name in the tooltip.
    pub fn tip_names(&self, folder: &str) -> bool {
        let tip = self.get(Field::Tip).unwrap_or_default();
        !folder.is_empty() && (tip.contains(folder) || tip.contains(&folder.to_uppercase()))
    }

    /// Takes over every setting of a template. What the template does not
    /// mention stays, and so does the image.
    pub fn apply(&mut self, template: &Self, folder: &str) {
        let mut added = Vec::new();
        for line in template.text.lines() {
            match (field_of(line), split(line)) {
                (Some(Field::Bitmap), _) => {}
                (Some(Field::Tip), Some((_, tip))) => {
                    let upper = folder.to_uppercase();
                    let tip = tip.replace(FOLDER, folder).replace(FOLDER_UPPER, &upper);
                    self.set(Field::Tip, &tip);
                }
                (Some(field), Some((_, value))) => self.set(field, value),
                (_, Some((key, _))) => {
                    let same = |other: &str| {
                        split(other).is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key.trim()))
                    };
                    let mut lines: Vec<String> = self.text.lines().map(str::to_owned).collect();
                    match lines.iter_mut().find(|other| same(other)) {
                        Some(other) => line.clone_into(other),
                        None => added.push(line),
                    }
                    self.join(&lines);
                }
                _ if line.trim().is_empty() || self.text.lines().any(|other| other == line) => {}
                _ => added.push(line),
            }
        }
        if !added.is_empty() {
            let lines: Vec<String> = self.text.lines().chain(added).map(str::to_owned).collect();
            self.join(&lines);
        }
    }
}

/// Settings saved for use in any folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NfoTemplate {
    pub text: Nfo,
}

/// Bytes 0x80 to 0x9F differ from Unicode in the old Windows encoding.
fn from_windows_1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8D}', 'Ž',
        '\u{8F}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9D}',
        'ž', 'Ÿ',
    ];
    match byte {
        0x80..=0x9F => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// Name of the file for a folder. It belongs next to the folder, not inside.
pub fn file_name(folder: &str) -> String {
    format!("{folder}.{EXTENSION}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Good to know. Nothing has to change.
    Note,
    /// FL Studio may not do what the line asks for.
    Warning,
    /// The setting can't work.
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub level: Level,
    /// Counted from 1.
    pub line: Option<usize>,
    pub text: String,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "Line {line}: {}", self.text),
            None => f.write_str(&self.text),
        }
    }
}

/// The image that will be exported for a folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Image<'a> {
    /// What the `Bitmap=` line has to say.
    pub bitmap: &'a str,
    /// Whether the file is there to be copied.
    pub exists: bool,
}

/// Finds everything in a file that may not work, worst first.
pub fn check(nfo: &Nfo, image: Option<Image<'_>>) -> Vec<Issue> {
    let mut issues = Vec::new();
    let mut seen = Vec::new();
    for (index, line) in nfo.text.lines().enumerate() {
        let mut add = |level, text: String| {
            issues.push(Issue { level, line: Some(index + 1), text });
        };
        let line = line.trim();
        // Some kits put a line of dashes under the settings.
        if line.is_empty() || line.chars().all(|c| "-=_*#".contains(c)) {
            continue;
        }
        let Some((key, value)) = split(line) else {
            add(
                Level::Warning,
                format!("“{line}” is not a setting. Settings look like Name=value."),
            );
            continue;
        };
        let Some(field) = Field::from_key(key) else {
            let key = key.trim();
            add(Level::Note, format!("RUMBLE doesn't know “{key}”. The line is kept as it is."));
            continue;
        };
        let name = field.key();
        if seen.contains(&field) {
            add(
                Level::Warning,
                format!("{name} is set more than once. RUMBLE uses the first one."),
            );
            continue;
        }
        seen.push(field);
        if value.trim().is_empty() {
            add(Level::Warning, format!("{name} has no value."));
            continue;
        }
        match field {
            Field::Color if Color::from_nfo(value).is_none() => add(
                Level::Error,
                format!("“{}” is not a color. Colors look like $EE4710.", value.trim()),
            ),
            _ if field.is_number() && value.trim().parse::<i32>().is_err() => {
                add(Level::Error, format!("{name} has to be a whole number, not “{}”.", value.trim()));
            }
            Field::Bitmap => {
                if let Some((level, text)) = bitmap_problem(value.trim(), image) {
                    add(level, text);
                }
            }
            Field::Tip if !value.is_ascii() => add(
                Level::Note,
                "The tooltip has letters outside plain English. Check in FL Studio that they show correctly."
                    .to_owned(),
            ),
            _ => {}
        }
    }
    if let Some(image) = image
        && !seen.contains(&Field::Bitmap)
    {
        let text =
            format!("The folder has an image, but there is no Bitmap={} line.", image.bitmap);
        issues.push(Issue { level: Level::Warning, line: None, text });
    }
    issues.sort_by_key(|issue| (std::cmp::Reverse(issue.level), issue.line));
    issues
}

fn bitmap_problem(path: &str, image: Option<Image<'_>>) -> Option<(Level, String)> {
    let absolute = path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':');
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    let lower = path.to_lowercase();
    if absolute {
        return Some((
            Level::Error,
            "The image path only works on this computer. Use a path inside the kit, like images/hats.png."
                .to_owned(),
        ));
    }
    if parts
        .iter()
        .any(|part| part.is_empty() || part.contains(['<', '>', ':', '"', '|', '?', '*']))
    {
        return Some((Level::Error, format!("“{path}” is not a path that Windows can open.")));
    }
    if ![".png", ".jpg", ".jpeg"].iter().any(|extension| lower.ends_with(extension)) {
        return Some((Level::Warning, "The image is not a PNG or JPG file.".to_owned()));
    }
    let same = |other: &str| other.replace('\\', "/").to_lowercase() == lower.replace('\\', "/");
    match image {
        Some(image) if !same(image.bitmap) => Some((
            Level::Warning,
            format!("The folder's image will be exported as {}, not as {path}.", image.bitmap),
        )),
        Some(image) if !image.exists => {
            Some((Level::Error, format!("The image file for {path} is missing.")))
        }
        Some(_) => None,
        None => Some((
            Level::Warning,
            format!("The folder has no image in this project, so {path} will not be there."),
        )),
    }
}

/// Order in FL Studio's browser when it sorts by group: the highest group first,
/// 1 as the last one, then everything without a group. Seen in FL Studio.
pub fn sort_key(nfo: Option<&Nfo>) -> (bool, Reverse<i32>) {
    let group = nfo.and_then(|nfo| nfo.number(Field::SortGroup));
    (group.is_none(), Reverse(group.unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = "Color=$1047EE\nIconIndex=774\nHeightOfs=5\nSortGroup=3\nTip=danmade | HATS\nBitmap=images/hats.png\n";
    const IMAGE: Image<'_> = Image { bitmap: "images/hats.png", exists: true };

    fn texts(nfo: &Nfo, image: Option<Image<'_>>) -> Vec<(Level, String)> {
        check(nfo, image).into_iter().map(|issue| (issue.level, issue.to_string())).collect()
    }

    #[test]
    fn the_example_is_read() {
        let nfo = Nfo::from(EXAMPLE);
        assert_eq!(nfo.color(), Some(Color::new(0xEE, 0x47, 0x10)));
        assert_eq!(nfo.number(Field::IconIndex), Some(774));
        assert_eq!(nfo.number(Field::HeightOfs), Some(5));
        assert_eq!(nfo.number(Field::SortGroup), Some(3));
        assert_eq!(nfo.get(Field::Tip), Some("danmade | HATS"));
        assert_eq!(nfo.get(Field::Bitmap), Some("images/hats.png"));
        assert_eq!(check(&nfo, Some(IMAGE)), []);
        assert_eq!(nfo.to_file_text(), EXAMPLE.replace('\n', "\r\n"));
    }

    #[test]
    fn fields_can_be_built_in_any_order() {
        let mut nfo = Nfo::default();
        nfo.set(Field::Bitmap, "images/hats.png");
        nfo.set(Field::Tip, "danmade | HATS");
        nfo.set(Field::IconIndex, "774");
        nfo.set(Field::SortGroup, "3");
        nfo.set_color(Color::new(0xEE, 0x47, 0x10));
        nfo.set(Field::HeightOfs, "5");
        assert_eq!(nfo.text(), EXAMPLE);
        for field in Field::ALL {
            nfo.remove(field);
        }
        assert!(nfo.is_blank());
        assert_eq!(nfo.to_file_text(), "");
    }

    #[test]
    fn unknown_lines_survive_every_change() {
        let text = "; mine\n\ncolor = $FF102030\nVisible=True\nTip=a=b\nicon\nSortGroup=1\n-----";
        let mut nfo = Nfo::from(text);
        nfo.set_color(Color::new(1, 2, 3));
        nfo.set(Field::Tip, "x\ny");
        nfo.set(Field::IconIndex, "-101");
        nfo.remove(Field::SortGroup);
        assert_eq!(
            nfo.text(),
            "; mine\n\ncolor =$FF030201\nIconIndex=-101\nVisible=True\nTip=x y\nicon\n-----\n"
        );
    }

    #[test]
    fn colors_are_converted_both_ways() {
        for (hex, file) in [("#FF4FA3", "$A34FFF"), ("#000001", "$010000"), ("#FFFFFF", "$FFFFFF")]
        {
            let color = Color::from_hex(hex).unwrap();
            assert_eq!(color.to_nfo(), file);
            assert_eq!(Color::from_nfo(file), Some(color));
            assert_eq!(color.to_hex(), hex);
        }
        assert_eq!(Color::from_hex("f80"), Some(Color::new(0xFF, 0x88, 0)));
        for bad in ["", "#12", "#GG0000", "é12", "+12345"] {
            assert_eq!(Color::from_hex(bad), None, "{bad}");
        }
        for bad in ["", "FFFFFF", "#FFFFFF", "$FFF", "$GGGGGG", "$+12345", "$1234567"] {
            assert_eq!(Color::from_nfo(bad), None, "{bad}");
        }
    }

    #[test]
    fn files_are_read_in_every_encoding() {
        let text = "Tip=Früh – 1\r\n";
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        let bom = [b"\xEF\xBB\xBF", text.as_bytes()].concat();
        for bytes in [text.as_bytes(), &bom, &utf16, b"Tip=Fr\xFCh \x96 1\r\n"] {
            assert_eq!(Nfo::from_bytes(bytes).text(), "Tip=Früh – 1\n");
        }
        assert_eq!(Nfo::from("a=1\rb=2").text(), "a=1\nb=2");
    }

    #[test]
    fn problems_are_found() {
        let nfo =
            Nfo::from("Color=#FF0000\nIconIndex=7.5\nTip=\nHello\nVisible=True\nTip=é\n---\n");
        let found = texts(&nfo, Some(Image { exists: false, ..IMAGE }));
        let levels: Vec<Level> = found.iter().map(|(level, _)| *level).collect();
        use Level::{Error, Note, Warning};
        assert_eq!(levels, [Error, Error, Warning, Warning, Warning, Warning, Note], "{found:#?}");
        assert!(found[0].1.starts_with("Line 1: “#FF0000” is not a color"));
        assert!(found[2].1.contains("Bitmap=images/hats.png"));
        for (path, image, wanted) in [
            ("C:\\a.png", None, "only works on this computer"),
            ("/a.png", None, "only works on this computer"),
            ("images//a.png", None, "not a path"),
            ("images/a?.png", None, "not a path"),
            ("images/a.bmp", None, "not a PNG"),
            ("images/a.png", None, "no image in this project"),
            ("images/a.png", Some(IMAGE), "exported as images/hats.png"),
            ("Images\\HATS.png", Some(Image { exists: false, ..IMAGE }), "is missing"),
        ] {
            let found = texts(&Nfo::from(format!("Bitmap={path}")), image);
            assert!(found.len() == 1 && found[0].1.contains(wanted), "{path}: {found:?}");
        }
        assert_eq!(texts(&Nfo::from("Bitmap=Images\\Hats.PNG"), Some(IMAGE)), []);
    }

    #[test]
    fn templates_fit_other_folders() {
        let mut hats = Nfo::from(EXAMPLE);
        hats.set(Field::Tip, "me | HI-HATS");
        assert!(hats.tip_names("Hi-Hats"));
        let template = hats.to_template(Some("Hi-Hats"));
        assert_eq!(template.get(Field::Bitmap), None);
        assert_eq!(template.get(Field::Tip), Some("me | {FOLDER}"));
        assert_eq!(hats.to_template(None).get(Field::Tip), Some("me | HI-HATS"));

        let mut kicks = Nfo::from("Mine=1\nVISIBLE=False\nTip=old\nBitmap=images/kicks.png\n");
        let mut template = template;
        template = Nfo::from(format!("{}Visible=True\nExtra=2\n", template.text()));
        for _ in 0..2 {
            kicks.apply(&template, "Kicks");
            assert_eq!(
                kicks.text(),
                "Mine=1\nVisible=True\nColor=$1047EE\nIconIndex=774\nHeightOfs=5\nSortGroup=3\nTip=me | KICKS\nBitmap=images/kicks.png\nExtra=2\n"
            );
        }
    }

    #[test]
    fn groups_come_before_folders_without_one() {
        let nfos = ["Tip=x", "SortGroup=2", "SortGroup=1"].map(Nfo::from);
        let mut order: Vec<usize> = (0..3).collect();
        order.sort_by_key(|&index| sort_key(Some(&nfos[index])));
        assert_eq!(order, [1, 2, 0]);
        assert_eq!(nfos[0].with_bitmap(Some("a.png")).text(), "Tip=x\nBitmap=a.png\n");
    }
}
