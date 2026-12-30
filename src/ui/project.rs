//! Windows for creating a project and importing into it.

use std::path::{Path, PathBuf};

use eframe::egui::{
    Context, Key, Label, Margin, Panel, ProgressBar, RichText, ScrollArea, Spinner, TextEdit, Ui,
    vec2,
};

use super::{
    glass,
    library::capitalized,
    theme::Palette,
    widgets::{self, import_options, primary_button, section_title},
};
use crate::{
    config::ImportSettings,
    core::{
        export_engine::Done,
        importer::{ImportReport, Problem, is_zip},
        library::{NameChange, RenameReport},
    },
    utils::format,
};

pub enum Dialog {
    New(NewProject),
    Import(ImportForm),
    Report(Report),
    Undo(UndoForm),
}

/// What went wrong for single files, behind a one-line summary.
#[derive(Clone)]
pub struct Report {
    pub title: &'static str,
    pub summary: String,
    /// What kind of problem, and for which file.
    pub rows: Vec<(&'static str, Problem)>,
}

impl Report {
    pub fn of_import(report: ImportReport) -> Self {
        let summary = summary(&report);
        let failed = report.failed.into_iter().map(|problem| ("Could not be read", problem));
        let unsupported = report.unsupported.into_iter().map(|problem| ("Not supported", problem));
        Self { title: "Import report", summary, rows: failed.chain(unsupported).collect() }
    }

    pub fn of_rename(report: RenameReport, undo: bool) -> Self {
        let renamed = format::count(report.renamed, "sample", "samples");
        let mut summary = if undo {
            format!("{renamed} got the old name back")
        } else {
            format!("{renamed} renamed")
        };
        if !report.failed.is_empty() {
            summary.push_str(&format!(", {} could not be renamed", report.failed.len()));
        }
        summary.push('.');
        let rows = report.failed.into_iter().map(|problem| ("Not renamed", problem)).collect();
        Self { title: "Rename report", summary, rows }
    }

