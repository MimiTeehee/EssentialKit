//! Draws the icons that folders can have, with FL Studio's own icon font.
//!
//! The font belongs to Image-Line, so RUMBLE doesn't contain it. It reads the
//! one that FL Studio has installed. Letters and symbols come from Windows.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use eframe::egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Id, Painter, Rect, pos2,
};

use crate::core::icon_catalog::{self, Catalog, Glyph};

const FILE: &str = "ILGlyphsEx";
/// Much more than any icon font has. A larger file is something else.
const MAX_BYTES: u64 = 8 * 1024 * 1024;
/// What a symbol is drawn with if neither RUMBLE nor FL Studio has it.
const SYMBOL_FONT: &str = "seguisym.ttf";

/// The pictures of FL Studio's font, or `None` when it wasn't found.
#[derive(Clone)]
struct Found(Option<Arc<Vec<Glyph>>>);

fn found_id() -> Id {
    Id::unique("fl_icon_font")
}

fn catalog_id() -> Id {
    Id::unique("icon_catalog")
}

fn icons() -> FontFamily {
    FontFamily::Name("fl_icons".into())
}

fn symbols() -> FontFamily {
    FontFamily::Name("icon_symbols".into())
}

/// Adds the fonts for icons. `places` are searched before FL Studio's folder.
pub fn add(ctx: &Context, fonts: &mut FontDefinitions, places: &[PathBuf]) {
    let mut ordinary = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let sym_key = SYMBOL_FONT.to_ascii_lowercase();
    if !fonts.font_data.contains_key(&sym_key) {
        let windows = std::env::var_os("WINDIR").map(|dir| PathBuf::from(dir).join("Fonts"));
        if let Some(bytes) = windows.and_then(|dir| mmap_small(&dir.join(SYMBOL_FONT)))
            && icon_catalog::read_font(bytes).is_some()
        {
            fonts.font_data.insert(sym_key.clone(), Arc::new(FontData::from_static(bytes)));
            ordinary.insert(0, sym_key);
        }
    } else if !ordinary.iter().any(|k| k == &sym_key) {
        ordinary.insert(0, sym_key);
    }
    fonts.families.insert(symbols(), ordinary.clone());

    let programs: Vec<PathBuf> = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(|name| std::env::var_os(name).map(PathBuf::from))
        .collect();
    let font = candidates(places, &programs).into_iter().find_map(|file| {
        let bytes = mmap_small(&file)?;
        let glyphs = icon_catalog::read_font(bytes).filter(|glyphs| !glyphs.is_empty());
        if glyphs.is_none() {
            tracing::warn!(file = %file.display(), "not an icon font");
        }
        Some((file, bytes, glyphs?))
    });
    let glyphs = font.map(|(file, bytes, glyphs)| {
        tracing::info!(file = %file.display(), icons = glyphs.len(), "using FL Studio's icons");
        fonts.font_data.insert(FILE.to_owned(), Arc::new(FontData::from_static(bytes)));
        ordinary.insert(0, FILE.to_owned());
        Arc::new(glyphs)
    });
    fonts.families.insert(icons(), ordinary);
    ctx.data_mut(|data| {
        data.insert_temp(found_id(), Found(glyphs));
        data.remove::<Arc<Catalog>>(catalog_id());
    });
}

fn mmap_small(file: &Path) -> Option<&'static [u8]> {
    let info = std::fs::metadata(file).ok()?;
    if !info.is_file() || info.len() > MAX_BYTES {
        return None;
    }
    super::fonts::mmap_font_file(file)
}

