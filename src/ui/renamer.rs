//! Bulk Renamer: rules on one side, what they do to every filename on the
//! other, and past renames.

use std::{
    collections::{BTreeSet, HashMap},
    path::PathBuf,
    sync::mpsc::{Receiver, TryRecvError, channel},
};

use eframe::egui::{
    self, Align, Button, Color32, CursorIcon, Frame, Key, Label, Layout, Margin, Panel, Popup,
    PopupCloseBehavior, RichText, Role, ScrollArea, Sense, Spinner, Stroke, StrokeKind, TextEdit,
    Ui, WidgetInfo, pos2, vec2,
};
use egui_extras::{Column, TableBuilder};

use super::{
    Action, PageContext, glass,
    project::explain,
    rule_editor::{self, Selected},
    shortcuts,
    templates::{NameField, Names, starting_naming},
    theme::{self, Palette},
    widgets::{
        checkbox, combo, dialog, empty_state, import_menu, page_row, primary_button, section_title,
    },
};
use crate::{
    config::Command,
    core::{
        importer::now,
        library::{Library, NameChange, NameSource, Naming},
        naming_engine::{Case, NumberStyle, Replacement, Template},
        rename_plan::{self, Choice, DiskNames, Plan, Request, Row, Scope, Status},
        template_engine::{BUILT_IN, is_built_in},
    },
    database::models::{Location, RenameItem},
    utils::format,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    Preview,
    History,
}

#[derive(Default)]
pub struct State {
    /// The project this state belongs to.
    project: PathBuf,
    /// What another page asked to rename.
    requested: Option<Scope>,
    tab: Tab,
    /// Progressive disclosure: Advanced per-category rule drawer (closed by default).
    show_rules: bool,
    scope: Scope,
    /// Quick inline strip/replace inputs in Simple Mode.
    quick_remove: String,
    quick_from: String,
    quick_to: String,
    /// Folders to choose from, and the library revision they are from.
    folders: Option<(u64, Vec<String>)>,
    choices: HashMap<i64, Choice>,
    /// Never remembered: renaming originals has to be asked for each time.
    rename_originals: bool,

    /// Rules of a project that has none of its own yet.
    starting: Option<Naming>,
    selected: Selected,
    names: Names,
    /// The template the rules came from, to tell whether they were changed.
    saved: Option<(String, Option<Template>)>,

    disk: DiskNames,
    /// What `disk` was read for.
    disk_for: Option<(u64, Scope, bool)>,
    reading: Option<Receiver<DiskNames>>,

    plan: Plan,
    /// What `plan` was made from.
    made_from: Option<Inputs>,
    /// Set by changes that `Inputs` does not see.
    outdated: bool,
    filter: Option<Status>,
    visible: Vec<usize>,

    highlighted: Option<i64>,
    editing: Option<Editing>,
    /// A batch in the history whose names are shown.
    expanded: Option<(i64, Vec<RenameItem>)>,
    prompt: Option<Prompt>,
}

#[derive(Clone, PartialEq)]
struct Inputs {
    revision: u64,
    scope: Scope,
    rename_originals: bool,
    naming: Naming,
}

/// A new name being typed in the table.
struct Editing {
    sample: i64,
    text: String,
    opened: bool,
}

enum Prompt {
    SaveAs(NameField),
    /// Save over the template the rules came from.
    Overwrite,
    /// Replace changed rules with this template.
    Load(String),
    DeleteRule(usize),
    /// The user's own files are about to be renamed.
    Originals(Vec<NameChange>, usize),
}

impl State {
    pub fn open(&mut self, scope: Scope) {
        self.requested = Some(scope);
    }

    fn ready(&self) -> bool {
        self.reading.is_none()
    }
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let Some(library) = cx.library.take() else {
        page_row(ui, |ui| drop(ui.heading("Bulk Renamer")));
        empty_state(
            ui,
            cx.palette,
            "No project is open",
            "The renamer works on the samples of a project.",
            |ui| {
                if primary_button(ui, cx.palette, "New project…").clicked() {
                    cx.actions.push(Action::NewProject);
                }
                if ui.button("Open project…").clicked() {
                    cx.actions.push(Action::ChooseProject);
                }
            },
        );
        return;
    };
    if state.project != library.folder() {
        *state = State {
            project: library.folder().to_path_buf(),
            requested: state.requested.take(),
            ..State::default()
        };
    }
    if let Some(scope) = state.requested.take() {
        state.scope = scope;
        state.filter = None;
        state.tab = Tab::Preview;
    }
    if library.samples().is_empty() {
        page_row(ui, |ui| drop(ui.heading("Bulk Renamer")));
        empty_state(
            ui,
            cx.palette,
            "No samples to rename",
            "Import some first. Drop files, folders or ZIP kits anywhere in this window.",
            |ui| import_menu(ui, cx),
        );
        return;
    }