    pub fn of_export(done: &Done) -> Self {
        let mut summary =
            format!("Kit exported with {}.", format::count(done.samples, "sample", "samples"));
        if !done.left_out.is_empty() {
            let count = format::count(done.left_out.len(), "sample was", "samples were");
            summary.push_str(&format!(" {count} left out, because the file is gone."));
        }
        if let Some(folder) = &done.leftover {
            summary.push_str(&format!(
                " A temporary folder could not be deleted: {}",
                folder.display()
            ));
        }
        let rows = done
            .left_out
            .iter()
            .map(|path| Problem { path: path.clone(), reason: "the file is gone".to_owned() })
            .map(|problem| ("Left out", problem))
            .collect();
        Self { title: "Export report", summary, rows }
    }
}

/// The bar at the bottom of every page during an export. Returns whether the
/// user pressed Cancel.
pub fn export_bar(ui: &mut Ui, palette: Palette, progress: &Progress, stopping: bool) -> bool {
    let mut cancel = false;
    glass::bar(ui, palette, Panel::bottom("export_progress"), |ui| {
        ui.horizontal(|ui| {
            if stopping {
                ui.add(Spinner::new().size(16.0));
                ui.label("Stopping…");
                return;
            }
            cancel = ui.button("Cancel export").clicked();
            let total = progress.total.unwrap_or(0);
            let part = progress.done as f32 / total.max(1) as f32;
            ui.add(ProgressBar::new(part).desired_width(180.0).fill(palette.accent));
            let text = format!("{} of {total}  {}", progress.done, progress.current);
            ui.add(Label::new(text).truncate());
        });
    });
    cancel
}

pub struct UndoForm {
    pub batch: i64,
    pub changes: Vec<NameChange>,
    /// Samples that were renamed again or removed since.
    pub left: usize,
    /// How many of the user's own files get their old name back on disk.
    pub originals: usize,
}

pub struct NewProject {
    pub name: String,
    pub location: PathBuf,
    /// Imported right after the project is created.
    pub sources: Vec<PathBuf>,
    pub error: Option<String>,
    focused: bool,
}

pub struct ImportForm {
    pub sources: Vec<PathBuf>,
    pub options: ImportSettings,
}

pub enum Outcome {
    Create,
    ChooseLocation,
    Import,
    Undo,
    Close,
}

impl NewProject {
    pub fn new(location: PathBuf, sources: Vec<PathBuf>) -> Self {
        // A dropped folder or ZIP usually has the name the kit should have.
        let name = match sources.as_slice() {
            [only] if is_zip(only) => only.file_stem(),
            [only] if only.is_dir() => only.file_name(),
            _ => None,
        };
        let name = name.map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Self { name, location, sources, error: None, focused: false }
    }
}

pub fn show(dialog: &mut Dialog, ctx: &Context, palette: Palette) -> Option<Outcome> {
    let mut outcome = None;
    let modal = widgets::dialog("project_dialog", palette).show(ctx, |ui| {
        ui.set_width(440.0_f32.min(ctx.content_rect().width() - 60.0));
        outcome = match dialog {
            Dialog::New(form) => new_project(form, ui, palette),
            Dialog::Import(form) => import(form, ui, palette),
            Dialog::Report(report) => report_window(report, ui, palette),
            Dialog::Undo(form) => undo(form, ui, palette),
        };
    });
    // A stray click beside the window must not throw away what was entered.
    let stray = modal.backdrop_response.clicked() && !matches!(dialog, Dialog::Report(_));
    outcome.or_else(|| (modal.should_close() && !stray).then_some(Outcome::Close))
}

fn new_project(form: &mut NewProject, ui: &mut Ui, palette: Palette) -> Option<Outcome> {
    let mut outcome = None;
    section_title(ui, palette, "New project");
    if !form.sources.is_empty() {
        ui.label("Create a project to hold these samples. You choose how to import them next.");
    }
    let label = ui.label(RichText::new("Name").small().color(palette.muted));
    let name = TextEdit::singleline(&mut form.name)
        .hint_text("My Drumkit")
        .margin(Margin::symmetric(8, 6))
        .desired_width(f32::INFINITY);
    let name = ui.add(name).labelled_by(label.id);
    if !form.focused {
        name.request_focus();
        form.focused = true;
    }
    if name.changed() {
        form.error = None;
    }
    if name.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
        outcome = Some(Outcome::Create);
    }
    ui.label(RichText::new("Keep it in").small().color(palette.muted));
    ui.add(Label::new(form.location.display().to_string()).wrap());
    if ui.button("Choose another folder…").clicked() {
        outcome = Some(Outcome::ChooseLocation);
    }
    if let Some(error) = &form.error {
        ui.colored_label(palette.warning, error);
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if primary_button(ui, palette, "Create project").clicked() {
            outcome = Some(Outcome::Create);
        }
        if ui.button("Cancel").clicked() {
            outcome = Some(Outcome::Close);
        }
    });
    outcome
}

/// Turns a failure into the sentence shown in the form.
pub fn explain(error: &impl ToString) -> String {
    format!("{}.", capitalized(&error.to_string()))
}

fn import(form: &mut ImportForm, ui: &mut Ui, palette: Palette) -> Option<Outcome> {
    let mut outcome = None;
    section_title(ui, palette, "Import samples");
    ScrollArea::vertical().max_height(110.0).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for source in form.sources.iter().take(50) {
            let path = source.display().to_string();
            ui.add(Label::new(RichText::new(path).small().color(palette.muted)).truncate());
        }
        if form.sources.len() > 50 {
            ui.label(
                RichText::new(format!("and {} more", form.sources.len() - 50))
                    .small()
                    .color(palette.muted),
            );
        }
    });
    ui.add_space(4.0);
    import_options(ui, palette, &mut form.options);
    if form.sources.iter().any(|source| is_zip(source)) {
        ui.label(
            RichText::new("Samples from a ZIP are always unpacked into the project folder.")
                .color(palette.muted),
        );
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if primary_button(ui, palette, "Start import").clicked() {
            outcome = Some(Outcome::Import);
        }
        if ui.button("Cancel").clicked() {
            outcome = Some(Outcome::Close);
        }
    });
    outcome
}

