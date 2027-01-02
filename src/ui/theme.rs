//! OpenExplorer / OpenSound `STYLE.md` macOS 26 Tahoe Design System:
//! Dark & Light color tokens, Apple HIG continuous squircles, OS-DPI-locked
//! macOS traffic lights, OpenExplorer live theme sync, and egui visuals.

use egui::{
    self, Align2, Color32, Context, CornerRadius, CursorIcon, FontFamily, FontId, Id, Painter,
    Pos2, Rect, Response, Role, Sense, Shadow, Shape, Stroke, StrokeKind, TextEdit, TextStyle,
    Theme, Ui, Vec2, Visuals, WidgetInfo, vec2,
};
use serde::Deserialize;

use super::{
    glass,
    liquid_glass_gl::{self, GlassDrawParams},
    sf_svg::{SfSymbol, paint_sf},
};
use crate::config::ThemeChoice;

/// OpenExplorer / OpenSound macOS 26 Tahoe color palette.
/// Pages read colors exclusively from `Palette` so Dark & Light stay consistent
/// and meet WCAG AA contrast across every surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// Canvas backdrop behind glass sheets (`#1E1E1E` dark, `#F5F5F7` light).
    pub background: Color32,
    pub depth: Color32,
    pub crest: Color32,
    pub glows: [Color32; 3],
    /// Wells that inputs and waveforms sit inside.
    pub rail: Color32,
    /// Solid macOS 26 Tahoe workspace content surface (`#262628` dark, `#FFFFFF` light).
    pub surface: Color32,
    /// Hairline continuous squircle border for Tier 1 workspace surfaces & cards.
    pub surface_border: Color32,
    /// Tint color passed into Tier 2 & Tier 3 GPU Liquid Glass (`#2C2C2E` dark, `#E8E8ED` light).
    pub glass_tint: Color32,
    /// Fallback stroke for Tier 2 & Tier 3 software Liquid Glass (`#3A3A3C` dark, `#D2D2D7` light).
    pub glass_border: Color32,
    /// Buttons and selected rows.
    pub raised: Color32,
    /// Hover highlight on a row or control.
    pub hover: Color32,
    /// Menus, tooltips and dialogs.
    pub window: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    /// Text placed on top of `accent`.
    pub on_accent: Color32,
    /// Apple green status color.
    pub live: Color32,
    /// Category pad accents on the Dashboard.
    pub pads: [Color32; 6],
    pub warning: Color32,
    pub error: Color32,
}

const fn see_through(r: u8, g: u8, b: u8, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied_const(r, g, b, alpha)
}

impl Palette {
    /// OpenExplorer / OpenSound `macOS 26 Tahoe Dark` palette (`#1E1E1E` / `#2C2C2E` / Apple Blue).
    pub const DARK: Self = Self {
        dark: true,
        background: Color32::from_rgb(0x1E, 0x1E, 0x1E),
        depth: Color32::from_rgb(0x18, 0x18, 0x1A),
        crest: Color32::from_rgb(0x24, 0x24, 0x26),
        glows: [
            see_through(0x0A, 0x84, 0xFF, 14),
            see_through(0x10, 0x10, 0x12, 96),
            see_through(0x3A, 0x3A, 0x3C, 18),
        ],
        rail: see_through(0x14, 0x14, 0x16, 200),
        surface: Color32::from_rgb(0x26, 0x26, 0x28),
        surface_border: see_through(0xFF, 0xFF, 0xFF, 20),
        glass_tint: Color32::from_rgb(0x2C, 0x2C, 0x2E),
        glass_border: Color32::from_rgb(0x3A, 0x3A, 0x3C),
        raised: see_through(0xFF, 0xFF, 0xFF, 22),
        hover: see_through(0xFF, 0xFF, 0xFF, 12),
        window: see_through(0x26, 0x26, 0x28, 248),
        line: see_through(0xFF, 0xFF, 0xFF, 28),
        text: Color32::from_rgb(0xF5, 0xF5, 0xF7),
        muted: Color32::from_rgb(0xA8, 0xA8, 0xAE),
        // Apple HIG accessible system blue (`#0071E3`) gives crisp white text at >=4.7:1 WCAG AA.
        accent: Color32::from_rgb(0x00, 0x71, 0xE3),
        on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        live: Color32::from_rgb(0x32, 0xD7, 0x4B),
        pads: [
            Color32::from_rgb(0x0A, 0x84, 0xFF),
            Color32::from_rgb(0x5E, 0x5C, 0xE6),
            Color32::from_rgb(0x30, 0xB0, 0xC7),
            Color32::from_rgb(0xBF, 0x5A, 0xF2),
            Color32::from_rgb(0x30, 0xD1, 0x58),
            Color32::from_rgb(0xFF, 0x9F, 0x0A),
        ],
        warning: Color32::from_rgb(0xFF, 0xB3, 0x40),
        error: Color32::from_rgb(0xFF, 0x8A, 0x80),
    };

    /// OpenExplorer / OpenSound `macOS 26 Tahoe Light` palette (`#F5F5F7` / `#FFFFFF` / Apple Blue).
    pub const LIGHT: Self = Self {
        dark: false,
        background: Color32::from_rgb(0xF5, 0xF5, 0xF7),
        depth: Color32::from_rgb(0xE8, 0xE8, 0xED),
        crest: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        glows: [
            see_through(0x00, 0x7A, 0xFF, 16),
            see_through(0xFF, 0xFF, 0xFF, 120),
            see_through(0xD2, 0xD2, 0xD7, 24),
        ],
        rail: see_through(0xED, 0xED, 0xF2, 220),
        surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        surface_border: see_through(0x00, 0x00, 0x00, 22),
        glass_tint: Color32::from_rgb(0xE8, 0xE8, 0xED),
        glass_border: Color32::from_rgb(0xD2, 0xD2, 0xD7),
        raised: see_through(0x1D, 0x1D, 0x1F, 22),
        hover: see_through(0x1D, 0x1D, 0x1F, 12),
        window: see_through(0xFF, 0xFF, 0xFF, 250),
        line: see_through(0x1D, 0x1D, 0x1F, 30),
        text: Color32::from_rgb(0x1D, 0x1D, 0x1F),
        muted: Color32::from_rgb(0x48, 0x48, 0x4D),
        accent: Color32::from_rgb(0x00, 0x66, 0xCC),
        on_accent: Color32::from_rgb(0xFF, 0xFF, 0xFF),
        live: Color32::from_rgb(0x14, 0x6C, 0x2E),
        pads: [
            Color32::from_rgb(0x00, 0x7A, 0xFF),
            Color32::from_rgb(0x58, 0x56, 0xD6),
            Color32::from_rgb(0x32, 0xAD, 0xE6),
            Color32::from_rgb(0xAF, 0x52, 0xDE),
            Color32::from_rgb(0x28, 0xB8, 0x4C),
            Color32::from_rgb(0xE0, 0x82, 0x00),
        ],
        warning: Color32::from_rgb(0x7A, 0x44, 0x00),
        error: Color32::from_rgb(0xB3, 0x19, 0x19),
    };

