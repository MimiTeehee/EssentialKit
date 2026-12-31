//! Kit Studio: the folders, how they look, and FL Studio's view of them, side
//! by side.

use eframe::egui::{Margin, Rect, Ui, UiBuilder, pos2, vec2};

use super::{
    Action, ImageUse, PageContext, PageState, export, folder_builder, glass,
    nfo_preview::{self, Clicked},
    project::explain,
    shortcuts,
    style_panel::{self, Ask},
    widgets::{empty_state, page_header, page_row, primary_button},
};
use crate::{
    config::Command,
    core::{library::Library, module::Module},
};

/// Between two sheets.
const GAP: f32 = glass::GAP as f32;
/// The narrowest column that is still good to use, with its margins.
const COLUMN: f32 = 250.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Panel {
    Folders,
    #[default]
    Style,
    Preview,
}

impl Panel {
    const ALL: [Self; 3] = [Self::Folders, Self::Style, Self::Preview];

    const fn name(self) -> &'static str {
        match self {
            Self::Folders => "Folders",
            Self::Style => "Style",
            Self::Preview => "FL Studio preview",
        }
    }
}

#[derive(Default)]
pub struct State {
    /// The one that is shown when there is no room for all.
    panel: Panel,
    style: style_panel::State,
}

pub fn show(state: &mut PageState, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let Some(library) = cx.library.take() else {
        page_header(ui, cx.palette, Module::Kit);
        let text = "Style the folders of a kit and see them as in FL Studio.";
        empty_state(ui, cx.palette, "No project is open", text, |ui| {
            if primary_button(ui, cx.palette, "New project…").clicked() {
                cx.actions.push(Action::NewProject);
            }
            if ui.button("Edit a drumkit…").on_hover_text(super::widgets::EDIT_KIT).clicked() {
                cx.actions.push(Action::ChooseKit);
            }
            if ui.button("Open project…").clicked() {
                cx.actions.push(Action::ChooseProject);
            }
        });
        return;
    };
    if library.structure().is_none() {
        page_header(ui, cx.palette, Module::Kit);
        // It has the choices to begin with.
        folders(state, ui, cx, library);
        return;
    }

    // Space toggles/pauses auditioned sample; Shift+Space stops playback cleanly.
    let ctx = ui.ctx();
    if ctx.memory(|m| m.top_modal_layer().is_none()) && !ctx.text_edit_focused() {
        if shortcuts::pressed(ctx, Command::Stop) {
            cx.audio.player.stop();
        } else if shortcuts::pressed(ctx, Command::PlayPause)
            && let Some(id) = cx.audio.player.sample()
            && id >= 0
        {
            cx.audio.toggle(library, id);
        }
    }

    let room = ui.available_rect_before_wrap();
    let columns = if room.width() >= COLUMN * 3.0 + GAP * 2.0 {
        3
    } else if room.width() >= COLUMN * 2.0 + GAP {
        2
    } else {
        1
    };
    let shown: Vec<Panel> = match columns {
        3 => Panel::ALL.to_vec(),
        // The folders stay, because the others follow them.
        2 if state.kit.panel == Panel::Folders => vec![Panel::Folders, Panel::Style],
        2 => vec![Panel::Folders, state.kit.panel],
        _ => vec![state.kit.panel],
    };
    let mut area = room;
    if columns < 3 {
        page_row(ui, |ui| {
            ui.heading(Module::Kit.title());
            ui.add_space(8.0);
            for panel in Panel::ALL {
                if columns == 1 || panel != Panel::Folders {
                    let current = shown.last() == Some(&panel);
                    if ui.selectable_label(current, panel.name()).clicked() {
                        state.kit.panel = panel;
                    }
                }
            }
        });
        area = ui.available_rect_before_wrap();
    }
    ui.allocate_rect(area, eframe::egui::Sense::hover());
    let widths = widths(area.width(), shown.len());
    let mut left = area.left();
    for (panel, width) in shown.into_iter().zip(widths) {
        let sheet = Rect::from_min_size(pos2(left, area.top()), vec2(width, area.height()));
        left = sheet.right() + GAP;
        // The others bring their own margin, and the preview its background.
        let inside = if panel == Panel::Folders { glass::SHEET } else { Margin::ZERO };
        let builder = UiBuilder::new().id_salt(panel.name()).max_rect(sheet - inside);
        ui.scope_builder(builder, |ui| {
            if panel != Panel::Preview {
                glass::behind(ui, cx.palette, inside);
            }
            ui.shrink_clip_rect(sheet);
            match panel {
                Panel::Folders => folders(state, ui, cx, library),
                Panel::Style => style(state, ui, cx, library),
                Panel::Preview => preview(state, ui, cx, library),
            }
        });
    }
    export::apply(&mut state.export, ui, cx, library);
}

