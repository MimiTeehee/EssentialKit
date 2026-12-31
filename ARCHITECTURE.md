# Architecture

The crate is a library (`src/lib.rs`) with a thin binary (`src/main.rs`), so
integration tests can use the engines and the shell without opening a window.

    src/
      main.rs       window options, startup, shutdown
      app.rs        shell: owns state, routes actions, saves settings
      logging.rs    rotating local log file
      config/       settings (TOML), shortcuts and file locations
      core/         logic with no GUI dependency
        module.rs       the modules, their titles and summaries (`FL PROJECTS` + `KIT MAKER`)
        backup.rs       cancellable ZIP backup & restore for projects, drumkits, and settings
        flp_parser.rs   hardened read-only binary FL Studio (.flp) parser (Summary + Full MIDI/playlist)
        flp_resolver.rs read-only FL Studio Registry discovery & moved-sample resolver (flags ambiguity)
        flp_analyzer.rs cancellable multi-folder .flp usage ranking, date filter, and EDM/Trap style
        flp_sounds.rs   picks the sound of each plugin in a preview from its name or its notes
        flp_voices.rs   the voices of the preview synth: piano, lead, strings, drumkit and more
        flp_synth.rs    synth + sample-locked resolved WAV playback engine (`FlpPlayer`)
        flp_organizer.rs hierarchy inference, 3-stage recording detector, safe mover & persistent undo journal
        flp_manager.rs  finds projects of any DAW, and keeps phase, notes, to-dos and deadline of each
        daw_files.rs    which program a project file belongs to, and its tempo, key and version (see docs/daw-formats.md)
        library.rs      an open project: samples and categories (images in library/)
        importer.rs     finds, checks and copies audio on a worker thread
        audio_file.rs   duration, validity and decoding of one audio file
        audio_trim.rs   the WAV of a part of a sample, and its fades
        library/trims.rs    how much of each sample the kit gets
        audio_engine.rs playback, on a thread that owns the output device
        waveform.rs     waveforms: made on worker threads, cached on disk
        duplicates.rs   finds samples that sound the same, on worker threads
        browser.rs      what FL Studio's browser lists for a kit, in its order
        arrange.rs      the order inside a folder, and the numbers that keep it
        categorizer.rs  category suggestions from filenames
        query.rs        search, filters and sorting
        words.rs        splits filenames into words
        numbers.rs      numbers as words and Roman numerals
        naming_engine.rs    templates, rules, and the name a rule gives
        rename_plan.rs      the preview: all names checked against each other
        counting.rs     numbers in names: sorting by them, counting on from them
        same_name.rs        one name for many samples, with a number each
        renamer.rs          renames files on a worker thread, with a journal
        folder_engine.rs    folder structure of the kit, and its templates
        bulk_edit.rs        changes to several folders at once, and taking them back
        export_kit.rs       which samples go in a kit, where, and their names
        export_engine.rs    checks a kit against the disk and writes it
        nfo_engine.rs       .nfo files: reading, changing, checking, templates
        gradient.rs         colors between two colors, and the order of folders
        icon_catalog.rs     icons a folder can have, their numbers and search
        image_engine.rs     checks and copies images, and their place in the kit
        image_fit.rs        crop and size of a folder's image
        image_layout.rs     ready-made shapes and sizes for it
        template_engine.rs  saved templates, one TOML file each
        kit_edit/           edits a kit folder that is on the disk: open and save
        kit_template.rs     templates of whole kits, with their images
      database/     SQLite project file (mod.rs), its records (models.rs) and
                    the rename history (rename.rs), folders (folders.rs),
                    folder settings (nfo.rs) and images (images.rs)
      ui/           one file per page (macOS 26 Tahoe Liquid Glass matching OpenSound & OpenExplorer)
        theme.rs        OpenExplorer Dark/Light Tahoe palettes, squircles, traffic lights, prefs sync
        win_glass.rs    Win32 frameless rounded window, NyanWM_NativeChrome, drag hit zones, backdrop
        liquid_glass_gl.rs  GPU GLSL 330 Core Apple Liquid Glass refraction shader
        sf_svg.rs       Apple SF Symbols SVG rasterizer (resvg)
        fonts.rs        finds Apple SF Pro or Nexa on this computer, or falls back to Segoe UI
        sidebar.rs      floating Liquid Glass navigation sidebar (`FL PROJECTS` & `KIT MAKER`)
        flp_scanner.rs  dedicated Scanner page with ranked table, waveforms, ambiguity resolver
        flp_preview.rs  parts of the Manager: its file browser (“Folders”), and the preview window with
                    timeline/piano-roll, transport pill & channel mixer
        flp_organizer.rs guided 4-step Organizer with convention inference, diff preview & 1-click undo
        flp_manager.rs  Manager: list of projects by phase or the file browser, with an inspector for notes
                    and to-dos. The preview window shows the same editor
        backups.rs      Backups & Restore dialog for projects, drumkits, settings & templates
        widgets.rs      shared building blocks
        glass.rs        Tahoe backdrop, Liquid Glass panels, cards and rows
        motion.rs   animations
        icons.rs    vector icons
        icon_font.rs    finds FL Studio's icon font, and draws an `IconIndex`
        icon_browser.rs the window for choosing an icon
        project.rs  new project, import, undo and report windows, progress bars
        player.rs   playback buttons and waveform drawing
        audio_trim.rs   the trim handles and lengths on the audio page
        rule_editor.rs  the naming rules inside the Bulk Renamer
        folder_templates.rs  folder structures on the Templates page
        folder_colors.rs  solid colors and gradients in the NFO Editor
        folder_builder/panel.rs  the panel with the tree, also for a column of
                    another page (`folder_builder::panel`)
        bulk_folders.rs  the Folder Builder with several folders selected
        style_panel.rs  color, icon, badge, tooltip and height of the selected folders
        nfo_preview.rs  the kit in FL Studio's browser, beside the pages that change it
        preview_handles.rs  resizes images inside the preview
        nfo_templates.rs    NFO templates on the Templates page
        kit_edit.rs         opens a kit folder, and asks before saving to it
        kit_templates.rs    whole kits on the Templates page
        duplicates.rs   the window with samples that sound the same
        shortcuts.rs    reads the shortcuts, and their editor in the Settings
        clipboard.rs    copied files, and the keys for cut, copy and paste
        image_previews.rs  thumbnails, read on their own thread
        image_crop.rs   the window that crops and resizes
        image_layouts.rs  the row of layouts, on pages and in the crop window
        image_icons.rs  small icons: crop, reset, lock, close
        cover.rs        the kit cover in the sidebar
        drop_spots.rs   where an image file can be dropped on a folder
        picker.rs   system file windows, on their own thread
      utils/        filesystem helpers, number formats, filename checks
    tests/backup.rs     backs up and restores projects & settings in the real shell
    tests/flp_scanner.rs scans synthetic .flp projects and imports selected drums in the real shell
    tests/flp_preview.rs auditions synthetic .flp beats with synth + real WAV drums & sibling bounce,
                    and the views of the Manager around the preview
    tests/flp_organizer.rs infers hierarchy, moves beats/recordings safely, and verifies 1-click undo
    tests/flp_manager.rs tracks projects of several DAWs in the real shell, and finds the notes again
    tests/shell.rs  drives the real shell: clicks, shortcuts, persistence
    tests/import.rs imports real audio into real projects
    tests/rename.rs renames real files, with clashes, undo and crashes
    tests/folders.rs builds kits in the real shell, with drag and drop,
                    copy and paste
    tests/bulk_folders.rs changes several folders at once in the real shell
    tests/export.rs exports real kits, with clashes, failures and cancelling
    tests/nfo.rs    edits folder settings in the real shell
    tests/preview.rs    follows changes in the FL Studio preview
    tests/images.rs gives folders images in the real shell
    tests/image_crop.rs  crops, sizes, the cover, and what an export makes of them
    tests/duplicates.rs  finds and removes copies in the real shell
    tests/audio.rs  plays samples in the real shell, on a silent output
    tests/trim.rs   trims samples: exports, and saves to an edited kit
    tests/kit_save.rs  saves edited kits, and stops a save at every step
    tests/kit.rs    makes a whole kit, from samples to export and template
    installer/      `cargo installer`: a small build tool and the NSIS script

