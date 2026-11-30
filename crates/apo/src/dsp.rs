//! DeepFilterNet3 noise reduction on a 48 kHz mono signal, in blocks of any size.
//!
//! The model works on fixed frames (hop = 480 samples = 10 ms): preallocated ring
//! buffers decouple the audio engine's block size from the model's. The output is
//! delayed by one frame (10 ms), a constant latency whether reduction is on or off.

use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};
use std::time::Instant;

use micgarde_shared::{Control, ENGINE_DEEPFILTER, ENGINE_EXTERNAL, EXTERNAL_LAG, FRAME, RING};

use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;

use crate::log;

pub const SAMPLE_RATE: u32 = 48_000;
const FIFO_CAPACITY: usize = 8192;

/// f32 ring buffer that never allocates after creation.
struct Fifo {
    buf: Vec<f32>,
    read: usize,
    len: usize,
}

impl Fifo {
    fn new(capacity: usize) -> Self {
        Fifo { buf: vec![0.0; capacity], read: 0, len: 0 }
    }

    fn len(&self) -> usize {
        self.len
    }

    /// Appends what fits; the rest is dropped (does not happen in normal operation).
    fn push(&mut self, data: &[f32]) {
        let cap = self.buf.len();
        for &s in data.iter().take(cap - self.len) {
            let write = (self.read + self.len) % cap;
            self.buf[write] = s;
            self.len += 1;
        }
    }

    /// Fills `out`; pads with silence if samples are missing.
    fn pop(&mut self, out: &mut [f32]) {
        let cap = self.buf.len();
        for slot in out.iter_mut() {
            if self.len == 0 {
                *slot = 0.0;
                continue;
            }
            *slot = self.buf[self.read];
            self.read = (self.read + 1) % cap;
            self.len -= 1;
        }
    }
}

pub struct Dsp {
    model: DfTract,
    hop: usize,
    input: Fifo,
    output: Fifo,
    noisy: Array2<f32>,
    enhanced: Array2<f32>,
    atten_db: f32,
    load: f32,
    failed: bool,
    /// Raw blocks already sent to the external engine (fallback if a block comes back late).
    sent: Vec<[f32; FRAME]>,
    /// Last seen external engine heartbeat, and blocks elapsed since.
    external_beat: u32,
    beat_age: u32,
    /// Identifier of this instance for external channel ownership, and tracking of the
    /// current owner's heartbeat (to take over an abandoned channel).
    id: u32,
    owner_beat: u32,
    owner_age: u32,
    /// Did the previous block go through the external engine? (reset when switching back)
    was_external: bool,
}

static NEXT_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

/// The external engine counts as alive if it beat within the last 30 blocks (300 ms).
const EXTERNAL_TIMEOUT_BLOCKS: u32 = 30;

impl Dsp {
    pub fn new(atten_db: f32) -> Result<Self, String> {
        let params = RuntimeParams::default_with_ch(1).with_atten_lim(atten_db);
        let model = DfTract::new(DfParams::default(), &params).map_err(|e| format!("DeepFilterNet model: {e}"))?;
        if model.sr != SAMPLE_RATE as usize {
            return Err(format!("unexpected model sample rate: {}", model.sr));
        }
        let hop = model.hop_size;
        let mut output = Fifo::new(FIFO_CAPACITY);
        output.push(&vec![0.0; hop]); // one frame of headroom: fixed 10 ms latency
        Ok(Dsp {
            model,
            hop,
            input: Fifo::new(FIFO_CAPACITY),
            output,
            noisy: Array2::zeros((1, hop)),
            enhanced: Array2::zeros((1, hop)),
            atten_db,
            load: 0.0,
            failed: false,
            sent: vec![[0.0; FRAME]; RING],
            external_beat: 0,
            beat_age: EXTERNAL_TIMEOUT_BLOCKS,
            // unique within and across processes (audiodg restarts with another pid)
            id: (std::process::id() << 12) ^ NEXT_ID.fetch_add(1, Relaxed) | 1,
            owner_beat: 0,
            owner_age: 0,
            was_external: false,
        })
    }

    /// Claims the external channel for this stream: free, already ours, or abandoned (its
    /// owner has not beaten for 30 blocks).
    fn claim_channel(&mut self, c: &Control) -> bool {
        let owner = c.owner.load(Acquire);
        if owner == self.id {
            c.owner_beat.fetch_add(1, Relaxed);
            return true;
        }
        let beat = c.owner_beat.load(Relaxed);
        if beat != self.owner_beat {
            self.owner_beat = beat;
            self.owner_age = 0;
        } else {
            self.owner_age = self.owner_age.saturating_add(1);
        }
        let free = owner == 0 || self.owner_age >= EXTERNAL_TIMEOUT_BLOCKS;
        free && c.owner.compare_exchange(owner, self.id, AcqRel, Relaxed).is_ok()
    }

