//! Images for the folders of a kit: checks and copies them into the project,
//! and works out where they go in the finished kit.
//!
//! FL Studio reads the look of a folder from an NFO file *beside* it, and finds
//! `Bitmap` starting from where that NFO is. So each image goes in an `images`
//! folder next to the folder it belongs to. A reference then never has to go up
//! a level, and still works when a part of the kit is moved.

use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, BufRead, BufReader, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
};

use image::{
    DynamicImage, ImageBuffer, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, Rgba,
    RgbaImage, codecs::jpeg::JpegEncoder, imageops::FilterType, metadata::Orientation,
};
use thiserror::Error;

use super::{
    folder_engine::Structure,
    image_fit::Cut,
    importer::{Problem, now},
};
use crate::{
    database::models::{Image, NewImage},
    utils::filesystem,
};

/// Folder inside a project that holds its images, and the name of the folders
/// for images in a finished kit.
pub const IMAGES_DIR: &str = "images";
/// Name of the kit's own image.
const COVER: &str = "cover";
pub const EXTENSIONS: [&str; 3] = ["png", "jpg", "jpeg"];

/// Artwork for a browser is far below this. Larger files are mistakes.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;

#[derive(Debug, Error)]
pub enum ImageFailure {
    #[error("the file is missing")]
    Missing,
    #[error("only PNG and JPG images can be used")]
    NotSupported,
    #[error("it is larger than {} MB", MAX_BYTES / 1024 / 1024)]
    TooLarge,
    #[error("it is wider or higher than {MAX_SIDE} pixels")]
    TooManyPixels,
    #[error("the image is damaged: {0}")]
    Damaged(String),
    #[error("the file could not be used: {0}")]
    Disk(io::Error),
}

impl From<io::Error> for ImageFailure {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound => Self::Missing,
            _ => Self::Disk(error),
        }
    }
}

impl From<ImageError> for ImageFailure {
    fn from(error: ImageError) -> Self {
        match error {
            ImageError::Limits(_) => Self::TooManyPixels,
            ImageError::IoError(error) if error.kind() != io::ErrorKind::UnexpectedEof => {
                error.into()
            }
            other => Self::Damaged(other.to_string()),
        }
    }
}

type Result<T> = std::result::Result<T, ImageFailure>;

pub fn has_image_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|found| EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(found)))
}

fn open(path: &Path) -> Result<ImageReader<BufReader<File>>> {
    if fs::metadata(path)?.len() > MAX_BYTES {
        return Err(ImageFailure::TooLarge);
    }
    Ok(identify(BufReader::new(File::open(path)?))?.0)
}

/// Goes by the contents, because extensions are often wrong. Returns the right
/// extension too.
fn identify<R: BufRead + Seek>(contents: R) -> Result<(ImageReader<R>, &'static str)> {
    let mut reader = ImageReader::new(contents).with_guessed_format()?;
    let extension = match reader.format() {
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Jpeg) => "jpg",
        _ => return Err(ImageFailure::NotSupported),
    };
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    reader.limits(limits);
    Ok((reader, extension))
}

/// Reads a whole image.
pub fn decode(path: &Path) -> Result<DynamicImage> {
    Ok(open(path)?.decode()?)
}

/// Whether an image is still there and starts like one. Reads only its header.
pub fn check(path: &Path) -> Result<()> {
    dimensions(path).map(|_| ())
}

/// Width and height, from the header alone.
pub fn dimensions(path: &Path) -> Result<[u32; 2]> {
    let (width, height) = open(path)?.into_dimensions()?;
    if width.max(height) > MAX_SIDE {
        Err(ImageFailure::TooManyPixels)
    } else {
        Ok([width, height])
    }
}

/// The finished file for a part of an image, in the format that it has.
pub fn cut(path: &Path, cut: &Cut) -> Result<Vec<u8>> {
    let extension = identify(BufReader::new(File::open(path)?))?.1;
    let image = decode(path)?;
    // The file can have changed since the part was chosen.
    let crop = cut.crop.inside([image.width(), image.height()]);
    let image = image.crop_imm(crop.x, crop.y, crop.width, crop.height);
    encode(&resize(image, cut.size), extension)
}

