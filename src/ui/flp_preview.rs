//! FLP Preview page: audition FL Studio `.flp` projects in seconds without opening FL Studio.

use eframe::egui::{Margin, Ui};

use super::{
    PageContext, glass,
    widgets::{empty_state, page_header},
};
use crate::core::module::Module;

#[derive(Default)]
pub struct State;

pub fn show(_state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::FlpPreview);
    glass::main_sheet(ui, cx.palette, Margin::ZERO, |ui| {
        empty_state(
            ui,
            cx.palette,
            "FLP Preview",
            "Drop an .flp file or add an FLP folder to audition beats instantly.",
            |_| {},
        );
    });
}
