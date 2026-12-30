//! Colours, type and spacing. Pages take colours from [`Palette`] and never
//! write their own.

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Theme, Visuals,
    vec2,
};

use crate::config::ThemeChoice;

/// The colours of a night sky over dark waves: blue-black (#0C131A) that turns
/// into deep indigo (#2A2F47), with periwinkle (#A3ADF7) for what matters. The
/// other shades are worked out from those, except the green, yellow and red that
/// say whether something went well.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    dark: bool,
    /// The backdrop behind the glass: its upper part, the bottom of the waves,
    /// the light along their crests, and the patches of light over it all.
    pub background: Color32,
    pub depth: Color32,
    pub crest: Color32,
    pub glows: [Color32; 3],
    /// Wells that things are typed or drawn in.
    pub rail: Color32,
    /// The tint of a sheet of glass.
    pub surface: Color32,
    /// The light on the upper part of a sheet, and along its edge.
    pub shine: Color32,
    pub edge: Color32,
    /// Buttons and selected rows.
    pub raised: Color32,
    /// A row under the pointer.
    pub hover: Color32,
    /// Menus, hints and dialogs. Nearly solid, as they cover other text.
    pub window: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    /// Text placed on top of `accent`.
    pub on_accent: Color32,
    /// This works, or went well.
    pub live: Color32,
    /// Tells categories apart on the Dashboard.
    pub pads: [Color32; 6],
    pub warning: Color32,
    pub error: Color32,
}

const fn see_through(r: u8, g: u8, b: u8, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const(r, g, b, alpha)
}

impl Palette {
    pub const DARK: Self = Self {
        dark: true,
        background: Color32::from_rgb(0x0C, 0x13, 0x1A),
        depth: Color32::from_rgb(0x2A, 0x2F, 0x47),
        crest: Color32::from_rgb(0x26, 0x2B, 0x41),
        glows: [
            see_through(0x6F, 0x7B, 0xE0, 20),
            see_through(0x04, 0x08, 0x0D, 120),
            see_through(0x4C, 0x5A, 0xA8, 22),
        ],
        rail: see_through(0x05, 0x09, 0x0F, 125),
        surface: see_through(0x20, 0x2A, 0x3E, 105),
        shine: see_through(0xDD, 0xE3, 0xFF, 10),
        edge: see_through(0xC9, 0xD2, 0xFF, 72),
        raised: see_through(0xC9, 0xD2, 0xFF, 26),
        hover: see_through(0xC9, 0xD2, 0xFF, 14),
        window: see_through(0x16, 0x1C, 0x2B, 248),
        line: see_through(0xA9, 0xB5, 0xE0, 42),
        text: Color32::from_rgb(0xF1, 0xF4, 0xFF),
        muted: Color32::from_rgb(0xB4, 0xBD, 0xD6),
        accent: Color32::from_rgb(0xA3, 0xAD, 0xF7),
        on_accent: Color32::from_rgb(0x0C, 0x13, 0x1A),
        live: Color32::from_rgb(0x8F, 0xD9, 0xB6),
        pads: [
            Color32::from_rgb(0xA3, 0xAD, 0xF7),
            Color32::from_rgb(0x6E, 0x7F, 0xD6),
            Color32::from_rgb(0x7F, 0xB4, 0xD8),
            Color32::from_rgb(0xB9, 0x9A, 0xE8),
            Color32::from_rgb(0x5F, 0xA3, 0xA8),
            Color32::from_rgb(0x8C, 0x96, 0xB4),
        ],
        warning: Color32::from_rgb(0xF5, 0xCB, 0x7A),
        error: Color32::from_rgb(0xFF, 0xA9, 0xAE),
    };

    pub const LIGHT: Self = Self {
        dark: false,
        background: Color32::from_rgb(0xEE, 0xF1, 0xF8),
        depth: Color32::from_rgb(0xCD, 0xD3, 0xEA),
        crest: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        glows: [
            see_through(0x6F, 0x7B, 0xE0, 34),
            see_through(0xFF, 0xFF, 0xFF, 110),
            see_through(0x8E, 0x9B, 0xE8, 26),
        ],
        rail: see_through(0xFF, 0xFF, 0xFF, 170),
        surface: see_through(0xFA, 0xFB, 0xFF, 175),
        shine: see_through(0xFF, 0xFF, 0xFF, 120),
        edge: see_through(0xFF, 0xFF, 0xFF, 255),
        raised: see_through(0x2A, 0x2F, 0x47, 30),
        hover: see_through(0x2A, 0x2F, 0x47, 14),
        window: see_through(0xFA, 0xFB, 0xFF, 250),
        line: see_through(0x2A, 0x2F, 0x47, 52),
        text: Color32::from_rgb(0x0C, 0x13, 0x1A),
        muted: Color32::from_rgb(0x34, 0x3B, 0x55),
        accent: Color32::from_rgb(0x44, 0x50, 0xB8),
        on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        live: Color32::from_rgb(0x0F, 0x5C, 0x3C),
        pads: [
            Color32::from_rgb(0x58, 0x65, 0xD0),
            Color32::from_rgb(0x87, 0x91, 0xC4),
            Color32::from_rgb(0x4C, 0x8D, 0xB8),
            Color32::from_rgb(0x8A, 0x63, 0xC4),
            Color32::from_rgb(0x3B, 0x82, 0x88),
            Color32::from_rgb(0x5D, 0x66, 0x84),
        ],
        warning: Color32::from_rgb(0x6B, 0x47, 0x00),
        error: Color32::from_rgb(0x98, 0x20, 0x1A),
    };

