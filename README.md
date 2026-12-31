# EssentialKit

A native Windows FL Studio project toolkit (**Scanner**, **Organizer**, **Manager** with project preview) and drumkit studio (**Kit Maker**) written in Rust with `egui` and OpenExplorer / OpenSound’s **macOS 26 Tahoe Liquid Glass** UI. Runs 100% locally and offline — no accounts, telemetry, or network access.

## Look & Window

- **1:1 OpenSound / OpenExplorer macOS 26 Tahoe 4-Tier Material System** (`src/ui/glass.rs`, `src/ui/theme.rs`):
  - **Tier 0 (Canvas):** Ambient wallpaper-tinted Tahoe canvas backdrop.
  - **Tier 1 (Workspace Sheets & Cards):** Solid Apple continuous-curvature squircles (`#262628` dark / `#FFFFFF` light) with hairline borders and zero blurry framebuffer readbacks on static panes.
  - **Tier 2 (Floating Sidebar):** Wallpaper GPU Liquid Glass (`GlassBackdrop::Wallpaper`) refracting hardware-mipmapped desktop wallpaper, frameless Win11 rounded corners, OS-DPI-locked macOS traffic lights, and `NyanWM_NativeChrome` integration.
  - **Tier 3 (Floating Overlays & Capsules):** Framebuffer GPU Liquid Glass (`GlassBackdrop::Framebuffer`) for modals, notice/progress bars, and floating transport/zoom capsules, plus animated segmented glass tabs.
  - Auto-syncs Dark/Light theme and glass opacity from OpenExplorer (`%APPDATA%\RustPilot\prefs.json`, read-only) — configurable under **Settings → General → Advanced**.
  - Crisp Apple SF Symbols (`src/ui/sf_svg.rs`), system Apple SF Pro / Nexa / Segoe UI typography with Windows CJK & Unicode symbol fallbacks (`YuGothM`, `meiryo`, `msyh`, `malgun`, `seguisym`), a clean 2-section collapsible sidebar (**FL PROJECTS** & **KIT MAKER**), and a decluttered 3-tab **Settings** (`General`, `Kit Defaults`, `Shortcuts & Data`).

## FL Projects (`FL PROJECTS` Sidebar Category)

