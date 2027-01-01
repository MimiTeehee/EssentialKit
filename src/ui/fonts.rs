//! The font of the app: Nexa by Fontfabric, if it is on this computer.
//!
//! The free version of Nexa is for personal use and may not be passed on, so
//! RUMBLE doesn't contain it. It looks for the files that the user has. Without
//! them, or for letters they lack, it uses Segoe UI from Windows, then the fonts
//! of egui.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily, FontTweak};

use super::{icon_font, theme::strong_family};

/// Weights for ordinary text, the best first.
const TEXT: [&str; 7] = ["regular", "book", "", "light", "extralight", "bold", "heavy"];
/// Weights for headings and selected items, the best first.
const STRONG: [&str; 6] = ["bold", "extrabold", "heavy", "black", "regular", ""];

/// Windows fallback fonts for CJK, aesthetic Unicode punctuation, and symbols
/// (matching OpenSound & OpenExplorer; Hiragino Sans GB leads for Japanese).
const FALLBACKS: [&str; 6] = [
    "hiragino-sans-gb.otf",
    "YuGothM.ttc",
    "meiryo.ttc",
    "msyh.ttc",
    "malgun.ttf",
    "seguisym.ttf",
];

/// The names of the Nexa files in use, for the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub text: Option<String>,
    pub strong: Option<String>,
}

impl Found {
    pub fn is_nexa(&self) -> bool {
        self.text.is_some()
    }
}

/// Where Nexa can be: in RUMBLE's own folder, next to the program, or installed
/// in Windows for this user or for everyone.
pub fn places(own: &Path) -> Vec<PathBuf> {
    let mut places = vec![own.to_path_buf()];
    let program = std::env::current_exe().ok();
    places.extend(program.and_then(|file| Some(file.parent()?.join("fonts"))));
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    places.extend(
        variable("LOCALAPPDATA").map(|dir| dir.join("Microsoft").join("Windows").join("Fonts")),
    );
    places.extend(variable("WINDIR").map(|dir| dir.join("Fonts")));
    places
}

pub fn install(ctx: &Context, places: &[PathBuf]) -> Found {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.insert(strong_family(), fallback);

    let mut add = |family: FontFamily, name: &str, bytes: Vec<u8>, tweak: FontTweak| {
        let data = FontData::from_owned(bytes).tweak(tweak);
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
        fonts.families.entry(family).or_default().insert(0, name.to_owned());
    };
    if let Some(folder) = std::env::var_os("WINDIR").map(|dir| PathBuf::from(dir).join("Fonts")) {
        for (file, family) in [
            ("segoeui.ttf", FontFamily::Proportional),
            ("seguisb.ttf", strong_family()),
            ("consola.ttf", FontFamily::Monospace),
        ] {
            match read(&folder.join(file)) {
                Some(bytes) => add(family, file, bytes, FontTweak::default()),
                None if family == FontFamily::Monospace => {
                    if let Some(bytes) = read(&folder.join("segoeui.ttf")) {
                        add(family, "segoeui-mono.ttf", bytes, FontTweak::default());
                    }
                }
                None => tracing::info!(file, "using the built-in font instead"),
            }
        }
    }

    let mut found = Found::default();
    // Prefer Apple SF Pro everywhere (matching OpenSound & OpenExplorer), including Monospace
    // so numbers, timers, and paths never fall back to egui's bundled Hack font.
    let sf_regular = [
        "SF-Pro-Text-Regular.otf",
        "SF-Pro.ttf",
        "SF-PRO.TTF",
        "SF-Pro-Display-Regular.otf",
        "SF-Pro-Rounded-Regular.otf",
    ];
    let sf_strong = [
        "SF-Pro-Text-Semibold.otf",
        "SF-Pro-Display-Semibold.otf",
        "SF-Pro-Text-Bold.otf",
        "SF-Pro-Display-Bold.otf",
        "SF-Pro.ttf",
        "SF-PRO.TTF",
    ];
    let sf_mono = [
        "SF-Mono-Regular.otf",
        "SFMono-Regular.otf",
        "SF-Pro-Text-Regular.otf",
        "SF-Pro.ttf",
        "SF-PRO.TTF",
        "SF-Pro-Display-Regular.otf",
    ];
    let mut mono_found = None;
    for (family, candidates, slot) in [
        (FontFamily::Proportional, &sf_regular[..], &mut found.text),
        (strong_family(), &sf_strong[..], &mut found.strong),
        (FontFamily::Monospace, &sf_mono[..], &mut mono_found),
    ] {
        'sf: for cand in candidates {
            for place in places {
                let p = place.join(cand);
                if let Some(bytes) = read(&p) {
                    add(
                        family.clone(),
                        &format!("{cand} as {family}"),
                        bytes,
                        FontTweak::default(),
                    );
                    *slot = Some((*cand).to_owned());
                    break 'sf;
                }
            }
        }
    }

    if found.text.is_none() {
        let files = nexa_files(places);
        for (family, weights, name) in [
            (FontFamily::Proportional, &TEXT[..], &mut found.text),
            (strong_family(), &STRONG[..], &mut found.strong),
        ] {
            let mut wanted = weights.iter().flat_map(|weight| {
                files.iter().filter(move |(is, _)| is == weight).map(|(_, file)| file)
            });
            *name = wanted.find_map(|file| {
                let bytes = read(file)?;
                let name = file.file_name()?.to_string_lossy().into_owned();
                let tweak = FontTweak { y_offset_factor: 0.09, ..FontTweak::default() };
                add(family.clone(), &format!("{name} as {family}"), bytes, tweak);
                Some(name)
            });
        }
    }
    if found.is_nexa() {
        tracing::info!(?found, "using custom system font");
    }
    // Last: CJK, aesthetic Unicode punctuation, and symbols (e.g. Japanese kit names,
    // full-width stars, and egui's color-copy icon) across proportional, strong, and monospace.
    for file in FALLBACKS {
        for place in places {
            if let Some(bytes) = read(&place.join(file)) {
                fonts.font_data.insert(file.to_owned(), Arc::new(FontData::from_owned(bytes)));
                for family in [FontFamily::Proportional, strong_family(), FontFamily::Monospace] {
                    fonts.families.entry(family).or_default().push(file.to_owned());
                }
                break;
            }
        }
    }
    icon_font::add(ctx, &mut fonts, places);
    ctx.set_fonts(fonts);
    found
}

