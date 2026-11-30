//! External noise reduction engine (NVIDIA), on a dedicated app thread.
//!
//! The APO (inside audiodg) drops each 10 ms block into shared memory and signals an
//! event; this thread processes it and returns it in the output ring. The APO reads it back
//! EXTERNAL_LAG blocks later. While this thread beats (`external_beat`), the APO uses it;
//! if it stops (app closed, error), the APO falls back to DeepFilterNet on its own.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Arc, Mutex};

use micgarde_shared::{Control, AUDIO_EVENT_NAME, ENGINE_DEEPFILTER, ENGINE_EXTERNAL, FRAME, RING};
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{OpenEventW, SetThreadPriority, GetCurrentThread, WaitForSingleObject, SYNCHRONIZATION_SYNCHRONIZE, THREAD_PRIORITY_TIME_CRITICAL};

use crate::afx::{Denoiser, Unavailable};
use crate::control_client::ControlView;
use crate::settings::log;

#[derive(Clone, Debug, PartialEq)]
pub enum EngineStatus {
    Starting,
    Running,
    /// Waiting for the audio module (no app is using the mic).
    Waiting,
    Failed(Unavailable),
}

/// Processing applied by the thread: NVIDIA, or a plain gain to test the channel.
pub enum Kind {
    Nvidia,
    TestGain(f32),
}

trait Effect {
    fn frame(&self) -> usize;
    fn set_intensity(&mut self, value: f32);
    fn run(&mut self, input: &[f32], output: &mut [f32]) -> bool;
}

impl Effect for Denoiser {
    fn frame(&self) -> usize {
        self.frame
    }
    fn set_intensity(&mut self, value: f32) {
        Denoiser::set_intensity(self, value)
    }
    fn run(&mut self, input: &[f32], output: &mut [f32]) -> bool {
        Denoiser::run(self, input, output)
    }
}

struct Gain(f32);

impl Effect for Gain {
    fn frame(&self) -> usize {
        FRAME
    }
    fn set_intensity(&mut self, _value: f32) {}
    fn run(&mut self, input: &[f32], output: &mut [f32]) -> bool {
        for (o, i) in output.iter_mut().zip(input) {
            *o = i * self.0;
        }
        true
    }
}

pub struct ExternalEngine {
    stop: Arc<AtomicBool>,
    intensity: Arc<AtomicU32>,
    status: Arc<Mutex<EngineStatus>>,
}

/// Generation of the current engine: an old thread still shutting down must not
/// switch the module back to DeepFilterNet over the new engine.
static GENERATION: AtomicU32 = AtomicU32::new(0);

impl ExternalEngine {
    pub fn start(intensity: f32) -> ExternalEngine {
        Self::start_kind(Kind::Nvidia, intensity)
    }

    pub fn start_kind(kind: Kind, intensity: f32) -> ExternalEngine {
        let stop = Arc::new(AtomicBool::new(false));
        let level = Arc::new(AtomicU32::new(intensity.to_bits()));
        let status = Arc::new(Mutex::new(EngineStatus::Starting));
        let (s, l, st) = (stop.clone(), level.clone(), status.clone());
        let generation = GENERATION.fetch_add(1, Relaxed).wrapping_add(1);
        let spawned = std::thread::Builder::new().name("micgarde-nvidia".into()).spawn(move || worker(kind, generation, s, l, st));
        if let Err(e) = spawned {
            set(&status, EngineStatus::Failed(Unavailable::Failed(format!("thread: {e}"))));
        }
        ExternalEngine { stop, intensity: level, status }
    }

    pub fn set_intensity(&self, value: f32) {
        self.intensity.store(value.to_bits(), Relaxed);
    }

    pub fn status(&self) -> EngineStatus {
        self.status.lock().map(|s| s.clone()).unwrap_or(EngineStatus::Starting)
    }
}

/// Stops without waiting: the thread may be loading the NVIDIA model (several
/// seconds on first run); the UI must not freeze. It stops on its own.
impl Drop for ExternalEngine {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
    }
}

fn set(status: &Mutex<EngineStatus>, value: EngineStatus) {
    if let Ok(mut s) = status.lock() {
        if *s != value {
            *s = value;
        }
    }
}