    let mut naming = match library.naming() {
        Some(naming) => naming.clone(),
        None => state.starting.get_or_insert_with(|| starting_naming(cx)).clone(),
    };
    let before = naming.clone();
    refresh(state, ui, library, &naming);

    let wide = ui.available_width() > 700.0;
    let rules_changed = is_template_changed(state, cx, &naming);
    header(state, ui, cx, library, rules_changed);
    if state.tab == Tab::History {
        history(state, ui, cx, library);
    } else if state.show_rules {
        let margin = Margin { right: 6, ..glass::SHEET };
        let side = Frame::new().inner_margin(margin);
        if wide {
            Panel::left("rules")
                .default_size(320.0)
                .size_range(270.0..=460.0)
                .show_separator_line(false)
                .frame(side)
                .show(ui, |ui| {
                    glass::behind(ui, cx.palette, margin);
                    rules(state, ui, cx, library, &mut naming);
                });
            let gap = Margin { left: 12, ..Margin::ZERO };
            glass::main_sheet(ui, cx.palette, gap, |ui| {
                preview(state, ui, cx, library, &mut naming)
            });
        } else {
            glass::main_sheet(ui, cx.palette, Margin::ZERO, |ui| {
                rules(state, ui, cx, library, &mut naming);
            });
        }
    } else {
        glass::main_sheet(ui, cx.palette, Margin::ZERO, |ui| {
            preview(state, ui, cx, library, &mut naming)
        });
    }
    prompts(state, ui, cx, &mut naming);
    if naming != before {
        library.set_naming(naming);
        // The preview follows in the next frame.
        ui.ctx().request_repaint();
    }
}

/// Brings the preview up to date, but only after a change.
fn refresh(state: &mut State, ui: &Ui, library: &Library, naming: &Naming) {
    let gone = match &state.scope {
        Scope::Category(id) => library.category(*id).is_none(),
        Scope::Samples(ids) => !library.samples().iter().any(|sample| ids.contains(&sample.id)),
        Scope::All | Scope::Folder(_) => false,
    };
    if gone {
        state.scope = Scope::All;
    }

    let wanted = (library.revision(), state.scope.clone(), state.rename_originals);
    if state.disk_for.as_ref() != Some(&wanted) {
        let folders = rename_plan::folders(library, &state.scope, state.rename_originals);
        state.disk_for = Some(wanted);
        state.disk = DiskNames::default();
        state.reading = None;
        if !folders.is_empty() {
            let (sender, receiver) = channel();
            let ctx = ui.ctx().clone();
            let read = move || {
                // Fails only when the answer is not needed any more.
                let _ = sender.send(DiskNames::read(&folders));
                ctx.request_repaint();
            };
            match std::thread::Builder::new().name("folder check".to_owned()).spawn(read) {
                Ok(_) => state.reading = Some(receiver),
                // Renaming itself never overwrites, so this only costs a warning.
                Err(error) => tracing::error!(%error, "folders were not checked"),
            }
        }
    }
    if let Some(reading) = &state.reading {
        match reading.try_recv() {
            Ok(disk) => {
                state.disk = disk;
                state.reading = None;
                state.outdated = true;
            }
            Err(TryRecvError::Disconnected) => state.reading = None,
            Err(TryRecvError::Empty) => {}
        }
    }

    let inputs = Inputs {
        revision: library.revision(),
        scope: state.scope.clone(),
        rename_originals: state.rename_originals,
        naming: naming.clone(),
    };
    if state.outdated || state.made_from.as_ref() != Some(&inputs) {
        state.plan = rename_plan::build(&Request {
            library,
            naming,
            scope: &state.scope,
            choices: &state.choices,
            rename_originals: state.rename_originals,
            disk: &state.disk,
        });
        state.made_from = Some(inputs);
        state.outdated = false;
        if state.filter.is_some_and(|status| state.plan.count(status) == 0) {
            state.filter = None;
        }
        show_filtered(state);
    }
}

fn show_filtered(state: &mut State) {
    let filter = state.filter;
    let rows = state.plan.rows.iter().enumerate();
    state.visible = rows
        .filter(|(_, row)| filter.is_none_or(|status| row.status == status))
        .map(|(index, _)| index)
        .collect();
}

