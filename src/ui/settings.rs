//! Preferences.

use eframe::egui::{ComboBox, Grid, Label, Margin, RichText, Slider, TextEdit, Ui};

use super::{
    Action, PageContext, glass, shortcuts,
    templates::Names,
    widgets::{
        card, checkbox, choice, combo, dialog, import_options, open_folder, page_header,
        page_scroll, section_title,
    },
};
use crate::{
    config::{Settings, ThemeChoice},
    core::{
        library::{NameSource, starting_categories},
        module::Module,
        template_engine::BUILT_IN,
    },
};

#[derive(Default)]
pub struct State {
    confirming_reset: bool,
    /// The category list while it is being edited, one name per line.
    categories: Option<String>,
    templates: Names,
    nfo_templates: Names,
    shortcuts: shortcuts::Editor,
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::Settings);
    page_scroll(ui, "settings", |ui| {
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        appearance(ui, cx);
        startup(ui, cx);
        importing(ui, cx);
        audio(ui, cx);
        naming(state, ui, cx);
        exporting(ui, cx);
        backups_section(ui, cx);
        nfo(state, ui, cx);
        images(ui, cx);
        categories(state, ui, cx);
        shortcuts::show(&mut state.shortcuts, ui, cx);
        storage(state, ui, cx);
    });
    if state.confirming_reset {
        confirm_reset(state, ui, cx);
    }
}

fn appearance(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Appearance");
        Grid::new("appearance").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
            ui.label("Theme");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut cx.settings.theme, ThemeChoice::Dark, "Dark");
                ui.selectable_value(&mut cx.settings.theme, ThemeChoice::Light, "Light");
            });
            ui.end_row();

            ui.label("Liquid Glass");
            ui.horizontal(|ui| {
                checkbox(ui, &mut cx.settings.liquid_glass, "macOS 26 Tahoe GPU Liquid Glass");
            });
            ui.end_row();

            if cx.settings.liquid_glass {
                let opacity_label = ui.label("Glass opacity");
                let mut pct = (cx.settings.glass_opacity * 100.0).round() as u8;
                let slider = Slider::new(&mut pct, 20..=100).suffix("%");
                if ui.add(slider).labelled_by(opacity_label.id).changed() {
                    cx.settings.glass_opacity = f32::from(pct) / 100.0;
                }
                ui.end_row();
            }

            ui.label("OpenExplorer");
            checkbox(
                ui,
                &mut cx.settings.sync_openexplorer_theme,
                "Sync theme & glass opacity with OpenExplorer",
            );
            ui.end_row();

            let scale_label = ui.label("Interface scale");
            ComboBox::from_id_salt("scale")
                .selected_text(format!("{}%", cx.settings.scale_percent))
                .show_ui(ui, |ui| {
                    for scale in Settings::SCALES {
                        let label = format!("{scale}%");
                        ui.selectable_value(&mut cx.settings.scale_percent, scale, label);
                    }
                })
                .response
                .labelled_by(scale_label.id);
            ui.end_row();

            ui.label("Sidebar");
            checkbox(ui, &mut cx.settings.sidebar_collapsed, "Show icons only");
            ui.end_row();

            ui.label("Movement");
            checkbox(ui, &mut cx.settings.animations, "Smooth animations");
            ui.end_row();

            ui.label("Version");
            ui.label(env!("CARGO_PKG_VERSION"));
            ui.end_row();

            ui.label("Font");
            ui.horizontal_wrapped(|ui| {
                let shown = match (&cx.font.text, &cx.font.strong) {
                    (Some(text), Some(strong)) if text != strong => format!("{text}, {strong}"),
                    (Some(text), _) => text.clone(),
                    (None, _) => "Nexa isn't on this computer, so this is another font".to_owned(),
                };
                ui.label(shown);
                let hint = "Put the files of Nexa here, or install them in Windows, and start \
                            RUMBLE again. RUMBLE may not contain Nexa itself: its free version is \
                            for personal use.";
                if ui.button("Open font folder").on_hover_text(hint).clicked() {
                    open_folder(cx, &cx.paths.fonts_dir.clone());
                }
            });
            ui.end_row();
        });
    });
}

