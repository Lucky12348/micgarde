//! Installs / uninstalls the APO on a mic (administrator rights required).
//!
//! Steps: copy the DLL into Program Files, COM + APO registration, hook it onto the
//! mic through the endpoint's `FxProperties` key, restart the audio service.
//! The endpoint key is only writable by the audio services: we open it with the
//! backup/restore privileges (like Equalizer APO) without touching its permissions.

use std::path::{Path, PathBuf};
use std::process::Command;

use micgarde_shared::{APO_CLSID_STR, APO_NAME};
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
use micgarde_shared::{is_valid_sid, OWNER_SID_VALUE, STATE_KEY};
/// PKEY_FX_StreamEffectClsid: APO applied to the mic's stream (SFX).
const PKEY_FX_STREAM: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";
/// PKEY_CompositeFX_StreamEffectClsid (Windows 8.1+): list of SFX.
const PKEY_FX_STREAM_COMPOSITE: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13";
/// PKEY_SFX_ProcessingModes_Supported_For_Streaming: processing modes supported by the SFX.
const PKEY_SFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},5";
/// AUDIO_SIGNALPROCESSINGMODE_DEFAULT
const MODE_DEFAULT: &str = "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}";
/// Values written to FxProperties (and removed on uninstall).
const FX_VALUES: [&str; 3] = [PKEY_FX_STREAM, PKEY_FX_STREAM_COMPOSITE, PKEY_SFX_MODES];

pub type Res<T> = Result<T, String>;

fn win(e: WIN32_ERROR, what: &str) -> Res<()> {
    if e.is_ok() { Ok(()) } else { Err(format!("{what} : {}", windows::core::Error::from(e.to_hresult()).message())) }
}

/// Registry key closed automatically.
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: handle opened by RegCreateKeyExW, closed exactly once.
        unsafe { let _ = RegCloseKey(self.0); }
    }
}

fn create_key(root: HKEY, path: &str, backup: bool) -> Res<Key> {
    let mut key = HKEY::default();
    let options = if backup { REG_OPTION_BACKUP_RESTORE } else { REG_OPTION_NON_VOLATILE };
    // SAFETY: string and output pointer valid during the call.
    let e = unsafe {
        RegCreateKeyExW(root, &HSTRING::from(path), None, PCWSTR::null(), options, KEY_ALL_ACCESS, None, &mut key, None)
    };
    win(e, &format!("Creating key {path}"))?;
    Ok(Key(key))
}

fn set_string(key: &Key, name: Option<&str>, value: &str) -> Res<()> {
    let data: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    let name = name.map(HSTRING::from);
    // SAFETY: buffers valid during the call.
    let e = unsafe { RegSetValueExW(key.0, name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr())), None, REG_SZ, Some(bytes)) };
    win(e, "Registry write")
}

fn set_multi_string(key: &Key, name: &str, values: &[&str]) -> Res<()> {
    let mut data: Vec<u16> = Vec::new();
    for v in values {
        data.extend(v.encode_utf16());
        data.push(0);
    }
    data.push(0);
    let bytes = unsafe { std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2) };
    // SAFETY: buffers valid during the call.
    let e = unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, REG_MULTI_SZ, Some(bytes)) };
    win(e, "Registry write")
}

fn set_dword(key: &Key, name: &str, value: u32) -> Res<()> {
    // SAFETY: local buffer valid during the call.
    let e = unsafe { RegSetValueExW(key.0, &HSTRING::from(name), None, REG_DWORD, Some(&value.to_le_bytes())) };
    win(e, "Registry write")
}

fn delete_tree(root: HKEY, path: &str) -> Res<()> {
    // SAFETY: string valid during the call.
    let e = unsafe { RegDeleteTreeW(root, &HSTRING::from(path)) };
    if e == ERROR_FILE_NOT_FOUND { Ok(()) } else { win(e, &format!("Deleting {path}")) }
}

fn enable_backup_restore_privileges() -> Res<()> {
    // SAFETY: current process token, local structures, handle closed at the end of the function.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).map_err(|e| e.message())?;
        for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
            let mut luid = LUID::default();
            LookupPrivilegeValueW(PCWSTR::null(), name, &mut luid).map_err(|e| e.message())?;
            let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
            AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None).map_err(|e| format!("Privilege denied (run as administrator): {}", e.message()))?;
        }
        let _ = CloseHandle(token);
    }
    Ok(())
}

