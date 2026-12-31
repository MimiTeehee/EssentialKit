//! In-app GitHub Releases self-updater for EssentialKit.
//!
//! Uses Windows' built-in WinHTTP stack (`winhttp.dll`) with zero extra crate
//! dependencies: checks the latest GitHub release on user request, verifies
//! downloaded binaries (PE header, byte size, and SHA-256 digest when provided
//! by GitHub), atomically swaps the executable in place when the install folder
//! is writable, or downloads & launches the installer when running from a
//! read-only location such as `Program Files`.

use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, Sender, TryRecvError, channel},
    },
    time::{Duration, Instant},
};

use eframe::egui;
use serde_json::Value;

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/MimiTeehee/EssentialKit/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/MimiTeehee/EssentialKit/releases";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MAX_API_BYTES: usize = 2 * 1024 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: String,
    pub html_url: String,
    pub notes: String,
    pub exe_asset: Option<ReleaseAsset>,
    pub setup_asset: Option<ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    Idle,
    Checking,
    UpToDate { checked_version: String },
    Available(ReleaseInfo),
    Downloading { release: ReleaseInfo, downloaded: u64, total: Option<u64> },
    Applying { version: String },
    Error(String),
}

enum UpdateEvent {
    CheckDone(Result<Option<ReleaseInfo>, String>),
    DownloadProgress { downloaded: u64, total: Option<u64> },
    Applying { version: String },
    ReadyToRestart { version: String },
    Failed(String),
    Cancelled,
}

