//! The folders of the kit on the left. On the right the image of the selected
//! folder, and below it every image of the project.

use std::{
    path::PathBuf,
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Align, Align2, Button, Color32, Context, CursorIcon, DragValue, FontId, Frame, Label,
    Layout, Margin, Panel, Rect, Response, RichText, Role, ScrollArea, Sense, Stroke, StrokeKind,
    Ui, UiBuilder, WidgetInfo, pos2, vec2,
};

use super::{
    Action, PageContext, cover, drop_spots, glass,
    image_crop::{self, CropWindow, Outcome},
    image_layouts,
    image_previews::{self, Previews, Shown},
    nfo_editor::{Picture, Pictures},
    project::{Report, explain},
    shortcuts,
    theme::{self, Palette},
    widgets::{
        checkbox, dialog, drag_label, empty_state, page_header, primary_button, section_title,
    },
};
use crate::{
    config::Command,
    core::{
        export_kit::ExportOptions,
        folder_engine::Structure,
        image_engine::{ImageEvent, ImageJob, ImageRequest, KitImage},
        image_fit::{Crop, Cut, Fit, FitEditor, HEIGHT, MAX_SIDE},
        image_layout::Layout as ImageLayout,
        importer::Problem,
        library::{Library, LibraryError},
        module::Module,
    },
    database::models::Image,
    utils::format,
};

/// What to do with images once they are in the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageUse {
    /// Only add them.
    Keep,
    /// Give the first one to a folder. `None` is the kit itself.
    Folder(Option<i64>),
    /// Give it to the folders that are selected in the Folder Builder.
    Selection,
    /// Put it in the place of this image.
    Replace(i64),
}

const SCROLL_COMMIT: Duration = Duration::from_millis(300);
const MIN_CROP_SIDE: f32 = 16.0;
const MAX_REFRAME_ZOOM: f32 = 8.0;

/// Transient floating-point pan & zoom state for inline preview reframing,
/// preventing integer crop rounding drift during drag/scroll gestures.
struct Reframe {
    folder: Option<i64>,
    image_id: i64,
    center: [f32; 2],
    crop_size: [f32; 2],
    base_size: [f32; 2],
    editor: FitEditor,
    dragging: bool,
    commit_at: Option<Instant>,
    dirty: bool,
}

impl Reframe {
    fn from_library(library: &Library, folder: Option<i64>, image: &Image) -> Self {
        let editor = editor(library, folder, image);
        let [iw, ih] = image.info.dimensions().map(|s| s.max(1) as f32);
        let crop = editor.cut().crop;
        let crop_size = [crop.width.max(1) as f32, crop.height.max(1) as f32];
        let center = [crop.x as f32 + crop_size[0] * 0.5, crop.y as f32 + crop_size[1] * 0.5];
        let scale_to_fit = (iw / crop_size[0]).min(ih / crop_size[1]);
        let base_size =
            [(crop_size[0] * scale_to_fit).min(iw), (crop_size[1] * scale_to_fit).min(ih)];
        Self {
            folder,
            image_id: image.id,
            center,
            crop_size,
            base_size,
            editor,
            dragging: false,
            commit_at: None,
            dirty: false,
        }
    }

    fn zoom_level(&self) -> f32 {
        (self.base_size[0] / self.crop_size[0].max(1.0)).max(1.0)
    }

    fn max_zoom(&self) -> f32 {
        (self.base_size[0] / MIN_CROP_SIDE)
            .min(self.base_size[1] / MIN_CROP_SIDE)
            .clamp(1.0, MAX_REFRAME_ZOOM)
    }

    fn is_whole_image(&self) -> bool {
        let [iw, ih] = self.editor.image().map(|s| s.max(1) as f32);
        self.crop_size[0] >= iw - 0.5 && self.crop_size[1] >= ih - 0.5
    }

    fn pan(&mut self, dx: f32, dy: f32) {
        self.center[0] += dx;
        self.center[1] += dy;
        self.sync_crop();
    }

    fn set_zoom(&mut self, target_zoom: f32, anchor: [f32; 2]) {
        let zoom = target_zoom.clamp(1.0, self.max_zoom());
        let new_size = [self.base_size[0] / zoom, self.base_size[1] / zoom];
        let rx = new_size[0] / self.crop_size[0].max(1.0);
        let ry = new_size[1] / self.crop_size[1].max(1.0);
        self.center[0] = anchor[0] + (self.center[0] - anchor[0]) * rx;
        self.center[1] = anchor[1] + (self.center[1] - anchor[1]) * ry;
        self.crop_size = new_size;
        self.sync_crop();
    }

    fn reset_frame(&mut self) {
        let [iw, ih] = self.editor.image().map(|s| s.max(1) as f32);
        if let Some(layout) = self.editor.layout() {
            let centered = layout.fit(self.editor.image(), None);
            let crop = centered.crop.unwrap_or(Crop::whole(self.editor.image()));
            self.crop_size = [crop.width.max(1) as f32, crop.height.max(1) as f32];
            self.base_size = self.crop_size;
            self.center = [iw * 0.5, ih * 0.5];
            self.editor.set_crop(crop);
        } else {
            self.crop_size = [iw, ih];
            self.base_size = [iw, ih];
            self.center = [iw * 0.5, ih * 0.5];
            self.editor.set_crop(Crop::whole(self.editor.image()));
        }
        self.dirty = true;
    }

    fn sync_crop(&mut self) {
        let [iw, ih] = self.editor.image().map(|s| s.max(1) as f32);
        self.crop_size[0] = self.crop_size[0].clamp(1.0, iw);
        self.crop_size[1] = self.crop_size[1].clamp(1.0, ih);
        let half_w = self.crop_size[0] * 0.5;
        let half_h = self.crop_size[1] * 0.5;
        self.center[0] = self.center[0].clamp(half_w, (iw - half_w).max(half_w));
        self.center[1] = self.center[1].clamp(half_h, (ih - half_h).max(half_h));

        let width = self.crop_size[0].round().clamp(1.0, iw) as u32;
        let height = self.crop_size[1].round().clamp(1.0, ih) as u32;
        let max_x = (iw as u32).saturating_sub(width);
        let max_y = (ih as u32).saturating_sub(height);
        let x = ((self.center[0] - width as f32 * 0.5).round().max(0.0) as u32).min(max_x);
        let y = ((self.center[1] - height as f32 * 0.5).round().max(0.0) as u32).min(max_y);
        self.editor.set_crop(Crop { x, y, width, height });
        self.dirty = true;
    }
}

