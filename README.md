# EssentialKit

A native Windows toolkit for FL Studio producers — manage, organize, and audition `.flp` projects without opening FL Studio, scan your most-used samples, and build/style custom drumkits. Written in Rust; runs locally and offline (only contacts GitHub if you check for updates).

## Download

Grab the latest build from [GitHub Releases](https://github.com/MimiTeehee/EssentialKit/releases/latest):

- **`EssentialKit-vX.Y.Z-Setup.exe`** — Windows installer (per-user by default, optional Desktop shortcut, Start Menu entry, `PATH` integration, and clean uninstaller).
- **`EssentialKit.exe`** — portable standalone Windows x64 binary.
- **`EssentialKit-vX.Y.Z-windows-x64.zip`** — portable archive with `EssentialKit.exe`, `README.md`, and `THIRD_PARTY.md`.

Requires Windows 10 or Windows 11 (64-bit).

### Updates

Open **Settings → General → Updates** and click **Check for updates**. When a newer release is available, EssentialKit can download it, verify the SHA-256 digest, replace itself in place (or launch the Setup installer if installed in a read-only folder), and restart automatically.

---

## Features

### Projects

- **Manager**
  - Tracks projects across FL Studio (12–2026+) as well as Ableton Live, Logic Pro, Cubase, Pro Tools, REAPER, Studio One, Bitwig, and custom extensions. (DAW filter tabs hide automatically if only FL Studio projects are found.)
  - Automatically detects BPM, musical key, and workflow phase (**Melody**, **Arranging**, **Mixing**, **Mastering**, **Finished**) from `.flp` structure, with support for custom tags, hideable tags, multi-tag & year filters, deadlines, notes, and to-dos.
  - Project files are read-only; metadata is stored separately and follows moved files.
  - Single-click any project to inspect it, use the inline play button to audition right from the list, or switch to the **Folders** view (`Ctrl+Shift+P`) to browse `.flp` folders directly.

- **Instant `.flp` Preview & Persistent Playbar**
  - Audition FL Studio projects in milliseconds without launching FL Studio.
  - Decodes your real `.wav`/`.mp3`/`.flac`/`.ogg` drum samples, audio clips, and 808s (with automatic 808 root-note pitch detection) alongside a built-in 16-voice synth (**Piano, Guitar, Keys, Organ, Pluck, Mallet, Bell, Strings, Brass, Flute, Choir, Pad, Lead, Bass, 808, Drumkit**).
  - Extracts plugin, preset, and library names directly from saved VST chunks (Kontakt, Serum 1 & 2, Sylenth1, Omnisphere / Keyscape / Trilian, Purity, Roland Cloud / XV-5080, Ample Guitar, Arturia, KORG TRITON, Pianoteq, Spire, Surge, Massive, Xpand!2, Electra, Spitfire LABS, and more) to auto-pick matching voices. Left/right-click any channel badge (or open its menu) to change the synth voice on the fly.
  - Missing drum samples automatically fall back to your most-used samples during playback while still flagging them as missing.
  - Seekable **Song / Pattern** timeline, **Drop** jump, per-channel **Mute / Solo**, stem macros (**Drums Only**, **Melody Only**, **Mute Vocals**), **Export MIDI**, **Open in FL**, **+ Kit** sample grab, and drag-and-drop the `.flp` right out of the header pill to Discord or Explorer.
  - Links finished `.wav`/`.mp3` exports (strict auto-match or manual import) and switches between **MIDI** and **Audio** without losing your playback position.
  - Playback keeps running when you open or close Preview and across every page via the persistent bottom playbar, with `Space` / `Shift+Space` shortcuts and native Windows media controls (SMTC hardware media keys & flyout).

- **Organizer**
  - Learns your existing folder layout (e.g. `<year>/beats/flps/` and `<year>/recordings/flps/`) and turns it into editable sort rules.
  - Separates vocal/audio recordings from beat projects, shows a full preview diff before moving anything, supports per-row overrides and inline auditioning, preserves FL 21+ project folders (`Audio/`, `Recorded/`), supports optional pre-move `.zip` backups, and records a persistent 1-click Undo journal.

### Kit Maker

- **FL Project Scanner**: Read-only scan across your `.flp` folders to count and rank your most-used samples (even across moved paths), filter by date or genre, audition waveforms, and pull selected drums straight into a kit.
- **Library & Audio Preview**: Non-destructive SQLite projects (`.rumble`) supporting WAV, MP3, FLAC, OGG, AIFF, and ZIPs. Includes search, category filtering, acoustic duplicate detection, cached waveforms, and non-destructive per-sample / per-folder / per-category trims.
- **Bulk Renamer**: Quick naming presets (**Clean Numbered**, **Kit Pack Caps**, **Keep Words, Clean Junk**) with live Before → After preview, inline auditioning, collapsible per-category rules, and crash-safe undo history.
- **Folder Builder, Cover Art, NFO & Kit Studio**: Build nested kit layouts, pan/zoom artwork cropping, customize FL Studio Browser `.nfo` colors, icons, and gradients, preview how your kit looks inside FL Studio, and edit existing drumkit folders in place with **Live Sync** (automatic rolling backups + external-change protection).
- **Export & Backups**: Atomic staged export to folder and/or `.zip` with rollback, plus `.zip` backup and restore for projects, drumkits, and settings.

### Settings & Desktop Integration

- **Global Folders**: Configure project and sample folders once and share them across Manager, Scanner, and Organizer.
- **Appearance**: Frameless Windows 11 rounded window, Dark & Light modes, UI scaling (`80%–150%`), custom font support (including CJK/Japanese fallback), and optional theme/glass sync with OpenExplorer & NyanWM.
- **Workflow Helpers**: Opt-in **Start with FL Studio** launcher and **OpenPilot / OpenExplorer** reveal integration.

---

## Keyboard Shortcuts

Most shortcuts can be remapped under **Settings → Shortcuts & Data**.

| Shortcut | Action |
| :--- | :--- |
| `Space` | Play / Pause active project or sample |
| `Shift+Space` | Stop playback |
| `Ctrl+Shift+M` | Project Manager |
| `Ctrl+Shift+O` | Project Organizer |
| `Ctrl+Shift+P` | Folders view (browse & preview `.flp`s) |
| `Ctrl+L` | FL Project Scanner |
| `Ctrl+1` | Dashboard |
| `Ctrl+K` | Kit Studio |
| `Ctrl+2` – `Ctrl+9` | Kit Maker pages (Library → Export Studio) |
| `Ctrl+0` | Settings |
| `Ctrl+B` | Collapse / expand sidebar |
| `Ctrl+P` | Toggle FL Studio Browser preview |
| `Ctrl+F` | Search / filter |
| `F2` | Rename selected item |
| `Ctrl+Z` / `Ctrl+Y` | Undo / Redo |
| `Ctrl+C` / `Ctrl+V` | Copy / paste samples or Explorer files |
| `Esc` | Clear selection or close Preview / dialog |

Hardware Play / Pause / Next / Previous media keys are supported via Windows SMTC.

---

## Build from Source

Requires Windows 10/11, the MSVC C++ build tools, and Rust `1.95+` (pinned via `rust-toolchain.toml`):

```powershell
cargo build --release   # outputs target\release\essentialkit.exe
cargo test
```

## Data & Config Locations

| Data | Path |
| :--- | :--- |
| Settings | `%APPDATA%\EssentialKit\config\settings.toml` |
| Manager metadata & notes | `%APPDATA%\EssentialKit\data\flp-manager.toml` |
| Templates | `%APPDATA%\EssentialKit\data\templates` |
| Organizer undo history | `%APPDATA%\EssentialKit\data\history` |
| Custom fonts | `%APPDATA%\EssentialKit\data\fonts` |
| Waveform cache (≤ 512 MB) | `%LOCALAPPDATA%\EssentialKit\data\waveforms` |
| Logs (7-day retention) | `%LOCALAPPDATA%\EssentialKit\data\logs` |
| Default projects / kits / backups | `Documents\EssentialKit {Projects, Kits, Backups}` |

Set `ESSENTIALKIT_LOG=debug` for verbose logging.

## Technical Docs

- [FL Studio `.flp` Parser Notes](docs/flp-format.md)
- [Supported DAW Project Formats](docs/daw-formats.md)
- [FL Studio `.nfo` Format Notes](docs/nfo-format.md)
