//! Preferences organized into three focused macOS Tahoe tabs (General, Kit Defaults,
//! Shortcuts & Data), each keeping everyday producer controls up front and tucking
//! rarely changed plumbing into an `Advanced` disclosure.

use egui::{CollapsingHeader, ComboBox, Grid, Id, Label, Margin, RichText, TextEdit, Ui};

use super::{
    Action, PageContext, glass,
    sf_svg::SfSymbol,
    shortcuts,
    templates::Names,
    theme::{self, Palette},
    widgets::{
        card, checkbox, choice, combo, dialog, import_options, open_folder, page_header,
        page_scroll, primary_button, section_title,
    },
};
use crate::{
    config::{Settings, ThemeChoice},
    core::{
        library::{NameSource, starting_categories},
        module::Module,
        template_engine::BUILT_IN,
    },
    utils::{filesystem, fl_startup},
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
    // Cached system probes so Settings never walks C:\Windows\Fonts or Registry every frame.
    fl_hint: Option<String>,
    oe_hint: Option<String>,
    sf_installed: Option<bool>,
    installed_fonts: Option<Vec<String>>,
    last_sf_running: bool,
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::Settings);
    // Invalidate font cache when an SF Pro install finishes.
    if state.last_sf_running && !cx.sf_font_status.running {
        state.sf_installed = None;
        state.installed_fonts = None;
    }
    state.last_sf_running = cx.sf_font_status.running;

    let previous = state.tab;
    tabs(ui, cx.palette, &mut state.tab);
    if state.tab != previous && state.tab != Tab::KitDefaults {
        state.categories = None;
    }
    ui.add_space(10.0);

    page_scroll(ui, "settings", |ui| {
        ui.spacing_mut().item_spacing.y = f32::from(glass::GAP);
        match state.tab {
            Tab::General => general_tab(state, ui, cx),
            Tab::KitDefaults => kit_defaults_tab(state, ui, cx),
            Tab::ShortcutsData => shortcuts_data_tab(state, ui, cx),
        }
    });
    if state.confirming_reset {
        confirm_reset(state, ui, cx);
    }
}

/// Tahoe segmented glass tab bar across the top of Settings (1:1 OpenSound).
fn tabs(ui: &mut Ui, palette: Palette, current: &mut Tab) {
    let labels = Tab::ALL.map(Tab::title);
    let active = Tab::ALL.iter().position(|&tab| tab == *current).unwrap_or(0);
    let width = ui.available_width().min(440.0);
    if let Some(clicked) = theme::draw_segmented_glass_tabs(
        ui,
        ui.scope_id().with("settings_tabs"),
        &labels,
        active,
        width,
        34.0,
        palette,
    ) {
        *current = Tab::ALL[clicked];
    }
}

