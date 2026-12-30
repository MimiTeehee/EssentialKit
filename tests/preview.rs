//! The FL Studio preview in the real application shell: it follows the work on
//! the pages beside it.

use std::{fs, path::Path};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Role, Vec2, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        export_kit::ExportOptions,
        folder_engine::Structure,
        image_fit::Fit,
        library::{CoverRow, Library},
        module::Module,
        nfo_engine::Field,
    },
    database::models::NewImage,
};

type App = Harness<'static, RumbleApp>;

/// Kicks, then Hats with Open inside.
fn project(root: &Path) -> (Library, [i64; 3]) {
    let mut library = Library::create(root, "My Kit", &["Kicks".to_owned()]).unwrap();
    let mut kit = Structure::new("My Kit".to_owned());
    let kicks = kit.add(None, "Kicks").unwrap();
    let hats = kit.add(None, "Hats").unwrap();
    let open = kit.add(Some(hats), "Open").unwrap();
    library.set_structure(kit).unwrap();
    (library, [kicks, hats, open])
}

fn launch(root: &Path, library: Library, page: Module, size: [f32; 2]) -> App {
    // As long as the harness takes by default.
    launch_paced(root, library, page, size, 0.25)
}

/// `step` is how many seconds go by in a frame.
fn launch_paced(root: &Path, library: Library, page: Module, size: [f32; 2], step: f32) -> App {
    let settings =
        Settings { open_project: Some(library.file()), last_page: page, ..Settings::default() };
    drop(library);
    let paths = AppPaths::rooted_at(root.join("data"));
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut harness = Harness::builder().with_size(size).with_step_dt(step).build_ui_state(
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

/// Rows of the preview from top to bottom.
fn rows(app: &App) -> Vec<String> {
    let mut rows: Vec<(f32, String)> = app
        .query_all_by_label_contains("Preview of ")
        .map(|row| {
            let node = row.accesskit_node();
            (row.rect().top(), node.label().or(node.value()).unwrap_or_default())
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows.into_iter().map(|(_, name)| name.trim_start_matches("Preview of ").to_owned()).collect()
}

fn click(app: &mut App, label: &str) {
    app.get_by_role_and_label(Role::Button, label).click();
    app.run_steps(4);
}

fn has(app: &App, text: &str) -> bool {
    app.query_by_label_contains(text).is_some()
}

#[test]
fn it_shows_the_order_of_fl_studio_and_can_keep_yours() {
    let dir = tempfile::tempdir().unwrap();
    let (library, [kicks, hats, _]) = project(dir.path());
    let mut app = launch(dir.path(), library, Module::FolderBuilder, [1280.0, 800.0]);
    // Without numbers it is alphabetical.
    assert_eq!(rows(&app), ["My Kit, open", "Hats, closed", "Kicks"]);
    assert!(has(&app, "in another order than yours"));
    click(&mut app, "Keep my order");
    assert_eq!(rows(&app), ["My Kit, open", "Kicks", "Hats, closed"]);
    assert!(!has(&app, "in another order than yours"));
    let group = |app: &App, id| {
        app.state().library().unwrap().nfo(Some(id)).and_then(|nfo| nfo.number(Field::SortGroup))
    };
    assert_eq!((group(&app, kicks), group(&app, hats)), (Some(2), Some(1)));

    click(&mut app, "Preview of Hats, closed");
    assert_eq!(rows(&app), ["My Kit, open", "Kicks", "Hats, open", "Open"]);
    // The page went to the folder, so its commands act on it.
    app.key_press_modifiers(Modifiers::ALT, Key::ArrowUp);
    app.run_steps(4);
    let order = app.state().library().unwrap().structure().unwrap().folders()[0].name.clone();
    assert_eq!(order, "Hats");
    assert!(has(&app, "in another order than yours"));
    // Without any samples yet, that would be all of them.
    assert!(!has(&app, "not exported"));
}

#[test]
fn it_can_be_hidden_and_stays_hidden() {
    let dir = tempfile::tempdir().unwrap();
    let (library, _) = project(dir.path());
    let mut app = launch(dir.path(), library, Module::FolderBuilder, [1280.0, 800.0]);
    click(&mut app, "Hide");
    assert_eq!(rows(&app), [""; 0]);
    app.key_press_modifiers(Modifiers::COMMAND, Key::Num6);
    app.run_steps(4);
    assert_eq!(app.state().current(), Module::ImageManager);
    assert!(rows(&app).is_empty() && !app.state().settings().preview.open);
    app.key_press_modifiers(Modifiers::COMMAND, Key::P);
    app.run_steps(4);
    assert_eq!(rows(&app).len(), 3);
}

#[test]
fn a_small_window_shows_one_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let (library, _) = project(dir.path());
    let mut app = launch(dir.path(), library, Module::FolderBuilder, [820.0, 540.0]);
    assert!(rows(&app).is_empty());
    assert!(app.query_by_label("New folder…").is_some());
    click(&mut app, "FL Studio preview");
    assert_eq!(rows(&app).len(), 3);
    assert!(app.query_by_label("New folder…").is_none());
    click(&mut app, "Hide");
    assert!(app.query_by_label("New folder…").is_some());
}

/// An image takes its full height below the name, also in a folder inside.
#[test]
fn images_push_the_next_row_down() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, [kicks, _, open]) = project(dir.path());
    let images = library.folder().join("images");
    fs::create_dir_all(&images).unwrap();
    image::RgbImage::from_pixel(120, 70, image::Rgb([200, 90, 40]))
        .save(images.join("a.png"))
        .unwrap();
    let id = library
        .add_image(NewImage {
            name: "a.png".to_owned(),
            file: "a.png".to_owned(),
            width: 120,
            height: 70,
            size: fs::metadata(images.join("a.png")).unwrap().len(),
            added_at: 0,
        })
        .unwrap();
    library.set_image(Some(open), Some(id)).unwrap();
    library.set_nfo(Some(kicks), "HeightOfs=10".into());
    let options = library.export_options().clone();
    library.set_export_options(ExportOptions { images_inside: false, ..options });
    let mut app = launch(dir.path(), library, Module::NfoEditor, [1280.0, 900.0]);
    app.get_by_role_and_label(Role::Button, "Preview of Hats, closed").click();
    app.run_steps(6);
    // The folder with the images is hidden in FL Studio.
    assert_eq!(rows(&app), ["My Kit, open", "Hats, open", "Open", "Kicks"]);
    let height = |name: &str| app.get_by_label(&format!("Preview of {name}")).rect().height();
    assert_eq!(height("Open") - height("Hats, open"), 70.0);
    assert_eq!(height("Kicks") - height("Hats, open"), 10.0);
}

/// By default the image is on a small folder inside, so it shows after a click.
#[test]
fn images_show_once_their_folder_is_open() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, [kicks, ..]) = project(dir.path());
    let images = library.folder().join("images");
    fs::create_dir_all(&images).unwrap();
    image::RgbImage::from_pixel(120, 70, image::Rgb([200, 90, 40]))
        .save(images.join("a.png"))
        .unwrap();
    let (name, file) = ("a.png".to_owned(), "a.png".to_owned());
    let image = NewImage { name, file, width: 120, height: 70, size: 1, added_at: 0 };
    let id = library.add_image(image).unwrap();
    library.set_image(Some(kicks), Some(id)).unwrap();
    let mut app = launch(dir.path(), library, Module::NfoEditor, [1280.0, 900.0]);
    assert!(!rows(&app).iter().any(|row| row == "Cover"));
    app.get_by_role_and_label(Role::Button, "Preview of Kicks, closed").click();
    app.run_steps(6);
    let shown = rows(&app);
    let at = shown.iter().position(|row| row == "Kicks, open").unwrap();
    assert_eq!(shown[at + 1], "Cover");
    let cover = app.get_by_label("Preview of Cover").rect().height();
    assert_eq!(cover - app.get_by_label("Preview of Kicks, open").rect().height(), 70.0);
}

