# RUMBLE: rules for AI coding agents

RUMBLE is a native Windows app, written in Rust with egui, that turns samples into FL Studio
drumkits. It works and its owner uses it on real sample collections. Your job may be to merge
the app EssentialKit into it: sections 6 and 8. **RUMBLE is the host: the other app's features
move into RUMBLE, one at a time, and everything RUMBLE does today keeps working.**

A mistake here can destroy someone's samples. When a rule below and a shortcut disagree,
follow the rule. When you are unsure, stop and ask.

Read before you change code: this file, then `ARCHITECTURE.md` (what each file does and why),
`README.md` (what the app promises its user) and, for anything about FL Studio,
`docs/nfo-format.md`.

## 1. Before the first change

1. Make sure you can go back. Run `git status` in the RUMBLE folder. If it is not a git
   repository, ask the owner before you start. With their yes: check that `.gitignore` lists
   `/target`, add `/dist` to it (it holds large builds), then `git init`, `git add -A` and
   `git commit -m "RUMBLE before the merge"`.
2. Make a branch: `git switch -c merge-<other-app>`. Leave the original branch alone.
3. Run all the checks in section 2 and write down the result. That is your baseline. If
   something fails before you changed anything, tell the owner. Don't "fix" it on the way.
4. Keep the other app's source outside the RUMBLE folder, and only read it. Don't run its
   build scripts, installers or binaries without asking.
5. Write a plan and show it to the owner before you write code (section 6).

## 2. Checks

Run these in the RUMBLE folder after every step, and before you say that anything is done:

    cargo fmt --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked

- All three must pass. While you work, `cargo test --locked --test rename` runs only
  `tests/rename.rs`, and `cargo test --locked --lib` only the tests inside `src/`.
- Leave out `--locked` only for the one command that adds an agreed dependency. Then commit
  `Cargo.lock` with it.
- Two tests in `tests/kit_edit.rs` are marked `#[ignore]` on purpose. No others are.
- `tests/kit_screen.rs` is slow, a minute or more. It isn't stuck.
- One test can fail by chance on a busy computer: `cancelling_keeps_what_was_already_imported`
  in `tests/import.rs`. Run it again on its own, three times. If it passes each time, go on and
  mention it in your report. Don't change it. This goes for no other test.
- Changed anything in `src/core/kit_edit/`? Then `tests/kit_edit_faults.sh` has to pass too.
  It needs Linux and `strace`. If you can't run it, say so clearly in your report.
- Changed something visible? Run `cargo run` and look at it, or ask the owner to look.
- Needed: stable Rust 1.95 or newer, and on Windows the Visual Studio C++ build tools. On
  Linux also the ALSA headers (`libasound2-dev` on Debian and Ubuntu).

**Never make a check pass by weakening it.** Don't delete, skip, `#[ignore]` or loosen a test,
add `#[allow(...)]`, or change an expected value to what your code happens to give. If a test
fails after your change, assume your change is wrong. If you believe the test is, ask.

## 3. Never do this

- **Never change, move, overwrite or delete the user's original audio files.** Importing only
  reads them. Renaming them happens only when the user ticks that option and confirms it.
- **Never test on real data.** Use temporary folders (`tempfile::tempdir()`), as the tests do.
  Stay out of `Documents\RUMBLE Projects`, `Documents\RUMBLE Kits`, `%APPDATA%\RUMBLE`,
  `%LOCALAPPDATA%\RUMBLE` and the owner's sample folders.
- **Never replace a safe file operation with a plain one.** See section 4.
- **Never edit a database migration that exists.** See section 4.
- **Never add network access, telemetry, accounts, cloud storage or AI features**, also when
  the other app has them. RUMBLE is local and offline.
- **Never add a web view, Electron, Tauri, HTML or JavaScript interface**, or a second GUI
  toolkit. The interface is egui.
- **Never put Nexa or FL Studio's icon font into the project.** Their licenses don't allow it.
  RUMBLE finds them on the user's computer.
- **Never add a recursive delete to `installer/rumble.nsi`.** Projects can be in any folder.
- **Never rewrite, reformat, rename or "clean up" code that your task doesn't need changed.**
- **Never upgrade dependencies or change the Rust edition as a side effect.** No
  `cargo update`.
- **Never run `git reset --hard`, `git clean`, `git push --force` or a recursive delete**
  without the owner's yes to that exact command.
- **Never leave a stub, placeholder, fake result or button that does nothing.** A feature is
  finished or it isn't in the app.

## 4. Code that protects the user's files

Read all of a file here before you change a line in it. Prefer to call this code, not change it.

