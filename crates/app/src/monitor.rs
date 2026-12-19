//! MicGarde's own capture of the mic, on a dedicated thread, while the window is open:
//! - `Meter`: "raw" stream (Windows skips the audio module, so no channel is taken from
//!   Discord and no filter starts), only to animate the "Your mic" meter;
//! - `Listen`: normal stream (through the audio module, so what others hear) played back on
//!   the default output, for the user to check their mic;
//! - `Record` / `RecordRaw`: processed or raw stream written to memory (diagnostic `record`
//!   command).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::settings::log;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Meter,
    Listen,
    Record,
    RecordRaw,
}

impl Mode {
    fn raw(self) -> bool {
        matches!(self, Mode::Meter | Mode::RecordRaw)
    }
    fn records(self) -> bool {
        matches!(self, Mode::Record | Mode::RecordRaw)
    }
}

pub struct Monitor {
    pub mode: Mode,
    pub device_id: String,
    stop: Arc<AtomicBool>,
    peak: Arc<AtomicU32>,
    /// Record mode: mono samples and the stream's sample rate.
    pub recorded: Arc<Mutex<(Vec<f32>, u32)>>,
    thread: Option<JoinHandle<()>>,
}

impl Monitor {
    pub fn start(device_id: &str, mode: Mode) -> Monitor {
        let stop = Arc::new(AtomicBool::new(false));
        let peak = Arc::new(AtomicU32::new(0));
        let recorded = Arc::new(Mutex::new((Vec::new(), 0)));
        let (s, p, r, id) = (stop.clone(), peak.clone(), recorded.clone(), device_id.to_string());
        let thread = std::thread::Builder::new()
            .name("micgarde-monitor".into())
            .spawn(move || {
                // SAFETY: COM for this thread only, released at the end.
                let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
                if let Err(e) = run(&id, mode, &s, &p, &r) {
                    log(&format!("Mic monitor ({mode:?}) unavailable: {e}"));
                }
                // SAFETY: matches CoInitializeEx above.
                unsafe { CoUninitialize() };
            })
            .ok();
        Monitor { mode, device_id: device_id.to_string(), stop, peak, recorded, thread }
    }

    /// Highest level since the last call (0…1).
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Relaxed))
    }

    /// The capture thread stopped on its own (error, mic unplugged).
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(|t| t.is_finished())
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join(); // the loop wakes up at least every 100 ms
        }
    }
}

/// Owned copy of the stream format (the COM allocation is freed right away).
struct Format {
    bytes: Vec<u8>,
    channels: usize,
    rate: u32,
    float: bool,
    bits: u16,
}

impl Format {
    fn ptr(&self) -> *const WAVEFORMATEX {
        self.bytes.as_ptr().cast()
    }
    fn frame_bytes(&self) -> usize {
        self.channels * self.bits as usize / 8
    }
}

/// SAFETY: `client` is a valid audio client.
unsafe fn mix_format(client: &IAudioClient) -> windows::core::Result<Format> {
    let raw = client.GetMixFormat()?;
    let f = &*raw;
    let size = std::mem::size_of::<WAVEFORMATEX>() + f.cbSize as usize;
    let bytes = std::slice::from_raw_parts(raw.cast::<u8>(), size).to_vec();
    let float = match f.wFormatTag as u32 {
        WAVE_FORMAT_IEEE_FLOAT => true,
        WAVE_FORMAT_EXTENSIBLE => {
            let sub = std::ptr::addr_of!((*raw.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat).read_unaligned();
            sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT
        }
        _ => false,
    };
    let format = Format { channels: f.nChannels as usize, rate: f.nSamplesPerSec, bits: f.wBitsPerSample, float, bytes };
    CoTaskMemFree(Some(raw as *const _));
    Ok(format)
}

/// Mono value of each frame (channel average), as f32.
fn frames(data: &[u8], format: &Format, mut each: impl FnMut(f32)) {
    let fb = format.frame_bytes();
    for frame in data.chunks_exact(fb) {
        let sum: f32 = match (format.float, format.bits) {
            (true, 32) => frame.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).sum(),
            (false, 16) => frame.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).sum(),
            (false, 32) => frame.chunks_exact(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2_147_483_648.0).sum(),
            _ => 0.0,
        };
        each(sum / format.channels as f32);
    }
}

