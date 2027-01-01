//! The font of the app: Nexa by Fontfabric, if it is on this computer.
//!
//! The free version of Nexa is for personal use and may not be passed on, so
//! RUMBLE doesn't contain it. It looks for the files that the user has. Without
//! them, or for letters they lack, it uses Segoe UI from Windows, then the fonts
//! of egui.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub const SF_PRO_REPO_URL: &str = "https://github.com/barracudagouda/San-Francisco-Pro-Fonts";
pub const SF_PRO_RAW_BASE: &str =
    "https://raw.githubusercontent.com/barracudagouda/San-Francisco-Pro-Fonts/master";
pub const SF_PRO_FILES: &[&str] = &[
    "SF-Pro-Text-Regular.otf",
    "SF-Pro-Text-Medium.otf",
    "SF-Pro-Text-Semibold.otf",
    "SF-Pro-Text-Bold.otf",
    "SF-Pro-Display-Regular.otf",
    "SF-Pro-Display-Semibold.otf",
    "SF-Pro-Display-Bold.otf",
    "SF-Pro-Rounded-Regular.otf",
    "SF-Pro.ttf",
];

#[derive(Debug, Clone, Default)]
pub struct SfFontDownloadStatus {
    pub running: bool,
    pub done: usize,
    pub total: usize,
    pub current_file: String,
    pub message: Option<(String, bool)>,
    pub needs_reload: bool,
}

#[derive(Clone, Default)]
pub struct SfFontInstaller {
    inner: Arc<Mutex<SfFontDownloadStatus>>,
}

