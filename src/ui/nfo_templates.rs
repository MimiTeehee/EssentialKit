//! Saved NFO settings, on the Templates page.

use eframe::egui::{RichText, ScrollArea, Ui};

use super::{
    Action, PageContext, glass, nfo_editor,
    project::explain,
    templates::{NameField, Names},
    widgets::{card, dialog, open_folder, primary_button, section_title},
};
use crate::core::{module::Module, nfo_engine::NfoTemplate};

#[derive(Default)]
pub struct State {
    names: Names,
    selected: Option<String>,
    /// The selected template as it is on disk.
    loaded: Option<(String, Result<NfoTemplate, String>)>,
    prompt: Option<Prompt>,
}

enum Prompt {
    Rename(NameField),
    Delete,
}

pub fn show(
    state: &mut State,
    editor: &mut nfo_editor::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let store = cx.nfo_templates;
    let names = state.names.get(store).to_vec();
    let selected = state.selected.take().filter(|name| names.contains(name));
    let selected = selected.or_else(|| names.first().cloned());
    if let Some(name) = &selected
        && state.loaded.as_ref().is_none_or(|(loaded, _)| loaded != name)
    {
        let loaded = store.load(name).map_err(|error| explain(&error));
        state.loaded = Some((name.clone(), loaded));
    }
    state.selected.clone_from(&selected);

    ScrollArea::vertical().id_salt("nfo_templates").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        card(ui, cx.palette, |ui| {
            section_title(ui, cx.palette, "NFO templates");
            let text = if names.is_empty() {
                "None yet. In the NFO Editor, set up a folder and save its settings as a template."
            } else {
                "Folder settings for the NFO Editor that you can use in any project."
            };
            ui.label(RichText::new(text).color(cx.palette.muted));
            ui.horizontal_wrapped(|ui| {
                for name in &names {
                    if ui.selectable_label(selected.as_ref() == Some(name), name).clicked() {
                        state.selected = Some(name.clone());
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open the NFO Editor").clicked() {
                    cx.actions.push(Action::Navigate(Module::NfoEditor));
                }
                if ui.button("Show template folder").clicked() {
                    open_folder(cx, store.folder());
                }
            });
        });
        if let Some(name) = &selected {
            contents(state, editor, ui, cx, name);
        }
    });
    if let Some(name) = &selected {
        prompts(state, ui, cx, name);
    }
}

fn contents(
    state: &mut State,
    editor: &mut nfo_editor::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    name: &str,
) {
    let palette = cx.palette;
    let store = cx.nfo_templates;
    let Some((_, loaded)) = state.loaded.clone() else { return };
    card(ui, palette, |ui| {
        section_title(ui, palette, name);
        ui.horizontal_wrapped(|ui| {
            if let Ok(template) = &loaded {
                let ready =
                    cx.library.as_ref().is_some_and(|library| library.structure().is_some());
                let button = ui
                    .add_enabled_ui(ready, |ui| primary_button(ui, palette, "Use in this project"))
                    .inner;
                if button.on_disabled_hover_text("No project with folders is open.").clicked() {
                    editor.offer_template(name.to_owned());
                    cx.actions.push(Action::Navigate(Module::NfoEditor));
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
            Ok(template) => {
                ui.monospace(template.text.text().trim_end());
                if template.text.text().to_lowercase().contains("{folder}") {
                    let text = "{folder} becomes the name of each folder that you use it for.";
                    ui.label(RichText::new(text).color(palette.muted));
                }
            }
        }
    });
}

fn prompts(state: &mut State, ui: &Ui, cx: &mut PageContext<'_>, selected: &str) {
    let Some(mut prompt) = state.prompt.take() else { return };
    let palette = cx.palette;
    let mut confirmed = false;
    let mut cancelled = false;
    let modal = dialog("nfo_template_prompt", palette).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        let confirm = match &mut prompt {
            Prompt::Rename(field) => {
                section_title(ui, palette, "Rename template");
                confirmed = field.show(ui, palette);
                "Rename"
            }
            Prompt::Delete => {
                section_title(ui, palette, &format!("Delete “{selected}”?"));
                ui.label("This can't be undone. Folders that used it keep their settings.");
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
    let store = cx.nfo_templates;
    let result = match &prompt {
        Prompt::Rename(field) => store.rename(selected, &field.text).map(Some),
        Prompt::Delete => store.delete(selected).map(|()| None),
    };
    match (result, &mut prompt) {
        (Ok(name), _) => {
            let default = &mut cx.settings.nfo.template;
            if default == selected {
                *default = name.clone().unwrap_or_default();
            }
            state.names.forget();
            state.selected = name;
        }
        (Err(error), Prompt::Rename(field)) => {
            field.fail(&error);
            state.prompt = Some(prompt);
        }
        (Err(error), Prompt::Delete) => cx.actions.push(Action::Report(explain(&error))),
    }
}
