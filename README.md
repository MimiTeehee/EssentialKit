# EssentialKit

A native Windows FL Studio drumkit studio, `.flp` usage scanner, customizer, and backup manager written in Rust with `egui` and OpenExplorer / OpenSound’s **macOS 26 Tahoe Liquid Glass** UI. Runs 100% locally and offline — no accounts, telemetry, or network access.

## Look & Window

- **macOS 26 Tahoe Liquid Glass** (matching OpenExplorer & OpenSound):
  - Frameless Win11 rounded window with OS-DPI-locked macOS traffic lights (`Close`, `Minimize`, `Maximize`), native `WM_NCHITTEST` window dragging along empty sidebar regions, and `NyanWM_NativeChrome` integration.
  - GPU-accelerated GLSL 330 Core Apple Liquid Glass refraction (`src/ui/liquid_glass_gl.rs`) with hardware-mipmapped desktop/behind-window refraction on the floating sidebar and OpenExplorer Dark/Light palettes.
  - Auto-syncs Dark/Light theme and glass opacity from OpenExplorer (`%APPDATA%\RustPilot\prefs.json`, read-only) — configurable under **Settings → General → Advanced**.
  - Crisp Apple SF Symbols (`src/ui/sf_svg.rs`), system Apple SF Pro / Nexa / Segoe UI typography with Windows CJK & Unicode symbol fallbacks (`YuGothM`, `meiryo`, `msyh`, `malgun`, `seguisym`), a producer-stage sidebar (`SAMPLES`, `BUILD & STYLE`, `DELIVER`), and a decluttered 3-tab **Settings** (`General`, `Kit Defaults`, `Shortcuts & Data`).

## FLP Scanner (Dedicated Sidebar Page)

- Scan one or more folders containing FL Studio `.flp` projects (FL Studio 12–2026+), or drop folders straight onto the page. Everything is strictly **read-only**.
- Counts real pattern note hits (`ev=224`) and playlist clip placements (`ev=233`), ranks samples by distinct project count, and merges usage across moved sample paths.
- Auto-discovers FL Studio Factory Data, User Data, and Browser Extra Search Folders from the Windows Registry (read-only), plus custom search folders.
- Flags **ambiguous** filename matches explicitly in the Inspector (with play buttons and radio selection) instead of silently picking one, and clearly marks missing samples.
- Filter by `.flp` modified date (`All Time`, `Last 30d`, `Last 90d`, `Last 6m`, `Last Year`, `This Year`, or custom `YYYY-MM-DD`), minimum project count, category, status, and optional **EDM vs. Trap** style tagging (with custom EDM keywords and per-sample override).
- Audition inline and Inspector waveforms, then click **Import selected…** to pull chosen samples into your project safely (referencing originals by default).
- See [docs/flp-format.md](docs/flp-format.md) for what the `.flp` parser assumes.

## Drumkit Studio (Integrated RUMBLE Engines)

- **Projects**: SQLite (`project.rumble`) with exclusive open-project lock and automatic schema migrations; existing `.rumble` projects open directly. Importing WAV, MP3, FLAC, OGG, AIFF, and ZIPs never modifies original audio files.
- **Library & Duplicates**: Search, filter, enhanced drum categorization, and acoustic duplicate detection.
- **Bulk Renamer**: Rule-based renaming, word/Roman number formatting, sequential numbering (`Kick (1).wav`), full undo history, and crash-safe journaled exclusive renames (`renamore`).
- **Audio Preview**: Low-latency playback with cached content-fingerprinted waveforms, zoom, and seek.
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
| Waveforms (at most 512 MB) | `%LOCALAPPDATA%\EssentialKit\data\waveforms` |
| Logs (7 days) | `%LOCALAPPDATA%\EssentialKit\data\logs` |

Set `ESSENTIALKIT_LOG=debug` (or `RUMBLE_LOG=debug`) for verbose logs.
