//! Start page: unified overview for both **Projects** and **Kit Maker**,
//! including the live FL Project Scanner card right on the Dashboard.

use std::collections::HashMap;

use egui::{
    Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Id, Label, Layout, Rect, RichText,
    Role, Sense, Shadow, Stroke, StrokeKind, TextStyle, TextWrapMode, Ui, WidgetInfo, WidgetText,
    pos2, vec2,
};

use super::{
    Action, PageContext, flp_manager, flp_scanner, glass, motion,
    sf_svg::SfSymbol,
    theme::{self, Palette},
    widgets::{
        card, import_menu, page_header, page_scroll, primary_button, project_menu, section_title,
    },
};
use crate::core::{
    flp_analyzer::SimpleDate,
    flp_manager::{Phase, Project},
    library::{Library, project_name},
    module::Module,
};

const RECENT_SAMPLES: usize = 6;
const RECENT_DAW_PROJECTS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DashboardTab {
    #[default]
    All,
    Projects,
    KitMaker,
}

impl DashboardTab {
    const ALL: [Self; 3] = [Self::All, Self::Projects, Self::KitMaker];

    const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Projects => "Projects",
            Self::KitMaker => "Kit Maker",
        }
    }
}

struct CachedProjectStats {
    revision: u64,
    today: String,
    total_count: usize,
    in_progress_count: usize,
    finished_count: usize,
    overdue_count: usize,
    counts: [usize; Phase::ALL.len()],
    recent: Vec<(String, String, Option<String>, std::path::PathBuf, Phase)>,
}

#[derive(Default)]
pub struct State {
    pub tab: DashboardTab,
    project_stats: Option<CachedProjectStats>,
}

pub fn show(
    state: &mut State,
    manager: &mut flp_manager::State,
    scanner: &mut flp_scanner::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    page_header(ui, cx.palette, Module::Dashboard);
    let active_tab = DashboardTab::ALL.iter().position(|&t| t == state.tab).unwrap_or(0);
    let labels = DashboardTab::ALL.map(DashboardTab::label);
    if let Some(clicked) = theme::draw_segmented_glass_tabs(
        ui,
        Id::unique("dashboard_workspace_tabs"),
        &labels,
        active_tab,
        ui.available_width().min(360.0),
        32.0,
        cx.palette,
    ) {
        state.tab = DashboardTab::ALL[clicked];
    }
    ui.add_space(10.0);

    page_scroll(ui, "dashboard", |ui| {
        ui.spacing_mut().item_spacing = egui::Vec2::splat(f32::from(glass::GAP));
        let show_projects = matches!(state.tab, DashboardTab::All | DashboardTab::Projects);
        let show_kit = matches!(state.tab, DashboardTab::All | DashboardTab::KitMaker);

        if show_projects {
            projects_dashboard(&mut state.project_stats, manager, ui, cx);
        }

        if show_kit {
            scanner_dashboard_card(scanner, ui, cx);
            match cx.library.take() {
                Some(library) => {
                    current_project(ui, cx, library);
                    totals(ui, cx.palette, library);
                    if !library.samples().is_empty() {
                        pads(ui, cx, library);
                        side_by_side(
                            ui,
                            |ui, height| categories(ui, cx.palette, library, height),
                            |ui, height| recent_samples(ui, cx.palette, library, height),
                        );
                    }
                }
                None => {
                    let palette = cx.palette;
                    card(ui, palette, |ui| {
                        section_title(ui, palette, "Start a drumkit");
                        ui.label(
                            RichText::new(
                                "Create a project, or drop a folder or ZIP of samples here.",
                            )
                            .color(palette.muted),
                        );
                        ui.horizontal_wrapped(|ui| {
                            if primary_button(ui, palette, "New project…").clicked() {
                                cx.actions.push(Action::NewProject);
                            }
                            if ui.button("Scan FLP projects").clicked() {
                                cx.actions.push(Action::Navigate(Module::FlpScanner));
                            }
                            if ui
                                .button("Edit a drumkit…")
                                .on_hover_text(super::widgets::EDIT_KIT)
                                .clicked()
                            {
                                cx.actions.push(Action::ChooseKit);
                            }
                            if ui.button("Open project…").clicked() {
                                cx.actions.push(Action::ChooseProject);
                            }
                            if ui.button("Backups…").clicked() {
                                cx.actions.push(Action::OpenBackups);
                            }
                        });
                    });
                }
            }
            recent_projects(ui, cx);
        }
    });
}