fn drag(app: &mut App, label: &str, by: Vec2) {
    let from = app.get_by_label(label).rect().center();
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    app.event(Event::PointerMoved(from));
    app.event(button(from, true));
    app.run_steps(2);
    for step in 1..=4 {
        app.event(Event::PointerMoved(from + by * (step as f32 / 4.0)));
        app.run_steps(1);
    }
    app.event(button(from + by, false));
    app.run_steps(4);
}

/// The handles are on the image of the selected folder, and the size is stored
/// where the Image Manager keeps it.
#[test]
fn images_are_resized_in_the_preview() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, [kicks, hats, _]) = project(dir.path());
    let images = library.folder().join("images");
    fs::create_dir_all(&images).unwrap();
    image::RgbImage::from_pixel(120, 60, image::Rgb([200, 90, 40]))
        .save(images.join("a.png"))
        .unwrap();
    let (name, file) = ("a.png".to_owned(), "a.png".to_owned());
    let image = NewImage { name, file, width: 120, height: 60, size: 1, added_at: 0 };
    let id = library.add_image(image).unwrap();
    library.set_image(Some(kicks), Some(id)).unwrap();
    library.set_image(Some(hats), Some(id)).unwrap();
    let mut app = launch(dir.path(), library, Module::ImageManager, [1280.0, 900.0]);
    let size =
        |app: &App, folder| app.state().library().unwrap().image_cut(Some(folder)).unwrap().size;
    assert!(!has(&app, "Image size of"));
    click(&mut app, "Preview of Kicks, closed");
    assert!(!has(&app, "Image size of Hats"));

    drag(&mut app, "Image size of Kicks", vec2(60.0, 30.0));
    assert_eq!(size(&app, kicks), [180, 90]);
    let cover = |app: &App| app.get_by_label("Preview of Cover").rect().height();
    assert_eq!(cover(&app), 22.0 + 90.0);
    drag(&mut app, "Image width of Kicks", vec2(-80.0, 15.0));
    assert_eq!(size(&app, kicks), [100, 90]);
    drag(&mut app, "Image height of Kicks", vec2(0.0, -40.0));
    assert_eq!(size(&app, kicks), [100, 50]);
    assert_eq!(size(&app, hats), [120, 60], "only the selected one");
}

