//! Global keyboard shortcuts through Raw Input, on a dedicated thread with its own message loop.
//!
//! Raw Input (RIDEV_INPUTSINK) has Windows post every keystroke to a message-only window, even
//! while another app is in front. It replaces a WH_KEYBOARD_LL hook, which failed in games: a
//! low-level hook is silently removed for good when it answers too late once (a game's memory
//! pressure pages MicGarde out), and a hook installed later (by the game) runs first and can
//! drop the keys. Raw Input has neither weakness: nothing to time out, every registered window
//! gets its own copy.
//!
//! - toggle and push-to-talk keys are **never swallowed**: they keep working
//!   in the foreground app (e.g. F2 = rename in File Explorer);
//! - capture mode: the next key (modifiers excluded) is reported; when the window has focus
//!   (where capture happens) it is also swallowed, through [`handle_key`]'s return value.
//!
//! While a window of our own process is in the foreground, Raw Input keys are ignored: the
//! window forwards its own key events to [`handle_key`], which applies exactly the same logic
//! (and the same state, so a press never toggles twice).
//!
//! Windows hides every key from a normal-rights app while the foreground window belongs to a
//! process running as administrator (UIPI): Raw Input, hooks, RegisterHotKey and
//! GetAsyncKeyState alike. [`elevated_foreground`] detects that case; the optional
//! administrator relay ([`crate::key_relay`]) covers it.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetCurrentThreadId, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW, SetThreadPriority,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::Input::{GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RID_INPUT, RIM_TYPEKEYBOARD};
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

pub fn current_mods() -> u32 {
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

/// Handles a key, from Raw Input or from the window when it has focus.
/// Returns `true` if the key must be swallowed (capture mode only).
pub fn handle_key(vk: u32, down: bool) -> bool {
    handle(vk, down, current_mods)
}

/// Key relayed by the administrator relay ([`crate::key_relay`]): Windows hides the keyboard
/// state from this process then, so the modifiers come with the key.
pub fn handle_relayed(vk: u32, down: bool, mods: u32) {
    handle(vk, down, || mods);
}

fn handle(vk: u32, down: bool, current_mods: impl Fn() -> u32) -> bool {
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
        // Auto-repeat (key held down) does not toggle again. Extra modifiers are allowed:
        // in a game Shift (sprint), Ctrl or Alt is often held while pressing the shortcut.
        let required = TOGGLE_MODS.load(Relaxed);
        if down && !TOGGLE_DOWN.load(Relaxed) && current_mods() & required == required {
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

/// Message-only window receiving Raw Input keyboard events (and `extra` messages) on the
/// calling thread, which must pump its messages. `proc` gets every message of the window.
pub fn input_window(class: PCWSTR, proc: WNDPROC) -> Option<HWND> {
    // SAFETY: class registered once per process (a second registration fails harmlessly);
    // window owned by the calling thread.
    unsafe {
        let instance = GetModuleHandleW(None).ok()?;
        let wc = WNDCLASSW { lpfnWndProc: proc, hInstance: instance.into(), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class, PCWSTR::null(), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance.into()), None).ok()?;
        // Generic desktop page, keyboard usage; delivered even when another app is in front.
        let device = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: hwnd };
        RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32).ok()?;
        Some(hwnd)
    }
}

/// Key of a WM_INPUT message: (virtual key, pressed).
pub fn raw_key(lparam: LPARAM) -> Option<(u32, bool)> {
    let mut input = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    // SAFETY: reads the event into a local structure of the given size.
    let read = unsafe {
        GetRawInputData(HRAWINPUT(lparam.0 as *mut _), RID_INPUT, Some((&mut input as *mut RAWINPUT).cast()), &mut size, size_of::<RAWINPUTHEADER>() as u32)
    };
    if read == u32::MAX || input.header.dwType != RIM_TYPEKEYBOARD.0 {
        return None;
    }
    // SAFETY: keyboard event (checked above).
    let keyboard = unsafe { input.data.keyboard };
    // 0xFF: fake key that is part of an escape sequence.
    if keyboard.VKey == 0 || keyboard.VKey >= 0xFF {
        return None;
    }
    Some((keyboard.VKey as u32, keyboard.Flags as u32 & RI_KEY_BREAK == 0))
}

fn own_foreground() -> bool {
    let mut pid = 0u32;
    // SAFETY: read-only window query.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}

unsafe extern "system" fn input_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_INPUT => {
            if let Some((vk, down)) = raw_key(lparam) {
                if !own_foreground() {
                    handle_key(vk, down);
                }
            }
        }
        crate::key_relay::WM_RELAY_KEY => {
            handle_relayed(wparam.0 as u32, lparam.0 & 1 != 0, (lparam.0 >> 8) as u32);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Starts the keyboard thread. `sink` is called from that thread: it must only forward.
pub fn start(sink: fn(HookEvent)) -> bool {
    let _ = SINK.set(sink);
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("micgarde-keys".into()).spawn(move || {
        // SAFETY: window created and messages pumped on this thread.
        unsafe {
            // Shortcuts stay responsive under a game's full CPU load; the thread only wakes up
            // for key events, so the highest priority costs nothing.
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
            THREAD_ID.store(GetCurrentThreadId(), Relaxed);
            let window = input_window(crate::key_relay::RELAY_CLASS, Some(input_proc));
            let _ = tx.send(window.is_some());
            let Some(window) = window else { return };
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
            let _ = DestroyWindow(window);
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

/// Elevation of a process (`None` when Windows refuses to tell).
pub fn is_elevated(process: HANDLE) -> Option<bool> {
    // SAFETY: token opened for query only and closed; the result goes into a local structure.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, Some((&mut elevation as *mut TOKEN_ELEVATION).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        let _ = CloseHandle(token);
        ok.ok()?;
        Some(elevation.TokenIsElevated != 0)
    }
}

/// Executable name of the foreground window when it runs as administrator and MicGarde does
/// not: Windows then hides every key from MicGarde (see the module documentation).
pub fn elevated_foreground() -> Option<String> {
    static SELF_ELEVATED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: pseudo-handle of the current process, never closed.
    if *SELF_ELEVATED.get_or_init(|| is_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false)) {
        return None;
    }
    // SAFETY: read-only queries; the process handle is closed before returning.
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let name = is_elevated(process).filter(|&e| e).map(|_| {
            let path = image_path(process).unwrap_or_else(|| format!("process {pid}"));
            path.rsplit('\\').next().unwrap_or(&path).to_string()
        });
        let _ = CloseHandle(process);
        name
    }
}

/// Full path of a process's executable.
pub fn image_path(process: HANDLE) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: local buffer with its length.
    unsafe { QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, windows::core::PWSTR(buffer.as_mut_ptr()), &mut len) }.ok()?;
    Some(String::from_utf16_lossy(&buffer[..len as usize]))
}
