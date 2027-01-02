//! Textures of images, read on a thread so that large files never stall the
//! page. The same thread looks now and then whether the files are still fine.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, Instant},
};

use egui::{
    Color32, ColorImage, Context, Rect, Stroke, StrokeKind, TextureFilter, TextureHandle,
    TextureOptions, Ui, Vec2, pos2, vec2,
};

use super::theme::Palette;
use crate::core::{image_engine, image_fit::Cut};

/// Longest side in pixels of a thumbnail and of the large preview.
const THUMBNAIL: u32 = 256;
const LARGE: u32 = 1024;
const MAX_THUMBNAILS: usize = 64;
const CHECK_EVERY: Duration = Duration::from_secs(2);

/// The part of a texture to draw, and the size of the finished image.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    pub uv: Rect,
    pub size: Vec2,
}

impl Shown {
    pub const FULL: Rect = Rect { min: pos2(0.0, 0.0), max: pos2(1.0, 1.0) };

    pub fn whole([width, height]: [u32; 2]) -> Self {
        Self { uv: Self::FULL, size: vec2(width as f32, height as f32) }
    }

    pub fn of(cut: &Cut, image: [u32; 2]) -> Self {
        let [width, height] = image.map(|side| side.max(1) as f32);
        let crop = cut.crop;
        let min = pos2(crop.x as f32 / width, crop.y as f32 / height);
        let size = vec2(crop.width as f32 / width, crop.height as f32 / height);
        Self { uv: Rect::from_min_size(min, size), ..Self::whole(cut.size) }
    }
}

/// Draws an image as large as fits. Small artwork is shown at its own size, not
/// blown up.
pub fn paint(ui: &Ui, texture: &TextureHandle, shown: Shown, slot: Rect) {
    let Shown { uv, size } = shown;
    let scale = (slot.width() / size.x).min(slot.height() / size.y).min(1.0);
    let rect = Rect::from_center_size(slot.center(), size * scale);
    ui.painter().image(texture.id(), rect, uv, Color32::WHITE);
}

/// A cross in place of an image that can't be read.
pub fn paint_broken(ui: &Ui, slot: Rect, palette: Palette) {
    let stroke = Stroke::new(1.5, palette.warning);
    ui.painter().rect_stroke(slot, 3.0, stroke, StrokeKind::Inside);
    let cross = Rect::from_center_size(slot.center(), vec2(10.0, 10.0));
    ui.painter().line_segment([cross.left_top(), cross.right_bottom()], stroke);
    ui.painter().line_segment([cross.right_top(), cross.left_bottom()], stroke);
}

/// An image and the file it had when it was asked for.
pub type Key = (i64, String);

enum Request {
    Read { key: Key, path: PathBuf, large: bool },
    Check(Vec<(Key, PathBuf)>),
}

enum Answer {
    Read { key: Key, large: bool, image: Result<ColorImage, String> },
    Checked(HashMap<Key, String>),
}

enum Preview {
    Reading,
    Ready(TextureHandle),
    Failed(String),
}

/// Belongs to one project. Dropping it ends the thread.
pub struct Previews {
    requests: Sender<Request>,
    answers: Receiver<Answer>,
    /// Bounded LRU thumbnail cache (`MAX_THUMBNAILS`).
    thumbnails: HashMap<Key, (Preview, u64)>,
    thumb_clock: u64,
    /// With the pass that last drew them. Only those on the screen are kept,
    /// because large textures take a lot of memory.
    large: HashMap<Key, (Preview, u64)>,
    pass: u64,
    /// What the last check found.
    problems: HashMap<Key, String>,
    /// When the last check was asked for, and whether it has been answered.
    checked: Option<(Instant, bool)>,
}