pub struct UpdaterState {
    pub status: UpdateStatus,
    rx: Option<Receiver<UpdateEvent>>,
    cancel: Arc<AtomicBool>,
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self {
            status: UpdateStatus::Idle,
            rx: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl UpdaterState {
    pub fn start_check(&mut self, ctx: &egui::Context) {
        if matches!(
            self.status,
            UpdateStatus::Checking | UpdateStatus::Downloading { .. } | UpdateStatus::Applying { .. }
        ) {
            return;
        }
        self.status = UpdateStatus::Checking;
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("essentialkit-update-check".into())
            .spawn(move || {
                let res = check_for_update(CURRENT_VERSION);
                let _ = tx.send(UpdateEvent::CheckDone(res));
                ctx.request_repaint();
            })
            .ok();
    }

    pub fn start_download_and_apply(&mut self, release: ReleaseInfo, ctx: &egui::Context) {
        if matches!(
            self.status,
            UpdateStatus::Downloading { .. } | UpdateStatus::Applying { .. }
        ) {
            return;
        }
        let total = release.exe_asset.as_ref().map(|a| a.size).filter(|&s| s > 0);
        self.cancel.store(false, Ordering::Relaxed);
        self.status = UpdateStatus::Downloading { release: release.clone(), downloaded: 0, total };
        let (tx, rx) = channel();
        self.rx = Some(rx);
        let cancel = Arc::clone(&self.cancel);
        let ctx = ctx.clone();
        std::thread::Builder::new()
            .name("essentialkit-update-download".into())
            .spawn(move || {
                download_and_apply(release, cancel, tx, ctx);
            })
            .ok();
    }

    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Polls background update events. Returns `true` when the update is ready
    /// and the application window should close so the new build takes over.
    pub fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(rx) = self.rx.as_ref() else {
            return false;
        };
        let mut done = false;
        let mut should_close = false;
        let mut changed = false;

        loop {
            match rx.try_recv() {
                Ok(UpdateEvent::CheckDone(Ok(Some(info)))) => {
                    self.status = UpdateStatus::Available(info);
                    done = true;
                    changed = true;
                }
                Ok(UpdateEvent::CheckDone(Ok(None))) => {
                    self.status =
                        UpdateStatus::UpToDate { checked_version: CURRENT_VERSION.to_owned() };
                    done = true;
                    changed = true;
                }
                Ok(UpdateEvent::CheckDone(Err(err))) => {
                    self.status = UpdateStatus::Error(err);
                    done = true;
                    changed = true;
                }
                Ok(UpdateEvent::DownloadProgress { downloaded, total }) => {
                    if let UpdateStatus::Downloading {
                        downloaded: cur,
                        total: cur_total,
                        ..
                    } = &mut self.status
                    {
                        *cur = downloaded;
                        if total.is_some() {
                            *cur_total = total;
                        }
                        changed = true;
                    }
                }
                Ok(UpdateEvent::Applying { version }) => {
                    self.status = UpdateStatus::Applying { version };
                    changed = true;
                }
                Ok(UpdateEvent::ReadyToRestart { version }) => {
                    self.status = UpdateStatus::Applying { version };
                    should_close = true;
                    done = true;
                    changed = true;
                }
                Ok(UpdateEvent::Failed(err)) => {
                    self.status = UpdateStatus::Error(err);
                    done = true;
                    changed = true;
                }
                Ok(UpdateEvent::Cancelled) => {
                    self.status = UpdateStatus::Idle;
                    done = true;
                    changed = true;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if matches!(
                        self.status,
                        UpdateStatus::Checking
                            | UpdateStatus::Downloading { .. }
                            | UpdateStatus::Applying { .. }
                    ) {
                        self.status = UpdateStatus::Error("Update task stopped unexpectedly.".into());
                    }
                    done = true;
                    changed = true;
                    break;
                }
            }
        }

        if done {
            self.rx = None;
        }
        if changed {
            ctx.request_repaint();
        }
        should_close
    }
}

fn check_for_update(current_version: &str) -> Result<Option<ReleaseInfo>, String> {
    let headers = format!(
        "Accept: application/vnd.github+json\r\nUser-Agent: EssentialKit/{current_version}\r\n"
    );
    let body = http_get_to_vec(RELEASES_API_URL, &headers, MAX_API_BYTES)?;
    let text = String::from_utf8(body).map_err(|_| "GitHub returned invalid UTF-8.".to_owned())?;
    let info = parse_release_json(&text)?;
    if is_newer_version(&info.version, current_version) {
        Ok(Some(info))
    } else {
        Ok(None)
    }
}

fn download_and_apply(
    release: ReleaseInfo,
    cancel: Arc<AtomicBool>,
    tx: Sender<UpdateEvent>,
    ctx: egui::Context,
) {
    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            let _ = tx.send(UpdateEvent::Failed(format!("Could not locate current executable: {e}")));
            ctx.request_repaint();
            return;
        }
    };
    let Some(exe_dir) = current_exe.parent() else {
        let _ = tx.send(UpdateEvent::Failed("Current executable has no parent directory.".into()));
        ctx.request_repaint();
        return;
    };

    let writable = is_dir_writable(exe_dir);
    let mut last_report = Instant::now() - PROGRESS_INTERVAL;

    if writable {
        let Some(asset) = release.exe_asset.as_ref() else {
            let _ = tx.send(UpdateEvent::Failed(
                "This release does not include EssentialKit.exe.".into(),
            ));
            ctx.request_repaint();
            return;
        };
        let staged = exe_dir.join("EssentialKit.exe.download");
        let download_res = http_download_to_file(&asset.download_url, &staged, &cancel, |dl, tot| {
            if last_report.elapsed() >= PROGRESS_INTERVAL || tot.is_some_and(|t| dl >= t) {
                last_report = Instant::now();
                let _ = tx.send(UpdateEvent::DownloadProgress { downloaded: dl, total: tot });
                ctx.request_repaint();
            }
        });
        let (written, sha256_hex) = match download_res {
            Ok(v) => v,
            Err(err) if err == CANCELLED_SENTINEL => {
                let _ = fs::remove_file(&staged);
                let _ = tx.send(UpdateEvent::Cancelled);
                ctx.request_repaint();
                return;
            }
            Err(err) => {
                let _ = fs::remove_file(&staged);
                let _ = tx.send(UpdateEvent::Failed(err));
                ctx.request_repaint();
                return;
            }
        };

        if let Err(err) = verify_downloaded_exe(&staged, written, &sha256_hex, asset) {
            let _ = fs::remove_file(&staged);
            let _ = tx.send(UpdateEvent::Failed(err));
            ctx.request_repaint();
            return;
        }

        let _ = tx.send(UpdateEvent::Applying { version: release.version.clone() });
        ctx.request_repaint();

        crate::utils::fl_startup::stop_watcher();
        std::thread::sleep(Duration::from_millis(100));

        let old_path = match apply_staged_binary(&current_exe, &staged) {
            Ok(p) => p,
            Err(err) => {
                let _ = fs::remove_file(&staged);
                let _ = tx.send(UpdateEvent::Failed(format!("Could not replace executable: {err}")));
                ctx.request_repaint();
                return;
            }
        };

        if let Err(err) = std::process::Command::new(&current_exe)
            .arg("--cleanup-old")
            .arg(&old_path)
            .spawn()
        {
            let _ = tx.send(UpdateEvent::Failed(format!(
                "Updated on disk, but failed to restart: {err}"
            )));
            ctx.request_repaint();
            return;
        }
        let _ = tx.send(UpdateEvent::ReadyToRestart { version: release.version });
        ctx.request_repaint();
    } else if let Some(setup) = release.setup_asset.as_ref() {
        let dest = std::env::temp_dir().join(format!("EssentialKit-Setup-{}.exe", release.version));
        let download_res = http_download_to_file(&setup.download_url, &dest, &cancel, |dl, tot| {
            if last_report.elapsed() >= PROGRESS_INTERVAL || tot.is_some_and(|t| dl >= t) {
                last_report = Instant::now();
                let _ = tx.send(UpdateEvent::DownloadProgress { downloaded: dl, total: tot });
                ctx.request_repaint();
            }
        });
        let (written, sha256_hex) = match download_res {
            Ok(v) => v,
            Err(err) if err == CANCELLED_SENTINEL => {
                let _ = fs::remove_file(&dest);
                let _ = tx.send(UpdateEvent::Cancelled);
                ctx.request_repaint();
                return;
            }
            Err(err) => {
                let _ = fs::remove_file(&dest);
                let _ = tx.send(UpdateEvent::Failed(err));
                ctx.request_repaint();
                return;
            }
        };
        if let Err(err) = verify_downloaded_exe(&dest, written, &sha256_hex, setup) {
            let _ = fs::remove_file(&dest);
            let _ = tx.send(UpdateEvent::Failed(err));
            ctx.request_repaint();
            return;
        }
        let _ = tx.send(UpdateEvent::Applying { version: release.version.clone() });
        ctx.request_repaint();
        crate::utils::fl_startup::stop_watcher();
        if let Err(err) = open_shell_path(&dest) {
            let _ = tx.send(UpdateEvent::Failed(format!("Could not launch installer: {err}")));
            ctx.request_repaint();
            return;
        }
        let _ = tx.send(UpdateEvent::ReadyToRestart { version: release.version });
        ctx.request_repaint();
    } else {
        let _ = tx.send(UpdateEvent::Failed(
            "Install folder is read-only and this release has no Setup installer. Please download from GitHub Releases."
                .into(),
        ));
        ctx.request_repaint();
    }
}

