//! Movement. Everything here ends by itself, so an idle window draws nothing,
//! and all of it is over at once when animations are off in the settings.

use std::{fmt::Debug, hash::Hash};

use eframe::egui::{Context, Id, lerp};

/// How long a page takes to arrive.
const PAGE: f32 = 0.26;

pub fn enabled(ctx: &Context) -> bool {
    ctx.global_style().animation_time > 0.0
}

/// Fast at first, then settling.
fn settle(part: f32) -> f32 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(3)
}

fn part(ctx: &Context, start: f64, seconds: f32) -> f32 {
    if !enabled(ctx) {
        return 1.0;
    }
    let part = ((ctx.input(|input| input.time) - start) as f32 / seconds).clamp(0.0, 1.0);
    if part < 1.0 {
        ctx.request_repaint();
    }
    part
}

#[derive(Clone, Copy)]
struct Glide {
    from: f32,
    to: f32,
    start: f64,
    seconds: f32,
}

/// Follows `target` smoothly. The first value is taken as it is.
pub fn glide(ctx: &Context, id: Id, target: f32, seconds: f32) -> f32 {
    let now = ctx.input(|input| input.time);
    let known: Option<Glide> = ctx.data(|data| data.get_temp(id));
    let mut glide =
        known.unwrap_or(Glide { from: target, to: target, start: f64::NEG_INFINITY, seconds });
    let value =
        |glide: &Glide| lerp(glide.from..=glide.to, settle(part(ctx, glide.start, glide.seconds)));
    if glide.to != target {
        glide = Glide { from: value(&glide), to: target, start: now, seconds };
        ctx.data_mut(|data| data.insert_temp(id, glide));
    } else if known.is_none() {
        ctx.data_mut(|data| data.insert_temp(id, glide));
    }
    value(&glide)
}

#[derive(Clone, Copy)]
struct Seen {
    start: f64,
    frame: u64,
}

/// From 0 to 1 after something comes on screen. Call it in every frame that
/// shows the thing; once it was gone, it starts over.
pub fn appear(ctx: &Context, id: Id, seconds: f32) -> f32 {
    let (now, frame) = (ctx.input(|input| input.time), ctx.cumulative_frame_nr());
    let seen: Option<Seen> = ctx.data(|data| data.get_temp(id));
    let start = match seen {
        Some(seen) if seen.frame + 1 >= frame => seen.start,
        _ => now,
    };
    ctx.data_mut(|data| data.insert_temp(id, Seen { start, frame }));
    settle(part(ctx, start, seconds))
}

fn page_id() -> Id {
    Id::unique("page_arrival")
}

/// Marks which page is on screen and returns how far it has arrived.
pub fn page(ctx: &Context, page: impl Hash + Debug) -> f32 {
    let key = Id::unique("page").with(page);
    let last: Option<(Id, f64)> = ctx.data(|data| data.get_temp(page_id()));
    let start = match last {
        Some((shown, start)) if shown == key => start,
        // The first page is simply there when the window opens.
        None => f64::NEG_INFINITY,
        Some(_) => ctx.input(|input| input.time),
    };
    ctx.data_mut(|data| data.insert_temp(page_id(), (key, start)));
    settle(part(ctx, start, PAGE))
}

/// How far a slower part of the page on screen has arrived, such as a chart.
pub fn since_page(ctx: &Context, seconds: f32) -> f32 {
    let shown: Option<(Id, f64)> = ctx.data(|data| data.get_temp(page_id()));
    shown.map_or(1.0, |(_, start)| settle(part(ctx, start, seconds)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::RawInput;

    fn at(ctx: &Context, time: f64, run: impl Fn(&Context) -> f32) -> f32 {
        let mut value = 0.0;
        let input = RawInput { time: Some(time), ..RawInput::default() };
        let mut output = ctx.run_ui(input, |ui| value = run(ui.ctx()));
        // Nothing paints here, so nobody else takes the textures.
        output.textures_delta.clear();
        value
    }

    #[test]
    fn a_glide_starts_where_it_is_and_ends_at_its_target() {
        let ctx = Context::default();
        let to = |target| move |ctx: &Context| glide(ctx, Id::unique("x"), target, 1.0);
        assert_eq!(at(&ctx, 0.0, to(10.0)), 10.0, "nothing moves at first");
        assert_eq!(at(&ctx, 1.0, to(20.0)), 10.0);
        let middle = at(&ctx, 1.5, to(20.0));
        assert!(middle > 10.0 && middle < 20.0);
        // Turning round on the way does not jump.
        assert_eq!(at(&ctx, 1.5, to(0.0)), middle);
        assert_eq!(at(&ctx, 3.0, to(0.0)), 0.0);
    }

    #[test]
    fn without_animations_everything_is_there_at_once() {
        let ctx = Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let to = |target| move |ctx: &Context| glide(ctx, Id::unique("x"), target, 1.0);
        at(&ctx, 0.0, to(1.0));
        assert_eq!(at(&ctx, 0.0, to(2.0)), 2.0);
        assert_eq!(at(&ctx, 0.0, |ctx| appear(ctx, Id::unique("y"), 1.0)), 1.0);
    }
}