#[derive(Default)]
pub struct State {
    /// The project this state belongs to.
    project: PathBuf,
    /// Selected folder. `None` is the kit itself.
    folder: Option<i64>,
    image: Option<i64>,
    previews: Option<Previews>,
    /// Asks before deleting this image.
    deleting: Option<i64>,
    cropping: Option<CropWindow>,
    pub(super) choosing_cover: bool,
    /// The size of a folder's image while it is typed or dragged.
    sizing: Option<(Option<i64>, FitEditor)>,
    /// Transient inline pan/zoom framing on the preview surface.
    reframe: Option<Reframe>,
    /// The height for all images while it is typed or dragged.
    height: Option<u32>,
    running: Option<Running>,
    /// An image that came in for the folders selected in the Folder Builder.
    for_selection: Option<i64>,
}

/// A small picture of an image, for other pages.
pub struct Thumbnail {
    pub id: i64,
    pub name: String,
    /// In pixels.
    pub size: [u32; 2],
    /// Loaded for drawing, once that is done.
    pub texture: Option<egui::TextureHandle>,
    /// Whether the file can't be used.
    pub broken: bool,
}

/// The folders that an image is for, and how each shows it.
pub type Uses = Vec<(Option<i64>, Fit)>;

struct Running {
    job: ImageJob,
    purpose: ImageUse,
    /// Folders that get the image at the same position.
    folders: Vec<Uses>,
    /// The image that each source became, as far as they are done.
    ids: Vec<Option<i64>>,
    added: usize,
    present: usize,
    failed: Vec<Problem>,
    error: Option<LibraryError>,
}

struct DraggedImage(i64);

impl State {
    /// Starts over when another project is open than before.
    fn enter(&mut self, library: &Library) {
        if self.project != library.folder() {
            *self = Self {
                project: library.folder().to_path_buf(),
                running: self.running.take(),
                image: library.image_of(None).map(|image| image.id),
                ..Self::default()
            };
        }
    }

    pub fn selected(&self) -> Option<i64> {
        self.folder
    }

    /// Shows a folder the next time the page is drawn.
    pub fn select(&mut self, library: &Library, folder: Option<i64>) {
        self.enter(library);
        self.folder = folder;
        self.image = library.image_of(folder).map(|image| image.id).or(self.image);
    }

    /// The images of all folders, for the NFO Editor.
    pub fn pictures(&mut self, library: &Library, ctx: &Context) -> Pictures {
        self.enter(library);
        let Some(structure) = library.structure() else { return Pictures::new() };
        let previews = self.previews.get_or_insert_with(|| Previews::new(ctx));
        let files = library.images().iter().map(|image| (key(image), library.image_path(image)));
        previews.update(ctx, files);
        let placed = library.kit_images().into_iter().filter_map(|placed| {
            let (image, cut) = library.placed(placed.folder)?;
            let key = key(image);
            let Shown { uv, size } = Shown::of(&cut, image.info.dimensions());
            let bitmap = bitmap(&placed, &structure.kit_name);
            let texture = previews.get(&key, placed.source, false).cloned();
            let exists = previews.problem(&key).is_none();
            Some((placed.folder, Picture { bitmap, texture, uv, size, exists }))
        });
        placed.collect()
    }

    /// Every image of the project, for the Folder Builder.
    pub fn thumbnails(&mut self, library: &Library, ctx: &Context) -> Vec<Thumbnail> {
        self.enter(library);
        let previews = self.previews.get_or_insert_with(|| Previews::new(ctx));
        let files = library.images().iter().map(|image| (key(image), library.image_path(image)));
        previews.update(ctx, files);
        let thumbnail = |image: &Image| {
            let key = key(image);
            let texture = previews.get(&key, library.image_path(image), false).cloned();
            let broken = previews.problem(&key).is_some();
            let (name, size) = (image.info.name.clone(), image.info.dimensions());
            Thumbnail { id: image.id, name, size, texture, broken }
        };
        library.images().iter().map(thumbnail).collect()
    }

    /// The image that was chosen for the selected folders, once.
    pub fn take_for_selection(&mut self) -> Option<i64> {
        self.for_selection.take()
    }

    /// Draws something with the images of the project, which are read as they
    /// are needed.
    pub(super) fn with_previews(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        draw: impl FnOnce(&mut Self, &mut Previews, &mut Ui),
    ) {
        self.enter(library);
        let mut previews = self.previews.take().unwrap_or_else(|| Previews::new(ui.ctx()));
        let files = library.images().iter().map(|image| (key(image), library.image_path(image)));
        previews.update(ui.ctx(), files);
        draw(self, &mut previews, ui);
        self.previews = Some(previews);
    }

    /// Opens the crop window for the first of these folders with an image. The
    /// result goes to all of them that show the same one.
    pub fn start_crop(&mut self, library: &Library, folders: &[Option<i64>]) {
        self.enter(library);
        let first = folders.iter().find_map(|&folder| Some((folder, library.image_of(folder)?)));
        if let Some((folder, image)) = first {
            let same = |other: &Option<i64>| {
                library.image_of(*other).is_some_and(|other| other.id == image.id)
            };
            let folders = folders.iter().copied().filter(same).collect();
            let editor = editor(library, folder, image);
            self.cropping = Some(CropWindow::new(folders, image.id, editor));
        }
    }

    pub fn choose_cover(&mut self) {
        self.choosing_cover = true;
    }

    /// The windows that any page can open.
    pub fn windows(
        &mut self,
        ui: &mut Ui,
        palette: Palette,
        library: &mut Library,
        actions: &mut Vec<Action>,
    ) {
        self.enter(library);
        if self.cropping.is_none() && !self.choosing_cover {
            return;
        }
        let mut edits = Vec::new();
        self.with_previews(ui, library, |state, previews, ui| {
            state.crop_window(previews, ui, palette, library, &mut edits);
            cover::choose(state, previews, ui, palette, library, &mut edits, actions);
        });
        apply(edits, library, actions);
    }

    fn crop_window(
        &mut self,
        previews: &mut Previews,
        ui: &Ui,
        palette: Palette,
        library: &Library,
        edits: &mut Vec<Edit>,
    ) {
        let Some(window) = &mut self.cropping else { return };
        // The image can be replaced or taken away behind the window.
        let same =
            |folder: Option<i64>| library.image_of(folder).filter(|image| image.id == window.image);
        window.folders.retain(|&folder| same(folder).is_some());
        let Some(image) = window.folders.first().and_then(|&folder| same(folder)) else {
            self.cropping = None;
            return;
        };
        let texture = previews.get(&key(image), library.image_path(image), true);
        match window.show(ui, palette, &image.info.name, texture) {
            Outcome::Open => return,
            Outcome::Cancelled => {}
            Outcome::Done(fit) => {
                edits.extend(window.folders.iter().map(|&folder| Edit::Fit(folder, fit)));
            }
        }
        self.cropping = None;
    }

    pub fn is_importing(&self) -> bool {
        self.running.is_some()
    }

