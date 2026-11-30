//! Ramener la fenêtre principale au premier plan avec le focus.
//!
//! `slint::Window::show()` ne fait rien sur une fenêtre déjà visible (simplement passée derrière
//! une autre), et Windows refuse `SetForegroundWindow` à une appli qui n'est pas au premier plan.
//! On agit donc directement sur le HWND, avec les replis reconnus si Windows refuse.

use std::ffi::c_void;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, SetForegroundWindow, SetWindowPos, ShowWindow,
    HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
};

fn hwnd_of(window: &slint::Window) -> Option<HWND> {
    let handle = window.window_handle();
    let raw = handle.window_handle().ok()?.as_raw();
    match raw {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut c_void)),
        _ => None,
    }
}

/// Restaure (si réduite) ou affiche la fenêtre, puis lui donne le premier plan et le focus.
/// Ne la laisse jamais en « toujours au premier plan ».
pub fn bring_to_front(window: &slint::Window) {
    let Some(hwnd) = hwnd_of(window) else { return };
    // SAFETY: HWND valide de notre propre fenêtre, appels Win32 sur le thread UI qui la possède.
    unsafe {
        let _ = ShowWindow(hwnd, if IsIconic(hwnd).as_bool() { SW_RESTORE } else { SW_SHOW });
        if SetForegroundWindow(hwnd).as_bool() && GetForegroundWindow() == hwnd {
            let _ = SetFocus(Some(hwnd));
            return;
        }

        // Repli 1 : rattacher temporairement notre file d'entrée à celle de la fenêtre au
        // premier plan, ce qui nous autorise à prendre le premier plan.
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

        // Repli 2 : passage éclair en « toujours au premier plan », puis retour à la normale.
        if GetForegroundWindow() != hwnd {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
            let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
            let _ = SetWindowPos(hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}