fn is_template_changed(state: &mut State, cx: &PageContext<'_>, naming: &Naming) -> bool {
    if state.saved.as_ref().is_none_or(|(name, _)| *name != naming.template_name) {
        let template = cx.templates.load_or_built_in(&naming.template_name).ok();
        state.saved = Some((naming.template_name.clone(), template));
    }
    let saved = state.saved.as_ref().and_then(|(_, template)| template.as_ref());
    saved != Some(&naming.template)
}

fn header(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    rules_changed: bool,
) {
    let palette = cx.palette;
    page_row(ui, |ui| {
        ui.heading("Bulk Renamer");
        ui.add_space(8.0);
        let active_tab = usize::from(state.tab == Tab::History);
        if let Some(clicked) = theme::draw_segmented_glass_tabs(
            ui,
            ui.scope_id().with("renamer_tabs"),
            &["Preview", "History"],
            active_tab,
            168.0,
            30.0,
            palette,
        ) {
            state.tab = if clicked == 1 { Tab::History } else { Tab::Preview };
            if state.tab == Tab::History {
                state.show_rules = false;
            }
        }
        ui.add_space(4.0);
        // Single progressive-disclosure "Rules" drawer toggle across all window widths.
        let (r_rect, r_resp) = ui.allocate_exact_size(vec2(72.0, 28.0), Sense::click());
        r_resp.widget_info(|| WidgetInfo::selected(Role::Button, true, state.show_rules, "Rules"));
        let fill = if state.show_rules {
            palette.accent.gamma_multiply(0.22)
        } else if r_resp.hovered() {
            palette.raised
        } else {
            palette.rail
        };
        ui.painter().rect_filled(r_rect, 9.0, fill);
        let edge = if state.show_rules { palette.accent } else { palette.line };
        ui.painter().rect_stroke(r_rect, 9.0, Stroke::new(1.0, edge), StrokeKind::Inside);
        let label_pos =
            if rules_changed { r_rect.center() - vec2(4.0, 0.0) } else { r_rect.center() };
        ui.painter().text(
            label_pos,
            egui::Align2::CENTER_CENTER,
            "Rules",
            if state.show_rules { theme::strong(13.0) } else { egui::FontId::proportional(13.0) },
            palette.text,
        );
        if rules_changed {
            ui.painter().circle_filled(
                pos2(r_rect.right() - 10.0, r_rect.center().y),
                3.0,
                palette.accent,
            );
        }
        if r_resp
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text("Show or hide per-category naming rules and word cleanup")
            .clicked()
        {
            state.show_rules = !state.show_rules;
            if state.show_rules {
                state.tab = Tab::Preview;
            }
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let changes = state.plan.rows.iter().filter(|row| row.change.is_some()).count();
            let text = match changes {
                0 => "Rename".to_owned(),
                _ => format!("Rename {}", format::count(changes, "sample", "samples")),
            };
            let enabled = changes > 0 && !cx.busy && state.ready();
            let button = ui.add_enabled_ui(enabled, |ui| primary_button(ui, palette, &text));
            let reason = if cx.busy {
                "Wait for the import or rename that is running."
            } else if state.ready() {
                "No new names to give. Check the preview."
            } else {
                "The folders are still being checked."
            };
            if button.inner.on_disabled_hover_text(reason).clicked() {
                let changes = state.plan.changes();
                let originals = originals_among(library, &changes);
                if originals > 0 {
                    state.prompt = Some(Prompt::Originals(changes, originals));
                } else {
                    cx.actions.push(Action::Rename(changes));
                }
            }
            if !state.ready() {
                ui.add(Spinner::new().size(16.0));
            }
        });
    });
}

/// How many of the user's own files these changes rename on disk.
fn originals_among(library: &Library, changes: &[NameChange]) -> usize {
    let on_disk: std::collections::HashSet<i64> =
        changes.iter().filter(|change| change.path.is_some()).map(|change| change.sample).collect();
    let samples = library.samples().iter();
    samples
        .filter(|sample| matches!(sample.info.location, Location::Reference(_)))
        .filter(|sample| on_disk.contains(&sample.id))
        .count()
}

fn rules(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    naming: &mut Naming,
) {
    ScrollArea::vertical().id_salt("rules").auto_shrink(false).show(ui, |ui| {
        // Room for the scroll bar.
        ui.set_max_width(ui.available_width() - 8.0);
        let delete = rule_editor::show(
            ui,
            cx.palette,
            &mut state.selected,
            &mut naming.template,
            library.categories(),
        );
        if let Some(index) = delete {
            state.prompt = Some(Prompt::DeleteRule(index));
        }
    });
}

