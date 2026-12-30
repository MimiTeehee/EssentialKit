//! OpenExplorer-matched Apple HIG continuous squircles, Liquid Glass surfaces,
//! macOS Tahoe traffic lights, pill toggles, sliders, overlay scrollbars,
//! scroll edge fades, and frameless window drag/resize helpers.

use egui::{
    Color32, CornerRadius, CursorIcon, Painter, Pos2, Rect, ResizeDirection, Shape, Stroke,
    StrokeKind, Vec2, ViewportCommand,
};

use crate::liquid_glass_gl::{self, GlassDrawParams};
use crate::sf_svg::{SfSymbol, paint_sf};

/// Generates polygon vertices for an Apple continuous-curvature squircle.
pub fn squircle_points(rect: Rect, radius: f32) -> Vec<Pos2> {
    if !rect.is_positive() {
        return Vec::new();
    }
    let hw = rect.width() * 0.5;
    let hh = rect.height() * 0.5;
    let r = radius.min(hw).min(hh).max(0.0);
    if r < 0.75 {
        return vec![
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ];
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
    let pts = squircle_points(
        rect.shrink(stroke.width * 0.5),
        (radius - stroke.width * 0.5).max(0.0),
    );
    if pts.len() >= 3 {
        p.add(Shape::closed_line(pts, stroke));
    }
}

pub fn paint_liquid_glass_panel(
    p: &Painter,
    rect: Rect,
    params: GlassDrawParams,
    border_fallback: Color32,
    glass_enabled: bool,
) {
    if !rect.is_positive() {
        return;
    }
    if glass_enabled {
        liquid_glass_gl::paint_gpu_liquid_glass_panel(p, rect, params);
    } else {
        p.add(build_fallback_glass_shape(rect, params, border_fallback));
    }
}

/// Paints a Liquid Glass (or solid squircle fallback) surface into a pre-allocated `Shape::Noop`
/// slot so floating pills and popovers match their exact post-layout rect with zero 1-frame jitter.
pub fn paint_liquid_glass_panel_at(
    p: &Painter,
    slot_idx: egui::layers::ShapeIdx,
    rect: Rect,
    params: GlassDrawParams,
    border_fallback: Color32,
    glass_enabled: bool,
) {
    if !rect.is_positive() {
        return;
    }
    if glass_enabled {
        liquid_glass_gl::paint_gpu_liquid_glass_panel_at(p, slot_idx, rect, params);
    } else {
        p.set(
            slot_idx,
            build_fallback_glass_shape(rect, params, border_fallback),
        );
    }
}

fn build_fallback_glass_shape(
    rect: Rect,
    params: GlassDrawParams,
    border_fallback: Color32,
) -> Shape {
    let mut shapes = Vec::new();
    if params.elevated {
        let (far_a, near_a) = if params.is_dark { (64, 48) } else { (24, 16) };
        let pts_far = squircle_points(
            rect.translate(Vec2::new(0.0, 8.0)).expand(4.0),
            params.radius + 4.0,
        );
        if pts_far.len() >= 3 {
            shapes.push(Shape::convex_polygon(
                pts_far,
                Color32::from_black_alpha(far_a),
                Stroke::NONE,
            ));
        }
        let pts_near = squircle_points(
            rect.translate(Vec2::new(0.0, 3.0)).expand(1.0),
            params.radius + 1.0,
        );
        if pts_near.len() >= 3 {
            shapes.push(Shape::convex_polygon(
                pts_near,
                Color32::from_black_alpha(near_a),
                Stroke::NONE,
            ));
        }
    }
    let fill_pts = squircle_points(rect, params.radius);
    if fill_pts.len() >= 3 {
        shapes.push(Shape::convex_polygon(fill_pts, params.tint, Stroke::NONE));
    }
    let stroke_pts = squircle_points(rect.shrink(0.5), (params.radius - 0.5).max(0.0));
    if stroke_pts.len() >= 3 {
        shapes.push(Shape::closed_line(
            stroke_pts,
            Stroke::new(1.0, border_fallback),
        ));
    }
    let top_hi = if params.is_dark {
        Color32::from_white_alpha(26)
    } else {
        Color32::from_white_alpha(90)
    };
    let inset = (params.radius * 0.65).clamp(4.0, rect.width() * 0.35);
    shapes.push(Shape::line_segment(
        [
            Pos2::new(rect.left() + inset, rect.top() + 0.8),
            Pos2::new(rect.right() - inset, rect.top() + 0.8),
        ],
        Stroke::new(1.0, top_hi),
    ));
    Shape::Vec(shapes)
}

/// Apple visionOS 26 continuous squircle checkbox + authentic SF `checkmark`.
pub fn draw_checkbox(
    p: &Painter,
    rect: Rect,
    checked: bool,
    bg_color: Color32,
    border_color: Color32,
    check_color: Color32,
) {
    let r = rect.shrink(0.5);
    let rad = (r.width() * 0.30).clamp(3.5, 5.5);
    if checked {
        paint_squircle_filled(p, r, rad, bg_color);
        paint_squircle_stroke(p, r, rad, Stroke::new(1.1, bg_color));
        paint_sf(p, SfSymbol::Checkmark, r.shrink(2.2), check_color);
    } else {
        paint_squircle_stroke(p, r, rad, Stroke::new(1.25, border_color));
    }
}

/// Sleek OpenExplorer / macOS Tahoe animated pill toggle switch.
pub fn draw_pill_toggle(
    ui: &mut egui::Ui,
    id: egui::Id,
    value: &mut bool,
    on_color: Color32,
    off_color: Color32,
) -> egui::Response {
    let desired = Vec2::new(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.clicked() {
        *value = !*value;
        resp.mark_changed();
    }

    let t = ui.ctx().animate_bool_with_time(id, *value, 0.12);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    let bg = Color32::from_rgb(
        mix(off_color.r(), on_color.r()),
        mix(off_color.g(), on_color.g()),
        mix(off_color.b(), on_color.b()),
    );

    let radius = CornerRadius::same(10);
    ui.painter().rect_filled(rect, radius, bg);
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, Color32::from_white_alpha(38)),
        StrokeKind::Inside,
    );

    let knob_r = 7.5;
    let cx = egui::lerp((rect.left() + 10.0)..=(rect.right() - 10.0), t);
    let center = Pos2::new(cx, rect.center().y);
    ui.painter().circle_filled(
        Pos2::new(center.x, center.y + 0.8),
        knob_r,
        Color32::from_black_alpha(46),
    );
    ui.painter().circle_filled(center, knob_r, Color32::WHITE);

    resp
}