fn projects_dashboard(
    cache: &mut Option<CachedProjectStats>,
    manager: &flp_manager::State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
) {
    let palette = cx.palette;
    let rev = manager.projects_revision();
    let today = SimpleDate::today_utc().to_string();
    let needs_rebuild = cache
        .as_ref()
        .is_none_or(|c| c.revision != rev || c.today != today);
    if needs_rebuild {
        let all = manager.projects();
        let visible: Vec<&Project> = all.iter().filter(|p| !p.hidden).collect();
        let total_count = visible.len();
        let finished_count = visible.iter().filter(|p| p.phase == Phase::Finished).count();
        let in_progress_count = total_count.saturating_sub(finished_count);
        let overdue_count = visible
            .iter()
            .filter(|p| {
                p.phase != Phase::Finished
                    && p.deadline.as_deref().is_some_and(|d| d < today.as_str())
            })
            .count();
        let mut counts = [0usize; Phase::ALL.len()];
        for p in &visible {
            counts[p.phase as usize] += 1;
        }
        let mut recent_refs = visible;
        recent_refs.sort_by_key(|p| std::cmp::Reverse(p.modified));
        let recent = recent_refs
            .into_iter()
            .take(RECENT_DAW_PROJECTS)
            .map(|p| {
                let meta = match (p.bpm(), p.key()) {
                    (Some(b), Some(k)) => Some(format!("{b:.0} BPM · {k}")),
                    (Some(b), None) => Some(format!("{b:.0} BPM")),
                    (None, Some(k)) => Some(k.to_owned()),
                    (None, None) => None,
                };
                (p.name(), p.phase.label().to_owned(), meta, p.path.clone(), p.phase)
            })
            .collect();
        *cache = Some(CachedProjectStats {
            revision: rev,
            today,
            total_count,
            in_progress_count,
            finished_count,
            overdue_count,
            counts,
            recent,
        });
    }
    let stats = cache.as_ref().expect("just populated");

    if stats.total_count == 0 {
        card(ui, palette, |ui| {
            ui.horizontal(|ui| {
                section_title(ui, palette, "Projects");
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Global folders…").clicked() {
                        cx.actions.push(Action::Navigate(Module::Settings));
                    }
                    if ui.button("Organize").clicked() {
                        cx.actions.push(Action::Navigate(Module::FlpOrganizer));
                    }
                    if primary_button(ui, palette, "Open Manager").clicked() {
                        cx.actions.push(Action::Navigate(Module::FlpManager));
                    }
                });
            });
            ui.label(
                RichText::new(
                    "No projects indexed yet. Add global project folders in Settings or scan inside Manager.",
                )
                .color(palette.muted),
            );
        });
        return;
    }

    ui.columns(4, |columns| {
        for (col, (num, lbl)) in columns.iter_mut().zip([
            (stats.total_count, "projects"),
            (stats.in_progress_count, "in progress"),
            (stats.finished_count, "finished"),
            (stats.overdue_count, "overdue"),
        ]) {
            card(col, palette, |ui| total(ui, palette, num, lbl));
        }
    });

    let counts = stats.counts;
    let most = counts.iter().copied().max().unwrap_or(1).max(1) as f32;
    let recent_paths = stats.recent.clone();

    let mut open_manager = false;
    let mut open_organizer = false;
    let mut preview_flp: Option<std::path::PathBuf> = None;

    side_by_side(
        ui,
        |ui, height| {
            high_card(ui, palette, height, |ui| {
                ui.horizontal(|ui| {
                    section_title(ui, palette, "Projects by phase");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Open Manager").clicked() {
                            open_manager = true;
                        }
                    });
                });
                ui.spacing_mut().item_spacing.y = 8.0;
                let grown = motion::since_page(ui.ctx(), 0.7);
                for (idx, phase) in Phase::ALL.into_iter().enumerate() {
                    let count = counts[idx];
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new(count.to_string()).color(palette.muted));
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    ui.label(phase.label());
                                });
                            });
                        });
                        let (track, _) =
                            ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                        ui.painter().rect_filled(track, 3.0, palette.rail);
                        if count > 0 {
                            let mut bar = track;
                            bar.set_width((track.width() * grown * count as f32 / most).max(6.0));
                            let col = if phase == Phase::Finished {
                                palette.live
                            } else {
                                color_of(palette, idx)
                            };
                            ui.painter().rect_filled(bar, 3.0, col);
                        }
                    });
                }
            })
        },
        |ui, height| {
            high_card(ui, palette, height, |ui| {
                ui.horizontal(|ui| {
                    section_title(ui, palette, "Recent projects");
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Organize").clicked() {
                            open_organizer = true;
                        }
                    });
                });
                ui.spacing_mut().item_spacing.y = 5.0;
                for (name, phase_lbl, meta, path, phase) in recent_paths {
                    ui.horizontal(|ui| {
                        let is_flp =
                            path.extension().is_some_and(|e| e.eq_ignore_ascii_case("flp"));
                        if is_flp
                            && theme::draw_glass_icon_circle(
                                ui,
                                SfSymbol::PlayFill,
                                &format!("Preview {name}"),
                                22.0,
                                false,
                                false,
                                palette,
                            )
                            .on_hover_text("Preview project")
                            .clicked()
                        {
                            preview_flp = Some(path);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let ph_col = if phase == Phase::Finished {
                                palette.live
                            } else {
                                palette.muted
                            };
                            ui.label(RichText::new(phase_lbl).small().color(ph_col));
                            if let Some(meta) = meta {
                                ui.label(RichText::new(meta).small().color(palette.muted));
                            }
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                ui.add(Label::new(name).truncate());
                            });
                        });
                    });
                }
            })
        },
    );

    if open_manager {
        cx.actions.push(Action::Navigate(Module::FlpManager));
    }
    if open_organizer {
        cx.actions.push(Action::Navigate(Module::FlpOrganizer));
    }
    if let Some(path) = preview_flp {
        cx.actions.push(Action::PreviewFlp(path));
    }
}

