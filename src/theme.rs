//! OpenExplorer / macOS Tahoe Dark theming & font loader.
//!
//! Reads the user's live OpenExplorer (`%APPDATA%\RustPilot\prefs.json`) and
//! FilePilot (`%APPDATA%\Voidstar\FilePilot\FPilot-Config.json`) theme settings
//! automatically, falling back to OpenExplorer's `macOS Tahoe Dark` palette,
//! `SF-PRO.TTF` font, and Liquid Glass defaults.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, Stroke, Vec2};
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct ThemeColors {
    pub alternating_row: Color32,
    pub background: Color32,
    pub border: Color32,
    pub content_hover: Color32,
    pub content_selection: Color32,
    pub foreground: Color32,
    pub icon_tint: Color32,
    pub inner: Color32,
    pub match_color: Color32,
    pub outline_hover: Color32,
    pub outline_selection: Color32,
    pub secondary: Color32,
    pub selection: Color32,
    pub separator: Color32,
    pub surface: Color32,
    pub surface_separator: Color32,
    pub text: Color32,
    pub warning: Color32,
}

impl ThemeColors {
    pub fn is_dark(&self) -> bool {
        let luma = 0.299 * self.background.r() as f32
            + 0.587 * self.background.g() as f32
            + 0.114 * self.background.b() as f32;
        luma < 128.0
    }

