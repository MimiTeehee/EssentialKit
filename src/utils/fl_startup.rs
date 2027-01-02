//! Opt-in background watcher that launches EssentialKit automatically when FL Studio opens.
//!
//! Uses pure Win32 APIs (`CreateToolhelp32Snapshot`, named mutex/event, and `HKCU\...\Run`)
//! with zero background shells or flashing console windows.

use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(windows)]
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_VALUE_NAME: &str = "EssentialKitFLWatcher";
#[cfg(windows)]
const WATCHER_MUTEX_NAME: &str = "Local\\EssentialKitFlWatcherMutex";
#[cfg(windows)]
const WATCHER_STOP_EVENT: &str = "Local\\EssentialKitFlWatcherStop";
#[cfg(windows)]
const GUI_MUTEX_NAME: &str = "Local\\EssentialKitGuiRunning";

/// Detects the installed FL Studio executable (`FL64.exe`), if present.
pub fn detect_fl_studio_exe() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        if let Some(p) = read_fl_registry_path() {
            return Some(p);
        }
        let base = Path::new(r"C:\Program Files\Image-Line");
        if let Ok(entries) = std::fs::read_dir(base) {
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path().join("FL64.exe"))
                .filter(|p| p.is_file())
                .collect();
            found.sort();
            if let Some(latest) = found.pop() {
                return Some(latest);
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Holds a process-lifetime marker mutex indicating the EssentialKit GUI is running.
pub struct GuiInstanceGuard {
    #[cfg(windows)]
    handle: windows::Win32::Foundation::HANDLE,
}

impl GuiInstanceGuard {
    pub fn acquire() -> Self {
        #[cfg(windows)]
        {
            let name = to_wide(GUI_MUTEX_NAME);
            let handle = unsafe {
                windows::Win32::System::Threading::CreateMutexW(
                    None,
                    true,
                    windows::core::PCWSTR(name.as_ptr()),
                )
                .unwrap_or_default()
            };
            Self { handle }
        }
        #[cfg(not(windows))]
        {
            Self {}
        }
    }
}

impl Drop for GuiInstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            if !self.handle.is_invalid() && !self.handle.0.is_null() {
                let _ = windows::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

/// Registers or unregisters the opt-in FL Studio startup watcher in `HKCU\...\Run`
/// and starts/stops the live watcher process accordingly.
pub fn sync_startup_registration(enabled: bool, exe_path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
            RegSetValueExW,
        };

        let subkey = to_wide(RUN_SUBKEY);
        let val_name = to_wide(RUN_VALUE_NAME);
        unsafe {
            let mut hkey = std::ptr::null_mut();
            let status = RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey);
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            if enabled {
                let cmd = format!("\"{}\" --fl-watcher", exe_path.display());
                let data = to_wide(&cmd);
                let byte_len = (data.len() * 2) as u32;
                let res = RegSetValueExW(
                    hkey,
                    val_name.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast(),
                    byte_len,
                );
                RegCloseKey(hkey);
                if res != 0 {
                    return Err(io::Error::from_raw_os_error(res as i32));
                }
            } else {
                let _ = RegDeleteValueW(hkey, val_name.as_ptr());
                RegCloseKey(hkey);
            }
        }

        if enabled {
            if !is_named_mutex_held(WATCHER_MUTEX_NAME) {
                const DETACHED_PROCESS: u32 = 0x0000_0008;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let _ = std::process::Command::new(exe_path)
                    .arg("--fl-watcher")
                    .creation_flags(DETACHED_PROCESS | CREATE_NO_WINDOW)
                    .spawn();
            }
        } else {
            signal_stop_event();
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (enabled, exe_path);
        Ok(())
    }
}

/// Signals any running `--fl-watcher` background process to exit cleanly.
pub fn stop_watcher() {
    #[cfg(windows)]
    signal_stop_event();
}

/// Runs the lightweight background watcher loop (`--fl-watcher`).
/// Exits immediately if another watcher is running or when signaled to stop.
pub fn run_fl_watcher_loop() {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, WAIT_OBJECT_0},
            System::Threading::{CreateEventW, CreateMutexW, WaitForSingleObject},
        };

        let mutex_name = to_wide(WATCHER_MUTEX_NAME);
        let mutex = unsafe {
            CreateMutexW(None, true, windows::core::PCWSTR(mutex_name.as_ptr())).unwrap_or_default()
        };
        if mutex.is_invalid() || mutex.0.is_null() {
            return;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(mutex);
            }
            return;
        }

        let stop_name = to_wide(WATCHER_STOP_EVENT);
        let stop_ev = unsafe {
            CreateEventW(None, true, false, windows::core::PCWSTR(stop_name.as_ptr()))
                .unwrap_or_default()
        };

        let mut fl_was_running = is_fl_studio_running();
        let current_exe = std::env::current_exe().ok();

        loop {
            let wait = if !stop_ev.is_invalid() && !stop_ev.0.is_null() {
                unsafe { WaitForSingleObject(stop_ev, 2500) }
            } else {
                std::thread::sleep(std::time::Duration::from_millis(2500));
                windows::Win32::Foundation::WAIT_TIMEOUT
            };
            if wait == WAIT_OBJECT_0 {
                break;
            }

            let fl_now = is_fl_studio_running();
            if fl_now && !fl_was_running && !is_named_mutex_held(GUI_MUTEX_NAME)
                && let Some(ref exe) = current_exe
            {
                let _ = std::process::Command::new(exe).spawn();
            }
            fl_was_running = fl_now;
        }

        unsafe {
            if !stop_ev.is_invalid() && !stop_ev.0.is_null() {
                let _ = CloseHandle(stop_ev);
            }
            let _ = CloseHandle(mutex);
        }
    }
}

