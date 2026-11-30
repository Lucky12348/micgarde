//! Installation / désinstallation de l'APO sur un micro (droits administrateur requis).
//!
//! Étapes : copie de la DLL dans Program Files, enregistrement COM + APO, branchement sur le
//! micro via la clé `FxProperties` de l'endpoint, redémarrage du service audio.
//! La clé de l'endpoint n'est modifiable que par les services audio : on l'ouvre avec les
//! privilèges de sauvegarde/restauration (comme Equalizer APO) sans toucher à ses permissions.

use std::path::{Path, PathBuf};
use std::process::Command;

use micgarde_shared::{APO_CLSID_STR, APO_NAME, LEGACY_DATA_DIR};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND, HANDLE, LUID, WIN32_ERROR};
use windows::Win32::Security::{
    AdjustTokenPrivileges, LookupPrivilegeValueW, LUID_AND_ATTRIBUTES, SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY,
};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

const INSTALL_DIR: &str = r"C:\Program Files\MicGarde";
const DLL_NAME: &str = "micgarde_apo.dll";
const CAPTURE_ROOT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture";
const STATE_KEY: &str = r"SOFTWARE\MicGarde";
/// PKEY_FX_StreamEffectClsid : APO appliqué au flux (SFX) du micro.
const PKEY_FX_STREAM: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";
/// PKEY_CompositeFX_StreamEffectClsid (Windows 8.1+) : liste de SFX.
const PKEY_FX_STREAM_COMPOSITE: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13";
/// PKEY_SFX_ProcessingModes_Supported_For_Streaming : modes de traitement pris en charge par le SFX.
const PKEY_SFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},5";
/// AUDIO_SIGNALPROCESSINGMODE_DEFAULT
const MODE_DEFAULT: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
/// Valeurs écrites dans FxProperties (et retirées à la désinstallation).
const FX_VALUES: [&str; 3] = [PKEY_FX_STREAM, PKEY_FX_STREAM_COMPOSITE, PKEY_SFX_MODES];

pub type Res<T> = Result<T, String>;

fn win(e: WIN32_ERROR, what: &str) -> Res<()> {
    if e.is_ok() { Ok(()) } else { Err(format!("{what} : {}", windows::core::Error::from(e.to_hresult()).message())) }
}

/// Clé de registre fermée automatiquement.
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: handle ouvert par RegCreateKeyExW, fermé une seule fois.
        unsafe { let _ = RegCloseKey(self.0); }
    }
}

fn create_key(root: HKEY, path: &str, backup: bool) -> Res<Key> {
    let mut key = HKEY::default();
    let options = if backup { REG_OPTION_BACKUP_RESTORE } else { REG_OPTION_NON_VOLATILE };
    // SAFETY: chaîne et pointeur de sortie valides pendant l'appel.
    let e = unsafe {
        RegCreateKeyExW(root, &HSTRING::from(path), None, PCWSTR::null(), options, KEY_ALL_ACCESS, None, &mut key, None)
    };
    win(e, &format!("Création de la clé {path}"))?;
    Ok(Key(key))
}

fn set_string(key: &Key, name: Option<&str>, value: &str) -> Res<()> {
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    let name = name.map(HSTRING::from);
    // SAFETY: tampons valides pendant l'appel.
    let e = unsafe { RegSetValueExW(key.0, name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())), None, REG_SZ, Some(bytes)) };
    win(e, "Écriture registre")
}

fn set_multi_string(key: &Key, name: &str, values: &[&str]) -> Res<()> {
    let mut data: Vec<u16> = Vec::new();
    for v in values {
        data.extend(v.encode_utf16());
        data.push(0);
    }
    data.push(0);
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    // SAFETY: tampons valides pendant l'appel.
    let e = unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, REG_MULTI_SZ, Some(bytes)) };
    win(e, "Écriture registre")
}

fn set_dword(key: &Key, name: &str, value: u32) -> Res<()> {
    // SAFETY: tampon local valide pendant l'appel.
    let e = unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, REG_DWORD, Some(&value.to_le_bytes())) };
    win(e, "Écriture registre")
}

