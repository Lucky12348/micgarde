//! APO de capture MicGarde, chargé par audiodg.exe sur le micro.
//!
//! Le moteur audio de Windows crée les APO par **agrégation COM** : l'objet doit déléguer son
//! IUnknown à l'objet extérieur. windows-rs ne gère pas l'agrégation, d'où l'objet COM écrit à
//! la main dans `object.rs`. La logique audio est dans `processor.rs`.

#![allow(non_snake_case)]

mod control;
mod dsp;
mod media_type;
mod object;
mod processor;

use std::ffi::c_void;

use micgarde_shared::APO_CLSID;
use windows::core::{implement, Interface, Ref, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_POINTER, S_FALSE};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows_core::{IUnknown, Result};

pub(crate) const CLSID: GUID = GUID::from_u128(APO_CLSID);

/// Diagnostic via le canal de débogage Windows (visible avec DebugView), sans aucun fichier :
/// un journal écrit par audiodg (compte système) dans un dossier modifiable par l'utilisateur
/// permettrait de détourner l'écriture par lien symbolique.
pub(crate) fn log(message: &str) {
    let line: Vec<u16> = format!("MicGarde APO [pid {}] {message}\n", std::process::id()).encode_utf16().chain(Some(0)).collect();
    // SAFETY: chaîne UTF-16 terminée par zéro, valide pendant l'appel.
    unsafe { windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(windows::core::PCWSTR(line.as_ptr())) }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, iid: *const GUID, object: *mut *mut c_void) -> Result<()> {
        let outer_raw = outer.as_ref().map_or(std::ptr::null_mut(), |o| o.as_raw());
        // SAFETY: iid/object fournis par COM ; outer_raw est soit nul soit un IUnknown vivant.
        unsafe { object::create(outer_raw, iid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// Point d'entrée COM : fournit la fabrique de l'APO.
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

/// Le moteur audio garde la DLL chargée tant qu'il l'utilise ; on ne demande jamais le déchargement.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}
