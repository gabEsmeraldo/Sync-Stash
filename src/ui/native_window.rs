//! Hiding a window without closing it. GPUI quits on Windows once the last
//! window is closed, so the tray keeps a hidden window instead.

#[cfg(windows)]
fn show_command(window: &gpui::Window, command: i32) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::ShowWindowAsync;

    let Ok(handle) = HasWindowHandle::window_handle(window) else { return false };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return false };
    // Async: a direct ShowWindow would call back into GPUI while it is borrowed.
    unsafe { ShowWindowAsync(h.hwnd.get() as _, command) != 0 }
}

/// Hide the window. Returns false where that isn't needed or possible.
#[cfg(windows)]
pub fn hide(window: &gpui::Window) -> bool {
    show_command(window, windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE)
}

#[cfg(not(windows))]
pub fn hide(_window: &gpui::Window) -> bool {
    false
}

/// Undo `hide`, keeping a maximised window maximised.
#[cfg(windows)]
pub fn unhide(window: &gpui::Window) {
    show_command(window, windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOW);
}

#[cfg(not(windows))]
pub fn unhide(_window: &gpui::Window) {}