/// Sleek OpenExplorer horizontal slider with Tahoe accent fill & circular thumb.
pub fn draw_fp_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    width: f32,
    accent: Color32,
    track_bg: Color32,
) -> egui::Response {
    let (rect, mut resp) =
        ui.allocate_exact_size(Vec2::new(width, 20.0), egui::Sense::click_and_drag());
    let min = *range.start();
    let max = *range.end();
    let span = (max - min).max(0.0001);

    if (resp.clicked() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let frac = ((pos.x - (rect.left() + 7.0)) / (rect.width() - 14.0).max(1.0)).clamp(0.0, 1.0);
        let new_val = min + frac * span;
        if (new_val - *value).abs() > 0.0001 {
            *value = new_val;
            resp.mark_changed();
        }
    }

    let frac = ((*value - min) / span).clamp(0.0, 1.0);
    let track_h = 6.0;
    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 4.0, rect.center().y - track_h * 0.5),
        Pos2::new(rect.right() - 4.0, rect.center().y + track_h * 0.5),
    );
    ui.painter()
        .rect_filled(track, CornerRadius::same(3), track_bg);

    let thumb_x = egui::lerp((track.left() + 4.0)..=(track.right() - 4.0), frac);
    let filled = Rect::from_min_max(track.min, Pos2::new(thumb_x, track.bottom()));
    ui.painter()
        .rect_filled(filled, CornerRadius::same(3), accent);

    let thumb_r = if resp.hovered() || resp.dragged() {
        8.0
    } else {
        7.0
    };
    ui.painter()
        .circle_filled(Pos2::new(thumb_x, rect.center().y), thumb_r, Color32::WHITE);
    ui.painter().circle_stroke(
        Pos2::new(thumb_x, rect.center().y),
        thumb_r,
        Stroke::new(1.0, Color32::from_black_alpha(45)),
    );

    resp
}