const CANCELLED_SENTINEL: &str = "__essentialkit_cancelled__";

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".essentialkit_write_probe.{}", std::process::id()));
    match File::create(&probe) {
        Ok(f) => {
            drop(f);
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn verify_downloaded_exe(
    path: &Path,
    written: u64,
    sha256_hex: &str,
    asset: &ReleaseAsset,
) -> Result<(), String> {
    if written < 2 {
        return Err("Downloaded file is empty or truncated.".into());
    }
    if asset.size > 0 && written != asset.size {
        return Err(format!(
            "Downloaded size mismatch (expected {} bytes, got {written} bytes).",
            asset.size
        ));
    }
    let mut magic = [0u8; 2];
    {
        use std::io::Read;
        let mut f = File::open(path).map_err(|e| format!("Could not read download: {e}"))?;
        f.read_exact(&mut magic).map_err(|e| format!("Could not read download header: {e}"))?;
    }
    if &magic != b"MZ" {
        return Err("Downloaded file is not a valid Windows executable.".into());
    }
    if let Some(expected) = asset.sha256.as_deref()
        && !expected.eq_ignore_ascii_case(sha256_hex)
    {
        return Err("SHA-256 verification failed for downloaded file.".into());
    }
    Ok(())
}

/// Atomically swaps `current_exe` out to a `.old` backup and moves `staged_exe`
/// into `current_exe`, rolling back if the second rename fails.
pub fn apply_staged_binary(current_exe: &Path, staged_exe: &Path) -> io::Result<PathBuf> {
    let file_name = current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("EssentialKit.exe");
    let dir = current_exe.parent().unwrap_or_else(|| Path::new("."));
    let mut old_path = dir.join(format!("{file_name}.old"));
    if old_path.exists() && fs::remove_file(&old_path).is_err() {
        old_path = dir.join(format!("{file_name}.old.{}", std::process::id()));
    }

    fs::rename(current_exe, &old_path)?;
    if let Err(err) = fs::rename(staged_exe, current_exe) {
        let _ = fs::rename(&old_path, current_exe);
        return Err(err);
    }
    Ok(old_path)
}

/// Spawns a short-lived background thread to delete an old binary once the
/// previous process exits.
pub fn cleanup_old_binary_async(old_path: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("essentialkit-cleanup-old".into())
        .spawn(move || {
            for _ in 0..25 {
                if !old_path.exists() || fs::remove_file(&old_path).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        });
}

/// Best-effort cleanup of leftover `.old` / `.download` files beside the
/// current executable on startup.
pub fn cleanup_stale_old_beside_exe() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    let exe_name = exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("EssentialKit.exe")
        .to_ascii_lowercase();
    let old_prefix = format!("{exe_name}.old");
    let dl_name = format!("{exe_name}.download");
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if name == dl_name || name == old_prefix || name.starts_with(&format!("{old_prefix}."))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Parses `v1.2.3`, `1.2.3-beta.1`, or `1.2.3+meta` into `(major, minor, patch)`.
pub fn parse_semver(tag: &str) -> Option<(u64, u64, u64)> {
    let trimmed = tag.trim();
    let stripped = trimmed.strip_prefix('v').or_else(|| trimmed.strip_prefix('V')).unwrap_or(trimmed);
    let core = stripped.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

fn is_prerelease(tag: &str) -> bool {
    let stripped =
        tag.trim().strip_prefix('v').or_else(|| tag.trim().strip_prefix('V')).unwrap_or(tag.trim());
    stripped.split('+').next().is_some_and(|s| s.contains('-'))
}

/// Returns `true` when `latest` is strictly newer than `current`.
pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => {
            l > c || (l == c && !is_prerelease(latest) && is_prerelease(current))
        }
        _ => false,
    }
}

/// Strictly validates and splits an `https://` URL into `(host, port, path_and_query)`.
pub fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let url = url.trim();
    if url.bytes().any(|b| b < 0x20 || b == 0x7F || b == b' ') {
        return Err("URL contains invalid control or whitespace characters.".into());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "Only https:// URLs are allowed.".to_owned())?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err("URL has an invalid host.".into());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        if h.is_empty() {
            return Err("URL has an empty host.".into());
        }
        let port = p.parse::<u16>().map_err(|_| "URL has an invalid port.".to_owned())?;
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), 443u16)
    };
    if host.is_empty() {
        return Err("URL has an empty host.".into());
    }
    Ok((host, port, path.to_owned()))
}

