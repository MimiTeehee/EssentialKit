//! Authentic Apple SF Symbols SVG Renderer (matching OpenExplorer's `sf_svg.rs`).
//!
//! Embeds SF Symbol `.svg` glyph paths at compile time, rasterizes each symbol
//! once on demand via `resvg` into a crisp 36×36 2× supersampled white-on-transparent
//! GPU texture, and paints it dynamically tinted to any `egui::Color32`.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use egui::{Color32, ColorImage, Mesh, Painter, Pos2, Rect, Shape, TextureHandle, TextureOptions, Vec2};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum SfSymbol {
    SidebarLeft,
    MagnifyingGlass,
    Folder,
    MusicNote,
    PlayFill,
    PauseFill,
    SpeakerWave2,
    Checkmark,
    CheckmarkCircleFill,
    Xmark,
    ArrowTrianglehead2Clockwise,
    SquareAndArrowDown,
    SquareStack3dUp,
    SliderHorizontal3,
    Plus,
    ExclamationmarkTriangle,
    ArrowUpRightSquare,
    Gearshape,
    ChevronRight,
    ChevronDown,
    Ellipsis,
    Eye,
    Clock,
}

impl SfSymbol {
    pub fn svg_bytes(self) -> &'static [u8] {
        match self {
            SfSymbol::SidebarLeft => include_bytes!("../assets/sfsymbols/sidebar.left.svg"),
            SfSymbol::MagnifyingGlass => include_bytes!("../assets/sfsymbols/magnifyingglass.svg"),
            SfSymbol::Folder => include_bytes!("../assets/sfsymbols/folder.svg"),
            SfSymbol::MusicNote => include_bytes!("../assets/sfsymbols/music.note.svg"),
            SfSymbol::PlayFill => include_bytes!("../assets/sfsymbols/play.fill.svg"),
            SfSymbol::PauseFill => include_bytes!("../assets/sfsymbols/pause.fill.svg"),
            SfSymbol::SpeakerWave2 => include_bytes!("../assets/sfsymbols/speaker.wave.2.svg"),
            SfSymbol::Checkmark => include_bytes!("../assets/sfsymbols/checkmark.svg"),
            SfSymbol::CheckmarkCircleFill => {
                include_bytes!("../assets/sfsymbols/checkmark.circle.fill.svg")
            }
            SfSymbol::Xmark => include_bytes!("../assets/sfsymbols/xmark.svg"),
            SfSymbol::ArrowTrianglehead2Clockwise => {
                include_bytes!("../assets/sfsymbols/arrow.trianglehead.2.clockwise.svg")
            }
            SfSymbol::SquareAndArrowDown => {
                include_bytes!("../assets/sfsymbols/square.and.arrow.down.svg")
            }
            SfSymbol::SquareStack3dUp => include_bytes!("../assets/sfsymbols/square.stack.3d.up.svg"),
            SfSymbol::SliderHorizontal3 => {
                include_bytes!("../assets/sfsymbols/slider.horizontal.3.svg")
            }
            SfSymbol::Plus => include_bytes!("../assets/sfsymbols/plus.svg"),
            SfSymbol::ExclamationmarkTriangle => {
                include_bytes!("../assets/sfsymbols/exclamationmark.triangle.svg")
            }
            SfSymbol::ArrowUpRightSquare => {
                include_bytes!("../assets/sfsymbols/arrow.up.right.square.svg")
            }
            SfSymbol::Gearshape => include_bytes!("../assets/sfsymbols/gearshape.svg"),
            SfSymbol::ChevronRight => include_bytes!("../assets/sfsymbols/chevron.right.svg"),
            SfSymbol::ChevronDown => include_bytes!("../assets/sfsymbols/chevron.down.svg"),
            SfSymbol::Ellipsis => include_bytes!("../assets/sfsymbols/ellipsis.svg"),
            SfSymbol::Eye => include_bytes!("../assets/sfsymbols/eye.svg"),
            SfSymbol::Clock => include_bytes!("../assets/sfsymbols/clock.svg"),
        }
    }
}