#[test]
fn a_double_click_takes_the_automatic_size() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, [kicks, ..]) = project(dir.path());
    let (name, file) = ("a.png".to_owned(), "a.png".to_owned());
    let images = library.folder().join("images");
    fs::create_dir_all(&images).unwrap();
    image::RgbImage::new(120, 60).save(images.join("a.png")).unwrap();
    let image = NewImage { name, file, width: 120, height: 60, size: 1, added_at: 0 };
    let id = library.add_image(image).unwrap();
    library.set_image(Some(kicks), Some(id)).unwrap();
    library.set_image_fit(Some(kicks), Fit { size: Some([90, 90]), crop: None }).unwrap();
    // Faster than two clicks can be apart.
    let mut app =
        launch_paced(dir.path(), library, Module::ImageManager, [1280.0, 900.0], 1.0 / 60.0);
    app.run_steps(30);
    click(&mut app, "Preview of Kicks, closed");
    app.run_steps(30);
    let pos = app.get_by_label("Image size of Kicks").rect().center();
    app.event(Event::PointerMoved(pos));
    for pressed in [true, false, true, false] {
        let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
        app.event(Event::PointerButton { pos, button, pressed, modifiers });
        app.run_steps(1);
    }
    app.run_steps(4);
    assert!(app.state().library().unwrap().image_fit(Some(kicks)).is_default());
}

fn set_image(library: &mut Library, folder: Option<i64>) {
    let images = library.folder().join("images");
    fs::create_dir_all(&images).unwrap();
    image::RgbImage::from_pixel(120, 60, image::Rgb([200, 90, 40]))
        .save(images.join("a.png"))
        .unwrap();
    let (name, file) = ("a.png".to_owned(), "a.png".to_owned());
    let image = NewImage { name, file, width: 120, height: 60, size: 1, added_at: 0 };
    let id = library.add_image(image).unwrap();
    library.set_image(folder, Some(id)).unwrap();
}

