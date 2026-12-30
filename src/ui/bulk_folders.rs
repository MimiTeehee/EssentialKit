//! What the Folder Builder shows when several folders are selected: their look
//! in FL Studio and their place, changed for all of them at once.

use std::collections::HashSet;

use eframe::egui::{
    Button, FontId, Label, Rect, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, pos2, vec2,
};

use super::{
    PageContext,
    folder_builder::{Edit, folder_menu, move_to},
    image_manager::{self, Thumbnail},
    image_previews::Shown,
    nfo_editor, shortcuts,
    theme::{self, Palette},
    widgets::section_title,
};
use crate::{
    config::Command,
    core::{
        bulk_edit::{Looks, Shared},
        folder_engine::{Spot, Structure},
        library::Library,
        nfo_engine::Field,
    },
    utils::format,
};

#[derive(Default)]
pub struct State {
    /// The folders that the fields belong to.
    folders: Vec<i64>,
    /// Text that is being typed, and the question for the name of an icon.
    editor: nfo_editor::State,
}

impl State {
    pub fn editor(&mut self) -> &mut nfo_editor::State {
        &mut self.editor
    }
}

/// What the page has to do, because it needs more than the panel has.
pub enum Ask {
    Look(Looks),
    ChooseImage,
}

/// `folders` are in the order of the tree.
pub fn show(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    folders: &[i64],
    thumbnails: &[Thumbnail],
    edits: &mut Vec<Edit>,
) -> Option<Ask> {
    let structure = library.structure()?;
    let palette = cx.palette;
    if state.folders != folders {
        *state = State { folders: folders.to_vec(), ..State::default() };
    }
    let mut ask = None;
    let title = format!("{} selected", format::count(folders.len(), "folder", "folders"));
    ui.label(RichText::new(title).font(theme::strong(18.0)));
    let names: Vec<&str> =
        folders.iter().filter_map(|&id| Some(structure.folder(id)?.name.as_str())).collect();
    let names = RichText::new(names.join(", ")).color(palette.muted);
    ui.add(Label::new(names).truncate());
    ui.add_space(4.0);

    let ids: HashSet<i64> = folders.iter().copied().collect();
    ui.horizontal_wrapped(|ui| {
        ui.menu_button("Move into", |ui| destinations(ui, structure, &ids, edits));
        for (text, down) in [("Move up", false), ("Move down", true)] {
            let command = if down { Command::MoveDown } else { Command::MoveUp };
            let button = ui.button(text).on_hover_text(shortcuts::text(ui.ctx(), command));
            if button.clicked() {
                edits.push(nudge(ids.clone(), down));
            }
        }
    });
    ui.add_space(10.0);

    let shared = Shared::of(library, folders);
    ScrollArea::vertical().id_salt("bulk_folders").auto_shrink(false).show(ui, |ui| {
        // Room for the scroll bar.
        ui.set_max_width(ui.available_width() - 10.0);
        section_title(ui, palette, "Look in FL Studio");
        let text = "What you choose here goes to every selected folder.";
        ui.label(RichText::new(text).small().color(palette.muted));
        ui.add_space(6.0);
        let mut nfo = shared.nfo.clone();
        let mut cleared = None;
        nfo_editor::color_field(&mut state.editor, ui, cx, &mut nfo);
        mixed(ui, palette, &shared, Field::Color, "colors", &mut cleared);
        ui.add_space(8.0);
        let count = format::count(folders.len(), "folder", "folders");
        nfo_editor::icon_field(&mut state.editor, ui, cx, &mut nfo, &count);
        mixed(ui, palette, &shared, Field::IconIndex, "icons", &mut cleared);
        ui.add_space(8.0);
        let text = "Extra height of the row";
        nfo_editor::number_field(ui, palette, &mut nfo, Field::HeightOfs, text, 0);
        mixed(ui, palette, &shared, Field::HeightOfs, "heights", &mut cleared);

        let changed = Field::ALL.into_iter().find(|&field| nfo.get(field) != shared.nfo.get(field));
        if let Some(field) = changed.or(cleared) {
            ask = Some(Ask::Look(Looks::line(library, folders, field, nfo.get(field))));
        }
        ui.add_space(12.0);
        if let Some(asked) = images(ui, palette, &shared, folders, thumbnails) {
            ask = Some(asked);
        }
    });
    ask
}