    pub const fn of(choice: ThemeChoice) -> Self {
        match choice {
            ThemeChoice::Dark => Self::DARK,
            ThemeChoice::Light => Self::LIGHT,
        }
    }

    /// Subtle ambient wallpaper tint (`5.5%` dark / `4.5%` light) per OpenExplorer `STYLE.md`.
    pub fn canvas_bg(self, liquid_glass: bool, wp_avg: Option<[f32; 3]>) -> Color32 {
        if !liquid_glass {
            return self.background;
        }
        let Some([wr, wg, wb]) = wp_avg else {
            return self.background;
        };
        let amt = if self.dark { 0.055 } else { 0.045 };
        let mix = |c: u8, w: f32| -> u8 {
            ((f32::from(c)) * (1.0 - amt) + (w * 255.0) * amt).round().clamp(0.0, 255.0) as u8
        };
        Color32::from_rgb(
            mix(self.background.r(), wr),
            mix(self.background.g(), wg),
            mix(self.background.b(), wb),
        )
    }

    /// `(active_fill, active_fg, hover_fill)` for sidebar pills over Liquid Glass (`STYLE.md`).
    pub fn sidebar_pill_colors(self) -> (Color32, Color32, Color32) {
        let a = self.accent;
        if self.dark {
            (
                Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), 224),
                Color32::WHITE,
                Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            )
        } else {
            (
                Color32::from_rgba_unmultiplied(a.r(), a.g(), a.b(), 36),
                Color32::from_rgb(0x00, 0x52, 0xA8),
                Color32::from_rgba_unmultiplied(0, 0, 0, 15),
            )
        }
    }
}

/// Read-only snapshot of OpenExplorer (`%APPDATA%\RustPilot\prefs.json`) appearance prefs.
#[derive(Debug, Clone, Default)]
pub struct OpenExplorerPrefs {
    pub theme: Option<ThemeChoice>,
    pub liquid_glass: Option<bool>,
    pub glass_opacity: Option<f32>,
}

#[derive(Deserialize)]
struct RawRustPilotPrefs {
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    scheme: Option<String>,
    #[serde(default)]
    liquid_glass: Option<bool>,
    #[serde(default)]
    glass_opacity: Option<f32>,
}

impl OpenExplorerPrefs {
    /// Reads `%APPDATA%\RustPilot\prefs.json` (read-only) if present.
    pub fn load() -> Option<Self> {
        let config_dir = directories::BaseDirs::new()?.config_dir().to_path_buf();
        let path = config_dir.join("RustPilot").join("prefs.json");
        let text = std::fs::read_to_string(path).ok()?;
        let raw: RawRustPilotPrefs = serde_json::from_str(&text).ok()?;
        let name = raw.theme.or(raw.scheme).unwrap_or_default().to_ascii_lowercase();
        let theme = if name.contains("light") {
            Some(ThemeChoice::Light)
        } else if name.contains("dark") || name.contains("tahoe") {
            Some(ThemeChoice::Dark)
        } else {
            None
        };
        Some(Self {
            theme,
            liquid_glass: raw.liquid_glass,
            glass_opacity: raw.glass_opacity.map(|v| v.clamp(0.20, 1.00)),
        })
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
        style.animation_time = if animations { 0.10 } else { 0.0 };
        style.text_styles = [
            (TextStyle::Heading, strong(22.0)),
            (TextStyle::Body, FontId::proportional(13.5)),
            (TextStyle::Button, FontId::proportional(13.0)),
            (TextStyle::Small, FontId::proportional(11.5)),
            (TextStyle::Monospace, FontId::monospace(12.5)),
        ]
        .into();
        style.spacing.item_spacing = vec2(8.0, 7.0);
        style.spacing.button_padding = vec2(11.0, 5.0);
        style.spacing.interact_size.y = 26.0;
        // Thick borderless macOS 26 Tahoe scrollbars with reserved space so they never overlap text.
        style.spacing.scroll.floating = false;
        style.spacing.scroll.bar_width = 11.0;
        style.spacing.scroll.bar_inner_margin = 5.0;
        style.spacing.scroll.bar_outer_margin = 2.0;
        style.spacing.scroll.handle_min_length = 34.0;
        // The fade is painted in one solid colour, which would show on glass.
        style.spacing.scroll.fade.strength = 0.0;
    });
}

fn visuals(p: &Palette) -> Visuals {
    let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
    let radius = CornerRadius::same(7);

    v.panel_fill = p.background;
    v.window_fill = if p.dark {
        Color32::from_rgba_unmultiplied(0x2A, 0x2A, 0x2D, 250)
    } else {
        Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 252)
    };
    v.window_stroke = Stroke::new(1.0, p.glass_border);
    v.window_corner_radius = CornerRadius::same(12);
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 28,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 110 } else { 38 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 20,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 96 } else { 32 }),
    };
    v.menu_corner_radius = CornerRadius::same(11);
    v.extreme_bg_color = p.rail;
    v.faint_bg_color = p.hover;
    v.weak_text_color = Some(p.muted);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.error;
    v.slider_trailing_fill = true;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.5, p.accent);
    v.text_cursor.stroke = Stroke::new(1.8, p.accent);
    v.text_cursor.blink = true;

    let (btn_bg, btn_hov, btn_act, btn_rim, btn_hov_rim) = if p.dark {
        (
            Color32::from_white_alpha(18),
            Color32::from_white_alpha(30),
            Color32::from_white_alpha(40),
            Color32::from_white_alpha(24),
            p.accent.gamma_multiply(0.55),
        )
    } else {
        (
            Color32::from_black_alpha(11),
            Color32::from_black_alpha(19),
            Color32::from_black_alpha(28),
            Color32::from_black_alpha(18),
            p.accent.gamma_multiply(0.55),
        )
    };

    let w = &mut v.widgets;
    for (widget, fill, weak_fill, stroke_w, border, text) in [
        (&mut w.noninteractive, p.surface, Color32::TRANSPARENT, 0.85, p.line, p.text),
        (&mut w.inactive, btn_bg, btn_bg, 0.85, btn_rim, p.text),
        (&mut w.hovered, btn_hov, btn_hov, 1.0, btn_hov_rim, p.text),
        (&mut w.active, btn_act, btn_act, 1.5, p.accent, p.text),
        (&mut w.open, btn_hov, btn_hov, 1.0, btn_hov_rim, p.text),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = weak_fill;
        widget.bg_stroke = Stroke::new(stroke_w, border);
        widget.fg_stroke = Stroke::new(1.0, text);
        widget.corner_radius = radius;
        widget.expansion = 0.0;
    }
    v
}

