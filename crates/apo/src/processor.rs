//! APO logic, independent of the COM plumbing.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use micgarde_shared::{APO_COPYRIGHT, APO_NAME, DEFAULT_ATTEN_DB};
use windows::Win32::Foundation::{E_INVALIDARG, S_FALSE, S_OK};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows_core::{Interface, HRESULT};

use crate::dsp::{Dsp, SAMPLE_RATE};
use crate::model::{Handover, Model};
use crate::resample::RateAdapter;
use crate::{control, log, media_type::FloatFormat, CLSID};

/// Latency reported to the audio engine (100 ns units): one 10 ms frame.
pub const LATENCY_HNS: i64 = 100_000;

/// Where the loader thread drops the model it built (with the `model_gen` it loaded).
type LoadSlot = Arc<Mutex<Option<(u32, Result<Handover, String>)>>>;

#[derive(Default)]
struct State {
    channels: usize,
    /// None: unsupported sample rate, or model unavailable → the sound passes through untouched.
    dsp: Option<Dsp>,
    /// Mic rate ≠ 48 kHz: conversion around the model.
    adapter: Option<RateAdapter>,
    /// Preallocated mono buffer (max block size), so nothing is allocated in real time.
    mono: Vec<f32>,
    /// `model_gen` last acted upon, and the model being loaded off the audio thread.
    model_gen: u32,
    loading: Option<LoadSlot>,
}

/// Loads the model chosen by the app (the caller falls back to RNNoise and reports a failure).
fn load_chosen(control: Option<&micgarde_shared::Control>, atten: f32) -> (u32, Result<Model, String>) {
    let gen = control.map_or(0, |c| c.model_gen.load(std::sync::atomic::Ordering::Acquire));
    let name = control.and_then(|c| c.model()).unwrap_or_default();
    let started = std::time::Instant::now();
    let result = Model::load(&name, atten).map_err(|e| format!("model “{name}”: {e}"));
    if result.is_ok() {
        let shown = if name.is_empty() { "RNNoise" } else { name.as_str() };
        log(&format!("Model {shown} loaded in {} ms", started.elapsed().as_millis()));
    }
    (gen, result)
}

/// Reports a load result to the app; on failure, falls back to the built-in RNNoise.
fn settle(control: Option<&micgarde_shared::Control>, gen: u32, result: Result<Model, String>, atten: f32) -> Result<Model, String> {
    match result {
        Ok(m) => {
            if let Some(c) = control {
                c.model_loaded.store(gen, Relaxed);
            }
            Ok(m)
        }
        Err(e) => {
            log(&format!("{e} → RNNoise"));
            if let Some(c) = control {
                c.model_failed.store(gen, Relaxed);
            }
            Model::load(micgarde_shared::MODEL_DEFAULT, atten)
        }
    }
}

#[derive(Default)]
pub struct Processor {
    state: Mutex<State>,
    calls: AtomicU64,
}

pub fn uncompressed(format: &IAudioMediaType) -> windows_core::Result<UNCOMPRESSEDAUDIOFORMAT> {
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    // SAFETY: valid interface supplied by the audio engine; f is local.
    unsafe { format.GetUncompressedAudioFormat(&mut f)? };
    Ok(f)
}

fn describe(f: &UNCOMPRESSEDAUDIOFORMAT) -> String {
    format!("{} channel(s), {} Hz, float={}", f.dwSamplesPerFrame, f.fFramesPerSecond, f.guidFormatType == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)
}

fn is_float32(f: &UNCOMPRESSEDAUDIOFORMAT) -> bool {
    f.guidFormatType == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT && f.dwBytesPerSampleContainer == 4 && f.dwValidBitsPerSample == 32
}

fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (slot, c) in out.iter_mut().take(N - 1).zip(text.encode_utf16()) {
        *slot = c;
    }
    out
}

/// Enables "flush-to-zero / denormals-are-zero" during processing, then restores the register:
/// avoids huge slowdowns on very quiet sounds without affecting the other APOs on the thread.
struct DenormalGuard(u32);

impl DenormalGuard {
    #[allow(deprecated)]
    fn new() -> Self {
        // SAFETY: reads/writes the current thread's MXCSR register only.
        unsafe {
            use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
            let old = _mm_getcsr();
            _mm_setcsr(old | 0x8040);
            DenormalGuard(old)
        }
    }
}

impl Drop for DenormalGuard {
    #[allow(deprecated)]
    fn drop(&mut self) {
        // SAFETY: restores the value read in new().
        unsafe { std::arch::x86_64::_mm_setcsr(self.0) }
    }
}