## Rules

- `core` never depends on `ui` or egui.
- Pages draw from `PageContext` and return `Action`s. The shell applies them.
- Colors come from `theme::Palette`, never from a page.
- No empty stubs. A file under `core` exists once it works.
- A page has no controls that do nothing.
- User data is written with `utils::filesystem::write_atomic`.
- The uninstaller deletes files by name only, never a whole folder.

## Look and movement

`ui/glass.rs` paints the backdrop, the sheets of glass and rows. A sheet is a few
triangles, not a blur, so it is cheap. Colors with an alpha in `theme::Palette`
are tints of the glass. The test in `theme.rs` stacks them in every combination
that text is drawn on and checks the contrast.

`ui/motion.rs` has the only animations. They all end, so an idle window draws no
frames, and `Settings::animations` turns them off through egui's
`animation_time`. The level that pads, logo and backdrop follow is read from the
waveform at the position of the player (`Audio::poll`).

## Projects and threads

`Library` holds a project in memory and writes each change to SQLite before
changing memory. Only the GUI thread touches it. The importer runs on a worker
and sends batches of samples back over a channel. The project file stays locked
while it is open, so two windows can't edit one project. The Manager's
notes have `flp-manager.lock` for the same reason: a second window shows them but
doesn't write them. `user_version` in the
file is the schema version: raise it, and add a migration, when tables change.

The folder structure is one value, `Structure`. A change replaces it as a whole,
in memory and in the file, so undo is a list of earlier values. Looks that were given to several folders are
undone line by line (`bulk_edit::Looks`), so what the NFO Editor changed since stays.

The settings of a folder for FL Studio are the text of its `.nfo` file, kept by
folder id. The form and the raw editor both read and write that text, so nothing
is lost and they can't disagree. `Library::nfo_text` gives the finished file, with
the image path filled in. `docs/nfo-format.md` says what is known about the format.