    /// Copies images into the project. Returns why it could not start.
    pub fn import(
        &mut self,
        library: &Library,
        mut sources: Vec<PathBuf>,
        purpose: ImageUse,
        limit: Option<u32>,
        ctx: &Context,
    ) -> Result<(), String> {
        if self.running.is_some() {
            return Err("Images are still being added. Try again when that is done.".to_owned());
        }
        if matches!(purpose, ImageUse::Replace(_)) {
            sources.truncate(1);
        }
        let known = match purpose {
            ImageUse::Replace(_) => Vec::new(),
            _ => library.known_images(),
        };
        let project_folder = library.folder().to_path_buf();
        self.start(ImageRequest { sources, project_folder, known, limit }, purpose, Vec::new(), ctx)
    }

    /// Copies images into the project and gives each to some folders. Returns
    /// why it could not start.
    pub fn assign(
        &mut self,
        library: &Library,
        images: Vec<(PathBuf, Uses)>,
        ctx: &Context,
    ) -> Result<(), String> {
        if self.running.is_some() {
            return Err("Images are still being added. Try again when that is done.".to_owned());
        }
        let (sources, folders) = images.into_iter().unzip();
        let project_folder = library.folder().to_path_buf();
        let known = library.known_images();
        let request = ImageRequest { sources, project_folder, known, limit: None };
        self.start(request, ImageUse::Keep, folders, ctx)
    }

    fn start(
        &mut self,
        request: ImageRequest,
        purpose: ImageUse,
        folders: Vec<Uses>,
        ctx: &Context,
    ) -> Result<(), String> {
        let ctx = ctx.clone();
        let job = ImageJob::start(request, move || ctx.request_repaint())
            .map_err(|error| format!("The images could not be added: {error}."))?;
        self.running = Some(Running {
            job,
            purpose,
            folders,
            ids: Vec::new(),
            added: 0,
            present: 0,
            failed: Vec::new(),
            error: None,
        });
        Ok(())
    }

    /// Stops after the image that is being copied.
    pub fn stop_import(&mut self) {
        if let Some(running) = &mut self.running {
            running.job.stop();
        }
    }

