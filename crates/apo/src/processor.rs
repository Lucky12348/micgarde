//! Logique de l'APO, indépendante de la mécanique COM.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

use micgarde_shared::{APO_COPYRIGHT, APO_NAME, DEFAULT_ATTEN_DB};
use windows::Win32::Foundation::{E_INVALIDARG, S_FALSE, S_OK};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Multimedia::KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;
use windows_core::{Interface, HRESULT};

use crate::dsp::{Dsp, SAMPLE_RATE};
use crate::{control, log, media_type::FloatFormat, CLSID};

/// Latence annoncée au moteur audio (unités de 100 ns) : une trame de 10 ms.
pub const LATENCY_HNS: i64 = 100_000;

#[derive(Default)]
struct State {
    channels: usize,
    /// None : format autre que 48 kHz, ou modèle indisponible → le son passe sans traitement.
    dsp: Option<Dsp>,
    /// Tampon mono préalloué (taille max d'un bloc), pour ne rien allouer en temps réel.
    mono: Vec<f32>,
}

#[derive(Default)]
pub struct Processor {
    state: Mutex<State>,
    calls: AtomicU64,
}

pub fn uncompressed(format: &IAudioMediaType) -> windows_core::Result<UNCOMPRESSEDAUDIOFORMAT> {
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    // SAFETY: interface valide fournie par le moteur audio ; f est local.
    unsafe { format.GetUncompressedAudioFormat(&mut f)? };
    Ok(f)
}

fn describe(f: &UNCOMPRESSEDAUDIOFORMAT) -> String {
    format!("{} canal(aux), {} Hz, float={}", f.dwSamplesPerFrame, f.fFramesPerSecond, f.guidFormatType == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)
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

/// Active « flush-to-zero / denormals-are-zero » le temps du calcul, puis restaure le registre :
/// évite des ralentissements énormes sur les sons très faibles sans gêner les autres APO du thread.
struct DenormalGuard(u32);

impl DenormalGuard {
    #[allow(deprecated)]
    fn new() -> Self {
        // SAFETY: lecture/écriture du registre MXCSR du thread courant uniquement.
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
        // SAFETY: restaure la valeur lue dans new().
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

    /// Négociation : float32 accepté tel quel ; sinon on propose la même chose en float32
    /// (S_FALSE + format proposé), comme le prévoit le contrat IsInput/OutputFormatSupported.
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
        // SAFETY: descripteurs valides fournis par le moteur audio pendant l'appel.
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
        let dsp = if f.fFramesPerSecond as u32 == SAMPLE_RATE {
            let started = std::time::Instant::now();
            match Dsp::new(atten) {
                Ok(d) => {
                    log(&format!("Flux verrouillé [{}] : DeepFilterNet3 chargé en {} ms", describe(&f), started.elapsed().as_millis()));
                    Some(d)
                }
                Err(e) => {
                    log(&format!("Flux verrouillé [{}] : {e} → son non traité", describe(&f)));
                    None
                }
            }
        } else {
            log(&format!("Flux verrouillé [{}] : fréquence ≠ 48 kHz → son non traité", describe(&f)));
            None
        };
        if let Some(c) = control {
            c.sample_rate.store(f.fFramesPerSecond as u32, std::sync::atomic::Ordering::Relaxed);
        }

        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.channels = f.dwSamplesPerFrame as usize;
        state.mono = vec![0.0; input.u32MaxFrameCount as usize];
        state.dsp = dsp;
        S_OK
    }

    pub fn unlock_for_process(&self) -> HRESULT {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.dsp = None;
        S_OK
    }

    pub fn latency(&self) -> i64 {
        LATENCY_HNS
    }

    /// Thread temps réel d'audiodg : pas d'attente bloquante, pas d'allocation hors du modèle.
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
        // SAFETY: tampons float32 entrelacés de `frames` trames (format verrouillé dans LockForProcess).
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
        let silent = input.u32BufferFlags == BUFFER_SILENT;

        // Mixage mono (le modèle traite un canal), traitement, puis copie sur tous les canaux.
        let mono = &mut state.mono[..frames];
        let mut in_peak = 0f32;
        for (m, frame) in mono.iter_mut().zip(src.chunks_exact(channels)) {
            *m = if silent { 0.0 } else { frame.iter().sum::<f32>() / channels as f32 };
            in_peak = in_peak.max(m.abs());
        }
        {
            let _ftz = DenormalGuard::new();
            dsp.process(mono, enabled, atten, control);
        }
        let mut out_peak = 0f32;
        for (frame, &m) in dst.chunks_exact_mut(channels).zip(mono.iter()) {
            frame.fill(m);
            out_peak = out_peak.max(m.abs());
        }
        // Le retard du modèle peut faire sortir du son d'un bloc marqué silencieux : on le signale.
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
        // SAFETY: tampons de `samples` float32 fournis par le moteur audio.
        unsafe { std::ptr::copy_nonoverlapping(input.pBuffer as *const f32, output.pBuffer as *mut f32, samples) }
    }
}