/// Seamless scroll edge fades with 6px `CLIP_BLEED` caps (matching OpenExplorer's invariant #4).
pub fn paint_scroll_edge_fades_ex(
    p: &Painter,
    viewport_rect: Rect,
    bg_color: Color32,
    offset_y: f32,
    content_h: f32,
    top_fade_px: f32,
    bot_fade_px: f32,
) {
    let max_scroll = (content_h - viewport_rect.height()).max(0.0);
    if max_scroll <= 1.0 || viewport_rect.height() < 40.0 || bg_color.a() < 250 {
        return;
    }
    let top_h = top_fade_px.min(viewport_rect.height() * 0.25);
    let bot_h = bot_fade_px.min(viewport_rect.height() * 0.30);
    const CLIP_BLEED: f32 = 6.0;
    const SIDE_BLEED: f32 = 4.0;
    let solid_bg = Color32::from_rgb(bg_color.r(), bg_color.g(), bg_color.b());
    let clear = Color32::TRANSPARENT;
    let x0 = viewport_rect.left() - SIDE_BLEED;
    let x1 = viewport_rect.right() + SIDE_BLEED;

    if offset_y > 1.5 && top_h > 1.0 {
        let strength = (offset_y / 24.0).clamp(0.0, 1.0);
        let top_col = solid_bg.gamma_multiply(strength);
        let cap_r = Rect::from_min_max(
            Pos2::new(x0, viewport_rect.top() - CLIP_BLEED),
            Pos2::new(x1, viewport_rect.top()),
        );
        p.rect_filled(cap_r, CornerRadius::ZERO, top_col);

        let r = Rect::from_min_max(
            Pos2::new(x0, viewport_rect.top()),
            Pos2::new(x1, viewport_rect.top() + top_h),
        );
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(r.left_top(), top_col);
        mesh.colored_vertex(r.right_top(), top_col);
        mesh.colored_vertex(r.right_bottom(), clear);
        mesh.colored_vertex(r.left_bottom(), clear);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        p.add(Shape::mesh(mesh));
    }

    let remaining = max_scroll - offset_y;
    if remaining > 1.5 && bot_h > 1.0 {
        let strength = (remaining / 24.0).clamp(0.0, 1.0);
        let bot_col = solid_bg.gamma_multiply(strength);
        let r = Rect::from_min_max(
            Pos2::new(x0, viewport_rect.bottom() - bot_h),
            Pos2::new(x1, viewport_rect.bottom()),
        );
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(r.left_top(), clear);
        mesh.colored_vertex(r.right_top(), clear);
        mesh.colored_vertex(r.right_bottom(), bot_col);
        mesh.colored_vertex(r.left_bottom(), bot_col);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        p.add(Shape::mesh(mesh));

        let cap_r = Rect::from_min_max(
            Pos2::new(x0, viewport_rect.bottom()),
            Pos2::new(x1, viewport_rect.bottom() + CLIP_BLEED),
        );
        p.rect_filled(cap_r, CornerRadius::ZERO, bot_col);
    }
}