fn scanner_dashboard_card(scanner: &mut flp_scanner::State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    let palette = cx.palette;
    let folder_count = cx.settings.effective_scanner_flp_dirs().len();
    let scanning = scanner.is_scanning();

    card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            section_title(ui, palette, "FL Project Scanner");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Open full Scanner").clicked() {
                    cx.actions.push(Action::Navigate(Module::FlpScanner));
                }
                if folder_count > 0 && !scanning {
                    if primary_button(ui, palette, "Scan now").clicked() {
                        scanner.start_scan_with_settings(cx.settings, ui.ctx());
                    }
                } else if folder_count == 0 && ui.button("Add folders…").clicked() {
                    cx.actions.push(Action::Navigate(Module::Settings));
                }
            });
        });

        if scanning {
            let frac = scanner
                .progress()
                .map(|(d, t)| if t == 0 { 0.0 } else { d as f32 / t as f32 })
                .unwrap_or(0.0);
            let w = ui.available_width();
            theme::progress_bar(ui, palette, frac, scanner.phase(), w);
            return;
        }

        if let Some(result) = scanner.result() {
            let found = result.samples.len();
            ui.label(
                RichText::new(format!(
                    "{} project(s) scanned · {found} ranked sample(s)",
                    result.parsed_flps
                ))
                .small()
                .color(palette.muted),
            );
            ui.add_space(4.0);
            for sample in result.samples.iter().take(5) {
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} projects", sample.project_count))
                                .small()
                                .color(palette.muted),
                        );
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(&sample.filename).truncate());
                        });
                    });
                });
            }
        } else if folder_count > 0 {
            ui.label(
                RichText::new(format!(
                    "{folder_count} project folder(s) configured — click Scan now to rank your most-used samples."
                ))
                .color(palette.muted),
            );
        } else {
            ui.label(
                RichText::new(
                    "Scan .flp projects to rank your most-used drum samples and import them into a kit.",
                )
                .color(palette.muted),
            );
        }
    });
}

fn current_project(ui: &mut Ui, cx: &mut PageContext<'_>, library: &Library) {
    let palette = cx.palette;
    card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            section_title(ui, palette, library.name());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                import_menu(ui, cx);
                project_menu(ui, cx, library);
                if ui.button("Backups…").clicked() {
                    cx.actions.push(Action::OpenBackups);
                }
                if ui.button("Rename samples").clicked() {
                    cx.actions.push(Action::Navigate(Module::BulkRenamer));
                }
                if ui.button("Open library").clicked() {
                    cx.actions.push(Action::Navigate(Module::Library));
                }
            });
        });
    });
}

/// The numbers of the project, each on a card of its own.
fn totals(ui: &mut Ui, palette: Palette, library: &Library) {
    let folders = library.structure().map_or(0, |structure| structure.walk().len());
    let mut totals = vec![
        (library.samples().len(), "samples"),
        (library.categories().len(), "categories"),
        (folders, "kit folders"),
        (library.images().len(), "images"),
    ];
    if library.missing_count() > 0 {
        totals.push((library.missing_count(), "missing files"));
    }
    ui.columns(totals.len(), |columns| {
        for (ui, (number, label)) in columns.iter_mut().zip(totals) {
            card(ui, palette, |ui| total(ui, palette, number, label));
        }
    });
}