fn startup(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Startup");
        checkbox(ui, &mut cx.settings.reopen_last_page, "Open on the page I used last")
            .on_hover_text("When off, RUMBLE always opens on the Dashboard.");
        checkbox(ui, &mut cx.settings.reopen_last_project, "Reopen the project I had open");
    });
}

fn importing(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Importing");
        ui.label(
            RichText::new("What the import window starts with. You can change it for each import.")
                .color(cx.palette.muted),
        );
        import_options(ui, cx.palette, &mut cx.settings.import);
    });
}

fn audio(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Audio");
        ui.horizontal(|ui| {
            let label = ui.label("Volume when RUMBLE starts");
            let slider = Slider::new(&mut cx.settings.audio.volume, 0..=100).suffix("%");
            if ui.add(slider).labelled_by(label.id).changed() {
                cx.audio.set_volume(cx.settings.audio.volume);
            }
        });
        checkbox(ui, &mut cx.settings.audio.play_on_select, "Play a sample when I select it");
    });
}

fn exporting(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Exporting");
        ui.label(
            RichText::new("Where kits go. Each project can have its own place instead.")
                .color(cx.palette.muted),
        );
        let folder = cx.settings.export_folder.as_ref().unwrap_or(&cx.paths.exports_dir);
        ui.add(Label::new(folder.display().to_string()).wrap());
        ui.horizontal(|ui| {
            if ui.button("Choose export folder…").clicked() {
                cx.actions.push(Action::ChooseDefaultExportFolder);
            }
            if cx.settings.export_folder.is_some() && ui.button("Use the standard folder").clicked()
            {
                cx.settings.export_folder = None;
            }
        });
    });
}

fn backups_section(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Backups");
        ui.label(
            RichText::new("Where manual project, drumkit, and settings backup .zip files go.")
                .color(cx.palette.muted),
        );
        let folder = cx.settings.backup_folder.as_ref().unwrap_or(&cx.paths.backups_dir).clone();
        ui.add(Label::new(folder.display().to_string()).wrap());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Choose backup folder…").clicked() {
                cx.actions.push(Action::ChooseBackupFolder);
            }
            if cx.settings.backup_folder.is_some() && ui.button("Use the standard folder").clicked()
            {
                cx.settings.backup_folder = None;
            }
            if ui.button("Open Backup & Restore…").clicked() {
                cx.actions.push(Action::OpenBackups);
            }
        });
    });
}

fn naming(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Naming");
        ui.label(
            RichText::new("What the Bulk Renamer starts with in a new project.")
                .color(cx.palette.muted),
        );
        let naming = &mut cx.settings.naming;
        Grid::new("naming").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
            ui.label("Template");
            let shown = naming.template.clone();
            combo(ui, "template", "Naming template", &shown, 220.0, |ui| {
                let names = state.templates.get(cx.templates);
                for name in std::iter::once(BUILT_IN).chain(names.iter().map(String::as_str)) {
                    choice(ui, &mut naming.template, name.to_owned(), name);
                }
            });
            ui.end_row();
            ui.label("Start from");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut naming.source, NameSource::Original, "Original filenames");
                ui.selectable_value(&mut naming.source, NameSource::Current, "Current names");
            });
            ui.end_row();
        });
        checkbox(ui, &mut naming.number_repeats, "Number repeated names")
            .on_hover_text("When off, repeated names are flagged and left alone.");
    });
}

fn nfo(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "NFO files");
        ui.label(
            RichText::new("A template that the NFO Editor offers for folders without settings.")
                .color(cx.palette.muted),
        );
        let wanted = &mut cx.settings.nfo.template;
        let shown = if wanted.is_empty() { "None".to_owned() } else { wanted.clone() };
        combo(ui, "nfo_template", "Default NFO template", &shown, 220.0, |ui| {
            choice(ui, wanted, String::new(), "None");
            for name in state.nfo_templates.get(cx.nfo_templates) {
                choice(ui, wanted, name.clone(), name);
            }
        });
    });
}

