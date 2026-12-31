//! OpenExplorer / OpenSound `STYLE.md` macOS 26 Tahoe Design System:
//! Dark & Light color tokens, Apple HIG continuous squircles, OS-DPI-locked
//! macOS traffic lights, OpenExplorer live theme sync, and egui visuals.

use eframe::egui::{
    self, Align2, Color32, Context, CornerRadius, CursorIcon, FontFamily, FontId, Id, Painter,
    Pos2, Rect, Role, Sense, Shape, Stroke, StrokeKind, TextStyle, Theme, Ui, Vec2, Visuals,
    WidgetInfo, vec2,
};
use serde::Deserialize;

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
            (TextStyle::Heading, strong(23.0)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Button, FontId::proportional(13.5)),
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
    let radius = CornerRadius::same(9);

    v.panel_fill = p.background;
    v.window_fill = p.window;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(14);
    v.menu_corner_radius = CornerRadius::same(12);
    v.extreme_bg_color = p.rail;
    v.faint_bg_color = p.hover;
    v.weak_text_color = Some(p.muted);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warning;
    v.error_fg_color = p.error;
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
    w.inactive.bg_fill = p.rail;
    w.inactive.bg_stroke.color = p.line;
    v
}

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
    const SEG: usize = 10;
    const INV_N: f32 = 2.0 / 4.6;
    let mut pts = Vec::with_capacity((SEG + 1) * 4);
    let push_corner =
        |pts: &mut Vec<Pos2>, cx: f32, cy: f32, sx: f32, sy: f32, a0: f32, a1: f32| {
            for i in 0..=SEG {
                let t = i as f32 / SEG as f32;
                let theta = a0 + (a1 - a0) * t;
                let x = cx + sx * rx * theta.cos().abs().powf(INV_N);
                let y = cy + sy * ry * theta.sin().abs().powf(INV_N);
                pts.push(Pos2::new(x, y));
            }
        };
    push_corner(
        &mut pts,
        rect.right() - rx,
        rect.top() + ry,
        1.0,
        -1.0,
        std::f32::consts::FRAC_PI_2,
        0.0,
    );
    push_corner(
        &mut pts,
        rect.right() - rx,
        rect.bottom() - ry,
        1.0,
        1.0,
        0.0,
        std::f32::consts::FRAC_PI_2,
    );
    push_corner(
        &mut pts,
        rect.left() + rx,
        rect.bottom() - ry,
        -1.0,
        1.0,
        std::f32::consts::FRAC_PI_2,
        0.0,
    );
    push_corner(
        &mut pts,
        rect.left() + rx,
        rect.top() + ry,
        -1.0,
        -1.0,
        0.0,
        std::f32::consts::FRAC_PI_2,
    );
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