/// `{0.0.1.00000000}.{guid}` → `{guid}` (name of the endpoint's registry key).
/// Strict validation: the key is used to build a registry path written as administrator,
/// it must be a `{8-4-4-4-12}` GUID and nothing else.
pub fn endpoint_key(device_id: &str) -> Res<String> {
    let invalid = || format!("Invalid mic identifier: {device_id}");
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

/// AudioEndpointBuilder caches each endpoint's effect configuration:
/// it must be restarted (along with Audiosrv, which depends on it) to reread FxProperties.
fn restart_audio_service() -> Res<()> {
    // Full path: as administrator, never resolve an executable through PATH.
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
    if status.success() { Ok(()) } else { Err("Could not restart the audio service".into()) }
}

/// Replaces the DLL even if audiodg loaded it: a loaded file can be renamed, not overwritten.
fn install_dll(bytes: &[u8]) -> Res<PathBuf> {
    std::fs::create_dir_all(INSTALL_DIR).map_err(|e| e.to_string())?;
    let target = Path::new(INSTALL_DIR).join(DLL_NAME);
    if target.exists() {
        let old = target.with_extension("dll.old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&target, &old).map_err(|e| format!("Could not replace the DLL: {e}"))?;
    }
    std::fs::write(&target, bytes).map_err(|e| format!("Could not write the DLL: {e}"))?;
    Ok(target)
}

/// `owner_sid`: account that will use the module (the non-elevated user who asked for the
/// installation, passed on the command line), the only one allowed to open its shared memory.
pub fn install(dll_bytes: &[u8], device_id: &str, owner_sid: &str) -> Res<()> {
    let endpoint = endpoint_key(device_id)?;
    if !is_valid_sid(owner_sid) {
        return Err(format!("Invalid account identifier: {owner_sid}"));
    }
    enable_backup_restore_privileges()?;
    // Moving to another mic: first remove the effect from the old one.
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

    // Hook onto the mic
    let fx = create_key(HKEY_LOCAL_MACHINE, &format!(r"{CAPTURE_ROOT}\{endpoint}\FxProperties"), true)?;
    set_string(&fx, Some(PKEY_FX_STREAM), APO_CLSID_STR)?;
    set_multi_string(&fx, PKEY_FX_STREAM_COMPOSITE, &[APO_CLSID_STR])?;
    set_multi_string(&fx, PKEY_SFX_MODES, &[MODE_DEFAULT])?;

    let state = create_key(HKEY_LOCAL_MACHINE, STATE_KEY, false)?;
    set_string(&state, Some("Endpoint"), &endpoint)?;
    set_dword(&state, "Protocol", micgarde_shared::PROTOCOL)?;
    set_string(&state, Some(OWNER_SID_VALUE), owner_sid)?;

    restart_audio_service()
}

/// Protocol version of the installed module (0 if older than version recording).
pub fn read_installed_protocol() -> u32 {
    let mut value = 0u32;
    let mut size = 4u32;
    // SAFETY: local 4-byte buffer.
    let e = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(STATE_KEY), w!("Protocol"), RRF_RT_REG_DWORD, None, Some((&mut value as *mut u32).cast()), Some(&mut size))
    };
    if e.is_ok() { value } else { 0 }
}

/// Only our values are removed: any other effects on the mic are kept.
fn remove_fx_values(endpoint: &str) -> Res<()> {
    let fx = create_key(HKEY_LOCAL_MACHINE, &format!(r"{CAPTURE_ROOT}\{endpoint}\FxProperties"), true)?;
    for name in FX_VALUES {
        // SAFETY: value name valid during the call.
        let e = unsafe { RegDeleteValueW(fx.0, &HSTRING::from(name)) };
        if e != ERROR_FILE_NOT_FOUND {
            win(e, "Removing the effect from the mic")?;
        }
    }
    Ok(())
}

/// SID of the account running this process ("S-1-5-21-…").
pub fn current_user_sid() -> Option<String> {
    use windows::Win32::Foundation::{CloseHandle, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: token of the current process, buffer sized by the first call, string freed.
    unsafe {
        let mut token = Default::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let got = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr().cast()), len, &mut len);
        let _ = CloseHandle(token);
        got.ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut text = windows::core::PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = text.to_string().ok();
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        sid
    }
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
    Ok(())
}

pub fn read_installed_endpoint() -> Option<String> {
    read_state_string("Endpoint")
}

/// Account (SID) that owns the installed module.
pub fn read_installed_owner() -> Option<String> {
    read_state_string(OWNER_SID_VALUE)
}

fn read_state_string(name: &str) -> Option<String> {
    let mut buf = [0u16; 200];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: local buffer and consistent size.
    let e = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, &HSTRING::from(STATE_KEY), &HSTRING::from(name), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if e.is_err() { return None; }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..len]))
}