fn quick_preset_template(preset: &str) -> Option<Template> {
    let mut base = Template::default();
    match preset {
        "Clean Numbered" => {
            for rule in &mut base.rules {
                rule.case = Case::Title;
                rule.numbers = NumberStyle::Original;
                rule.separator = " ".to_owned();
                rule.word_separator = " ".to_owned();
            }
            Some(base)
        }
        "Kit Pack Caps" => {
            for rule in &mut base.rules {
                rule.case = Case::Upper;
                rule.numbers = NumberStyle::Original;
                rule.separator = "_".to_owned();
                rule.word_separator = "_".to_owned();
            }
            Some(base)
        }
        "Keep Words, Clean Junk" => {
            for rule in &mut base.rules {
                rule.case = Case::Title;
                rule.numbers = NumberStyle::Original;
                rule.prefix.clear();
                rule.separator.clear();
                rule.word_separator = " ".to_owned();
                rule.max_words = None;
                rule.drop_category_words = false;
            }
            Some(base)
        }
        _ => None,
    }
}

fn template_inline(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, naming: &mut Naming) {
    let changed = is_template_changed(state, cx, naming);
    let exists = state.saved.as_ref().and_then(|(_, t)| t.as_ref()).is_some();

    let current = naming.template_name.as_str();
    let mut shown = if current.is_empty() { "None".to_owned() } else { current.to_owned() };
    if changed {
        shown.push_str(" (changed)");
    }
    let mut picked = None;
    let mut quick_picked = None;
    combo(ui, "template", "Template", &shown, 185.0, |ui| {
        ui.label(RichText::new("Templates").small().color(cx.palette.muted));
        let names = state.names.get(cx.templates);
        for name in std::iter::once(BUILT_IN).chain(names.iter().map(String::as_str)) {
            if ui.selectable_label(name == current, name).clicked() {
                picked = Some(name.to_owned());
            }
        }
        ui.separator();
        ui.label(RichText::new("Quick styles").small().color(cx.palette.muted));
        for preset in ["Clean Numbered", "Kit Pack Caps", "Keep Words, Clean Junk"] {
            if ui.button(preset).clicked() {
                quick_picked = Some(preset);
                ui.close();
            }
        }
    });
    if let Some(name) = picked
        && (changed || name != current)
    {
        state.prompt = Some(Prompt::Load(name));
    }
    if let Some(preset) = quick_picked
        && let Some(template) = quick_preset_template(preset)
    {
        naming.template = template;
    }
    let can_save = changed && exists && !is_built_in(current);
    if can_save && ui.button("Save").on_hover_text("Save the rules in this template.").clicked() {
        state.prompt = Some(Prompt::Overwrite);
    }
    if ui.button("Save as…").clicked() {
        state.prompt = Some(Prompt::SaveAs(NameField::default()));
    }
}

