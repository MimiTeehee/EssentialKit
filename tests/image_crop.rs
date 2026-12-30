//! Crops, resizes and drops folder images and the kit cover in the real shell,
//! and looks at the files that an export writes.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

use eframe::egui::{
    DroppedFile, Event, Key, Modifiers, PointerButton, Pos2, Rect, Role, Vec2, vec2,
};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        export_engine::{self, Content, ExportWork, Protected, Target},
        export_kit::{self, ExportOptions, Request},
        folder_engine::Structure,
        image_fit::{Crop, Fit},
        image_layout::Layout,
        kit_template::{KitTemplate, Parts},
        library::Library,
        module::Module,
        template_engine::TemplateStore,
    },
    database::models::NewImage,
    ui::ImageUse,
};

type App = Harness<'static, RumbleApp>;

const SIZE: Vec2 = vec2(1280.0, 800.0);

/// A kit with the folders Kicks and Hats, which are 1 and 2.
fn project(root: &Path) -> Library {
    let mut library = Library::create(root, "My Kit", &["Kicks".to_owned()]).unwrap();
    let mut kit = Structure::new("MY KIT".to_owned());
    kit.add(None, "Kicks").unwrap();
    kit.add(None, "Hats").unwrap();
    library.set_structure(kit).unwrap();
    library
}

/// Red on the left half and blue on the right.
fn picture(root: &Path, name: &str, width: u32, height: u32) -> PathBuf {
    let path = root.join(name);
    image::RgbImage::from_fn(width, height, |x, _| {
        if x < width / 2 { image::Rgb([250, 0, 0]) } else { image::Rgb([0, 0, 250]) }
    })
    .save(&path)
    .unwrap();
    path
}

fn stored(library: &mut Library, name: &str, width: u32, height: u32) -> i64 {
    let folder = library.folder().join("images");
    fs::create_dir_all(&folder).unwrap();
    let size = fs::metadata(picture(&folder, name, width, height)).unwrap().len();
    let (name, file) = (name.to_owned(), name.to_owned());
    library.add_image(NewImage { name, file, width, height, size, added_at: 0 }).unwrap()
}

fn launch(root: &Path, library: Library, page: Module) -> App {
    let file = library.file();
    drop(library);
    let settings = Settings { open_project: Some(file), last_page: page, ..Settings::default() };
    let paths = AppPaths::rooted_at(root.join("data"));
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut harness = Harness::builder().with_size(SIZE).build_ui_state(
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
    harness.run_steps(4);
}

fn click(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).click();
    harness.run_steps(4);
}

fn scroll_to(harness: &mut App, label: &str) {
    harness.get_by_role_and_label(Role::Button, label).scroll_to_me();
    harness.run_steps(20);
}

/// Types a number into a field and presses Enter.
fn type_in(harness: &mut App, label: &str, number: &str) {
    // A window is in front of a page that has the same field.
    let fields = harness.get_all_by_role_and_label(Role::SpinButton, label);
    fields.last().unwrap().click();
    harness.run_steps(3);
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.event(Event::Text(number.to_owned()));
    harness.run_steps(2);
    harness.key_press(Key::Enter);
    harness.run_steps(4);
}

fn drag(harness: &mut App, from: Pos2, by: Vec2) {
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
        harness.event(Event::PointerMoved(from + by * (step as f32 / 4.0)));
        harness.run_steps(1);
    }
    harness.event(button(from + by, false));
    harness.run_steps(4);
}

#[derive(Debug)]
struct File(PathBuf);

impl DroppedFile for File {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        fs::read(&self.0).map_err(|error| error.to_string())
    }
}

fn drop_file(harness: &mut App, file: &Path, at: Pos2) {
    harness.event(Event::PointerMoved(at));
    harness.run_steps(2);
    harness.input_mut().dropped_files.push(Arc::new(File(file.to_path_buf())));
    harness.run_steps(2);
}

fn size(harness: &App, folder: Option<i64>) -> [u32; 2] {
    library(harness).kit_image(folder).unwrap().size
}

fn name(harness: &App, folder: Option<i64>) -> Option<&str> {
    library(harness).image_of(folder).map(|image| image.info.name.as_str())
}