/// Parses the JSON returned by GitHub's `/releases/latest` endpoint.
pub fn parse_release_json(json: &str) -> Result<ReleaseInfo, String> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| format!("Could not parse release data: {e}"))?;
    let tag = root
        .get("tag_name")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "Release response is missing tag_name.".to_owned())?
        .trim()
        .to_owned();
    let version = tag
        .strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(&tag)
        .to_owned();
    let html_url = root
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or(RELEASES_PAGE_URL)
        .to_owned();
    let notes = root.get("body").and_then(Value::as_str).unwrap_or("").trim().to_owned();

    let mut exe_asset = None;
    let mut setup_asset = None;
    if let Some(assets) = root.get("assets").and_then(Value::as_array) {
        for item in assets {
            let Some(name) = item.get("name").and_then(Value::as_str) else { continue };
            let Some(download_url) =
                item.get("browser_download_url").and_then(Value::as_str)
            else {
                continue;
            };
            let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
            let sha256 = item
                .get("digest")
                .and_then(Value::as_str)
                .and_then(|d| d.strip_prefix("sha256:").or(Some(d)))
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_ascii_lowercase);
            let asset = ReleaseAsset {
                name: name.to_owned(),
                download_url: download_url.to_owned(),
                size,
                sha256,
            };
            let lower = name.to_ascii_lowercase();
            if lower == "essentialkit.exe" {
                exe_asset = Some(asset);
            } else if lower.ends_with(".exe") && lower.contains("setup") {
                setup_asset = Some(asset);
            }
        }
    }

    Ok(ReleaseInfo { tag, version, html_url, notes, exe_asset, setup_asset })
}

