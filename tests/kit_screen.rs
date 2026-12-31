//! Kit Studio in the real application shell: its columns work on one kit, and
//! it writes that kit where FL Studio shows it.

use std::{collections::BTreeMap, fs, path::Path, time::Duration};

use eframe::egui::{Modifiers, Rect, Role};
use egui_kittest::{Harness, kittest::Queryable};
use essentialkit::{
    app::RumbleApp,
    config::{AppPaths, LoadedSettings, Settings},
    core::{
        audio_engine::Output,
        export_kit::ExportOptions,
        folder_engine::Structure,
        importer::{ImportEvent, ImportJob, ImportMode, ImportRequest},
        library::Library,
        module::Module,
        nfo_engine::Field,
    },
    ui::glass,
};

type App = Harness<'static, RumbleApp>;

fn launch(root: &Path, size: [f32; 2], kits: Option<&Path>) -> App {
    let mut library = Library::create(root, "My Kit", &["Kicks".to_owned()]).unwrap();
    let source = root.join("Kick 1.wav");
    fs::copy("tests/fixtures/tone.wav", &source).unwrap();
    let request = ImportRequest {
        sources: vec![source],
        mode: ImportMode::Reference,
        keep_folders: false,
        project_folder: library.folder().to_path_buf(),
        known: library.source_keys(),
    };
    for event in &ImportJob::start(request, || {}).unwrap().events {
        if let ImportEvent::Samples(samples) = event {
            library.add_samples(samples, true).unwrap();
        }
    }
    let mut kit = Structure::new("My Kit".to_owned());
    let folders = ["Kicks", "Hats", "Snares"].map(|name| kit.add(None, name).unwrap());
    kit.place(library.samples().iter().map(|sample| sample.id), Some(folders[0]));
    library.set_structure(kit).unwrap();
    let options = library.export_options().clone();
    library.set_export_options(ExportOptions { empty_folders: true, zip: true, ..options });
    let settings = Settings {
        open_project: Some(library.file()),
        last_page: Module::Kit,
        export_folder: kits.map(Path::to_path_buf),
        ..Settings::default()
    };
    drop(library);
    let paths = AppPaths::rooted_at(root.join("data"));
    let blank = RumbleApp::new(
        &Default::default(),
        AppPaths::rooted_at(root.join("unused")),
        LoadedSettings::default(),
        Output::Silent,
    );
    let mut loaded = Some(LoadedSettings { settings, problem: None });
    let mut app = Harness::builder().with_size(size).build_ui_state(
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
    app.run_steps(6);
    app
}

fn click(app: &mut App, label: &str) {
    app.get_by_role_and_label(Role::Button, label).click();
    app.run_steps(4);
}

fn settle(app: &mut App) {
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(15));
        app.run_steps(1);
    }
}

fn files(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            let inside = files(&path).into_iter();
            found.extend(inside.map(|(path, bytes)| (format!("{name}/{path}"), bytes)));
        } else {
            found.insert(name, fs::read(&path).unwrap());
        }
    }
    found
}

/// The one row of the tree, not of the preview.
fn folder(app: &App, name: &str) -> eframe::egui::Pos2 {
    let rows = app.get_all_by_label_contains(name);
    rows.map(|row| row.rect().center()).min_by(|a, b| a.x.total_cmp(&b.x)).unwrap()
}

fn click_at(app: &mut App, at: eframe::egui::Pos2, modifiers: Modifiers) {
    app.hover_at(at);
    app.run_steps(1);
    for pressed in [true, false] {
        app.event_modifiers(
            eframe::egui::Event::PointerButton {
                pos: at,
                button: eframe::egui::PointerButton::Primary,
                pressed,
                modifiers,
            },
            modifiers,
        );
        app.run_steps(1);
    }
    app.run_steps(4);
}

fn applied(app: &mut App) {
    let button = app.get_all_by_label_contains("Apply").next().unwrap();
    button.click();
    app.run_steps(3);
    settle(app);
}

#[test]
fn a_style_goes_to_the_selection_and_then_to_fl_studio() {
    let dir = tempfile::tempdir().unwrap();
    let kits = dir.path().join("Drumkits");
    fs::create_dir_all(kits.join("My Kit")).unwrap();
    fs::write(kits.join("My Kit/mine.txt"), "mine").unwrap();
    fs::write(kits.join("My Kit/Kicks.nfo"), "Tip=old").unwrap();
    let mut app = launch(dir.path(), [1440.0, 900.0], Some(&kits));

    let (kicks, hats) = (folder(&app, "Kicks"), folder(&app, "Hats"));
    click_at(&mut app, kicks, Modifiers::NONE);
    click_at(&mut app, hats, Modifiers::COMMAND);
    app.get_all_by_label_contains("2 selected").next().unwrap();
    app.get_all_by_label_contains("Red").next().unwrap().click();
    app.run_steps(4);
    let library = app.state().library().unwrap();
    let color = |id| library.nfo(Some(id)).and_then(|nfo| nfo.get(Field::Color)).is_some();
    assert_eq!([color(1), color(2), color(3)], [true, true, false]);

    // The kit is there already, so nothing happens without a question.
    let before = files(&kits);
    applied(&mut app);
    app.get_by_label("“My Kit” is already there");
    click(&mut app, "Cancel");
    settle(&mut app);
    assert_eq!(files(&kits), before);

    applied(&mut app);
    click(&mut app, "Replace 1 file");
    settle(&mut app);
    let after = files(&kits);
    assert_eq!(after["My Kit/mine.txt"], b"mine");
    assert!(String::from_utf8_lossy(&after["My Kit/Kicks.nfo"]).contains("Color="));
    assert!(!after.keys().any(|path| path.ends_with(".zip")), "FL Studio needs the folder");
    let library = app.state().library().unwrap();
    assert!(library.changed_looks().is_empty());
    assert!(library.export_options().zip, "the choice for exports stays");
}

