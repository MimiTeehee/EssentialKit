//! Templates of whole kits, on the Templates page: naming rules, folders, NFO
//! settings and images together, or only some of them.

use eframe::egui::{RichText, ScrollArea, Ui};

use super::{
    Action, PageContext, Uses, folder_builder, glass, nfo_editor,
    project::explain,
    templates::{NameField, Names, current_naming},
    theme::Palette,
    widgets::{card, checkbox, dialog, open_folder, primary_button, section_title},
};
use crate::{
    core::{
        kit_template::{KitTemplate, Parts},
        library::{Library, Naming},
    },
    utils::format,
};

#[derive(Default)]
pub struct State {
    names: Names,
    selected: Option<String>,
    /// The selected template as it is on disk.
    loaded: Option<(String, Result<KitTemplate, String>)>,
    prompt: Option<Prompt>,
}

enum Prompt {
    New { field: NameField, parts: Parts, there: Parts },
    Use { parts: Parts },
    Rename(NameField),
    Delete,
}

pub fn show(
    state: &mut State,
    builder: &mut folder_builder::State,
    editor: &mut nfo_editor::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let store = cx.kit_templates;
    let names = state.names.get(store).to_vec();
    let selected = state.selected.take().filter(|name| names.contains(name));
    let selected = selected.or_else(|| names.first().cloned());
    if let Some(name) = &selected
        && state.loaded.as_ref().is_none_or(|(loaded, _)| loaded != name)
    {
        let loaded = store.load(name).map(KitTemplate::upgraded).map_err(|error| explain(&error));
        state.loaded = Some((name.clone(), loaded));
    }
    state.selected.clone_from(&selected);

    ScrollArea::vertical().id_salt("kit_templates").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        card(ui, cx.palette, |ui| {
            section_title(ui, cx.palette, "Drumkit templates");
            let text = "Naming rules, folders, NFO settings and images of a kit in one template. \
                        Save all of them, or only some, such as the images.";
            ui.label(RichText::new(text).color(cx.palette.muted));
            ui.horizontal_wrapped(|ui| {
                for name in &names {
                    if ui.selectable_label(selected.as_ref() == Some(name), name).clicked() {
                        state.selected = Some(name.clone());
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                let there =
                    cx.library.as_deref().map(Parts::of_project).filter(|parts| parts.any());
                let save = ui
                    .add_enabled_ui(there.is_some(), |ui| ui.button("Save the open project…"))
                    .inner;
                let why = "Open a project that has naming rules or folders first.";
                if save.on_disabled_hover_text(why).clicked()
                    && let Some(there) = there
                {
                    let field = NameField::default();
                    state.prompt = Some(Prompt::New { field, parts: there, there });
                }
                if ui.button("Show template folder").clicked() {
                    open_folder(cx, store.folder());
                }
            });
        });
        if let Some(name) = &selected {
            contents(state, ui, cx, name);
        }
    });
    prompts(state, builder, editor, ui, cx, selected.as_deref().unwrap_or_default());
}

fn contents(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, name: &str) {
    let palette = cx.palette;
    let store = cx.kit_templates;
    let Some((_, loaded)) = state.loaded.take() else { return };
    card(ui, palette, |ui| {
        section_title(ui, palette, name);
        ui.horizontal_wrapped(|ui| {
            if let Ok(template) = &loaded {
                let ready = cx.library.is_some() && !cx.busy;
                let button = ui
                    .add_enabled_ui(ready, |ui| primary_button(ui, palette, "Use in this project"))
                    .inner;
                let why =
                    if cx.busy { "Wait for the running task." } else { "No project is open." };
                if button.on_disabled_hover_text(why).clicked() {
                    state.prompt = Some(Prompt::Use { parts: template.parts() });
                }
                if ui.button("Duplicate").clicked() {
                    match store.duplicate(name, template) {
                        Ok(copy) => {
                            state.names.forget();
                            state.selected = Some(copy);
                        }
                        Err(error) => cx.actions.push(Action::Report(explain(&error))),
                    }
                }
            }
            if ui.button("Rename…").clicked() {
                state.prompt = Some(Prompt::Rename(NameField::new(name)));
            }
            if ui.button("Delete…").clicked() {
                state.prompt = Some(Prompt::Delete);
            }
        });
        match &loaded {
            Err(error) => drop(ui.colored_label(palette.error, error)),
            Ok(template) => describe(ui, palette, template),
        }
    });
    state.loaded = Some((name.to_owned(), loaded));
}