/// Opens an `https://` URL in the user's default browser.
pub fn open_url(url: &str) {
    if parse_https_url(url).is_err() {
        return;
    }
    let _ = open_shell_target(url);
}

fn open_shell_path(path: &Path) -> Result<(), String> {
    open_shell_target(&path.to_string_lossy())
}

#[cfg(windows)]
fn open_shell_target(target: &str) -> Result<(), String> {
    use windows::{
        Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
        core::PCWSTR,
    };
    let verb = to_wide("open");
    let target_w = to_wide(target);
    let res = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(target_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if res.0 as isize <= 32 {
        Err(format!("ShellExecuteW failed with code {}", res.0 as isize))
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn open_shell_target(_target: &str) -> Result<(), String> {
    Err("Opening external targets is only implemented on Windows.".into())
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
struct WinHttpHandle(*mut core::ffi::c_void);

#[cfg(windows)]
impl WinHttpHandle {
    fn new(raw: *mut core::ffi::c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }
}

#[cfg(windows)]
impl Drop for WinHttpHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn open_winhttp_request(
    url: &str,
    extra_headers: &str,
) -> Result<(WinHttpHandle, WinHttpHandle, WinHttpHandle), String> {
    use windows::{
        Win32::Networking::WinHttp::{
            WINHTTP_ACCESS_TYPE, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
            WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
            WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpConnect, WinHttpOpen,
            WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReceiveResponse, WinHttpSendRequest,
            WinHttpSetOption, WinHttpSetTimeouts,
        },
        core::PCWSTR,
    };

    let (host, port, path) = parse_https_url(url)?;
    let agent = to_wide(&format!("EssentialKit/{CURRENT_VERSION}"));

    let session_raw = unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    };
    let session_raw = if session_raw.is_null() {
        unsafe {
            WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE(0),
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        }
    } else {
        session_raw
    };
    let session = WinHttpHandle::new(session_raw)
        .ok_or_else(|| "Could not initialize Windows HTTP session.".to_owned())?;

    unsafe {
        let _ = WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 60_000);
    }

    let host_w = to_wide(&host);
    let conn = WinHttpHandle::new(unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), port, 0) })
        .ok_or_else(|| format!("Could not connect to {host}."))?;

    let verb_w = to_wide("GET");
    let path_w = to_wide(&path);
    let req = WinHttpHandle::new(unsafe {
        WinHttpOpenRequest(
            conn.0,
            PCWSTR(verb_w.as_ptr()),
            PCWSTR(path_w.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    })
    .ok_or_else(|| "Could not open HTTPS request.".to_owned())?;

    let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_le_bytes();
    unsafe {
        let _ = WinHttpSetOption(Some(req.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&policy));
    }

    let headers_w: Option<Vec<u16>> = if extra_headers.is_empty() {
        None
    } else {
        // WinHttpSendRequest takes slice length without a trailing NUL.
        Some(extra_headers.encode_utf16().collect())
    };
    unsafe {
        WinHttpSendRequest(req.0, headers_w.as_deref(), None, 0, 0, 0)
            .map_err(|e| format!("Network request failed: {e}"))?;
        WinHttpReceiveResponse(req.0, std::ptr::null_mut())
            .map_err(|e| format!("No response from server: {e}"))?;
    }

    let mut status: u32 = 0;
    let mut len: u32 = std::mem::size_of::<u32>() as u32;
    let mut index: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut len,
            &mut index,
        )
        .map_err(|e| format!("Could not read HTTP status: {e}"))?;
    }
    match status {
        200 => Ok((session, conn, req)),
        403 | 429 => Err("GitHub rate limit reached. Try again later.".into()),
        404 => Err("No published release was found on GitHub.".into()),
        code => Err(format!("Server returned HTTP {code}.")),
    }
}