impl Previews {
    pub fn new(ctx: &Context) -> Self {
        let (requests, todo) = channel();
        let (done, answers) = channel();
        let ctx = ctx.clone();
        let worker = move || {
            for request in todo {
                if done.send(answer(request)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        };
        let spawned = std::thread::Builder::new().name("image previews".to_owned()).spawn(worker);
        if let Err(error) = spawned {
            tracing::error!(%error, "images can't be previewed");
        }
        Self {
            requests,
            answers,
            thumbnails: HashMap::new(),
            thumb_clock: 0,
            large: HashMap::new(),
            pass: 0,
            problems: HashMap::new(),
            checked: None,
        }
    }

    /// Takes in what is ready, and checks the files again when it is time.
    pub fn update(&mut self, ctx: &Context, images: impl Iterator<Item = (Key, PathBuf)>) {
        while let Ok(answer) = self.answers.try_recv() {
            match answer {
                Answer::Checked(problems) => {
                    // A file that is back has to be read again.
                    let old = std::mem::replace(&mut self.problems, problems);
                    let is_back =
                        |key: &Key| old.contains_key(key) && !self.problems.contains_key(key);
                    self.thumbnails.retain(|key, _| !is_back(key));
                    self.large.retain(|key, _| !is_back(key));
                    if let Some((_, answered)) = &mut self.checked {
                        *answered = true;
                    }
                }
                Answer::Read { key, large, image } => {
                    let preview = match image {
                        Ok(image) => Preview::Ready(texture(ctx, &key, image)),
                        Err(reason) => Preview::Failed(reason),
                    };
                    if !large {
                        self.thumb_clock = self.thumb_clock.wrapping_add(1);
                        self.thumbnails.insert(key, (preview, self.thumb_clock));
                        self.evict_thumbnails();
                    } else if let Some((slot, _)) = self.large.get_mut(&key) {
                        *slot = preview;
                    }
                }
            }
        }
        self.pass = ctx.cumulative_pass_nr();
        self.large.retain(|_, (_, drawn)| *drawn + 3 >= self.pass);
        let due =
            self.checked.is_none_or(|(asked, answered)| answered && asked.elapsed() >= CHECK_EVERY);
        if due {
            let images: Vec<_> = images.collect();
            let known = |key: &Key| images.iter().any(|(image, _)| image == key);
            self.thumbnails.retain(|key, _| known(key));
            let _ = self.requests.send(Request::Check(images));
            self.checked = Some((Instant::now(), false));
        }
    }

    fn evict_thumbnails(&mut self) {
        while self.thumbnails.len() > MAX_THUMBNAILS {
            let Some(oldest) = self
                .thumbnails
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            self.thumbnails.remove(&oldest);
        }
    }

    /// What is wrong with the file, as far as is known.
    pub fn problem(&self, key: &Key) -> Option<&str> {
        let large = self.large.get(key).map(|(preview, _)| preview);
        let preview = self
            .thumbnails
            .get(key)
            .map(|(preview, _)| preview)
            .into_iter()
            .chain(large)
            .find(|preview| matches!(preview, Preview::Failed(_)));
        match (self.problems.get(key), preview) {
            (Some(problem), _) | (None, Some(Preview::Failed(problem))) => Some(problem),
            _ => None,
        }
    }

    /// The texture, once it has been read. Asks for it the first time.
    pub fn get(&mut self, key: &Key, path: PathBuf, large: bool) -> Option<&TextureHandle> {
        let missing =
            if large { !self.large.contains_key(key) } else { !self.thumbnails.contains_key(key) };
        if missing {
            let _ = self.requests.send(Request::Read { key: key.clone(), path, large });
            if large {
                self.large.insert(key.clone(), (Preview::Reading, self.pass));
            } else {
                self.thumb_clock = self.thumb_clock.wrapping_add(1);
                self.thumbnails.insert(key.clone(), (Preview::Reading, self.thumb_clock));
                self.evict_thumbnails();
            }
        }
        let preview = if large {
            self.large.get_mut(key).map(|(preview, drawn)| {
                *drawn = self.pass;
                &*preview
            })
        } else {
            self.thumb_clock = self.thumb_clock.wrapping_add(1);
            let tick = self.thumb_clock;
            self.thumbnails.get_mut(key).map(|(preview, used)| {
                *used = tick;
                &*preview
            })
        };
        match preview {
            Some(Preview::Ready(texture)) => Some(texture),
            _ => None,
        }
    }
}

fn answer(request: Request) -> Answer {
    match request {
        Request::Check(images) => Answer::Checked(
            images
                .into_iter()
                .filter_map(|(key, path)| {
                    let error = image_engine::check(&path).err()?;
                    Some((key, error.to_string()))
                })
                .collect(),
        ),
        Request::Read { key, path, large } => {
            let image = image_engine::decode(&path).map_err(|error| error.to_string());
            let side = if large { LARGE } else { THUMBNAIL };
            let image = image.map(|image| {
                let image = if image.width().max(image.height()) > side {
                    image.thumbnail(side, side)
                } else {
                    image
                };
                let pixels = image.into_rgba8();
                let size = [pixels.width() as usize, pixels.height() as usize];
                ColorImage::from_rgba_unmultiplied(size, pixels.as_raw())
            });
            Answer::Read { key, large, image }
        }
    }
}

fn texture(ctx: &Context, key: &Key, image: ColorImage) -> TextureHandle {
    let options =
        TextureOptions { mipmap_mode: Some(TextureFilter::Linear), ..TextureOptions::LINEAR };
    ctx.load_texture(&key.1, image, options)
}