/// The style is the widest of three.
fn widths(room: f32, columns: usize) -> Vec<f32> {
    let room = room - GAP * (columns as f32 - 1.0);
    match columns {
        3 => {
            let folders = (room * 0.3).round().clamp(COLUMN, 400.0);
            let style = (room * 0.37).round().clamp(COLUMN, 480.0);
            vec![folders, style, room - folders - style]
        }
        2 => {
            let folders = (room * 0.46).round().max(COLUMN);
            vec![folders, room - folders]
        }
        _ => vec![room],
    }
}

fn folders(state: &mut PageState, ui: &mut Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let before = state.folders.selected(library);
    let rows = folder_builder::Rows::Folders;
    folder_builder::panel(&mut state.folders, &mut state.images, ui, cx, library, rows);
    if state.folders.selected(library) != before {
        state.preview.clear_sample_focus();
    }
}

fn style(state: &mut PageState, ui: &mut Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let selected = state.folders.selected(library);
    let subject = style_panel::Subject {
        library,
        selected: &selected,
        pictures: &state.images.pictures(library, ui.ctx()),
        thumbnails: &state.images.thumbnails(library, ui.ctx()),
        can_undo: state.folders.can_undo(),
        applying: cx.busy,
    };
    let Some(ask) = style_panel::show(&mut state.kit.style, ui, cx, &subject) else { return };
    let looks = match ask {
        Ask::Look(looks) => Ok(looks),
        Ask::GradientBadge(gradient) => style_panel::gradient_badge(library, &selected, gradient),
        Ask::Undo => return state.folders.undo(library, cx),
        Ask::BrowseBadge => {
            state.folders.choose_image_for(selected);
            return cx.actions.push(Action::ChooseImages(ImageUse::Selection));
        }
        Ask::CropBadge => {
            let folders = selected.into_iter().map(Some).collect();
            return cx.actions.push(Action::CropImage(folders));
        }
        Ask::Apply if library.edited().is_some() && cx.live_sync.is_active() => {
            return cx.actions.push(Action::SyncKitNow);
        }
        Ask::Apply if library.edited().is_some() => return cx.actions.push(Action::SaveKit),
        Ask::Apply => return export::start_apply(&mut state.export),
        Ask::ToggleLiveSync => return cx.actions.push(Action::ToggleLiveSync),
        Ask::ReviewKit => return cx.actions.push(Action::SaveKit),
    };
    let stored = looks.and_then(|looks| {
        state.folders.change_looks(library, looks).map_err(|error| explain(&error))
    });
    if let Err(error) = stored {
        tracing::error!(%error, "folder looks not stored");
        cx.actions.push(Action::Report(error));
    }
    // The other columns follow.
    ui.ctx().request_repaint();
}

fn preview(state: &mut PageState, ui: &mut Ui, cx: &mut PageContext<'_>, library: &mut Library) {
    let mut selected = state.folders.selected(library);
    // The one that was clicked last goes first, and 0 is the kit.
    if let Some(open) = state.folders.opened() {
        let open = open.unwrap_or(0);
        selected.retain(|&folder| folder != open);
        selected.insert(0, open);
    }
    let pictures = state.images.pictures(library, ui.ctx());
    let clicked = state.preview.panel(ui, cx, library, &pictures, &selected);
    if clicked.is_some() {
        ui.ctx().request_repaint();
    }
    match clicked {
        Some(Clicked::Folder(folder)) => state.folders.open_folder(folder),
        Some(Clicked::Toggle(folder)) => state.folders.toggle_folder(library, folder),
        Some(Clicked::Sample(id)) => cx.audio.play(library, id, 0.0),
        Some(Clicked::StopAudio) => cx.audio.player.stop(),
        Some(Clicked::KeepOrder) => state.nfo.keep_order(library),
        Some(Clicked::Resize(fits)) => nfo_preview::resize(library, fits, cx.actions),
        Some(Clicked::Crop(folder)) => cx.actions.push(Action::CropImage(vec![folder])),
        Some(Clicked::Arrange(order)) => state.folders.arrange(library, cx, order),
        Some(Clicked::Hide) | None => {}
    }
}