fn preview(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    naming: &mut Naming,
) {
    let palette = cx.palette;
    ui.horizontal_wrapped(|ui| {
        scope_menu(state, ui, library);
        template_inline(state, ui, cx, naming);

        // Quick global Case & Number style pills (applies cleanly across all rules).
        let active_case = naming.template.rules.first().map(|r| r.case);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (case, label) in [(Case::Upper, "UPPER"), (Case::Title, "Title"), (Case::Lower, "lower")] {
                if ui.selectable_label(active_case == Some(case), label).clicked() {
                    for rule in &mut naming.template.rules {
                        rule.case = case;
                    }
                }
            }
        });
        let active_num = naming.template.rules.first().map(|r| r.numbers);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (num, label) in [
                (NumberStyle::Words, "Words"),
                (NumberStyle::Original, "123"),
                (NumberStyle::Drop, "Drop #"),
            ] {
                if ui.selectable_label(active_num == Some(num), label).clicked() {
                    for rule in &mut naming.template.rules {
                        rule.numbers = num;
                    }
                }
            }
        });

        // Quick Strip / Replace popover for instant cleanup without opening full Rules.
        let clean_btn = ui.button("Strip / Replace…");
        Popup::menu(&clean_btn).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(250.0);
            ui.label(RichText::new("Remove word from all names").small().color(palette.muted));
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut state.quick_remove)
                        .hint_text("e.g. cymatics, @prod")
                        .desired_width(170.0),
                );
                if ui.button("Add").clicked() {
                    for part in state.quick_remove.split(',') {
                        let word = part.trim();
                        if !word.is_empty()
                            && !naming.template.words.remove.iter().any(|w| w.eq_ignore_ascii_case(word))
                        {
                            naming.template.words.remove.push(word.to_owned());
                        }
                    }
                    state.quick_remove.clear();
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new("Replace text across all names").small().color(palette.muted));
            ui.horizontal(|ui| {
                ui.add(TextEdit::singleline(&mut state.quick_from).hint_text("Find").desired_width(82.0));
                ui.label("→");
                ui.add(TextEdit::singleline(&mut state.quick_to).hint_text("With").desired_width(82.0));
                if ui.button("Add").clicked() && !state.quick_from.trim().is_empty() {
                    naming.template.words.replace.push(Replacement {
                        from: state.quick_from.trim().to_owned(),
                        to: state.quick_to.trim().to_owned(),
                    });
                    state.quick_from.clear();
                    state.quick_to.clear();
                }
            });
        });

        // Secondary & destructive toggles neatly tucked in Options popover.
        ui.menu_button("Options", |ui| {
            ui.set_min_width(220.0);
            ui.label(RichText::new("Start from").small().color(palette.muted));
            ui.radio_value(&mut naming.source, NameSource::Original, "Original filenames");
            ui.radio_value(&mut naming.source, NameSource::Current, "Current names");
            ui.separator();
            checkbox(ui, &mut naming.number_repeats, "Number repeated names").on_hover_text(
                "When a new name is already taken, adds TWO, THREE and so on.",
            );
            let references = library
                .samples()
                .iter()
                .any(|sample| matches!(sample.info.location, Location::Reference(_)));
            if references {
                ui.separator();
                checkbox(ui, &mut state.rename_originals, "Also rename my original files")
                    .on_hover_text(
                        "When off, referenced samples only rename inside this project and exported kits.",
                    );
            }
        });
    });

    // Proactive 1-click duplicate resolver banner when duplicates exist.
    let dup_count = state.plan.count(Status::Duplicate);
    if dup_count > 0 && !naming.number_repeats {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} duplicate name{} —",
                    dup_count,
                    if dup_count == 1 { "" } else { "s" }
                ))
                .small()
                .color(palette.warning),
            );
            if ui.button("Auto-number repeats").clicked() {
                naming.number_repeats = true;
            }
        });
    }
    ui.add_space(4.0);
    status_filter(state, ui, palette);
    ui.add_space(4.0);
    if state.plan.rows.is_empty() {
        empty_state(ui, palette, "Nothing here", "There are no samples in this selection.", |ui| {
            if ui.button("Show all samples").clicked() {
                state.scope = Scope::All;
            }
        });
        return;
    }
    table(state, ui, cx, library, naming.source);
}

fn scope_menu(state: &mut State, ui: &mut Ui, library: &Library) {
    let shown = match &state.scope {
        Scope::All => "All samples".to_owned(),
        Scope::Category(id) => library.category(*id).map(|c| c.name.clone()).unwrap_or_default(),
        Scope::Folder(folder) => folder.rsplit('/').next().unwrap_or(folder).to_owned(),
        Scope::Samples(ids) => {
            format!("{} selected", format::count(ids.len(), "sample", "samples"))
        }
    };
    if state.folders.as_ref().is_none_or(|(revision, _)| *revision != library.revision()) {
        let mut folders = BTreeSet::new();
        for sample in library.samples() {
            let mut folder = sample.info.folder.as_str();
            while !folder.is_empty() && folders.insert(folder.to_owned()) {
                folder = folder.rsplit_once('/').map_or("", |(parent, _)| parent);
            }
        }
        state.folders = Some((library.revision(), folders.into_iter().collect()));
    }
    let scope = &mut state.scope;
    let folders = state.folders.as_ref().map_or(&[][..], |(_, folders)| folders);
    let menu = ui.menu_button(format!("Rename: {shown}"), |ui| {
        if ui.button("All samples").clicked() {
            *scope = Scope::All;
            ui.close();
        }
        ui.menu_button("One category", |ui| {
            for category in library.categories() {
                if ui.button(&category.name).clicked() {
                    *scope = Scope::Category(category.id);
                    ui.close();
                }
            }
        });
        if !folders.is_empty() {
            ui.menu_button("One folder", |ui| {
                ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                    for folder in folders {
                        if ui.button(folder).clicked() {
                            *scope = Scope::Folder(folder.clone());
                            ui.close();
                        }
                    }
                });
            });
        }
        ui.separator();
        ui.label(RichText::new("To rename a few, select them in the Library.").small());
    });
    menu.response.on_hover_text("Which samples to rename");
}

fn status_color(palette: Palette, status: Status) -> Color32 {
    match status {
        Status::Valid => palette.live,
        Status::Unchanged => palette.muted,
        Status::Review => palette.warning,
        Status::Duplicate | Status::Conflict | Status::Invalid | Status::Empty => palette.error,
    }
}