| Where | What it guarantees |
|---|---|
| `src/core/renamer.rs` | Nothing is overwritten. Each step is in a journal before it is taken, so a crash is repaired when the project is opened |
| `src/core/export_engine.rs` | An export is finished in a temporary folder first. If a step fails, all of it is undone |
| `src/core/kit_edit/` | Saves to a kit on the disk are all or nothing, with a backup and crash recovery |
| `src/core/importer.rs` | Originals are only read |
| `src/utils/filesystem.rs` | `write_atomic`, `create_unique` and `safe_component` |
| `src/database/mod.rs` | Tables, migrations and the lock on an open project |

- Write the app's own files with `utils::filesystem::write_atomic`.
- Create a file whose name may be taken with `create_unique`. To move user files, go through
  the engines above. They use `renamore::rename_exclusive_fallback`, because
  `std::fs::rename` silently overwrites.
- Names from outside go through `safe_component` or `utils::validation::filename_problem`.
  Windows has reserved names, and ignores capitals when it compares names.
- The order of steps in the journals matters. Don't reorder them.

**Projects.** People have projects from older versions, and those must open.

- `SCHEMA_VERSION` in `src/database/mod.rs` says which tables a project file has. To change
  tables: add a new constant with the SQL, raise `SCHEMA_VERSION` by one, and run the new SQL
  in both places: where a project is created and in `migrate`. Add a test that opens a project
  of the version before.
- A single value for a project needs no new table. Use `Store::setting` and `set_setting`.
- Settings and templates are TOML files made with serde. Don't rename or remove fields or enum
  values that are saved. A new field needs a default, so that older files still load.

## 5. How the code is built

- `src/core` holds the logic and never uses egui or `crate::ui`. `src/ui` draws.
- A page reads from `PageContext` and returns `Action`s. `src/app.rs` carries them out. New
  file work goes through an `Action` and an engine in `src/core`, not into a page.
- `Library` is the open project. Only the GUI thread touches it. It writes to SQLite first,
  then changes memory.
- Slow work runs on a worker thread, reports over a channel and wakes the window through a
  callback. It never blocks the window.
- Colors come from `theme::Palette`, building blocks from `ui/widgets.rs` and `ui/glass.rs`.
- Return errors that a user can understand. Don't `unwrap()` on files, input or anything else
  that can fail outside of tests.
- Comments say why, not what. Use the names and the plain words that are there already.

**A new page** needs a `Module` in `src/core/module.rs` (the enum, `ALL` and its length, title,
summary) and a line in `show_page` in `src/ui/mod.rs`. The compiler points out the other
places. **A new feature** needs a test in `tests/` that drives the real app, like the ones in
`tests/shell.rs`: `AppPaths::rooted_at` with a temporary folder, and `Output::Silent`.

**What FL Studio does is measured, not guessed.** These look wrong and are right:

- The highest `SortGroup` is shown first and 1 last, although Image-Line's manual says the
  opposite. This was seen in FL Studio.
- `Color` is `$BBGGRR`: blue first, so `$0000FF` is red.
- `Kicks.nfo` goes next to the folder `Kicks`, not inside it, unless the user picks that.
- Images are drawn at their size in pixels. The ready-made layouts are at most 300 pixels wide,
  because that width was seen to fit.
- The FL Studio preview and the export use the same tree (`export_kit::build`). Keep it so.

Don't "correct" these from memory or from other tools. If the other app does it differently,
RUMBLE's way stays until someone has checked it in FL Studio.

## 6. Merging another app into RUMBLE

**First the license.** Find the other app's license file and tell the owner which one it is
before you copy any code.

- No license means no permission. Don't copy from it.
- MIT, BSD or Apache-2.0: allowed if the copyright and license text go along. Put them in
  `THIRD_PARTY.md`, with the app's name, address and version.
- GPL, AGPL or another copyleft license: giving others an app that contains this code usually
  means the whole app has to be under that license. That is the owner's decision. Stop and ask.
- The same goes for its icons, fonts, sounds and images, which can have licenses of their own.

**Then the plan.** Write down, and show the owner:

1. Each feature of the other app, and whether RUMBLE has it already.
2. For each one worth having: which RUMBLE files change, and which stay as they are.
3. New dependencies, with the reason and the license of each.
4. Changes to saved files or the database.
5. What you will leave out, and why.

**Then one feature at a time.**

1. Write the logic as a new file under `src/core`, with tests. If the other app isn't written
   in Rust, write it anew in Rust. Don't bundle another runtime or start another program.
2. Connect it to the interface. Prefer new files to big changes in existing ones.
3. Run all the checks. Fix what you broke, or go back to the last commit.
4. Update `ARCHITECTURE.md` and `README.md` for what changed.
5. Commit only this feature, with a message that says what it does. Then start the next one.

- Where both apps do the same thing, RUMBLE's version stays, unless the owner says otherwise.
- RUMBLE's file handling is used for everything. Don't bring in the other app's code for
  copying, renaming, deleting or saving files.
- Don't replace a whole RUMBLE file with one from the other app.
- If a step grows past what the plan says, stop and tell the owner.

## 7. When you are done

Report in plain words:

