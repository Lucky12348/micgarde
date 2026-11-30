//! Windows light / dark preferences, read from
//! HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize:
//! - `AppsUseLightTheme`: app mode, followed by the "System" theme choice;
//! - `SystemUsesLightTheme`: taskbar mode, picks the notification icon variant.
//! The notification menu follows the app's theme (see `set_menus_dark`).
//!
//! Windows broadcasts WM_SETTINGCHANGE("ImmersiveColorSet") when either changes; the badge
//! window receives it (see overlay.rs) and the controller reads the values again.

use windows::core::{w, PCSTR, PCWSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

use crate::settings::ThemeChoice;

fn personalize(name: PCWSTR) -> Option<u32> {
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: local 4-byte buffer and matching size, constant key and value names.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    status.is_ok().then_some(value)
}

/// Windows app mode is light (missing value = dark is not assumed: Windows' default is light).
pub fn apps_use_light_theme() -> bool {
    personalize(w!("AppsUseLightTheme")).is_none_or(|v| v != 0)
}

/// The taskbar (and notification area) is light: picks the notification icon variant.
pub fn taskbar_is_light() -> bool {
    personalize(w!("SystemUsesLightTheme")) == Some(1)
}

/// Makes this process's popup menus (the notification icon menu) dark or light, like the app.
/// Uses uxtheme's SetPreferredAppMode / FlushMenuThemes (ordinals 135 / 136, Windows 10 1903+),
/// the documented-by-practice way Windows' own apps use; silently does nothing elsewhere.
pub fn set_menus_dark(dark: bool) {
    type SetPreferredAppMode = unsafe extern "system" fn(i32) -> i32;
    type FlushMenuThemes = unsafe extern "system" fn();
    // SAFETY: uxtheme is a system DLL; the ordinals are looked up and only called if present,
    // with the signatures used by Windows' own apps (mode 2 = force dark, 3 = force light).
    unsafe {
        let Ok(module) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) else { return };
        if let Some(set) = GetProcAddress(module, PCSTR(135 as *const u8)) {
            let set: SetPreferredAppMode = std::mem::transmute(set);
            set(if dark { 2 } else { 3 });
        }
        if let Some(flush) = GetProcAddress(module, PCSTR(136 as *const u8)) {
            let flush: FlushMenuThemes = std::mem::transmute(flush);
            flush();
        }
    }
}

/// Resolves the user's choice to an actual dark / light theme.
pub fn is_dark(choice: ThemeChoice) -> bool {
    match choice {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::System => !apps_use_light_theme(),
    }
}