impl SfFontInstaller {
    pub fn snapshot(&self) -> SfFontDownloadStatus {
        self.inner.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn take_needs_reload(&self) -> bool {
        if let Ok(mut g) = self.inner.lock()
            && g.needs_reload
        {
            g.needs_reload = false;
            return true;
        }
        false
    }

    pub fn start(&self, ctx: &Context) {
        if let Ok(mut g) = self.inner.lock() {
            if g.running {
                return;
            }
            g.running = true;
            g.done = 0;
            g.total = SF_PRO_FILES.len();
            g.current_file.clear();
            g.message = None;
            g.needs_reload = false;
        }
        ctx.request_repaint();

        let state = Arc::clone(&self.inner);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("ek-sf-fonts".into())
            .spawn(move || {
                let res = install_sf_pro_pack(&state, &ctx);
                if let Ok(mut g) = state.lock() {
                    g.running = false;
                    g.done = SF_PRO_FILES.len();
                    g.current_file.clear();
                    match res {
                        Ok(n) => {
                            g.message =
                                Some((format!("Installed {n} Apple SF Pro font file(s)."), false));
                            g.needs_reload = true;
                        }
                        Err(e) => {
                            g.message = Some((format!("SF Pro download failed: {e}"), true));
                        }
                    }
                }
                ctx.request_repaint();
            })
            .ok();
    }
}

pub fn is_sf_pro_installed(places: &[PathBuf]) -> bool {
    const CANDIDATES: &[&str] = &[
        "SF-Pro-Text-Regular.otf",
        "SF-Pro.ttf",
        "SF-PRO.TTF",
        "SF-Pro-Display-Regular.otf",
        "SF-Pro-Rounded-Regular.otf",
    ];
    for place in places {
        for name in CANDIDATES {
            if place.join(name).is_file() {
                return true;
            }
        }
    }
    false
}

pub fn raw_font_url(file_name: &str) -> String {
    format!("{SF_PRO_RAW_BASE}/{file_name}")
}

pub fn is_valid_font_header(bytes: &[u8]) -> bool {
    bytes.len() >= 4
        && matches!(&bytes[..4], [0x00, 0x01, 0x00, 0x00] | b"OTTO" | b"true" | b"ttcf")
}

fn is_valid_font_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() < 4096 {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut hdr = [0u8; 4];
    use std::io::Read;
    f.read_exact(&mut hdr).is_ok() && is_valid_font_header(&hdr)
}

fn install_sf_pro_pack(
    state: &Arc<Mutex<SfFontDownloadStatus>>,
    ctx: &Context,
) -> Result<usize, String> {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .ok_or_else(|| "LOCALAPPDATA not set".to_owned())?;
    let fonts_dir = local.join("Microsoft").join("Windows").join("Fonts");
    std::fs::create_dir_all(&fonts_dir).map_err(|e| format!("Fonts dir: {e}"))?;

    let temp_dir = std::env::temp_dir().join(format!("essentialkit_sfpro_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).map_err(|e| format!("Temp dir: {e}"))?;

    let mut installed = 0usize;
    let mut last_err = String::new();
    for (idx, fname) in SF_PRO_FILES.iter().enumerate() {
        if let Ok(mut g) = state.lock() {
            g.done = idx;
            g.current_file = (*fname).to_owned();
        }
        ctx.request_repaint();

        let url = raw_font_url(fname);
        let tmp = temp_dir.join(fname);
        match download_font_http(&url, &tmp) {
            Ok(()) if is_valid_font_file(&tmp) => {
                let dst = fonts_dir.join(fname);
                if let Err(copy_err) = std::fs::copy(&tmp, &dst)
                    && !is_valid_font_file(&dst)
                {
                    last_err = format!("Copy {fname}: {copy_err}");
                    continue;
                }
                register_user_font(fname, &dst);
                installed += 1;
            }
            Ok(()) => {
                last_err = format!("{fname}: invalid font header");
            }
            Err(e) => {
                last_err = e;
            }
        }
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
    if installed == 0 {
        Err(if last_err.is_empty() {
            "Failed to download Apple SF Pro fonts.".to_owned()
        } else {
            last_err
        })
    } else {
        broadcast_font_change();
        Ok(installed)
    }
}

fn download_font_http(url: &str, dst: &Path) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::remove_file(dst);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let curl_out = std::process::Command::new("curl.exe")
            .args([
                "-fsSL",
                "--retry",
                "2",
                "--retry-delay",
                "1",
                "--connect-timeout",
                "15",
                "--max-time",
                "120",
                "-A",
                "EssentialKit/0.4",
                "-o",
            ])
            .arg(dst)
            .arg(url)
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        if let Ok(out) = curl_out
            && out.status.success()
            && dst.is_file()
        {
            return Ok(());
        }

        let url_esc = url.replace('\'', "''");
        let dst_esc = dst.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'; \
             [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12; \
             Invoke-WebRequest -Uri '{url_esc}' -OutFile '{dst_esc}' -UseBasicParsing -TimeoutSec 120"
        );
        let out = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("PowerShell failed: {e}"))?;
        if out.status.success() && dst.is_file() {
            Ok(())
        } else {
            Err(format!("HTTP download failed for {url}"))
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (url, dst);
        Err("Font installation is only supported on Windows.".to_owned())
    }
}

fn register_user_font(file_name: &str, full_path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use std::os::windows::process::CommandExt;
        use windows::Win32::Graphics::Gdi::AddFontResourceW;
        use windows::core::PCWSTR;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let stem = Path::new(file_name)
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| file_name.to_owned());
        let kind_tag = if Path::new(file_name)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("otf"))
        {
            "OpenType"
        } else {
            "TrueType"
        };
        let val_name = format!("{stem} ({kind_tag})");
        let path_str = full_path.to_string_lossy().into_owned();
        let _ = std::process::Command::new("reg.exe")
            .args([
                "add",
                r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts",
                "/v",
                &val_name,
                "/t",
                "REG_SZ",
                "/d",
                &path_str,
                "/f",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        let path_w: Vec<u16> = std::ffi::OsStr::new(&path_str)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = AddFontResourceW(PCWSTR(path_w.as_ptr()));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (file_name, full_path);
    }
}

fn broadcast_font_change() {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, PostMessageW, WM_FONTCHANGE};
        unsafe {
            let _ = PostMessageW(HWND_BROADCAST, WM_FONTCHANGE, WPARAM(0), LPARAM(0));
        }
    }
}

use eframe::egui::{Context, FontData, FontDefinitions, FontFamily, FontTweak};

use super::{icon_font, theme::strong_family};

/// Weights for ordinary text, the best first.
const TEXT: [&str; 7] = ["regular", "book", "", "light", "extralight", "bold", "heavy"];
/// Weights for headings and selected items, the best first.
const STRONG: [&str; 6] = ["bold", "extrabold", "heavy", "black", "regular", ""];

