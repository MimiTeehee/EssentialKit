//! Imports real audio from disk into real projects.

use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use essentialkit::{
    core::{
        importer::{ImportEvent, ImportJob, ImportMode, ImportReport, ImportRequest},
        library::{Library, LibraryError},
        query::{Query, SortBy},
    },
    database::{StoreError, models::AudioFormat},
};
use zip::{ZipWriter, write::SimpleFileOptions};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn place(path: &Path, fixture_name: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::copy(fixture(fixture_name), path).unwrap();
}

fn new_library(parent: &Path) -> Library {
    let names = essentialkit::config::Settings::default().default_categories;
    Library::create(parent, "Test Project", &names).unwrap()
}

fn import(
    library: &mut Library,
    sources: &[&Path],
    mode: ImportMode,
    keep_folders: bool,
) -> ImportReport {
    let request = ImportRequest {
        sources: sources.iter().map(|path| path.to_path_buf()).collect(),
        mode,
        keep_folders,
        project_folder: library.folder().to_path_buf(),
        known: library.source_keys(),
    };
    let job = ImportJob::start(request, || {}).unwrap();
    let mut report = None;
    for event in &job.events {
        match event {
            ImportEvent::Samples(samples) => {
                library.add_samples(samples, true).unwrap();
            }
            ImportEvent::Finished(finished) => report = Some(finished),
            _ => {}
        }
    }
    report.expect("the import did not finish")
}

fn category_of(library: &Library, name: &str) -> String {
    let sample = library.samples().iter().find(|sample| sample.info.name == name).unwrap();
    library.category(sample.category).unwrap().name.clone()
}

/// Every file under `root` with its contents, to prove nothing changed.
fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files: Vec<_> = walkdir::WalkDir::new(root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| (entry.path().to_path_buf(), fs::read(entry.path()).unwrap()))
        .collect();
    files.sort();
    files
}

#[test]
fn every_format_is_read_with_its_duration() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = new_library(dir.path());
    let paths = ["tone.wav", "tone.mp3", "tone.flac", "tone.ogg", "tone.aiff"].map(fixture);
    let sources: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    let report = import(&mut library, &sources, ImportMode::Reference, true);
    assert_eq!(report.imported, 5, "{report:?}");
    let formats: HashSet<_> = library.samples().iter().map(|sample| sample.info.format).collect();
    assert_eq!(formats, AudioFormat::ALL.into_iter().collect());
    for sample in library.samples() {
        let duration = sample.info.duration_ms.unwrap();
        // MP3 pads to whole frames.
        assert!((490..=620).contains(&duration), "{}: {duration} ms", sample.info.name);
        assert_eq!(sample.info.size, fs::metadata(fixture(&sample.info.name)).unwrap().len());
    }
}

#[test]
fn a_messy_folder_is_imported_without_touching_it() {
    let dir = tempfile::tempdir().unwrap();
    let kit = dir.path().join("Messy Kit");
    place(&kit.join("Kicks/Kick 1.wav"), "tone.wav");
    place(&kit.join("Drums/Deep/Diddy Clap Amazing.WAV"), "tone.wav");
    place(&kit.join("Snares/01.flac"), "tone.flac");
    place(&kit.join("Untitled.mp3"), "tone.mp3");
    fs::write(kit.join("Kicks/broken.wav"), "this is not audio").unwrap();
    fs::write(kit.join("Kicks/empty.wav"), "").unwrap();
    fs::write(kit.join("readme.txt"), "hello").unwrap();
    fs::write(kit.join("._Kick 1.wav"), "junk").unwrap();
    let before = snapshot(&kit);

    let mut library = new_library(dir.path());
    let report = import(&mut library, &[&kit], ImportMode::Reference, true);
    assert_eq!(report.imported, 4, "{report:?}");
    assert_eq!(report.failed.len(), 2, "{report:?}");
    assert_eq!(report.unsupported.len(), 1, "{report:?}");
    assert_eq!(category_of(&library, "Kick 1.wav"), "Kicks");
    assert_eq!(category_of(&library, "Diddy Clap Amazing.WAV"), "Claps");
    assert_eq!(category_of(&library, "01.flac"), "Snares");
    assert_eq!(category_of(&library, "Untitled.mp3"), "Other");
    let clap = library.samples().iter().find(|s| s.info.name.starts_with("Diddy")).unwrap();
    assert_eq!(clap.info.folder, "Messy Kit/Drums/Deep");
    assert_eq!(library.path_of(clap), kit.join("Drums/Deep/Diddy Clap Amazing.WAV"));
    assert!(!library.samples_dir().exists(), "reference mode copies nothing");

    // Again, plus one file by itself: all known.
    let again = import(&mut library, &[&kit, &kit.join("Untitled.mp3")], ImportMode::Copy, true);
    assert_eq!((again.imported, again.already_present), (0, 5), "{again:?}");
    assert_eq!(library.samples().len(), 4);
    assert_eq!(snapshot(&kit), before);
}