    /// Exact `macOS Tahoe Dark` palette from OpenExplorer.
    pub fn macos_tahoe_dark() -> Self {
        Self {
            alternating_row: parse_hex("2C2C2E"),
            background: parse_hex("1E1E1E"),
            border: parse_hex("3A3A3C"),
            content_hover: parse_hex("F5F5F7"),
            content_selection: parse_hex("F5F5F7"),
            foreground: parse_hex("3A3A3C"),
            icon_tint: parse_hex("0A84FF"),
            inner: parse_hex("1E1E1E"),
            match_color: parse_hex("0A84FF"),
            outline_hover: parse_hex("409CFF"),
            outline_selection: parse_hex("0A84FF"),
            secondary: parse_hex("98989D"),
            selection: parse_hex("3A3A3C"),
            separator: parse_hex("3A3A3C"),
            surface: parse_hex("2C2C2E"),
            surface_separator: parse_hex("3A3A3C"),
            text: parse_hex("F5F5F7"),
            warning: parse_hex("FF453A"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct OpenExplorerTheme {
    pub scheme_name: String,
    pub colors: ThemeColors,
    pub font_name: String,
    pub font_size: f32,
    pub round_corners: bool,
    pub alternating_rows: bool,
    pub liquid_glass: bool,
    pub glass_opacity: f32,
    pub spacing_px: f32,
    pub ui_scale: f32,
}

impl Default for OpenExplorerTheme {
    fn default() -> Self {
        Self {
            scheme_name: "macOS Tahoe Dark".to_string(),
            colors: ThemeColors::macos_tahoe_dark(),
            font_name: "SF-PRO.TTF".to_string(),
            font_size: 11.0,
            round_corners: true,
            alternating_rows: true,
            liquid_glass: true,
            glass_opacity: 0.67,
            spacing_px: 4.0,
            ui_scale: 1.0,
        }
    }
}

impl OpenExplorerTheme {
    /// Crisp 1:1 FilePilot/OpenExplorer font size (11pt DirectWrite = ~14.7px logical pixels).
    pub fn base_font_size(&self) -> f32 {
        (self.font_size * 1.34).clamp(12.0, 22.0)
    }

    pub fn row_height_px(&self) -> f32 {
        (self.base_font_size() + 8.0 + self.spacing_px).clamp(24.0, 42.0)
    }

    pub fn corner_radius(&self, base: u8) -> CornerRadius {
        if self.round_corners {
            CornerRadius::same(base)
        } else {
            CornerRadius::ZERO
        }
    }

    /// Subtle macOS Tahoe wallpaper window-tint harmony blended into the main canvas.
    pub fn main_canvas_bg(&self, wallpaper_avg_srgb: Option<[f32; 3]>) -> Color32 {
        let base = self.colors.background;
        if !self.liquid_glass {
            return base;
        }
        if let Some([wr, wg, wb]) = wallpaper_avg_srgb {
            let amt = if self.colors.is_dark() { 0.055 } else { 0.045 };
            let mix = |c: u8, w: f32| -> u8 {
                ((c as f32) * (1.0 - amt) + (w * 255.0) * amt)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            Color32::from_rgb(mix(base.r(), wr), mix(base.g(), wg), mix(base.b(), wb))
        } else {
            base
        }
    }

    pub fn glass_border(&self, fallback: Color32) -> Color32 {
        if !self.liquid_glass {
            return fallback;
        }
        if self.colors.is_dark() {
            Color32::from_white_alpha(34)
        } else {
            Color32::from_black_alpha(30)
        }
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawThemeColors {
    alternating_row: Option<String>,
    background: Option<String>,
    border: Option<String>,
    content_hover: Option<String>,
    content_selection: Option<String>,
    foreground: Option<String>,
    icon_tint: Option<String>,
    inner: Option<String>,
    #[serde(rename = "Match")]
    match_color: Option<String>,
    outline_hover: Option<String>,
    outline_selection: Option<String>,
    secondary: Option<String>,
    selection: Option<String>,
    separator: Option<String>,
    surface: Option<String>,
    surface_separator: Option<String>,
    text: Option<String>,
    warning: Option<String>,
}

impl RawThemeColors {
    fn into_theme(self) -> ThemeColors {
        let fb = ThemeColors::macos_tahoe_dark();
        let get = |opt: Option<String>, def: Color32| {
            opt.as_deref().and_then(try_parse_hex).unwrap_or(def)
        };
        ThemeColors {
            alternating_row: get(self.alternating_row, fb.alternating_row),
            background: get(self.background, fb.background),
            border: get(self.border, fb.border),
            content_hover: get(self.content_hover, fb.content_hover),
            content_selection: get(self.content_selection, fb.content_selection),
            foreground: get(self.foreground, fb.foreground),
            icon_tint: get(self.icon_tint, fb.icon_tint),
            inner: get(self.inner, fb.inner),
            match_color: get(self.match_color, fb.match_color),
            outline_hover: get(self.outline_hover, fb.outline_hover),
            outline_selection: get(self.outline_selection, fb.outline_selection),
            secondary: get(self.secondary, fb.secondary),
            selection: get(self.selection, fb.selection),
            separator: get(self.separator, fb.separator),
            surface: get(self.surface, fb.surface),
            surface_separator: get(self.surface_separator, fb.surface_separator),
            text: get(self.text, fb.text),
            warning: get(self.warning, fb.warning),
        }
    }
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawFPilotOptions {
    color_scheme: Option<String>,
    font_name: Option<String>,
    font_size: Option<f32>,
    round_corners: Option<bool>,
    alternating_row_colors: Option<bool>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawFPilotConfig {
    colors: BTreeMap<String, RawThemeColors>,
    options: RawFPilotOptions,
}

#[derive(Debug, Deserialize, Default)]
#[serde(default)]
struct RawOpenExplorerPrefs {
    liquid_glass: Option<bool>,
    glass_opacity: Option<f32>,
    spacing_px: Option<f32>,
    ui_scale: Option<f32>,
}

pub fn try_parse_hex(s: &str) -> Option<Color32> {
    let s = s.trim().trim_start_matches('#');
    match s.len() {
        6 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            Some(Color32::from_rgb(r, g, b))
        }
        8 => {
            let r = u8::from_str_radix(&s[0..2], 16).ok()?;
            let g = u8::from_str_radix(&s[2..4], 16).ok()?;
            let b = u8::from_str_radix(&s[4..6], 16).ok()?;
            let a = u8::from_str_radix(&s[6..8], 16).ok()?;
            Some(Color32::from_rgba_unmultiplied(r, g, b, a))
        }
        _ => None,
    }
}

fn parse_hex(s: &str) -> Color32 {
    try_parse_hex(s).unwrap_or(Color32::GRAY)
}

/// Load the user's active OpenExplorer theme & Liquid Glass settings if present on disk.
pub fn load_openexplorer_theme() -> OpenExplorerTheme {
    let mut theme = OpenExplorerTheme::default();

    if let Some(cfg_dir) = dirs::config_dir() {
        let fpilot_path = cfg_dir
            .join("Voidstar")
            .join("FilePilot")
            .join("FPilot-Config.json");
        if let Ok(raw) = std::fs::read_to_string(&fpilot_path)
            && let Ok(parsed) = serde_json::from_str::<RawFPilotConfig>(raw.trim_start_matches('\u{feff}'))
        {
            if let Some(name) = parsed.options.color_scheme {
                theme.scheme_name = name;
            }
            if let Some(font) = parsed.options.font_name
                && !font.trim().is_empty()
            {
                theme.font_name = font;
            }
            if let Some(sz) = parsed.options.font_size
                && sz.is_finite()
                && sz >= 8.0
            {
                theme.font_size = sz;
            }
            if let Some(rc) = parsed.options.round_corners {
                theme.round_corners = rc;
            }
            if let Some(alt) = parsed.options.alternating_row_colors {
                theme.alternating_rows = alt;
            }

            if let Some(raw_col) = parsed
                .colors
                .get(&theme.scheme_name)
                .or_else(|| parsed.colors.get("macOS Tahoe Dark"))
            {
                theme.colors = RawThemeColors {
                    alternating_row: raw_col.alternating_row.clone(),
                    background: raw_col.background.clone(),
                    border: raw_col.border.clone(),
                    content_hover: raw_col.content_hover.clone(),
                    content_selection: raw_col.content_selection.clone(),
                    foreground: raw_col.foreground.clone(),
                    icon_tint: raw_col.icon_tint.clone(),
                    inner: raw_col.inner.clone(),
                    match_color: raw_col.match_color.clone(),
                    outline_hover: raw_col.outline_hover.clone(),
                    outline_selection: raw_col.outline_selection.clone(),
                    secondary: raw_col.secondary.clone(),
                    selection: raw_col.selection.clone(),
                    separator: raw_col.separator.clone(),
                    surface: raw_col.surface.clone(),
                    surface_separator: raw_col.surface_separator.clone(),
                    text: raw_col.text.clone(),
                    warning: raw_col.warning.clone(),
                }
                .into_theme();
            }
        }

        let rp_prefs_path = cfg_dir.join("RustPilot").join("prefs.json");
        if let Ok(raw) = std::fs::read_to_string(&rp_prefs_path)
            && let Ok(rp) = serde_json::from_str::<RawOpenExplorerPrefs>(raw.trim_start_matches('\u{feff}'))
        {
            if let Some(lg) = rp.liquid_glass {
                theme.liquid_glass = lg;
            }
            if let Some(op) = rp.glass_opacity
                && op.is_finite()
            {
                theme.glass_opacity = op.clamp(0.20, 1.0);
            }
            if let Some(sp) = rp.spacing_px
                && sp.is_finite()
            {
                theme.spacing_px = sp.clamp(0.0, 14.0);
            }
            if let Some(sc) = rp.ui_scale
                && sc.is_finite()
            {
                theme.ui_scale = sc.clamp(0.75, 1.50);
            }
        }
    }

    theme
}

/// Returns `(active_pill_fill, active_fg, hover_pill_fill)` calibrated to macOS Tahoe Finder.
pub fn tahoe_sidebar_pill_colors(t: &ThemeColors) -> (Color32, Color32, Color32) {
    let accent = t.icon_tint;
    let chroma = accent
        .r()
        .max(accent.g())
        .max(accent.b())
        .saturating_sub(accent.r().min(accent.g()).min(accent.b()));
    let tahoe_blue = if chroma >= 28 {
        accent
    } else if t.is_dark() {
        Color32::from_rgb(10, 132, 255)
    } else {
        Color32::from_rgb(0, 122, 255)
    };
    if t.is_dark() {
        (
            Color32::from_rgba_unmultiplied(tahoe_blue.r(), tahoe_blue.g(), tahoe_blue.b(), 218),
            Color32::WHITE,
            Color32::from_rgba_unmultiplied(255, 255, 255, 20),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(tahoe_blue.r(), tahoe_blue.g(), tahoe_blue.b(), 38),
            Color32::from_rgb(
                tahoe_blue.r().saturating_sub(8),
                tahoe_blue.g().saturating_sub(12),
                tahoe_blue.b(),
            ),
            Color32::from_rgba_unmultiplied(0, 0, 0, 15),
        )
    }
}

/// Searches Windows user and system font directories for the requested OpenExplorer font (e.g. `SF-PRO.TTF`).
fn load_system_font_bytes(font_name: &str) -> Option<(String, Vec<u8>)> {
    let target_lower = font_name.trim().to_ascii_lowercase();
    if target_lower.is_empty() {
        return None;
    }

    let mut search_dirs = Vec::new();
    if let Some(local) = dirs::data_local_dir() {
        search_dirs.push(local.join("Microsoft").join("Windows").join("Fonts"));
    }
    search_dirs.push(PathBuf::from(r"C:\Windows\Fonts"));

    for dir in &search_dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.to_ascii_lowercase() == target_lower
                    && let Ok(bytes) = std::fs::read(entry.path())
                {
                    return Some((name, bytes));
                }
            }
        }
    }

    let stem = Path::new(&target_lower)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or(target_lower);
    for dir in &search_dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let lower = name.to_ascii_lowercase();
                if lower.starts_with(&stem)
                    && (lower.ends_with(".ttf") || lower.ends_with(".otf"))
                    && (lower.contains("regular") || !lower.contains("italic"))
                    && let Ok(bytes) = std::fs::read(entry.path())
                {
                    return Some((name, bytes));
                }
            }
        }
    }

    None
}

/// Installs OpenExplorer's primary font (`SF-PRO.TTF`) plus Windows Unicode fallback chain
/// so Apple typography and stylized producer drumkit glyphs (`⊰`, `⊱`, `♯`, `❦`, `｢`, `｣`) render crisply.
pub fn install_openexplorer_fonts(ctx: &egui::Context, font_name: &str) {
    let mut fonts = FontDefinitions::default();
    let mut chain: Vec<String> = Vec::new();

    if let Some((_loaded_name, bytes)) = load_system_font_bytes(font_name) {
        fonts
            .font_data
            .insert("fpilot_ui".to_owned(), Arc::new(FontData::from_owned(bytes)));
        chain.push("fpilot_ui".to_owned());
    }

    let win_fonts_dir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("Fonts");

    let fallbacks: &[(&str, &str)] = &[
        ("win_segoeui", "segoeui.ttf"),
        ("win_yugoth", "YuGothM.ttc"),
        ("win_meiryo", "meiryo.ttc"),
        ("win_msyh", "msyh.ttc"),
        ("win_malgun", "malgun.ttf"),
        ("win_seguisym", "seguisym.ttf"),
        ("win_seguiemj", "seguiemj.ttf"),
    ];

    for (key, file) in fallbacks {
        if *key == "win_meiryo" && fonts.font_data.contains_key("win_yugoth") {
            continue;
        }
        let path = win_fonts_dir.join(file);
        if let Ok(bytes) = std::fs::read(&path) {
            fonts
                .font_data
                .insert((*key).to_owned(), Arc::new(FontData::from_owned(bytes)));
            chain.push((*key).to_owned());
        }
    }

    if !chain.is_empty() {
        let prop = fonts.families.entry(FontFamily::Proportional).or_default();
        for (i, name) in chain.iter().enumerate() {
            prop.insert(i, name.clone());
        }
        let mono = fonts.families.entry(FontFamily::Monospace).or_default();
        for name in &chain {
            mono.push(name.clone());
        }
        ctx.set_fonts(fonts);
    }
}

/// Apply OpenExplorer's exact `egui::Visuals` & spacing calibrated to `ThemeColors`.
pub fn apply_openexplorer_visuals(
    ctx: &egui::Context,
    theme: &OpenExplorerTheme,
    window_focused: bool,
) {
    let t = &theme.colors;
    let is_dark = t.is_dark();
    let mut visuals = if is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    let sel_bg = if window_focused {
        t.selection
    } else {
        Color32::from_rgba_unmultiplied(t.selection.r(), t.selection.g(), t.selection.b(), 153)
    };

    let rad = theme.corner_radius(6);
    visuals.panel_fill = t.background;
    visuals.window_fill = t.surface;
    visuals.window_stroke = Stroke::new(1.0, t.border);
    visuals.window_corner_radius = theme.corner_radius(10);
    visuals.extreme_bg_color = t.inner;
    visuals.faint_bg_color = t.alternating_row;

    visuals.widgets.noninteractive.bg_fill = t.surface;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, t.text);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, t.surface_separator);

