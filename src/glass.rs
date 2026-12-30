//! Frameless Win32 window styling, Win11 DWM rounded corners, monitor geometry,
//! and desktop wallpaper + behind-window backdrop loading (ported from OpenExplorer).

#[derive(Debug, Clone, Copy)]
pub struct WindowMonitorGeometry {
    /// Physical desktop pixel coordinates of window client `(0, 0)`.
    pub client_origin: [f32; 2],
    /// Active monitor physical desktop rect `[left, top, width, height]`.
    pub monitor_rect: [f32; 4],
}

impl Default for WindowMonitorGeometry {
    fn default() -> Self {
        Self {
            client_origin: [0.0, 0.0],
            monitor_rect: [0.0, 0.0, 1920.0, 1080.0],
        }
    }
}

#[derive(Clone)]
pub struct DecodedWallpaper {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Chromatically weighted linear average in sRGB `[0..1]` for macOS Tahoe subtle window tint.
    pub avg_srgb: [f32; 3],
    pub signature: (String, u64),
}

#[cfg(windows)]
mod win_glass {
    use super::{DecodedWallpaper, WindowMonitorGeometry};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, GWL_STYLE, GWLP_WNDPROC, GetWindowLongPtrW, SPI_GETDESKWALLPAPER,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetPropW, SetWindowLongPtrW, SetWindowPos,
        SystemParametersInfoW, WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_NCACTIVATE, WM_NCCALCSIZE,
        WM_NCPAINT, WM_SETTINGCHANGE, WNDPROC, WS_BORDER, WS_CAPTION, WS_CLIPCHILDREN,
        WS_CLIPSIBLINGS, WS_DLGFRAME, WS_THICKFRAME,
    };
    use windows::core::{PCSTR, w};

    static HOOKED_HWND: AtomicIsize = AtomicIsize::new(0);
    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);
    static WALLPAPER_DIRTY: AtomicBool = AtomicBool::new(true);

    pub fn take_wallpaper_dirty() -> bool {
        WALLPAPER_DIRTY.swap(false, Ordering::AcqRel)
    }

    unsafe extern "system" fn frameless_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_NCCALCSIZE if wparam.0 != 0 => return LRESULT(0),
            WM_NCPAINT => return LRESULT(0),
            WM_ERASEBKGND => return LRESULT(1),
            WM_NCACTIVATE => return LRESULT(1),
            WM_SETTINGCHANGE | WM_DISPLAYCHANGE => {
                WALLPAPER_DIRTY.store(true, Ordering::Release);
            }
            _ => {}
        }
        let orig = ORIG_WNDPROC.load(Ordering::Relaxed);
        if orig != 0 {
            unsafe {
                let proc: WNDPROC = std::mem::transmute(orig);
                CallWindowProcW(proc, hwnd, msg, wparam, lparam)
            }
        } else {
            LRESULT(0)
        }
    }

    #[repr(C)]
    struct Margins {
        left: i32,
        right: i32,
        top: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct AccentPolicy {
        accent_state: u32,
        accent_flags: u32,
        gradient_color: u32,
        animation_id: u32,
    }

    #[repr(C)]
    struct WindowCompositionAttribData {
        attrib: u32,
        pv_data: *mut c_void,
        cb_data: usize,
    }

    #[repr(C)]
    struct DwmBlurBehind {
        dw_flags: u32,
        f_enable: i32,
        h_rgn_blur: *mut c_void,
        f_transition_on_maximized: i32,
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmEnableBlurBehindWindow(hwnd: HWND, p_blur_behind: *const DwmBlurBehind) -> i32;
        fn DwmExtendFrameIntoClientArea(hwnd: HWND, p_mar_inset: *const Margins) -> i32;
        fn DwmGetWindowAttribute(
            hwnd: HWND,
            dw_attribute: u32,
            pv_attribute: *mut c_void,
            cb_attribute: u32,
        ) -> i32;
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    type SetWindowCompositionAttributeFn =
        unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32;

    /// Strips native Win32 caption/border styles, enforces OpenGL-safe `WS_CLIPSIBLINGS |
    /// WS_CLIPCHILDREN`, advertises `NyanWM_NativeChrome` (so NyanWM never draws a duplicate
    /// top bar even if renamed e.g. `EssentialKit(1).exe`), and subclasses non-client paint/erase
    /// messages so Windows never flashes over the GL swapchain.
    pub fn enforce_frameless_window(hwnd_raw: isize) {
        if hwnd_raw == 0 || HOOKED_HWND.load(Ordering::Relaxed) == hwnd_raw {
            return;
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        unsafe {
            let _ = SetPropW(hwnd, w!("NyanWM_NativeChrome"), HANDLE(1 as *mut c_void));

            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            let strip = (WS_CAPTION.0 | WS_DLGFRAME.0 | WS_BORDER.0 | WS_THICKFRAME.0) as isize;
            let add = (WS_CLIPSIBLINGS.0 | WS_CLIPCHILDREN.0) as isize;
            let new_style = (style & !strip) | add;
            if new_style != style {
                SetWindowLongPtrW(hwnd, GWL_STYLE, new_style);
            }

            let prev = SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                frameless_wndproc as *const () as isize,
            );
            if prev != 0 {
                ORIG_WNDPROC.store(prev, Ordering::Relaxed);
                HOOKED_HWND.store(hwnd_raw, Ordering::Relaxed);
            }

            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    /// Applies Win11 dark attribute & rounded window corners (`DWMWCP_ROUND`) and disables
    /// legacy acrylic so GPU GLSL Liquid Glass renders crisply with zero drag lag.
    pub fn apply_liquid_glass(hwnd_raw: isize, is_dark: bool) {
        if hwnd_raw == 0 {
            return;
        }
        let hwnd = HWND(hwnd_raw as *mut c_void);
        unsafe {
            const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
            const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
            const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
            const DWMWCP_DEFAULT: u32 = 0;
            const DWMWCP_ROUND: u32 = 2;
            const DWMSBT_NONE: u32 = 1;

            let dark_val: u32 = if is_dark { 1 } else { 0 };
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_val as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );

            // Preserve any explicit corner preference already set by NyanWM or the OS;
            // only write DWMWCP_ROUND if still at DWMWCP_DEFAULT (0).
            let mut cur_corner: u32 = DWMWCP_DEFAULT;
            let hr_corner = DwmGetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &mut cur_corner as *mut u32 as *mut c_void,
                size_of::<u32>() as u32,
            );
            if hr_corner == 0 && cur_corner == DWMWCP_DEFAULT {
                let corner_val: u32 = DWMWCP_ROUND;
                let _ = DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &corner_val as *const u32 as *const c_void,
                    size_of::<u32>() as u32,
                );
            }

            let backdrop: u32 = DWMSBT_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_SYSTEMBACKDROP_TYPE,
                &backdrop as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );

            let margins = Margins {
                left: 0,
                right: 0,
                top: 0,
                bottom: 0,
            };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

            // Explicitly disable DWM blur-behind alpha compositing so WGL OpenGL never
            // clashes with Wallpaper Engine's live DXGI flip-model desktop surface.
            let bb = DwmBlurBehind {
                dw_flags: 1, // DWM_BB_ENABLE
                f_enable: 0,
                h_rgn_blur: std::ptr::null_mut(),
                f_transition_on_maximized: 0,
            };
            let _ = DwmEnableBlurBehindWindow(hwnd, &bb);

            if let Ok(hmod) = GetModuleHandleA(PCSTR(c"user32.dll".as_ptr().cast()))
                && let Some(proc) = GetProcAddress(
                    hmod,
                    PCSTR(c"SetWindowCompositionAttribute".as_ptr().cast()),
                )
            {
                let set_wca: SetWindowCompositionAttributeFn = std::mem::transmute(proc);
                let mut policy = AccentPolicy {
                    accent_state: 0,
                    accent_flags: 0,
                    gradient_color: 0,
                    animation_id: 0,
                };
                let mut data = WindowCompositionAttribData {
                    attrib: 19,
                    pv_data: &mut policy as *mut AccentPolicy as *mut c_void,
                    cb_data: size_of::<AccentPolicy>(),
                };
                let _ = set_wca(hwnd, &mut data);
            }
        }
    }

    pub fn query_window_monitor_geometry(hwnd_raw: isize) -> WindowMonitorGeometry {
        if hwnd_raw == 0 {
            return WindowMonitorGeometry::default();
        }
        unsafe {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            let mut pt = POINT { x: 0, y: 0 };
            let _ = ClientToScreen(hwnd, &mut pt);
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let mon_rect = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                let r = mi.rcMonitor;
                [
                    r.left as f32,
                    r.top as f32,
                    (r.right - r.left).max(1) as f32,
                    (r.bottom - r.top).max(1) as f32,
                ]
            } else {
                [0.0, 0.0, 1920.0, 1080.0]
            };
            WindowMonitorGeometry {
                client_origin: [pt.x as f32, pt.y as f32],
                monitor_rect: mon_rect,
            }
        }
    }

    /// Win11 24H2+-safe wallpaper signature (`SPI_GETDESKWALLPAPER` with `TranscodedWallpaper` fallback).
    pub fn current_wallpaper_signature() -> Option<(String, u64)> {
        let mut buf = [0u16; 520];
        let ok = unsafe {
            SystemParametersInfoW(
                SPI_GETDESKWALLPAPER,
                buf.len() as u32,
                Some(buf.as_mut_ptr() as *mut c_void),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
        };
        let mut path_str = if ok {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..len]).trim().to_string()
        } else {
            String::new()
        };
        if (path_str.is_empty() || !std::path::Path::new(&path_str).is_file())
            && let Some(roaming) = dirs::config_dir()
        {
            let transcoded = roaming
                .join("Microsoft")
                .join("Windows")
                .join("Themes")
                .join("TranscodedWallpaper");
            if transcoded.is_file() {
                path_str = transcoded.to_string_lossy().into_owned();
            }
        }
        if path_str.is_empty() {
            return None;
        }
        let mtime = std::fs::metadata(&path_str)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Some((path_str, mtime))
    }

    pub fn load_wallpaper_rgba(sig: (String, u64)) -> Option<DecodedWallpaper> {
        let bytes = std::fs::read(&sig.0).ok()?;
        let img = image::load_from_memory(&bytes).ok()?;
        let resized = if img.width() > 1280 || img.height() > 1280 {
            img.resize(1280, 1280, image::imageops::FilterType::Triangle)
        } else {
            img
        };
        let rgba_img = resized.to_rgba8();
        let (w, h) = rgba_img.dimensions();
        let raw = rgba_img.into_raw();

        let mut sum = [0.0f64; 3];
        let mut wsum = 0.0f64;
        let step = ((w * h) / 4096).max(1) as usize;
        for px in raw.chunks_exact(4).step_by(step) {
            let r = (px[0] as f64 / 255.0).powf(2.2);
            let g = (px[1] as f64 / 255.0).powf(2.2);
            let b = (px[2] as f64 / 255.0).powf(2.2);
            let cmax = r.max(g).max(b);
            let cmin = r.min(g).min(b);
            let weight = 0.25 + (cmax - cmin) * 2.0;
            sum[0] += r * weight;
            sum[1] += g * weight;
            sum[2] += b * weight;
            wsum += weight;
        }
        let inv = if wsum > 1e-6 { 1.0 / wsum } else { 1.0 };
        let avg_srgb = [
            (sum[0] * inv).clamp(0.0, 1.0).powf(1.0 / 2.2) as f32,
            (sum[1] * inv).clamp(0.0, 1.0).powf(1.0 / 2.2) as f32,
            (sum[2] * inv).clamp(0.0, 1.0).powf(1.0 / 2.2) as f32,
        ];
        Some(DecodedWallpaper {
            width: w,
            height: h,
            rgba: raw,
            avg_srgb,
            signature: sig,
        })
    }
}

#[cfg(windows)]
pub use win_glass::{
    apply_liquid_glass, current_wallpaper_signature, enforce_frameless_window,
    load_wallpaper_rgba, query_window_monitor_geometry, take_wallpaper_dirty,
};

#[cfg(not(windows))]
pub fn enforce_frameless_window(_hwnd_raw: isize) {}
#[cfg(not(windows))]
pub fn apply_liquid_glass(_hwnd_raw: isize, _is_dark: bool) {}
#[cfg(not(windows))]
pub fn take_wallpaper_dirty() -> bool {
    false
}
#[cfg(not(windows))]
pub fn query_window_monitor_geometry(_hwnd_raw: isize) -> WindowMonitorGeometry {
    WindowMonitorGeometry::default()
}
#[cfg(not(windows))]
pub fn current_wallpaper_signature() -> Option<(String, u64)> {
    None
}
#[cfg(not(windows))]
pub fn load_wallpaper_rgba(_sig: (String, u64)) -> Option<DecodedWallpaper> {
    None
}