fn undo(form: &UndoForm, ui: &mut Ui, palette: Palette) -> Option<Outcome> {
    let mut outcome = None;
    if form.changes.is_empty() {
        section_title(ui, palette, "Nothing to undo");
        ui.label("Every sample in this rename has been renamed again or removed since.");
        ui.add_space(8.0);
        return ui.button("Close").clicked().then_some(Outcome::Close);
    }
    let count = format::count(form.changes.len(), "sample", "samples");
    section_title(ui, palette, &format!("Give {count} the old name back?"));
    if form.originals > 0 {
        ui.label(format!(
            "This also renames {} on your disk.",
            format::count(form.originals, "original file", "original files")
        ));
    }
    if form.left > 0 {
        ui.label(format!(
            "{} been renamed again or removed since, and won't change.",
            if form.left == 1 {
                "1 other has".to_owned()
            } else {
                format!("{} others have", form.left)
            }
        ));
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if primary_button(ui, palette, "Undo rename").clicked() {
            outcome = Some(Outcome::Undo);
        }
        if ui.button("Cancel").clicked() {
            outcome = Some(Outcome::Close);
        }
    });
    outcome
}

/// One line about how an import went.
pub fn summary(report: &ImportReport) -> String {
    let mut parts =
        vec![format!("{} imported", format::count(report.imported, "sample", "samples"))];
    for (number, what) in [
        (report.already_present, "already in the project"),
        (report.unsupported.len(), "not supported"),
        (report.failed.len(), "could not be read"),
    ] {
        if number > 0 {
            parts.push(format!("{number} {what}"));
        }
    }
    let start = if report.cancelled { "Import cancelled. " } else { "" };
    format!("{start}{}.", parts.join(", "))
}

fn report_window(report: &Report, ui: &mut Ui, palette: Palette) -> Option<Outcome> {
    section_title(ui, palette, report.title);
    ui.label(&report.summary);
    ui.add_space(4.0);
    let rows = &report.rows;
    let height = 34.0;
    ScrollArea::vertical().max_height(300.0).show_rows(ui, height, rows.len(), |ui, range| {
        for (kind, problem) in &rows[range] {
            ui.allocate_ui(vec2(ui.available_width(), height), |ui| {
                ui.vertical(|ui| {
                    ui.set_min_height(height);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add(Label::new(short(&problem.path)).truncate())
                        .on_hover_text(&problem.path);
                    let reason = RichText::new(format!("{kind}: {}", problem.reason));
                    ui.add(Label::new(reason.small().color(palette.muted)).truncate());
                });
            });
        }
    });
    ui.add_space(8.0);
    primary_button(ui, palette, "Close").clicked().then_some(Outcome::Close)
}

/// The end of a path, which is the part that tells files apart.
fn short(path: &str) -> String {
    let parts: Vec<_> = Path::new(path).components().rev().take(2).collect();
    parts.iter().rev().map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// How far a running import is.
#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub done: usize,
    /// `None` while files are still being found.
    pub total: Option<usize>,
    pub current: String,
}

/// The bar at the bottom of every page while files are renamed.
pub fn rename_bar(ui: &mut Ui, palette: Palette, progress: &Progress) {
    glass::bar(ui, palette, Panel::bottom("rename_progress"), |ui| {
        ui.horizontal(|ui| {
            let total = progress.total.unwrap_or(0);
            let part = progress.done as f32 / total.max(1) as f32;
            ui.add(ProgressBar::new(part).desired_width(180.0).fill(palette.accent));
            ui.label(format!("Renaming file {} of {total}", progress.done));
        });
    });
}

/// The bar at the bottom of every page during an import. Returns whether the
/// user pressed Cancel.
pub fn progress_bar(ui: &mut Ui, palette: Palette, progress: &Progress, stopping: bool) -> bool {
    let mut cancel = false;
    glass::bar(ui, palette, Panel::bottom("import_progress"), |ui| {
        ui.horizontal(|ui| {
            if stopping {
                ui.add(Spinner::new().size(16.0));
                ui.label("Stopping…");
                return;
            }
            cancel = ui.button("Cancel import").clicked();
            match progress.total {
                None => {
                    ui.add(Spinner::new().size(16.0));
                    let found = format::count(progress.done, "sample", "samples");
                    ui.label(format!("Looking for samples: {found} found"));
                }
                Some(total) => {
                    let part = progress.done as f32 / total.max(1) as f32;
                    ui.add(ProgressBar::new(part).desired_width(180.0).fill(palette.accent));
                    let text = format!("{} of {total}  {}", progress.done, progress.current);
                    ui.add(Label::new(text).truncate());
                }
            }
        });
    });
    cancel
}