fn general_tab(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    appearance_and_startup(state, ui, cx);
    updates_section(ui, cx);
    global_folders(ui, cx);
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
        font_section(state, ui, cx);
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

fn appearance_and_startup(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Appearance & Startup");
        Grid::new("appearance_essentials").num_columns(2).spacing([24.0, 10.0]).show(ui, |ui| {
            ui.label("Theme");
            let active = usize::from(cx.settings.theme == ThemeChoice::Light);
            if let Some(clicked) = theme::draw_segmented_glass_tabs(
                ui,
                Id::unique("settings_theme_tabs"),
                &["Dark", "Light"],
                active,
                160.0,
                26.0,
                cx.palette,
            ) {
                cx.settings.theme =
                    if clicked == 0 { ThemeChoice::Dark } else { ThemeChoice::Light };
            }
            ui.end_row();

            let scale_label = ui.label("Interface scale");
            ComboBox::from_id_salt("scale")
                .selected_text(format!("{}%", cx.settings.scale_percent))
                .show_ui(ui, |ui| {
                    for scale in Settings::SCALES {
                        let label = format!("{scale}%");
                        choice(ui, &mut cx.settings.scale_percent, scale, &label);
                    }
                })
                .response
                .labelled_by(scale_label.id);
            ui.end_row();

            let font_label = ui.label("UI Font");
            let cur_font = if cx.settings.ui_font.trim().is_empty() {
                "Auto (System)".to_owned()
            } else {
                cx.settings.ui_font.clone()
            };
            let mut rescan_fonts = false;
            let installed_fonts = state.installed_fonts.get_or_insert_with(|| {
                let font_places = crate::ui::fonts::places(&cx.paths.fonts_dir);
                crate::ui::fonts::list_installed_system_fonts(&font_places)
            });
            ui.horizontal(|ui| {
                ComboBox::from_id_salt("settings_ui_font_combo")
                    .width(220.0)
                    .selected_text(cur_font)
                    .show_ui(ui, |ui| {
                        let is_auto = cx.settings.ui_font.trim().is_empty();
                        if ui.selectable_label(is_auto, "Auto (System)").clicked() && !is_auto {
                            cx.settings.ui_font.clear();
                            cx.actions.push(Action::ReloadFonts);
                        }
                        for fname in installed_fonts.iter() {
                            let is_sel = cx.settings.ui_font.eq_ignore_ascii_case(fname);
                            if ui.selectable_label(is_sel, fname).clicked() && !is_sel {
                                cx.settings.ui_font = fname.clone();
                                cx.actions.push(Action::ReloadFonts);
                            }
                        }
                    })
                    .response
                    .labelled_by(font_label.id);
                if theme::draw_glass_icon_circle(
                    ui,
                    SfSymbol::ArrowCounterclockwise,
                    "Refresh fonts",
                    24.0,
                    false,
                    false,
                    cx.palette,
                )
                .on_hover_text("Rescan installed fonts")
                .clicked()
                {
                    rescan_fonts = true;
                }
                if !cx.settings.ui_font.trim().is_empty() && ui.button("Reset").clicked() {
                    cx.settings.ui_font.clear();
                    cx.actions.push(Action::ReloadFonts);
                }
            });
            if rescan_fonts {
                state.installed_fonts = None;
                state.sf_installed = None;
            }
            ui.end_row();
        });
        ui.add_space(4.0);
        theme::draw_pill_toggle(
            ui,
            Id::unique("set_reopen_proj"),
            "Reopen last project",
            &mut cx.settings.reopen_last_project,
            cx.palette,
        );
        theme::draw_pill_toggle(
            ui,
            Id::unique("set_reopen_page"),
            "Reopen last page",
            &mut cx.settings.reopen_last_page,
            cx.palette,
        )
        .on_hover_text("When off, EssentialKit opens on the Dashboard.");

        let fl_hint = state.fl_hint.get_or_insert_with(|| {
            fl_startup::detect_fl_studio_exe().map_or_else(
                || "FL Studio not detected — checks automatically once installed.".to_owned(),
                |p| format!("Detected: {}", p.display()),
            )
        });
        theme::draw_pill_toggle(
            ui,
            Id::unique("set_launch_fl"),
            "Start EssentialKit when FL Studio opens",
            &mut cx.settings.launch_with_fl_studio,
            cx.palette,
        )
        .on_hover_text(format!(
            "Opt-in background watcher that opens EssentialKit whenever FL Studio launches. {fl_hint}"
        ));

        let oe_hint = state.oe_hint.get_or_insert_with(|| {
            filesystem::find_open_explorer_exe().map_or_else(
                || "OpenExplorer not found (falls back to Windows Explorer).".to_owned(),
                |p| format!("Detected: {}", p.display()),
            )
        });
        theme::draw_pill_toggle(
            ui,
            Id::unique("set_use_oe"),
            "Open folders with OpenExplorer",
            &mut cx.settings.use_open_explorer,
            cx.palette,
        )
        .on_hover_text(oe_hint.as_str());
    });
}

