//! The window that finds samples that sound the same.

use std::{cmp::Reverse, collections::HashSet};

use eframe::egui::{Align, Context, Label, Layout, RichText, ScrollArea, Sense, Ui, vec2};

use super::{
    Action, PageContext,
    player::{self, Glyph},
    theme::{self, Palette},
    widgets::{checkbox, dialog, primary_button, section_title},
};
use crate::{
    core::{
        duplicates::{Group, Matches, SAME, SIMILAR, Search, Source},
        library::Library,
    },
    database::models::{AudioFormat, Sample},
    utils::format,
};

const ROW: f32 = 34.0;
/// Ticked without being asked. Neighboring settings of a drum machine can sound the
/// same up to a percent, and are not copies.
const SURE: f32 = 0.999;

pub struct Window {
    /// Where was searched, if it was one category.
    category: Option<String>,
    stage: Stage,
}

enum Stage {
    Searching(Search),
    Done(Found),
    Failed,
}

struct Found {
    matches: Matches,
    /// Nearly the same is enough.
    loose: bool,
    groups: Vec<Group>,
    /// Samples to remove.
    ticked: HashSet<i64>,
}

/// A line of the list.
enum Row {
    Title(usize),
    Sample { id: i64, score: Option<f32> },
}

impl Found {
    fn new(matches: Matches, loose: bool) -> Self {
        let groups = matches.groups(if loose { SIMILAR } else { SAME });
        let mut found = Self { matches, loose, groups, ticked: HashSet::new() };
        found.tick_copies();
        found
    }

    /// Ticks what surely is a copy. The rest is up to the user.
    fn tick_copies(&mut self) {
        let others = self.groups.iter().flat_map(|group| &group.others);
        self.ticked = others.filter(|(_, score)| *score >= SURE).map(|(id, _)| *id).collect();
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (index, group) in self.groups.iter().enumerate() {
            rows.push(Row::Title(index));
            rows.push(Row::Sample { id: group.first, score: None });
            let others = group.others.iter();
            rows.extend(others.map(|&(id, score)| Row::Sample { id, score: Some(score) }));
        }
        rows
    }

    /// Groups of which no sample would be left.
    fn emptied(&self) -> usize {
        let all = |group: &&Group| {
            self.ticked.contains(&group.first)
                && group.others.iter().all(|(id, _)| self.ticked.contains(id))
        };
        self.groups.iter().filter(all).count()
    }

    /// Forgets samples that are not in the project any more.
    fn tidy(&mut self, library: &Library) {
        let there: HashSet<i64> = library.samples().iter().map(|sample| sample.id).collect();
        self.groups.retain_mut(|group| {
            group.others.retain(|(id, _)| there.contains(id));
            if !there.contains(&group.first) && !group.others.is_empty() {
                group.first = group.others.remove(0).0;
            }
            !group.others.is_empty()
        });
        self.ticked.retain(|id| there.contains(id));
    }
}

/// The best one of a group goes first, because that is the one to keep.
fn best_first(sample: &Sample) -> impl Ord + use<> {
    let lossy = matches!(sample.info.format, AudioFormat::Mp3 | AudioFormat::Ogg);
    let name = sample.info.name.clone();
    (lossy, Reverse(sample.info.size), name.chars().count(), name, sample.id)
}

impl Window {
    /// Starts looking through a category, or through all samples.
    pub fn open(library: &Library, category: Option<i64>, ctx: &Context) -> Self {
        let mut samples: Vec<&Sample> = library
            .samples()
            .iter()
            .filter(|sample| category.is_none_or(|category| sample.category == category))
            .filter(|sample| !library.is_missing(sample.id))
            .collect();
        samples.sort_by_cached_key(|sample| best_first(sample));
        let sources = samples.into_iter().map(|sample| Source {
            id: sample.id,
            path: library.path_of(sample),
            duration_ms: sample.info.duration_ms,
        });
        let ctx = ctx.clone();
        let stage = match Search::start(sources.collect(), move || ctx.request_repaint()) {
            Ok(search) => Stage::Searching(search),
            Err(error) => {
                tracing::error!(%error, "the search for duplicates did not start");
                Stage::Failed
            }
        };
        let category = category.and_then(|id| library.category(id)).map(|c| c.name.clone());
        Self { category, stage }
    }