/// Precomputed unit-quadrant `(cos(θ)^(2/4.6), sin(θ)^(2/4.6))` points for θ ∈ [π/2, 0].
const SQUIRCLE_QUADRANT: [(f32, f32); 11] = [
    (0.0, 1.0),
    (0.44638517, 0.99462836),
    (0.60014087, 0.97841813),
    (0.70939790, 0.95106255),
    (0.79370716, 0.91197217),
    (0.86011931, 0.86011931),
    (0.91197217, 0.79370716),
    (0.95106255, 0.70939790),
    (0.97841813, 0.60014087),
    (0.99462836, 0.44638517),
    (1.0, 0.0),
];

/// Apple continuous-curvature squircle polygon (`STYLE.md` Section 4).
pub fn squircle_points(rect: Rect, radius: f32) -> Vec<Pos2> {
    if !rect.is_positive() {
        return Vec::new();
    }
    let hw = rect.width() * 0.5;
    let hh = rect.height() * 0.5;
    let r = radius.min(hw).min(hh).max(0.0);
    if r < 0.75 {
        return vec![rect.left_top(), rect.right_top(), rect.right_bottom(), rect.left_bottom()];
    }
    let rx = (r * 1.24).min(hw);
    let ry = (r * 1.24).min(hh);
    let mut pts = Vec::with_capacity(SQUIRCLE_QUADRANT.len() * 4);
    let push_corner = |pts: &mut Vec<Pos2>, cx: f32, cy: f32, sx: f32, sy: f32, rev: bool| {
        if rev {
            for &(ux, uy) in SQUIRCLE_QUADRANT.iter().rev() {
                pts.push(Pos2::new(cx + sx * rx * ux, cy + sy * ry * uy));
            }
        } else {
            for &(ux, uy) in &SQUIRCLE_QUADRANT {
                pts.push(Pos2::new(cx + sx * rx * ux, cy + sy * ry * uy));
            }
        }
    };
    push_corner(&mut pts, rect.right() - rx, rect.top() + ry, 1.0, -1.0, false);
    push_corner(&mut pts, rect.right() - rx, rect.bottom() - ry, 1.0, 1.0, true);
    push_corner(&mut pts, rect.left() + rx, rect.bottom() - ry, -1.0, 1.0, false);
    push_corner(&mut pts, rect.left() + rx, rect.top() + ry, -1.0, -1.0, true);
    pts
}

pub fn paint_squircle_filled(p: &Painter, rect: Rect, radius: f32, fill: Color32) {
    if fill == Color32::TRANSPARENT || !rect.is_positive() {
        return;
    }
    let pts = squircle_points(rect, radius);
    if pts.len() >= 3 {
        p.add(Shape::convex_polygon(pts, fill, Stroke::NONE));
    }
}

pub fn paint_squircle_stroke(p: &Painter, rect: Rect, radius: f32, stroke: Stroke) {
    if stroke.width <= 0.0 || stroke.color == Color32::TRANSPARENT || !rect.is_positive() {
        return;
    }
    let pts =
        squircle_points(rect.shrink(stroke.width * 0.5), (radius - stroke.width * 0.5).max(0.0));
    if pts.len() >= 3 {
        p.add(Shape::closed_line(pts, stroke));
    }
}

/// Safe inset for the 1px top specular highlight on software-fallback Liquid Glass panels.
pub fn safe_glass_top_inset(width: f32, radius: f32) -> f32 {
    if !width.is_finite() || width <= 4.0 {
        return 0.0;
    }
    (radius * 0.85).min((width * 0.5 - 2.0).max(0.0))
}

/// OpenSound / macOS 26 Tahoe segmented glass capsule tabs with an animated sliding
/// elevated thumb. Every segment emits `Role::Button` + `WidgetInfo::selected` so
/// keyboard/accessibility tooling and UI tests can click any tab by its label.
pub fn draw_segmented_glass_tabs(
    ui: &mut Ui,
    id: Id,
    labels: &[&str],
    active_idx: usize,
    width: f32,
    height: f32,
    palette: Palette,
) -> Option<usize> {
    let count = labels.len().max(1);
    let (outer, _) =
        ui.allocate_exact_size(vec2(width.max(80.0), height.max(24.0)), Sense::hover());
    let rad = CornerRadius::same((outer.height() * 0.5).floor().clamp(0.0, 255.0) as u8);

    let (track_bg, track_rim) = if palette.dark {
        (Color32::from_black_alpha(64), Color32::from_white_alpha(22))
    } else {
        (Color32::from_black_alpha(16), Color32::from_black_alpha(18))
    };
    ui.painter().rect_filled(outer, rad, track_bg);
    let outer_in = outer.shrink(0.5);
    let outer_in_rad =
        CornerRadius::same((outer_in.height() * 0.5).floor().clamp(0.0, 255.0) as u8);
    ui.painter().rect_stroke(
        outer_in,
        outer_in_rad,
        Stroke::new(0.6, track_rim),
        StrokeKind::Middle,
    );

    let inner = outer.shrink(2.5);
    let seg_w = inner.width() / count as f32;
    let anim_x = ui.ctx().animate_value_with_time(id.with("seg_thumb"), active_idx as f32, 0.16);
    let thumb_r = Rect::from_min_size(
        Pos2::new(inner.left() + anim_x * seg_w, inner.top()),
        vec2(seg_w, inner.height()),
    );
    let thumb_rad = CornerRadius::same((thumb_r.height() * 0.5).floor().clamp(0.0, 255.0) as u8);

    let (thumb_bg, thumb_rim) = if palette.dark {
        (Color32::from_white_alpha(41), Color32::from_white_alpha(38))
    } else {
        (Color32::WHITE, Color32::from_black_alpha(18))
    };
    ui.painter().rect_filled(
        thumb_r.translate(vec2(0.0, 1.0)),
        thumb_rad,
        Color32::from_black_alpha(if palette.dark { 40 } else { 18 }),
    );
    ui.painter().rect_filled(thumb_r, thumb_rad, thumb_bg);
    let thumb_in = thumb_r.shrink(0.5);
    let thumb_in_rad =
        CornerRadius::same((thumb_in.height() * 0.5).floor().clamp(0.0, 255.0) as u8);
    ui.painter().rect_stroke(
        thumb_in,
        thumb_in_rad,
        Stroke::new(0.6, thumb_rim),
        StrokeKind::Middle,
    );

    let mut clicked = None;
    for (idx, &label) in labels.iter().enumerate() {
        let seg_r = Rect::from_min_size(
            Pos2::new(inner.left() + idx as f32 * seg_w, inner.top()),
            vec2(seg_w, inner.height()),
        );
        let resp = ui.interact(seg_r, id.with(("seg", idx, label)), Sense::click());
        let chosen = idx == active_idx;
        resp.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, label));
        if resp.hovered() && !chosen {
            ui.painter().rect_filled(
                seg_r,
                thumb_rad,
                if palette.dark {
                    Color32::from_white_alpha(14)
                } else {
                    Color32::from_black_alpha(10)
                },
            );
        }
        let color = if chosen || resp.hovered() { palette.text } else { palette.muted };
        let font = if chosen { strong(13.0) } else { FontId::proportional(13.0) };
        ui.painter().text(seg_r.center(), Align2::CENTER_CENTER, label, font, color);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            clicked = Some(idx);
        }
    }
    clicked
}

