//! Saved templates: a page for each kind, and the naming templates.

use std::time::{Duration, Instant};

use serde::{Serialize, de::DeserializeOwned};

use eframe::egui::{Frame, Key, Margin, RichText, ScrollArea, TextEdit, Ui};

use super::{
    Action, PageContext, folder_builder, folder_templates, glass, kit_templates, nfo_editor,
    nfo_templates,
    project::explain,
    theme::Palette,
    widgets::{card, dialog, open_folder, page_header, primary_button, section_title},
};
use crate::core::{
    library::Naming,
    module::Module,
    naming_engine::{Template, describe},
    template_engine::{BUILT_IN, TemplateStore, is_built_in},
};

/// The saved names, read again now and then in case the folder changed.
#[derive(Default)]
pub struct Names {
    names: Vec<String>,
    read: Option<Instant>,
}

impl Names {
    const FRESH: Duration = Duration::from_secs(1);

    pub fn get<T: Serialize + DeserializeOwned>(&mut self, store: &TemplateStore<T>) -> &[String] {
        if self.read.is_none_or(|read| read.elapsed() > Self::FRESH) {
            match store.list() {
                Ok(names) => self.names = names,
                Err(error) => tracing::warn!(%error, "templates were not listed"),
            }
            self.read = Some(Instant::now());
        }
        &self.names
    }

    pub fn forget(&mut self) {
        self.read = None;
    }
}

#[derive(Default)]
pub struct State {
    names: Names,
    selected: Option<String>,
    /// The selected template as it is on disk.
    loaded: Option<(String, Result<Template, String>)>,
    prompt: Option<Prompt>,
    kind: Kind,
    folders: folder_templates::State,
    nfo: nfo_templates::State,
    kits: kit_templates::State,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Kind {
    #[default]
    Naming,
    Folders,
    Nfo,
    Kits,
}

enum Prompt {
    /// Copy of the open project's rules under a new name.
    New(NameField),
    Rename(NameField),
    Delete,
    /// Replace the rules of the open project.
    Use,
}

/// A name being typed.
#[derive(Default)]
pub struct NameField {
    pub text: String,
    pub error: Option<String>,
    opened: bool,
}

impl NameField {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_owned(), ..Self::default() }
    }

    pub fn fail(&mut self, error: &impl ToString) {
        self.error = Some(explain(error));
        self.opened = false;
    }

    /// Returns whether Enter was pressed.
    pub fn show(&mut self, ui: &mut Ui, palette: Palette) -> bool {
        self.show_as(ui, palette, "Template name")
    }

    pub fn show_as(&mut self, ui: &mut Ui, palette: Palette, hint: &str) -> bool {
        let edit = TextEdit::singleline(&mut self.text)
            .hint_text(hint)
            .margin(Margin::symmetric(8, 6))
            .desired_width(f32::INFINITY);
        let edit = ui.add(edit);
        if !self.opened {
            edit.request_focus();
            self.opened = true;
        }
        if let Some(error) = &self.error {
            ui.colored_label(palette.warning, error);
        }
        edit.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
    }
}

pub fn show(
    state: &mut State,
    builder: &mut folder_builder::State,
    editor: &mut nfo_editor::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    page_header(ui, cx.palette, Module::Templates);
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.kind, Kind::Naming, "Naming");
        ui.selectable_value(&mut state.kind, Kind::Folders, "Folder structures");
        ui.selectable_value(&mut state.kind, Kind::Nfo, "NFO files");
        ui.selectable_value(&mut state.kind, Kind::Kits, "Drumkits and images");
    });
    ui.add_space(4.0);
    match state.kind {
        Kind::Naming => naming(state, ui, cx),
        Kind::Folders => folder_templates::show(&mut state.folders, builder, ui, cx),
        Kind::Nfo => nfo_templates::show(&mut state.nfo, editor, ui, cx),
        Kind::Kits => kit_templates::show(&mut state.kits, builder, editor, ui, cx),
    }
}

fn naming(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let names = state.names.get(cx.templates).to_vec();
    let selected = state
        .selected
        .take()
        .filter(|name| names.contains(name))
        .unwrap_or_else(|| BUILT_IN.to_owned());
    if state.loaded.as_ref().is_none_or(|(name, _)| *name != selected) {
        let loaded = cx.templates.load_or_built_in(&selected).map_err(|error| explain(&error));
        state.loaded = Some((selected.clone(), loaded));
    }
    state.selected = Some(selected.clone());

    ScrollArea::vertical().id_salt("templates").auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        card(ui, cx.palette, |ui| {
            section_title(ui, cx.palette, "Naming templates");
            ui.label(
                RichText::new("Rules for the Bulk Renamer that you can use in any project.")
                    .color(cx.palette.muted),
            );
            ui.horizontal_wrapped(|ui| {
                for name in std::iter::once(BUILT_IN).chain(names.iter().map(String::as_str)) {
                    if ui.selectable_label(selected == name, name).clicked() {
                        state.selected = Some(name.to_owned());
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                let in_project = cx.library.is_some();
                let button =
                    ui.add_enabled_ui(in_project, |ui| ui.button("Save the open project's rules…"));
                if button.inner.on_disabled_hover_text("No project is open.").clicked() {
                    state.prompt = Some(Prompt::New(NameField::default()));
                }
                if ui.button("Show template folder").clicked() {
                    open_folder(cx, cx.templates.folder().to_path_buf().as_path());
                }
            });
        });
        contents(state, ui, cx, &selected);
    });
    prompts(state, ui, cx, &selected);
}