    /// Stores what was copied since the last frame. Returns a report at the end
    /// if there is something to say.
    pub fn poll_import(&mut self, library: &mut Library) -> Option<Report> {
        loop {
            let running = self.running.as_mut()?;
            match running.job.events.try_recv() {
                Ok(event) => running.take(event, library),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        let mut running = self.running.take()?;
        if matches!(running.purpose, ImageUse::Replace(_)) {
            // The new file can have the name of the old one.
            self.previews = None;
        }
        if let Some(image) = running.first() {
            self.image = Some(image);
            if running.purpose == ImageUse::Selection {
                self.for_selection = Some(image);
            }
            if let ImageUse::Folder(folder) = running.purpose
                && let Err(error) = library.set_image(folder, Some(image))
            {
                running.error = Some(error);
            }
        }
        running.report()
    }
}

impl Running {
    fn take(&mut self, event: ImageEvent, library: &mut Library) {
        let at = self.ids.len();
        let id = match (event, self.purpose) {
            (ImageEvent::Copied(info), purpose) => {
                let stored = match purpose {
                    ImageUse::Replace(id) => library.replace_image(id, info).map(|()| id),
                    _ => library.add_image(info),
                };
                let id = stored.map_err(|error| self.error = Some(error)).ok();
                self.added += usize::from(id.is_some());
                id
            }
            (ImageEvent::Known(id), _) => {
                self.present += 1;
                Some(id)
            }
            (ImageEvent::Repeated(first), _) => {
                self.present += 1;
                self.ids.get(first).copied().flatten()
            }
            (ImageEvent::Failed(problem), _) => {
                self.failed.push(problem);
                None
            }
        };
        self.ids.push(id);
        for &(folder, fit) in self.folders.get(at).into_iter().flatten() {
            if id.is_some()
                && let Err(error) =
                    library.set_image(folder, id).and_then(|()| library.set_image_fit(folder, fit))
            {
                self.error = Some(error);
            }
        }
    }

    /// The first image that is in the project now.
    fn first(&self) -> Option<i64> {
        self.ids.iter().flatten().next().copied()
    }

    fn report(self) -> Option<Report> {
        let title = "Image report";
        if let Some(error) = self.error {
            tracing::error!(%error, "images not stored");
            let summary = format!("The images were not saved: {error}.");
            return Some(Report { title, summary, rows: Vec::new() });
        }
        // The page shows the rest by itself.
        let quiet = self.purpose != ImageUse::Keep || self.present == 0 || !self.folders.is_empty();
        if self.failed.is_empty() && quiet {
            return None;
        }
        let mut summary = format!("{} added", format::count(self.added, "image", "images"));
        if self.present > 0 {
            summary.push_str(&format!(", {} already in the project", self.present));
        }
        if let [only] = self.failed.as_slice() {
            summary.push_str(&format!(", 1 could not be used: {}", only.reason));
        } else if !self.failed.is_empty() {
            summary.push_str(&format!(", {} could not be used", self.failed.len()));
        }
        summary.push('.');
        let rows = self.failed.into_iter().map(|problem| ("Not added", problem)).collect();
        Some(Report { title, summary, rows })
    }
}

pub const INSIDE: &str = "FL Studio shows a folder's image all the time. With this, the exported kit \
                          has it on a small row inside, without a name. For every folder and the kit.";

/// A change asked for while drawing, made once nothing borrows the library.
pub(super) enum Edit {
    Set(Option<i64>, Option<i64>),
    Fit(Option<i64>, Fit),
    /// Gives every image this layout, also those that are added later.
    LayoutForAll(ImageLayout),
    /// The layout of images that are added later.
    NewLayout(Option<ImageLayout>),
    Height(Option<u32>),
    Delete(i64),
    /// Whether images show only once a folder is opened.
    Inside(bool),
}

pub(super) fn apply(edits: Vec<Edit>, library: &mut Library, actions: &mut Vec<Action>) {
    for edit in edits {
        let result = match edit {
            Edit::Set(folder, image) => library.set_image(folder, image),
            Edit::Fit(folder, fit) => library.set_image_fit(folder, fit),
            Edit::LayoutForAll(layout) => library.use_layout_everywhere(layout),
            Edit::NewLayout(layout) => library.set_image_layout(layout),
            Edit::Height(height) => library.set_image_height(height),
            Edit::Delete(image) => library.delete_image(image),
            Edit::Inside(inside) => {
                let options = library.export_options().clone();
                library.set_export_options(ExportOptions { images_inside: inside, ..options });
                Ok(())
            }
        };
        if let Err(error) = result {
            tracing::error!(%error, "image change not stored");
            actions.push(Action::Report(explain(&error)));
        }
    }
}

fn editor(library: &Library, folder: Option<i64>, image: &Image) -> FitEditor {
    let size = image.info.dimensions();
    FitEditor::new(library.image_fit(folder), size, library.image_height())
}

pub fn show(state: &mut State, ui: &mut Ui, cx: &mut PageContext<'_>) {
    page_header(ui, cx.palette, Module::ImageManager);
    let Some(library) = cx.library.take() else {
        let text = "The images of a kit are kept in its project.";
        empty_state(ui, cx.palette, "No project is open", text, |ui| {
            if primary_button(ui, cx.palette, "New project…").clicked() {
                cx.actions.push(Action::NewProject);
            }
            if ui.button("Open project…").clicked() {
                cx.actions.push(Action::ChooseProject);
            }
        });
        return;
    };
    state.enter(library);
    let mut edits = Vec::new();
    if let Some(structure) = library.structure() {
        page(state, ui, cx, library, structure, &mut edits);
    } else {
        let text = "Images belong to the folders of a kit, and this one has none.";
        empty_state(ui, cx.palette, "Build the folders first", text, |ui| {
            if primary_button(ui, cx.palette, "Go to the Folder Builder").clicked() {
                cx.actions.push(Action::Navigate(Module::FolderBuilder));
            }
        });
    }
    confirm_delete(state, ui, cx.palette, library, &mut edits);
    apply(edits, library, cx.actions);
}

fn page(
    state: &mut State,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    edits: &mut Vec<Edit>,
) {
    if state.folder.is_some_and(|id| structure.folder(id).is_none()) {
        state.folder = None;
    }
    state.image = state.image.filter(|id| library.image(*id).is_some());
    keys(state, ui, library, edits);
    finish_sizing(state, library, edits);
    finish_reframe(state, ui, library, edits);
    state.with_previews(ui, library, |state, previews, ui| {
        panels(state, previews, ui, cx, library, structure, edits);
    });
}

/// Flushes an inline pan/zoom reframe when the user switches folders, replaces the
/// image, or when the scroll-zoom debounce settles.
fn finish_reframe(state: &mut State, ui: &Ui, library: &Library, edits: &mut Vec<Edit>) {
    let Some(reframe) = &state.reframe else { return };
    let still_same = reframe.folder == state.folder
        && library.image_of(reframe.folder).is_some_and(|image| {
            image.id == reframe.image_id && image.info.dimensions() == reframe.editor.image()
        });
    let due = !reframe.dragging && reframe.commit_at.is_some_and(|when| Instant::now() >= when);
    if !still_same || due {
        if let Some(reframe) = state.reframe.take()
            && reframe.dirty
            && library.image_of(reframe.folder).is_some_and(|image| image.id == reframe.image_id)
        {
            edits.push(Edit::Fit(reframe.folder, reframe.editor.fit()));
        }
    } else if let Some(when) = reframe.commit_at {
        let wait = when.saturating_duration_since(Instant::now());
        ui.ctx().request_repaint_after(wait);
    }
}

/// Stores a size that was typed for a folder which is no longer shown.
fn finish_sizing(state: &mut State, library: &Library, edits: &mut Vec<Edit>) {
    if let Some((folder, sized)) = state.sizing.take_if(|(folder, _)| *folder != state.folder)
        && library.image_of(folder).is_some_and(|image| image.info.dimensions() == sized.image())
    {
        edits.push(Edit::Fit(folder, sized.fit()));
    }
}

fn panels(
    state: &mut State,
    previews: &mut Previews,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    edits: &mut Vec<Edit>,
) {
    let room = ui.available_width();
    let margin = glass::SHEET;
    Panel::left("image_folders")
        .default_size((room * 0.36).clamp(220.0, 360.0))
        .size_range(200.0..=(room * 0.55).max(200.0))
        .show_separator_line(false)
        .frame(Frame::new().inner_margin(margin))
        .show(ui, |ui| {
            glass::behind(ui, cx.palette, margin);
            height_for_all(state, ui, cx.palette, library, edits);
            ui.add_space(6.0);
            ui.spacing_mut().item_spacing.y = 0.0;
            ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let kit = (None, structure.kit_name.as_str(), 0);
                let folders = structure.walk().into_iter();
                let folders = folders.map(|(depth, f)| (Some(f.id), f.name.as_str(), depth + 1));
                for (id, name, depth) in std::iter::once(kit).chain(folders) {
                    let image = library.image_of(id);
                    let row = FolderRow { id, name, depth, image, cut: library.image_cut(id) };
                    folder_row(state, previews, ui, cx, library, &row, edits);
                }
            });
        });
    let gap = Margin { left: 12, ..Margin::ZERO };
    glass::main_sheet(ui, cx.palette, gap, |ui| {
        selected_folder(state, previews, ui, cx, library, structure, edits);
        // The images below need the room more. The crop window has the layouts too.
        if ui.available_height() > ROOM_FOR_LAYOUTS {
            ui.add_space(4.0);
            image_layouts::section(ui, cx.palette, library, state.folder, edits);
            ui.add_space(4.0);
        }
        let mut inside = library.export_options().images_inside;
        let shown = checkbox(ui, &mut inside, "Show images only after opening the folder");
        if shown.on_hover_text(INSIDE).changed() {
            edits.push(Edit::Inside(inside));
        }
        ui.add_space(6.0);
        gallery(state, previews, ui, cx, library, structure, edits);
    });
    if let Some(dragged) = egui::DragAndDrop::payload::<DraggedImage>(ui.ctx())
        && let Some(image) = library.image(dragged.0)
    {
        drag_label(ui, cx.palette, image.info.name.clone());
    }
}

/// The size of images that have none of their own.
fn height_for_all(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    edits: &mut Vec<Edit>,
) {
    let stored = library.image_height();
    let mut limited = stored.is_some();
    ui.horizontal_wrapped(|ui| {
        let hint = "In FL Studio. For images without a size of their own. Smaller ones stay as \
                    they are.";
        let switch = checkbox(ui, &mut limited, "Limit image height").on_hover_text(hint);
        if switch.changed() {
            state.height = None;
            edits.push(Edit::Height(limited.then_some(HEIGHT)));
        }
        if let Some(stored) = stored {
            let mut height = state.height.unwrap_or(stored);
            let value = DragValue::new(&mut height).range(1..=MAX_SIDE).suffix(" px");
            let field = ui.add(value).labelled_by(switch.id).on_hover_text(hint);
            let busy = field.dragged() || field.has_focus();
            state.height = (busy && height != stored).then_some(height);
            if !busy && height != stored {
                edits.push(Edit::Height(Some(height)));
            }
        } else {
            ui.label(RichText::new("no limit").color(palette.muted));
        }
    });
}

/// `Bitmap` in the NFO of a folder, or of the kit, when it goes next to it.
fn bitmap(placed: &KitImage, kit_name: &str) -> String {
    match placed.folder {
        None => placed.bitmap_beside_kit(kit_name),
        Some(_) => placed.bitmap.clone(),
    }
}

pub(super) fn key(image: &Image) -> image_previews::Key {
    (image.id, image.info.file.clone())
}