#[test]
fn sizes_are_typed_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = project(dir.path());
    let art = stored(&mut project, "art.png", 640, 320);
    let badge = stored(&mut project, "badge.png", 94, 21);
    project.set_image(Some(1), Some(art)).unwrap();
    project.set_image(Some(2), Some(badge)).unwrap();
    let file = project.file();
    let mut harness = launch(dir.path(), project, Module::ImageManager);

    // Large images are made smaller, and small ones left alone.
    assert_eq!((size(&harness, Some(1)), size(&harness, Some(2))), ([320, 160], [94, 21]));
    type_in(&mut harness, "Limit image height", "100");
    assert_eq!((size(&harness, Some(1)), size(&harness, Some(2))), ([200, 100], [94, 21]));

    click(&mut harness, "Kicks: art.png");
    type_in(&mut harness, "Height", "40");
    assert_eq!(size(&harness, Some(1)), [80, 40]);
    harness.get_by_role_and_label(Role::CheckBox, "Lock ratio").click();
    harness.run_steps(4);
    type_in(&mut harness, "Width", "300");
    assert_eq!(size(&harness, Some(1)), [300, 40]);
    // Not carried over to the next folder.
    click(&mut harness, "Hats: badge.png");
    assert_eq!(size(&harness, Some(2)), [94, 21]);
    drop(harness);

    let mut library = Library::open(&file).unwrap();
    assert_eq!(library.image_height(), Some(100));
    assert_eq!(library.kit_image(Some(1)).unwrap().size, [300, 40]);
    // Another image is as high as the one before.
    library.set_image(Some(1), Some(badge)).unwrap();
    assert_eq!(library.kit_image(Some(1)).unwrap().size, [179, 40]);
    library.set_image_height(None).unwrap();
    drop(library);
    assert_eq!(Library::open(&file).unwrap().image_height(), None);
}

#[test]
fn a_crop_is_dragged_and_can_be_taken_back() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = project(dir.path());
    let art = stored(&mut project, "art.png", 400, 200);
    project.set_image(Some(1), Some(art)).unwrap();
    let mut harness = launch(dir.path(), project, Module::ImageManager);
    click(&mut harness, "Kicks: art.png");
    click(&mut harness, "Crop and resize…");
    // The image fills the width, but for a margin of 14.
    let area = harness.get_by_role_and_label(Role::Image, "Crop area").rect();
    let canvas = Rect::from_center_size(area.center(), vec2(432.0, 216.0));
    // Takes away the red half with the handle on the left.
    drag(&mut harness, canvas.left_center(), vec2(216.0, 0.0));
    click(&mut harness, "Cancel");
    assert!(library(&harness).image_fit(Some(1)).is_default());

    click(&mut harness, "Crop and resize…");
    drag(&mut harness, canvas.left_center(), vec2(216.0, 0.0));
    type_in(&mut harness, "Height", "50");
    click(&mut harness, "Done");
    let fit = library(&harness).image_fit(Some(1));
    assert_eq!(fit.crop, Some(Crop { x: 200, y: 0, width: 200, height: 200 }));
    assert_eq!(size(&harness, Some(1)), [50, 50]);

    click(&mut harness, "Crop and resize…");
    click(&mut harness, "Start over");
    click(&mut harness, "Done");
    assert_eq!(size(&harness, Some(1)), [320, 160]);
}

#[test]
fn images_are_dropped_on_folders_and_the_cover() {
    let dir = tempfile::tempdir().unwrap();
    let project = project(dir.path());
    let (badge, art) =
        (picture(dir.path(), "badge.png", 94, 21), picture(dir.path(), "art.jpg", 300, 300));
    let mut harness = launch(dir.path(), project, Module::FolderBuilder);
    // The preview has a row for it, too.
    let mut rows = harness.get_all_by_label_contains("Hats");
    let on_page = |label: Option<String>| label.is_some_and(|label| !label.contains("Preview"));
    let row = rows.find(|row| on_page(row.accesskit_node().label())).unwrap().rect().center();
    drop(rows);
    drop_file(&mut harness, &badge, row);
    wait(&mut harness, "not on the folder", |app| name(app, Some(2)).is_some());
    assert_eq!([name(&harness, None), name(&harness, Some(1))], [None, None]);

    // The cover is there on every page.
    harness.state_mut().navigate(Module::Library);
    harness.run_steps(5);
    let slot = harness.get_by_role_and_label(Role::Button, "Kit cover").rect().center();
    drop_file(&mut harness, &art, slot);
    wait(&mut harness, "not the cover", |app| name(app, None) == Some("art.jpg"));

    // One that the kit uses already.
    click(&mut harness, "Kit cover");
    click(&mut harness, "Cover badge.png");
    assert_eq!(name(&harness, None), Some("badge.png"));
    assert!(harness.query_by_label("Choose a cover").is_none());
    click(&mut harness, "Remove cover");
    assert_eq!(name(&harness, None), None);
    assert_eq!(library(&harness).images().len(), 2);

    // Next to the folders, it is added without one.
    let ctx = harness.ctx.clone();
    harness.state_mut().add_images(vec![art, badge], ImageUse::Folder(Some(1)), &ctx);
    wait(&mut harness, "not the first one", |app| name(app, Some(1)) == Some("art.jpg"));
    assert_eq!(library(&harness).images().len(), 2);
}