fn status_filter(state: &mut State, ui: &mut Ui, palette: Palette) {
    let mut filter = state.filter;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().button_padding.x = 8.0;
        let all = format!("All {}", state.plan.rows.len());
        ui.selectable_value(&mut filter, None, all);
        for status in Status::ALL {
            let count = state.plan.count(status);
            if count > 0 {
                let text = RichText::new(format!("{} {count}", status.label()));
                let text = if filter == Some(status) {
                    text
                } else {
                    text.color(status_color(palette, status))
                };
                ui.selectable_value(&mut filter, Some(status), text);
            }
        }
        if !state.choices.is_empty() {
            let clear = ui.button("Clear my changes");
            if clear.on_hover_text("Forgets names you typed and boxes you ticked.").clicked() {
                state.choices.clear();
                state.editing = None;
                state.outdated = true;
            }
        }
    });
    if filter != state.filter {
        state.filter = filter;
        show_filtered(state);
    }
}

/// Something done in the table, carried out after drawing it.
enum Edit {
    Include(i64, bool),
    Start(i64),
    Reset(i64),
}

fn table(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    source: NameSource,
) {
    let palette = cx.palette;
    let mut edits = Vec::new();
    ui.visuals_mut().widgets.hovered.bg_fill = palette.hover;
    let first = match source {
        NameSource::Original => "Original filename",
        NameSource::Current => "Current name",
    };
    let width = ui.available_width();
    let State { plan, visible, highlighted, editing, choices, .. } = state;
    let mut finished = false;
    TableBuilder::new(ui)
        .id_salt("preview")
        .striped(false)
        .resizable(true)
        .sense(Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .auto_shrink(false)
        .column(Column::exact(28.0))
        .column(Column::exact(24.0))
        .column(Column::initial(width * 0.30).at_least(90.0).clip(true))
        .column(Column::initial(width * 0.36).at_least(90.0).clip(true))
        .column(Column::remainder().at_least(70.0).clip(true))
        .header(28.0, |mut header| {
            header.col(|_| {});
            header.col(|_| {});
            for title in [first, "New filename", "Status"] {
                header.col(|ui| {
                    let text = RichText::new(title).small().color(palette.muted);
                    ui.add(Label::new(text).selectable(false));
                });
            }
        })
        .body(|body| {
            body.rows(28.0, visible.len(), |mut table_row| {
                let row = &plan.rows[visible[table_row.index()]];
                table_row.set_selected(*highlighted == Some(row.sample));
                let selected = *highlighted == Some(row.sample);
                let cell = |ui: &mut Ui, text: &str, color| {
                    let color = if selected { ui.visuals().selection.stroke.color } else { color };
                    ui.add(
                        Label::new(RichText::new(text).color(color)).selectable(false).truncate(),
                    );
                };
                table_row.col(|ui| {
                    let mut included = row.included && row.status.can_include();
                    let enabled = row.status.can_include();
                    let tick = ui
                        .add_enabled_ui(enabled, |ui| {
                            super::widgets::checkbox_box(ui, &mut included)
                        })
                        .inner;
                    let label = format!("Rename {}", row.source);
                    tick.widget_info(|| {
                        WidgetInfo::selected(Role::CheckBox, enabled, included, &label)
                    });
                    if tick.changed() {
                        edits.push(Edit::Include(row.sample, included));
                    }
                });
                table_row.col(|ui| {
                    let playing = cx.audio.is_playing(row.sample);
                    let (btn_r, play_btn) =
                        ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
                    play_btn.widget_info(|| {
                        WidgetInfo::labeled(Role::Button, true, format!("Audition {}", row.source))
                    });
                    if play_btn.hovered() {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        ui.painter().circle_filled(btn_r.center(), 10.0, palette.hover);
                    }
                    if playing {
                        let sq =
                            eframe::egui::Rect::from_center_size(btn_r.center(), vec2(8.0, 8.0));
                        theme::paint_squircle_filled(ui.painter(), sq, 2.0, palette.live);
                    } else {
                        theme::draw_sf(
                            ui.painter(),
                            super::sf_svg::SfSymbol::PlayFill,
                            btn_r,
                            11.5,
                            if play_btn.hovered() { palette.accent } else { palette.muted },
                        );
                    }
                    if play_btn.clicked() {
                        if playing {
                            cx.audio.player.stop();
                        } else {
                            cx.audio.play(library, row.sample, 0.0);
                        }
                    }
                });
                table_row.col(|ui| cell(ui, &row.source, palette.text));
                table_row.col(|ui| match editing {
                    Some(edit) if edit.sample == row.sample => {
                        finished |= name_field(ui, edit);
                    }
                    _ => {
                        let color = if row.change.is_some() { palette.text } else { palette.muted };
                        cell(ui, &row.new_name, color);
                    }
                });
                table_row.col(|ui| {
                    let text = status_text(row);
                    cell(ui, &text, status_color(palette, row.status));
                });

                let mut response = table_row.response();
                if !row.note.is_empty() {
                    response = response.on_hover_text(&row.note);
                }
                if response.clicked() || response.secondary_clicked() {
                    *highlighted = Some(row.sample);
                }
                if response.double_clicked() {
                    edits.push(Edit::Start(row.sample));
                }
                response.context_menu(|ui| {
                    if ui.button("Type a new name…").clicked() {
                        edits.push(Edit::Start(row.sample));
                        ui.close();
                    }
                    let chosen = choices.contains_key(&row.sample);
                    if ui.add_enabled(chosen, Button::new("Go back to the rules")).clicked() {
                        edits.push(Edit::Reset(row.sample));
                        ui.close();
                    }
                });
            });
        });

    let typing = ui.ctx().text_edit_focused() || state.prompt.is_some();
    let modal = ui.ctx().memory(|memory| memory.top_modal_layer().is_some());
    if let Some(sample) = state.highlighted
        && !typing
        && !modal
        && shortcuts::pressed(ui.ctx(), Command::Rename)
    {
        edits.push(Edit::Start(sample));
    }
    if finished && let Some(edit) = state.editing.take() {
        let unchanged = state
            .plan
            .rows
            .iter()
            .any(|row| row.sample == edit.sample && row.new_name == edit.text && !row.edited);
        if !unchanged && !ui.input(|input| input.key_pressed(Key::Escape)) {
            let choice = state.choices.entry(edit.sample).or_default();
            choice.name = Some(edit.text);
            // Typing a name is asking for it.
            choice.included = None;
            state.outdated = true;
        }
    }
    for edit in edits {
        match edit {
            Edit::Include(sample, included) => {
                state.choices.entry(sample).or_default().included = Some(included);
                state.outdated = true;
            }
            Edit::Reset(sample) => {
                state.choices.remove(&sample);
                state.outdated = true;
            }
            Edit::Start(sample) => {
                let row = state.plan.rows.iter().find(|row| row.sample == sample);
                state.editing = row.map(|row| {
                    let current = || library.sample(sample).map(|s| s.info.name.clone());
                    let text = if row.new_name.is_empty() {
                        current().unwrap_or_default()
                    } else {
                        row.new_name.clone()
                    };
                    Editing { sample, text, opened: false }
                });
            }
        }
    }
    if state.outdated {
        ui.ctx().request_repaint();
    }
}

/// Returns whether typing is over.
fn name_field(ui: &mut Ui, edit: &mut Editing) -> bool {
    let field = TextEdit::singleline(&mut edit.text)
        .margin(Margin::symmetric(4, 2))
        .desired_width(f32::INFINITY);
    let mut output = field.show(ui);
    let response = &output.response.response;
    let shown = edit.text.clone();
    response.widget_info(|| {
        let mut info = WidgetInfo::text_edit(true, &shown, &shown, "");
        info.label = Some("New filename".to_owned());
        info
    });
    if !edit.opened {
        response.request_focus();
        edit.opened = true;
        // The extension usually stays, so only the name is selected.
        let end = crate::core::naming_engine::split_extension(&edit.text).0.chars().count();
        let range = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(end),
        );
        output.state.cursor.set_char_range(Some(range));
        let id = response.id;
        output.state.store(ui.ctx(), id);
        return false;
    }
    response.lost_focus()
}

