//! Saved folder structures, on the Templates page.

use eframe::egui::{RichText, ScrollArea, Ui};

use super::{
    Action, PageContext, folder_builder, glass,
    project::explain,
    templates::{NameField, Names},
    widgets::{card, dialog, open_folder, primary_button, section_title},
};
use crate::core::{folder_engine::FolderTemplate, module::Module};

#[derive(Default)]
pub struct State {
    names: Names,
    selected: Option<String>,
    /// The selected template as it is on disk.
    loaded: Option<(String, Result<FolderTemplate, String>)>,
    prompt: Option<Prompt>,
}

enum Prompt {
    New(NameField),
    Rename(NameField),
    Delete,
}

pub fn show(
    state: &mut State,
    builder: &mut folder_builder::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let store = cx.folder_templates;
    let names: Vec<String> = store
        .built_in()
        .iter()
        .map(|name| (*name).to_owned())
        .chain(state.names.get(store).iter().cloned())
        .collect();
    let selected = state.selected.take().filter(|name| names.contains(name));
    let selected = selected.unwrap_or_else(|| names[0].clone());
    if state.loaded.as_ref().is_none_or(|(name, _)| *name != selected) {
        let loaded = store.load_or_built_in(&selected).map_err(|error| explain(&error));
        state.loaded = Some((selected.clone(), loaded));
    }
    state.selected = Some(selected.clone());

    ScrollArea::vertical().id_salt("folder_templates").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        card(ui, cx.palette, |ui| {
            section_title(ui, cx.palette, "Folder templates");
            let text = "Folder structures for the Folder Builder that you can use in any project.";
            ui.label(RichText::new(text).color(cx.palette.muted));
            ui.horizontal_wrapped(|ui| {
                for name in &names {
                    if ui.selectable_label(selected == *name, name).clicked() {
                        state.selected = Some(name.clone());
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                let ready = cx.library.as_ref().is_some_and(|library| {
                    library.structure().is_some_and(|kit| !kit.folders().is_empty())
                });
                let button = ui
                    .add_enabled_ui(ready, |ui| ui.button("Save the open project's folders…"))
                    .inner;
                if button.on_disabled_hover_text("No project with folders is open.").clicked() {
                    state.prompt = Some(Prompt::New(NameField::default()));
                }
                if ui.button("Show template folder").clicked() {
                    open_folder(cx, store.folder());
                }
            });
        });
        contents(state, builder, ui, cx, &selected);
    });
    prompts(state, ui, cx, &selected);
}

fn contents(
    state: &mut State,
    builder: &mut folder_builder::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    name: &str,
) {
    let palette = cx.palette;
    let store = cx.folder_templates;
    let Some((_, loaded)) = state.loaded.take() else { return };
    card(ui, palette, |ui| {
        section_title(ui, palette, name);
        ui.horizontal_wrapped(|ui| {
            if let Ok(template) = &loaded {
                let button = ui.add_enabled_ui(cx.library.is_some(), |ui| {
                    primary_button(ui, palette, "Use in this project")
                });
                if button.inner.on_disabled_hover_text("No project is open.").clicked() {
                    builder.offer_template(name.to_owned());
                    cx.actions.push(Action::Navigate(Module::FolderBuilder));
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
            if store.built_in().contains(&name) {
                ui.label(RichText::new("Built in").color(palette.muted));
            } else {
                if ui.button("Rename…").clicked() {
                    state.prompt = Some(Prompt::Rename(NameField::new(name)));
                }
                if ui.button("Delete…").clicked() {
                    state.prompt = Some(Prompt::Delete);
                }
            }
        });
        match &loaded {
            Err(error) => drop(ui.colored_label(palette.error, error)),
            Ok(template) => {
                ui.spacing_mut().item_spacing.y = 4.0;
                for (depth, folder) in template.walk() {
                    ui.horizontal(|ui| {
                        ui.add_space(depth as f32 * 20.0);
                        ui.label(&folder.name);
                        let categories = folder.categories.join(", ");
                        if !categories.is_empty() && categories != folder.name {
                            let text = format!("holds {categories}");
                            ui.label(RichText::new(text).small().color(palette.muted));
                        }
                    });
                }
            }
        }
    });
    state.loaded = Some((name.to_owned(), loaded));
}

fn prompts(state: &mut State, ui: &Ui, cx: &mut PageContext<'_>, selected: &str) {
    let Some(mut prompt) = state.prompt.take() else { return };
    let palette = cx.palette;
    let mut confirmed = false;
    let mut cancelled = false;
    let modal = dialog("folder_template_prompt", palette).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        let confirm = match &mut prompt {
            Prompt::New(field) => {
                section_title(ui, palette, "Save folder template");
                confirmed = field.show(ui, palette);
                "Save"
            }
            Prompt::Rename(field) => {
                section_title(ui, palette, "Rename template");
                confirmed = field.show(ui, palette);
                "Rename"
            }
            Prompt::Delete => {
                section_title(ui, palette, &format!("Delete “{selected}”?"));
                ui.label("This can't be undone. Projects that used it keep their folders.");
                "Delete template"
            }
        };
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            confirmed |= primary_button(ui, palette, confirm).clicked();
            cancelled = ui.button("Cancel").clicked();
        });
    });
    if cancelled || (modal.should_close() && !confirmed) {
        return;
    }
    if !confirmed {
        state.prompt = Some(prompt);
        return;
    }
    let store = cx.folder_templates;
    let result = match &prompt {
        Prompt::New(field) => {
            let library = cx.library.as_deref();
            let Some(kit) = library.and_then(|library| library.structure()) else { return };
            let categories = library.map_or(&[][..], |library| library.categories());
            store.create(&field.text, &kit.to_template(categories)).map(Some)
        }
        Prompt::Rename(field) => store.rename(selected, &field.text).map(Some),
        Prompt::Delete => store.delete(selected).map(|()| None),
    };
    match (result, &mut prompt) {
        (Ok(name), _) => {
            state.names.forget();
            state.selected = name;
        }
        (Err(error), Prompt::New(field) | Prompt::Rename(field)) => {
            field.fail(&error);
            state.prompt = Some(prompt);
        }
        (Err(error), Prompt::Delete) => cx.actions.push(Action::Report(explain(&error))),
    }
}
