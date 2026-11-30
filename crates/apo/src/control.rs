//! Shared control memory, created by the APO inside audiodg (a service: allowed to create
//! "Global\" objects). The application opens it to drive the APO and read its meters.
//!
//! Security (SDDL): full control for SYSTEM, LOCAL SERVICE and Administrators; read /
//! write for the Windows account that installed the module (its SID is stored at install
//! time) and the WRITE RESTRICTED SID of audiodg's token. Other accounts logged on at the
//! same time can neither listen to the mic nor drive the module. Without a stored owner
//! (should not happen), the interactive users (IU) get access as before.
//! Medium integrity label with "no-read-up / no-write-up": low integrity processes
//! (sandboxed browser tabs…) can neither read the mic audio nor write into it.

use std::sync::OnceLock;

use micgarde_shared::{is_valid_sid, Control, AUDIO_EVENT_NAME, CONTROL_NAME, OWNER_SID_VALUE, STATE_KEY};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::core::HSTRING;
use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE, PAGE_READWRITE};

use crate::log;

static CONTROL: OnceLock<Option<&'static Control>> = OnceLock::new();
/// "Audio block available" event (raw handle, open for the whole process lifetime).
static AUDIO_EVENT: OnceLock<isize> = OnceLock::new();

/// Wakes the external engine (app): a new block is waiting. Non-blocking.
pub fn signal_audio() {
    if let Some(&raw) = AUDIO_EVENT.get() {
        // SAFETY: event handle valid for the whole process lifetime.
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(windows::Win32::Foundation::HANDLE(raw as *mut _));
        }
    }
}

/// Shared control block, or None if creation failed (the APO then runs with its
/// defaults: reduction enabled, maximum strength).
pub fn get() -> Option<&'static Control> {
    *CONTROL.get_or_init(|| {
        // SAFETY: Win32 calls with valid local parameters; the view and the handle stay
        // open for the whole process lifetime ('static reference).
        let result = unsafe { create() };
        match result {
            Ok(c) => Some(c),
            Err(e) => {
                log(&format!("Shared memory unavailable: {e}"));
                None
            }
        }
    })
}

/// SID of the account that installed the module (validated), if stored.
fn owner_sid() -> Option<String> {
    let mut buf = [0u16; 200];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: local buffer and consistent size; constant key and value names.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(STATE_KEY),
            &HSTRING::from(OWNER_SID_VALUE),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status.is_err() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    let sid = String::from_utf16_lossy(&buf[..len]);
    is_valid_sid(&sid).then_some(sid)
}

unsafe fn create() -> windows::core::Result<&'static Control> {
    let user = owner_sid().unwrap_or_else(|| "IU".to_string());
    let sddl = format!("D:(A;;GA;;;SY)(A;;GA;;;LS)(A;;GA;;;BA)(A;;GRGW;;;{user})(A;;GRGW;;;WR)S:(ML;;NWNR;;;ME)");
    let mut sd = PSECURITY_DESCRIPTOR::default();
    ConvertStringSecurityDescriptorToSecurityDescriptorW(&HSTRING::from(sddl), SDDL_REVISION_1, &mut sd, None)?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: false.into(),
    };
    let mapping = CreateFileMappingW(INVALID_HANDLE_VALUE, Some(&sa), PAGE_READWRITE, 0, Control::SIZE as u32, &HSTRING::from(CONTROL_NAME))?;
    let view = MapViewOfFile(mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, Control::SIZE);
    if view.Value.is_null() {
        return Err(windows::core::Error::from_thread());
    }
    let control = &*(view.Value as *const Control);
    control.init_if_new();
    // Auto-reset event, same rights as the shared memory.
    match windows::Win32::System::Threading::CreateEventW(Some(&sa), false, false, &HSTRING::from(AUDIO_EVENT_NAME)) {
        Ok(event) => {
            let _ = AUDIO_EVENT.set(event.0 as isize);
        }
        Err(e) => log(&format!("Audio event unavailable: {e}")),
    }
    Ok(control)
}