/// Where the font can be, the newest FL Studio first.
fn candidates(places: &[PathBuf], programs: &[PathBuf]) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = places
        .iter()
        .flat_map(|place| ["ttf", "otf"].map(|end| place.join(format!("{FILE}.{end}"))))
        .collect();
    for program in programs {
        let maker = program.join("Image-Line");
        let mut versions: Vec<(u32, PathBuf)> = std::fs::read_dir(&maker)
            .into_iter()
            .flatten()
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let rest = path.file_name()?.to_str()?.strip_prefix("FL Studio")?;
                // “FL Studio ASIO” is a driver, but “FL Studio” alone may be a version.
                let digits: String = rest.trim().chars().take_while(char::is_ascii_digit).collect();
                Some((digits.parse().unwrap_or(0), path))
            })
            .collect();
        versions.sort_by(|a, b| b.cmp(a));
        for folder in versions.into_iter().map(|(_, folder)| folder).chain([maker]) {
            files.push(folder.join("Help").join("fonts").join(format!("{FILE}.ttf")));
            let artwork = folder.join("Shared").join("Artwork").join("Fonts");
            files.push(artwork.join(format!("{FILE}.ilfont")));
        }
    }
    files
}

/// Whether FL Studio's own icons can be shown.
pub fn has_fl_studio(ctx: &Context) -> bool {
    glyphs(ctx).is_some()
}

fn glyphs(ctx: &Context) -> Option<Arc<Vec<Glyph>>> {
    ctx.data(|data| data.get_temp::<Found>(found_id()))?.0
}

/// Every icon to choose from. It is put together the first time.
pub fn catalog(ctx: &Context) -> Arc<Catalog> {
    if let Some(catalog) = ctx.data(|data| data.get_temp(catalog_id())) {
        return catalog;
    }
    let glyphs = glyphs(ctx);
    let font = FontId::new(16.0, symbols());
    let catalog = Arc::new(ctx.fonts_mut(|fonts| {
        Catalog::new(glyphs.as_ref().map(|glyphs| glyphs.as_slice()), |c| {
            fonts.has_glyph(&font, c).then(|| fonts.glyph_width(&font, c) / font.size)
        })
    }));
    ctx.data_mut(|data| data.insert_temp(catalog_id(), Arc::clone(&catalog)));
    catalog
}

/// Draws the icon with this `IconIndex` in the middle of `rect`. Returns `false`,
/// and draws nothing, if there is no picture for it.
pub fn paint(painter: &Painter, rect: Rect, index: i32, color: Color32) -> bool {
    let Some(character) = icon_catalog::char_of(index) else { return false };
    let ctx = painter.ctx();
    let own = glyphs(ctx).is_some_and(|glyphs| {
        glyphs.binary_search_by_key(&character, |glyph| glyph.character).is_ok()
    });
    let (family, shown) = if own {
        (icons(), character)
    } else if icon_catalog::is_private(character) {
        return false;
    } else {
        (symbols(), icon_catalog::drawn_as(character))
    };
    let size = rect.height();
    let font = FontId::new(size, family);
    if !ctx.fonts_mut(|fonts| fonts.has_glyph(&font, shown)) {
        return false;
    }
    let mut galley = painter.layout_no_wrap(shown.to_string(), font.clone(), color);
    let drawn = galley.mesh_bounds.size();
    // Some icons are much larger than the size of the font.
    let fit = (rect.width() / drawn.x).min(rect.height() / drawn.y);
    if fit < 1.0 {
        let font = FontId::new((size * fit).floor().max(1.0), font.family);
        galley = painter.layout_no_wrap(shown.to_string(), font, color);
    }
    let middle = galley.mesh_bounds.center();
    let at = rect.center() - middle.to_vec2();
    painter.galley(pos2(at.x, at.y), galley, color);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_fl_studio_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["FL Studio 21", "FL Studio 2026", "FL Studio ASIO", "Shared", "FL Studio 9"] {
            std::fs::create_dir_all(dir.path().join("Image-Line").join(name)).unwrap();
        }
        let own = dir.path().join("own");
        let files = candidates(std::slice::from_ref(&own), &[dir.path().to_path_buf()]);
        assert!(files[0].starts_with(&own));
        let order: Vec<String> = files
            .iter()
            .filter(|file| file.extension().is_some_and(|end| end == "ilfont"))
            .filter_map(|file| {
                let inside = file.strip_prefix(dir.path().join("Image-Line")).ok()?;
                Some(inside.iter().next()?.to_string_lossy().into_owned())
            })
            .collect();
        assert_eq!(
            order,
            ["FL Studio 2026", "FL Studio 21", "FL Studio 9", "FL Studio ASIO", "Shared"]
        );
    }
}