fn contents(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, name: &str) {
    let palette = cx.palette;
    let loaded = state.loaded.as_ref().map(|(_, loaded)| loaded.clone());
    let Some(loaded) = loaded else { return };
    card(ui, palette, |ui| {
        section_title(ui, palette, name);
        ui.horizontal_wrapped(|ui| {
            if let Ok(template) = &loaded {
                let button = ui.add_enabled_ui(cx.library.is_some(), |ui| {
                    primary_button(ui, palette, "Use in this project")
                });
                if button.inner.on_disabled_hover_text("No project is open.").clicked() {
                    state.prompt = Some(Prompt::Use);
                }
                if ui.button("Duplicate").clicked() {
                    match cx.templates.duplicate(name, template) {
                        Ok(copy) => {
                            state.names.forget();
                            state.selected = Some(copy);
                            // Listed before the next look at `selected`.
                            state.names.get(cx.templates);
                        }
                        Err(error) => cx.actions.push(Action::Report(explain(&error))),
                    }
                }
            }
            if is_built_in(name) {
                ui.label(
                    RichText::new("Built in. Duplicate it to change the copy.")
                        .color(palette.muted),
                );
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
                for rule in &template.rules {
                    let color = if rule.enabled { palette.text } else { palette.muted };
                    ui.horizontal(|ui| {
                        Frame::new().show(ui, |ui| {
                            ui.set_width(150.0);
                            ui.label(RichText::new(&rule.name).color(color));
                        });
                        let mut what = describe(rule);
                        if !rule.enabled {
                            what.push_str(" (off)");
                        }
                        ui.label(RichText::new(what).color(palette.muted));
                    });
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
    let modal = dialog("template_prompt", palette).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        let confirm = match &mut prompt {
            Prompt::New(field) => {
                section_title(ui, palette, "Save naming template");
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
                ui.label("This can't be undone. Projects that use it keep their rules.");
                "Delete template"
            }
            Prompt::Use => {
                section_title(ui, palette, &format!("Use “{selected}” in this project?"));
                ui.label("It replaces the project's naming rules. No sample is renamed yet.");
                "Use template"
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
    let result = match &prompt {
        Prompt::New(field) => {
            let current = current_naming(cx).template;
            cx.templates.create(&field.text, &current).map(Some)
        }
        Prompt::Rename(field) => {
            let renamed = cx.templates.rename(selected, &field.text);
            if let Ok(name) = &renamed
                && cx.settings.naming.template == selected
            {
                cx.settings.naming.template.clone_from(name);
            }
            renamed.map(Some)
        }
        Prompt::Delete => {
            let deleted = cx.templates.delete(selected);
            if deleted.is_ok() && cx.settings.naming.template == selected {
                cx.settings.naming.template = BUILT_IN.to_owned();
            }
            deleted.map(|()| None)
        }
        Prompt::Use => {
            let naming = current_naming(cx);
            if let (Some((_, Ok(template))), Some(library)) = (&state.loaded, &mut cx.library) {
                let template = template.clone();
                library.set_naming(Naming {
                    template_name: selected.to_owned(),
                    template,
                    ..naming
                });
                cx.actions.push(Action::Navigate(Module::BulkRenamer));
            }
            return;
        }
    };
    match (result, &mut prompt) {
        (Ok(name), _) => {
            state.names.forget();
            state.names.get(cx.templates);
            state.selected = name;
        }
        (Err(error), Prompt::New(field) | Prompt::Rename(field)) => {
            field.fail(&error);
            state.prompt = Some(prompt);
        }
        (Err(error), _) => cx.actions.push(Action::Report(explain(&error))),
    }
}

/// The open project's rules, or what a project without any starts with.
pub fn current_naming(cx: &PageContext<'_>) -> Naming {
    let own = cx.library.as_ref().and_then(|library| library.naming().cloned());
    own.unwrap_or_else(|| starting_naming(cx))
}

pub fn starting_naming(cx: &PageContext<'_>) -> Naming {
    let wanted = &cx.settings.naming;
    let (template_name, template) = match cx.templates.load_or_built_in(&wanted.template) {
        Ok(template) => (wanted.template.clone(), template),
        Err(error) => {
            tracing::warn!(%error, "using the built-in naming template instead");
            (BUILT_IN.to_owned(), Template::default())
        }
    };
    Naming { template_name, source: wanted.source, number_repeats: wanted.number_repeats, template }
}