/// Two cards next to each other, or below each other in a narrow window. They
/// get the height to fill, and return the one that their contents need.
fn side_by_side(
    ui: &mut Ui,
    first: impl FnOnce(&mut Ui, f32) -> f32,
    second: impl FnOnce(&mut Ui, f32) -> f32,
) {
    if ui.available_width() < 700.0 {
        first(ui, 0.0);
        second(ui, 0.0);
        return;
    }
    let id = ui.scope_id().with("side_by_side");
    let known: f32 = ui.data(|data| data.get_temp(id)).unwrap_or(0.0);
    let height = ui.columns_const(|[left, right]| first(left, known).max(second(right, known)));
    if (height - known).abs() > 0.5 {
        ui.data_mut(|data| data.insert_temp(id, height));
        ui.ctx().request_discard("the height of both cards is known");
    }
}

/// A card that is at least this high inside.
fn high_card(ui: &mut Ui, palette: Palette, height: f32, contents: impl FnOnce(&mut Ui)) -> f32 {
    let mut needed = 0.0;
    card(ui, palette, |ui| {
        contents(ui);
        let used = ui.min_rect();
        needed = used.height();
        let whole = Rect::from_min_size(used.min, vec2(used.width(), height.max(needed)));
        ui.expand_to_include_rect(whole);
    });
    needed
}

fn total(ui: &mut Ui, palette: Palette, number: usize, label: &str) {
    // Counts up when the page opens.
    let shown = (number as f32 * motion::since_page(ui.ctx(), 0.6)).round() as usize;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.label(RichText::new(shown.to_string()).font(theme::strong(26.0)));
        ui.label(RichText::new(label).small().color(palette.muted));
    });
}

fn color_of(palette: Palette, index: usize) -> Color32 {
    palette.pads[index % palette.pads.len()]
}

const PADS: usize = 8;
const PAD_HEIGHT: f32 = 68.0;

/// The categories as the pads of a drum machine. A pad plays the next sample of
/// its category and shines as loud as the sound is.
fn pads(ui: &mut Ui, cx: &mut PageContext<'_>, library: &Library) {
    let palette = cx.palette;
    let mut filled: Vec<_> = library
        .categories()
        .iter()
        .enumerate()
        .map(|(index, category)| (index, category, Vec::new()))
        .collect();
    // A pad whose file is gone would stay silent.
    for sample in library.samples().iter().filter(|sample| !library.is_missing(sample.id)) {
        let place = filled.iter_mut().find(|(_, category, _)| category.id == sample.category);
        if let Some((_, _, samples)) = place {
            samples.push(sample.id);
        }
    }
    filled.retain(|(_, _, samples)| !samples.is_empty());
    filled.truncate(PADS);
    if filled.is_empty() {
        return;
    }
    let sounding = cx.audio.player.sample();
    card(ui, palette, |ui| {
        ui.horizontal(|ui| {
            section_title(ui, palette, "Pads");
            let hint = "Hit one to hear a sample of that category. Hit it again for the next.";
            ui.add(Label::new(RichText::new(hint).small().color(palette.muted)).truncate());
        });
        let columns = if ui.available_width() < 640.0 { 4 } else { filled.len().max(4) };
        for row in filled.chunks(columns) {
            ui.columns(columns, |cells| {
                for (ui, (index, category, samples)) in cells.iter_mut().zip(row) {
                    let hit = sounding.is_some_and(|id| samples.contains(&id));
                    let light = if hit { cx.audio.level() } else { 0.0 };
                    let color = color_of(palette, *index);
                    if pad(ui, palette, &category.name, samples.len(), color, light) {
                        let turn = ui.scope_id().with(("next_sample", category.id));
                        let next = ui.data(|data| data.get_temp::<usize>(turn)).unwrap_or(0);
                        cx.audio.play(library, samples[next % samples.len()], 0.0);
                        ui.data_mut(|data| data.insert_temp(turn, next + 1));
                    }
                }
            });
        }
    });
}

