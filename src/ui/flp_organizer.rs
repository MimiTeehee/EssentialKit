//! FLP Organizer page: infer your folder convention and safely organize `.flp` projects
//! by year and recordings vs. beats with 1-click undo.

use eframe::egui::{Margin, Ui};

use super::{
    PageContext, glass,
    widgets::{empty_state, page_header},
};
use crate::core::module::Module;

#[derive(Default)]
pub struct State;

pub fn show(_state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::FlpOrganizer);
    glass::main_sheet(ui, cx.palette, Margin::ZERO, |ui| {
        empty_state(
            ui,
            cx.palette,
            "FLP Organizer",
            "Choose your FL Studio projects root folder to infer your year & recordings layout.",
            |_| {},
        );
    });
}
