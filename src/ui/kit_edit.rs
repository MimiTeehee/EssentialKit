//! Opens a drumkit folder to edit it, and asks before it is saved back.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, TryRecvError, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use eframe::egui::{
    Context, Label, Panel, ProgressBar, RichText, ScrollArea, Spinner, TextStyle, Ui,
};

use super::{
    glass,
    project::Progress,
    theme::Palette,
    widgets::{dialog, primary_button, section_title},
};
use crate::{
    core::{
        export_engine::Finding,
        kit_edit::{
            self, Change, Changes, KitError, LiveSyncOutcome, Opened, Saved, Snapshot, What,
        },
    },
    utils::format,
};

/// Live Sync state shown in Kit Studio and the sidebar cover card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiveSyncState {
    /// Not editing an existing drumkit folder on disk.
    #[default]
    NotLinked,
    /// Live Sync is toggled off (manual "Save to kit" mode).
    Off,
    /// Live Sync is on and the drumkit folder matches the project.
    Synced,
    /// Live Sync is on and waiting for debounce before writing `N` pending edits.
    Pending(usize),
    /// A background Live Sync transaction is running right now.
    Syncing,
    /// Paused because files in the drumkit changed outside EssentialKit.
    Conflict,
    /// Paused because an edit needs explicit user confirmation (e.g. sample removal).
    NeedsReview,
}

impl LiveSyncState {
    pub const fn is_active(self) -> bool {
        matches!(self, Self::Synced | Self::Pending(_) | Self::Syncing)
    }
}

const UPDATE_EVERY: Duration = Duration::from_millis(80);

enum Event {
    Progress(Progress),
    Finished(Box<Finished>),
}

/// What came of a job.
pub enum Finished {
    Opened(Result<Box<Opened>, KitError>),
    Compared(Result<Box<(Snapshot, Changes)>, KitError>),
    Saved(Result<Box<Saved>, KitError>),
    LiveSynced(Result<LiveSyncOutcome, KitError>),
    /// The worker is gone without an answer.
    Broken,
}

/// Work on a kit folder, on a thread of its own.
pub struct Job {
    /// What the bar says.
    title: &'static str,
    /// Background Live Sync jobs stay quiet in the header pill instead of popping a bottom bar.
    silent: bool,
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    progress: Progress,
}

type Tell<'a> = &'a mut dyn FnMut(usize, usize, &str);

impl Job {
    fn start(
        title: &'static str,
        silent: bool,
        ctx: &Context,
        work: impl FnOnce(&AtomicBool, Tell<'_>) -> Finished + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (cancelled, ctx) = (Arc::clone(&cancel), ctx.clone());
        let worker =
            std::thread::Builder::new().name("kit folder".to_owned()).spawn(move || {
                let mut last: Option<Instant> = None;
                let finished = work(&cancelled, &mut |done, total, current| {
                    if last.is_none_or(|last| last.elapsed() >= UPDATE_EVERY) {
                        last = Some(Instant::now());
                        let total = (total > 0).then_some(total);
                        let progress = Progress { done, total, current: current.to_owned() };
                        let _ = sender.send(Event::Progress(progress));
                        ctx.request_repaint();
                    }
                });
                // Fails only when the app has closed in the meantime.
                let _ = sender.send(Event::Finished(Box::new(finished)));
                ctx.request_repaint();
            })?;
        Ok(Self {
            title,
            silent,
            events,
            cancel,
            worker: Some(worker),
            progress: Progress::default(),
        })
    }

    pub fn open(
        folder: PathBuf,
        projects: PathBuf,
        categories: Vec<String>,
        ctx: &Context,
    ) -> std::io::Result<Self> {
        Self::start("Reading the drumkit", false, ctx, move |cancel, tell| {
            Finished::Opened(
                kit_edit::open(&folder, &projects, &categories, cancel, tell).map(Box::new),
            )
        })
    }

    pub fn compare(snapshot: Snapshot, ctx: &Context) -> std::io::Result<Self> {
        Self::start("Looking at what changed", false, ctx, move |_, _| {
            Finished::Compared(
                kit_edit::compare(&snapshot).map(|changes| Box::new((snapshot, changes))),
            )
        })
    }

    pub fn save(snapshot: Snapshot, changes: Changes, ctx: &Context) -> std::io::Result<Self> {
        Self::start("Saving the drumkit", false, ctx, move |cancel, tell| {
            Finished::Saved(kit_edit::run(&snapshot, &changes, cancel, tell).map(Box::new))
        })
    }

    pub fn live_sync(snapshot: Snapshot, ctx: &Context) -> std::io::Result<Self> {
        Self::start("Syncing drumkit", true, ctx, move |cancel, tell| {
            Finished::LiveSynced(kit_edit::live_sync(snapshot, cancel, tell))
        })
    }

    pub const fn is_silent(&self) -> bool {
        self.silent
    }

    /// The result, once.
    pub fn poll(&mut self) -> Option<Finished> {
        loop {
            match self.events.try_recv() {
                Ok(Event::Progress(progress)) => self.progress = progress,
                Ok(Event::Finished(finished)) => return Some(*finished),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(Finished::Broken),
            }
        }
    }

    /// Asks it to stop, and waits until it has cleaned up after itself.
    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the work on a kit folder panicked");
        }
    }

    /// The bar at the bottom of every page.
    pub fn bar(&self, ui: &mut Ui, palette: Palette) {
        glass::bar(ui, palette, Panel::bottom("kit_progress"), |ui| {
            ui.horizontal(|ui| {
                if self.cancel.load(Ordering::Relaxed) {
                    ui.add(Spinner::new().size(16.0));
                    ui.label("Stopping…");
                    return;
                }
                if ui.button("Cancel").clicked() {
                    self.cancel.store(true, Ordering::Relaxed);
                }
                let Progress { done, total, current } = &self.progress;
                match total {
                    None => {
                        ui.add(Spinner::new().size(16.0));
                        ui.label(format!("{}…", self.title));
                    }
                    Some(total) => {
                        let part = *done as f32 / (*total).max(1) as f32;
                        ui.add(ProgressBar::new(part).desired_width(180.0).fill(palette.accent));
                        let text = format!("{}: {done} of {total}  {current}", self.title);
                        ui.add(Label::new(text).truncate());
                    }
                }
            });
        });
    }
}

