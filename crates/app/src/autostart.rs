//! Lancement avec Windows via HKCU\...\Run (aucun droit administrateur).

use windows::core::{w, PCWSTR};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_OPTION_NON_VOLATILE, REG_SZ,
    RRF_RT_REG_SZ,
};

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE: PCWSTR = w!("MicGarde");

fn command() -> String {
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    format!("\"{exe}\" --tray")
}

pub fn is_enabled() -> bool {
    let mut size = 0u32;
    // SAFETY: lecture de la taille seulement.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE, RRF_RT_REG_SZ, None, None, Some(&mut size)).is_ok() }
}

pub fn set(enabled: bool) {
    // SAFETY: appels registre avec paramètres locaux valides ; clé fermée en fin de bloc.
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_ALL_ACCESS, None, &mut key, None).is_err() {
            return;
        }
        if enabled {
            let data: Vec<u16> = command().encode_utf16().chain(Some(0)).collect();
            let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
            let _ = RegSetValueExW(key, VALUE, None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(key, VALUE);
        }
        let _ = RegCloseKey(key);
    }
}

/// Met à jour le chemin si l'exécutable a été déplacé.
pub fn repair() {
    if is_enabled() {
        set(true);
    }
}
