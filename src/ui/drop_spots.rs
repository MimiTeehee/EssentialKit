//! Places on a page where an image file from File Explorer can be dropped on a
//! folder. Pages mark them while they draw, and the shell looks them up.

use eframe::egui::{Context, Id, Pos2, Rect, Ui};

use crate::utils::pointer;

/// A place and its folder. `None` is the kit itself.
pub type Spot = (Rect, Option<i64>);

/// The spots of one pass over the page.
type Marks = (u64, Vec<Spot>);

fn id() -> Id {
    Id::unique("image_drop_spots")
}

/// Images that are dropped here are for this folder.
pub fn mark(ui: &Ui, rect: Rect, folder: Option<i64>) {
    let rect = rect.intersect(ui.clip_rect());
    let pass = ui.ctx().cumulative_pass_nr();
    ui.data_mut(|data| {
        let marks = data.get_temp_mut_or_default::<Marks>(id());
        if marks.0 != pass {
            *marks = (pass, Vec::new());
        }
        marks.1.push((rect, folder));
    });
}

/// The spots of the page that was just drawn. None while a window is open.
pub fn all(ctx: &Context) -> Vec<Spot> {
    if ctx.memory(|memory| memory.top_modal_layer().is_some()) {
        return Vec::new();
    }
    let pass = ctx.cumulative_pass_nr();
    let marks = ctx.data(|data| data.get_temp::<Marks>(id())).unwrap_or_default();
    if marks.0 == pass { marks.1 } else { Vec::new() }
}

/// Where the pointer is while files are dragged over the window. Windows tells
/// the app nothing about that, so it has to ask.
pub fn pointer(ctx: &Context) -> Option<Pos2> {
    let window = ctx.input(|input| input.viewport().inner_rect);
    if let (Some([x, y]), Some(window)) = (pointer::on_screen(), window) {
        let scale = ctx.pixels_per_point();
        return Some(Pos2::new(x as f32 / scale, y as f32 / scale) - window.min.to_vec2());
    }
    ctx.pointer_latest_pos()
}
