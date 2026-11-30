//! Global keyboard shortcuts (WH_KEYBOARD_LL) on a dedicated thread with its own message
//! loop: even if the UI is busy, Windows does not remove the hook for being slow.
//!
//! - toggle and push-to-talk keys are **never swallowed**: they keep working
//!   in the foreground app (e.g. F2 = rename in File Explorer);
//! - capture mode: the next key (modifiers excluded) is reported then swallowed,
//!   to set a shortcut from the window without relying on the UI's keyboard handling.
//!
//! Windows does not call this hook while a window of our own process is in the
//! foreground: the window then forwards its own key events to [`handle_key`], which
//! applies exactly the same logic (and the same state, so a press never toggles twice).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::settings::{MOD_ALT, MOD_CTRL, MOD_SHIFT, MOD_WIN};

#[derive(Debug, Clone, Copy)]
pub enum HookEvent {
    Toggle,
    PttDown,
    PttUp,
    /// Captured key (virtual key code, modifiers).
    Captured(u32, u32),
}

static TOGGLE_VK: AtomicU32 = AtomicU32::new(0);
static TOGGLE_MODS: AtomicU32 = AtomicU32::new(0);
static PTT_VK: AtomicU32 = AtomicU32::new(0);
static CAPTURING: AtomicBool = AtomicBool::new(false);
static TOGGLE_DOWN: AtomicBool = AtomicBool::new(false);
static PTT_DOWN: AtomicBool = AtomicBool::new(false);
/// Key that was just captured: its repeats and its release are ignored.
static SUPPRESS_VK: AtomicU32 = AtomicU32::new(0);
static THREAD_ID: AtomicU32 = AtomicU32::new(0);
static SINK: std::sync::OnceLock<fn(HookEvent)> = std::sync::OnceLock::new();

pub fn configure(toggle_vk: u32, toggle_mods: u32, ptt_vk: u32) {
    TOGGLE_VK.store(toggle_vk, Relaxed);
    TOGGLE_MODS.store(toggle_mods, Relaxed);
    PTT_VK.store(ptt_vk, Relaxed);
    PTT_DOWN.store(false, Relaxed);
}

pub fn start_capture() {
    CAPTURING.store(true, Relaxed);
}

pub fn cancel_capture() {
    CAPTURING.store(false, Relaxed);
}

pub fn reset_ptt() {
    PTT_DOWN.store(false, Relaxed);
}

pub fn is_key_down(vk: u32) -> bool {
    // SAFETY: reads keyboard state, no side effect.
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn current_mods() -> u32 {
    let mut mods = 0;
    if is_key_down(0x11) { mods |= MOD_CTRL; }
    if is_key_down(0x12) { mods |= MOD_ALT; }
    if is_key_down(0x10) { mods |= MOD_SHIFT; }
    if is_key_down(0x5B) || is_key_down(0x5C) { mods |= MOD_WIN; }
    mods
}

fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

fn emit(event: HookEvent) {
    if let Some(sink) = SINK.get() {
        sink(event);
    }
}

/// Handles a key, from the global hook or from the window when it has focus.
/// Returns `true` if the key must be swallowed (capture mode only).
pub fn handle_key(vk: u32, down: bool) -> bool {
    let up = !down;
    let suppressed = SUPPRESS_VK.load(Relaxed);
    if suppressed != 0 && vk == suppressed {
        if up {
            SUPPRESS_VK.store(0, Relaxed);
        }
        return true;
    }
    if CAPTURING.load(Relaxed) {
        // Global shortcuts are suspended during capture.
        if down && !is_modifier(vk) {
            CAPTURING.store(false, Relaxed);
            SUPPRESS_VK.store(vk, Relaxed);
            emit(HookEvent::Captured(vk, current_mods()));
            return true;
        }
    } else if vk == TOGGLE_VK.load(Relaxed) {
        // Auto-repeat (key held down) does not toggle again.
        if down && !TOGGLE_DOWN.load(Relaxed) && current_mods() == TOGGLE_MODS.load(Relaxed) {
            TOGGLE_DOWN.store(true, Relaxed);
            emit(HookEvent::Toggle);
        } else if up {
            TOGGLE_DOWN.store(false, Relaxed);
        }
    } else if vk != 0 && vk == PTT_VK.load(Relaxed) {
        if down && !PTT_DOWN.swap(true, Relaxed) {
            emit(HookEvent::PttDown);
        } else if up && PTT_DOWN.swap(false, Relaxed) {
            emit(HookEvent::PttUp);
        }
    }
    false
}

unsafe extern "system" fn callback(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        let msg = wparam.0 as u32;
        let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
        if (down || up) && handle_key(info.vkCode, down) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

/// Starts the hook thread. `sink` is called from that thread: it must only forward.
pub fn start(sink: fn(HookEvent)) -> bool {
    let _ = SINK.set(sink);
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("micgarde-hook".into()).spawn(move || {
        // SAFETY: hook installed and removed on this thread, which pumps its messages.
        unsafe {
            THREAD_ID.store(GetCurrentThreadId(), Relaxed);
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE); // creates the message queue
            let module = GetModuleHandleW(None).ok();
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(callback), module.map(Into::into), 0);
            let _ = tx.send(hook.is_ok());
            let Ok(hook) = hook else { return };
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
        }
    });
    spawned.is_ok() && rx.recv().unwrap_or(false)
}

pub fn stop() {
    let id = THREAD_ID.load(Relaxed);
    if id != 0 {
        // SAFETY: plain message posted to the hook thread.
        unsafe {
            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}
