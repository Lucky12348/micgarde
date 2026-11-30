//! NVIDIA Audio Effects engine ("Noise Removal", the technology behind NVIDIA Broadcast), loaded
//! dynamically from the redistributable package the user installs themselves (NVIDIA
//! license: nothing is bundled with MicGarde). Runs on RTX cards (Tensor cores).
//!
//! API per the NVIDIA AFX SDK guide (CreateEffect / SetString / SetU32 / Load / Run). Parameter
//! names changed with SDK 3.0: we try the current name, then the old one.

use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};

const DLL_NAME: &str = "NVAudioEffects.dll";
const STATUS_SUCCESS: i32 = 0;

type CreateEffect = unsafe extern "C" fn(*const c_char, *mut *mut c_void) -> i32;
type DestroyEffect = unsafe extern "C" fn(*mut c_void) -> i32;
type SetU32 = unsafe extern "C" fn(*mut c_void, *const c_char, u32) -> i32;
type SetString = unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> i32;
type SetFloat = unsafe extern "C" fn(*mut c_void, *const c_char, f32) -> i32;
type SetFloatList = unsafe extern "C" fn(*mut c_void, *const c_char, *mut f32, u32) -> i32;
type GetU32 = unsafe extern "C" fn(*mut c_void, *const c_char, *mut u32) -> i32;
type Load = unsafe extern "C" fn(*mut c_void) -> i32;
type Run = unsafe extern "C" fn(*mut c_void, *const *const f32, *mut *mut f32, u32, u32) -> i32;

/// Signer of NVAudioEffects.dll.
const NVIDIA_PUBLISHER: &str = "NVIDIA Corporation";

/// Why the NVIDIA engine cannot be used (shown in the settings).
#[derive(Clone, Debug, PartialEq)]
pub enum Unavailable {
    NoNvidiaGpu,
    NotInstalled,
    Failed(String),
}