/// The window with everything that a save would change.
pub struct Confirm {
    pub kit: PathBuf,
    pub snapshot: Snapshot,
    pub changes: Changes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Save,
    Close,
}

impl What {
    const ALL: [Self; 4] = [Self::Add, Self::Move, Self::Change, Self::Remove];

    const fn name(self) -> &'static str {
        match self {
            Self::Add => "New",
            Self::Move => "Moved",
            Self::Change => "Changed",
            Self::Remove => "Removed",
        }
    }

    fn color(self, palette: Palette) -> eframe::egui::Color32 {
        match self {
            Self::Add => palette.live,
            Self::Move => palette.accent,
            Self::Change => palette.text,
            Self::Remove => palette.warning,
        }
    }
}

pub fn confirm(asking: &Confirm, ctx: &Context, palette: Palette) -> Option<Answer> {
    let Confirm { kit, changes, .. } = asking;
    let blocked = changes.blocked();
    let mut answer = None;
    let modal = dialog("save_kit", palette).show(ctx, |ui| {
        ui.set_width(480.0_f32.min(ctx.content_rect().width() - 60.0));
        let name = kit.file_name().unwrap_or_default().to_string_lossy();
        let title = if blocked {
            format!("“{name}” can't be saved yet")
        } else {
            format!("Save these changes to “{name}”?")
        };
        section_title(ui, palette, &title);
        ui.add(Label::new(RichText::new(kit.display().to_string()).color(palette.muted)).wrap());
        findings(ui, palette, &changes.findings);
        if !blocked {
            list(ui, palette, &changes.list);
            if changes.list.iter().any(|c| matches!(c.what, What::Change | What::Remove)) {
                ui.label(
                    "Files that are changed or removed are first copied to a backup in the \
                     project folder.",
                );
            }
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if !blocked && primary_button(ui, palette, "Save to kit").clicked() {
                answer = Some(Answer::Save);
            }
            if ui.button(if blocked { "Close" } else { "Cancel" }).clicked() {
                answer = Some(Answer::Close);
            }
        });
    });
    answer.or_else(|| modal.should_close().then_some(Answer::Close))
}

fn findings(ui: &mut Ui, palette: Palette, findings: &[Finding]) {
    if findings.is_empty() {
        return;
    }
    ScrollArea::vertical().id_salt("save_findings").max_height(130.0).show(ui, |ui| {
        // What has to be solved goes first.
        for blocks in [true, false] {
            for finding in findings.iter().filter(|finding| finding.blocks == blocks) {
                let text = match finding.about.as_str() {
                    "" => finding.text.clone(),
                    about => format!("{about}: {}", finding.text),
                };
                let color = if blocks { palette.error } else { palette.warning };
                ui.add(Label::new(RichText::new(text).color(color)).wrap());
            }
        }
    });
}

fn list(ui: &mut Ui, palette: Palette, changes: &[Change]) {
    let counts = What::ALL.into_iter().filter_map(|what| {
        let count = changes.iter().filter(|change| change.what == what).count();
        (count > 0).then(|| format!("{count} {}", what.name().to_lowercase()))
    });
    let counts = counts.collect::<Vec<_>>().join(", ");
    let total = format::count(changes.len(), "change", "changes");
    ui.label(format!("{total}: {counts}"));
    let height = ui.text_style_height(&TextStyle::Body);
    ScrollArea::vertical().id_salt("save_list").max_height(220.0).show_rows(
        ui,
        height,
        changes.len(),
        |ui, rows| {
            for change in &changes[rows] {
                ui.horizontal(|ui| {
                    let what = RichText::new(change.what.name()).color(change.what.color(palette));
                    let size = eframe::egui::vec2(66.0, height);
                    ui.allocate_ui_with_layout(size, *ui.layout(), |ui| {
                        ui.set_min_width(size.x);
                        ui.label(what);
                    });
                    let text = describe(change);
                    ui.add(Label::new(&text).truncate()).on_hover_text(&text);
                });
            }
        },
    );
}

/// What happens to a file or folder, without saying anything twice.
fn describe(Change { path, to, .. }: &Change) -> String {
    let split = |path: &'_ str| -> (String, String) {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        (folder.to_owned(), name.to_owned())
    };
    let Some(to) = to else { return path.clone() };
    match (split(path), split(to)) {
        ((_, old), (folder, new)) if old == new => {
            let folder = if folder.is_empty() { "the kit itself".to_owned() } else { folder };
            format!("{path} goes to {folder}")
        }
        ((old, _), (new, name)) if old == new => format!("{path} is now {name}"),
        _ => format!("{path} is now {to}"),
    }
}

/// The sentence after a save.
pub fn summary(saved: &Saved) -> String {
    let mut text = format!("Saved to {}.", saved.folder.display());
    if let Some(backup) = &saved.backup {
        text.push_str(&format!(" What was there before is in {}.", backup.display()));
    }
    for note in &saved.notes {
        text.push(' ');
        text.push_str(note);
    }
    text
}

/// Whether both are the same folder.
pub fn is_same(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}