fn keys(state: &mut State, ui: &Ui, library: &Library, edits: &mut Vec<Edit>) {
    let ctx = ui.ctx();
    if ctx.memory(|memory| memory.top_modal_layer().is_some()) || ctx.text_edit_focused() {
        return;
    }
    // Takes the image from the folder. It stays in the project.
    if library.image_of(state.folder).is_some() && shortcuts::pressed(ctx, Command::Remove) {
        edits.push(Edit::Set(state.folder, None));
    }
}

/// What has to be left below the selected folder.
const ROOM_FOR_LAYOUTS: f32 = 330.0;
const ROW: f32 = 38.0;
const INDENT: f32 = 18.0;

struct FolderRow<'a> {
    id: Option<i64>,
    name: &'a str,
    depth: usize,
    image: Option<&'a Image>,
    cut: Option<Cut>,
}

fn folder_row(
    state: &mut State,
    previews: &mut Previews,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    row: &FolderRow<'_>,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    let selected = state.folder == row.id;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
    let problem = row.image.and_then(|image| previews.problem(&key(image))).map(str::to_owned);
    let below = match (row.image, &problem) {
        (None, _) => "No image".to_owned(),
        (Some(image), None) => image.info.name.clone(),
        (Some(image), Some(_)) => format!("{}, can't be used", image.info.name),
    };
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, selected, format!("{}: {below}", row.name))
    });
    drop_spots::mark(ui, rect, row.id);
    highlight(ui, palette, &response, selected);
    let left = rect.left() + 8.0 + row.depth as f32 * INDENT;
    let slot = Rect::from_min_size(pos2(left, rect.top() + 5.0), vec2(44.0, ROW - 10.0));
    if let Some(image) = row.image {
        let texture = previews.get(&key(image), library.image_path(image), false);
        paint(ui, texture, shown(image, row.cut), slot, problem.is_some().then_some(palette));
    } else {
        ui.painter().rect_stroke(slot, 3.0, Stroke::new(1.0, palette.line), StrokeKind::Inside);
    }
    let text = Rect::from_min_max(pos2(slot.right() + 8.0, rect.top()), rect.max);
    let painter = ui.painter().with_clip_rect(text.intersect(ui.clip_rect()));
    let strong = selected || row.depth == 0;
    painter.text(
        text.left_top() + vec2(0.0, 1.5),
        Align2::LEFT_TOP,
        row.name,
        if strong { theme::strong(14.0) } else { FontId::proportional(14.0) },
        palette.text,
    );
    painter.text(
        text.left_bottom() - vec2(0.0, 1.5),
        Align2::LEFT_BOTTOM,
        &below,
        FontId::proportional(11.5),
        if problem.is_some() { palette.warning } else { palette.muted },
    );

    if response.dnd_hover_payload::<DraggedImage>().is_some() {
        ui.painter().rect_stroke(
            rect,
            glass::ROW_RADIUS,
            Stroke::new(1.5, palette.accent),
            StrokeKind::Inside,
        );
    }
    if egui::DragAndDrop::has_payload_of_type::<DraggedImage>(ui.ctx())
        && let Some(dropped) = response.dnd_release_payload::<DraggedImage>()
    {
        edits.push(Edit::Set(row.id, Some(dropped.0)));
        state.folder = row.id;
        state.image = Some(dropped.0);
    }
    if response.clicked() || response.secondary_clicked() {
        state.folder = row.id;
        state.image = row.image.map(|image| image.id).or(state.image);
    }
    response.context_menu(|ui| {
        if ui.button("Choose a file…").clicked() {
            cx.actions.push(Action::ChooseImages(ImageUse::Folder(row.id)));
            ui.close();
        }
        ui.add_enabled_ui(row.image.is_some(), |ui| {
            if ui.button("Crop and resize…").clicked() {
                state.start_crop(library, &[row.id]);
                ui.close();
            }
            if ui
                .add(
                    Button::new("Remove from folder")
                        .shortcut_text(shortcuts::text(ui.ctx(), Command::Remove)),
                )
                .clicked()
            {
                edits.push(Edit::Set(row.id, None));
                ui.close();
            }
        });
    });
}

fn shown(image: &Image, cut: Option<Cut>) -> Shown {
    let size = image.info.dimensions();
    cut.map_or_else(|| Shown::whole(size), |cut| Shown::of(&cut, size))
}

fn highlight(ui: &Ui, palette: Palette, response: &Response, selected: bool) {
    let rect = response.rect;
    glass::row(ui.painter(), palette, rect, response, selected);
    if selected {
        glass::marker(ui.painter(), palette, rect);
    }
}

/// Draws an image in its slot, or a cross if it can't be used.
pub(super) fn paint(
    ui: &Ui,
    texture: Option<&egui::TextureHandle>,
    shown: Shown,
    slot: Rect,
    broken: Option<Palette>,
) {
    match (broken, texture) {
        (Some(palette), _) => image_previews::paint_broken(ui, slot, palette),
        (None, Some(texture)) => image_previews::paint(ui, texture, shown, slot),
        (None, None) => {}
    }
}

fn place_name(structure: &Structure, folder: Option<i64>) -> String {
    match folder {
        None => structure.kit_name.clone(),
        Some(id) => structure.path(id).join(" / "),
    }
}

