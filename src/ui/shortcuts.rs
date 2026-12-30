//! Keyboard shortcuts for all pages, with the keys that the user chose.
//!
//! The choice is kept with egui, so that every page can ask for a [`Command`]
//! without passing the settings around.

use std::sync::Arc;

use eframe::egui::{Context, Event, Grid, Id, Key, RichText, Ui};

use super::{
    PageContext,
    theme::Palette,
    widgets::{card, dialog, primary_button, section_title},
};
use crate::config::{Chord, Command, Shortcuts};

fn id() -> Id {
    Id::unique("shortcuts")
}

/// Makes a choice of keys the one that counts.
pub fn install(ctx: &Context, shortcuts: &Shortcuts) {
    let shortcuts = Arc::new(shortcuts.clone());
    ctx.data_mut(|data| data.insert_temp(id(), shortcuts));
}

fn chord(ctx: &Context, command: Command) -> Option<Chord> {
    let installed = ctx.data(|data| data.get_temp::<Arc<Shortcuts>>(id()));
    installed.map_or_else(|| Shortcuts::default().get(command), |keys| keys.get(command))
}

/// The keys as text for a hint. Empty when there are none.
pub fn text(ctx: &Context, command: Command) -> String {
    chord(ctx, command).map(|chord| chord.to_string()).unwrap_or_default()
}

/// Whether the keys of a command were pressed. Takes the key press, so that
/// nothing else acts on it.
pub fn pressed(ctx: &Context, command: Command) -> bool {
    let Some(chord) = chord(ctx, command) else { return false };
    if chord.is_for_typing() && ctx.text_edit_focused() {
        return false;
    }
    ctx.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| {
            !matches!(event, Event::Key { key, modifiers, pressed: true, .. }
                if Chord::new(*modifiers, *key) == chord)
        });
        input.events.len() != before
    })
}

/// The part of the Settings page where the keys are changed.
#[derive(Default)]
pub struct Editor {
    changing: Option<(Command, Option<Chord>)>,
}

/// Keys that can't be changed.
const FIXED: [(&str, &str); 5] = [
    ("Ctrl+C", "Copy the selected samples"),
    ("Ctrl+V", "Paste samples, or files and folders from File Explorer"),
    ("Up, Down", "Previous or next sample"),
    ("Home, End", "First or last sample"),
    ("Escape", "Clear the selection, or close a window"),
];

pub fn show(editor: &mut Editor, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let shortcuts = &mut cx.settings.shortcuts;
    card(ui, palette, |ui| {
        section_title(ui, palette, "Keyboard shortcuts");
        ui.label(RichText::new("Click the keys to change them.").color(palette.muted));
        Grid::new("shortcuts").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
            for command in Command::ALL {
                let chord = shortcuts.get(command);
                let text = chord.map_or_else(|| "None".to_owned(), |chord| chord.to_string());
                let button = ui.button(RichText::new(text).monospace());
                if button.on_hover_text(format!("Change: {}", command.label())).clicked() {
                    editor.changing = Some((command, None));
                }
                ui.label(command.label());
                ui.end_row();
            }
            for (keys, what) in FIXED {
                ui.monospace(keys);
                ui.label(RichText::new(what).color(palette.muted));
                ui.end_row();
            }
        });
        if !shortcuts.is_default() && ui.button("Restore the original shortcuts").clicked() {
            *shortcuts = Shortcuts::default();
        }
    });
    change(editor, ui, palette, shortcuts);
}

fn change(editor: &mut Editor, ui: &Ui, palette: Palette, shortcuts: &mut Shortcuts) {
    let Some((command, mut chosen)) = editor.changing.take() else { return };
    let mut done = false;
    let modal = dialog("change_shortcut", palette).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        // Taken before the buttons see them, or Space would press one.
        let keys = ui.input_mut(|input| {
            let mut found = None;
            input.events.retain(|event| match event {
                Event::Key { key, modifiers, pressed: true, .. }
                    if !matches!(key, Key::Escape | Key::Enter | Key::Tab) =>
                {
                    found = Some(Chord::new(*modifiers, *key));
                    false
                }
                _ => true,
            });
            found
        });
        chosen = keys.or(chosen);
        section_title(ui, palette, command.label());
        let problem = chosen.and_then(Chord::problem);
        match chosen {
            None => drop(ui.label("Press the new keys.")),
            Some(chord) => {
                ui.label(RichText::new(chord.to_string()).monospace().size(18.0));
                let other = shortcuts.user_of(chord).filter(|other| *other != command);
                if let Some(problem) = problem {
                    ui.colored_label(palette.warning, problem);
                } else if let Some(other) = other {
                    let text = format!(
                        "These are the keys for “{}”. Saving takes them away from it.",
                        other.label()
                    );
                    ui.colored_label(palette.warning, text);
                }
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(chosen.is_some() && problem.is_none(), |ui| {
                if primary_button(ui, palette, "Save keys").clicked() {
                    shortcuts.set(command, chosen);
                    done = true;
                }
            });
            if shortcuts.get(command).is_some() && ui.button("Use no keys").clicked() {
                shortcuts.set(command, None);
                done = true;
            }
            done |= ui.button("Cancel").clicked();
        });
    });
    if !done && !modal.should_close() {
        editor.changing = Some((command, chosen));
    }
}