#[test]
fn the_export_writes_the_finished_images() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = project(dir.path());
    let art = stored(&mut library, "art.png", 640, 320);
    let badge = stored(&mut library, "badge.png", 94, 21);
    for (folder, image) in [(None, art), (Some(1), art), (Some(2), badge)] {
        library.set_image(folder, Some(image)).unwrap();
    }
    let blue = Crop { x: 320, y: 0, width: 320, height: 320 };
    library.set_image_fit(Some(1), Fit { size: Some([30, 60]), crop: Some(blue) }).unwrap();
    let original = fs::read(library.folder().join("images/art.png")).unwrap();

    let options = ExportOptions { empty_folders: true, ..ExportOptions::default() };
    let request =
        Request { library: &library, options: &options, folders: None, naming: None, nfo: None };
    let mut plan = export_engine::plan(&export_kit::build(&request).unwrap());
    // This kit is about its images.
    plan.findings.retain(|finding| !finding.text.contains("no samples"));
    let cut = plan.entries.iter().filter(|entry| matches!(entry.content, Content::CutImage(..)));
    assert_eq!(cut.count(), 2, "the badge is copied as it is");
    let destination = dir.path().join("out");
    for (folder, zip) in [(true, true), (false, true)] {
        let _ = fs::remove_dir_all(&destination);
        let work = ExportWork {
            plan: plan.clone(),
            target: Target { destination: destination.clone(), folder, zip },
            protected: Protected {
                project_folder: library.folder().to_path_buf(),
                ..Protected::default()
            },
            into_existing: false,
            replace: Vec::new(),
            remove: Vec::new(),
        };
        export_engine::run(&work, &AtomicBool::new(false), |_, _, _| {}).unwrap();
        let file = fs::File::open(destination.join("MY KIT.zip")).unwrap();
        let mut zip = zip::ZipArchive::new(file).unwrap();
        for (name, size) in [("cover", [320, 160]), ("kicks", [30, 60]), ("hats", [94, 21])] {
            let path = format!("MY KIT/images/{name}.png");
            let mut bytes = Vec::new();
            std::io::copy(&mut zip.by_name(&path).unwrap(), &mut bytes).unwrap();
            let image = image::load_from_memory(&bytes).unwrap().into_rgb8();
            assert_eq!([image.width(), image.height()], size, "{name}");
            if name == "kicks" {
                assert!(image.pixels().all(|pixel| pixel.0 == [0, 0, 250]));
            }
            if folder {
                assert_eq!(fs::read(destination.join(&path)).unwrap(), bytes);
            }
        }
    }
    assert_eq!(fs::read(library.folder().join("images/art.png")).unwrap(), original);
}

#[test]
fn templates_keep_the_look_of_an_image() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = project(dir.path());
    let art = stored(&mut library, "art.png", 640, 320);
    library.set_image(None, Some(art)).unwrap();
    library.set_image(Some(1), Some(art)).unwrap();
    let crop = Some(Crop { x: 0, y: 0, width: 64, height: 64 });
    library.set_image_fit(Some(1), Fit { size: Some([32, 32]), crop }).unwrap();
    let store: TemplateStore<KitTemplate> = TemplateStore::kits(&dir.path().join("templates"));
    store.save("One", &library, Parts::of_project(&library)).unwrap();
    let looks = store.load("One").unwrap().looks;
    assert_eq!(looks[0].fit, Fit { size: Some([320, 160]), crop: None });
    assert_eq!(looks[1].fit, Fit { size: Some([32, 32]), crop });
}