- **Scanner** *(read-only)*: Scan one or more folders containing FL Studio `.flp` projects (FL Studio 12–2026+), count real pattern notes (`ev=224`) and playlist clips (`ev=233`), rank your most-used samples across moved paths, resolve ambiguities explicitly in the Inspector, filter by date & **EDM vs. Trap**, audition waveforms, and import selected drums straight into your kit. See [docs/flp-format.md](docs/flp-format.md).
- **Organizer** *(hierarchy-aware sorting & recording separation)*:
  - Analyzes your existing folder structure (e.g. `<year>/recordings/flps/` and `<year>/beats/flps/` or `<year>/flps/`) and infers editable destination patterns automatically (`src/core/flp_organizer.rs`).
  - 3-stage recording detector distinguishes real vocal/audio recordings (`\Audio\Recorded\`, live FL insert timestamps, mono/32-bit float project-local takes, vocal FX) from consolidated/rendered beat stems and pack loops.
  - Shows a full color-coded Preview Diff table with inline **▶ Preview**, per-row `Beat ↔ Recording` and year overrides, atomic FL 21+ project folder preservation (`Audio/` & `Recorded/` stay intact), optional pre-move `.flp` ZIP backup, zero overwrites, and a persistent **1-click Undo Journal** + Move History browser.
- **Manager** *(how far along every project is, from any DAW)*:
  - Scans your project folders for FL Studio, Ableton Live, Logic Pro, Cubase, Pro Tools, REAPER, Studio One, Bitwig Studio and more. A file type it doesn't know can be added under **Options** (`src/core/flp_manager.rs`).
  - Gives each project a phase (**Idea → Arranging → Mixing → Mastering → Finished**), deadline, notes, to-dos, BPM and key, with search, filters and sorting. Project files are only read. Notes follow a file that moved and stay when it is gone.
  - Two views: **Projects** lists them, and **Folders** browses the same folders and those of the Scanner for `.flp` files (`Ctrl+Shift+P`). The selected project stays beside both. A click in **Folders**, or a double click in **Projects**, plays an FL Studio project.
  - **Preview** *(instant beat audition without opening FL Studio)*, in a window over either view:
    - Parses tempo, time signature, musical key (Krumhansl-Schmuckler), full MIDI notes, and playlist arrangements in milliseconds (`src/core/flp_parser.rs`).
    - Plays melodies via a built-in pure-Rust synth (**Piano**, **Pluck**, **Bass**, **Lead**, **Strings**, **Bell**, **Drumkit**), which picks the sound of each part from the name of its plugin or, if that says nothing, from its notes, sample-locked inside `rodio` with your real resolved `.wav`/`.mp3`/`.flac` drums, 808s, and audio clips (`src/core/flp_synth.rs`).
    - Interactive seekable Arrangement / Piano-Roll timeline, **Smart-Start Drop** jump, automatic **MIDI Preview | Audio Bounce** toggle when a matching sibling `.mp3`/`.wav` exists, floating Liquid Glass transport capsule, per-channel **Mute/Solo**, live trigger LEDs, stem macros (**Drums Only**, **Melody Only**, **Mute Vocals**), **Open in FL Studio**, and 1-click **+ Kit** sample grab.
    - Under the player, **Channels | Notes** switches to the phase, to-dos and notes of the project, so they can be written while it plays. Previous and next go through the list that it was opened from.

## Kit Maker (`KIT MAKER` Sidebar Category)

- **Projects**: SQLite (`project.rumble`) with exclusive open-project lock and automatic schema migrations; existing `.rumble` projects open directly. Importing WAV, MP3, FLAC, OGG, AIFF, and ZIPs never modifies original audio files.
- **Library & Duplicates**: Search, filter, enhanced drum categorization, and acoustic duplicate detection.
- **Bulk Renamer** *(redesigned progressive disclosure)*: Clean Quick Mode by default with canonical templates, 3 one-click naming styles (**Clean Numbered**, **Kit Pack Caps**, **Keep Words, Clean Junk**), inline sample auditioning, and a live Before → After preview — with full per-category rules neatly tucked inside a collapsible **Rules** drawer. Still backed by full undo history and crash-safe journaled renames.
- **Audio Preview**: Low-latency playback with cached content-fingerprinted waveforms, zoom, and seek. Trim a sample with the handles on its waveform or in milliseconds, or set a longest length for a whole category or kit folder (a sample's own trim goes first, then its folder, then its category). Trims are project settings that playback and written kits follow; your audio files never change.
- **Folder Builder, Image Manager, NFO Editor & Kit Studio**: Build nested kit layouts, drag and scroll directly on Image Manager artwork to pan & zoom the frame before opening Crop & Resize, style folders with 12 curated producer gradient presets (plus saveable custom gradients), click any sample in the FL Studio preview to audition it immediately (`Space` pause / `Shift+Space` or `■` stop / `Up`/`Down` step), and inspect live FL Studio Browser drag handles. See [docs/nfo-format.md](docs/nfo-format.md).
- **Live Sync for Existing Drumkits**: Opening a drumkit folder via **Edit a drumkit…** enables debounced **Live Sync** by default — style, cover, and folder edits write directly to disk via crash-recoverable transactions with an automatic session backup + rolling backup. Any external file modification, sample deletion, or root kit rename automatically pauses Live Sync and opens the confirmation diff so nothing is ever overwritten silently. Toggle **Live Sync** anytime in Kit Studio’s header or **Settings → General**.
- **Export Studio**: Atomic staged export to folder, ZIP, or both with full rollback on error/cancel and a one-click **Back up existing kit first** safeguard before replacing files. *(The legacy destructive `kit_builder.rs` folder wiper has been retired.)*

## Backups & Restore

Open **Backups & Restore** from the Dashboard, the sidebar cover menu, or **Settings → Backups**:

- **Project backup (`.zip`)**: Snapshots the open SQLite database cleanly via `VACUUM INTO` even while exclusively locked, plus `samples/` and `images/`, with an optional **Include referenced external audio files** toggle for self-contained backups.
- **Project restore**: Validates `backup.toml` and blocks path traversal, always extracts into a fresh unique folder (never overwrites existing projects), and automatically relinks bundled external samples when originals are gone.
- **Drumkit folder backup (`.zip`)**: Read-only full snapshot of any drumkit folder (plus its sibling `<Kit>.nfo`) into a timestamped `.zip`, plus quick access to automatic `kit_edit` backups in `<project>/backups/`.
- **Settings & Templates backup / restore**: Backs up and atomically restores `settings.toml` and all saved templates.

## Build & Test

Requires Rust 1.95+ (pinned via `rust-toolchain.toml` to `1.98.1` on this machine) and Windows MSVC build tools:

```powershell
cargo run
cargo build --release   # target\release\essentialkit.exe
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

## Files It Writes

| What | Where |
|---|---|
| Settings | `%APPDATA%\EssentialKit\config\settings.toml` |
| Projects | `Documents\EssentialKit Projects`, unless you pick another folder |
| Exported kits | `Documents\EssentialKit Kits`, unless you pick another folder |
| Backups | `Documents\EssentialKit Backups`, unless you pick another folder |
| Templates | `%APPDATA%\EssentialKit\data\templates` |
| Organizer Undo History | `%APPDATA%\EssentialKit\data\history` |
| Manager notes | `%APPDATA%\EssentialKit\data\flp-manager.toml` |
| Waveforms (at most 512 MB) | `%LOCALAPPDATA%\EssentialKit\data\waveforms` |
| Logs (7 days) | `%LOCALAPPDATA%\EssentialKit\data\logs` |

Set `ESSENTIALKIT_LOG=debug` (or `RUMBLE_LOG=debug`) for verbose logs.