#[cfg(windows)]
fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn read_fl_registry_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };

    let subkeys = [
        (HKEY_CURRENT_USER, r"Software\Image-Line\Shared\Paths"),
        (HKEY_LOCAL_MACHINE, r"Software\Image-Line\Shared\Paths"),
        (HKEY_LOCAL_MACHINE, r"SOFTWARE\WOW6432Node\Image-Line\Shared\Paths"),
    ];
    let val_name = to_wide("FL Studio");
    for (root, sub) in subkeys {
        let sub_w = to_wide(sub);
        unsafe {
            let mut hkey = std::ptr::null_mut();
            if RegOpenKeyExW(root, sub_w.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
                continue;
            }
            let mut size = 0u32;
            let mut typ = 0u32;
            let q = RegQueryValueExW(
                hkey,
                val_name.as_ptr(),
                std::ptr::null_mut(),
                &mut typ,
                std::ptr::null_mut(),
                &mut size,
            );
            if q == 0 && size >= 2 {
                let mut buf = vec![0u16; (size as usize).div_ceil(2)];
                let q2 = RegQueryValueExW(
                    hkey,
                    val_name.as_ptr(),
                    std::ptr::null_mut(),
                    &mut typ,
                    buf.as_mut_ptr().cast(),
                    &mut size,
                );
                RegCloseKey(hkey);
                if q2 == 0 {
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    let path = PathBuf::from(String::from_utf16_lossy(&buf[..end]).trim());
                    if path.is_file() {
                        return Some(path);
                    }
                }
            } else {
                RegCloseKey(hkey);
            }
        }
    }
    None
}

#[cfg(windows)]
fn is_named_mutex_held(name: &str) -> bool {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE},
    };
    let wide = to_wide(name);
    unsafe {
        if let Ok(h) = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, windows::core::PCWSTR(wide.as_ptr()))
            && !h.is_invalid()
            && !h.0.is_null()
        {
            let _ = CloseHandle(h);
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn signal_stop_event() {
    use windows::Win32::{
        Foundation::CloseHandle,
        System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent},
    };
    let wide = to_wide(WATCHER_STOP_EVENT);
    unsafe {
        if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, windows::core::PCWSTR(wide.as_ptr()))
            && !ev.is_invalid()
            && !ev.0.is_null()
        {
            let _ = SetEvent(ev);
            let _ = CloseHandle(ev);
        }
    }
}

#[cfg(windows)]
fn eq_utf16_ascii_ci(wide: &[u16], ascii_lower: &str) -> bool {
    let bytes = ascii_lower.as_bytes();
    if wide.len() != bytes.len() {
        return false;
    }
    wide.iter()
        .zip(bytes.iter())
        .all(|(&w, &b)| w <= 0x7F && (w as u8).to_ascii_lowercase() == b)
}

#[cfg(windows)]
fn is_fl_studio_running() -> bool {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
        UI::WindowsAndMessaging::FindWindowW,
    };

    // Fast path: check FL Studio's main window class without taking a ToolHelp snapshot.
    const FL_CLASS: &[u16] = &[
        b'T' as u16, b'F' as u16, b'r' as u16, b'u' as u16, b'i' as u16, b't' as u16, b'y' as u16,
        b'L' as u16, b'o' as u16, b'o' as u16, b'p' as u16, b's' as u16, b'M' as u16, b'a' as u16,
        b'i' as u16, b'n' as u16, b'F' as u16, b'o' as u16, b'r' as u16, b'm' as u16, 0,
    ];
    unsafe {
        if !FindWindowW(FL_CLASS.as_ptr(), std::ptr::null()).is_null() {
            return true;
        }
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = &entry.szExeFile[..len];
                if eq_utf16_ascii_ci(name, "fl64.exe")
                    || eq_utf16_ascii_ci(name, "fl.exe")
                    || eq_utf16_ascii_ci(name, "fl64 (scaled).exe")
                {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}
