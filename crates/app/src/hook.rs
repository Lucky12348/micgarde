//! Raccourcis clavier globaux (WH_KEYBOARD_LL) sur un thread dédié avec sa propre boucle de
//! messages : même si l'interface est occupée, Windows ne retire pas le hook pour lenteur.
//!
//! - touches de bascule et de push-to-talk : **jamais consommées**, elles continuent d'agir
//!   dans l'appli au premier plan (ex. F2 = renommer dans l'Explorateur) ;
//! - mode capture : la prochaine touche (hors modificateurs) est renvoyée puis consommée,
//!   pour configurer un raccourci depuis la fenêtre sans dépendre du clavier de l'UI.
//!
//! Windows n'appelle pas ce hook tant qu'une fenêtre de notre propre processus est au premier
//! plan : la fenêtre transmet alors ses propres événements clavier à [`handle_key`], qui
//! applique exactement la même logique (et le même état, d'où aucune double bascule).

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
    /// Touche capturée (code virtuel, modificateurs).
    Captured(u32, u32),
}

static TOGGLE_VK: AtomicU32 = AtomicU32::new(0);
static TOGGLE_MODS: AtomicU32 = AtomicU32::new(0);
static PTT_VK: AtomicU32 = AtomicU32::new(0);
static CAPTURING: AtomicBool = AtomicBool::new(false);
static TOGGLE_DOWN: AtomicBool = AtomicBool::new(false);
static PTT_DOWN: AtomicBool = AtomicBool::new(false);
/// Touche qui vient d'être capturée : ses répétitions et son relâchement sont ignorés.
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
    // SAFETY: lecture d'état clavier sans effet de bord.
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

/// Traite une touche, depuis le hook global ou depuis la fenêtre quand elle a le focus.
/// Renvoie `true` si la touche doit être consommée (uniquement en mode capture).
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
        // Raccourcis globaux suspendus pendant la capture.
        if down && !is_modifier(vk) {
            CAPTURING.store(false, Relaxed);
            SUPPRESS_VK.store(vk, Relaxed);
            emit(HookEvent::Captured(vk, current_mods()));
            return true;
        }
    } else if vk == TOGGLE_VK.load(Relaxed) {
        // La répétition automatique (touche maintenue) ne rebascule pas.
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

/// Démarre le thread du hook. `sink` est appelé depuis ce thread : il doit seulement transmettre.
pub fn start(sink: fn(HookEvent)) -> bool {
    let _ = SINK.set(sink);
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("micgarde-hook".into()).spawn(move || {
        // SAFETY: hook installé et retiré sur ce thread, qui pompe ses messages.
        unsafe {
            THREAD_ID.store(GetCurrentThreadId(), Relaxed);
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE); // crée la file de messages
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
        // SAFETY: simple message posté au thread du hook.
        unsafe {
            let _ = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}