    /// Returns whether the window stays open.
    pub fn show(&mut self, ctx: &Context, cx: &mut PageContext<'_>, library: &mut Library) -> bool {
        if let Stage::Searching(search) = &self.stage {
            match search.poll() {
                Some(Ok(matches)) => self.stage = Stage::Done(Found::new(matches, false)),
                Some(Err(())) => self.stage = Stage::Failed,
                None => {}
            }
        }
        let palette = cx.palette;
        let mut close = false;
        let mut remove = false;
        let modal = dialog("duplicates", palette).show(ctx, |ui| {
            let room = ctx.content_rect().size();
            ui.set_width(720.0_f32.min(room.x - 80.0));
            let title = match &self.category {
                Some(name) => format!("Duplicates in “{name}”"),
                None => "Duplicates".to_owned(),
            };
            section_title(ui, palette, &title);
            match &mut self.stage {
                Stage::Searching(search) => {
                    progress(ui, palette, search);
                    close = ui.button("Cancel").clicked();
                }
                Stage::Failed => {
                    ui.label("The search stopped unexpectedly. The log has more details.");
                    close = ui.button("Close").clicked();
                }
                Stage::Done(found) => {
                    let height = (room.y - 330.0).max(110.0);
                    results(found, ui, cx, library, height);
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let count = found.ticked.len();
                        if count > 0 {
                            let what = format::count(count, "sample", "samples");
                            let text = format!("Remove {what} from project");
                            remove = primary_button(ui, palette, &text).clicked();
                        }
                        close = ui.button("Close").clicked();
                    });
                }
            }
        });
        if remove && let Stage::Done(found) = &mut self.stage {
            let count = format::count(found.ticked.len(), "sample", "samples");
            match library.remove_samples(&found.ticked) {
                Ok(()) => {
                    found.tidy(library);
                    close = found.groups.is_empty();
                    cx.actions.push(Action::Report(format!(
                        "{count} removed from the project. The audio files are still on your disk."
                    )));
                }
                Err(error) => {
                    tracing::error!(%error, "duplicates were not removed");
                    cx.actions.push(Action::Report(format!("Nothing was removed: {error}.")));
                    close = true;
                }
            }
        }
        // A stray click beside the window must not throw the result away.
        !(close || modal.should_close() && !modal.backdrop_response.clicked())
    }
}

fn progress(ui: &mut Ui, palette: Palette, search: &Search) {
    let progress = search.progress();
    let part = progress.done as f32 / progress.total.max(1) as f32;
    let what = if progress.comparing { "Comparing sounds" } else { "Reading samples" };
    ui.label(format!("{what}: {} of {}", progress.done, progress.total));
    let w = ui.available_width();
    theme::progress_bar(ui, palette, part, "", w);
    ui.add_space(8.0);
}

