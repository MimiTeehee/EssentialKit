//! Preferences organized into three focused macOS Tahoe tabs (General, Kit Defaults,
//! Shortcuts & Data), each keeping everyday producer controls up front and tucking
//! rarely changed plumbing into an `Advanced` disclosure.

use eframe::egui::{
    Align2, CollapsingHeader, ComboBox, CursorIcon, FontId, Grid, Label, Margin, RichText, Role,
    Sense, Slider, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, vec2,
};

use super::{
    Action, PageContext, glass, shortcuts,
    templates::Names,
    theme::{self, Palette},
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Tab {
    #[default]
    General,
    KitDefaults,
    ShortcutsData,
}

impl Tab {
    const ALL: [Self; 3] = [Self::General, Self::KitDefaults, Self::ShortcutsData];

    const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::KitDefaults => "Kit Defaults",
            Self::ShortcutsData => "Shortcuts & Data",
        }
    }
}

#[derive(Default)]
pub struct State {
    tab: Tab,
    confirming_reset: bool,
    /// The category list while it is being edited, one name per line.
    categories: Option<String>,
    templates: Names,
    nfo_templates: Names,
    shortcuts: shortcuts::Editor,
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::Settings);
    let previous = state.tab;
    tabs(ui, cx.palette, &mut state.tab);
    if state.tab != previous && state.tab != Tab::KitDefaults {
        state.categories = None;
    }
    ui.add_space(10.0);

    page_scroll(ui, "settings", |ui| {
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        match state.tab {
            Tab::General => general_tab(ui, cx),
            Tab::KitDefaults => kit_defaults_tab(state, ui, cx),
            Tab::ShortcutsData => shortcuts_data_tab(state, ui, cx),
        }
    });
    if state.confirming_reset {
        confirm_reset(state, ui, cx);
    }
}

/// Tahoe segmented tab bar across the top of Settings.
fn tabs(ui: &mut Ui, palette: Palette, current: &mut Tab) {
    let width = ui.available_width().min(440.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.painter().rect_filled(rect, 10.0, palette.rail);
    ui.painter().rect_stroke(rect, 10.0, Stroke::new(1.0, palette.line), StrokeKind::Inside);
    let seg_w = rect.width() / Tab::ALL.len() as f32;
    for (idx, tab) in Tab::ALL.into_iter().enumerate() {
        let min = eframe::egui::pos2(rect.left() + seg_w * idx as f32, rect.top());
        let seg = eframe::egui::Rect::from_min_size(min, vec2(seg_w, rect.height())).shrink(3.0);
        let title = tab.title();
        let response =
            ui.interact(seg, ui.scope_id().with(("settings_tab", title)), Sense::click());
        let chosen = *current == tab;
        response.widget_info(|| WidgetInfo::selected(Role::Button, true, chosen, title));
        if chosen {
            ui.painter().rect_filled(seg, 8.0, palette.accent.gamma_multiply(0.24));
        } else if response.hovered() || response.has_focus() {
            ui.painter().rect_filled(seg, 8.0, palette.hover);
        }
        let color = if chosen { palette.text } else { palette.muted };
        let font = if chosen { theme::strong(13.5) } else { FontId::proportional(13.5) };
        ui.painter().text(seg.center(), Align2::CENTER_CENTER, title, font, color);
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *current = tab;
        }
    }
}

fn general_tab(ui: &mut Ui, cx: &mut PageContext<'_>) {
    appearance_and_startup(ui, cx);
    audio(ui, cx);
    drumkits_and_export(ui, cx);
    advanced_disclosure(ui, cx.palette, "settings_general_advanced", |ui| {
        liquid_glass_and_window(ui, cx);
        backups_section(ui, cx);
    });
}

fn kit_defaults_tab(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    importing(ui, cx);
    images_limit(ui, cx);
    categories(state, ui, cx);
    advanced_disclosure(ui, cx.palette, "settings_defaults_advanced", |ui| {
        images_folder(ui, cx);
        naming(state, ui, cx);
        nfo(state, ui, cx);
    });
}

fn shortcuts_data_tab(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    shortcuts::show(&mut state.shortcuts, ui, cx);
    backups_and_reset(state, ui, cx);
    advanced_disclosure(ui, cx.palette, "settings_data_advanced", |ui| {
        font_section(ui, cx);
        storage(ui, cx);
    });
}

fn advanced_disclosure(ui: &mut Ui, palette: Palette, id: &str, contents: impl FnOnce(&mut Ui)) {
    let header = RichText::new("Advanced").font(theme::strong(14.0)).color(palette.muted);
    CollapsingHeader::new(header).id_salt(id).default_open(false).show(ui, |ui| {
        ui.add_space(4.0);
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        contents(ui);
    });
}

fn appearance_and_startup(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Appearance & Startup");
        Grid::new("appearance_essentials").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
            ui.label("Theme");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut cx.settings.theme, ThemeChoice::Dark, "Dark");
                ui.selectable_value(&mut cx.settings.theme, ThemeChoice::Light, "Light");
            });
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
        });
        ui.add_space(4.0);
        checkbox(ui, &mut cx.settings.reopen_last_project, "Reopen the project I had open");
        checkbox(ui, &mut cx.settings.reopen_last_page, "Open on the page I used last")
            .on_hover_text("When off, EssentialKit always opens on the Dashboard.");
    });
}