fn updates_section(ui: &mut Ui, cx: &mut PageContext<'_>) {
    use crate::utils::updater::{CURRENT_VERSION, RELEASES_PAGE_URL, UpdateStatus};
    let palette = cx.palette;
    card(ui, palette, |ui| {
        section_title(ui, palette, "Updates");
        ui.label(
            RichText::new(format!("Current version: v{CURRENT_VERSION}")).color(palette.muted),
        );
        ui.add_space(4.0);
        match cx.update_status {
            UpdateStatus::Idle => {
                ui.horizontal_wrapped(|ui| {
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::ArrowTrianglehead2Clockwise),
                        "Check for updates",
                        28.0,
                        false,
                        false,
                        palette,
                    )
                    .clicked()
                    {
                        cx.actions.push(Action::CheckForUpdates);
                    }
                    ui.label(
                        RichText::new("Checks GitHub Releases on demand.")
                            .small()
                            .color(palette.muted),
                    );
                });
            }
            UpdateStatus::Checking => {
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(false, |ui| {
                        let _ = theme::draw_glass_capsule_button(
                            ui,
                            Some(SfSymbol::ArrowTrianglehead2Clockwise),
                            "Checking…",
                            28.0,
                            false,
                            false,
                            palette,
                        );
                    });
                    ui.label(
                        RichText::new("Checking GitHub for updates…")
                            .small()
                            .color(palette.muted),
                    );
                });
            }
            UpdateStatus::UpToDate { checked_version } => {
                ui.horizontal_wrapped(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(egui::vec2(16.0, 16.0), egui::Sense::hover());
                    theme::draw_sf(
                        ui.painter(),
                        SfSymbol::CheckmarkCircleFill,
                        icon_rect,
                        15.0,
                        palette.live,
                    );
                    ui.label(format!("You're up to date (v{checked_version})."));
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::ArrowTrianglehead2Clockwise),
                        "Check again",
                        28.0,
                        false,
                        false,
                        palette,
                    )
                    .clicked()
                    {
                        cx.actions.push(Action::CheckForUpdates);
                    }
                });
            }
            UpdateStatus::Available(info) => {
                ui.label(
                    RichText::new(format!("EssentialKit v{} is available", info.version))
                        .font(theme::strong(14.0))
                        .color(palette.text),
                );
                if !info.notes.trim().is_empty() {
                    let box_fill = if palette.dark {
                        egui::Color32::from_white_alpha(10)
                    } else {
                        egui::Color32::from_black_alpha(8)
                    };
                    egui::Frame::new()
                        .fill(box_fill)
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            egui::ScrollArea::vertical()
                                .id_salt("update_release_notes")
                                .max_height(110.0)
                                .show(ui, |ui| {
                                    ui.add(
                                        Label::new(
                                            RichText::new(info.notes.trim())
                                                .small()
                                                .color(palette.muted),
                                        )
                                        .wrap(),
                                    );
                                });
                        });
                }
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if primary_button(ui, palette, "Download & Update").clicked() {
                        cx.actions.push(Action::DownloadAndInstallUpdate(info.clone()));
                    }
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::ArrowUpRightSquare),
                        "View on GitHub",
                        28.0,
                        false,
                        false,
                        palette,
                    )
                    .clicked()
                    {
                        cx.actions.push(Action::OpenExternalUrl(info.html_url.clone()));
                    }
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::ArrowTrianglehead2Clockwise),
                        "Recheck",
                        28.0,
                        false,
                        false,
                        palette,
                    )
                    .clicked()
                    {
                        cx.actions.push(Action::CheckForUpdates);
                    }
                });
            }
            UpdateStatus::Downloading { release, downloaded, total } => {
                let dl_mb = *downloaded as f64 / (1024.0 * 1024.0);
                let label = if let Some(tot) = total.filter(|&t| t > 0) {
                    let tot_mb = tot as f64 / (1024.0 * 1024.0);
                    let pct = ((*downloaded as f64 / tot as f64) * 100.0).clamp(0.0, 100.0);
                    format!("Downloading v{}… {dl_mb:.1} / {tot_mb:.1} MB ({pct:.0}%)", release.version)
                } else {
                    format!("Downloading v{}… {dl_mb:.1} MB", release.version)
                };
                ui.label(RichText::new(label).color(palette.text));
                let frac = total
                    .filter(|&t| t > 0)
                    .map(|t| (*downloaded as f32 / t as f32).clamp(0.0, 1.0))
                    .unwrap_or(0.0);
                let (bar_rect, _) = ui.allocate_exact_size(
                    egui::vec2(ui.available_width().min(420.0), 8.0),
                    egui::Sense::hover(),
                );
                let track = if palette.dark {
                    egui::Color32::from_white_alpha(26)
                } else {
                    egui::Color32::from_black_alpha(22)
                };
                ui.painter().rect_filled(bar_rect, 4.0, track);
                if frac > 0.0 {
                    let fill_rect = egui::Rect::from_min_size(
                        bar_rect.min,
                        egui::vec2(bar_rect.width() * frac, bar_rect.height()),
                    );
                    ui.painter().rect_filled(fill_rect, 4.0, palette.accent);
                }
                ui.add_space(4.0);
                if theme::draw_glass_capsule_button(
                    ui,
                    Some(SfSymbol::Xmark),
                    "Cancel download",
                    28.0,
                    false,
                    false,
                    palette,
                )
                .clicked()
                {
                    cx.actions.push(Action::CancelUpdateDownload);
                }
            }
            UpdateStatus::Applying { version } => {
                ui.label(
                    RichText::new(format!("Verifying and restarting into v{version}…"))
                        .color(palette.text),
                );
            }
            UpdateStatus::Error(msg) => {
                ui.add(Label::new(RichText::new(msg).color(palette.error)).wrap());
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::ArrowTrianglehead2Clockwise),
                        "Retry",
                        28.0,
                        false,
                        false,
                        palette,
                    )
                    .clicked()
                    {
                        cx.actions.push(Action::CheckForUpdates);
                    }
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::ArrowUpRightSquare),
                        "Open Releases",
                        28.0,
                        false,
                        false,
                        palette,
                    )
                    .clicked()
                    {
                        cx.actions.push(Action::OpenExternalUrl(RELEASES_PAGE_URL.to_owned()));
                    }
                });
            }
        }
    });
}