// ---------------------------------------------------------------------------
// OpenSound 1:1 Apple macOS 26 Tahoe Controls:
// Glass Capsules, Icon Circles, Pill Toggles, Search Pill, Volume Pill & Sliders
// ---------------------------------------------------------------------------

pub fn cap_icon(rect: Rect, max_px: f32) -> Rect {
    let side = rect.width().min(rect.height()).min(max_px);
    Rect::from_center_size(rect.center(), Vec2::splat(side))
}

pub fn draw_sf(p: &Painter, sym: SfSymbol, rect: Rect, max_px: f32, color: Color32) {
    paint_sf(p, sym, cap_icon(rect, max_px), color);
}

/// Paints a sleek macOS 26 Tahoe Liquid Glass capsule matching OpenSound 1:1.
pub fn paint_tahoe_glass_capsule(
    p: &Painter,
    rect: Rect,
    hovered: bool,
    active: bool,
    accent_fill: bool,
    palette: Palette,
) {
    if !rect.is_positive() {
        return;
    }
    let r = (rect.height() * 0.5).floor();
    let rad = CornerRadius::same(r.clamp(0.0, 255.0) as u8);
    let is_circle = (rect.width() - rect.height()).abs() < 1.5;

    if accent_fill {
        let sh_a = if palette.dark { 42 } else { 20 };
        let base = if hovered {
            Color32::from_rgb(
                palette.accent.r().saturating_add(24),
                palette.accent.g().saturating_add(24),
                palette.accent.b().saturating_add(16),
            )
        } else {
            palette.accent
        };
        if is_circle {
            p.circle_filled(rect.center() + vec2(0.0, 1.2), r, Color32::from_black_alpha(sh_a));
            p.circle_filled(rect.center(), r, base);
        } else {
            p.rect_filled(rect.translate(vec2(0.0, 1.2)), rad, Color32::from_black_alpha(sh_a));
            p.rect_filled(rect, rad, base);
        }
        return;
    }

    if liquid_glass_gl::is_gpu_enabled() {
        let params = GlassDrawParams::pill_uniform(
            r,
            palette.dark,
            liquid_glass_gl::glass_opacity(),
            palette.glass_tint,
            palette.surface,
        );
        liquid_glass_gl::paint_gpu_liquid_glass_panel(p, rect, params);
    } else {
        let (fill, rim) = if palette.dark {
            (Color32::from_rgba_unmultiplied(44, 44, 48, 224), Color32::from_white_alpha(28))
        } else {
            (Color32::from_rgba_unmultiplied(245, 245, 248, 236), Color32::from_black_alpha(24))
        };
        if is_circle {
            p.circle_filled(rect.center(), r, fill);
            p.circle_stroke(rect.center(), (r - 0.5).max(1.0), Stroke::new(0.85, rim));
        } else {
            p.rect_filled(rect, rad, fill);
            let inset_r = rect.shrink(0.5);
            let mid_rad =
                CornerRadius::same(((inset_r.height() * 0.5).floor()).clamp(0.0, 255.0) as u8);
            p.rect_stroke(inset_r, mid_rad, Stroke::new(0.85, rim), StrokeKind::Middle);
        }
    }

    if active {
        let tint_bg = Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            if palette.dark {
                if hovered { 74 } else { 54 }
            } else if hovered {
                44
            } else {
                30
            },
        );
        let rim = Color32::from_rgba_unmultiplied(
            palette.accent.r(),
            palette.accent.g(),
            palette.accent.b(),
            if palette.dark { 128 } else { 105 },
        );
        if is_circle {
            p.circle_filled(rect.center(), r, tint_bg);
            p.circle_stroke(rect.center(), (r - 0.5).max(1.0), Stroke::new(0.75, rim));
        } else {
            p.rect_filled(rect, rad, tint_bg);
            let inset_r = rect.shrink(0.5);
            let mid_rad =
                CornerRadius::same(((inset_r.height() * 0.5).floor()).clamp(0.0, 255.0) as u8);
            p.rect_stroke(inset_r, mid_rad, Stroke::new(0.75, rim), StrokeKind::Middle);
        }
    } else if hovered {
        let hov = if palette.dark {
            Color32::from_white_alpha(18)
        } else {
            Color32::from_black_alpha(12)
        };
        if is_circle {
            p.circle_filled(rect.center(), r, hov);
        } else {
            p.rect_filled(rect, rad, hov);
        }
    }
}

/// Sleek Apple macOS 26 Tahoe rounded-full capsule button (with optional SF Symbol + label).
pub fn draw_glass_capsule_button(
    ui: &mut Ui,
    sym: Option<SfSymbol>,
    label: &str,
    height: f32,
    active: bool,
    accent_fill: bool,
    palette: Palette,
) -> Response {
    draw_glass_capsule_button_sized(ui, sym, label, None, height, active, accent_fill, palette)
}

/// Variant of [`draw_glass_capsule_button`] that optionally enforces a fixed pill width so
/// right-aligned columns of badges line up on both edges.
#[allow(clippy::too_many_arguments)]
pub fn draw_glass_capsule_button_sized(
    ui: &mut Ui,
    sym: Option<SfSymbol>,
    label: &str,
    fixed_width: Option<f32>,
    height: f32,
    active: bool,
    accent_fill: bool,
    palette: Palette,
) -> Response {
    let font = if accent_fill || active { strong(12.5) } else { FontId::proportional(12.5) };
    let txt_w = if label.is_empty() {
        0.0
    } else {
        ui.painter().layout_no_wrap(label.to_owned(), font.clone(), palette.text).size().x
    };
    let icon_w = if sym.is_some() { 13.5 } else { 0.0 };
    let gap = if sym.is_some() && !label.is_empty() { 5.0 } else { 0.0 };
    let pad_x = if label.is_empty() { 0.0 } else { 11.0 };
    let auto_w = if label.is_empty() {
        height
    } else {
        (pad_x * 2.0 + icon_w + gap + txt_w).max(height + 14.0)
    };
    let w = fixed_width.unwrap_or(auto_w);
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, enabled, active, label));
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    paint_tahoe_glass_capsule(
        ui.painter(),
        rect,
        enabled && resp.hovered(),
        active,
        accent_fill && enabled,
        palette,
    );

    let fg = if !enabled {
        palette.muted
    } else if accent_fill {
        palette.on_accent
    } else if active {
        if palette.dark { Color32::from_rgb(0x6C, 0xB8, 0xFF) } else { palette.accent }
    } else if resp.hovered() {
        palette.text
    } else {
        palette.text.gamma_multiply(0.90)
    };

    let clip = rect.shrink2(vec2(6.0, 0.0)).intersect(ui.clip_rect());
    if let Some(s) = sym {
        if label.is_empty() {
            draw_sf(ui.painter(), s, rect, (height * 0.54).min(14.5), fg);
        } else {
            let content_w = (icon_w + gap + txt_w).min((rect.width() - 12.0).max(0.0));
            let start_x = rect.center().x - content_w * 0.5;
            let ic_r = Rect::from_center_size(
                Pos2::new(start_x + icon_w * 0.5, rect.center().y),
                Vec2::splat(icon_w),
            );
            draw_sf(ui.painter(), s, ic_r, 13.0, fg);
            ui.painter().with_clip_rect(clip).text(
                Pos2::new(start_x + icon_w + gap, rect.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                fg,
            );
        }
    } else if !label.is_empty() {
        ui.painter().with_clip_rect(clip).text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    }
    resp
}