/// Every upright Nexa file with its weight, in the order of the places.
fn nexa_files(places: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    for place in places {
        let Ok(entries) = std::fs::read_dir(place) else { continue };
        let mut here: Vec<_> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                Some((weight(path.file_name()?.to_str()?)?, path))
            })
            .collect();
        // The order of a folder is up to the system.
        here.sort();
        files.append(&mut here);
    }
    files
}

/// The weight in a filename like `Nexa-ExtraLight.ttf`, or nothing if it is
/// another font. Relatives such as Nexa Script and Nexa Slab are other fonts.
fn weight(file: &str) -> Option<String> {
    let name = file.to_lowercase();
    let name = name.strip_suffix(".ttf").or_else(|| name.strip_suffix(".otf"))?;
    let rest: String = name.strip_prefix("nexa")?.chars().filter(|c| c.is_alphabetic()).collect();
    let weight = rest.trim_start_matches("trial").trim_start_matches("free");
    TEXT.iter().chain(&STRONG).any(|known| *known == weight).then(|| weight.to_owned())
}

/// Reads a font, but only if it is whole: egui stops the program for one that
/// isn't.
fn read(file: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(file).ok()?;
    match skrifa::FontRef::from_index(&bytes, 0) {
        Ok(_) => Some(bytes),
        Err(error) => {
            tracing::warn!(file = %file.display(), %error, "not a font");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_come_from_filenames() {
        for (file, expected) in [
            ("Nexa-ExtraLight.ttf", Some("extralight")),
            ("Nexa Bold.otf", Some("bold")),
            ("Nexa-Trial-Regular_0.ttf", Some("regular")),
            ("nexa.ttf", Some("")),
            ("Nexa-HeavyItalic.ttf", None),
            ("NexaScript-Heavy.ttf", None),
            ("Nexa Slab Bold.otf", None),
            ("Nexa-Heavy.txt", None),
            ("segoeui.ttf", None),
        ] {
            assert_eq!(weight(file).as_deref(), expected, "{file}");
        }
    }

    #[test]
    fn a_broken_font_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Nexa-Heavy.ttf"), "not a font").unwrap();
        let found = install(&Context::default(), &[dir.path().to_path_buf()]);
        assert_eq!(found, Found::default());
    }
}