#[test]
fn copies_keep_or_flatten_folders_and_never_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let kit = dir.path().join("Kit");
    place(&kit.join("A/Kick.wav"), "tone.wav");
    place(&kit.join("B/Kick.wav"), "tone.wav");
    let before = snapshot(&kit);

    let mut kept = Library::create(dir.path(), "Kept", &[]).unwrap();
    import(&mut kept, &[&kit], ImportMode::Copy, true);
    assert!(kept.folder().join("samples/Kit/A/Kick.wav").is_file());
    assert!(kept.folder().join("samples/Kit/B/Kick.wav").is_file());

    let mut flat = Library::create(dir.path(), "Flat", &[]).unwrap();
    import(&mut flat, &[&kit], ImportMode::Copy, false);
    assert!(flat.folder().join("samples/Kick.wav").is_file());
    assert!(flat.folder().join("samples/Kick (2).wav").is_file());
    for sample in flat.samples() {
        assert_eq!(sample.info.folder, "");
        assert_eq!(fs::read(flat.path_of(sample)).unwrap(), fs::read(fixture("tone.wav")).unwrap());
    }
    assert_eq!(snapshot(&kit), before);
}

#[test]
fn zips_are_unpacked_into_the_project_and_nowhere_else() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("Trap Kit.zip");
    let audio = fs::read(fixture("tone.wav")).unwrap();
    let mut writer = ZipWriter::new(fs::File::create(&archive).unwrap());
    for (name, contents) in [
        ("Trap Kit/Claps/Clap 1.wav", audio.as_slice()),
        ("Trap Kit/Claps/Clap 1.nfo", b"Color=$1047EE"),
        ("Trap Kit/bad.wav", b"not audio"),
        ("../../escaped.wav", audio.as_slice()),
        ("__MACOSX/Trap Kit/Claps/._Clap 1.wav", b"junk"),
    ] {
        writer.start_file(name, SimpleFileOptions::default()).unwrap();
        writer.write_all(contents).unwrap();
    }
    writer.finish().unwrap();
    let before = fs::read(&archive).unwrap();

    let mut library = new_library(&dir.path().join("deep/projects"));
    // ZIPs are unpacked even in reference mode.
    let report = import(&mut library, &[&archive], ImportMode::Reference, true);
    assert_eq!(report.imported, 1, "{report:?}");
    assert_eq!((report.unsupported.len(), report.failed.len()), (1, 2), "{report:?}");
    let sample = &library.samples()[0];
    assert_eq!(sample.info.folder, "Trap Kit/Claps");
    assert_eq!(category_of(&library, "Clap 1.wav"), "Claps");
    let managed = library.folder().join("samples/Trap Kit/Claps/Clap 1.wav");
    assert_eq!(library.path_of(sample), managed);
    assert_eq!(snapshot(&library.samples_dir()).len(), 1, "the bad file was cleaned up");
    assert!(
        walkdir::WalkDir::new(dir.path())
            .into_iter()
            .all(|entry| entry.unwrap().file_name() != "escaped.wav")
    );
    assert_eq!(fs::read(&archive).unwrap(), before);

    let again = import(&mut library, &[&archive], ImportMode::Copy, false);
    assert_eq!((again.imported, again.already_present), (0, 1), "{again:?}");
}

#[test]
fn cancelling_keeps_what_was_already_imported() {
    let dir = tempfile::tempdir().unwrap();
    let kit = dir.path().join("Kit");
    for number in 0..400 {
        place(&kit.join(format!("Kick {number}.wav")), "tone.wav");
    }
    let mut library = new_library(dir.path());
    let request = ImportRequest {
        sources: vec![kit],
        mode: ImportMode::Copy,
        keep_folders: true,
        project_folder: library.folder().to_path_buf(),
        known: HashSet::new(),
    };
    let mut job = ImportJob::start(request, || {}).unwrap();
    let mut report = None;
    while report.is_none() {
        match job.events.recv().unwrap() {
            ImportEvent::Samples(samples) => {
                library.add_samples(samples, true).unwrap();
                job.cancel();
            }
            ImportEvent::Finished(finished) => report = Some(finished),
            _ => {}
        }
    }
    job.join();
    let report = report.unwrap();
    assert!(report.cancelled);
    assert!(report.imported > 0 && report.imported < 400, "{}", report.imported);
    assert_eq!(library.samples().len(), report.imported);
    assert_eq!(snapshot(&library.samples_dir()).len(), report.imported);
}