/// Sleek Apple macOS 26 Tahoe circular icon button using an SF Symbol.
pub fn draw_glass_icon_circle(
    ui: &mut Ui,
    sym: SfSymbol,
    name: &str,
    size: f32,
    active: bool,
    accent_fill: bool,
    palette: Palette,
) -> Response {
    let icon_px = (size * 0.5).clamp(9.5, 14.5);
    let enabled = ui.is_enabled();
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, name));
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    paint_tahoe_glass_capsule(
        ui.painter(),
        rect,
        enabled && resp.hovered(),
        active,
        accent_fill && enabled,
        palette,
    );
    let fg = if !enabled {
        palette.muted
    } else if accent_fill {
        palette.on_accent
    } else if active {
        palette.accent
    } else if resp.hovered() {
        palette.text
    } else {
        palette.text.gamma_multiply(0.88)
    };
    draw_sf(ui.painter(), sym, rect, icon_px, fg);
    resp
}

/// Authentic macOS 26 Tahoe animated pill switch (`36×20`) with label.
pub fn draw_pill_toggle(
    ui: &mut Ui,
    id: Id,
    label: &str,
    value: &mut bool,
    palette: Palette,
) -> Response {
    let enabled = ui.is_enabled();
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let (rect, mut sw_resp) = ui.allocate_exact_size(vec2(34.0, 19.0), Sense::click());
        sw_resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, enabled, *value, label));
        if enabled && sw_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if enabled && sw_resp.clicked() {
            *value = !*value;
            changed = true;
        }
        let t = ui.ctx().animate_bool_with_time(id, *value, 0.12);
        let off = if palette.dark {
            Color32::from_rgb(0x3A, 0x3A, 0x3E)
        } else {
            Color32::from_rgb(0xCC, 0xCC, 0xD2)
        };
        let on = palette.accent;
        let m = |a: u8, b: u8| {
            (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8
        };
        let bg = Color32::from_rgb(m(off.r(), on.r()), m(off.g(), on.g()), m(off.b(), on.b()));
        let r = CornerRadius::same(10);
        ui.painter().rect_filled(rect, r, bg);
        ui.painter().rect_stroke(
            rect,
            r,
            Stroke::new(
                0.8,
                if palette.dark {
                    Color32::from_white_alpha(28)
                } else {
                    Color32::from_black_alpha(18)
                },
            ),
            StrokeKind::Inside,
        );
        let cx = egui::lerp((rect.left() + 9.5)..=(rect.right() - 9.5), t);
        let center = Pos2::new(cx, rect.center().y);
        ui.painter().circle_filled(
            Pos2::new(center.x, center.y + 0.8),
            7.2,
            Color32::from_black_alpha(44),
        );
        ui.painter().circle_filled(center, 7.2, Color32::WHITE);

        if !label.is_empty() {
            let lbl_resp = ui.add(
                egui::Label::new(egui::RichText::new(label).color(if enabled {
                    palette.text
                } else {
                    palette.muted
                }))
                .sense(Sense::click()),
            );
            if enabled && lbl_resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if enabled && lbl_resp.clicked() {
                *value = !*value;
                changed = true;
            }
        }
        if changed {
            sw_resp.mark_changed();
        }
        sw_resp
    })
    .inner
}

/// OpenSound 1:1 rounded-full Liquid Glass search pill with SF MagnifyingGlass & Xmark clear.
pub fn draw_search_pill(
    ui: &mut Ui,
    id: Id,
    text: &mut String,
    hint: &str,
    width: f32,
    palette: Palette,
) -> Response {
    let safe_w = width.max(96.0);
    let (fr, _) = ui.allocate_exact_size(vec2(safe_w, 28.0), Sense::hover());
    let focused = ui.ctx().memory(|m| m.has_focus(id));
    let hovered = ui.rect_contains_pointer(fr);
    let bg =
        if palette.dark { Color32::from_white_alpha(16) } else { Color32::from_black_alpha(10) };
    let (rim, rim_w) = if focused {
        (palette.accent, 1.5)
    } else if hovered {
        (palette.accent.gamma_multiply(0.55), 1.0)
    } else if palette.dark {
        (Color32::from_white_alpha(26), 0.85)
    } else {
        (Color32::from_black_alpha(20), 0.85)
    };
    let rad = CornerRadius::same(14);
    ui.painter().rect_filled(fr, rad, bg);
    ui.painter().rect_stroke(
        fr.shrink(0.5),
        CornerRadius::same(13),
        Stroke::new(rim_w, rim),
        StrokeKind::Middle,
    );

    let mag_r =
        Rect::from_min_size(Pos2::new(fr.left() + 8.0, fr.center().y - 6.0), Vec2::splat(12.0));
    draw_sf(ui.painter(), SfSymbol::MagnifyingGlass, mag_r, 12.0, palette.muted);

    let clear_space = if text.is_empty() { 8.0 } else { 22.0 };
    let edit_r = Rect::from_min_max(
        Pos2::new(mag_r.right() + 5.0, fr.top() + 2.0),
        Pos2::new((fr.right() - clear_space).max(mag_r.right() + 24.0), fr.bottom() - 2.0),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(edit_r)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let resp = child.add(
        TextEdit::singleline(text)
            .id(id)
            .frame(egui::Frame::NONE)
            .desired_width(edit_r.width())
            .align(egui::Align2::LEFT_CENTER)
            .hint_text(egui::RichText::new(hint).size(12.0).color(palette.muted)),
    );

    if !text.is_empty() {
        let clr_r =
            Rect::from_center_size(Pos2::new(fr.right() - 12.0, fr.center().y), Vec2::splat(16.0));
        let clr_resp = ui.interact(clr_r, id.with("clear"), Sense::click());
        if clr_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        draw_sf(
            ui.painter(),
            SfSymbol::Xmark,
            clr_r,
            9.5,
            if clr_resp.hovered() { palette.text } else { palette.muted },
        );
        if clr_resp.clicked() {
            text.clear();
        }
    }
    resp
}

/// High-contrast macOS 26 Tahoe progress bar with readable dual-clipped label text.
pub fn progress_bar(ui: &mut Ui, palette: Palette, fraction: f32, text: &str, width: f32) -> Response {
    let frac = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    let h = 20.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width.max(40.0), h), Sense::hover());
    let r = h * 0.5;
    let painter = ui.painter();
    paint_squircle_filled(painter, rect, r, palette.rail);
    let rim = if palette.dark {
        Color32::from_white_alpha(20)
    } else {
        Color32::from_black_alpha(16)
    };
    painter.rect_stroke(
        rect.shrink(0.5),
        CornerRadius::same(r.floor().clamp(0.0, 255.0) as u8),
        Stroke::new(0.75, rim),
        StrokeKind::Middle,
    );
    let fill_w = if frac > 0.0 { (rect.width() * frac).max(h.min(rect.width())) } else { 0.0 };
    let fill_rect = Rect::from_min_size(rect.min, vec2(fill_w, rect.height()));
    if fill_w > 0.5 {
        paint_squircle_filled(painter, fill_rect, r, palette.accent);
    }
    if !text.is_empty() {
        let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(11.5), palette.text);
        let text_pos = Pos2::new(rect.left() + 10.0, rect.center().y - galley.size().y * 0.5);
        // Unfilled portion in crisp body text color.
        painter.with_clip_rect(rect.intersect(ui.clip_rect())).galley(
            text_pos,
            galley.clone(),
            palette.text,
        );
        // Filled portion in crisp high-contrast on_accent color.
        if fill_w > 0.5 {
            painter
                .with_clip_rect(fill_rect.intersect(ui.clip_rect()))
                .galley(text_pos, galley, palette.on_accent);
        }
    }
    resp
}