/// Location of the NVIDIA Audio Effects package: the default folder in Program Files first
/// (only administrators can write there), then the variables set by NVIDIA's installer
/// (redistributable: NVAFX_SDK_DIR, SDK: AFX_SDK_ROOT). The DLL's signature is checked
/// before loading anyway.
pub fn sdk_dir() -> Option<PathBuf> {
    let candidates = [PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVIDIA Audio Effects SDK")]
        .into_iter()
        .chain(["NVAFX_SDK_DIR", "AFX_SDK_ROOT"].iter().filter_map(|v| std::env::var_os(v).map(PathBuf::from)));
    candidates.into_iter().find(|p| find_file(p, &|n| n.eq_ignore_ascii_case(DLL_NAME), 3).is_some())
}

/// Recursive search (limited depth) for a file whose name satisfies `pred`.
fn find_file(dir: &Path, pred: &dyn Fn(&str) -> bool, depth: u32) -> Option<PathBuf> {
    let entries: Vec<_> = std::fs::read_dir(dir).ok()?.flatten().collect();
    for e in &entries {
        let name = e.file_name().to_string_lossy().into_owned();
        if e.path().is_file() && pred(&name) {
            return Some(e.path());
        }
    }
    if depth == 0 {
        return None;
    }
    entries.iter().filter(|e| e.path().is_dir()).find_map(|e| find_file(&e.path(), pred, depth - 1))
}

/// 48 kHz noise suppression model (excluding the "dereverb" variant).
fn find_model(dir: &Path) -> Option<PathBuf> {
    let exact = find_file(dir, &|n| n.eq_ignore_ascii_case("denoiser_48k.trtpkg"), 4);
    exact.or_else(|| {
        find_file(
            dir,
            &|n| {
                let n = n.to_ascii_lowercase();
                n.ends_with(".trtpkg") && n.contains("denoiser") && n.contains("48k") && !n.contains("dereverb")
            },
            4,
        )
    })
}

/// Quick availability check (without loading CUDA) for the UI.
pub fn availability(nvidia_gpu: bool) -> Result<(), Unavailable> {
    if !nvidia_gpu {
        return Err(Unavailable::NoNvidiaGpu);
    }
    let dir = sdk_dir().ok_or(Unavailable::NotInstalled)?;
    find_model(&dir).map(|_| ()).ok_or(Unavailable::NotInstalled)
}

struct Api {
    create: CreateEffect,
    destroy: DestroyEffect,
    set_u32: SetU32,
    set_string: SetString,
    set_float: Option<SetFloat>,
    set_float_list: Option<SetFloatList>,
    get_u32: GetU32,
    load: Load,
    run: Run,
}

unsafe fn symbol<T>(module: HMODULE, name: &str) -> Option<T> {
    let c = CString::new(name).ok()?;
    GetProcAddress(module, PCSTR(c.as_ptr() as *const u8)).map(|f| std::mem::transmute_copy(&f))
}

/// Loaded "denoiser" effect, ready to process 48 kHz mono blocks.
pub struct Denoiser {
    api: Api,
    module: HMODULE,
    handle: *mut c_void,
    pub frame: usize,
    intensity: f32,
}

fn cstr(s: &str) -> CString {
    CString::new(s).expect("string without NUL")
}

impl Denoiser {
    pub fn load(intensity: f32) -> Result<Denoiser, Unavailable> {
        let dir = sdk_dir().ok_or(Unavailable::NotInstalled)?;
        let dll = find_file(&dir, &|n| n.eq_ignore_ascii_case(DLL_NAME), 3).ok_or(Unavailable::NotInstalled)?;
        let model = find_model(&dir).ok_or(Unavailable::NotInstalled)?;
        // Only NVIDIA's own, untampered DLL is loaded into MicGarde.
        if !crate::trust::signed_by(&dll, NVIDIA_PUBLISHER) {
            return Err(Unavailable::Failed(format!("{DLL_NAME} is not signed by NVIDIA")));
        }
        let fail = |what: &str, code: i32| Unavailable::Failed(format!("{what} (code {code})"));
        // "Lazy" loading of CUDA modules: without it, the first load can
        // take over a minute and use much more memory (measured: 100 s vs 0.3 s).
        // SAFETY: set before any CUDA load in this process.
        unsafe {
            std::env::set_var("CUDA_MODULE_LOADING", "LAZY");
        }
        // SAFETY: loads the NVIDIA DLL whose signature was just checked, from its install folder (its
        // dependencies are resolved next to it); signatures follow the SDK guide.
        unsafe {
            let module = LoadLibraryExW(&HSTRING::from(dll.as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
                .map_err(|e| Unavailable::Failed(format!("loading {DLL_NAME}: {}", e.message())))?;
            let api = Api {
                create: symbol(module, "NvAFX_CreateEffect").ok_or(Unavailable::NotInstalled)?,
                destroy: symbol(module, "NvAFX_DestroyEffect").ok_or(Unavailable::NotInstalled)?,
                set_u32: symbol(module, "NvAFX_SetU32").ok_or(Unavailable::NotInstalled)?,
                set_string: symbol(module, "NvAFX_SetString").ok_or(Unavailable::NotInstalled)?,
                set_float: symbol(module, "NvAFX_SetFloat"),
                set_float_list: symbol(module, "NvAFX_SetFloatList"),
                get_u32: symbol(module, "NvAFX_GetU32").ok_or(Unavailable::NotInstalled)?,
                load: symbol(module, "NvAFX_Load").ok_or(Unavailable::NotInstalled)?,
                run: symbol(module, "NvAFX_Run").ok_or(Unavailable::NotInstalled)?,
            };
            let mut handle = std::ptr::null_mut();
            let code = (api.create)(cstr("denoiser").as_ptr(), &mut handle);
            if code != STATUS_SUCCESS || handle.is_null() {
                return Err(fail("creating the effect", code));
            }
            let mut d = Denoiser { api, module, handle, frame: 0, intensity: -1.0 };
            let model = cstr(&model.to_string_lossy());
            let code = (d.api.set_string)(handle, cstr("model_path").as_ptr(), model.as_ptr());
            if code != STATUS_SUCCESS {
                return Err(fail("model", code));
            }
            d.set_u32_any(&["input_sample_rate", "sample_rate"], 48_000).map_err(|c| fail("48 kHz sample rate", c))?;
            // Package 1.x rejects this parameter (code 3: unknown parameter): the effect is
            // mono by default there. So we only set it if the version knows it.
            if let Err(code) = d.set_u32_any(&["num_input_channels", "num_channels"], 1) {
                crate::settings::log(&format!("NVIDIA engine: channel count not settable (code {code}), mono by default"));
            }
            d.set_intensity(intensity);
            let code = (d.api.load)(handle);
            if code != STATUS_SUCCESS {
                // NVAFX_STATUS_GPU_UNSUPPORTED / NO_SUPPORTED_GPU_FOUND: card without Tensor cores
                return Err(fail("loading the model on the graphics card", code));
            }
            let frame = d.get_u32_any(&["num_samples_per_input_frame", "num_samples_per_frame"]).map_err(|c| fail("frame size", c))?;
            if frame == 0 || frame > 48_000 {
                return Err(Unavailable::Failed(format!("unexpected frame size: {frame}")));
            }
            d.frame = frame as usize;
            Ok(d)
        }
    }

    unsafe fn set_u32_any(&self, names: &[&str], value: u32) -> Result<(), i32> {
        let mut last = -1;
        for n in names {
            last = (self.api.set_u32)(self.handle, cstr(n).as_ptr(), value);
            if last == STATUS_SUCCESS {
                return Ok(());
            }
        }
        Err(last)
    }

    unsafe fn get_u32_any(&self, names: &[&str]) -> Result<u32, i32> {
        let mut last = -1;
        for n in names {
            let mut v = 0u32;
            last = (self.api.get_u32)(self.handle, cstr(n).as_ptr(), &mut v);
            if last == STATUS_SUCCESS {
                return Ok(v);
            }
        }
        Err(last)
    }

    /// Intensity 0…1 (1 = maximum suppression).
    pub fn set_intensity(&mut self, value: f32) {
        let value = value.clamp(0.0, 1.0);
        if (value - self.intensity).abs() < 0.001 {
            return;
        }
        let name = cstr("intensity_ratio");
        // SAFETY: valid effect; the one-element list lives during the call.
        unsafe {
            let ok = match (self.api.set_float, self.api.set_float_list) {
                (Some(f), _) => f(self.handle, name.as_ptr(), value) == STATUS_SUCCESS,
                (None, Some(f)) => {
                    let mut list = [value];
                    f(self.handle, name.as_ptr(), list.as_mut_ptr(), 1) == STATUS_SUCCESS
                }
                _ => false,
            };
            if ok {
                self.intensity = value;
            }
        }
    }

    /// Processes one frame of `self.frame` samples (input → output).
    pub fn run(&mut self, input: &[f32], output: &mut [f32]) -> bool {
        let inputs = [input.as_ptr()];
        let mut outputs = [output.as_mut_ptr()];
        // SAFETY: buffers of at least `frame` samples, one channel, effect loaded.
        unsafe { (self.api.run)(self.handle, inputs.as_ptr(), outputs.as_mut_ptr(), self.frame as u32, 1) == STATUS_SUCCESS }
    }
}

impl Drop for Denoiser {
    /// Destroys the effect then unloads the NVIDIA DLL and its dependencies (CUDA, TensorRT…), which
    /// make up most of the engine's memory.
    fn drop(&mut self) {
        // SAFETY: effect created by load(), destroyed once; no more calls into the DLL afterwards.
        unsafe {
            (self.api.destroy)(self.handle);
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Is an NVIDIA card present? (DXGI enumeration, without loading CUDA)
pub fn nvidia_gpu_present() -> bool {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: read-only DXGI enumeration.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return false };
        (0..16).map_while(|i| factory.EnumAdapters1(i).ok()).any(|a| a.GetDesc1().map(|d| d.VendorId == 0x10DE).unwrap_or(false))
    }
}