#[test]
fn a_layout_is_chosen_in_the_nfo_editor() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = project(dir.path());
    let art = stored(&mut project, "art.png", 900, 900);
    let tall = stored(&mut project, "tall.png", 400, 800);
    let file = project.file();
    let mut harness = launch(dir.path(), project, Module::NfoEditor);
    // Without an image, it is for the ones to come. The kit is selected first.
    click(&mut harness, "Layout Square");
    assert_eq!(library(&harness).image_layout(), Some(Layout::Square));
    click(&mut harness, "Layout Square");
    assert_eq!(library(&harness).image_layout(), None);
    click(&mut harness, "Layout Banner");
    drop(harness);

    let mut project = Library::open(&file).unwrap();
    project.set_image(None, Some(art)).unwrap();
    project.set_image(Some(1), Some(art)).unwrap();
    let crop = Some(Crop { x: 0, y: 300, width: 900, height: 300 });
    assert_eq!(project.image_fit(Some(1)), Fit { size: Some([300, 100]), crop });
    // Another image gets the same layout, in its own shape.
    project.set_image(Some(1), Some(tall)).unwrap();
    let crop = Some(Crop { x: 0, y: 334, width: 400, height: 133 });
    assert_eq!(project.image_fit(Some(1)), Fit { size: Some([300, 100]), crop });
    // One that was there before keeps the automatic size.
    project.set_image_layout(None).unwrap();
    project.set_image(Some(2), Some(tall)).unwrap();
    assert!(project.image_fit(Some(2)).is_default());

    let mut harness = launch(dir.path(), project, Module::NfoEditor);
    scroll_to(&mut harness, "Layout Badge");
    click(&mut harness, "Layout Badge");
    assert_eq!(size(&harness, None), [80, 80]);
    assert_eq!(size(&harness, Some(1)), [300, 100]);
    scroll_to(&mut harness, "Use Badge for all 3 images");
    click(&mut harness, "Use Badge for all 3 images");
    for folder in [None, Some(1), Some(2)] {
        assert_eq!(size(&harness, folder), [80, 80], "{folder:?}");
    }
    assert_eq!(library(&harness).image_layout(), Some(Layout::Badge));
    assert!(harness.query_by_label_contains("Use Badge for").is_none());
    scroll_to(&mut harness, "Automatic size for new images");
    click(&mut harness, "Automatic size for new images");
    drop(harness);
    let project = Library::open(&file).unwrap();
    assert_eq!(project.image_layout(), None);
    assert_eq!(project.kit_image(Some(2)).unwrap().size, [80, 80]);
}

#[test]
fn a_layout_shows_the_part_that_is_dragged_to() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = project(dir.path());
    let art = stored(&mut project, "art.png", 1200, 900);
    project.set_image(Some(1), Some(art)).unwrap();
    let mut harness = launch(dir.path(), project, Module::ImageManager);
    click(&mut harness, "Kicks: art.png");
    click(&mut harness, "Crop and resize…");
    let area = harness.get_by_role_and_label(Role::Image, "Crop area").rect();
    // The page behind the window has the same tiles.
    harness.get_all_by_role_and_label(Role::Button, "Layout Banner").last().unwrap().click();
    harness.run_steps(4);
    drag(&mut harness, area.center(), vec2(0.0, -400.0));
    click(&mut harness, "Done");
    let crop = Some(Crop { x: 0, y: 0, width: 1200, height: 400 });
    assert_eq!(library(&harness).image_fit(Some(1)), Fit { size: Some([300, 100]), crop });
}

#[test]
fn gradient_bars_have_no_layout() {
    let dir = tempfile::tempdir().unwrap();
    let mut project = project(dir.path());
    let art = stored(&mut project, "art.png", 600, 600);
    let bar = stored(&mut project, "gradient FF0000 0000FF.png", 160, 18);
    project.set_image(Some(1), Some(art)).unwrap();
    project.use_layout_everywhere(Layout::Banner).unwrap();
    project.set_image(Some(2), Some(bar)).unwrap();
    project.use_layout_everywhere(Layout::Square).unwrap();
    assert_eq!(project.kit_image(Some(1)).unwrap().size, [200, 200]);
    assert_eq!(project.kit_image(Some(2)).unwrap().size, [160, 18]);
}