/// Output of OpenSound's macOS Tahoe thick capsule volume pill (`draw_tahoe_volume_pill`).
#[derive(Debug, Clone, Copy, Default)]
pub struct VolumePillResult {
    pub volume_changed: bool,
    pub mute_toggled: bool,
}

/// Crisp filled vector macOS speaker glyph with dynamic sound wave arcs (0/1/2/3 waves or slash).
pub fn draw_vector_speaker_glyph(
    p: &Painter,
    center: Pos2,
    vol_frac: f32,
    muted: bool,
    color: Color32,
) {
    let waves: usize = if muted || vol_frac <= 0.004 {
        0
    } else if vol_frac < 0.35 {
        1
    } else if vol_frac < 0.70 {
        2
    } else {
        3
    };
    let shift_x = match waves {
        0 if !muted => 0.8,
        0 => 0.2,
        1 => -0.6,
        2 => -1.3,
        _ => -2.0,
    };
    let cx = center.x + shift_x;
    let cy = center.y;

    let base_r = Rect::from_min_max(Pos2::new(cx - 5.2, cy - 2.2), Pos2::new(cx - 2.3, cy + 2.2));
    p.rect_filled(base_r, CornerRadius::same(1), color);

    let cone_pts = vec![
        Pos2::new(cx - 3.0, cy - 2.2),
        Pos2::new(cx + 0.5, cy - 5.0),
        Pos2::new(cx + 1.1, cy - 4.7),
        Pos2::new(cx + 1.1, cy + 4.7),
        Pos2::new(cx + 0.5, cy + 5.0),
        Pos2::new(cx - 3.0, cy + 2.2),
    ];
    p.add(Shape::convex_polygon(cone_pts, color, Stroke::NONE));

    if muted {
        p.line_segment(
            [Pos2::new(cx - 5.4, cy - 5.2), Pos2::new(cx + 5.2, cy + 5.2)],
            Stroke::new(1.7, color),
        );
    } else if waves > 0 {
        let origin = Pos2::new(cx + 0.6, cy);
        let radii = [2.7f32, 4.7f32, 6.7f32];
        let max_angles = [0.68f32, 0.78f32, 0.86f32];
        for w in 0..waves {
            let rad = radii[w];
            let half_a = max_angles[w];
            const SEGS: usize = 8;
            let mut pts = Vec::with_capacity(SEGS + 1);
            for s in 0..=SEGS {
                let t = s as f32 / SEGS as f32;
                let a = -half_a + t * (half_a * 2.0);
                pts.push(Pos2::new(origin.x + rad * a.cos(), origin.y + rad * a.sin()));
            }
            p.add(Shape::line(pts, Stroke::new(1.35, color)));
        }
    }
}

fn paint_volume_pill_crescent(
    p: &Painter,
    rect: Rect,
    fill_w: f32,
    fill_col: Color32,
    border_col: Option<Color32>,
) {
    let h = rect.height();
    let r = h * 0.5;
    let cy = rect.center().y;
    let c1_x = rect.left() + r;
    let c2_x = rect.left() + fill_w - r;
    let d = (r - fill_w * 0.5).clamp(0.0, r - 1e-4);
    let alpha = (d / r).clamp(0.0, 1.0).acos();
    if !alpha.is_finite() || alpha <= 1e-4 {
        return;
    }

    const SEGS: usize = 14;
    let mut pts = Vec::with_capacity(SEGS * 2 + 2);
    for i in 0..=SEGS {
        let t = i as f32 / SEGS as f32;
        let theta = -alpha + t * (alpha * 2.0);
        pts.push(Pos2::new(c2_x + r * theta.cos(), cy + r * theta.sin()));
    }
    for i in 1..SEGS {
        let t = i as f32 / SEGS as f32;
        let theta = std::f32::consts::PI - alpha + t * (alpha * 2.0);
        pts.push(Pos2::new(c1_x + r * theta.cos(), cy + r * theta.sin()));
    }
    if pts.len() >= 3 {
        p.add(Shape::convex_polygon(pts.clone(), fill_col, Stroke::NONE));
        if let Some(bcol) = border_col {
            p.add(Shape::closed_line(pts, Stroke::new(0.85, bcol)));
        }
    }
}