/// Makes an image exactly this large.
fn resize(image: DynamicImage, [width, height]: [u32; 2]) -> DynamicImage {
    if [image.width(), image.height()] == [width, height] {
        return image;
    }
    if !image.color().has_alpha() {
        return image.resize_exact(width, height, FilterType::Lanczos3);
    }
    // Transparent pixels still have a color, often black. Weighted by how solid
    // they are, they don't leave a dark rim around the artwork.
    const FULL: u32 = u16::MAX as u32;
    let mut pixels = image.into_rgba16();
    for Rgba([red, green, blue, alpha]) in pixels.pixels_mut() {
        for color in [red, green, blue] {
            *color = (u32::from(*color) * u32::from(*alpha) / FULL) as u16;
        }
    }
    let mut pixels: ImageBuffer<Rgba<u16>, Vec<u16>> =
        image::imageops::resize(&pixels, width, height, FilterType::Lanczos3);
    for Rgba([red, green, blue, alpha]) in pixels.pixels_mut() {
        for color in [red, green, blue] {
            let solid = u32::from(*color) * FULL / u32::from(*alpha).max(1);
            *color = solid.min(FULL) as u16;
        }
    }
    DynamicImage::ImageRgba16(pixels).into_rgba8().into()
}

/// An image that has been read and can be stored.
struct Prepared {
    name: String,
    bytes: Vec<u8>,
    width: u32,
    height: u32,
    /// Not the same as the original.
    changed: bool,
}

/// Reads an image, after making sure that all of it can be read. Makes it
/// smaller if a side is longer than `limit`, and puts photos upright, which FL
/// Studio may not do. The original is only read.
fn prepare(source: &Path, limit: Option<u32>) -> Result<Prepared> {
    // Makes sure that it is worth reading as a whole.
    open(source)?;
    // Decoded and copied from the same bytes, in case the file changes.
    let mut bytes = fs::read(source)?;
    let (reader, extension) = identify(io::Cursor::new(&bytes))?;
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder)?;
    let limit = limit.filter(|&limit| decoded.width().max(decoded.height()) > limit);
    if let Some(limit) = limit {
        decoded = decoded.resize(limit, limit, FilterType::Lanczos3);
    }
    let changed = limit.is_some() || orientation != Orientation::NoTransforms;
    if changed {
        // The new file has no note about which side is up.
        decoded.apply_orientation(orientation);
        bytes = encode(&decoded, extension)?;
    }
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    Ok(Prepared {
        name: filesystem::safe_component(&format!("{stem}.{extension}")),
        bytes,
        width: decoded.width(),
        height: decoded.height(),
        changed,
    })
}

fn encode(image: &DynamicImage, extension: &str) -> Result<Vec<u8>> {
    let mut bytes = io::Cursor::new(Vec::new());
    if extension == "jpg" {
        image.write_with_encoder(JpegEncoder::new_with_quality(&mut bytes, 92))?;
    } else {
        image.write_to(&mut bytes, ImageFormat::Png)?;
    }
    Ok(bytes.into_inner())
}

fn store(image: Prepared, project_folder: &Path) -> Result<NewImage> {
    let Prepared { name, bytes, width, height, .. } = image;
    let folder = project_folder.join(IMAGES_DIR);
    fs::create_dir_all(&folder)?;
    let (mut file, stored) = filesystem::create_unique(&folder, &name)?;
    if let Err(error) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        drop(file);
        // Best effort: the first error is the one worth reporting.
        let _ = fs::remove_file(folder.join(&stored));
        return Err(error.into());
    }
    let size = bytes.len() as u64;
    Ok(NewImage { name, file: stored, width, height, size, added_at: now() })
}

/// Copies an image into a project as it is, without a limit to its size.
pub fn copy_whole(source: &Path, project_folder: &Path) -> Result<NewImage> {
    store(prepare(source, None)?, project_folder)
}

/// Stores an image that RUMBLE drew itself. `name` ends in `.png`.
pub fn store_drawn(image: RgbaImage, name: &str, project_folder: &Path) -> Result<NewImage> {
    let (width, height) = image.dimensions();
    let bytes = encode(&DynamicImage::ImageRgba8(image), "png")?;
    let name = filesystem::safe_component(name);
    store(Prepared { name, bytes, width, height, changed: true }, project_folder)
}

