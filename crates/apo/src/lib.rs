//! MicGarde capture APO, loaded by audiodg.exe on the microphone.
//!
//! The Windows audio engine creates APOs through **COM aggregation**: the object must delegate its
//! IUnknown to the outer object. windows-rs does not support aggregation, hence the hand-written
//! COM object in `object.rs`. The audio logic lives in `processor.rs`.

#![allow(non_snake_case)]

mod control;
mod dsp;
mod media_type;
mod model;
mod object;
mod processor;
mod resample;

use std::ffi::c_void;

use micgarde_shared::APO_CLSID;
use windows::core::{implement, Interface, Ref, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, S_FALSE};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows_core::{IUnknown, Result};

pub(crate) const CLSID: GUID = GUID::from_u128(APO_CLSID);

/// Diagnostics through the Windows debug channel (visible with DebugView), with no file at all:
/// a log written by audiodg (system account) into a user-writable folder could be
/// redirected through a symbolic link.
pub(crate) fn log(message: &str) {
    let line: Vec<u16> = format!("MicGarde APO [pid {}] {message}\n", std::process::id()).encode_utf16().chain(Some(0)).collect();
    // SAFETY: zero-terminated UTF-16 string, valid during the call.
    unsafe { windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(windows::core::PCWSTR(line.as_ptr())) }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        let outer_raw = outer.as_ref().map_or(std::ptr::null_mut(), |o| o.as_raw());
        // SAFETY: iid/object supplied by COM; outer_raw is either null or a live IUnknown.
        unsafe { object::create(outer_raw, iid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// COM entry point: provides the APO class factory.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, iid: *const GUID, object: *mut *mut c_void) -> HRESULT {
    if clsid.is_null() || iid.is_null() || object.is_null() {
        return E_POINTER;
    }
    *object = std::ptr::null_mut();
    if *clsid != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let factory: IClassFactory = Factory.into();
    factory.query(iid, object)
}

/// The audio engine keeps the DLL loaded while it uses it; we never ask to be unloaded.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