fn selected_folder(
    state: &mut State,
    previews: &mut Previews,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    let title = place_name(structure, state.folder);
    ui.add(Label::new(RichText::new(title).font(theme::strong(18.0))).truncate());
    let height = (ui.available_height() * 0.36).clamp(120.0, 260.0);
    let placed = library.kit_image(state.folder);
    let image = library.image_of(state.folder);
    ui.horizontal(|ui| {
        let width = (ui.available_width() * 0.5).min(height * 1.6);
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        drop_spots::mark(ui, rect, state.folder);
        ui.painter().rect_filled(rect, 12.0, palette.rail);
        let problem = image.and_then(|image| previews.problem(&key(image))).map(str::to_owned);
        if let Some(image) = image {
            let path = library.image_path(image);
            let texture = previews.get(&key(image), path, true);
            let interactive = problem.is_none();
            let active_cut = state
                .reframe
                .as_ref()
                .filter(|r| r.folder == state.folder && r.image_id == image.id)
                .map(|r| r.editor.cut())
                .or_else(|| library.image_cut(state.folder));
            let shown_cut = shown(image, active_cut);
            let slot = rect.shrink(8.0);
            let paint_scale =
                (slot.width() / shown_cut.size.x).min(slot.height() / shown_cut.size.y).min(1.0);
            let drawn_rect = Rect::from_center_size(slot.center(), shown_cut.size * paint_scale);

            if texture.is_none() && problem.is_none() {
                let middle = Rect::from_center_size(rect.center(), vec2(24.0, 24.0));
                egui::Spinner::new().paint_at(ui, middle);
            }
            paint(ui, texture, shown_cut, slot, problem.is_some().then_some(palette));

            if interactive {
                reframe_preview(
                    state, ui, palette, library, image, rect, drawn_rect, active_cut, edits,
                );
            }
        } else {
            let font = FontId::proportional(14.0);
            let center = rect.center();
            ui.painter().text(center, Align2::CENTER_CENTER, "No image", font, palette.muted);
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            if let (Some(image), Some(placed)) = (image, &placed) {
                let info = &image.info;
                ui.add(Label::new(RichText::new(&info.name).strong()).truncate());
                let facts = format!(
                    "Original: {} × {} pixels, {}",
                    info.width,
                    info.height,
                    format::size(info.size)
                );
                ui.label(RichText::new(facts).color(palette.muted));
                if let Some(problem) = &problem {
                    let text = format!("This image can't be used: {problem}.");
                    ui.colored_label(palette.warning, text);
                }
                own_size(state, ui, palette, library, image, edits);
                let bitmap = bitmap(placed, &structure.kit_name);
                ui.spacing_mut().item_spacing.y = 1.0;
                for (what, value) in
                    [("File in the kit", &placed.target), ("Bitmap in the NFO", &bitmap)]
                {
                    ui.add_space(5.0);
                    ui.label(RichText::new(what).small().color(palette.muted));
                    ui.add(Label::new(RichText::new(value).monospace()).truncate());
                }
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.y = 6.0;
            } else {
                let text = "Choose a PNG or JPG file, or pick one of the project's images below.";
                ui.label(RichText::new(text).color(palette.muted));
            }
            ui.horizontal_wrapped(|ui| {
                ui.add_enabled_ui(!state.is_importing(), |ui| {
                    if ui.button("Choose a file…").clicked() {
                        cx.actions.push(Action::ChooseImages(ImageUse::Folder(state.folder)));
                    }
                });
                if image.is_some() {
                    if problem.is_none() && ui.button("Crop and resize…").clicked() {
                        state.start_crop(library, &[state.folder]);
                    }
                    let remove = ui.button("Remove from folder");
                    if remove.on_hover_text("The image stays in the project.").clicked() {
                        edits.push(Edit::Set(state.folder, None));
                    }
                }
            });
        });
    });
}