/// Says that the folders differ, and offers to take the line out of all.
fn mixed(
    ui: &mut Ui,
    palette: Palette,
    shared: &Shared,
    field: Field,
    what: &str,
    cleared: &mut Option<Field>,
) {
    if !shared.mixed.contains(&field) {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        let text = format!("These folders have different {what}.");
        ui.label(RichText::new(text).small().color(palette.warning));
        if ui.small_button(format!("Remove all {what}")).clicked() {
            *cleared = Some(field);
        }
    });
}

const TILE: eframe::egui::Vec2 = vec2(104.0, 84.0);

fn images(
    ui: &mut Ui,
    palette: Palette,
    shared: &Shared,
    folders: &[i64],
    thumbnails: &[Thumbnail],
) -> Option<Ask> {
    let mut ask = None;
    section_title(ui, palette, "Image");
    if shared.mixed_images {
        let text = "These folders have different images.";
        ui.label(RichText::new(text).small().color(palette.warning));
    }
    ui.horizontal_wrapped(|ui| {
        if ui.button("Choose a file…").on_hover_text("A PNG or JPG file").clicked() {
            ask = Some(Ask::ChooseImage);
        }
        let any = shared.mixed_images || shared.image.is_some();
        if ui
            .add_enabled(any, Button::new("Remove images"))
            .on_hover_text("The images stay in the project.")
            .clicked()
        {
            ask = Some(Ask::Look(Looks::image(folders, None)));
        }
    });
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        for image in thumbnails {
            let selected = shared.image == Some(image.id);
            let (rect, response) = ui.allocate_exact_size(TILE, Sense::click());
            response.widget_info(|| {
                WidgetInfo::selected(Role::Button, true, selected, format!("Image {}", image.name))
            });
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let fill = if response.hovered() || selected { palette.raised } else { palette.hover };
            ui.painter().rect_filled(rect, 12.0, fill);
            if selected || response.has_focus() {
                let stroke = Stroke::new(1.5, palette.accent);
                ui.painter().rect_stroke(rect, 12.0, stroke, StrokeKind::Inside);
            }
            let slot = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(TILE.x - 16.0, 48.0));
            let broken = image.broken.then_some(palette);
            image_manager::paint(
                ui,
                image.texture.as_ref(),
                Shown::whole(image.size),
                slot,
                broken,
            );
            let color = if image.broken { palette.warning } else { palette.text };
            let clip = rect.shrink2(vec2(8.0, 0.0)).intersect(ui.clip_rect());
            ui.painter().with_clip_rect(clip).text(
                pos2(rect.left() + 8.0, rect.bottom() - 14.0),
                eframe::egui::Align2::LEFT_CENTER,
                &image.name,
                FontId::proportional(12.0),
                color,
            );
            if response.on_hover_text(&image.name).clicked() {
                ask = Some(Ask::Look(Looks::image(folders, Some(image.id))));
            }
        }
    });
    ask
}

fn nudge(folders: HashSet<i64>, down: bool) -> Edit {
    Box::new(move |kit| {
        kit.nudge_folders(&folders, down);
        Ok(())
    })
}

/// Where the folders can go. They can't go inside themselves.
fn destinations(ui: &mut Ui, structure: &Structure, folders: &HashSet<i64>, edits: &mut Vec<Edit>) {
    if ui.button("The kit itself").clicked() {
        edits.push(move_to(folders.clone(), Spot::Inside(None)));
        ui.close();
    }
    ui.separator();
    let off = |id: i64| folders.iter().any(|&folder| structure.is_within(id, folder));
    if let Some(to) = folder_menu(ui, structure, off) {
        edits.push(move_to(folders.clone(), Spot::Inside(Some(to))));
    }
}

/// The menu of a selected folder. Returns whether to ask about deleting them.
pub fn menu(
    ui: &mut Ui,
    structure: &Structure,
    folders: &HashSet<i64>,
    edits: &mut Vec<Edit>,
) -> bool {
    let count = format::count(folders.len(), "folder", "folders");
    ui.menu_button(format!("Move {count} into"), |ui| {
        destinations(ui, structure, folders, edits);
    });
    for (text, down) in [("Move up", false), ("Move down", true)] {
        let command = if down { Command::MoveDown } else { Command::MoveUp };
        let button = Button::new(text).shortcut_text(shortcuts::text(ui.ctx(), command));
        if ui.add(button).clicked() {
            edits.push(nudge(folders.clone(), down));
            ui.close();
        }
    }
    ui.separator();
    let delete = ui.button(format!("Delete {count}…")).clicked();
    if delete {
        ui.close();
    }
    delete
}