    /// External engine requested and alive (its heartbeat advances).
    fn external_alive(&mut self, c: &Control) -> bool {
        let beat = c.external_beat.load(Relaxed);
        if beat != self.external_beat {
            self.external_beat = beat;
            self.beat_age = 0;
        } else {
            self.beat_age = self.beat_age.saturating_add(1);
        }
        c.engine.load(Relaxed) == ENGINE_EXTERNAL && self.beat_age < EXTERNAL_TIMEOUT_BLOCKS
    }

    /// Sends the current block to the external engine and gets back the one sent EXTERNAL_LAG
    /// blocks earlier; if it is not ready, that block is returned raw (no gap in the sound).
    fn process_external(&mut self, c: &Control) {
        let seq = c.in_seq.load(Relaxed);
        let slot = seq as usize % RING;
        let noisy = self.noisy.as_slice().expect("contigu");
        Control::write_frame(&c.input[slot], noisy);
        self.sent[slot].copy_from_slice(noisy);
        c.in_seq.store(seq.wrapping_add(1), Release);
        crate::control::signal_audio();

        let want = seq.wrapping_sub(EXTERNAL_LAG);
        let ready = c.out_seq.load(Acquire).wrapping_sub(want) as i32 > 0;
        let out = self.enhanced.as_slice_mut().expect("contigu");
        if ready {
            Control::read_frame(&c.output[want as usize % RING], out);
            // Data from another process: clamp it (no NaN/infinity, no clipping).
            for s in out.iter_mut() {
                *s = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
            }
        } else {
            out.copy_from_slice(&self.sent[want as usize % RING]);
            c.misses.fetch_add(1, Relaxed);
        }
    }

    /// Average load: compute time / audio duration (0.02 = 2 % of one core).
    pub fn load(&self) -> f32 {
        self.load
    }

    /// Processes `io` (mono) in place, with DeepFilterNet or with the external engine (app) when it
    /// is requested and alive.
    pub fn process(&mut self, io: &mut [f32], enabled: bool, atten_db: f32, control: Option<&Control>) {
        self.input.push(io);
        while self.input.len() >= self.hop {
            let noisy = self.noisy.as_slice_mut().expect("contigu");
            self.input.pop(noisy);
            let external = match control {
                Some(c) if self.hop == FRAME && enabled => self.external_alive(c) && self.claim_channel(c),
                _ => false,
            };
            if let Some(c) = control {
                if external {
                    c.active_engine.store(ENGINE_EXTERNAL, Relaxed);
                } else {
                    // release the channel if we held it; only a stream with no external competitor
                    // announces DeepFilterNet (otherwise it would overwrite the owner's info)
                    let _ = c.owner.compare_exchange(self.id, 0, AcqRel, Relaxed);
                    if c.owner.load(Relaxed) == 0 {
                        c.active_engine.store(ENGINE_DEEPFILTER, Relaxed);
                    }
                }
            }
            // Back to DeepFilterNet after the external engine: the model's internal state dates from
            // the last time it ran, reset it to avoid a degraded transition.
            if self.was_external && !external {
                let _ = self.model.init();
            }
            self.was_external = external;
            if enabled && external {
                self.process_external(control.expect("checked above"));
            } else if enabled && !self.failed {
                if atten_db != self.atten_db {
                    self.model.set_atten_lim(atten_db);
                    self.atten_db = atten_db;
                }
                let started = Instant::now();
                if let Err(e) = self.model.process(self.noisy.view(), self.enhanced.view_mut()) {
                    log(&format!("DeepFilterNet error, reduction disabled: {e}"));
                    self.failed = true;
                    self.enhanced.assign(&self.noisy);
                }
                let ratio = started.elapsed().as_secs_f32() * SAMPLE_RATE as f32 / self.hop as f32;
                self.load = self.load * 0.98 + ratio * 0.02;
            } else {
                self.enhanced.assign(&self.noisy);
            }
            self.output.push(self.enhanced.as_slice().expect("contigu"));
        }
        self.output.pop(io);
    }
}

impl Drop for Dsp {
    /// Stream stopped: release the external channel so another stream can take it right away.
    fn drop(&mut self) {
        if let Some(c) = crate::control::get() {
            let _ = c.owner.compare_exchange(self.id, 0, AcqRel, Relaxed);
        }
    }
}
