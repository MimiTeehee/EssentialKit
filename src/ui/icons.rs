//! Module icons powered by Apple SF Symbols (`sf_svg`) to match OpenSound & OpenExplorer.

use eframe::egui::{Color32, Painter, Rect, pos2};

use super::sf_svg::{SfSymbol, paint_sf};
use crate::core::module::Module;

/// Maps each EssentialKit module to its official Apple SF Symbol.
pub const fn symbol_for(module: Module) -> SfSymbol {
    match module {
        Module::Dashboard => SfSymbol::RectangleGrid2x2,
        Module::FlpScanner => SfSymbol::MagnifyingGlass,
        Module::FlpPreview => SfSymbol::Eye,
        Module::FlpOrganizer => SfSymbol::Rectangle3Group,
        Module::FlpManager => SfSymbol::CheckmarkCircle,
        Module::Kit => SfSymbol::RectangleSplit3x1,
        Module::Library => SfSymbol::MusicNote,
        Module::BulkRenamer => SfSymbol::TextDocument,
        Module::AudioPreview => SfSymbol::SpeakerWave2,
        Module::FolderBuilder => SfSymbol::Folder,
        Module::ImageManager => SfSymbol::Photo,
        Module::NfoEditor => SfSymbol::SliderHorizontal3,
        Module::Templates => SfSymbol::SquareStack3dUp,
        Module::ExportStudio => SfSymbol::SquareAndArrowUp,
        Module::Settings => SfSymbol::Gearshape,
    }
}

/// Paints a crisp 2×-supersampled SF Symbol icon for `module` inside `rect`.
pub fn paint(painter: &Painter, rect: Rect, module: Module, color: Color32) {
    paint_sf(painter, symbol_for(module), rect, color);
}

/// The app mark: three level bars. While something plays they are a real meter:
/// `levels` holds how loud it is, from 0 to 1, or nothing for the mark at rest.
pub fn paint_logo(painter: &Painter, rect: Rect, color: Color32, levels: Option<[f32; 3]>) {
    let unit = rect.width() / 16.0;
    for (bar, (x, top)) in [(1.0, 8.0), (6.0, 2.0), (11.0, 5.5)].into_iter().enumerate() {
        let top = levels.map_or(top, |levels| 12.0 - 11.5 * levels[bar].clamp(0.0, 1.0));
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + x * unit, rect.top() + top * unit),
                pos2(rect.left() + (x + 3.6) * unit, rect.top() + 14.0 * unit),
            ),
            unit * 0.8,
            color,
        );
    }
}
