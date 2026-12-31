//! Gives folders images in the real application shell, and checks what is
//! stored and what an export would be told.

use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{audio_engine::Output, folder_engine::Structure, library::Library, module::Module},
    ui::ImageUse,
};

type App = Harness<'static, RumbleApp>;

/// A kit with Kicks, Hats and, inside Hats, Open. Ids are 1 to 3.
fn project(root: &Path) -> PathBuf {
    let mut library = Library::create(root, "My Kit", &["Kicks".to_owned()]).unwrap();
    let mut kit = Structure::new("MY KIT".to_owned());
    kit.add(None, "Kicks").unwrap();
    let hats = kit.add(None, "Hats").unwrap();
    kit.add(Some(hats), "Open").unwrap();
    library.set_structure(kit).unwrap();
    library.file()
}

fn picture(root: &Path, name: &str, shade: u8) -> PathBuf {
    let path = root.join(name);
    image::RgbImage::from_pixel(64, 32, image::Rgb([shade, 90, 200])).save(&path).unwrap();
    path
}

fn launch(root: &Path, file: PathBuf) -> App {
    let settings = Settings {
        open_project: Some(file),
        last_page: Module::ImageManager,
        ..Settings::default()
    };
    let paths = AppPaths::rooted_at(root.join("data"));
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut harness = Harness::builder().with_size([1280.0, 800.0]).build_ui_state(
        move |ui, app: &mut RumbleApp| {
            if let Some(loaded) = loaded.take() {
                *app = RumbleApp::new(ui.ctx(), paths.clone(), loaded, Output::Silent);
                ui.ctx().request_discard("fonts installed");
                return;
            }
            app.draw(ui);
        },
        blank,
    );
    harness.run_steps(5);
    harness
}

fn library(harness: &App) -> &Library {
    harness.state().library().expect("no project is open")
}

fn wait(harness: &mut App, what: &str, done: impl Fn(&App) -> bool) {
    let since = Instant::now();
    while !done(harness) {
        assert!(since.elapsed() < Duration::from_secs(10), "{what}");
        std::thread::sleep(Duration::from_millis(10));
        harness.run_steps(1);
    }
    harness.run_steps(3);
}

/// What the system's file window does once files are picked.
fn add(harness: &mut App, files: &[&PathBuf], purpose: ImageUse) {
    let ctx = harness.ctx.clone();
    let files = files.iter().map(|file| (*file).clone()).collect();
    let before = library(harness).revision();
    harness.state_mut().add_images(files, purpose, &ctx);
    wait(harness, "images were not added", |app| library(app).revision() != before);
    // The page follows a frame later.
    harness.run_steps(3);
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(4);
}

fn drag(harness: &mut App, from: &str, to: &str) {
    let from = harness.get_by_role_and_label(Role::Button, from).rect().center();
    let to = harness.get_by_role_and_label(Role::Button, to).rect().center();
    let button = |pos: Pos2, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(from));
    harness.event(button(from, true));
    harness.run_steps(2);
    for step in 1..=4 {
        harness.event(Event::PointerMoved(from + (to - from) * (step as f32 / 4.0)));
        harness.run_steps(1);
    }
    harness.event(button(to, false));
    harness.run_steps(4);
}

/// Name of the image of each folder: the kit, Kicks, Hats and Open.
fn assigned(library: &Library) -> [Option<&str>; 4] {
    [None, Some(1), Some(2), Some(3)]
        .map(|folder| library.image_of(folder).map(|image| image.info.name.as_str()))
}

fn copies(library: &Library) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(library.folder().join("images"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn folders_get_images_that_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path());
    let blue = picture(dir.path(), "blue.png", 1);
    let red = picture(dir.path(), "red.jpg", 250);
    let mut harness = launch(dir.path(), file.clone());

    // For the selected folder, straight from a file.
    click(&mut harness, "Kicks: No image");
    add(&mut harness, &[&blue], ImageUse::Folder(Some(1)));
    assert_eq!(assigned(library(&harness)), [None, Some("blue.png"), None, None]);

    // Into the project first, then by button and by dragging. The same image
    // is not copied twice.
    add(&mut harness, &[&blue, &red], ImageUse::Keep);
    assert_eq!(library(&harness).images().len(), 2);
    let tile = |name| harness.get_by_role_and_label(Role::Button, name).rect();
    let (first, second) = (tile("Image blue.png"), tile("Image red.jpg"));
    assert!(first.right() < second.left(), "tiles overlap: {first:?} {second:?}");
    click(&mut harness, "MY KIT: No image");
    click(&mut harness, "Image red.jpg");
    click(&mut harness, "Use for this folder");
    drag(&mut harness, "Image red.jpg", "Open: No image");
    let expected = [Some("red.jpg"), Some("blue.png"), None, Some("red.jpg")];
    assert_eq!(assigned(library(&harness)), expected);
    harness.get_by_role_and_label(Role::Button, "Open: red.jpg");

    let kit: Vec<_> = library(&harness)
        .kit_images()
        .into_iter()
        .map(|image| {
            image.check().unwrap();
            (image.folder, image.target, image.bitmap)
        })
        .collect();
    let place = |folder, target: &str, bitmap: &str| (folder, target.to_owned(), bitmap.to_owned());
    assert_eq!(
        kit,
        [
            place(None, "images/cover.jpg", "images/cover.jpg"),
            place(Some(1), "images/kicks.png", "images/kicks.png"),
            place(Some(3), "Hats/images/open.jpg", "images/open.jpg"),
        ]
    );
    drop(harness);

    let mut library = Library::open(&file).unwrap();
    assert_eq!(assigned(&library), expected);
    // A deleted folder that is brought back still has its image.
    let before = library.structure().unwrap().clone();
    let mut without = before.clone();
    without.remove(2);
    library.set_structure(without).unwrap();
    assert_eq!(library.kit_images().len(), 2);
    library.set_structure(before).unwrap();
    drop(library);
    assert_eq!(Library::open(&file).unwrap().kit_images().len(), 3);
}