fn status_text(row: &Row) -> String {
    let mut text = row.status.label().to_owned();
    if row.status == Status::Valid {
        if row.edited {
            text.push_str(", typed");
        }
        if !row.included {
            text.push_str(", left out");
        }
    } else if row.status == Status::Review && row.included {
        text.push_str(", ticked");
    }
    if !row.note.is_empty() {
        text = format!("{text}: {}", row.note);
    }
    text
}

fn history(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>, library: &Library) {
    let palette = cx.palette;
    if library.renames().is_empty() {
        empty_state(
            ui,
            palette,
            "No renames yet",
            "Every rename in this project shows up here, and can be undone.",
            |_| {},
        );
        return;
    }
    let seconds = now();
    ScrollArea::vertical().id_salt("history").auto_shrink(false).show(ui, |ui| {
        for batch in library.renames() {
            let undone = library.is_undone(batch.id);
            let expanded = state.expanded.as_ref().is_some_and(|(id, _)| *id == batch.id);
            super::widgets::card(ui, palette, |ui| {
                ui.horizontal(|ui| {
                    let count = format::count(batch.renamed, "sample", "samples");
                    let title = match batch.undoes {
                        None => format!("Renamed {count}"),
                        Some(_) => format!("Undid a rename of {count}"),
                    };
                    section_title(ui, palette, &title);
                    ui.label(
                        RichText::new(format::ago(batch.made_at, seconds)).color(palette.muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if undone {
                            ui.label(RichText::new("Undone").color(palette.muted));
                        } else {
                            let text = if batch.undoes.is_some() { "Redo…" } else { "Undo…" };
                            if ui.add_enabled(!cx.busy, Button::new(text)).clicked() {
                                cx.actions.push(Action::UndoRename(batch.id));
                            }
                        }
                        let text = if expanded { "Hide names" } else { "Show names" };
                        if ui.button(text).clicked() {
                            state.expanded = None;
                            if !expanded {
                                match library.rename_items(batch.id) {
                                    Ok(items) => state.expanded = Some((batch.id, items)),
                                    Err(error) => cx.actions.push(Action::Report(explain(&error))),
                                }
                            }
                        }
                    });
                });
                if let Some((id, items)) = &state.expanded
                    && *id == batch.id
                {
                    batch_items(ui, palette, items);
                }
            });
        }
    });
}