/// Unified macOS Tahoe rounded-capsule overlay scrollbar (matching OpenExplorer).
pub fn paint_fpilot_scrollbar(
    ui: &mut egui::Ui,
    viewport_rect: Rect,
    content_h: f32,
    offset_y: f32,
    scroll_id: egui::Id,
    auto_hide_when_idle: bool,
) {
    let view_h = viewport_rect.height();
    let max_scroll = (content_h - view_h).max(0.0);
    if max_scroll <= 1.0 || view_h < 36.0 {
        return;
    }

    let ctx = ui.ctx().clone();
    let is_dark = ui.visuals().dark_mode;

    let bar_w = 16.0f32;
    let pad_y = 6.0f32;
    let bar_rect = Rect::from_min_max(
        Pos2::new(viewport_rect.right() - bar_w, viewport_rect.top()),
        viewport_rect.max,
    );
    let track_top = bar_rect.top() + pad_y;
    let track_bot = (bar_rect.bottom() - pad_y).max(track_top + 16.0);
    let track_h = (track_bot - track_top).max(16.0);
    let thumb_h = ((view_h / content_h) * track_h).clamp(38.0, track_h);
    let avail = (track_h - thumb_h).max(1.0);
    let frac = (offset_y / max_scroll).clamp(0.0, 1.0);
    let thumb_y = track_top + frac * avail;

    let track_hit = Rect::from_min_max(
        Pos2::new(bar_rect.left(), track_top),
        Pos2::new(bar_rect.right(), track_bot),
    );
    let track_resp = ui.interact(
        track_hit,
        scroll_id.with("fp_sb_track"),
        egui::Sense::click_and_drag(),
    );

    let grab_key = scroll_id.with("fp_sb_grab_off");
    let thumb_hit_y = Rect::from_min_max(
        Pos2::new(bar_rect.left(), thumb_y),
        Pos2::new(bar_rect.right(), thumb_y + thumb_h),
    );

    if track_resp.drag_started()
        && let Some(pos) = track_resp.interact_pointer_pos()
    {
        let grab_off = if thumb_hit_y.contains(pos) {
            pos.y - thumb_y
        } else {
            thumb_h * 0.5
        };
        ctx.data_mut(|d| d.insert_temp(grab_key, grab_off));
    }

    let mut new_offset: Option<f32> = None;
    if track_resp.dragged() {
        if let Some(pos) = track_resp.interact_pointer_pos() {
            let grab_off = ctx
                .data(|d| d.get_temp::<f32>(grab_key))
                .unwrap_or(thumb_h * 0.5);
            let target_frac = ((pos.y - track_top - grab_off) / avail).clamp(0.0, 1.0);
            new_offset = Some(target_frac * max_scroll);
        }
    } else if track_resp.clicked()
        && let Some(pos) = track_resp.interact_pointer_pos()
        && !thumb_hit_y.contains(pos)
    {
        let target_frac = ((pos.y - track_top - thumb_h * 0.5) / avail).clamp(0.0, 1.0);
        new_offset = Some(target_frac * max_scroll);
    }

    if let Some(ny) = new_offset
        && let Some(mut st) = egui::scroll_area::State::load(&ctx, scroll_id)
    {
        st.offset.y = ny;
        st.store(&ctx, scroll_id);
    }

    let is_dragged = track_resp.dragged();
    let is_hot = track_resp.hovered() || is_dragged;
    let vis_alpha = if auto_hide_when_idle && !is_hot {
        0.52f32
    } else {
        1.0f32
    };

    let hot_t = ctx.animate_bool_with_time(scroll_id.with("fp_sb_hot"), is_hot, 0.11);
    let drag_t = ctx.animate_bool_with_time(scroll_id.with("fp_sb_drag"), is_dragged, 0.08);

    if hot_t > 0.02 {
        let rail_w = if auto_hide_when_idle { 10.0 } else { 12.0 };
        let rail_r = Rect::from_min_max(
            Pos2::new(bar_rect.right() - rail_w - 2.0, track_top - 2.0),
            Pos2::new(bar_rect.right() - 2.0, track_bot + 2.0),
        );
        let rail_a = (12.0 * hot_t * vis_alpha) as u8;
        let rail_col = if is_dark {
            Color32::from_white_alpha(rail_a)
        } else {
            Color32::from_black_alpha(rail_a)
        };
        ui.painter()
            .rect_filled(rail_r, CornerRadius::same(6), rail_col);
    }

    let base_w = if auto_hide_when_idle { 6.5 } else { 8.5 };
    let thumb_w = base_w + hot_t * 1.5;
    let right_inset = 3.5 - hot_t * 0.75;
    let thumb_r = Rect::from_min_size(
        Pos2::new(bar_rect.right() - right_inset - thumb_w, thumb_y),
        Vec2::new(thumb_w, thumb_h),
    );
    let pill_rad = CornerRadius::same((thumb_w * 0.5).ceil() as u8);

    let (fill_col, rim_col) = if is_dark {
        let a = ((68.0 + hot_t * 48.0 + drag_t * 50.0) * vis_alpha).clamp(0.0, 190.0) as u8;
        (
            Color32::from_rgba_unmultiplied(214, 218, 228, a),
            Color32::from_black_alpha((58.0 * vis_alpha) as u8),
        )
    } else {
        let a = ((84.0 + hot_t * 42.0 + drag_t * 42.0) * vis_alpha).clamp(0.0, 210.0) as u8;
        let shade = (46.0 - hot_t * 14.0 - drag_t * 14.0).clamp(20.0, 52.0) as u8;
        (
            Color32::from_rgba_unmultiplied(shade, shade, shade.saturating_add(6), a),
            Color32::from_white_alpha((104.0 * vis_alpha) as u8),
        )
    };

    ui.painter().rect_filled(thumb_r, pill_rad, fill_col);
    ui.painter().rect_stroke(
        thumb_r,
        pill_rad,
        Stroke::new(0.75, rim_col),
        StrokeKind::Outside,
    );
}