fn images(ui: &mut Ui, cx: &mut PageContext<'_>) {
    const SIZES: [u32; 5] = [128, 256, 512, 1024, 2048];
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Images");
        let muted = cx.palette.muted;
        ui.label(
            RichText::new(
                "The project gets its own copy of each image. Your files are never changed.",
            )
            .color(muted),
        );
        let limit = &mut cx.settings.images.max_side;
        let text = |side: Option<u32>| match side {
            Some(side) => format!("Make them at most {side} pixels wide and high"),
            None => "Keep their size".to_owned(),
        };
        ui.horizontal(|ui| {
            ui.label("Large images");
            combo(ui, "image_size", "Large images", &text(*limit), 330.0, |ui| {
                for side in std::iter::once(None).chain(SIZES.map(Some)) {
                    choice(ui, limit, side, &text(side));
                }
            });
        });
        ui.label("Folder that the window for choosing images starts in");
        let folder = cx.settings.images.folder.as_ref();
        let shown = folder.map_or_else(
            || "The one that Windows remembers".to_owned(),
            |folder| folder.display().to_string(),
        );
        ui.add(Label::new(RichText::new(shown).color(muted)).wrap());
        ui.horizontal(|ui| {
            if ui.button("Choose image folder…").clicked() {
                cx.actions.push(Action::ChooseImageFolder);
            }
            if cx.settings.images.folder.is_some() && ui.button("Forget this folder").clicked() {
                cx.settings.images.folder = None;
            }
        });
    });
}

fn categories(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Categories for new projects");
        let label = ui.label(
            RichText::new("One name per line. Projects you already have don't change.")
                .color(cx.palette.muted),
        );
        let text =
            state.categories.get_or_insert_with(|| cx.settings.default_categories.join("\n"));
        let edit = TextEdit::multiline(text)
            .desired_rows(6)
            .desired_width(280.0)
            .margin(Margin::symmetric(8, 6));
        let edit = ui.add(edit).labelled_by(label.id);
        if edit.changed() {
            // Cleaned up the same way as when a project is created.
            let names: Vec<String> = text.lines().map(str::to_owned).collect();
            cx.settings.default_categories =
                starting_categories(&names).into_iter().map(|(name, _)| name).collect();
        }
        if !edit.has_focus() {
            // Shows what was kept once typing is over.
            state.categories = None;
        }
        if cx.settings.default_categories != Settings::built_in_categories()
            && ui.button("Restore the original list").clicked()
        {
            cx.settings.default_categories = Settings::built_in_categories();
            state.categories = None;
        }
    });
}

fn storage(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Files on this computer");
        ui.label(
            RichText::new("Changes save automatically. RUMBLE never connects to the internet.")
                .color(cx.palette.muted),
        );
        let paths = cx.paths;
        let settings_dir = paths.settings_file.parent();
        let backup_dir =
            cx.settings.backup_folder.clone().unwrap_or_else(|| paths.backups_dir.clone());
        let rows = [
            (
                "Settings",
                paths.settings_file.clone(),
                settings_dir.map(std::path::Path::to_path_buf),
            ),
            ("Templates", paths.templates_dir.clone(), Some(paths.templates_dir.clone())),
            ("Backups", backup_dir.clone(), Some(backup_dir)),
            ("Waveforms", paths.waveforms_dir.clone(), Some(paths.waveforms_dir.clone())),
            ("Logs", paths.logs_dir.clone(), Some(paths.logs_dir.clone())),
        ];
        for (name, shown, folder) in rows {
            ui.horizontal(|ui| {
                if let Some(folder) = folder
                    && ui.button(format!("Open {} folder", name.to_lowercase())).clicked()
                {
                    open_folder(cx, &folder);
                }
                ui.label(
                    RichText::new(shown.display().to_string()).small().color(cx.palette.muted),
                );
            });
        }
        if ui.button("Reset settings…").clicked() {
            state.confirming_reset = true;
        }
    });
}

fn confirm_reset(state: &mut State, ui: &Ui, cx: &mut PageContext<'_>) {
    let modal = dialog("confirm_reset", cx.palette).show(ui.ctx(), |ui| {
        ui.set_width(340.0);
        section_title(ui, cx.palette, "Reset settings?");
        ui.label("Everything on this page returns to its default. Your projects are not affected.");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if ui.button("Reset settings").clicked() {
                cx.actions.push(Action::ResetSettings);
                state.confirming_reset = false;
            }
            if ui.button("Cancel").clicked() {
                state.confirming_reset = false;
            }
        });
    });
    if modal.should_close() {
        state.confirming_reset = false;
    }
}
