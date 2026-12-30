# EssentialKit

A fast native Rust desktop app (styled to match OpenExplorer's macOS Tahoe Liquid Glass theme, plus a companion CLI) that scans FL Studio (`.flp`) projects in a directory, splits your most-used **EDM** and **Trap** drums, lets you audition them, and exports a clean numbered drumkit.

## Features

- **OpenExplorer / macOS Tahoe Liquid Glass GUI (`essentialkit.exe`)**:
  - Auto-syncs your active OpenExplorer theme (`macOS Tahoe Dark`), `SF-PRO.TTF` font, and Liquid Glass settings.
  - Frameless Win11 rounded window with macOS Tahoe traffic lights, floating Liquid Glass sidebar & inspector, SF Symbols icons, and floating bottom corner glass pills.
  - Pick one or more FLP folders via native dialog (`+` button or multi-folder manager) or **drag & drop** folder(s) straight onto the window (hold `Shift` while dropping to append).
  - **Min projects threshold slider**: filter your kit by minimum number of FL Studio projects a sound was used in (no arbitrary per-section hard cap).
  - **Inline & Inspector waveforms**: async monochrome audio waveforms next to every sound (click to audition with a live playback sweep) plus a full-width waveform preview in the Inspector.
  - **Date range filter**: filter `.flp` projects by modified date (`All Time`, `Last 30d`, `Last 90d`, `Last 6m`, `Last Year`, `This Year`, or custom `YYYY-MM-DD` range) for unorganized FLP folders.
  - **EDM vs Trap split** (`EDM/` and `Trap/` top-level folders, e.g. `EDM/Kicks`, `Trap/808s`): Vengeance Sound, UK Garage, Xylarion, Snail's House, OMFG, ALL IN RHYX, Lapix HiTECH NINJA, KSHMR, and Cymatics auto-classify as `EDM` (with custom EDM kit keywords + one-click `Move to EDM / Trap` in the Inspector).
  - **Usage-ranked sequential renaming**: exports as `808 (1).wav`, `Kick (1).wav`, `Snare (1).wav`, `Hi-Hat (1).wav`, `Perc (1).wav`, etc. (`(1)` = most used), with a toggle to keep original filenames.
  - **Built-in audio audition**: click play (or double-click any row) to preview `.wav` samples before building.
  - **Smart defaults & in-place updates**: exports by default into your FL Studio Extra Search `Drums` folder and switches to `Update Kit` automatically when updating an existing kit.
- **Zero-copy binary `.flp` parsing** across FL Studio 12–2026+ (multi-core with Rayon, counts real pattern note hits `ev=224` and playlist clip placements `ev=233`).
- **Auto-resolves moved drum folders** via FL Studio's Browser Search Paths from the Windows Registry.
- **Companion CLI (`essentialkit-cli.exe`)** for scripting or batch runs.

## Build & Run

```powershell
cargo build --release
```

Launch the desktop GUI (or double-click `target\release\essentialkit.exe`):

```powershell
.\target\release\essentialkit.exe
```

### Optional CLI (`essentialkit-cli.exe`)

```powershell
# Preview EDM & Trap ranked drums used in 2+ projects with numbered export names
.\target\release\essentialkit-cli.exe "C:\Path\To\Your\Beats\2026\FLPS" --min-uses 2 --dry-run

# Build a drumkit (split into EDM/ and Trap/ with 808 (1).wav naming by default)
.\target\release\essentialkit-cli.exe "C:\Path\To\Your\Beats\2026\FLPS" --min-uses 2 -o ".\2026_Drumkit"

# Scan multiple FLP folders with a date filter
.\target\release\essentialkit-cli.exe "C:\Path\To\2025\FLPS" "C:\Path\To\2026\FLPS" --since 2026-06-01 --dry-run

# Optional flags: --min-uses N, --since YYYY-MM-DD, --until YYYY-MM-DD, --last-days N, --style edm|trap, --no-split-style, --keep-names, --edm-kit "Dylan Brady"
```
