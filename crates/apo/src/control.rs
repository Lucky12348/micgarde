//! Mémoire partagée de contrôle, créée par l'APO dans audiodg (service : a le droit de créer
//! des objets « Global\ »). L'application l'ouvre pour piloter et lire les mesures.
//!
//! Sécurité (SDDL) : contrôle total pour SYSTEM, LOCAL SERVICE et Administrateurs ; lecture /
//! écriture pour l'utilisateur connecté (IU) et le SID WRITE RESTRICTED du jeton d'audiodg.
//! Étiquette d'intégrité moyenne « no-read-up / no-write-up » : les processus en intégrité
//! basse (onglets de navigateur isolés…) ne peuvent ni lire le son du micro ni écrire dedans.

use std::sync::OnceLock;

use micgarde_shared::{Control, AUDIO_EVENT_NAME, CONTROL_NAME};
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows::Win32::Security::Authorization::{ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::System::Memory::{CreateFileMappingW, MapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE, PAGE_READWRITE};

use crate::log;

static CONTROL: OnceLock<Option<&'static Control>> = OnceLock::new();
/// Événement « bloc audio disponible » (handle brut, ouvert pour toute la vie du processus).
static AUDIO_EVENT: OnceLock<isize> = OnceLock::new();

/// Réveille le moteur externe (appli) : un nouveau bloc l'attend. Non bloquant.
pub fn signal_audio() {
    if let Some(&raw) = AUDIO_EVENT.get() {
        // SAFETY: handle d'événement valide pour toute la vie du processus.
        unsafe {
            let _ = windows::Win32::System::Threading::SetEvent(windows::Win32::Foundation::HANDLE(raw as *mut _));
        }
    }
}

/// Bloc de contrôle partagé, ou None si la création a échoué (l'APO fonctionne alors avec
/// ses réglages par défaut : réduction active, intensité maximale).
pub fn get() -> Option<&'static Control> {
    *CONTROL.get_or_init(|| {
        // SAFETY: appels Win32 avec paramètres locaux valides ; la vue et le handle restent
        // ouverts pour toute la vie du processus (référence 'static).
        let result = unsafe { create() };
        match result {
            Ok(c) => Some(c),
            Err(e) => {
                log(&format!("Mémoire partagée indisponible : {e}"));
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
    // Événement à réinitialisation automatique, mêmes droits que la mémoire partagée.
    match windows::Win32::System::Threading::CreateEventW(Some(&sa), false, false, &HSTRING::from(AUDIO_EVENT_NAME)) {
        Ok(event) => {
            let _ = AUDIO_EVENT.set(event.0 as isize);
        }
        Err(e) => log(&format!("Événement audio indisponible : {e}")),
    }
    Ok(control)
}