/// Windows fallback fonts for CJK, aesthetic Unicode punctuation, and symbols
/// (matching OpenSound & OpenExplorer; Hiragino Sans GB leads for Japanese).
const FALLBACKS: [&str; 6] = [
    "hiragino-sans-gb.otf",
    "YuGothM.ttc",
    "meiryo.ttc",
    "msyh.ttc",
    "malgun.ttf",
    "seguisym.ttf",
];

/// The names of the Nexa files in use, for the settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub text: Option<String>,
    pub strong: Option<String>,
}

impl Found {
    pub fn is_nexa(&self) -> bool {
        self.text.is_some()
    }
}

/// Where Nexa can be: in RUMBLE's own folder, next to the program, or installed
/// in Windows for this user or for everyone.
pub fn places(own: &Path) -> Vec<PathBuf> {
    let mut places = vec![own.to_path_buf()];
    let program = std::env::current_exe().ok();
    places.extend(program.and_then(|file| Some(file.parent()?.join("fonts"))));
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    places.extend(
        variable("LOCALAPPDATA").map(|dir| dir.join("Microsoft").join("Windows").join("Fonts")),
    );
    places.extend(variable("WINDIR").map(|dir| dir.join("Fonts")));
    places
}

pub fn install(ctx: &Context, places: &[PathBuf]) -> Found {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    fonts.families.insert(strong_family(), fallback);

    let mut add = |family: FontFamily, name: &str, bytes: Vec<u8>, tweak: FontTweak| {
        let data = FontData::from_owned(bytes).tweak(tweak);
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
        fonts.families.entry(family).or_default().insert(0, name.to_owned());
    };
    if let Some(folder) = std::env::var_os("WINDIR").map(|dir| PathBuf::from(dir).join("Fonts")) {
        for (file, family) in [
            ("segoeui.ttf", FontFamily::Proportional),
            ("seguisb.ttf", strong_family()),
            ("consola.ttf", FontFamily::Monospace),
        ] {
            match read(&folder.join(file)) {
                Some(bytes) => add(family, file, bytes, FontTweak::default()),
                None if family == FontFamily::Monospace => {
                    if let Some(bytes) = read(&folder.join("segoeui.ttf")) {
                        add(family, "segoeui-mono.ttf", bytes, FontTweak::default());
                    }
                }
                None => tracing::info!(file, "using the built-in font instead"),
            }
        }
    }

    let mut found = Found::default();
    // Prefer Apple SF Pro everywhere (matching OpenSound & OpenExplorer), including Monospace
    // so numbers, timers, and paths never fall back to egui's bundled Hack font.
    let sf_regular = [
        "SF-Pro-Text-Regular.otf",
        "SF-Pro.ttf",
        "SF-PRO.TTF",
        "SF-Pro-Display-Regular.otf",
        "SF-Pro-Rounded-Regular.otf",
    ];
    let sf_strong = [
        "SF-Pro-Text-Semibold.otf",
        "SF-Pro-Display-Semibold.otf",
        "SF-Pro-Text-Bold.otf",
        "SF-Pro-Display-Bold.otf",
        "SF-Pro.ttf",
        "SF-PRO.TTF",
    ];
    let sf_mono = [
        "SF-Mono-Regular.otf",
        "SFMono-Regular.otf",
        "SF-Pro-Text-Regular.otf",
        "SF-Pro.ttf",
        "SF-PRO.TTF",
        "SF-Pro-Display-Regular.otf",
    ];
    let mut mono_found = None;
    for (family, candidates, slot) in [
        (FontFamily::Proportional, &sf_regular[..], &mut found.text),
        (strong_family(), &sf_strong[..], &mut found.strong),
        (FontFamily::Monospace, &sf_mono[..], &mut mono_found),
    ] {
        'sf: for cand in candidates {
            for place in places {
                let p = place.join(cand);
                if let Some(bytes) = read(&p) {
                    add(
                        family.clone(),
                        &format!("{cand} as {family}"),
                        bytes,
                        FontTweak::default(),
                    );
                    *slot = Some((*cand).to_owned());
                    break 'sf;
                }
            }
        }
    }

    if found.text.is_none() {
        let files = nexa_files(places);
        for (family, weights, name) in [
            (FontFamily::Proportional, &TEXT[..], &mut found.text),
            (strong_family(), &STRONG[..], &mut found.strong),
        ] {
            let mut wanted = weights.iter().flat_map(|weight| {
                files.iter().filter(move |(is, _)| is == weight).map(|(_, file)| file)
            });
            *name = wanted.find_map(|file| {
                let bytes = read(file)?;
                let name = file.file_name()?.to_string_lossy().into_owned();
                let tweak = FontTweak { y_offset_factor: 0.09, ..FontTweak::default() };
                add(family.clone(), &format!("{name} as {family}"), bytes, tweak);
                Some(name)
            });
        }
    }
    if found.is_nexa() {
        tracing::info!(?found, "using custom system font");
    }
    // Last: CJK, aesthetic Unicode punctuation, and symbols (e.g. Japanese kit names,
    // full-width stars, and egui's color-copy icon) across proportional, strong, and monospace.
    for file in FALLBACKS {
        for place in places {
            if let Some(bytes) = read(&place.join(file)) {
                fonts.font_data.insert(file.to_owned(), Arc::new(FontData::from_owned(bytes)));
                for family in [FontFamily::Proportional, strong_family(), FontFamily::Monospace] {
                    fonts.families.entry(family).or_default().push(file.to_owned());
                }
                break;
            }
        }
    }
    icon_font::add(ctx, &mut fonts, places);
    ctx.set_fonts(fonts);
    found
}