- what works now, and how to try it
- the last lines of all three checks, copied and not retold, next to the baseline
- what you could not test, such as FL Studio itself or a real Windows PC
- every file in section 4 that you changed, and why
- anything you are not sure about

Never say that something works if you haven't run it.

A new version for the owner: raise `version` in `Cargo.toml`, let `cargo build` update
`Cargo.lock`, then `cargo installer` (needs NSIS 3) makes
`target/installer/RUMBLE-Setup-<version>.exe`. Keep the older installers, so the owner can go
back.

## 8. The app to merge: EssentialKit

`https://github.com/MimiTeehee/EssentialKit`, read at commit `434bb3b` (30 December 2026). If
it has changed since, read what changed first. It reads FL Studio projects (`.flp`), counts
which drum samples are used most, and makes a kit of them. It is in Rust with egui too, but
older: eframe 0.31 and rodio 0.20. RUMBLE's versions stay.

**License: there is none.** So by default nobody may copy its code. Before you copy or
translate any of it, ask the owner for one of these: the owner wrote it, its author agreed in
writing, or it has a license now. Record the answer in `THIRD_PARTY.md`. Until then you may read
it and plan, but not copy. This never covers the parts listed under "Never bring over".

**The danger in it.** EssentialKit's `kit_builder.rs` deletes with `remove_dir_all`. If the output folder
holds a folder such as `Kicks`, `Snares`, `808s`, `EDM` or `Trap`, it takes it for a kit of its
own. The app then deletes every folder with one of its category names, with all files in
them, without asking and without a backup. Someone who picks their own drum folder loses their
samples. With "Wipe entire output folder" on, the whole folder goes. **None of
`kit_builder.rs` may come into RUMBLE**, not even in part. `src/core/export_engine.rs` writes
kits.

**What is worth having.** RUMBLE has none of this yet:

| Feature | In EssentialKit | In RUMBLE |
|---|---|---|
| Read samples, notes and playlist clips from an `.flp` | `flp_parser.rs` | A new file in `src/core`, read only |
| Find samples that were moved, with FL Studio's search folders | `resolver.rs`, without the `suggest_…` and `find_preferred_…` functions | A new file in `src/core`, read only |
| Rank samples by the number of projects that use them, filter by date | `analyzer.rs` | A new file in `src/core`, on a worker thread that can be cancelled |
| Choose from the ranked list | `main.rs`, only as an idea | A new window or page in `src/ui`, drawn RUMBLE's way |

The chosen samples go into the open project through the importer that exists: give their paths
to `ImportRequest::sources`. Start with `ImportMode::Reference`, the default. From there the
Library, the Folder Builder and the Export Studio do the rest.

**What RUMBLE has already.** Keep RUMBLE's: audio playback, waveforms, categories
(`categorizer.rs`), numbered names such as `Kick (1).wav` (`same_name.rs`), kit folders, export,
drag and drop, settings. EssentialKit knows more words for categories, such as `reese`. Offer
them to the owner as a separate step, with tests, because they change where samples land.

**Ask the owner** before you build the split into EDM and Trap. It goes by a fixed list of
artist and pack names, and everything else counts as Trap.

**Never bring over:**

- `glass.rs`, `liquid_glass_gl.rs`, `theme.rs`, `sf_svg.rs`, `ui_widgets.rs` and the interface
  in `main.rs`. RUMBLE has its own look. The code says that parts come from another app,
  OpenExplorer, whose license is unknown here. It also reads the settings of other programs.
- `assets/sfsymbols` and the font `SF-PRO.TTF`. They are Apple's. Its font license
  rules out Windows apps, so leave the symbols out as well. Draw icons like `src/ui/icons.rs` does.
- The command line program, `kit_report.json` and `kit_summary.txt`.

**Rules for reading FL Studio's files:**

- `.flp` files, FL Studio's folders and the registry are only ever read. Never write to them.
- An `.flp` can be damaged or made to do harm. Check every length before you use it, and never
  panic. One bad file is reported and the others go on. Test with files that are cut off and
  with random bytes.
- The format isn't documented by Image-Line. Write what the parser assumes, and how sure that
  is, in a new `docs/flp-format.md`. Ask the owner to compare the result with a few real
  projects, on copies, before you call it done.
- Tests make their own small `.flp` files in code. Never put the owner's projects in the source.
- A sample that isn't found is shown as missing. If several files have the same name and the
  folders don't tell which one it is, say so. Don't pick one silently, as EssentialKit does.
- For the registry, first try the `windows-sys` that RUMBLE has, with one more feature. For
  threads use `std::thread`, as the other engines do. `rayon`, `regex`, `winreg`, `resvg`,
  `clap` and `dirs` each need the owner's yes.

**The order.** One commit each, with all checks: 1. the `.flp` reader, 2. finding the samples,
3. the ranking, 4. the window and the import. After each step RUMBLE has to work as before.