/// Authentic macOS 26 Tahoe thick white capsule volume pill (1:1 port from OpenSound):
/// 24px height, pure white linear fill down to 0%, dynamic vector speaker cap, scroll ±5%, clean SF %.
pub fn draw_tahoe_volume_pill(
    ui: &mut Ui,
    id: Id,
    volume_pct: &mut u8,
    muted: &mut bool,
    width: f32,
    show_inline_pct: bool,
    palette: Palette,
) -> VolumePillResult {
    let mut out = VolumePillResult::default();
    let h = 24.0f32;
    let pct_w = if show_inline_pct { 36.0 } else { 0.0 };
    let pill_w = (width - pct_w).max(64.0);
    let total_w = pill_w + pct_w;

    let (full_r, _) = ui.allocate_exact_size(vec2(total_w, h), Sense::hover());
    let rect = Rect::from_min_size(full_r.min, vec2(pill_w, h));
    let cap_r = Rect::from_min_size(rect.min, vec2(h + 2.0, h));

    let resp = ui.interact(rect, id, Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    if resp.dragged()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        if *muted {
            *muted = false;
            out.mute_toggled = true;
        }
        let next =
            (((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) * 100.0).round() as u8;
        if next != *volume_pct {
            *volume_pct = next;
            out.volume_changed = true;
        }
    } else if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        if cap_r.contains(pos) {
            *muted = !*muted;
            out.mute_toggled = true;
        } else {
            if *muted {
                *muted = false;
                out.mute_toggled = true;
            }
            let next = (((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0) * 100.0)
                .round() as u8;
            if next != *volume_pct {
                *volume_pct = next;
                out.volume_changed = true;
            }
        }
    }

    if resp.hovered() {
        let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll_y.abs() > 0.5 {
            let next = if scroll_y > 0.0 {
                (*volume_pct).saturating_add(5).min(100)
            } else {
                (*volume_pct).saturating_sub(5)
            };
            if *muted && scroll_y > 0.0 {
                *muted = false;
                out.mute_toggled = true;
            }
            if next != *volume_pct {
                *volume_pct = next;
                out.volume_changed = true;
            }
        }
    }

    let eff_frac = if *muted { 0.0 } else { f32::from((*volume_pct).min(100)) / 100.0 };
    let fill_w = (rect.width() * eff_frac).clamp(0.0, rect.width());
    let rad = CornerRadius::same((h * 0.5).floor() as u8);
    let inset_rad = CornerRadius::same(((h - 1.0) * 0.5).floor() as u8);

    let (track_bg, track_border) = if palette.dark {
        (Color32::from_white_alpha(24), Color32::from_white_alpha(30))
    } else {
        (Color32::from_black_alpha(18), Color32::from_black_alpha(26))
    };
    ui.painter().rect_filled(rect, rad, track_bg);
    ui.painter().rect_stroke(
        rect.shrink(0.5),
        inset_rad,
        Stroke::new(1.0, track_border),
        StrokeKind::Middle,
    );

    if fill_w >= h {
        let fill_r = Rect::from_min_size(rect.min, vec2(fill_w, h));
        if palette.dark {
            ui.painter().rect_filled(
                fill_r,
                rad,
                Color32::from_rgba_unmultiplied(255, 255, 255, 238),
            );
        } else {
            ui.painter().rect_filled(fill_r, rad, Color32::WHITE);
            ui.painter().rect_stroke(
                fill_r.shrink(0.5),
                inset_rad,
                Stroke::new(1.0, Color32::from_black_alpha(28)),
                StrokeKind::Middle,
            );
        }
    } else if fill_w > 0.5 {
        let fill_col = if palette.dark {
            Color32::from_rgba_unmultiplied(255, 255, 255, 238)
        } else {
            Color32::WHITE
        };
        let border_col = (!palette.dark).then_some(Color32::from_black_alpha(28));
        paint_volume_pill_crescent(ui.painter(), rect, fill_w, fill_col, border_col);
    }

    let fill_covers_speaker = fill_w >= h * 0.52;
    let icon_col = if fill_covers_speaker {
        Color32::from_rgba_unmultiplied(20, 20, 24, 210)
    } else if palette.dark {
        palette.text.gamma_multiply(0.85)
    } else {
        palette.muted
    };
    let cap_center = Pos2::new(rect.left() + h * 0.5, rect.center().y);
    draw_vector_speaker_glyph(ui.painter(), cap_center, eff_frac, *muted, icon_col);

    if show_inline_pct {
        let pct_str = if *muted { "Mute".to_owned() } else { format!("{}%", *volume_pct) };
        ui.painter().text(
            Pos2::new(full_r.right() - 2.0, full_r.center().y),
            Align2::RIGHT_CENTER,
            &pct_str,
            FontId::proportional(11.5),
            palette.muted,
        );
    }

    let tip = if *muted {
        "Volume: Muted (click speaker to unmute)".to_owned()
    } else {
        format!("Volume: {}% (click speaker to mute, scroll to adjust)", *volume_pct)
    };
    resp.on_hover_text(tip);
    out
}

/// Clean Apple macOS Tahoe horizontal slider (thin capsule track + crisp white thumb).
pub fn draw_tahoe_slider(
    ui: &mut Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    width: f32,
    palette: Palette,
) -> Response {
    let safe_w = width.max(32.0);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(safe_w, 20.0), Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(1e-5);
    if (resp.clicked() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let frac = ((pos.x - (rect.left() + 7.0)) / (rect.width() - 14.0).max(1.0)).clamp(0.0, 1.0);
        let nv = min + frac * span;
        if (nv - *value).abs() > 1e-4 {
            *value = nv;
            resp.mark_changed();
        }
    }
    let frac = ((*value - min) / span).clamp(0.0, 1.0);
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 4.0, rect.center().y - 3.0),
        Pos2::new(rect.right() - 4.0, rect.center().y + 3.0),
    );
    let track_bg =
        if palette.dark { Color32::from_white_alpha(26) } else { Color32::from_black_alpha(22) };
    ui.painter().rect_filled(track, CornerRadius::same(3), track_bg);
    let lo_x = track.left() + 4.0;
    let hi_x = (track.right() - 4.0).max(lo_x);
    let thumb_x = egui::lerp(lo_x..=hi_x, frac);
    ui.painter().rect_filled(
        Rect::from_min_max(track.min, Pos2::new(thumb_x, track.bottom())),
        CornerRadius::same(3),
        palette.accent,
    );
    let tr = if resp.hovered() || resp.dragged() { 7.5 } else { 6.5 };
    ui.painter().circle_filled(
        Pos2::new(thumb_x, rect.center().y + 0.7),
        tr,
        Color32::from_black_alpha(44),
    );
    ui.painter().circle_filled(Pos2::new(thumb_x, rect.center().y), tr, Color32::WHITE);
    resp
}

/// Paint a unified floating Liquid Glass container pill (OpenSound grouped transport/mode pill).
pub fn paint_grouped_glass_pill(p: &Painter, rect: Rect, palette: Palette) {
    let r = (rect.height() * 0.5).floor();
    glass::paint_pill(p, rect, palette, r);
}

/// Output of OS-DPI-locked macOS Tahoe Traffic Lights (`STYLE.md` Section 7).
#[derive(Debug, Clone, Copy)]
pub struct TrafficLightsOutput {
    pub rect: Rect,
    pub close_clicked: bool,
}