#[cfg(windows)]
fn query_content_length(req: *mut core::ffi::c_void) -> Option<u64> {
    use windows::{
        Win32::Networking::WinHttp::{
            WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER64, WinHttpQueryHeaders,
        },
        core::PCWSTR,
    };
    let mut total: u64 = 0;
    let mut len: u32 = std::mem::size_of::<u64>() as u32;
    let mut index: u32 = 0;
    unsafe {
        WinHttpQueryHeaders(
            req,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
            PCWSTR::null(),
            Some((&mut total as *mut u64).cast()),
            &mut len,
            &mut index,
        )
        .ok()?;
    }
    (total > 0).then_some(total)
}

#[cfg(windows)]
fn http_get_to_vec(url: &str, extra_headers: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    use windows::Win32::Networking::WinHttp::WinHttpReadData;

    let (_session, _conn, req) = open_winhttp_request(url, extra_headers)?;
    let mut out = Vec::new();
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let mut read: u32 = 0;
        unsafe {
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
                .map_err(|e| format!("Failed reading response: {e}"))?;
        }
        if read == 0 {
            break;
        }
        if out.len().saturating_add(read as usize) > max_bytes {
            return Err("Release response exceeded size limit.".into());
        }
        out.extend_from_slice(&buf[..read as usize]);
    }
    Ok(out)
}