fn run(device_id: &str, mode: Mode, stop: &AtomicBool, peak: &AtomicU32, recorded: &Mutex<(Vec<f32>, u32)>) -> Result<(), String> {
    fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String {
        move |err| format!("{what}: {}", err.message())
    }
    // SAFETY: COM calls on this thread's objects; buffers are used between GetBuffer and
    // ReleaseBuffer only.
    unsafe {
        let enumerator: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(e("enumerator"))?;
        let device = enumerator.GetDevice(&HSTRING::from(device_id)).map_err(e("mic"))?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(e("capture"))?;
        if mode.raw() {
            // Raw stream: skips every effect, our audio module included.
            let client2: IAudioClient2 = client.cast().map_err(e("raw stream"))?;
            let props = AudioClientProperties {
                cbSize: std::mem::size_of::<AudioClientProperties>() as u32,
                bIsOffload: false.into(),
                eCategory: AudioCategory_Other,
                Options: AUDCLNT_STREAMOPTIONS_RAW,
            };
            client2.SetClientProperties(&props).map_err(e("raw stream"))?;
        }
        let format = mix_format(&client).map_err(e("format"))?;
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 200_000, 0, format.ptr(), None)
            .map_err(e("capture start"))?;
        let event: HANDLE = CreateEventW(None, false, false, None).map_err(e("event"))?;
        client.SetEventHandle(event).map_err(e("event"))?;
        let capture: IAudioCaptureClient = client.GetService().map_err(e("capture"))?;

        // Listen: default output, Windows converts the mic format to the output's.
        let render = if mode == Mode::Listen {
            let out = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).map_err(e("output"))?;
            let rclient: IAudioClient = out.Activate(CLSCTX_ALL, None).map_err(e("output"))?;
            rclient
                .Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    1_000_000,
                    0,
                    format.ptr(),
                    None,
                )
                .map_err(e("output start"))?;
            let size = rclient.GetBufferSize().map_err(e("output"))?;
            let rc: IAudioRenderClient = rclient.GetService().map_err(e("output"))?;
            Some((rclient, rc, size))
        } else {
            None
        };
        if mode.records() {
            recorded.lock().map_err(|_| "lock")?.1 = format.rate;
        }

        client.Start().map_err(e("capture start"))?;
        let mut render_started = false;
        let fb = format.frame_bytes();
        let result = loop {
            if stop.load(Relaxed) {
                break Ok(());
            }
            WaitForSingleObject(event, 100);
            loop {
                match capture.GetNextPacketSize() {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(err) => return Err(e("capture")(err)), // mic unplugged, format change
                }
                let (mut data, mut count, mut flags) = (std::ptr::null_mut(), 0u32, 0u32);
                if let Err(err) = capture.GetBuffer(&mut data, &mut count, &mut flags, None, None) {
                    return Err(e("capture")(err));
                }
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let bytes = std::slice::from_raw_parts(data, count as usize * fb);
                let mut block_peak = 0f32;
                if !silent {
                    let mut rec = mode.records().then(|| recorded.lock().ok()).flatten();
                    frames(bytes, &format, |s| {
                        block_peak = block_peak.max(s.abs());
                        if let Some(r) = rec.as_mut() {
                            r.0.push(s);
                        }
                    });
                }
                let _ = peak.try_update(Relaxed, Relaxed, |old| Some(f32::from_bits(old).max(block_peak).to_bits()));

                if let Some((rclient, rc, size)) = &render {
                    let padding = rclient.GetCurrentPadding().unwrap_or(*size);
                    let n = (count).min(size - padding);
                    if n > 0 {
                        if let Ok(dst) = rc.GetBuffer(n) {
                            if silent {
                                std::ptr::write_bytes(dst, 0, n as usize * fb);
                            } else {
                                std::ptr::copy_nonoverlapping(data, dst, n as usize * fb);
                            }
                            let _ = rc.ReleaseBuffer(n, 0);
                        }
                    }
                    if !render_started {
                        render_started = rclient.Start().is_ok();
                    }
                }
                let _ = capture.ReleaseBuffer(count);
            }
        };
        let _ = client.Stop();
        if let Some((rclient, _, _)) = &render {
            let _ = rclient.Stop();
        }
        let _ = CloseHandle(event);
        result
    }
}

/// `record <seconds> <file.wav> [--raw]`: records the processed mic (what apps receive), or
/// the raw mic before the audio module, to a WAV file.
pub fn record(seconds: u64, path: &std::path::Path, raw: bool) -> Result<(), String> {
    // SAFETY: COM for the enumeration below.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let id = crate::settings::Settings::load().0.device_id.ok_or("no mic chosen in MicGarde")?;
    let monitor = Monitor::start(&id, if raw { Mode::RecordRaw } else { Mode::Record });
    std::thread::sleep(std::time::Duration::from_secs(seconds));
    let recorded = monitor.recorded.clone();
    drop(monitor);
    let (samples, rate) = std::mem::take(&mut *recorded.lock().map_err(|_| "lock")?);
    if samples.is_empty() {
        return Err("nothing recorded".into());
    }
    let mut wav = Vec::with_capacity(44 + samples.len() * 4);
    let data_len = (samples.len() * 4) as u32;
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_len).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 4).to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&32u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for s in &samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    std::fs::write(path, wav).map_err(|e| e.to_string())?;
    println!("{} s at {rate} Hz → {}", samples.len() as u32 / rate.max(1), path.display());
    Ok(())
}