/// An image that a project has already.
#[derive(Debug, Clone)]
pub struct KnownImage {
    pub id: i64,
    pub path: PathBuf,
    pub size: u64,
}

#[derive(Debug, Clone)]
pub struct ImageRequest {
    pub sources: Vec<PathBuf>,
    pub project_folder: PathBuf,
    /// Images that are not copied again. Leave empty to copy in any case.
    pub known: Vec<KnownImage>,
    /// Images with a longer side are made smaller. `None` keeps all as they are.
    pub limit: Option<u32>,
}

/// There is one for each source, in the same order.
#[derive(Debug)]
pub enum ImageEvent {
    /// Copied into the project folder, but not stored in the project yet.
    Copied(NewImage),
    /// The project has the same image already.
    Known(i64),
    /// The same image as the source at this position.
    Repeated(usize),
    Failed(Problem),
}

/// Images being copied on a worker thread. The channel closes when it is done.
#[derive(Debug)]
pub struct ImageJob {
    pub events: Receiver<ImageEvent>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl ImageJob {
    /// Starts the worker. `wake` is called whenever there is something to read.
    pub fn start(request: ImageRequest, wake: impl Fn() + Send + 'static) -> io::Result<Self> {
        let (sender, events) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = Arc::clone(&cancel);
        let worker = std::thread::Builder::new().name("images".to_owned()).spawn(move || {
            copy_all(request, &sender, &cancelled, &wake);
            drop(sender);
            wake();
        })?;
        Ok(Self { events, cancel, worker: Some(worker) })
    }

    /// Stops after the current image. Its last events can still be read.
    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            tracing::error!("the image worker panicked");
        }
    }
}

fn copy_all(
    request: ImageRequest,
    sender: &Sender<ImageEvent>,
    cancelled: &AtomicBool,
    wake: &impl Fn(),
) {
    // Position in the list, file and size of what was copied.
    let mut copied: Vec<(usize, PathBuf, u64)> = Vec::new();
    for (index, source) in request.sources.iter().enumerate() {
        if cancelled.load(Ordering::Relaxed) {
            return;
        }
        let is_same = |there: &dyn Fn(&Path, u64) -> bool| {
            let known = request.known.iter().find(|known| there(&known.path, known.size));
            let known = known.map(|known| ImageEvent::Known(known.id));
            known.or_else(|| {
                let (first, ..) = copied.iter().find(|(_, path, size)| there(path, *size))?;
                Some(ImageEvent::Repeated(*first))
            })
        };
        let event = is_same(&|path, size| same(source, path, size)).map_or_else(
            || {
                let image = prepare(source, request.limit)?;
                // The changed version can be there from the last time.
                let there = |path: &Path, size| {
                    image.bytes.len() as u64 == size
                        && fs::read(path).is_ok_and(|there| there == image.bytes)
                };
                match is_same(&there).filter(|_| image.changed) {
                    Some(event) => Ok(event),
                    None => store(image, &request.project_folder).map(ImageEvent::Copied),
                }
            },
            Ok,
        );
        let event = event.unwrap_or_else(|error: ImageFailure| {
            let path = source.display().to_string();
            tracing::warn!(%error, path, "image not imported");
            ImageEvent::Failed(Problem { path, reason: error.to_string() })
        });
        if let ImageEvent::Copied(image) = &event {
            let path = request.project_folder.join(IMAGES_DIR).join(&image.file);
            copied.push((index, path, image.size));
        }
        if sender.send(event).is_err() {
            return;
        }
        wake();
    }
}