/// Authentic macOS Sequoia/Tahoe circular traffic light window controls (exact port from OpenExplorer).
pub fn draw_macos_traffic_lights(
    ui: &mut egui::Ui,
    id: egui::Id,
    is_dark: bool,
    window_focused: bool,
    row_height: f32,
) -> Rect {
    let inv_z = 1.0 / ui.ctx().zoom_factor().max(0.5);
    let radius = 6.0 * inv_z;
    let spacing = 20.0 * inv_z;
    let cluster_w = 56.0 * inv_z;

    let h = row_height.max(16.0 * inv_z);
    let (_, alloc_rect) = ui.allocate_space(Vec2::new(cluster_w, h));

    let cy = alloc_rect.center().y;
    let cx0 = alloc_rect.left() + 8.0 * inv_z;
    let centers = [
        Pos2::new(cx0, cy),
        Pos2::new(cx0 + spacing, cy),
        Pos2::new(cx0 + spacing * 2.0, cy),
    ];

    let cluster_hit = Rect::from_min_max(
        Pos2::new(centers[0].x - radius - 2.0 * inv_z, cy - radius - 2.5 * inv_z),
        Pos2::new(centers[2].x + radius + 2.0 * inv_z, cy + radius + 2.5 * inv_z),
    );
    let cluster_resp = ui.interact(cluster_hit, id.with("cluster_hov"), egui::Sense::hover());

    let hit_size = Vec2::new(16.0 * inv_z, 18.0 * inv_z);
    let close_resp = ui.interact(
        Rect::from_center_size(centers[0], hit_size),
        id.with("close"),
        egui::Sense::click(),
    );
    let min_resp = ui.interact(
        Rect::from_center_size(centers[1], hit_size),
        id.with("min"),
        egui::Sense::click(),
    );
    let max_resp = ui.interact(
        Rect::from_center_size(centers[2], hit_size),
        id.with("max"),
        egui::Sense::click(),
    );

    let ctx = ui.ctx();
    let cluster_hovered = close_resp.hovered()
        || min_resp.hovered()
        || max_resp.hovered()
        || cluster_resp.hovered();

    let hover_t = ctx.animate_bool_with_time(id.with("hov_t"), cluster_hovered, 0.08);
    let color_t = ctx.animate_bool_with_time(id.with("foc_t"), window_focused, 0.10);

    let (inact_fill, inact_rim, inact_glyph) = if is_dark {
        (
            Color32::from_rgba_premultiplied(36, 36, 36, 36),
            Color32::from_rgba_premultiplied(48, 48, 48, 48),
            Color32::from_rgba_premultiplied(180, 180, 180, 180),
        )
    } else {
        (
            Color32::from_black_alpha(32),
            Color32::from_black_alpha(44),
            Color32::from_black_alpha(140),
        )
    };

    let lerp_rgba = |a: Color32, b: Color32, t: f32| -> Color32 {
        let t = t.clamp(0.0, 1.0);
        let m = |u: u8, v: u8| {
            (u as f32 + (v as f32 - u as f32) * t)
                .round()
                .clamp(0.0, 255.0) as u8
        };
        Color32::from_rgba_premultiplied(
            m(a.r(), b.r()),
            m(a.g(), b.g()),
            m(a.b(), b.b()),
            m(a.a(), b.a()),
        )
    };
    let darken = |c: Color32, factor: f32| -> Color32 {
        Color32::from_rgba_premultiplied(
            (c.r() as f32 * factor).round() as u8,
            (c.g() as f32 * factor).round() as u8,
            (c.b() as f32 * factor).round() as u8,
            c.a(),
        )
    };

    let specs: [(Pos2, Color32, Color32, Color32, bool); 3] = [
        (
            centers[0],
            Color32::from_rgb(0xFF, 0x5F, 0x56),
            Color32::from_rgb(0xE0, 0x44, 0x3E),
            Color32::from_rgb(0x4D, 0x00, 0x00),
            close_resp.is_pointer_button_down_on(),
        ),
        (
            centers[1],
            Color32::from_rgb(0xFF, 0xBD, 0x2E),
            Color32::from_rgb(0xDE, 0xA1, 0x23),
            Color32::from_rgb(0x8C, 0x52, 0x00),
            min_resp.is_pointer_button_down_on(),
        ),
        (
            centers[2],
            Color32::from_rgb(0x28, 0xC8, 0x40),
            Color32::from_rgb(0x1A, 0xAB, 0x29),
            Color32::from_rgb(0x00, 0x60, 0x12),
            max_resp.is_pointer_button_down_on(),
        ),
    ];

    let p = ui.painter();
    for (idx, (center, act_fill, act_rim, act_glyph, pressed)) in specs.into_iter().enumerate() {
        let mut fill = lerp_rgba(inact_fill, act_fill, color_t);
        let mut rim = lerp_rgba(inact_rim, act_rim, color_t);
        if pressed {
            fill = darken(fill, 0.84);
            rim = darken(rim, 0.84);
        }

        p.circle_filled(center, radius, fill);
        p.circle_stroke(center, radius - 0.5 * inv_z, Stroke::new(1.0 * inv_z, rim));

        if hover_t > 0.01 {
            let gcol = lerp_rgba(inact_glyph, act_glyph, color_t).gamma_multiply(hover_t);
            match idx {
                0 => {
                    let d = 2.65 * inv_z;
                    let st = Stroke::new(1.35 * inv_z, gcol);
                    p.line_segment(
                        [Pos2::new(center.x - d, center.y - d), Pos2::new(center.x + d, center.y + d)],
                        st,
                    );
                    p.line_segment(
                        [Pos2::new(center.x + d, center.y - d), Pos2::new(center.x - d, center.y + d)],
                        st,
                    );
                }
                1 => {
                    let w = 3.25 * inv_z;
                    let st = Stroke::new(1.4 * inv_z, gcol);
                    p.line_segment(
                        [Pos2::new(center.x - w, center.y), Pos2::new(center.x + w, center.y)],
                        st,
                    );
                }
                _ => {
                    let d = 3.15 * inv_z;
                    let st = Stroke::new(1.35 * inv_z, gcol);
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

    if close_resp.clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    } else if min_resp.clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
    } else if max_resp.clicked() {
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_max));
    }

    alloc_rect
}

pub fn handle_window_drag_zone(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    rect: Rect,
    id: egui::Id,
) -> egui::Response {
    let resp = ui.interact(rect, id, egui::Sense::click_and_drag());
    if resp.double_clicked_by(egui::PointerButton::Primary) {
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_max));
    } else if resp.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    resp
}

pub fn handle_frameless_resize(ctx: &egui::Context) {
    let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    if is_maximized {
        return;
    }
    let rect = ctx.screen_rect();
    let edge = (5.0 / ctx.zoom_factor().max(0.25)).clamp(4.0, 7.0);
    if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
        let left = pos.x <= rect.left() + edge;
        let right = pos.x >= rect.right() - edge;
        let top = pos.y <= rect.top() + edge;
        let bottom = pos.y >= rect.bottom() - edge;

        let dir = match (left, right, top, bottom) {
            (true, _, true, _) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
            (_, true, true, _) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
            (true, _, _, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
            (_, true, _, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
            (true, _, _, _) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
            (_, true, _, _) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
            (_, _, true, _) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
            (_, _, _, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
            _ => None,
        };

        if let Some((resize_dir, cursor)) = dir {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
            }
        }
    }
}