fn audio(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Audio");
        ui.horizontal(|ui| {
            let label = ui.label("Volume when EssentialKit starts");
            let slider = Slider::new(&mut cx.settings.audio.volume, 0..=100).suffix("%");
            if ui.add(slider).labelled_by(label.id).changed() {
                cx.audio.set_volume(cx.settings.audio.volume);
            }
        });
        checkbox(ui, &mut cx.settings.audio.play_on_select, "Play a sample when I select it");
    });
}

fn drumkits_and_export(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Drumkits & Export");
        checkbox(ui, &mut cx.settings.live_kit_sync, "Live sync edits directly to opened drumkits")
            .on_hover_text(
                "Automatically writes color, icon, cover, and folder changes to an opened drumkit \
             folder with an automatic backup. Pauses and asks before deleting samples or if \
             files changed outside EssentialKit.",
            );
        ui.add_space(6.0);
        ui.label(RichText::new("Default export folder").font(theme::strong(13.5)));
        let folder = cx.settings.export_folder.as_ref().unwrap_or(&cx.paths.exports_dir);
        ui.add(
            Label::new(RichText::new(folder.display().to_string()).color(cx.palette.muted))
                .truncate(),
        )
        .on_hover_text(folder.display().to_string());
        ui.horizontal_wrapped(|ui| {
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

fn liquid_glass_and_window(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Liquid Glass & Window");
        Grid::new("liquid_glass").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
            ui.label("Liquid Glass");
            checkbox(ui, &mut cx.settings.liquid_glass, "macOS 26 Tahoe GPU Liquid Glass");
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

            ui.label("Sidebar");
            checkbox(ui, &mut cx.settings.sidebar_collapsed, "Show icons only");
            ui.end_row();

            ui.label("Movement");
            checkbox(ui, &mut cx.settings.animations, "Smooth animations");
            ui.end_row();
        });
    });
}

fn backups_section(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Backup Folder");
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

fn images_limit(ui: &mut Ui, cx: &mut PageContext<'_>) {
    const SIZES: [u32; 5] = [128, 256, 512, 1024, 2048];
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Images");
        ui.label(
            RichText::new(
                "The project gets its own copy of each image. Your files are never changed.",
            )
            .color(cx.palette.muted),
        );
        let limit = &mut cx.settings.images.max_side;
        let text = |side: Option<u32>| match side {
            Some(side) => format!("Make them at most {side} pixels wide and high"),
            None => "Keep their size".to_owned(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Large images");
            combo(ui, "image_size", "Large images", &text(*limit), 330.0, |ui| {
                for side in std::iter::once(None).chain(SIZES.map(Some)) {
                    choice(ui, limit, side, &text(side));
                }
            });
        });
    });
}

fn images_folder(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Image Browser Folder");
        ui.label("Folder that the window for choosing images starts in");
        let folder = cx.settings.images.folder.as_ref();
        let shown = folder.map_or_else(
            || "The one that Windows remembers".to_owned(),
            |folder| folder.display().to_string(),
        );
        ui.add(Label::new(RichText::new(shown).color(cx.palette.muted)).wrap());
        ui.horizontal_wrapped(|ui| {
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
            let names: Vec<String> = text.lines().map(str::to_owned).collect();
            cx.settings.default_categories =
                starting_categories(&names).into_iter().map(|(name, _)| name).collect();
        }
        if !edit.has_focus() {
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

fn naming(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Bulk Renamer Defaults");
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
        section_title(ui, cx.palette, "Default NFO Template");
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

fn backups_and_reset(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Backups & Reset");
        ui.label(
            RichText::new(format!(
                "EssentialKit {} · Changes save automatically and never leave this computer.",
                env!("CARGO_PKG_VERSION")
            ))
            .color(cx.palette.muted),
        );
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Open Backup & Restore…").clicked() {
                cx.actions.push(Action::OpenBackups);
            }
            if ui.button(RichText::new("Reset settings…").color(cx.palette.error)).clicked() {
                state.confirming_reset = true;
            }
        });
    });
}

fn font_section(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Font");
        ui.horizontal_wrapped(|ui| {
            let shown = match (&cx.font.text, &cx.font.strong) {
                (Some(text), Some(strong)) if text != strong => format!("{text}, {strong}"),
                (Some(text), _) => text.clone(),
                (None, _) => {
                    "System Segoe UI (install Apple SF Pro or Nexa to override)".to_owned()
                }
            };
            ui.label(shown);
            let hint = "Put SF Pro or Nexa font files here, or install them in Windows, and \
                        restart EssentialKit.";
            if ui.button("Open font folder").on_hover_text(hint).clicked() {
                open_folder(cx, &cx.paths.fonts_dir.clone());
            }
        });
    });
}

fn storage(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Files on this computer");
        ui.label(
            RichText::new("EssentialKit is 100% local and never connects to the internet.")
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
