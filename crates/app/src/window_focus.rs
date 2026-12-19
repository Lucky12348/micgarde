//! Brings the main window to the foreground with keyboard focus.
//!
//! `slint::Window::show()` does nothing on a window that is already visible (just behind
//! another one), and Windows refuses `SetForegroundWindow` to an app that is not in the foreground.
//! So we act on the HWND directly, with the usual fallbacks if Windows refuses.

use std::ffi::c_void;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow,
    HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
};

/// Primary screen's work area (above the taskbar) and the window scale factor.
fn work_area() -> Option<(windows::Win32::Foundation::RECT, f32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS};
    let mut area = RECT::default();
    // SAFETY: reads the primary work area and the system DPI into local values.
    let (ok, dpi) = unsafe {
        let ok = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut area as *mut RECT as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok();
        (ok, GetDpiForSystem())
    };
    // Same scale as the window (SLINT_SCALE_FACTOR overrides the system DPI, as in Slint).
    let scale = std::env::var("SLINT_SCALE_FACTOR").ok().and_then(|s| s.parse::<f32>().ok()).unwrap_or(dpi as f32 / 96.0);
    ok.then_some((area, scale))
}

/// Height (logical pixels) available on the primary screen above the taskbar.
pub fn available_height() -> Option<f32> {
    work_area().map(|(area, scale)| (area.bottom - area.top) as f32 / scale)
}

/// Places the window in the bottom-right corner of the primary screen's work area (above the
/// taskbar, next to the notification icon). Called before the first show, so the window never
/// appears elsewhere first.
pub fn place_bottom_right(window: &slint::Window, logical_width: f32, logical_height: f32) {
    let Some((area, scale)) = work_area() else { return };
    let width = (logical_width * scale).round() as i32;
    let height = (logical_height * scale).round() as i32;
    window.set_position(slint::PhysicalPosition::new(area.right - width, (area.bottom - height).max(area.top)));
}

pub fn hwnd_of(window: &slint::Window) -> Option<HWND> {
    let handle = window.window_handle();
    let raw = handle.window_handle().ok()?.as_raw();
    match raw {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut c_void)),
        _ => None,
    }
}

/// Restores (if minimized) or shows the window, then gives it the foreground and focus.
/// Never leaves it "always on top".
pub fn bring_to_front(window: &slint::Window) {
    let Some(hwnd) = hwnd_of(window) else { return };
    // SAFETY: valid HWND of our own window, Win32 calls on the UI thread that owns it.
    unsafe {
        let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            let _ = SetFocus(Some(hwnd));
            return;
        }

        // Fallback 1: temporarily attach our input queue to the foreground window's,
        // which allows us to take the foreground.
        let foreground = GetForegroundWindow();
        let their_thread = GetWindowThreadProcessId(foreground, None);
        let our_thread = GetCurrentThreadId();
        let attached = their_thread != 0 && their_thread != our_thread && AttachThreadInput(our_thread, their_thread, true).as_bool();
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        if attached {
            let _ = AttachThreadInput(our_thread, their_thread, false);
        }

        // Fallback 2: a brief "always on top" pass, then back to normal.
        if GetForegroundWindow() != hwnd {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}