#[test]
fn images_are_replaced_removed_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path());
    let blue = picture(dir.path(), "blue.png", 1);
    let red = picture(dir.path(), "red.jpg", 250);
    let mut harness = launch(dir.path(), file);
    add(&mut harness, &[&blue], ImageUse::Folder(Some(1)));
    let id = library(&harness).images()[0].id;
    click(&mut harness, "Hats: No image");
    click(&mut harness, "Use for this folder");

    // In every folder that has it.
    add(&mut harness, &[&red], ImageUse::Replace(id));
    assert_eq!(assigned(library(&harness)), [None, Some("red.jpg"), Some("red.jpg"), None]);
    assert_eq!(copies(library(&harness)), ["red.jpg"]);

    harness.key_press(Key::Delete);
    harness.run_steps(3);
    assert_eq!(assigned(library(&harness)), [None, Some("red.jpg"), None, None]);
    assert_eq!(library(&harness).images().len(), 1, "it stays in the project");

    click(&mut harness, "Delete…");
    click(&mut harness, "Cancel");
    assert_eq!(library(&harness).images().len(), 1);
    click(&mut harness, "Delete…");
    click(&mut harness, "Delete image");
    assert!(library(&harness).images().is_empty());
    assert_eq!(assigned(library(&harness)), [None; 4]);
    assert!(copies(library(&harness)).is_empty());
    assert!(blue.exists() && red.exists(), "originals are never touched");
}

#[test]
fn missing_and_bad_files_are_pointed_out() {
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path());
    let blue = picture(dir.path(), "blue.png", 1);
    let mut harness = launch(dir.path(), file);
    add(&mut harness, &[&blue], ImageUse::Folder(Some(1)));
    harness.get_by_role_and_label(Role::Button, "Kicks: blue.png");

    let copy = library(&harness).kit_image(Some(1)).unwrap().source;
    fs::remove_file(&copy).unwrap();
    let broken = "Kicks: blue.png, can't be used";
    wait(&mut harness, "nobody noticed", |app| {
        app.query_by_role_and_label(Role::Button, broken).is_some()
    });
    assert!(library(&harness).kit_image(Some(1)).unwrap().check().is_err());
    // Choosing the same file again puts it right.
    let id = library(&harness).images()[0].id;
    add(&mut harness, &[&blue], ImageUse::Replace(id));
    harness.get_by_role_and_label(Role::Button, "Kicks: blue.png");
    library(&harness).kit_image(Some(1)).unwrap().check().unwrap();

    let text = dir.path().join("notes.png");
    fs::write(&text, "not an image").unwrap();
    let ctx = harness.ctx.clone();
    harness.state_mut().add_images(vec![text], ImageUse::Folder(Some(2)), &ctx);
    let message = "0 images added, 1 could not be used: only PNG and JPG images can be used.";
    wait(&mut harness, "no message", |app| app.query_by_label(message).is_some());
    assert_eq!(assigned(library(&harness)), [None, Some("blue.png"), None, None]);
}

#[test]
fn dragging_preview_reframes_image_inline() {
    let dir = tempfile::tempdir().unwrap();
    let file = project(dir.path());
    let tall = dir.path().join("tall.png");
    image::RgbImage::from_pixel(600, 500, image::Rgb([40, 120, 220])).save(&tall).unwrap();
    let mut harness = launch(dir.path(), file);

    click(&mut harness, "Kicks: No image");
    add(&mut harness, &[&tall], ImageUse::Folder(Some(1)));
    // Wait until the preview texture is loaded so the interactive well is drawn.
    wait(&mut harness, "preview did not become ready", |app| {
        app.query_by_label_contains("Frame for tall.png").is_some()
    });

    // Pick Slim (300×50) so a horizontal slice is framed vertically.
    click(&mut harness, "Layout Slim");
    let before_crop = library(&harness).image_cut(Some(1)).unwrap().crop;
    assert_eq!(before_crop.width, 600);
    assert_eq!(before_crop.height, 100);
    assert!(before_crop.y > 0);

    // Drag downward directly inside the Image Manager preview box to pan the image down
    // (moving the crop window upward toward y = 0) without opening the Crop modal.
    let preview_rect = harness.get_by_label_contains("Frame for tall.png").rect();
    let from = preview_rect.center();
    let to = from + eframe::egui::vec2(0.0, 24.0);
    let button = |pos: Pos2, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    harness.event(Event::PointerMoved(from));
    harness.event(button(from, true));
    harness.run_steps(2);
    for step in 1..=4 {
        harness.event(Event::PointerMoved(from + (to - from) * (step as f32 / 4.0)));
        harness.run_steps(1);
    }
    harness.event(button(to, false));
    harness.run_steps(4);

    let after_crop = library(&harness).image_cut(Some(1)).unwrap().crop;
    assert!(
        after_crop.y < before_crop.y,
        "expected downward drag to pull upper part of image into frame: before={before_crop:?} after={after_crop:?}"
    );
    assert_eq!(after_crop.size(), before_crop.size(), "panning must preserve layout crop size");
    assert!(
        harness.query_by_label("Crop & Resize").is_none(),
        "inline pan should not open the Crop & Resize modal"
    );
}