/// Direct-manipulation pan & scroll-to-zoom on the Image Manager preview well,
/// with an uncluttered idle surface and a compact bottom-right hover capsule.
#[allow(clippy::too_many_arguments, reason = "keeps preview framing helper local and readable")]
fn reframe_preview(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    image: &Image,
    rect: Rect,
    drawn_rect: Rect,
    active_cut: Option<Cut>,
    edits: &mut Vec<Edit>,
) {
    let pointer = ui.ctx().pointer_hover_pos();
    let dragging_now = state
        .reframe
        .as_ref()
        .is_some_and(|r| r.folder == state.folder && r.image_id == image.id && r.dragging);
    let well_hovered = dragging_now || pointer.is_some_and(|p| rect.contains(p));

    let current_reframe =
        state.reframe.as_ref().filter(|r| r.folder == state.folder && r.image_id == image.id);
    let probe = if current_reframe.is_none() {
        Some(Reframe::from_library(library, state.folder, image))
    } else {
        None
    };
    let active_ref = current_reframe.or(probe.as_ref()).expect("reframe probe present");
    let zoom_level = active_ref.zoom_level();
    let cropped = active_cut.is_some_and(|cut| cut.crop != Crop::whole(image.info.dimensions()));

    // Compact hover/active bottom-right glass capsule: [-] [1.0× / Reset] [+]
    let capsule_w = 114.0_f32.min((rect.width() - 16.0).max(60.0));
    let capsule_h = 24.0;
    let capsule_rect = Rect::from_min_size(
        pos2(rect.right() - capsule_w - 8.0, rect.bottom() - capsule_h - 8.0),
        vec2(capsule_w, capsule_h),
    );
    let mut capsule_clicked = false;
    if well_hovered && rect.width() >= 130.0 && rect.height() >= 60.0 {
        let mut action: Option<i8> = None;
        let fill = if palette.dark {
            Color32::from_rgba_unmultiplied(18, 22, 30, 215)
        } else {
            Color32::from_rgba_unmultiplied(245, 247, 252, 230)
        };
        ui.painter().rect_filled(capsule_rect, 12.0, fill);
        ui.painter().rect_stroke(
            capsule_rect,
            12.0,
            Stroke::new(1.0, palette.line),
            StrokeKind::Inside,
        );
        let btn_w = 26.0;
        let mid_w = (capsule_w - btn_w * 2.0).max(36.0);
        let minus_r = Rect::from_min_size(capsule_rect.min, vec2(btn_w, capsule_h));
        let mid_r =
            Rect::from_min_size(pos2(minus_r.right(), capsule_rect.top()), vec2(mid_w, capsule_h));
        let plus_r =
            Rect::from_min_size(pos2(mid_r.right(), capsule_rect.top()), vec2(btn_w, capsule_h));

        let draw_cap_btn = |ui: &mut Ui, r: Rect, id_salt: &str, text: &str, tip: &str| -> bool {
            let resp = ui.interact(r, ui.scope_id().with(("reframe_cap", id_salt)), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, tip));
            if resp.hovered() {
                ui.painter().rect_filled(r.shrink(2.0), 9.0, palette.hover);
            }
            ui.painter().text(
                r.center(),
                Align2::CENTER_CENTER,
                text,
                theme::strong(11.5),
                if resp.hovered() { palette.text } else { palette.muted },
            );
            resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked()
        };

        if draw_cap_btn(ui, minus_r, "out", "−", "Zoom out") {
            action = Some(-1);
        }
        let mid_label = if zoom_level > 1.03 {
            format!("{zoom_level:.1}×")
        } else if cropped {
            "Reset".to_owned()
        } else {
            "1.0×".to_owned()
        };
        if draw_cap_btn(ui, mid_r, "reset", &mid_label, "Reset framing") {
            action = Some(0);
        }
        if draw_cap_btn(ui, plus_r, "in", "+", "Zoom in") {
            action = Some(1);
        }
        if let Some(op) = action {
            capsule_clicked = true;
            let mut next = state
                .reframe
                .take()
                .filter(|r| r.folder == state.folder && r.image_id == image.id)
                .unwrap_or_else(|| Reframe::from_library(library, state.folder, image));
            match op {
                -1 => next.set_zoom(next.zoom_level() / 1.25, next.center),
                1 => next.set_zoom(next.zoom_level() * 1.25, next.center),
                _ => next.reset_frame(),
            }
            edits.push(Edit::Fit(state.folder, next.editor.fit()));
            state.reframe = None;
        }
    } else if !well_hovered && zoom_level > 1.03 && rect.width() >= 100.0 {
        let badge =
            Rect::from_min_size(pos2(rect.right() - 44.0, rect.bottom() - 24.0), vec2(36.0, 18.0));
        ui.painter().rect_filled(badge, 9.0, Color32::from_black_alpha(150));
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            format!("{zoom_level:.1}×"),
            FontId::proportional(10.5),
            Color32::from_rgb(0xF5, 0xF5, 0xF7),
        );
    }

    let id = ui.scope_id().with(("image_preview_frame", state.folder, image.id));
    let response = ui.interact(rect, id, Sense::click_and_drag());
    response.widget_info(|| {
        WidgetInfo::labeled(
            Role::Image,
            true,
            format!("Frame for {}. Drag to pan, scroll to zoom", image.info.name),
        )
    });

    if response.double_clicked() && !capsule_clicked {
        state.reframe = None;
        state.start_crop(library, &[state.folder]);
        return;
    }

    let press_in_capsule = ui
        .input(|i| i.pointer.press_origin())
        .is_some_and(|p| well_hovered && capsule_rect.contains(p));

    if response.drag_started() && !capsule_clicked && !press_in_capsule {
        let mut reframe = state
            .reframe
            .take()
            .filter(|r| r.folder == state.folder && r.image_id == image.id)
            .unwrap_or_else(|| Reframe::from_library(library, state.folder, image));
        if reframe.is_whole_image() {
            // Engage a gentle 1.25× framing zoom so dragging a fresh image moves immediately.
            reframe.set_zoom(1.25, reframe.center);
        }
        reframe.dragging = true;
        reframe.commit_at = None;
        state.reframe = Some(reframe);
    }

    if response.dragged()
        && let Some(reframe) = state
            .reframe
            .as_mut()
            .filter(|r| r.folder == state.folder && r.image_id == image.id && r.dragging)
    {
        let delta = response.drag_delta();
        if delta != egui::Vec2::ZERO {
            let cut = reframe.editor.cut();
            let px_x = cut.crop.width.max(1) as f32 / drawn_rect.width().max(1.0);
            let px_y = cut.crop.height.max(1) as f32 / drawn_rect.height().max(1.0);
            // Natural direct manipulation: dragging image down shifts crop window up.
            reframe.pan(-delta.x * px_x, -delta.y * px_y);
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    } else if state
        .reframe
        .as_ref()
        .is_some_and(|r| r.folder == state.folder && r.image_id == image.id && r.dragging)
    {
        if let Some(mut reframe) = state.reframe.take() {
            reframe.dragging = false;
            if reframe.dirty {
                edits.push(Edit::Fit(state.folder, reframe.editor.fit()));
            }
        }
    } else if response.hovered() && !pointer.is_some_and(|p| capsule_rect.contains(p)) {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }

    // Scroll-to-zoom over the preview well, consuming scroll delta so the gallery does not scroll.
    if response.hovered() {
        let scroll_y = ui.input_mut(|i| {
            let delta = i.smooth_scroll_delta.y;
            if delta.abs() > 0.01 {
                i.smooth_scroll_delta.y = 0.0;
            }
            delta
        });
        if scroll_y.abs() > 0.01 {
            let reframe = state
                .reframe
                .get_or_insert_with(|| Reframe::from_library(library, state.folder, image));
            if reframe.folder != state.folder || reframe.image_id != image.id {
                *reframe = Reframe::from_library(library, state.folder, image);
            }
            let cut = reframe.editor.cut();
            let anchor = pointer
                .map(|p| {
                    let fx =
                        ((p.x - drawn_rect.left()) / drawn_rect.width().max(1.0)).clamp(0.0, 1.0);
                    let fy =
                        ((p.y - drawn_rect.top()) / drawn_rect.height().max(1.0)).clamp(0.0, 1.0);
                    [
                        cut.crop.x as f32 + fx * cut.crop.width as f32,
                        cut.crop.y as f32 + fy * cut.crop.height as f32,
                    ]
                })
                .unwrap_or(reframe.center);
            let factor = (1.0 + scroll_y * 0.0025).clamp(0.75, 1.35);
            reframe.set_zoom(reframe.zoom_level() * factor, anchor);
            reframe.commit_at = Some(Instant::now() + SCROLL_COMMIT);
            ui.ctx().request_repaint_after(SCROLL_COMMIT);
        }
    }

    if well_hovered && rect.width() >= 250.0 && rect.height() >= 80.0 {
        let hint_rect =
            Rect::from_min_size(pos2(rect.left() + 8.0, rect.bottom() - 24.0), vec2(142.0, 18.0));
        if hint_rect.right() + 6.0 < capsule_rect.left() {
            ui.painter().rect_filled(hint_rect, 9.0, Color32::from_black_alpha(135));
            ui.painter().text(
                hint_rect.center(),
                Align2::CENTER_CENTER,
                "Drag to pan · Scroll zoom",
                FontId::proportional(10.5),
                Color32::from_rgb(0xE2, 0xE8, 0xF0),
            );
        }
    }
}

/// The size of the selected folder's image in FL Studio. Stored once a change is
/// finished.
fn own_size(
    state: &mut State,
    ui: &mut Ui,
    palette: Palette,
    library: &Library,
    image: &Image,
    edits: &mut Vec<Edit>,
) {
    let stored = editor(library, state.folder, image);
    let sizing = state.sizing.take().map(|(_, sized)| sized);
    let mut sized = sizing.filter(|sized| sized.is_like(&stored)).unwrap_or(stored);
    // A field that is being typed in must not move on to another folder.
    let busy = ui
        .push_id(("size", state.folder), |ui| image_crop::size_fields(ui, palette, &mut sized))
        .inner;
    if busy {
        state.sizing = Some((state.folder, sized));
    } else if sized.fit() != stored.fit() {
        edits.push(Edit::Fit(state.folder, sized.fit()));
    } else if sized != stored {
        // Only the lock was opened, which says nothing about the image yet.
        state.sizing = Some((state.folder, sized));
    }
}

const TILE: egui::Vec2 = vec2(132.0, 128.0);
const GAP: f32 = 8.0;