Images are copied into the project's `images` folder, and folders refer to them by
id. `Library::kit_images` says which file goes where in the finished kit and what
`Bitmap` has to say. FL Studio reads `Kicks.nfo` beside `Kicks/`, and `Bitmap`
starts from there, so an image goes in an `images` folder next to its folder. This
follows other tools that write such kits; it still has to be checked in FL Studio.

FL Studio draws an image at its size in pixels. So a folder has a `Fit` for its image:
a crop and a size, both optional. `Fit::cut` turns it into a `Cut`, with the height
limit of the project (`Library::image_height`) for images without a size. The copy in
the project never changes: pages draw the `Cut` with texture coordinates, and the
export makes the file (`Content::CutImage`). The cover is the image of the kit itself.

A rename is stored as pending, then done on disk, then stored as finished. The
worker writes each step to `rename-journal.txt` before taking it. When a project
opens with a pending rename, `renamer::recover` reads the journal to find every
file and completes the batch.

## The FL Studio preview

`export_kit::build` makes the same tree for the preview as for the export, so the
two can't disagree. `browser::list` turns it into rows in FL Studio's order, and
`ui/nfo_preview.rs` draws them. It stands beside the pages in `is_beside`, and
inside the NFO Editor. It is drawn before the page, so the shell asks for another
frame when the page changed the project.

What is assumed about FL Studio has one place each: `is_hidden`
and `Sort` in `browser.rs`; `line_height`, `picture_of`,
`paint_picture` and `icon` in `nfo_preview.rs`.

`State::panel` fills the room it is given and changes nothing in the project: it
returns a `Clicked`, and the page acts on it. `preview_handles.rs` turns a drag into
new sizes with `FitEditor`, the same as the crop window, and they are stored once,
when the mouse is released.

## Looks waiting to be applied

A look is stored in the project as soon as it changes. `Library::mark_applied` keeps a
copy of all looks once the kit has been written for FL Studio. `changed_looks` compares
the folders with that copy, and `discarded_looks` is the change that goes back to it.

## Exporting

`export_kit::build` turns the project into a plain tree (`Kit`), which knows
nothing about projects. `export_engine::plan` lists every file of it, `check`
compares the list with the disk on a worker thread, and `run` checks again and
writes. Files are first finished in a `~rumble-export-…` folder in the
destination. Then they are moved into place, and files they replace are moved
aside. If a step fails, all of it is undone. Only files in `ExportWork::replace`
can be replaced, and never one that the project uses.

A project can edit a kit folder (`Library::edited`). `kit_edit::open` copies the kit
into a project and stores what it found as `EditedKit`: which folder, sample, NFO file
and picture of the project is which path, and every file with its size and time. A save
compares that with the project (`Snapshot`) and the disk of now, so that a rename is a
rename and unknown files move along with their folder. `export_kit::build_with` plans
the kit, and `Kept` leaves pictures and NFO files where the kit has them.

`kit_edit/transaction.rs` makes the changes, all or none. New files and the backup are
finished first, in `~rumble-save-…` beside the kit and in the project's `backups`
folder. Then the list of steps is written, files leave the kit, and files arrive, each
with a rename that never overwrites. The name of that list says how far the save is:
`leaving.toml`, `arriving.toml` or `done.toml`. An undo needs it, because with swapped
names a look at the kit can't tell a file that stayed from one that arrived.
`kit_edit::recover` finishes the undo when the project is opened after a crash.

NFO files and images reach the kit through `Look` in `export_kit.rs`, by folder id.
Where an NFO file goes is decided by `NfoPlace` alone.

## Trims

A trim is a setting of the project: of one sample, or the longest that samples of a
folder or a category can be. `Library::trim_of` gives the one that counts. Audio files
never change. `Player::play_part` stops at the end of the trim, and
`audio_trim::Wav` makes the shorter file for the kit. Both get their fades from
`audio_trim::Frames`, so the preview sounds like the file. `export_kit::build` puts the trim
on a `KitSample`, whose name then ends in `.wav`. `Content::TrimmedSample` in an export
and `Source::Trimmed` in a save make the file.

`EditedKit` remembers the trim that each sample was saved with. A save makes a file
again only when that differs, always from the project's own copy, and Live Sync leaves
it to the user. A sample that has no copy of its own, but refers to a file inside the
kit, can't be trimmed there: that file would be the only full one.

## Sound

The audio thread opens the device, decodes the file into chunks and hands them to
a `Reader`, which the sound card reads from. The GUI steers it through atomics in
`Voice`, so the sound card never waits for the GUI. A new device gets a moment of
silence first, because outputs swallow the start of the first sound. If a device
fails, playback moves to the next default one. Tests use `Output::Silent`, so they
make no noise and need no sound card.

A waveform is cached under a fingerprint of size, date and both ends of the file,
not its name, so it survives a rename.

Scanning, decoding and exporting run on worker threads that send progress to the
shell over channels and call `Context::request_repaint`.