fn delete_tree(root: HKEY, path: &str) -> Res<()> {
    // SAFETY: chaîne valide pendant l'appel.
    let e = unsafe { RegDeleteTreeW(root, &HSTRING::from(path)) };
    if e == ERROR_FILE_NOT_FOUND { Ok(()) } else { win(e, &format!("Suppression de {path}")) }
}

fn enable_backup_restore_privileges() -> Res<()> {
    // SAFETY: jeton du processus courant, structures locales, handle fermé en fin de fonction.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).map_err(|e| e.message())?;
        for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
            let mut luid = LUID::default();
            LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid).map_err(|e| e.message())?;
            let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).map_err(|e| format!("Privilège refusé (lancer en administrateur) : {}", e.message()))?;
        }
        let _ = CloseHandle(token);
    }
    Ok(())
}

/// `{0.0.1.00000000}.{guid}` → `{guid}` (nom de la clé registre de l'endpoint).
/// Validation stricte : la clé sert à construire un chemin de registre écrit en administrateur,
/// elle doit être un GUID `{8-4-4-4-12}` et rien d'autre.
pub fn endpoint_key(device_id: &str) -> Res<String> {
    let invalid = || format!("Identifiant de micro invalide : {device_id}");
    let (_, guid) = device_id.rsplit_once('.').ok_or_else(invalid)?;
    let inner = guid.strip_prefix('{').and_then(|g| g.strip_suffix('}')).ok_or_else(invalid)?;
    let groups: Vec<&str> = inner.split('-').collect();
    let lengths_ok = groups.iter().map(|g| g.len()).eq([8, 4, 4, 4, 12]);
    if lengths_ok && groups.iter().all(|g| g.chars().all(|c| c.is_ascii_hexdigit())) {
        Ok(guid.to_string())
    } else {
        Err(invalid())
    }
}

/// AudioEndpointBuilder garde en mémoire la configuration des effets de chaque endpoint :
/// il faut le redémarrer (avec Audiosrv qui en dépend) pour qu'il relise FxProperties.
fn restart_audio_service() -> Res<()> {
    // Chemin complet : en administrateur, ne jamais résoudre un exécutable via le PATH.
    let system_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let powershell = format!(r"{system_root}\System32\WindowsPowerShell\v1.0\powershell.exe");
    let status = Command::new(powershell)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Restart-Service -Name AudioEndpointBuilder -Force; Start-Service -Name Audiosrv",
        ])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err("Redémarrage du service audio impossible".into()) }
}