fn batch_items(ui: &mut Ui, palette: Palette, items: &[RenameItem]) {
    let height = 20.0;
    ScrollArea::vertical().max_height(260.0).show_rows(ui, height, items.len(), |ui, range| {
        for item in &items[range] {
            let (text, color) = match &item.error {
                None => (format!("{}  to  {}", item.old_name, item.new_name), palette.text),
                Some(error) => {
                    (format!("{}  not renamed: {error}", item.old_name), palette.warning)
                }
            };
            ui.add(Label::new(RichText::new(text).color(color)).truncate());
        }
    });
}

fn prompts(state: &mut State, ui: &Ui, cx: &mut PageContext<'_>, naming: &mut Naming) {
    let Some(mut prompt) = state.prompt.take() else { return };
    let palette = cx.palette;
    let mut confirmed = false;
    let mut cancelled = false;
    let modal = dialog("renamer_prompt", palette).show(ui.ctx(), |ui| {
        ui.set_width(380.0);
        let confirm = match &mut prompt {
            Prompt::SaveAs(field) => {
                section_title(ui, palette, "Save naming template");
                confirmed = field.show(ui, palette);
                "Save"
            }
            Prompt::Overwrite => {
                let name = &naming.template_name;
                section_title(ui, palette, &format!("Save changes to “{name}”?"));
                ui.label("The template's old rules are replaced. Other projects keep theirs.");
                "Save changes"
            }
            Prompt::Load(name) => {
                section_title(ui, palette, &format!("Use “{name}”?"));
                ui.label("It replaces the rules of this project. No sample is renamed yet.");
                "Use template"
            }
            Prompt::DeleteRule(index) => {
                let name = naming.template.rules.get(*index).map_or("", |rule| &rule.name);
                section_title(ui, palette, &format!("Delete the rule “{name}”?"));
                ui.label("To stop using it for now, untick it instead.");
                "Delete rule"
            }
            Prompt::Originals(_, count) => {
                let files = format::count(*count, "original file", "original files");
                section_title(ui, palette, &format!("Rename {files} on your disk?"));
                ui.label(
                    "Other programs and FL Studio projects that use these files by their old name won't find them. You can undo this in the History.",
                );
                "Rename files"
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
    match prompt {
        Prompt::SaveAs(mut field) => match cx.templates.create(&field.text, &naming.template) {
            Ok(name) => {
                naming.template_name = name;
                state.names.forget();
                state.saved = None;
            }
            Err(error) => {
                field.fail(&error);
                state.prompt = Some(Prompt::SaveAs(field));
            }
        },
        Prompt::Overwrite => match cx.templates.replace(&naming.template_name, &naming.template) {
            Ok(()) => state.saved = None,
            Err(error) => cx.actions.push(Action::Report(explain(&error))),
        },
        Prompt::Load(name) => match cx.templates.load_or_built_in(&name) {
            Ok(template) => {
                naming.template = template;
                naming.template_name = name;
                state.saved = None;
                state.selected = Selected::default();
            }
            Err(error) => cx.actions.push(Action::Report(explain(&error))),
        },
        Prompt::DeleteRule(index) => {
            if index < naming.template.rules.len() {
                naming.template.rules.remove(index);
            }
        }
        Prompt::Originals(changes, _) => cx.actions.push(Action::Rename(changes)),
    }
}