/// Adapts 480-sample blocks to the NVIDIA engine's frame size (if different).
struct Framer {
    pending: Vec<f32>,
    ready: std::collections::VecDeque<f32>,
    out: Vec<f32>,
}

fn worker(kind: Kind, generation: u32, stop: Arc<AtomicBool>, intensity: Arc<AtomicU32>, status: Arc<Mutex<EngineStatus>>) {
    // SAFETY: priority of the current thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
    }
    let mut denoiser: Box<dyn Effect> = match kind {
        Kind::TestGain(g) => Box::new(Gain(g)),
        Kind::Nvidia => match Denoiser::load(f32::from_bits(intensity.load(Relaxed))) {
            Ok(d) => Box::new(d),
            Err(e) => {
                log(&format!("NVIDIA engine unavailable: {e:?}"));
                return set(&status, EngineStatus::Failed(e));
            }
        },
    };
    let nv = denoiser.frame();
    log(&format!("External engine loaded ({nv}-sample frames)"));
    if stop.load(Relaxed) {
        return; // abandoned during loading (engine change, app closed)
    }
    let mut framer = Framer { pending: Vec::with_capacity(nv * 2), ready: std::collections::VecDeque::new(), out: vec![0.0; nv] };
    if nv != FRAME {
        framer.ready.extend(std::iter::repeat_n(0.0, nv)); // headroom: one NVIDIA frame
    }

    let mut view: Option<ControlView> = None;
    let mut event = HANDLE::default();
    let mut processed = 0u32;
    let mut frame_in = [0f32; FRAME];
    let mut frame_out = [0f32; FRAME];

    while !stop.load(Relaxed) {
        if view.is_none() {
            view = ControlView::open();
            if let Some(v) = &view {
                // SAFETY: opens the named event created by the APO.
                event = unsafe { OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &HSTRING::from(AUDIO_EVENT_NAME)) }.unwrap_or_default();
                processed = v.get().in_seq.load(Acquire);
                v.get().engine.store(ENGINE_EXTERNAL, Relaxed);
            } else {
                set(&status, EngineStatus::Waiting);
                std::thread::sleep(std::time::Duration::from_millis(500));
                continue;
            }
        }
        let c: &Control = view.as_ref().expect("opened above").get();

        // Wait for a block (or 50 ms: the heartbeat continues even without audio).
        if !event.is_invalid() {
            // SAFETY: valid event handle.
            unsafe {
                WaitForSingleObject(event, 50);
            }
        } else {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        c.external_beat.fetch_add(1, Relaxed);
        c.engine.store(ENGINE_EXTERNAL, Relaxed);
        denoiser.set_intensity(f32::from_bits(intensity.load(Relaxed)));
        set(&status, if c.active_engine.load(Relaxed) == ENGINE_EXTERNAL { EngineStatus::Running } else { EngineStatus::Waiting });

        let available = c.in_seq.load(Acquire);
        if available.wrapping_sub(processed) as usize > RING {
            processed = available.wrapping_sub(1); // too far behind: restart from now
        }
        while processed != available {
            let slot = processed as usize % RING;
            Control::read_frame(&c.input[slot], &mut frame_in);
            if nv == FRAME {
                if !denoiser.run(&frame_in, &mut frame_out) {
                    frame_out.copy_from_slice(&frame_in);
                }
            } else {
                framer.pending.extend_from_slice(&frame_in);
                while framer.pending.len() >= nv {
                    let chunk: Vec<f32> = framer.pending.drain(..nv).collect();
                    if !denoiser.run(&chunk, &mut framer.out) {
                        framer.out.copy_from_slice(&chunk);
                    }
                    framer.ready.extend(framer.out.iter().copied());
                }
                for s in frame_out.iter_mut() {
                    *s = framer.ready.pop_front().unwrap_or(0.0);
                }
            }
            Control::write_frame(&c.output[slot], &frame_out);
            processed = processed.wrapping_add(1);
            c.out_seq.store(processed, Release);
        }
    }

    if let (Some(v), true) = (&view, GENERATION.load(Relaxed) == generation) {
        v.get().engine.store(ENGINE_DEEPFILTER, Relaxed);
    }
    if !event.is_invalid() {
        // SAFETY: handle opened by this thread.
        unsafe {
            let _ = CloseHandle(event);
        }
    }
}