/// Remplace la DLL même si audiodg l'a chargée : un fichier chargé peut être renommé, pas écrasé.
fn install_dll(bytes: &[u8]) -> Res<PathBuf> {
    std::fs::create_dir_all(INSTALL_DIR).map_err(|e| e.to_string())?;
    let target = Path::new(INSTALL_DIR).join(DLL_NAME);
    if target.exists() {
        let old = target.with_extension("dll.old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&target, &old).map_err(|e| format!("Remplacement de la DLL impossible : {e}"))?;
    }
    std::fs::write(&target, bytes).map_err(|e| format!("Écriture de la DLL impossible : {e}"))?;
    Ok(target)
}

/// Les modules jusqu'au protocole 2 écrivaient un journal dans ce dossier, ouvert en écriture
/// au service audio : on le retire (le module actuel n'écrit plus aucun fichier).
fn remove_legacy_data_dir() {
    let _ = std::fs::remove_dir_all(LEGACY_DATA_DIR);
}

pub fn install(dll_bytes: &[u8], device_id: &str) -> Res<()> {
    let endpoint = endpoint_key(device_id)?;
    enable_backup_restore_privileges()?;
    remove_legacy_data_dir();
    // Déplacement vers un autre micro : on retire d'abord l'effet de l'ancien.
    if let Some(previous) = read_installed_endpoint().filter(|p| *p != endpoint) {
        remove_fx_values(&previous)?;
    }
    let dll = install_dll(dll_bytes)?;

    // Enregistrement COM
    let clsid_key = create_key(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID_STR}"), false)?;
    set_string(&clsid_key, None, APO_NAME)?;
    let inproc = create_key(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID_STR}\InprocServer32"), false)?;
    set_string(&inproc, None, &dll.to_string_lossy())?;
    set_string(&inproc, Some("ThreadingModel"), "Both")?;

    // Enregistrement APO
    let apo = create_key(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{APO_CLSID_STR}"), false)?;
    set_string(&apo, Some("FriendlyName"), APO_NAME)?;
    set_string(&apo, Some("Copyright"), micgarde_shared::APO_COPYRIGHT)?;
    for (name, value) in [
        ("MajorVersion", 1), ("MinorVersion", 0), ("Flags", 0x0F),
        ("MinInputConnections", 1), ("MaxInputConnections", 1),
        ("MinOutputConnections", 1), ("MaxOutputConnections", 1),
        ("MaxInstances", u32::MAX), ("NumAPOInterfaces", 1),
    ] {
        set_dword(&apo, name, value)?;
    }
    set_string(&apo, Some("APOInterface0"), "{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}")?; // IID_IAudioProcessingObject

    // Branchement sur le micro
    let fx = create_key(HKEY_LOCAL_MACHINE, &format!(r"{CAPTURE_ROOT}\{endpoint}\FxProperties"), true)?;
    set_string(&fx, Some(PKEY_FX_STREAM), APO_CLSID_STR)?;
    set_multi_string(&fx, PKEY_FX_STREAM_COMPOSITE, &[APO_CLSID_STR])?;
    set_multi_string(&fx, PKEY_SFX_MODES, &[MODE_DEFAULT])?;

    let state = create_key(HKEY_LOCAL_MACHINE, STATE_KEY, false)?;
    set_string(&state, Some("Endpoint"), &endpoint)?;
    set_dword(&state, "Protocol", micgarde_shared::PROTOCOL)?;

    restart_audio_service()
}

/// Version de protocole du module installé (0 si antérieure à l'enregistrement de la version).
pub fn read_installed_protocol() -> u32 {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: tampon local de 4 octets.
    let e = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(STATE_KEY), w!("Protocol"), RRF_RT_REG_DWORD, None, Some((&mut value as *mut u32).cast()), Some(&mut size))
    };
    if e.is_ok() { value } else { 0 }
}

/// On ne retire que nos valeurs : d'éventuels autres effets du micro sont conservés.
fn remove_fx_values(endpoint: &str) -> Res<()> {
    let fx = create_key(HKEY_LOCAL_MACHINE, &format!(r"{CAPTURE_ROOT}\{endpoint}\FxProperties"), true)?;
    for name in FX_VALUES {
        // SAFETY: nom de valeur valide pendant l'appel.
        let e = unsafe { RegDeleteValueW(fx.0, &HSTRING::from(name)) };
        if e != ERROR_FILE_NOT_FOUND {
            win(e, "Retrait de l'effet du micro")?;
        }
    }
    Ok(())
}

pub fn uninstall() -> Res<()> {
    enable_backup_restore_privileges()?;
    if let Some(endpoint) = read_installed_endpoint() {
        remove_fx_values(&endpoint)?;
    }
    delete_tree(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\{APO_CLSID_STR}"))?;
    delete_tree(HKEY_LOCAL_MACHINE, &format!(r"SOFTWARE\Classes\CLSID\{APO_CLSID_STR}"))?;
    delete_tree(HKEY_LOCAL_MACHINE, STATE_KEY)?;
    restart_audio_service()?;
    let dll = Path::new(INSTALL_DIR).join(DLL_NAME);
    let _ = std::fs::remove_file(dll.with_extension("dll.old"));
    let _ = std::fs::remove_file(&dll);
    remove_legacy_data_dir();
    Ok(())
}

pub fn read_installed_endpoint() -> Option<String> {
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: tampon local et taille cohérente.
    let e = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(STATE_KEY), w!("Endpoint"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if e.is_err() { return None; }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}