fn describe(ui: &mut Ui, palette: Palette, template: &KitTemplate) {
    ui.spacing_mut().item_spacing.y = 4.0;
    let mut line = |what: &str, text: String| {
        ui.horizontal_wrapped(|ui| {
            ui.label(what);
            ui.label(RichText::new(text).color(palette.muted));
        });
    };
    if let Some(naming) = &template.naming {
        line("Naming", format::count(naming.template.rules.len(), "rule", "rules"));
    }
    if let Some(folders) = &template.folders {
        let names: Vec<&str> =
            folders.walk().into_iter().map(|(_, folder)| folder.name.as_str()).collect();
        line("Folders", names.join(", "));
    }
    let places = |has: fn(&crate::core::kit_template::FolderLook) -> bool| {
        let looks = template.looks.iter().filter(|look| has(look));
        let names = looks.map(|look| match look.path.last() {
            Some(name) => name.as_str(),
            None => "the kit",
        });
        names.collect::<Vec<_>>().join(", ")
    };
    let parts = template.parts();
    if parts.nfo {
        line("NFO settings", format!("for {}", places(|look| look.nfo.is_some())));
    }
    if parts.images {
        line("Images", format!("for {}", places(|look| look.image.is_some())));
    }
}

/// Checkboxes for the parts in `there`.
fn choose(ui: &mut Ui, parts: &mut Parts, there: Parts) {
    for (part, there, label) in [
        (&mut parts.naming, there.naming, "Naming rules"),
        (&mut parts.folders, there.folders, "Folders"),
        (&mut parts.nfo, there.nfo, "NFO settings"),
        (&mut parts.images, there.images, "Images"),
    ] {
        ui.add_enabled_ui(there, |ui| checkbox(ui, part, label));
    }
}

