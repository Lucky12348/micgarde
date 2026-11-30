//! Application-side access to the shared control block created by the APO inside audiodg.

use micgarde_shared::{Control, CONTROL_MAGIC, CONTROL_NAME};
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, FILE_MAP_READ, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS};

/// View of the control block; closed automatically.
pub struct ControlView {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

impl ControlView {
    /// None until audiodg has loaded the APO (no open mic stream).
    pub fn open() -> Option<Self> {
        // SAFETY: Win32 calls; the view stays valid until Drop.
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
        // SAFETY: view of Control::SIZE bytes, page aligned, alive as long as self exists.
        unsafe { &*(self.view.Value as *const Control) }
    }
}

impl Drop for ControlView {
    fn drop(&mut self) {
        // SAFETY: view and handle opened in open(), released exactly once.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}
