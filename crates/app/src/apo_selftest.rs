//! Auto-test de l'APO hors audiodg : charge la DLL, crée l'objet COM comme le moteur audio,
//! vérifie l'enregistrement, la négociation de format, le verrouillage et un traitement.

use std::ffi::c_void;
use std::path::Path;

use micgarde_shared::APO_CLSID;
use windows::core::{implement, Interface, Ref, BOOL, GUID, HRESULT, HSTRING, PCSTR};
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::Media::Audio::WAVEFORMATEX;
use windows::Win32::Media::Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, IClassFactory, COINIT_MULTITHREADED};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

type GetClassObject = unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;

const APO_CONNECTION_PROPERTY_SIGNATURE: u32 = u32::from_be_bytes(*b"ACPS");
const APO_CONNECTION_DESCRIPTOR_SIGNATURE: u32 = u32::from_be_bytes(*b"ACDS");

/// Format audio minimal (float32 PCM), équivalent de CreateAudioMediaType pour le test.
#[implement(IAudioMediaType)]
struct MediaType {
    wfx: std::cell::UnsafeCell<WAVEFORMATEX>,
    channels: u32,
    rate: u32,
}

impl IAudioMediaType_Impl for MediaType_Impl {
    fn IsCompressedFormat(&self) -> windows::core::Result<BOOL> {
        Ok(false.into())
    }
    fn IsEqual(&self, _other: Ref<IAudioMediaType>) -> windows::core::Result<u32> {
        Ok(0)
    }
    fn GetAudioFormat(&self) -> *mut WAVEFORMATEX {
        self.wfx.get()
    }
    fn GetUncompressedAudioFormat(&self, out: *mut UNCOMPRESSEDAUDIOFORMAT) -> windows::core::Result<()> {
        // SAFETY: pointeur de sortie fourni par l'appelant.
        unsafe {
            *out = UNCOMPRESSEDAUDIOFORMAT {
                guidFormatType: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT,
                dwSamplesPerFrame: self.channels,
                dwBytesPerSampleContainer: 4,
                dwValidBitsPerSample: 32,
                fFramesPerSecond: self.rate as f32,
                dwChannelMask: 0,
            };
        }
        Ok(())
    }
}

pub fn run(dll: &Path) -> Result<(), String> {
    fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String { move |err| format!("{what} : {}", err.message()) }
    // SAFETY: chargement d'une DLL locale et appels COM selon les contrats documentés de l'APO.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let module = LoadLibraryW(&HSTRING::from(dll.as_os_str())).map_err(e("Chargement de la DLL"))?;
        let proc = GetProcAddress(module, PCSTR(b"DllGetClassObject\0".as_ptr())).ok_or("DllGetClassObject absent")?;
        let get: GetClassObject = std::mem::transmute(proc);

        let mut factory: *mut c_void = std::ptr::null_mut();
        get(&GUID::from_u128(APO_CLSID), &IClassFactory::IID, &mut factory).ok().map_err(e("DllGetClassObject"))?;
        let factory = IClassFactory::from_raw(factory);
        let apo: IAudioProcessingObject = factory.CreateInstance(None).map_err(e("CreateInstance"))?;
        let _rt: IAudioProcessingObjectRT = apo.cast().map_err(e("QI IAudioProcessingObjectRT"))?;
        let cfg: IAudioProcessingObjectConfiguration = apo.cast().map_err(e("QI IAudioProcessingObjectConfiguration"))?;
        let _fx: IAudioSystemEffects = apo.cast().map_err(e("QI IAudioSystemEffects"))?;

        let props = apo.GetRegistrationProperties().map_err(e("GetRegistrationProperties"))?;
        let name = String::from_utf16_lossy(&(*props).szFriendlyName);
        println!("APO : {} (v{}.{}, flags {:#x})", name.trim_end_matches('\0'), (*props).u32MajorVersion, (*props).u32MinorVersion, (*props).Flags.0);
        CoTaskMemFree(Some(props as *const c_void));

        apo.Initialize(&[]).map_err(e("Initialize"))?;

        // Format du micro : float32 mono 48 kHz
        let wfx = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: 1,
            nSamplesPerSec: 48_000,
            nAvgBytesPerSec: 48_000 * 4,
            nBlockAlign: 4,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let media: IAudioMediaType = MediaType { wfx: std::cell::UnsafeCell::new(wfx), channels: 1, rate: 48_000 }.into();
        let accepted = apo.IsInputFormatSupported(&media, &media).map_err(e("IsInputFormatSupported"))?;
        let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
        accepted.GetUncompressedAudioFormat(&mut f).map_err(e("Format accepté"))?;
        println!("Format accepté : float={} {} canal(aux) {} Hz", f.guidFormatType == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, f.dwSamplesPerFrame, f.fFramesPerSecond);

        const FRAMES: u32 = 480;
        const BLOCKS: usize = 500; // 5 s d'audio
        let mut buffer = vec![0.0f32; FRAMES as usize];
        let desc = APO_CONNECTION_DESCRIPTOR {
            Type: APO_CONNECTION_BUFFER_TYPE_EXTERNAL,
            pBuffer: buffer.as_mut_ptr() as usize,
            u32MaxFrameCount: FRAMES,
            pFormat: std::mem::ManuallyDrop::new(Some(media.clone())),
            u32Signature: APO_CONNECTION_DESCRIPTOR_SIGNATURE,
        };
        let pdesc: *const APO_CONNECTION_DESCRIPTOR = &desc;
        cfg.LockForProcess(&[pdesc], &[pdesc]).map_err(e("LockForProcess"))?;

        // Bruit blanc pseudo-aléatoire (aucune voix) : DeepFilterNet doit l'atténuer fortement.
        let mut seed = 0x1234_5678u32;
        let mut noise = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32 - 0.5) * 0.2
        };
        let rms = |b: &[f32]| (b.iter().map(|s| s * s).sum::<f32>() / b.len() as f32).sqrt();
        let (mut rms_in, mut rms_out) = (0f32, 0f32);
        let started = std::time::Instant::now();
        for block in 0..BLOCKS {
            buffer.iter_mut().for_each(|s| *s = noise());
            let before = rms(&buffer);
            let mut conn = APO_CONNECTION_PROPERTY {
                pBuffer: buffer.as_mut_ptr() as usize,
                u32ValidFrameCount: FRAMES,
                u32BufferFlags: BUFFER_VALID,
                u32Signature: APO_CONNECTION_PROPERTY_SIGNATURE,
            };
            let pin: *const APO_CONNECTION_PROPERTY = &conn;
            let mut pout: *mut APO_CONNECTION_PROPERTY = &mut conn;
            _rt.APOProcess(1, &pin, 1, &mut pout);
            if block >= BLOCKS / 2 {
                rms_in += before;
                rms_out += rms(&buffer);
            }
        }
        let elapsed = started.elapsed();
        let audio = BLOCKS as f64 * FRAMES as f64 / 48_000.0;
        println!(
            "DeepFilterNet : {:.1} s d'audio traitées en {} ms ({:.1} % d'un cœur), bruit {:.4} -> {:.4} ({:.1} dB)",
            audio,
            elapsed.as_millis(),
            elapsed.as_secs_f64() / audio * 100.0,
            rms_in / (BLOCKS / 2) as f32,
            rms_out / (BLOCKS / 2) as f32,
            20.0 * (rms_out / rms_in).log10()
        );

        cfg.UnlockForProcess().map_err(e("UnlockForProcess"))?;
        let _ = std::mem::ManuallyDrop::into_inner(desc.pFormat);
    }
    Ok(())
}
