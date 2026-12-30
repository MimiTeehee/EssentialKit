//! The pointer while another program drags something over the window.

/// Where the pointer is on the screen, in pixels. `None` where the window system
/// reports it by itself.
#[cfg(windows)]
pub fn on_screen() -> Option<[i32; 2]> {
    use windows_sys::Win32::{Foundation::POINT, UI::WindowsAndMessaging::GetCursorPos};

    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: the function only writes to the point, which outlives the call.
    let found = unsafe { GetCursorPos(&mut point) } != 0;
    found.then_some([point.x, point.y])
}

#[cfg(not(windows))]
pub fn on_screen() -> Option<[i32; 2]> {
    None
}