fn rasterize_sf_symbol(sym: SfSymbol) -> Option<ColorImage> {
    const TEX_PX: u32 = 36;
    const PAD_PX: f32 = 1.5;
    const SF_OPTICAL_EM: f32 = 72.0;
    let usable = TEX_PX as f32 - PAD_PX * 2.0;

    let raw_svg = std::str::from_utf8(sym.svg_bytes()).ok()?;
    let cleaned_svg = raw_svg
        .replace("stroke='black'", "stroke='none'")
        .replace("stroke=\"black\"", "stroke=\"none\"");

    let opt = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_data(cleaned_svg.as_bytes(), &opt).ok()?;
    let bbox = tree.root().bounding_box();
    let (bx, by, bw, bh) = if bbox.width() > 0.5 && bbox.height() > 0.5 {
        (bbox.left(), bbox.top(), bbox.width(), bbox.height())
    } else {
        let sz = tree.size();
        (0.0, 0.0, sz.width().max(1.0), sz.height().max(1.0))
    };

    let scale = (usable / SF_OPTICAL_EM).min(usable / bw).min(usable / bh);
    let tx = (TEX_PX as f32 - bw * scale) * 0.5 - bx * scale;
    let ty = (TEX_PX as f32 - bh * scale) * 0.5 - by * scale;

    let mut pixmap = resvg::tiny_skia::Pixmap::new(TEX_PX, TEX_PX)?;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let raw = pixmap.data();
    let mut pixels = Vec::with_capacity((TEX_PX * TEX_PX) as usize);
    for px in raw.chunks_exact(4) {
        pixels.push(Color32::from_rgba_unmultiplied(255, 255, 255, px[3]));
    }

    Some(ColorImage {
        size: [TEX_PX as usize, TEX_PX as usize],
        pixels,
    })
}

fn tex_cache() -> &'static Mutex<HashMap<SfSymbol, TextureHandle>> {
    static CACHE: OnceLock<Mutex<HashMap<SfSymbol, TextureHandle>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn get_or_upload_texture(ctx: &egui::Context, sym: SfSymbol) -> Option<egui::TextureId> {
    let mut guard = tex_cache().lock().ok()?;
    if let Some(handle) = guard.get(&sym) {
        return Some(handle.id());
    }
    let img = rasterize_sf_symbol(sym)?;
    let handle = ctx.load_texture(format!("sf_svg_{sym:?}"), img, TextureOptions::LINEAR);
    let id = handle.id();
    guard.insert(sym, handle);
    Some(id)
}

#[inline]
pub fn paint_sf(p: &Painter, sym: SfSymbol, rect: Rect, color: Color32) {
    let side = rect.width().min(rect.height());
    let draw_r = Rect::from_center_size(rect.center(), Vec2::splat(side));
    if let Some(tex_id) = get_or_upload_texture(p.ctx(), sym) {
        p.image(
            tex_id,
            draw_r,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            color,
        );
    }
}

#[allow(dead_code)]
pub fn paint_sf_rotated(p: &Painter, sym: SfSymbol, rect: Rect, color: Color32, angle_rad: f32) {
    let Some(tex_id) = get_or_upload_texture(p.ctx(), sym) else {
        return;
    };
    let half = rect.width().min(rect.height()) * 0.5;
    let c = rect.center();
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let rot = |dx: f32, dy: f32| -> Pos2 {
        Pos2::new(c.x + dx * cos_a - dy * sin_a, c.y + dx * sin_a + dy * cos_a)
    };
    let mut mesh = Mesh::with_texture(tex_id);
    let corners = [
        (rot(-half, -half), Pos2::new(0.0, 0.0)),
        (rot(half, -half), Pos2::new(1.0, 0.0)),
        (rot(half, half), Pos2::new(1.0, 1.0)),
        (rot(-half, half), Pos2::new(0.0, 1.0)),
    ];
    for (pos, uv) in corners {
        mesh.vertices.push(egui::epaint::Vertex { pos, uv, color });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    p.add(Shape::mesh(mesh));
}