/// Whether two files have the same contents. `size` is that of `b`.
pub fn same(a: &Path, b: &Path, size: u64) -> bool {
    fs::metadata(a).is_ok_and(|found| found.len() == size && size <= MAX_BYTES)
        && matches!((fs::read(a), fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// An image where it goes in the finished kit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KitImage {
    /// The folder it is for. `None` is the kit itself.
    pub folder: Option<i64>,
    /// The project's copy of the image.
    pub source: PathBuf,
    /// The part of it to show, when it can't be copied as it is.
    pub cut: Option<Cut>,
    /// Width and height of the file in the kit.
    pub size: [u32; 2],
    /// Where to copy it, starting inside the kit, such as
    /// `Hi-Hats/images/open.png`. Always with `/`.
    pub target: String,
    /// What to write after `Bitmap=`, such as `images/open.png`. It is right for
    /// an NFO beside the folder. The kit's own is right for an NFO inside the
    /// kit; see [`bitmap_beside_kit`](Self::bitmap_beside_kit) for the other.
    pub bitmap: String,
}

impl KitImage {
    /// `Bitmap` of an NFO that is not in the kit folder but next to it.
    pub fn bitmap_beside_kit(&self, kit_name: &str) -> String {
        format!("{kit_name}/{}", self.target)
    }

    /// Whether the file can still be copied and read.
    pub fn check(&self) -> Result<()> {
        check(&self.source)
    }
}

/// Where the image of each folder goes, in the order of the structure with the
/// kit first. `assigned` gives the image of a folder, and what to show of it.
pub fn kit_images<'a>(
    structure: &Structure,
    project_folder: &Path,
    assigned: impl Fn(Option<i64>) -> Option<(&'a Image, Cut)>,
) -> Vec<KitImage> {
    let mut found = Vec::new();
    let mut taken: HashMap<Option<i64>, HashSet<String>> = HashMap::new();
    let folders = structure.walk().into_iter().map(|(_, folder)| Some(folder));
    for folder in std::iter::once(None).chain(folders) {
        let parent = folder.and_then(|folder| folder.parent);
        // Taken also without an image, so that giving one folder an image never
        // changes the file of another.
        let taken = taken.entry(parent).or_default();
        let stem = folder.map_or_else(|| COVER.to_owned(), |folder| file_stem(&folder.name));
        let stem = (1..)
            .map(|n| if n == 1 { stem.clone() } else { format!("{stem} {n}") })
            .find(|candidate| taken.insert(candidate.clone()))
            .unwrap_or(stem);
        let id = folder.map(|folder| folder.id);
        let Some((image, cut)) = assigned(id) else { continue };
        let extension = image.info.extension();
        let bitmap = format!("{IMAGES_DIR}/{stem}.{extension}");
        let mut target: Vec<&str> = parent.map(|id| structure.path(id)).unwrap_or_default();
        target.push(&bitmap);
        found.push(KitImage {
            folder: id,
            source: project_folder.join(IMAGES_DIR).join(&image.info.file),
            cut: Some(cut).filter(|cut| cut.changes(image.info.dimensions())),
            size: cut.size,
            target: target.join("/"),
            bitmap,
        });
    }
    found
}

/// A filename for a folder's image. Only ASCII, because it is written into the
/// NFO, and nobody documents which encoding FL Studio reads those in.
fn file_stem(folder: &str) -> String {
    let plain: String =
        folder.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).collect::<String>();
    let plain = plain.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    let plain = plain.trim_matches(['.', ' ']);
    if plain.is_empty() { "folder".to_owned() } else { filesystem::safe_component(plain) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::image_fit::{Crop, Fit};

    fn picture(path: &Path, format: ImageFormat, shade: u8) {
        image::RgbImage::from_pixel(40, 20, image::Rgb([shade, 0, 0]))
            .save_with_format(path, format)
            .unwrap();
    }

    fn run(request: ImageRequest) -> Vec<ImageEvent> {
        ImageJob::start(request, || {}).unwrap().events.iter().collect()
    }

    #[test]
    fn images_are_checked_and_copied() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let at = |name: &str| dir.path().join(name);
        picture(&at("a.png"), ImageFormat::Png, 1);
        // A JPG with the wrong extension, and in uppercase.
        picture(&at("b.PNG"), ImageFormat::Jpeg, 2);
        fs::copy(at("a.png"), at("again.png")).unwrap();
        fs::write(at("text.png"), "not an image").unwrap();
        fs::write(at("web.png"), b"GIF89a\x01\x00\x01\x00\x00\x00\x00;").unwrap();
        let whole = fs::read(at("a.png")).unwrap();
        fs::write(at("cut.png"), &whole[..whole.len() / 2]).unwrap();
        let names = ["a.png", "b.PNG", "again.png", "text.png", "web.png", "cut.png", "gone.png"];
        let request = ImageRequest {
            sources: names.map(at).to_vec(),
            project_folder: project.clone(),
            known: Vec::new(),
            limit: None,
        };
        let events = run(request);
        let [
            ImageEvent::Copied(a),
            ImageEvent::Copied(b),
            ImageEvent::Repeated(0),
            ImageEvent::Failed(text),
            ImageEvent::Failed(web),
            ImageEvent::Failed(cut),
            ImageEvent::Failed(gone),
        ] = events.as_slice()
        else {
            panic!("{events:?}")
        };
        assert_eq!((a.file.as_str(), a.width, a.height), ("a.png", 40, 20));
        assert_eq!(b.file, "b.jpg", "named after what it is");
        assert_eq!(fs::read(project.join("images/a.png")).unwrap(), whole);
        assert!(text.reason.contains("only PNG and JPG"), "{}", text.reason);
        assert!(web.reason.contains("only PNG and JPG"), "{}", web.reason);
        assert!(cut.reason.contains("damaged"), "{}", cut.reason);
        assert!(gone.reason.contains("missing"), "{}", gone.reason);
        assert_eq!(fs::read_dir(project.join("images")).unwrap().count(), 2, "nothing left behind");

        let known = KnownImage { id: 7, path: project.join("images/a.png"), size: a.size };
        let request = ImageRequest {
            sources: vec![at("again.png")],
            project_folder: project,
            known: vec![known],
            limit: None,
        };
        assert!(matches!(run(request).as_slice(), [ImageEvent::Known(7)]));
    }

    #[test]
    fn large_images_can_be_made_smaller() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        let at = |name: &str| dir.path().join(name);
        picture(&at("a.png"), ImageFormat::Png, 200);
        picture(&at("b.jpg"), ImageFormat::Jpeg, 90);
        let original = fs::read(at("a.png")).unwrap();
        let request = |limit, known| ImageRequest {
            sources: vec![at("a.png"), at("b.jpg")],
            project_folder: project.clone(),
            known,
            limit: Some(limit),
        };
        let events = run(request(10, Vec::new()));
        let [ImageEvent::Copied(a), ImageEvent::Copied(b)] = events.as_slice() else {
            panic!("{events:?}")
        };
        for image in [a, b] {
            assert_eq!((image.width, image.height), (10, 5));
            let path = project.join("images").join(&image.file);
            assert_eq!(fs::metadata(&path).unwrap().len(), image.size);
            let read = decode(&path).unwrap();
            assert_eq!((read.width(), read.height()), (10, 5));
        }
        assert_eq!(fs::read(at("a.png")).unwrap(), original, "the original is never changed");

        // The smaller version is recognized, and small enough stays as it is.
        let path = project.join("images").join(&a.file);
        let events = run(request(10, vec![KnownImage { id: 3, path, size: a.size }]));
        assert!(matches!(events[0], ImageEvent::Known(3)), "{events:?}");
        let events = run(request(40, Vec::new()));
        let ImageEvent::Copied(same) = &events[0] else { panic!("{events:?}") };
        assert_eq!(fs::read(project.join("images").join(&same.file)).unwrap(), original);
    }

    #[test]
    fn a_part_is_cut_out_and_resized() {
        let dir = tempfile::tempdir().unwrap();
        // Red on the right half, and see-through black on the left.
        let badge = image::RgbaImage::from_fn(40, 20, |x, _| {
            if x < 20 { image::Rgba([0, 0, 0, 0]) } else { image::Rgba([250, 0, 0, 255]) }
        });
        let png = dir.path().join("a.png");
        badge.save(&png).unwrap();
        let original = fs::read(&png).unwrap();
        let read = |bytes: &[u8]| image::load_from_memory(bytes).unwrap().into_rgba8();

        let wanted = Cut { crop: Crop { x: 18, y: 5, width: 4, height: 2 }, size: [4, 2] };
        let part = read(&cut(&png, &wanted).unwrap());
        assert_eq!(part.dimensions(), (4, 2));
        assert_eq!(part.get_pixel(1, 0).0[3], 0);
        assert_eq!(part.get_pixel(2, 1).0, [250, 0, 0, 255]);

        let small = read(&cut(&png, &Cut { crop: Crop::whole([40, 20]), size: [9, 7] }).unwrap());
        assert_eq!(small.dimensions(), (9, 7));
        for pixel in small.pixels().filter(|pixel| pixel.0[3] > 20) {
            assert!(pixel.0[0] > 235, "dark rim: {pixel:?}");
        }

        let jpg = dir.path().join("b.png");
        picture(&jpg, ImageFormat::Jpeg, 90);
        let bytes = cut(&jpg, &wanted).unwrap();
        assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::Jpeg);
        assert_eq!(fs::read(&png).unwrap(), original);
    }

    #[test]
    fn photos_are_put_upright() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("phone.jpg");
        picture(&path, ImageFormat::Jpeg, 90);
        // A note that says to turn it by 90 degrees.
        let mut bytes = fs::read(&path).unwrap();
        let mut note = b"\xFF\xE1\x00\x22Exif\0\0MM\0\x2A\0\0\0\x08\0\x01".to_vec();
        note.extend(b"\x01\x12\0\x03\0\0\0\x01\0\x06\0\0\0\0\0\0");
        bytes.splice(2..2, note);
        fs::write(&path, bytes).unwrap();
        let request = ImageRequest {
            sources: vec![path],
            project_folder: dir.path().join("project"),
            known: Vec::new(),
            limit: None,
        };
        let events = run(request);
        let [ImageEvent::Copied(image)] = events.as_slice() else { panic!("{events:?}") };
        assert_eq!((image.width, image.height), (20, 40));
        let copy = decode(&dir.path().join("project/images").join(&image.file)).unwrap();
        assert_eq!((copy.width(), copy.height()), (20, 40));
    }

    #[test]
    fn damage_is_noticed_later() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        assert!(matches!(check(&path), Err(ImageFailure::Missing)));
        picture(&path, ImageFormat::Png, 1);
        check(&path).unwrap();
        fs::write(&path, "").unwrap();
        assert!(matches!(check(&path), Err(ImageFailure::NotSupported)));
    }

    #[test]
    fn each_folder_gets_its_own_place_in_the_kit() {
        let mut kit = Structure::new("KIT".to_owned());
        let hats = kit.add(None, "Hi-Hats").unwrap();
        let open = kit.add(Some(hats), "Open").unwrap();
        let cover = kit.add(None, "Cover").unwrap();
        let accents = kit.add(None, "Été").unwrap();
        let foreign = kit.add(None, "鼓").unwrap();
        let bare = kit.add(None, "Bare").unwrap();
        let info = NewImage {
            name: "x.jpg".into(),
            file: "x (2).jpg".into(),
            width: 1,
            height: 1,
            size: 1,
            added_at: 0,
        };
        let image = Image { id: 1, info };
        let whole = Fit::default().cut(image.info.dimensions(), None);
        let images =
            kit_images(&kit, Path::new("P"), |id| (id != Some(bare)).then_some((&image, whole)));
        let shown: Vec<_> =
            images.iter().map(|i| (i.folder, i.target.as_str(), i.bitmap.as_str())).collect();
        assert_eq!(
            shown,
            [
                (None, "images/cover.jpg", "images/cover.jpg"),
                (Some(hats), "images/hi-hats.jpg", "images/hi-hats.jpg"),
                (Some(open), "Hi-Hats/images/open.jpg", "images/open.jpg"),
                (Some(cover), "images/cover 2.jpg", "images/cover 2.jpg"),
                (Some(accents), "images/t.jpg", "images/t.jpg"),
                (Some(foreign), "images/folder.jpg", "images/folder.jpg"),
            ]
        );
        assert_eq!(images[0].source, Path::new("P").join("images").join("x (2).jpg"));
        assert_eq!(images[0].bitmap_beside_kit("KIT"), "KIT/images/cover.jpg");
    }
}