pub fn draw_macos_traffic_lights(
    ui: &mut egui::Ui,
    id: egui::Id,
    is_dark: bool,
    window_focused: bool,
    row_height: f32,
) -> TrafficLightsOutput {
    let inv_z = 1.0 / ui.ctx().zoom_factor().max(0.5);
    let radius = 5.2 * inv_z;
    let spacing = 17.5 * inv_z;
    let cluster_w = 48.0 * inv_z;

    let h = row_height.max(16.0 * inv_z);
    let (_, alloc_rect) = ui.allocate_space(Vec2::new(cluster_w, h));
    let cy = alloc_rect.center().y;
    let cx0 = alloc_rect.left() + 6.2 * inv_z;
    let centers =
        [Pos2::new(cx0, cy), Pos2::new(cx0 + spacing, cy), Pos2::new(cx0 + spacing * 2.0, cy)];

    let hit_size = Vec2::new(14.0 * inv_z, 15.0 * inv_z);
    let close_rect = Rect::from_center_size(centers[0], hit_size);
    let min_rect = Rect::from_center_size(centers[1], hit_size);
    let max_rect = Rect::from_center_size(centers[2], hit_size);
    let cluster_rect = close_rect.union(max_rect);

    let cluster_resp = ui.interact(cluster_rect, id.with("cluster"), egui::Sense::hover());
    let close_resp = ui.interact(close_rect, id.with("close"), egui::Sense::click());
    let min_resp = ui.interact(min_rect, id.with("min"), egui::Sense::click());
    let max_resp = ui.interact(max_rect, id.with("max"), egui::Sense::click());

    let ctx = ui.ctx();
    let ptr_in = |r: Rect| {
        ctx.input(|i| {
            i.pointer.has_pointer() && i.pointer.hover_pos().is_some_and(|p| r.contains(p))
        })
    };
    let close_hov = ptr_in(close_rect) && close_resp.hovered();
    let min_hov = ptr_in(min_rect) && min_resp.hovered();
    let max_hov = ptr_in(max_rect) && max_resp.hovered();
    let cluster_hov =
        close_hov || min_hov || max_hov || (ptr_in(cluster_rect) && cluster_resp.hovered());

    let dot_hov = [close_hov, min_hov, max_hov];
    let hov_t = [
        ctx.animate_bool_with_time(id.with("h0"), dot_hov[0], 0.08),
        ctx.animate_bool_with_time(id.with("h1"), dot_hov[1], 0.08),
        ctx.animate_bool_with_time(id.with("h2"), dot_hov[2], 0.08),
    ];
    let show_colors = window_focused || cluster_hov;
    let color_t = ctx.animate_bool_with_time(id.with("fc"), show_colors, 0.10);

    let (inact_fill, inact_glyph) = if is_dark {
        (
            Color32::from_rgba_premultiplied(64, 64, 68, 185),
            Color32::from_rgba_unmultiplied(186, 186, 192, 168),
        )
    } else {
        (Color32::from_black_alpha(38), Color32::from_rgba_unmultiplied(84, 84, 90, 152))
    };
    let glyph_alpha: u8 = if is_dark { 184 } else { 173 };

    let lerp_c = |a: Color32, b: Color32, t: f32| {
        let t = t.clamp(0.0, 1.0);
        let m = |u: u8, v: u8| {
            (f32::from(u) + (f32::from(v) - f32::from(u)) * t).round().clamp(0.0, 255.0) as u8
        };
        Color32::from_rgba_premultiplied(
            m(a.r(), b.r()),
            m(a.g(), b.g()),
            m(a.b(), b.b()),
            m(a.a(), b.a()),
        )
    };

    let specs = [
        (
            centers[0],
            Color32::from_rgb(0xFF, 0x5F, 0x57),
            Color32::from_rgba_unmultiplied(0x4D, 0x00, 0x00, glyph_alpha),
            close_resp.is_pointer_button_down_on(),
        ),
        (
            centers[1],
            Color32::from_rgb(0xFE, 0xBC, 0x2E),
            Color32::from_rgba_unmultiplied(0x7A, 0x43, 0x00, glyph_alpha),
            min_resp.is_pointer_button_down_on(),
        ),
        (
            centers[2],
            Color32::from_rgb(0x28, 0xC8, 0x40),
            Color32::from_rgba_unmultiplied(0x00, 0x52, 0x0E, glyph_alpha),
            max_resp.is_pointer_button_down_on(),
        ),
    ];

    let p = ui.painter();
    for (idx, (center, act_fill, act_glyph, pressed)) in specs.into_iter().enumerate() {
        let mut fill = lerp_c(inact_fill, act_fill, color_t);
        if pressed {
            fill = Color32::from_rgba_premultiplied(
                (f32::from(fill.r()) * 0.84) as u8,
                (f32::from(fill.g()) * 0.84) as u8,
                (f32::from(fill.b()) * 0.84) as u8,
                fill.a(),
            );
        }
        p.circle_filled(center, radius, fill);
        if !is_dark && color_t > 0.01 {
            let rw = 0.5 * inv_z;
            p.circle_stroke(
                center,
                radius - rw * 0.5,
                Stroke::new(rw, Color32::from_black_alpha(26).gamma_multiply(color_t)),
            );
        }
        if hov_t[idx] > 0.01 {
            let gcol = lerp_c(inact_glyph, act_glyph, color_t).gamma_multiply(hov_t[idx]);
            match idx {
                0 => {
                    let d = 2.1 * inv_z;
                    let st = Stroke::new(1.05 * inv_z, gcol);
                    p.line_segment(
                        [
                            Pos2::new(center.x - d, center.y - d),
                            Pos2::new(center.x + d, center.y + d),
                        ],
                        st,
                    );
                    p.line_segment(
                        [
                            Pos2::new(center.x + d, center.y - d),
                            Pos2::new(center.x - d, center.y + d),
                        ],
                        st,
                    );
                }
                1 => {
                    let w = 2.5 * inv_z;
                    p.line_segment(
                        [Pos2::new(center.x - w, center.y), Pos2::new(center.x + w, center.y)],
                        Stroke::new(1.10 * inv_z, gcol),
                    );
                }
                _ => {
                    let d = 2.3 * inv_z;
                    let st = Stroke::new(1.05 * inv_z, gcol);
                    p.line_segment(
                        [Pos2::new(center.x - d, center.y), Pos2::new(center.x + d, center.y)],
                        st,
                    );
                    p.line_segment(
                        [Pos2::new(center.x, center.y - d), Pos2::new(center.x, center.y + d)],
                        st,
                    );
                }
            }
        }
    }

    let close_clicked = close_resp.clicked();
    if min_resp.clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    } else if max_resp.clicked() {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
    }

    TrafficLightsOutput { rect: cluster_rect, close_clicked }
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
            let mut backdrops = vec![p.background, p.depth, p.crest];
            for ground in [p.background, p.depth, p.crest] {
                backdrops.extend(p.glows.map(|glow| over(ground, glow)));
            }
            for backdrop in backdrops {
                let surface = over(backdrop, p.surface);
                let glass = over(backdrop, p.glass_tint);
                let places = [
                    backdrop,
                    surface,
                    glass,
                    over(surface, p.hover),
                    over(surface, p.rail),
                    over(backdrop, p.rail),
                    over(backdrop, p.window),
                    over(surface, p.raised),
                    over(over(backdrop, p.window), p.raised),
                ];
                for place in places {
                    for text in [p.text, p.muted, p.warning, p.error, p.live] {
                        let ratio = contrast(text, place);
                        assert!(ratio >= 4.5, "{text:?} on {place:?} is only {ratio:.2}");
                    }
                }
            }
            for wp in [[0.15, 0.25, 0.45], [0.85, 0.80, 0.72]] {
                let canvas = p.canvas_bg(true, Some(wp));
                assert!(contrast(p.text, canvas) >= 4.5);
                assert!(contrast(p.muted, canvas) >= 4.5);
            }
            let (pill_bg, pill_fg, _) = p.sidebar_pill_colors();
            let pill_on_glass = over(p.glass_tint, pill_bg);
            assert!(
                contrast(pill_fg, pill_on_glass) >= 4.5,
                "sidebar active pill contrast too low"
            );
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