fn results(
    found: &mut Found,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    height: f32,
) {
    let palette = cx.palette;
    let mut loose = found.loose;
    ui.horizontal(|ui| {
        ui.radio_value(&mut loose, false, "Same sound")
            .on_hover_text("Copies with another name, volume, format or silence around them");
        ui.radio_value(&mut loose, true, "Nearly the same too").on_hover_text(
            "Also strongly compressed copies and small changes. Listen before you remove these",
        );
    });
    if loose != found.loose {
        *found = Found::new(std::mem::take(&mut found.matches), loose);
        found.tidy(library);
    }
    let mut left_out = Vec::new();
    for (ids, what) in
        [(&found.matches.failed, "could not be read"), (&found.matches.silent, "had no sound")]
    {
        if !ids.is_empty() {
            left_out.push(format!("{} {what}", format::count(ids.len(), "sample", "samples")));
        }
    }
    let compared = format::count(found.matches.compared(), "sample", "samples");
    if found.groups.is_empty() {
        ui.label(format!("No duplicates among the {compared}."));
    } else {
        let copies: usize = found.groups.iter().map(|group| group.others.len()).sum();
        ui.label(format!(
            "{} more than once, with {} in total. Tick what you want to remove.",
            format::count(found.groups.len(), "sound is there", "sounds are there"),
            format::count(copies, "copy", "copies"),
        ));
    }
    if !left_out.is_empty() {
        let text = format!("Not compared: {}.", left_out.join(", "));
        ui.label(RichText::new(text).small().color(palette.muted));
    }
    if found.groups.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        if ui.button("Tick all copies").on_hover_text("One of each group stays").clicked() {
            let others = found.groups.iter().flat_map(|group| &group.others);
            let others = others.map(|(id, _)| *id).collect();
            found.ticked = others;
        }
        if ui.button("Untick all").clicked() {
            found.ticked.clear();
        }
    });
    let rows = found.rows();
    ScrollArea::vertical()
        .id_salt(("duplicates", found.loose))
        .max_height(height)
        .auto_shrink([false, true])
        .show_rows(ui, ROW, rows.len(), |ui, range| {
            for row in &rows[range] {
                let size = vec2(ui.available_width() - 8.0, ROW);
                ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_size(size);
                    match row {
                        Row::Title(index) => {
                            let count = found.groups[*index].others.len() + 1;
                            let text = format!("Sound {}, {count} samples", index + 1);
                            let text = RichText::new(text).font(theme::strong(13.0));
                            ui.label(text.color(palette.muted));
                        }
                        Row::Sample { id, score } => {
                            if let Some(sample) = library.sample(*id) {
                                sample_row(&mut found.ticked, ui, cx, library, sample, *score);
                            }
                        }
                    }
                });
            }
        });
    let emptied = found.emptied();
    if emptied > 0 {
        let text = format!(
            "Every sample of {} is ticked, so none of them would stay.",
            format::count(emptied, "sound", "sounds")
        );
        ui.colored_label(palette.warning, text);
    }
    let note = "Removing takes samples out of this project. The audio files stay on your disk.";
    ui.label(RichText::new(note).small().color(palette.muted));
}

fn sample_row(
    ticked: &mut HashSet<i64>,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    sample: &Sample,
    score: Option<f32>,
) {
    let palette = cx.palette;
    let (glyph, name) = if cx.audio.is_playing(sample.id) {
        (Glyph::Pause, "Pause")
    } else {
        (Glyph::Play, "Play")
    };
    if player::button(ui, palette, glyph, name, "or click the waveform").clicked() {
        cx.audio.toggle(library, sample.id);
    }
    ui.allocate_ui(vec2(120.0, 28.0), |ui| {
        player::waveform(ui, palette, cx.audio, library, sample, 28.0, (0.0, 1.0));
    });
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let cell = |ui: &mut Ui, width: f32, text: String| {
            let (rect, _) = ui.allocate_exact_size(vec2(width, 20.0), Sense::hover());
            let text = RichText::new(text).small().color(palette.muted);
            ui.put(rect, Label::new(text).truncate());
        };
        cell(ui, 66.0, score.map_or_else(|| "Best copy".to_owned(), percent));
        cell(ui, 52.0, format::size(sample.info.size));
        cell(ui, 52.0, format::duration(sample.info.duration_ms));
        let category = library.category(sample.category).map(|category| category.name.clone());
        cell(ui, 76.0, category.unwrap_or_default());
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let mut on = ticked.contains(&sample.id);
            let origin = &sample.info.origin;
            ui.style_mut().wrap_mode = Some(eframe::egui::TextWrapMode::Truncate);
            if checkbox(ui, &mut on, &sample.info.name).on_hover_text(origin).changed() {
                if on {
                    ticked.insert(sample.id);
                } else {
                    ticked.remove(&sample.id);
                }
            }
        });
    });
}

/// Never says 100% about something that only comes close.
fn percent(score: f32) -> String {
    if score >= SURE {
        "100% alike".to_owned()
    } else {
        format!("{:.0}% alike", (score * 100.0).floor())
    }
}