fn gallery(
    state: &mut State,
    previews: &mut Previews,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    let images = library.images();
    ui.horizontal(|ui| {
        section_title(ui, palette, "Images in this project");
        ui.label(RichText::new(images.len().to_string()).color(palette.muted));
        if state.is_importing() {
            ui.spinner();
            ui.label(RichText::new("Adding images…").color(palette.muted));
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(!state.is_importing(), |ui| {
            if primary_button(ui, palette, "Import images…").clicked() {
                cx.actions.push(Action::ChooseImages(ImageUse::Keep));
            }
            let selected = state.image;
            let current = library.image_of(state.folder).map(|image| image.id);
            ui.add_enabled_ui(selected.is_some() && selected != current, |ui| {
                if ui.button("Use for this folder").on_hover_text("Double-click an image").clicked()
                {
                    edits.push(Edit::Set(state.folder, selected));
                }
            });
            ui.add_enabled_ui(selected.is_some(), |ui| {
                let replace = ui.button("Replace file…");
                if replace.on_hover_text("In every folder that uses it").clicked()
                    && let Some(image) = selected
                {
                    cx.actions.push(Action::ChooseImages(ImageUse::Replace(image)));
                }
                if ui.button("Delete…").clicked() {
                    state.deleting = selected;
                }
            });
        });
    });
    if images.is_empty() {
        let text = "Import PNG or JPG files, or drop them here. They are copied into the project.";
        ui.label(RichText::new(text).color(palette.muted));
        return;
    }
    let columns = (((ui.available_width() - 14.0 + GAP) / (TILE.x + GAP)) as usize).max(1);
    let rows = images.len().div_ceil(columns);
    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
    ScrollArea::vertical().id_salt("gallery").auto_shrink(false).show_rows(
        ui,
        TILE.y,
        rows,
        |ui, rows| {
            for row in rows {
                ui.horizontal(|ui| {
                    for image in images.iter().skip(row * columns).take(columns) {
                        tile(state, previews, ui, cx, library, structure, image, edits);
                    }
                });
            }
        },
    );
}

#[allow(clippy::too_many_arguments, reason = "one place, called once")]
fn tile(
    state: &mut State,
    previews: &mut Previews,
    ui: &mut Ui,
    cx: &mut PageContext<'_>,
    library: &Library,
    structure: &Structure,
    image: &Image,
    edits: &mut Vec<Edit>,
) {
    let palette = cx.palette;
    let selected = state.image == Some(image.id);
    let (rect, response) = ui.allocate_exact_size(TILE, Sense::click_and_drag());
    response.widget_info(|| {
        WidgetInfo::selected(Role::Button, true, selected, format!("Image {}", image.info.name))
    });
    let fill = if response.hovered() || selected { palette.raised } else { palette.hover };
    ui.painter().rect_filled(rect, 12.0, fill);
    if selected || response.has_focus() {
        let stroke = Stroke::new(1.5, palette.accent);
        ui.painter().rect_stroke(rect, 12.0, stroke, StrokeKind::Inside);
    }
    let problem = previews.problem(&key(image)).map(str::to_owned);
    let slot = Rect::from_min_size(rect.min + vec2(8.0, 8.0), vec2(TILE.x - 16.0, 72.0));
    let texture = previews.get(&key(image), library.image_path(image), false);
    let whole = Shown::whole(image.info.dimensions());
    paint(ui, texture, whole, slot, problem.is_some().then_some(palette));

    let folders = library.folders_with(image.id);
    let used = match folders.as_slice() {
        [] => "Not used".to_owned(),
        [only] => place_name(structure, *only),
        many => format!("{} folders", many.len()),
    };
    let text =
        Rect::from_min_max(pos2(slot.left(), slot.bottom() + 6.0), rect.max - vec2(8.0, 4.0));
    // A child, so that the next tile goes beside this one and not beside its text.
    let layout = Layout::top_down(Align::Min);
    let mut label = ui.new_child(UiBuilder::new().max_rect(text).layout(layout));
    label.spacing_mut().item_spacing.y = 0.0;
    let name = RichText::new(&image.info.name).size(12.5);
    label.add(Label::new(name).selectable(false).truncate());
    let color = if problem.is_some() { palette.warning } else { palette.muted };
    let below = if problem.is_some() { "Can't be used" } else { &used };
    let below = RichText::new(below).size(11.5).color(color);
    label.add(Label::new(below).selectable(false).truncate());

    response.dnd_set_drag_payload(DraggedImage(image.id));
    if response.clicked() || response.secondary_clicked() {
        state.image = Some(image.id);
    }
    if response.double_clicked() {
        edits.push(Edit::Set(state.folder, Some(image.id)));
    }
    response.context_menu(|ui| {
        if ui.button(format!("Use for {}", place_name(structure, state.folder))).clicked() {
            edits.push(Edit::Set(state.folder, Some(image.id)));
            ui.close();
        }
        if ui.button("Replace file…").clicked() {
            cx.actions.push(Action::ChooseImages(ImageUse::Replace(image.id)));
            ui.close();
        }
        ui.separator();
        if ui.button("Delete…").clicked() {
            state.deleting = Some(image.id);
            ui.close();
        }
    });
    let mut hint = match folders.as_slice() {
        [] => "No folder uses this image.".to_owned(),
        some => {
            let names: Vec<_> = some.iter().map(|folder| place_name(structure, *folder)).collect();
            format!("Used for {}", names.join(", "))
        }
    };
    if let Some(problem) = problem {
        hint = format!("This image can't be used: {problem}.\n{hint}");
    }
    response.on_hover_text(hint);
}

fn confirm_delete(
    state: &mut State,
    ui: &Ui,
    palette: Palette,
    library: &Library,
    edits: &mut Vec<Edit>,
) {
    let Some(image) = state.deleting.and_then(|id| library.image(id)) else {
        state.deleting = None;
        return;
    };
    let used = library.folders_with(image.id).len();
    let modal = dialog("delete_image", palette).show(ui.ctx(), |ui| {
        ui.set_width(360.0);
        section_title(ui, palette, &format!("Delete “{}”?", image.info.name));
        if used > 0 {
            let folders = format::count(used, "folder", "folders");
            ui.label(format!("{folders} will have no image."));
        }
        ui.label("This deletes the project's copy and can't be undone. Your own file is kept.");
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if primary_button(ui, palette, "Delete image").clicked() {
                edits.push(Edit::Delete(image.id));
                state.deleting = None;
            }
            if ui.button("Cancel").clicked() {
                state.deleting = None;
            }
        });
    });
    if modal.should_close() {
        state.deleting = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::database::models::NewImage;

    #[test]
    fn a_crop_is_for_the_folders_with_the_same_image() {
        let dir = tempfile::tempdir().unwrap();
        let mut library = Library::create(dir.path(), "A", &["Kicks".to_owned()]).unwrap();
        let mut kit = Structure::new("KIT".to_owned());
        let ids = ["A", "B", "C", "D"].map(|name| Some(kit.add(None, name).unwrap()));
        library.set_structure(kit).unwrap();
        let [one, two] = ["1.png", "2.png"].map(|name| {
            let (name, file) = (name.to_owned(), name.to_owned());
            let info = NewImage { name, file, width: 9, height: 9, size: 1, added_at: 0 };
            library.add_image(info).unwrap()
        });
        // The first has none, and the third another one.
        for (folder, image) in [(ids[1], one), (ids[2], two), (ids[3], one)] {
            library.set_image(folder, Some(image)).unwrap();
        }
        let mut state = State::default();
        state.start_crop(&library, &ids[..1]);
        assert!(state.cropping.is_none());
        state.start_crop(&library, &ids);
        let window = state.cropping.unwrap();
        assert_eq!((window.image, window.folders), (one, vec![ids[1], ids[3]]));
    }
}