fn pad(
    ui: &mut Ui,
    palette: Palette,
    name: &str,
    count: usize,
    color: Color32,
    light: f32,
) -> bool {
    let size = vec2(ui.available_width(), PAD_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Pad {name}")));
    let down = ui.ctx().animate_bool_with_time(
        response.id.with("down"),
        response.is_pointer_button_down_on(),
        0.05 * ui.style().animation_time / 0.12,
    );
    let hover = ui.ctx().animate_bool(response.id.with("hover"), response.hovered());
    let rect = rect.shrink(down * 2.5);
    if light > 0.0 {
        let glow = color.gamma_multiply(0.5 * light);
        let shadow = Shadow { offset: [0, 0], blur: 22, spread: 1, color: glow };
        ui.painter().add(shadow.as_shape(rect, CornerRadius::same(12)));
    }
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 12.0, palette.raised);
    let shine = (0.08 + 0.1 * hover + theme::PAD_LIGHT * light).min(theme::PAD_LIGHT);
    painter.rect_filled(rect, 12.0, color.gamma_multiply(shine));
    let edge = color.gamma_multiply(0.35 + 0.35 * hover + 0.3 * light);
    let edge = if response.has_focus() { palette.text } else { edge };
    painter.rect_stroke(rect, 12.0, Stroke::new(1.0, edge), StrokeKind::Inside);
    let inner = rect.shrink2(vec2(11.0, 0.0));
    let name = WidgetText::from(RichText::new(name).font(theme::strong(13.0)));
    let name = name.into_galley(ui, Some(TextWrapMode::Truncate), inner.width(), TextStyle::Body);
    painter.galley(pos2(inner.left(), rect.top() + 11.0), name, palette.text);
    let below = pos2(inner.left(), rect.bottom() - 11.0);
    let count = count.to_string();
    painter.text(below, Align2::LEFT_BOTTOM, count, FontId::proportional(12.0), palette.text);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// How the samples are spread over the categories, the fullest first.
fn categories(ui: &mut Ui, palette: Palette, library: &Library, height: f32) -> f32 {
    let mut per_category = HashMap::new();
    for sample in library.samples() {
        *per_category.entry(sample.category).or_insert(0_usize) += 1;
    }
    let mut counts: Vec<_> = library
        .categories()
        .iter()
        .enumerate()
        .filter_map(|(index, category)| {
            Some((index, category.name.as_str(), *per_category.get(&category.id)?))
        })
        .collect();
    counts.sort_by_key(|(_, _, count)| std::cmp::Reverse(*count));
    let most = counts.first().map_or(1, |(_, _, count)| *count) as f32;
    high_card(ui, palette, height, |ui| {
        section_title(ui, palette, "Samples by category");
        ui.spacing_mut().item_spacing.y = 8.0;
        let grown = motion::since_page(ui.ctx(), 0.7);
        for (index, name, count) in counts {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(count.to_string()).color(palette.muted));
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(Label::new(name).truncate());
                        });
                    });
                });
                let (track, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
                ui.painter().rect_filled(track, 3.0, palette.rail);
                let mut bar = track;
                bar.set_width((track.width() * grown * count as f32 / most).max(6.0));
                ui.painter().rect_filled(bar, 3.0, color_of(palette, index));
            });
        }
    })
}

fn recent_samples(ui: &mut Ui, palette: Palette, library: &Library, height: f32) -> f32 {
    high_card(ui, palette, height, |ui| {
        section_title(ui, palette, "Recently imported");
        ui.spacing_mut().item_spacing.y = 4.0;
        for sample in library.samples().iter().rev().take(RECENT_SAMPLES) {
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let category = library.category(sample.category);
                    let category = category.map_or("", |category| category.name.as_str());
                    ui.label(RichText::new(category).small().color(palette.muted));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.add(Label::new(&sample.info.name).truncate());
                    });
                });
            });
        }
    })
}

fn recent_projects(ui: &mut Ui, cx: &mut PageContext<'_>) {
    let others: Vec<_> = cx
        .settings
        .recent_projects
        .iter()
        .filter(|file| Some(*file) != cx.settings.open_project.as_ref())
        .cloned()
        .collect();
    if others.is_empty() {
        return;
    }
    let palette = cx.palette;
    card(ui, palette, |ui| {
        section_title(ui, palette, "Recent projects");
        for file in others {
            let folder = file.parent().unwrap_or(&file);
            ui.horizontal(|ui| {
                if ui.button(project_name(folder)).clicked() {
                    cx.actions.push(Action::OpenProject(file.clone()));
                }
                let path = RichText::new(folder.display().to_string()).small();
                ui.add(Label::new(path.color(palette.muted)).truncate());
            });
        }
    });
}