    visuals.widgets.inactive.bg_fill = t.surface;
    visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, t.text);
    visuals.widgets.inactive.bg_stroke = Stroke::NONE;
    visuals.widgets.inactive.corner_radius = rad;

    visuals.widgets.hovered.bg_fill = t.foreground;
    visuals.widgets.hovered.weak_bg_fill = t.foreground;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, t.content_hover);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, t.border);
    visuals.widgets.hovered.corner_radius = rad;

    visuals.widgets.active.bg_fill = sel_bg;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, t.content_selection);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, t.outline_selection);
    visuals.widgets.active.corner_radius = rad;

    visuals.selection.bg_fill = sel_bg;
    visuals.selection.stroke = Stroke::new(1.0, t.outline_selection);
    visuals.warn_fg_color = t.warning;
    visuals.error_fg_color = t.warning;

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(6.0, 4.0);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    style.animation_time = 0.09;
    let mut sc = egui::style::ScrollStyle::floating();
    sc.bar_width = 10.0;
    sc.floating_width = 8.5;
    sc.floating_allocated_width = 0.0;
    sc.bar_inner_margin = 4.0;
    sc.bar_outer_margin = 3.5;
    sc.handle_min_length = 38.0;
    sc.dormant_background_opacity = 0.0;
    sc.active_background_opacity = 0.0;
    sc.interact_background_opacity = 0.06;
    sc.dormant_handle_opacity = 0.44;
    sc.active_handle_opacity = 0.68;
    sc.interact_handle_opacity = 0.88;
    style.spacing.scroll = sc;
    ctx.set_style(style);
}