fn global_folders(ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    card(ui, palette, |ui| {
        section_title(ui, palette, "Global Folders");
        ui.label(
            RichText::new(
                "Shared across Manager, Scanner, Organizer, and Folders view across the whole app.",
            )
            .color(palette.muted),
        );
        ui.add_space(4.0);

        ui.label(RichText::new("Project folders").font(theme::strong(13.5)));
        if !cx.settings.global_project_folders.is_empty() {
            let mut remove_idx = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (idx, dir) in cx.settings.global_project_folders.iter().enumerate() {
                    let full = dir.display().to_string();
                    let short = dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| full.clone());
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::Xmark),
                        &short,
                        24.0,
                        false,
                        false,
                        palette,
                    )
                    .on_hover_text(format!("{full} (click to remove)"))
                    .clicked()
                    {
                        remove_idx = Some(idx);
                    }
                }
            });
            if let Some(idx) = remove_idx {
                cx.settings.global_project_folders.remove(idx);
            }
        }
        if theme::draw_glass_capsule_button(
            ui,
            Some(SfSymbol::Plus),
            "Add project folder…",
            28.0,
            false,
            false,
            palette,
        )
        .clicked()
        {
            cx.actions.push(Action::ChooseGlobalProjectFolders);
        }

        ui.add_space(6.0);
        ui.label(RichText::new("Sample / drumkit folders").font(theme::strong(13.5)));
        if !cx.settings.global_sample_folders.is_empty() {
            let mut remove_idx = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for (idx, dir) in cx.settings.global_sample_folders.iter().enumerate() {
                    let full = dir.display().to_string();
                    let short = dir
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| full.clone());
                    if theme::draw_glass_capsule_button(
                        ui,
                        Some(SfSymbol::Xmark),
                        &short,
                        24.0,
                        false,
                        false,
                        palette,
                    )
                    .on_hover_text(format!("{full} (click to remove)"))
                    .clicked()
                    {
                        remove_idx = Some(idx);
                    }
                }
            });
            if let Some(idx) = remove_idx {
                cx.settings.global_sample_folders.remove(idx);
            }
        }
        if theme::draw_glass_capsule_button(
            ui,
            Some(SfSymbol::Plus),
            "Add sample folder…",
            28.0,
            false,
            false,
            palette,
        )
        .clicked()
        {
            cx.actions.push(Action::ChooseGlobalSampleFolders);
        }
    });
}

fn audio(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Audio");
        ui.horizontal(|ui| {
            ui.label("Startup volume");
            let mut muted = cx.settings.audio.volume == 0;
            let vr = theme::draw_tahoe_volume_pill(
                ui,
                Id::unique("settings_startup_vol"),
                &mut cx.settings.audio.volume,
                &mut muted,
                156.0,
                true,
                cx.palette,
            );
            if vr.volume_changed || vr.mute_toggled {
                if muted {
                    cx.settings.audio.volume = 0;
                } else if vr.mute_toggled && cx.settings.audio.volume == 0 {
                    cx.settings.audio.volume = 80;
                }
                cx.audio.set_volume(cx.settings.audio.volume);
            }
        });
        theme::draw_pill_toggle(
            ui,
            Id::unique("set_play_sel"),
            "Play sample on select",
            &mut cx.settings.audio.play_on_select,
            cx.palette,
        );
    });
}