impl Processor {
    pub fn registration_properties() -> APO_REG_PROPERTIES {
        APO_REG_PROPERTIES {
            clsid: CLSID,
            Flags: APO_FLAG(
                APO_FLAG_INPLACE.0 | APO_FLAG_FRAMESPERSECOND_MUST_MATCH.0 | APO_FLAG_BITSPERSAMPLE_MUST_MATCH.0 | APO_FLAG_SAMPLESPERFRAME_MUST_MATCH.0,
            ),
            szFriendlyName: wide(APO_NAME),
            szCopyrightInfo: wide(APO_COPYRIGHT),
            u32MajorVersion: 1,
            u32MinorVersion: 0,
            u32MinInputConnections: 1,
            u32MaxInputConnections: 1,
            u32MinOutputConnections: 1,
            u32MaxOutputConnections: 1,
            u32MaxInstances: u32::MAX,
            u32NumAPOInterfaces: 1,
            iidAPOInterfaceList: [IAudioProcessingObject::IID],
        }
    }

    pub fn initialize(&self, _size: u32) -> HRESULT {
        S_OK
    }

    /// Negotiation: float32 is accepted as is; otherwise we offer the same format as float32
    /// (S_FALSE + proposed format), as the IsInput/OutputFormatSupported contract specifies.
    pub fn negotiate(&self, requested: Option<&IAudioMediaType>, proposed: &mut Option<IAudioMediaType>) -> HRESULT {
        let Some(requested) = requested else { return E_INVALIDARG };
        let f = match uncompressed(requested) {
            Ok(f) => f,
            Err(e) => return e.code(),
        };
        if is_float32(&f) {
            *proposed = Some(requested.clone());
            S_OK
        } else {
            *proposed = Some(FloatFormat::create(f.dwSamplesPerFrame, f.fFramesPerSecond, f.dwChannelMask));
            S_FALSE
        }
    }

    pub fn input_channels(&self) -> u32 {
        self.state.lock().map(|s| s.channels as u32).unwrap_or(0)
    }

    pub fn lock_for_process(&self, inputs: &[*const APO_CONNECTION_DESCRIPTOR], outputs: &[*const APO_CONNECTION_DESCRIPTOR]) -> HRESULT {
        if inputs.len() != 1 || outputs.len() != 1 {
            return APOERR_NUM_CONNECTIONS_INVALID;
        }
        // SAFETY: valid descriptors supplied by the audio engine during the call.
        let input = unsafe { &*inputs[0] };
        let Some(format) = input.pFormat.as_ref() else { return APOERR_FORMAT_NOT_SUPPORTED };
        let f = match uncompressed(format) {
            Ok(f) => f,
            Err(e) => return e.code(),
        };
        if !is_float32(&f) {
            return APOERR_FORMAT_NOT_SUPPORTED;
        }

        let control = control::get();
        let atten = control.map_or(DEFAULT_ATTEN_DB, |c| c.atten_db());
        let mut model_gen = 0;
        // Any common rate is converted to 48 kHz around the model.
        let rate = f.fFramesPerSecond as u32;
        let dsp = if (8_000..=384_000).contains(&rate) {
            let (gen, result) = load_chosen(control, atten);
            model_gen = gen;
            match settle(control, gen, result, atten).map(Dsp::new) {
                Ok(d) => {
                    let conversion = if rate == SAMPLE_RATE { String::new() } else { format!(", converted {rate} Hz ↔ 48 kHz") };
                    log(&format!("Stream locked [{}]{conversion}", describe(&f)));
                    Some(d)
                }
                Err(e) => {
                    log(&format!("Stream locked [{}]: {e} → sound left unprocessed", describe(&f)));
                    None
                }
            }
        } else {
            log(&format!("Stream locked [{}]: unsupported sample rate → sound left unprocessed", describe(&f)));
            None
        };
        let adapter = (dsp.is_some() && rate != SAMPLE_RATE).then(|| RateAdapter::new(rate, input.u32MaxFrameCount as usize));
        if let Some(c) = control {
            c.sample_rate.store(f.fFramesPerSecond as u32, std::sync::atomic::Ordering::Relaxed);
        }

        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.channels = f.dwSamplesPerFrame as usize;
        state.mono = vec![0.0; input.u32MaxFrameCount as usize];
        state.dsp = dsp;
        state.adapter = adapter;
        state.model_gen = model_gen;
        state.loading = None;
        S_OK
    }

    pub fn unlock_for_process(&self) -> HRESULT {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.dsp = None;
        state.adapter = None;
        S_OK
    }