/// Every upright Nexa file with its weight, in the order of the places.
fn nexa_files(places: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut files = Vec::new();
    for place in places {
        let Ok(entries) = std::fs::read_dir(place) else { continue };
        let mut here: Vec<_> = entries
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                Some((weight(path.file_name()?.to_str()?)?, path))
            })
            .collect();
        // The order of a folder is up to the system.
        here.sort();
        files.append(&mut here);
    }
    files
}

/// The weight in a filename like `Nexa-ExtraLight.ttf`, or nothing if it is
/// another font. Relatives such as Nexa Script and Nexa Slab are other fonts.
fn weight(file: &str) -> Option<String> {
    let name = file.to_lowercase();
    let name = name.strip_suffix(".ttf").or_else(|| name.strip_suffix(".otf"))?;
    let rest: String = name.strip_prefix("nexa")?.chars().filter(|c| c.is_alphabetic()).collect();
    let weight = rest.trim_start_matches("trial").trim_start_matches("free");
    TEXT.iter().chain(&STRONG).any(|known| *known == weight).then(|| weight.to_owned())
}

/// Reads a font, but only if it is whole: egui stops the program for one that
/// isn't.
fn read(file: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(file).ok()?;
    match skrifa::FontRef::from_index(&bytes, 0) {
        Ok(_) => Some(bytes),
        Err(error) => {
            tracing::warn!(file = %file.display(), %error, "not a font");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_come_from_filenames() {
        for (file, expected) in [
            ("Nexa-ExtraLight.ttf", Some("extralight")),
            ("Nexa Bold.otf", Some("bold")),
            ("Nexa-Trial-Regular_0.ttf", Some("regular")),
            ("nexa.ttf", Some("")),
            ("Nexa-HeavyItalic.ttf", None),
            ("NexaScript-Heavy.ttf", None),
            ("Nexa Slab Bold.otf", None),
            ("Nexa-Heavy.txt", None),
            ("segoeui.ttf", None),
        ] {
            assert_eq!(weight(file).as_deref(), expected, "{file}");
        }
    }

    #[test]
    fn a_broken_font_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Nexa-Heavy.ttf"), "not a font").unwrap();
        let found = install(&Context::default(), &[dir.path().to_path_buf()]);
        assert_eq!(found, Found::default());
    }

    #[test]
    fn validates_sf_pro_headers_and_urls() {
        assert!(is_valid_font_header(b"OTTO\x00\x01"));
        assert!(is_valid_font_header(&[0x00, 0x01, 0x00, 0x00]));
        assert!(!is_valid_font_header(b"html"));
        assert_eq!(
            raw_font_url("SF-Pro-Text-Regular.otf"),
            "https://raw.githubusercontent.com/barracudagouda/San-Francisco-Pro-Fonts/master/SF-Pro-Text-Regular.otf"
        );
    }
}