#[test]
fn the_place_is_asked_for_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = launch(dir.path(), [1440.0, 900.0], None);
    applied(&mut app);
    app.get_by_role_and_label(Role::Button, "Choose folder…");
    click(&mut app, "Cancel");
    assert!(app.query_by_role_and_label(Role::Button, "Choose folder…").is_none());
}

#[test]
fn a_small_window_has_two_columns() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = launch(dir.path(), [880.0, 540.0], None);
    app.get_by_label("FOLDERS");
    app.get_by_label("STYLE");
    assert!(app.query_by_label("FL STUDIO PREVIEW").is_none());
    app.get_by_label("FL Studio preview").click();
    app.run_steps(4);
    app.get_by_label("FOLDERS");
    app.get_by_label("FL STUDIO PREVIEW");
    assert!(app.query_by_label("STYLE").is_none());
}

/// Boxes that stand side by side start and end at the same height, and there is
/// the same gap everywhere.
#[test]
fn boxes_line_up_on_every_page() {
    // The test window has a frame of 8 around the app.
    const EDGE: f32 = 20.0;
    let near = |a: f32, b: f32| (a - b).abs() < 0.6;
    for size in [[1440.0, 900.0], [1177.0, 741.0], [880.0, 540.0]] {
        let dir = tempfile::tempdir().unwrap();
        let mut app = launch(dir.path(), size, None);
        for page in Module::ALL {
            app.state_mut().navigate(page);
            settle(&mut app);
            let sheets = glass::sheets(&app.ctx);
            let what = format!("{} at {size:?}: {sheets:#?}", page.title());
            let (sidebar, others) = sheets.split_first().unwrap();
            assert!(near(sidebar.top(), EDGE) && near(sidebar.bottom(), size[1] - EDGE), "{what}");
            // A small window has some boxes on another one, which scrolls.
            let on_another = |sheet: &&Rect| {
                others
                    .iter()
                    .any(|b| b.left() + 1.0 < sheet.left() && sheet.right() + 1.0 < b.right())
            };
            let others: Vec<Rect> = others.iter().filter(|b| !on_another(b)).copied().collect();
            let left = others.iter().map(|sheet| sheet.left()).fold(f32::MAX, f32::min);
            assert!(near(left - sidebar.right(), 12.0), "{what}");
            // These pages scroll as a whole.
            let scrolls = matches!(page, Module::Dashboard | Module::Templates | Module::Settings);
            let right = others.iter().map(|sheet| sheet.right()).fold(0.0, f32::max);
            assert!(near(right, size[0] - EDGE), "{what}");
            if !scrolls {
                let lowest = others.iter().map(|sheet| sheet.bottom()).fold(0.0, f32::max);
                assert!(near(lowest, sidebar.bottom()), "{what}");
            }
            for (at, a) in others.iter().enumerate() {
                for b in &others[at + 1..] {
                    let beside = a.right() <= b.left() || b.right() <= a.left();
                    let level = a.top() < b.bottom() && b.top() < a.bottom();
                    if beside && level {
                        let gap = (b.left() - a.right()).max(a.left() - b.right());
                        // Others can stand between them.
                        assert!(near(gap, 12.0) || gap > 100.0, "gap {gap} on {what}");
                    }
                    if near(a.left(), b.left()) || near(a.right(), b.right()) {
                        let gap = (b.top() - a.bottom()).max(a.top() - b.bottom());
                        assert!(gap < 0.0 || near(gap, 12.0) || gap > 30.0, "gap {gap} on {what}");
                    }
                }
            }
            if matches!(page, Module::FolderBuilder | Module::ImageManager) {
                let top = others[0].top();
                assert!(others.iter().all(|sheet| near(sheet.top(), top)), "{what}");
            }
            if page == Module::Kit {
                assert!(size[0] < 1000.0 || near(others[0].top(), EDGE), "{what}");
                assert!(others.iter().all(|sheet| near(sheet.top(), others[0].top())), "{what}");
                assert!(others.iter().all(|sheet| near(sheet.bottom(), size[1] - EDGE)), "{what}");
            }
        }
    }
}

#[test]
fn heads_of_the_columns_are_level() {
    let dir = tempfile::tempdir().unwrap();
    let app = launch(dir.path(), [1440.0, 900.0], None);
    let titles = ["FOLDERS", "STYLE", "FL STUDIO PREVIEW"];
    let level = titles.map(|title| app.get_by_label(title).rect().center().y);
    assert!(level.iter().all(|y| (y - level[0]).abs() < 0.6), "{level:?}");
}

#[test]
fn clicking_a_sample_in_kit_studio_auditions_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = launch(dir.path(), [1440.0, 900.0], None);
    let sample_id = app.state().library().unwrap().samples()[0].id;
    assert_eq!(app.state().audio().player.sample(), None);

    // Open the Kicks folder inside the FL Studio preview and click the sample row.
    click(&mut app, "Preview of Kicks, closed");
    click(&mut app, "Preview of Kick 1");
    assert_eq!(app.state().audio().player.sample(), Some(sample_id));

    // Shift+Space stops audition playback.
    app.key_press_modifiers(Modifiers::SHIFT, eframe::egui::Key::Space);
    app.run_steps(4);
    assert_eq!(
        app.state().audio().player.status(),
        essentialkit::core::audio_engine::Status::Stopped
    );
}