    pub fn latency(&self) -> i64 {
        LATENCY_HNS
    }

    /// audiodg real-time thread: no blocking wait, no allocation outside the model.
    pub fn process(&self, input: &APO_CONNECTION_PROPERTY, output: &mut APO_CONNECTION_PROPERTY) {
        self.calls.fetch_add(1, Relaxed);
        let frames = input.u32ValidFrameCount as usize;
        output.u32ValidFrameCount = input.u32ValidFrameCount;
        output.u32BufferFlags = input.u32BufferFlags;

        let Ok(mut guard) = self.state.try_lock() else { return copy_through(input, output, 0) };
        let state = &mut *guard;
        let channels = state.channels;
        let samples = frames * channels;
        if samples == 0 || frames > state.mono.len() {
            return copy_through(input, output, samples);
        }
        // SAFETY: interleaved float32 buffers of `frames` frames (format locked in LockForProcess).
        let (src, dst) = unsafe {
            (
                std::slice::from_raw_parts(input.pBuffer as *const f32, samples),
                std::slice::from_raw_parts_mut(output.pBuffer as *mut f32, samples),
            )
        };
        let Some(dsp) = state.dsp.as_mut() else {
            if src.as_ptr() != dst.as_ptr() {
                dst.copy_from_slice(src);
            }
            return;
        };

        let control = control::get();
        let enabled = control.map_or(true, |c| c.is_enabled());
        let atten = control.map_or(DEFAULT_ATTEN_DB, |c| c.atten_db());

        // Model chosen in the app: loaded on a separate thread, swapped in once ready.
        if let Some(c) = control {
            let gen = c.model_gen.load(Relaxed);
            if gen != state.model_gen && state.loading.is_none() {
                state.model_gen = gen;
                let slot = Arc::new(Mutex::new(None));
                let target = slot.clone();
                let spawned = std::thread::Builder::new().name("micgarde-model".into()).spawn(move || {
                    let (gen, result) = load_chosen(control::get(), atten);
                    if let Ok(mut s) = target.lock() {
                        *s = Some((gen, result.map(Handover)));
                    }
                });
                if spawned.is_ok() {
                    state.loading = Some(slot);
                }
            }
            let ready = state.loading.as_ref().and_then(|slot| slot.try_lock().ok().and_then(|mut s| s.take()));
            if let Some((gen, result)) = ready {
                state.loading = None;
                // A model that failed leaves the current one in place (nothing heavy on this thread).
                match result {
                    Ok(model) => {
                        dsp.set_model(model.0);
                        c.model_loaded.store(gen, Relaxed);
                    }
                    Err(e) => {
                        log(&format!("{e} → current model kept"));
                        c.model_failed.store(gen, Relaxed);
                    }
                }
            }
        }
        let silent = input.u32BufferFlags == BUFFER_SILENT;

        // Mono downmix (the model processes one channel), processing, then copy to every channel.
        let mono = &mut state.mono[..frames];
        let mut in_peak = 0f32;
        for (m, frame) in mono.iter_mut().zip(src.chunks_exact(channels)) {
            *m = if silent { 0.0 } else { frame.iter().sum::<f32>() / channels as f32 };
            in_peak = in_peak.max(m.abs());
        }
        {
            let _ftz = DenormalGuard::new();
            match state.adapter.as_mut() {
                Some(adapter) => adapter.run(mono, |wide| dsp.process(wide, enabled, atten, control)),
                None => dsp.process(mono, enabled, atten, control),
            }
        }
        let mut out_peak = 0f32;
        for (frame, &m) in dst.chunks_exact_mut(channels).zip(mono.iter()) {
            frame.fill(m);
            out_peak = out_peak.max(m.abs());
        }
        // The model's delay can output sound from a block flagged silent: report it.
        output.u32BufferFlags = BUFFER_VALID;

        if let Some(c) = control {
            c.push_peaks(in_peak, out_peak);
            c.load.store(dsp.load().to_bits(), Relaxed);
            c.heartbeat.fetch_add(1, Relaxed);
        }
    }
}

fn copy_through(input: &APO_CONNECTION_PROPERTY, output: &mut APO_CONNECTION_PROPERTY, samples: usize) {
    if samples > 0 && input.pBuffer != output.pBuffer {
        // SAFETY: `samples` float32 buffers supplied by the audio engine.
        unsafe { std::ptr::copy_nonoverlapping(input.pBuffer as *const f32, output.pBuffer as *mut f32, samples) }
    }
}
