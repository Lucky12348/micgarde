//! Constants and structures shared by the APO (loaded by audiodg.exe) and the application.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// COM CLSID of the MicGarde APO.
pub const APO_CLSID: u128 = 0xA39C4BCE_1BCD_4E46_A3CB_DC4AE4483785;
pub const APO_CLSID_STR: &str = "{A39C4BCE-1BCD-4E46-A3CB-DC4AE4483785}";
pub const APO_NAME: &str = "MicGarde Noise Suppression";
pub const APO_COPYRIGHT: &str = "MicGarde contributors, MIT";

/// APO ↔ app protocol version: the app offers to update an older module.
pub const PROTOCOL: u32 = 5;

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
pub const CONTROL_NAME: &str = r"Global\MicGarde.Control.v3";
pub const AUDIO_EVENT_NAME: &str = r"Global\MicGarde.Audio.v3";
pub const CONTROL_MAGIC: u32 = u32::from_be_bytes(*b"MGC3");

/// Folder of the noise reduction models added by the user (administrators only can write
/// there: the audio service loads them).
pub const MODELS_DIR: &str = r"C:\Program Files\MicGarde\models";
/// Built-in local model (RNNoise); any other name is a file of MODELS_DIR.
pub const MODEL_DEFAULT: &str = "";
/// Older name of the built-in RNNoise, still accepted.
pub const MODEL_RNNOISE: &str = "rnnoise";
/// Longest model file name (UTF-8 bytes) carried by the shared memory.
pub const MODEL_NAME_MAX: usize = 60;

/// Model file names accepted on both sides: a plain file name (no folder), letters, digits,
/// `.`, `-` and `_`, ending in `.tar.gz` (DeepFilterNet) or `.rnnn` (RNNoise).
pub fn is_valid_model_file(name: &str) -> bool {
    (1..=MODEL_NAME_MAX).contains(&name.len())
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        && (name.ends_with(".tar.gz") || name.ends_with(".rnnn"))
}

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
/// - written by the application: `enabled`, `atten_db`, `engine`, `external_beat`, `output`, `out_seq`,
///   `model_name`, `model_gen`
/// - written by the APO: `heartbeat`, `sample_rate`, `in_peak`, `out_peak`, `load`, `input`,
///   `in_seq`, `active_engine`, `misses`, `model_loaded`, `model_failed`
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
    /// Local model chosen by the app (see MODEL_*), UTF-8 padded with zeros, published by
    /// incrementing `model_gen` (Release) after writing the name.
    pub model_name: [AtomicU32; MODEL_NAME_MAX / 4],
    pub model_gen: AtomicU32,
    /// Last `model_gen` the APO loaded, and the last one it could not load (it then keeps
    /// the built-in RNNoise).
    pub model_loaded: AtomicU32,
    pub model_failed: AtomicU32,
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

    /// Application side: chooses the local model.
    pub fn set_model(&self, name: &str) {
        let mut bytes = [0u8; MODEL_NAME_MAX];
        let n = name.len().min(MODEL_NAME_MAX);
        bytes[..n].copy_from_slice(&name.as_bytes()[..n]);
        for (cell, chunk) in self.model_name.iter().zip(bytes.chunks_exact(4)) {
            cell.store(u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]), Relaxed);
        }
        self.model_gen.fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// The chosen local model, if valid (the memory can be written by other processes).
    pub fn model(&self) -> Option<String> {
        let mut bytes = Vec::with_capacity(MODEL_NAME_MAX);
        for cell in &self.model_name {
            bytes.extend_from_slice(&cell.load(Relaxed).to_le_bytes());
        }
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
        let name = String::from_utf8(bytes[..end].to_vec()).ok()?;
        (name == MODEL_DEFAULT || name == MODEL_RNNOISE || is_valid_model_file(&name)).then_some(name)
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

    use super::*;

    #[test]
    fn model_names() {
        assert!(is_valid_model_file("DeepFilterNet3_ll_onnx.tar.gz"));
        assert!(is_valid_model_file("bd.rnnn"));
        for bad in ["", "../x.rnnn", "a\\b.rnnn", ".rnnn", "x.onnx", "x y.rnnn", "C:x.rnnn"] {
            assert!(!is_valid_model_file(bad), "{bad}");
        }
        // SAFETY: Control is atomics only, all-zero is a valid value.
        let c: Box<Control> = unsafe { Box::new(std::mem::zeroed()) };
        assert_eq!(c.model().as_deref(), Some(MODEL_DEFAULT));
        c.set_model("bd.rnnn");
        assert_eq!(c.model().as_deref(), Some("bd.rnnn"));
        assert_eq!(c.model_gen.load(Relaxed), 1);
    }
}
