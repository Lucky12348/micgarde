//! Shared control memory, created by the APO inside audiodg (a service: allowed to create
//! "Global\" objects). The application opens it to drive the APO and read its meters.
//!
//! Security (SDDL): full control for SYSTEM, LOCAL SERVICE and Administrators; read /
//! write for the interactive user (IU) and the WRITE RESTRICTED SID of audiodg's token.
//! Medium integrity label with "no-read-up / no-write-up": low integrity processes
//! (sandboxed browser tabs…) can neither read the mic audio nor write into it.

use std::sync::OnceLock;

use micgarde_shared::{Control, AUDIO_EVENT_NAME, CONTROL_NAME};
use windows::core::{w, HSTRING};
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

unsafe fn create() -> windows::core::Result<&'static Control> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    ConvertStringSecurityDescriptorToSecurityDescriptorW(
        w!("D:(A;;GA;;;SY)(A;;GA;;;LS)(A;;GA;;;BA)(A;;GRGW;;;IU)(A;;GRGW;;;WR)S:(ML;;NWNR;;;ME)"),
        SDDL_REVISION_1,
        &mut sd,
        None,
    )?;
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
