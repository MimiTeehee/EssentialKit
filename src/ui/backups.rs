//! Backup & Restore dialog for open projects, drumkit folders, settings & templates,
//! and existing automatic `kit_edit` backups.

use std::path::PathBuf;

use eframe::egui::{Align, Button, Context, Label, Layout, RichText, ScrollArea};

use super::{
    Action,
    theme::Palette,
    widgets::{checkbox, dialog, primary_button, section_title},
};
use crate::{
    config::{AppPaths, Settings},
    core::{
        backup::{SavedKitBackup, list_kit_edit_backups},
        library::Library,
    },
    utils::{filesystem, format},
};

#[derive(Default)]
pub struct State {
    pub open: bool,
    pub include_referenced: bool,
    kit_backups: Vec<SavedKitBackup>,
    cached_for: Option<(PathBuf, u64)>,
}

impl State {
    pub fn open(&mut self) {
        self.open = true;
        self.cached_for = None;
    }

    fn refresh_kit_backups(&mut self, library: Option<&Library>) {
        let key = library.map(|lib| (lib.folder().to_path_buf(), lib.revision()));
        if self.cached_for != key {
            self.kit_backups =
                library.map(|lib| list_kit_edit_backups(lib.folder())).unwrap_or_default();
            self.cached_for = key;
        }
    }
}

pub struct BackupView<'a> {
    pub palette: Palette,
    pub paths: &'a AppPaths,
    pub settings: &'a Settings,
    pub library: Option<&'a Library>,
    pub busy: bool,
}

pub fn show(state: &mut State, ctx: &Context, view: BackupView<'_>, actions: &mut Vec<Action>) {
    let BackupView { palette, paths, settings, library, busy } = view;
    if !state.open {
        return;
    }
    state.refresh_kit_backups(library);

    let backup_dir = settings.backup_folder.as_ref().unwrap_or(&paths.backups_dir).clone();
    let mut close = false;

    let modal = dialog("backups_modal", palette).show(ctx, |ui| {
        ui.set_width(540.0_f32.min(ctx.content_rect().width() - 60.0));
        ui.spacing_mut().item_spacing.y = 10.0;

        ui.horizontal(|ui| {
            section_title(ui, palette, "Backups & Restore");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        ui.label(
            RichText::new(
                "Create safe .zip snapshots of your projects, drumkits, or settings without ever \
                 modifying your original audio files. Restoring always writes to a fresh folder.",
            )
            .small()
            .color(palette.muted),
        );

        // Destination folder
        ui.separator();
        ui.label(RichText::new("Backup folder").color(palette.text));
        ui.add(
            Label::new(
                RichText::new(backup_dir.display().to_string()).small().color(palette.muted),
            )
            .wrap(),
        );
        ui.horizontal(|ui| {
            if ui.button("Change backup folder…").clicked() {
                actions.push(Action::ChooseBackupFolder);
            }
            if ui.button("Open backup folder").clicked()
                && let Err(err) = filesystem::open_folder(&backup_dir)
            {
                actions.push(Action::Report(format!("Could not open backup folder: {err}")));
            }
        });

        // 1. Open Project Backup & Restore
        ui.separator();
        section_title(ui, palette, "Project backup");
        if let Some(lib) = library {
            ui.label(
                RichText::new(format!(
                    "Open project: {} ({} samples)",
                    lib.name(),
                    lib.samples().len()
                ))
                .small()
                .color(palette.muted),
            );
            checkbox(
                ui,
                &mut state.include_referenced,
                "Include referenced external audio files (self-contained backup)",
            )
            .on_hover_text(
                "Copies referenced samples into the backup archive so the project still opens \
                 even if the original files are moved or deleted later.",
            );
        } else {
            ui.label(
                RichText::new("Open a project to back it up, or restore one from a backup .zip.")
                    .small()
                    .color(palette.muted),
            );
        }
        ui.horizontal(|ui| {
            let can_backup = library.is_some() && !busy;
            if ui
                .add_enabled_ui(can_backup, |ui| primary_button(ui, palette, "Back up project"))
                .inner
                .clicked()
            {
                actions
                    .push(Action::BackupProject { include_referenced: state.include_referenced });
                close = true;
            }
            if ui.add_enabled(!busy, Button::new("Restore project from backup…")).clicked() {
                actions.push(Action::ChooseRestoreProject);
                close = true;
            }
        });

        // 2. Drumkit folder backups
        ui.separator();
        section_title(ui, palette, "Drumkit folder backup");
        ui.horizontal_wrapped(|ui| {
            if let Some(edited) = library.and_then(Library::edited) {
                let kit_name =
                    edited.folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if ui
                    .add_enabled(!busy, Button::new(format!("Back up “{kit_name}” folder")))
                    .clicked()
                {
                    actions.push(Action::BackupKit(edited.folder.clone()));
                    close = true;
                }
            }
            if ui.add_enabled(!busy, Button::new("Back up any drumkit folder…")).clicked() {
                actions.push(Action::ChooseBackupKitFolder);
                close = true;
            }
        });

        if !state.kit_backups.is_empty() {
            ui.label(
                RichText::new("Automatic pre-save backups in this project:")
                    .small()
                    .color(palette.muted),
            );
            ScrollArea::vertical().id_salt("kit_edit_backups_list").max_height(110.0).show(
                ui,
                |ui| {
                    for item in &state.kit_backups {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&item.name).small());
                            ui.label(
                                RichText::new(format!(
                                    "{} files · {}",
                                    item.file_count,
                                    format::size(item.total_bytes)
                                ))
                                .small()
                                .color(palette.muted),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.small_button("Open").clicked()
                                    && let Err(err) = filesystem::open_folder(&item.path)
                                {
                                    actions.push(Action::Report(format!(
                                        "Could not open folder: {err}"
                                    )));
                                }
                            });
                        });
                    }
                },
            );
        }

        // 3. Settings & Templates backup
        ui.separator();
        section_title(ui, palette, "Settings & Templates");
        ui.label(
            RichText::new(
                "Saves your settings, shortcuts, saved FL icons, colors, and all naming, folder, \
                 NFO, and whole-kit templates.",
            )
            .small()
            .color(palette.muted),
        );
        ui.horizontal(|ui| {
            if ui.add_enabled(!busy, Button::new("Back up settings & templates")).clicked() {
                actions.push(Action::BackupSettings);
                close = true;
            }
            if ui.add_enabled(!busy, Button::new("Restore settings & templates…")).clicked() {
                actions.push(Action::ChooseRestoreSettings);
                close = true;
            }
        });
    });

    if close || modal.should_close() {
        state.open = false;
    }
}