#[cfg(windows)]
fn http_download_to_file(
    url: &str,
    dest: &Path,
    cancel: &AtomicBool,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<(u64, String), String> {
    use windows::Win32::Networking::WinHttp::WinHttpReadData;

    let headers = format!("User-Agent: EssentialKit/{CURRENT_VERSION}\r\n");
    let (_session, _conn, req) = open_winhttp_request(url, &headers)?;
    let total = query_content_length(req.0);

    let mut file =
        File::create(dest).map_err(|e| format!("Could not create download file: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    let mut written: u64 = 0;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED_SENTINEL.to_owned());
        }
        let mut read: u32 = 0;
        unsafe {
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
                .map_err(|e| format!("Download interrupted: {e}"))?;
        }
        if read == 0 {
            break;
        }
        let chunk = &buf[..read as usize];
        file.write_all(chunk).map_err(|e| format!("Could not write download: {e}"))?;
        hasher.update(chunk);
        written = written.saturating_add(read as u64);
        on_progress(written, total);
    }
    file.flush().map_err(|e| format!("Could not flush download: {e}"))?;
    Ok((written, hasher.finalize_hex()))
}

#[cfg(not(windows))]
fn http_get_to_vec(_url: &str, _extra_headers: &str, _max_bytes: usize) -> Result<Vec<u8>, String> {
    Err("In-app updates are only supported on Windows.".into())
}

#[cfg(not(windows))]
fn http_download_to_file(
    _url: &str,
    _dest: &Path,
    _cancel: &AtomicBool,
    _on_progress: impl FnMut(u64, Option<u64>),
) -> Result<(u64, String), String> {
    Err("In-app updates are only supported on Windows.".into())
}

/// Minimal pure-Rust FIPS 180-4 SHA-256 hasher (zero external dependencies).
pub struct Sha256 {
    state: [u32; 8],
    bit_len: u64,
    buf: [u8; 64],
    buf_len: usize,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    const H0: [u32; 8] = [
        0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a,
        0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
    ];
    const K: [u32; 64] = [
        0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
        0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
        0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
        0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
        0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
        0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
        0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
        0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
    ];

    pub const fn new() -> Self {
        Self { state: Self::H0, bit_len: 0, buf: [0; 64], buf_len: 0 }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.bit_len = self.bit_len.wrapping_add((data.len() as u64).wrapping_mul(8));
        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            let take = data.len().min(need);
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let block: [u8; 64] = data[..64].try_into().unwrap();
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    pub fn finalize_hex(mut self) -> String {
        let bit_len = self.bit_len;
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);

        let mut hex = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{word:08x}");
        }
        hex
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, chunk) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(Self::K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_comparison() {
        assert_eq!(parse_semver("v0.4.2"), Some((0, 4, 2)));
        assert_eq!(parse_semver("V1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_semver("1.2.3-beta.1+build"), Some((1, 2, 3)));
        assert_eq!(parse_semver("1.2"), None);
        assert_eq!(parse_semver("not-a-version"), None);

        assert!(is_newer_version("v0.4.2", "0.4.1"));
        assert!(is_newer_version("1.0.0", "0.9.9"));
        assert!(is_newer_version("0.4.2", "0.4.2-rc.1"));
        assert!(!is_newer_version("v0.4.1", "0.4.1"));
        assert!(!is_newer_version("v0.4.0", "0.4.1"));
        assert!(!is_newer_version("0.4.2-rc.1", "0.4.2"));
    }

    #[test]
    fn https_url_validation() {
        assert_eq!(
            parse_https_url("https://api.github.com/repos/a/b/releases/latest").unwrap(),
            ("api.github.com".into(), 443, "/repos/a/b/releases/latest".into())
        );
        assert_eq!(
            parse_https_url("https://example.com:8443/file.exe?x=1").unwrap(),
            ("example.com".into(), 8443, "/file.exe?x=1".into())
        );
        assert_eq!(
            parse_https_url("https://example.com").unwrap(),
            ("example.com".into(), 443, "/".into())
        );
        assert!(parse_https_url("http://example.com/a").is_err());
        assert!(parse_https_url("https://").is_err());
        assert!(parse_https_url("https://user@example.com/a").is_err());
        assert!(parse_https_url("https://example.com/a b").is_err());
    }

    #[test]
    fn release_json_parses_exe_and_setup_assets() {
        let digest = "a".repeat(64);
        let json = format!(
            r#"{{
                "tag_name": "v0.4.2",
                "html_url": "https://github.com/MimiTeehee/EssentialKit/releases/tag/v0.4.2",
                "body": "Updater and installer.",
                "assets": [
                    {{
                        "name": "EssentialKit.exe",
                        "browser_download_url": "https://github.com/MimiTeehee/EssentialKit/releases/download/v0.4.2/EssentialKit.exe",
                        "size": 123456,
                        "digest": "sha256:{digest}"
                    }},
                    {{
                        "name": "EssentialKit-v0.4.2-Setup.exe",
                        "browser_download_url": "https://github.com/MimiTeehee/EssentialKit/releases/download/v0.4.2/EssentialKit-v0.4.2-Setup.exe",
                        "size": 654321
                    }},
                    {{
                        "name": "EssentialKit-v0.4.2-windows-x64.zip",
                        "browser_download_url": "https://github.com/MimiTeehee/EssentialKit/releases/download/v0.4.2/EssentialKit-v0.4.2-windows-x64.zip",
                        "size": 222222
                    }}
                ]
            }}"#
        );
        let info = parse_release_json(&json).unwrap();
        assert_eq!(info.tag, "v0.4.2");
        assert_eq!(info.version, "0.4.2");
        assert_eq!(info.notes, "Updater and installer.");
        let exe = info.exe_asset.unwrap();
        assert_eq!(exe.name, "EssentialKit.exe");
        assert_eq!(exe.size, 123456);
        assert_eq!(exe.sha256.as_deref(), Some(digest.as_str()));
        let setup = info.setup_asset.unwrap();
        assert_eq!(setup.name, "EssentialKit-v0.4.2-Setup.exe");
        assert_eq!(setup.size, 654321);
        assert!(setup.sha256.is_none());
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        let hash = |s: &str| {
            let mut h = Sha256::new();
            h.update(s.as_bytes());
            h.finalize_hex()
        };
        assert_eq!(
            hash(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hash("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash("abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn staged_binary_swap_and_rollback() {
        let dir = tempfile::tempdir().unwrap();
        let current = dir.path().join("EssentialKit.exe");
        let staged = dir.path().join("EssentialKit.exe.download");
        fs::write(&current, b"old-binary").unwrap();
        fs::write(&staged, b"new-binary").unwrap();

        let old = apply_staged_binary(&current, &staged).unwrap();
        assert_eq!(fs::read(&current).unwrap(), b"new-binary");
        assert_eq!(fs::read(&old).unwrap(), b"old-binary");
        assert!(!staged.exists());

        // Rollback when staged file does not exist.
        let missing = dir.path().join("missing.download");
        assert!(apply_staged_binary(&current, &missing).is_err());
        assert_eq!(fs::read(&current).unwrap(), b"new-binary");
    }
}