    pub const fn of(choice: ThemeChoice) -> Self {
        match choice {
            ThemeChoice::Dark => Self::DARK,
            ThemeChoice::Light => Self::LIGHT,
        }
    }
}

/// The heavier weight used for headings and selected items.
pub fn strong_family() -> FontFamily {
    FontFamily::Name("strong".into())
}

pub fn strong(size: f32) -> FontId {
    FontId::new(size, strong_family())
}

/// Colours of the dark theme for a part of the window that is always dark.
pub fn darken(ui: &mut egui::Ui) {
    *ui.visuals_mut() = visuals(&Palette::DARK);
}

pub fn apply(ctx: &Context, choice: ThemeChoice, animations: bool) {
    let palette = Palette::of(choice);
    let theme = if palette.dark { Theme::Dark } else { Theme::Light };
    ctx.set_theme(theme);
    ctx.style_mut_of(theme, |style| {
        style.visuals = visuals(&palette);
        style.animation_time = if animations { 0.12 } else { 0.0 };
        style.text_styles = [
            (TextStyle::Heading, strong(24.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(14.0)),
            (TextStyle::Small, FontId::proportional(12.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.interact_size.y = 28.0;
        // The fade is painted in one solid colour, which would show on glass.
        style.spacing.scroll.fade.strength = 0.0;
    });
}

fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    let radius = CornerRadius::same(10);

    v.panel_fill = p.background;
    v.window_fill = p.window;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(14);
    v.extreme_bg_color = p.rail;
    v.faint_bg_color = p.hover;
    v.weak_text_color = Some(p.muted);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.slider_trailing_fill = true;
    v.selection.bg_fill = p.accent;
    v.selection.stroke = Stroke::new(1.0, p.on_accent);

    let w = &mut v.widgets;
    for (widget, fill, border, text) in [
        (&mut w.noninteractive, p.surface, p.line, p.text),
        (&mut w.inactive, p.raised, p.line, p.text),
        (&mut w.hovered, p.raised, p.muted, p.text),
        (&mut w.active, p.raised, p.accent, p.text),
        (&mut w.open, p.raised, p.line, p.text),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, border);
        widget.fg_stroke = Stroke::new(1.0, text);
        widget.corner_radius = radius;
        widget.expansion = 0.0;
    }
    // Checkboxes sit in a dark well, so an empty one is visible on a card.
    w.inactive.bg_fill = p.rail;
    w.inactive.bg_stroke.color = p.line;
    v
}

/// How strongly the colour of a pad shines when it plays at full level.
pub const PAD_LIGHT: f32 = 0.42;

/// Space between the edge of a page and its content.
pub const PAGE_MARGIN: egui::Margin = egui::Margin::same(super::glass::GAP);

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG relative-luminance contrast ratio.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let [r, g, b] = [c.r(), c.g(), c.b()].map(|channel| {
                let s = f32::from(channel) / 255.0;
                if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// `top` painted over a solid colour.
    fn over(bottom: Color32, top: Color32) -> Color32 {
        bottom.blend(top)
    }

    #[test]
    fn text_is_readable_in_both_themes() {
        for p in [Palette::DARK, Palette::LIGHT] {
            // The backdrop on its own and under the middle of each light.
            let mut backdrops = vec![p.background, p.depth, p.crest];
            for ground in [p.background, p.depth, p.crest] {
                backdrops.extend(p.glows.map(|glow| over(ground, glow)));
            }
            for backdrop in backdrops {
                let glass = over(backdrop, p.surface);
                let lit = over(glass, p.shine);
                let places = [
                    backdrop,
                    glass,
                    lit,
                    over(glass, p.hover),
                    over(glass, p.rail),
                    over(backdrop, p.rail),
                    over(backdrop, p.window),
                    over(glass, p.raised),
                    over(over(backdrop, p.window), p.raised),
                ];
                for place in places {
                    for text in [p.text, p.muted, p.warning, p.error, p.live] {
                        let ratio = contrast(text, place);
                        assert!(ratio >= 4.5, "{text:?} on {place:?} is only {ratio:.2}");
                    }
                }
            }
            // A pad that is lit as brightly as it gets.
            for pad in p.pads {
                for ground in [p.background, p.depth] {
                    let lit = over(over(ground, p.surface), pad.gamma_multiply(PAD_LIGHT));
                    assert!(contrast(p.text, lit) >= 4.5, "text on a lit {pad:?}");
                }
            }
            assert!(contrast(p.on_accent, p.accent) >= 4.5);
        }
    }
}
