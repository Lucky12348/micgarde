//! Accès côté application au bloc de contrôle partagé créé par l'APO dans audiodg.

use micgarde_shared::{Control, CONTROL_MAGIC, CONTROL_NAME};
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS};

/// Vue sur le bloc de contrôle ; fermée automatiquement.
pub struct ControlView {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl ControlView {
    /// None tant que l'APO n'a pas encore été chargé par audiodg (aucun flux micro ouvert).
    pub fn open() -> Option<Self> {
        // SAFETY: appels Win32 ; la vue reste valide jusqu'au Drop.
        unsafe {
            let handle = OpenFileMappingW((FILE_MAP_READ | FILE_MAP_WRITE).0, false, &HSTRING::from(CONTROL_NAME)).ok()?;
            let view = MapViewOfFile(handle, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, Control::SIZE);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return None;
            }
            let this = ControlView { handle, view };
            (this.get().magic.load(std::sync::atomic::Ordering::Relaxed) == CONTROL_MAGIC).then_some(this)
        }
    }

    pub fn get(&self) -> &Control {
        // SAFETY: vue de Control::SIZE octets, alignée sur une page, vivante tant que self existe.
        unsafe { &*(self.view.Value as *const Control) }
    }
}

impl Drop for ControlView {
    fn drop(&mut self) {
        // SAFETY: vue et handle ouverts dans open(), libérés une seule fois.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}