fn prompts(
    state: &mut State,
    builder: &mut folder_builder::State,
    editor: &mut nfo_editor::State,
    ui: &Ui,
    cx: &mut PageContext<'_>,
    selected: &str,
) {
    let Some(mut prompt) = state.prompt.take() else { return };
    let palette = cx.palette;
    let template = state.loaded.as_ref().and_then(|(_, loaded)| loaded.as_ref().ok());
    let has_folders = cx.library.as_ref().is_some_and(|library| library.structure().is_some());
    let mut confirmed = false;
    let mut cancelled = false;
    let mut possible = true;
    let modal = dialog("kit_template_prompt", palette).show(ui.ctx(), |ui| {
        ui.set_width(380.0);
        let confirm = match &mut prompt {
            Prompt::New { field, parts, there } => {
                section_title(ui, palette, "Save drumkit template");
                confirmed = field.show(ui, palette);
                choose(ui, parts, *there);
                possible = parts.any();
                "Save"
            }
            Prompt::Use { parts } => {
                section_title(ui, palette, &format!("Use “{selected}” in this project?"));
                let mut there = template.map_or(*parts, KitTemplate::parts);
                // Settings and images need folders to go to.
                if !has_folders && !parts.folders {
                    (there.nfo, there.images) = (false, false);
                    (parts.nfo, parts.images) = (false, false);
                }
                choose(ui, parts, there);
                let text = "What you tick replaces what the project has now. Folders that the \
                            template doesn't mention keep their settings and images. No sample \
                            is renamed or moved yet.";
                ui.label(RichText::new(text).color(palette.muted));
                possible = parts.any();
                "Use template"
            }
            Prompt::Rename(field) => {
                section_title(ui, palette, "Rename template");
                confirmed = field.show(ui, palette);
                "Rename"
            }
            Prompt::Delete => {
                section_title(ui, palette, &format!("Delete “{selected}”?"));
                ui.label("This can't be undone. Projects that used it stay as they are.");
                "Delete template"
            }
        };
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(possible, |ui| {
                confirmed |= primary_button(ui, palette, confirm).clicked();
            });
            cancelled = ui.button("Cancel").clicked();
        });
    });
    confirmed &= possible;
    if cancelled || (modal.should_close() && !confirmed) {
        return;
    }
    if !confirmed {
        state.prompt = Some(prompt);
        return;
    }
    let store = cx.kit_templates;
    let result = match &prompt {
        Prompt::New { field, parts, .. } => {
            let Some(library) = cx.library.as_deref() else { return };
            store.save(&field.text, library, *parts).map(Some)
        }
        Prompt::Use { parts } => {
            if let (Some(template), Some(library)) = (template, cx.library.take()) {
                apply(template, *parts, library, builder, editor, cx);
                cx.library = Some(library);
            }
            return;
        }
        Prompt::Rename(field) => store.rename(selected, &field.text).map(Some),
        Prompt::Delete => store.delete_with_images(selected).map(|()| None),
    };
    match (result, &mut prompt) {
        (Ok(name), _) => {
            state.names.forget();
            state.selected = name;
        }
        (Err(error), Prompt::New { field, .. } | Prompt::Rename(field)) => {
            field.fail(&error);
            state.prompt = Some(prompt);
        }
        (Err(error), _) => cx.actions.push(Action::Report(explain(&error))),
    }
}

fn apply(
    template: &KitTemplate,
    parts: Parts,
    library: &mut Library,
    builder: &mut folder_builder::State,
    editor: &mut nfo_editor::State,
    cx: &mut PageContext<'_>,
) {
    if parts.folders
        && let Some(folders) = &template.folders
        && !builder.use_folders(library, cx, folders)
    {
        // The rest would go to the wrong folders.
        return;
    }
    if parts.naming
        && let Some(part) = &template.naming
    {
        let naming = library.naming().cloned().unwrap_or_else(|| current_naming(cx));
        library.set_naming(Naming {
            template_name: part.name.clone(),
            template: part.template.clone(),
            ..naming
        });
    }
    let Some(kit) = library.structure() else { return };
    let looks = template.matches(kit);
    let mut lost = template.looks.len() - looks.len();
    if parts.nfo {
        let settings = looks.iter().filter_map(|(id, look)| Some((*id, look.nfo.clone()?)));
        editor.replace(library, settings.collect());
    }
    if parts.images {
        let mut images: Vec<(std::path::PathBuf, Uses)> = Vec::new();
        for (id, look) in &looks {
            let Some(name) = &look.image else { continue };
            let Some(file) = cx.kit_templates.image_file(name) else {
                lost += 1;
                continue;
            };
            match images.iter_mut().find(|(other, _)| *other == file) {
                Some((_, folders)) => folders.push((*id, look.fit)),
                None => images.push((file, vec![(*id, look.fit)])),
            }
        }
        let rows = looks.iter().filter(|(_, look)| look.image.is_some());
        let rows: Vec<_> = rows.map(|(id, look)| (*id, look.cover)).collect();
        if let Err(error) = library.set_cover_rows(&rows) {
            tracing::error!(%error, "rows of images not stored");
            cx.actions.push(Action::Report(explain(&error)));
        }
        if !images.is_empty() {
            cx.actions.push(Action::AssignImages(images));
        }
    }
    let mut text = "The template is in use.".to_owned();
    if lost > 0 && (parts.nfo || parts.images) {
        let folders = format::count(lost, "folder", "folders");
        text = format!("The template is in use, except for {folders} that this kit doesn't have.");
    }
    cx.actions.push(Action::Report(text));
}
