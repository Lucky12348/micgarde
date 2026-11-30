//! Constants and structures shared by the APO (loaded by audiodg.exe) and the application.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// COM CLSID of the MicGarde APO.
pub const APO_CLSID: u128 = 0xA39C4BCE_1BCD_4E46_A3CB_DC4AE4483785;
pub const APO_CLSID_STR: &str = "{A39C4BCE-1BCD-4E46-A3CB-DC4AE4483785}";
pub const APO_NAME: &str = "MicGarde Noise Suppression";
pub const APO_COPYRIGHT: &str = "MicGarde contributors, MIT";

/// APO ↔ app protocol version: the app offers to update an older module.
pub const PROTOCOL: u32 = 4;

/// HKLM key holding the installed module's state (endpoint, protocol, owner).
pub const STATE_KEY: &str = r"SOFTWARE\MicGarde";
/// Value (REG_SZ) with the SID of the Windows account that installed the module: only that
/// account (plus SYSTEM, the audio service and administrators) can open the shared memory.
pub const OWNER_SID_VALUE: &str = "UserSid";

/// Strict check of a textual SID ("S-1-5-21-…"): it ends up in a security descriptor.
pub fn is_valid_sid(sid: &str) -> bool {
    let mut parts = sid.split('-');
    parts.next() == Some("S")
        && sid.len() <= 184
        && sid.split('-').count() >= 3
        && parts.all(|p| !p.is_empty() && p.len() <= 10 && p.bytes().all(|b| b.is_ascii_digit()))
}


/// Shared control memory and "audio block available" event, created by the APO.
pub const CONTROL_NAME: &str = r"Global\MicGarde.Control.v2";
pub const AUDIO_EVENT_NAME: &str = r"Global\MicGarde.Audio.v2";
pub const CONTROL_MAGIC: u32 = u32::from_be_bytes(*b"MGC2");

/// Default attenuation limit (dB); 100 = unlimited.
pub const DEFAULT_ATTEN_DB: f32 = 24.0;

/// Size of an exchanged audio block (10 ms at 48 kHz) and number of blocks per ring.
pub const FRAME: usize = 480;
pub const RING: usize = 16;
/// Delay (in blocks) between sending a block to the external engine and getting it back.
pub const EXTERNAL_LAG: u32 = 2;

/// Noise reduction engines.
pub const ENGINE_DEEPFILTER: u32 = 0;
pub const ENGINE_EXTERNAL: u32 = 1;

/// Control block in shared memory. Atomics only: readable and writable without a
/// lock from audiodg's real-time thread and from the application.
///
/// - written by the application: `enabled`, `atten_db`, `engine`, `external_beat`, `output`, `out_seq`
/// - written by the APO: `heartbeat`, `sample_rate`, `in_peak`, `out_peak`, `load`, `input`,
///   `in_seq`, `active_engine`, `misses`
///
/// Audio exchange: the writer fills block `seq % RING` (Relaxed) then publishes `seq + 1`
/// (Release); the reader loads the counter (Acquire) before the samples.
#[repr(C)]
pub struct Control {
    pub magic: AtomicU32,
    pub enabled: AtomicU32,
    pub atten_db: AtomicU32,  // f32 (bits)
    pub heartbeat: AtomicU32, // incremented on every processed block
    pub sample_rate: AtomicU32,
    pub in_peak: AtomicU32,  // f32 >= 0 (bits): bit order follows value order
    pub out_peak: AtomicU32, // idem
    pub load: AtomicU32,     // f32 (bits): compute time / audio duration (DeepFilterNet)
    /// Engine requested by the app (ENGINE_*); the APO only uses it while `external_beat` advances.
    pub engine: AtomicU32,
    pub external_beat: AtomicU32,
    /// Engine actually used by the APO (ENGINE_*).
    pub active_engine: AtomicU32,
    /// Blocks the external engine did not return in time (replaced by the raw sound).
    pub misses: AtomicU32,
    /// Intensity for the external engine (0…1, f32 bits).
    pub intensity: AtomicU32,
    /// APO instance (one mic stream) that owns the external channel, and its heartbeat: only one
    /// stream at a time sends its audio to the app, the others stay on DeepFilterNet.
    pub owner: AtomicU32,
    pub owner_beat: AtomicU32,
    pub in_seq: AtomicU32,
    pub out_seq: AtomicU32,
    pub input: [[AtomicU32; FRAME]; RING],
    pub output: [[AtomicU32; FRAME]; RING],
}

impl Control {
    pub const SIZE: usize = std::mem::size_of::<Control>();

    /// Defaults on first mapping (memory starts zeroed): reduction enabled.
    pub fn init_if_new(&self) {
        if self.magic.compare_exchange(0, u32::MAX, Relaxed, Relaxed).is_ok() {
            self.enabled.store(1, Relaxed);
            self.atten_db.store(DEFAULT_ATTEN_DB.to_bits(), Relaxed);
            self.intensity.store(1.0f32.to_bits(), Relaxed);
            self.magic.store(CONTROL_MAGIC, Relaxed);
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Relaxed) != 0
    }

    /// Clamped value: the shared memory can be modified by other processes.
    pub fn atten_db(&self) -> f32 {
        let v = f32::from_bits(self.atten_db.load(Relaxed));
        if v.is_finite() { v.clamp(0.0, 100.0) } else { DEFAULT_ATTEN_DB }
    }

    pub fn intensity(&self) -> f32 {
        let v = f32::from_bits(self.intensity.load(Relaxed));
        if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 }
    }

    pub fn push_peaks(&self, input: f32, output: f32) {
        self.in_peak.fetch_max(input.abs().to_bits(), Relaxed);
        self.out_peak.fetch_max(output.abs().to_bits(), Relaxed);
    }

    /// Reads then resets the peaks (application side).
    pub fn take_peaks(&self) -> (f32, f32) {
        (f32::from_bits(self.in_peak.swap(0, Relaxed)), f32::from_bits(self.out_peak.swap(0, Relaxed)))
    }

    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Relaxed))
    }

    pub fn write_frame(slot: &[AtomicU32; FRAME], samples: &[f32]) {
        for (cell, s) in slot.iter().zip(samples) {
            cell.store(s.to_bits(), Relaxed);
        }
    }

    pub fn read_frame(slot: &[AtomicU32; FRAME], samples: &mut [f32]) {
        for (cell, s) in slot.iter().zip(samples.iter_mut()) {
            *s = f32::from_bits(cell.load(Relaxed));
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sid_validation() {
        assert!(super::is_valid_sid("S-1-5-21-1004336348-1177238915-682003330-1001"));
        assert!(!super::is_valid_sid("S-1-5-21-1;(A;;GA;;;WD)"));
        assert!(!super::is_valid_sid("WD"));
        assert!(!super::is_valid_sid("S-1"));
        assert!(!super::is_valid_sid("S-1-5-"));
    }
}
