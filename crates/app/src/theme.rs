//! Windows light / dark preferences, read from
//! HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize:
//! - `AppsUseLightTheme`: app mode, followed by the "System" theme choice;
//! - `SystemUsesLightTheme`: taskbar mode, picks the notification icon variant.
//!
//! Windows broadcasts WM_SETTINGCHANGE("ImmersiveColorSet") when either changes; the badge
//! window receives it (see overlay.rs) and the controller reads the values again.

use windows::core::{w, PCWSTR};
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

/// Resolves the user's choice to an actual dark / light theme.
pub fn is_dark(choice: ThemeChoice) -> bool {
    match choice {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::System => !apps_use_light_theme(),
    }
}