fn drumkits_and_export(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Drumkits & Export");
        theme::draw_pill_toggle(
            ui,
            Id::unique("set_live_sync"),
            "Live sync edits to opened drumkits",
            &mut cx.settings.live_kit_sync,
            cx.palette,
        )
        .on_hover_text("Writes style, cover, and folder edits to disk with automatic backups.");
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
            theme::draw_pill_toggle(
                ui,
                Id::unique("set_lg"),
                "GPU Liquid Glass",
                &mut cx.settings.liquid_glass,
                cx.palette,
            );
            ui.end_row();

            if cx.settings.liquid_glass {
                ui.label("Glass opacity");
                ui.horizontal(|ui| {
                    let mut op = cx.settings.glass_opacity;
                    if theme::draw_tahoe_slider(ui, &mut op, 0.20..=1.00, 130.0, cx.palette)
                        .changed()
                    {
                        cx.settings.glass_opacity = op;
                    }
                    ui.label(
                        RichText::new(format!(
                            "{}%",
                            (cx.settings.glass_opacity * 100.0).round() as u8
                        ))
                        .small()
                        .color(cx.palette.muted),
                    );
                });
                ui.end_row();
            }

            ui.label("OpenExplorer");
            theme::draw_pill_toggle(
                ui,
                Id::unique("set_oe_sync"),
                "Sync theme & opacity",
                &mut cx.settings.sync_openexplorer_theme,
                cx.palette,
            );
            ui.end_row();

            ui.label("Sidebar");
            theme::draw_pill_toggle(
                ui,
                Id::unique("set_sb_icons"),
                "Compact icons only",
                &mut cx.settings.sidebar_collapsed,
                cx.palette,
            );
            ui.end_row();

            ui.label("Motion");
            theme::draw_pill_toggle(
                ui,
                Id::unique("set_anim"),
                "Smooth animations",
                &mut cx.settings.animations,
                cx.palette,
            );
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

fn font_section(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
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
        ui.add_space(6.0);
        let sf_installed = *state.sf_installed.get_or_insert_with(|| {
            crate::ui::fonts::is_sf_pro_installed(&crate::ui::fonts::places(&cx.paths.fonts_dir))
        });
        let sf = cx.sf_font_status;
        ui.horizontal_wrapped(|ui| {
            let btn_label = if sf.running {
                "Downloading SF Pro…"
            } else if sf_installed {
                "Reinstall SF Pro"
            } else {
                "Download SF Pro"
            };
            if ui.add_enabled(!sf.running, egui::Button::new(btn_label)).clicked() {
                cx.actions.push(Action::DownloadSfProFonts);
            }
            if ui.button("Onboarding…").clicked() {
                cx.actions.push(Action::OpenOnboarding);
            }
            if ui.link("barracudagouda/San-Francisco-Pro-Fonts ↗").clicked() {
                cx.actions.push(Action::OpenExternalUrl(
                    crate::ui::fonts::SF_PRO_REPO_URL.to_owned(),
                ));
            }
        });
        if sf.running {
            ui.add_space(4.0);
            let total = sf.total.max(1) as f32;
            let frac = (sf.done as f32 / total).clamp(0.0, 1.0);
            let text = format!(
                "Downloading ({}/{}): {}",
                (sf.done + 1).min(sf.total),
                sf.total,
                sf.current_file
            );
            super::theme::progress_bar(ui, cx.palette, frac, &text, ui.available_width().min(420.0));
        } else if let Some((ref msg, is_err)) = sf.message {
            ui.add_space(4.0);
            ui.label(
                RichText::new(msg).small().color(if is_err {
                    cx.palette.error
                } else {
                    cx.palette.live
                }),
            );
        }
    });
}

fn storage(ui: &mut Ui, cx: &mut PageContext<'_>) {
    card(ui, cx.palette, |ui| {
        section_title(ui, cx.palette, "Files on this computer");
        ui.label(
            RichText::new(
                "EssentialKit runs locally and only contacts GitHub when you check for updates.",
            )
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