/// The kit's image too, on every page that has the preview.
#[test]
fn folders_and_images_are_dragged_above_and_below_each_other() {
    for page in [Module::Kit, Module::FolderBuilder, Module::ImageManager, Module::NfoEditor] {
        let dir = tempfile::tempdir().unwrap();
        let (mut library, [kicks, hats, _]) = project(dir.path());
        set_image(&mut library, None);
        // As in a kit from another program.
        library.set_nfo(Some(hats), "Tip=x\nSortGroup=2".into());
        let row = CoverRow { group: Some(1), ..CoverRow::default() };
        library.set_cover_rows(&[(None, row)]).unwrap();
        let mut app = launch(dir.path(), library, page, [1400.0, 900.0]);
        assert_eq!(rows(&app), ["My Kit, open", "Hats, closed", "Cover", "Kicks"], "{page:?}");

        drag(&mut app, "Preview of Kicks", vec2(0.0, -140.0));
        assert_eq!(rows(&app), ["My Kit, open", "Kicks", "Hats, closed", "Cover"], "{page:?}");
        drag(&mut app, "Preview of Cover", vec2(0.0, -90.0));
        assert_eq!(rows(&app), ["My Kit, open", "Cover", "Kicks", "Hats, closed"], "{page:?}");
        drag(&mut app, "Preview of Kicks", vec2(0.0, 30.0));
        assert_eq!(rows(&app), ["My Kit, open", "Cover", "Hats, closed", "Kicks"], "{page:?}");
        let library = app.state().library().unwrap();
        let order: Vec<i64> =
            library.structure().unwrap().children(None).map(|folder| folder.id).collect();
        assert_eq!(order, [hats, kicks], "the Folder Builder has the same order");
        assert_eq!(library.nfo(Some(hats)).unwrap().text(), "Tip=x\nSortGroup=2\n");
        assert!(!has(&app, "in another order than yours"));
        assert!(has(&app, "has to sort by group"));

        if page != Module::ImageManager {
            app.key_press_modifiers(Modifiers::COMMAND, Key::Z);
            app.run_steps(4);
            assert_eq!(rows(&app), ["My Kit, open", "Cover", "Kicks", "Hats, closed"], "{page:?}");
        }
    }
}

#[test]
fn a_drag_can_be_cancelled_or_have_no_effect() {
    let dir = tempfile::tempdir().unwrap();
    let (mut library, _) = project(dir.path());
    let options = library.export_options().clone();
    library.set_export_options(ExportOptions { nfo: false, ..options });
    let mut app = launch(dir.path(), library, Module::FolderBuilder, [1280.0, 800.0]);
    let before = rows(&app);
    drag(&mut app, "Preview of Kicks", vec2(0.0, -30.0));
    assert_eq!(rows(&app), before, "without NFO files there are no numbers");

    let dir = tempfile::tempdir().unwrap();
    let (library, _) = project(dir.path());
    let mut app = launch(dir.path(), library, Module::FolderBuilder, [1280.0, 800.0]);
    let from = app.get_by_label("Preview of Kicks").rect().center();
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    app.event(Event::PointerMoved(from));
    app.event(button(from, true));
    app.run_steps(2);
    app.event(Event::PointerMoved(from - vec2(0.0, 30.0)));
    app.run_steps(2);
    app.key_press(Key::Escape);
    app.run_steps(2);
    app.event(button(from - vec2(0.0, 30.0), false));
    app.run_steps(4);
    assert_eq!(rows(&app), before);
}

#[test]
fn rows_move_with_the_right_click_menu() {
    let dir = tempfile::tempdir().unwrap();
    let (library, _) = project(dir.path());
    let mut app = launch(dir.path(), library, Module::FolderBuilder, [1280.0, 800.0]);
    app.get_by_label("Preview of Kicks").click_secondary();
    app.run_steps(4);
    click(&mut app, "Move to the top");
    assert_eq!(rows(&app), ["My Kit, open", "Kicks", "Hats, closed"]);
}