#[test]
fn a_project_survives_closing_and_moving() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = new_library(&dir.path().join("before"));
    let first = fixture("tone.wav");
    import(&mut library, &[&first, &fixture("tone.ogg")], ImportMode::Copy, true);
    let bass = library.add_category("Reese Bass").unwrap();
    let id = library.samples()[0].id;
    library.move_samples(&HashSet::from([id]), bass).unwrap();
    let (samples, categories) = (library.samples().to_vec(), library.categories().to_vec());

    assert!(
        matches!(Library::open(&library.file()), Err(LibraryError::Store(StoreError::InUse))),
        "a second window must not open the same project"
    );
    drop(library);

    fs::rename(dir.path().join("before"), dir.path().join("after")).unwrap();
    let reopened = Library::open(&dir.path().join("after/Test Project/project.rumble")).unwrap();
    assert_eq!(reopened.samples(), samples);
    assert_eq!(reopened.categories(), categories);
    assert!(reopened.samples().iter().all(|sample| reopened.path_of(sample).is_file()));
}

#[test]
fn other_files_are_not_opened_as_projects() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("project.rumble");
    fs::write(&text, "just some text that is not a database at all, honestly").unwrap();
    assert!(matches!(Library::open(&text), Err(LibraryError::Store(StoreError::NotAProject))));
    assert!(matches!(
        Library::open(&dir.path().join("gone.rumble")),
        Err(LibraryError::Missing(_))
    ));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "nothing was created");
    new_library(dir.path());
    assert!(matches!(
        Library::create(dir.path(), "Test Project", &[]),
        Err(LibraryError::FolderExists(_))
    ));
    assert!(matches!(
        Library::create(dir.path(), "a/b", &[]),
        Err(LibraryError::BadProjectName(_))
    ));
}

#[test]
fn categories_can_be_managed() {
    let dir = tempfile::tempdir().unwrap();
    let mut library = new_library(dir.path());
    let kick = dir.path().join("Kick.wav");
    place(&kick, "tone.wav");
    import(&mut library, &[&kick], ImportMode::Reference, true);
    let ids = HashSet::from([library.samples()[0].id]);
    assert!(library.samples()[0].suggested);

    let sub = library.add_category(" Subs ").unwrap();
    assert_eq!(library.category(sub).unwrap().name, "Subs");
    assert!(matches!(library.add_category("SUBS"), Err(LibraryError::CategoryExists(_))));
    assert!(matches!(library.add_category("  "), Err(LibraryError::EmptyName)));
    library.rename_category(sub, "SUBS").unwrap();

    library.move_samples(&ids, sub).unwrap();
    assert_eq!((library.samples()[0].category, library.samples()[0].suggested), (sub, false));
    assert_eq!(library.suggest_categories(&ids).unwrap(), 1);
    assert_eq!(category_of(&library, "Kick.wav"), "Kicks");

    let kicks = library.samples()[0].category;
    library.delete_category(kicks).unwrap();
    assert_eq!(category_of(&library, "Kick.wav"), "Other");
    let other = library.fallback();
    assert!(matches!(library.delete_category(other), Err(LibraryError::KeepsUncategorized(_))));

    library.remove_samples(&ids).unwrap();
    assert!(library.samples().is_empty());
    assert!(kick.is_file(), "removing never deletes audio");
}

#[test]
fn the_library_can_be_searched_and_sorted() {
    let dir = tempfile::tempdir().unwrap();
    let kit = dir.path().join("Kit");
    place(&kit.join("Hard/Clap 10.wav"), "tone.wav");
    place(&kit.join("Hard/Clap 2.flac"), "tone.flac");
    place(&kit.join("Soft/Kick 1.mp3"), "tone.mp3");
    let mut library = new_library(dir.path());
    import(&mut library, &[&kit], ImportMode::Reference, true);
    let names = |query: Query| -> Vec<&str> {
        query.run(&library).into_iter().map(|i| library.samples()[i].info.name.as_str()).collect()
    };
    assert_eq!(names(Query::default()), ["Clap 2.flac", "Clap 10.wav", "Kick 1.mp3"]);
    assert_eq!(
        names(Query { descending: true, ..Query::default() }),
        ["Kick 1.mp3", "Clap 10.wav", "Clap 2.flac"]
    );
    assert_eq!(names(Query { text: "hard 10".into(), ..Query::default() }), ["Clap 10.wav"]);
    assert_eq!(names(Query { text: "SOFT".into(), ..Query::default() }), ["Kick 1.mp3"]);
    assert_eq!(
        names(Query { format: Some(AudioFormat::Flac), ..Query::default() }),
        ["Clap 2.flac"]
    );
    let claps = library.categories().iter().find(|c| c.name == "Claps").unwrap().id;
    assert_eq!(names(Query { category: Some(claps), ..Query::default() }).len(), 2);
    // Kicks come before Claps in the category list.
    let by_category = names(Query { sort: SortBy::Category, ..Query::default() });
    assert_eq!(by_category, ["Kick 1.mp3", "Clap 2.flac", "Clap 10.wav"]);
    let by_size = names(Query { sort: SortBy::Size, descending: true, ..Query::default() });
    assert_eq!(by_size[0], "Clap 10.wav");
}
