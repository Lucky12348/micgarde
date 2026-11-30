//! Moteur NVIDIA Audio Effects (« Noise Removal », la technologie de NVIDIA Broadcast), chargé
//! dynamiquement depuis le paquet redistribuable que l'utilisateur installe lui-même (licence
//! NVIDIA : rien n'est intégré à MicGarde). Fonctionne sur les cartes RTX (cœurs Tensor).
//!
//! API d'après le guide NVIDIA AFX SDK (CreateEffect / SetString / SetU32 / Load / Run). Les
//! noms de paramètres ont changé avec le SDK 3.0 : on essaie le nom actuel puis l'ancien.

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

/// Pourquoi le moteur NVIDIA n'est pas utilisable (affiché dans les réglages).
#[derive(Clone, Debug, PartialEq)]
pub enum Unavailable {
    NoNvidiaGpu,
    NotInstalled,
    Failed(String),
}

/// Emplacement du paquet NVIDIA Audio Effects : variables posées par l'installeur
/// (redistribuable : NVAFX_SDK_DIR, SDK : AFX_SDK_ROOT), sinon dossier par défaut.
pub fn sdk_dir() -> Option<PathBuf> {
    let candidates = ["NVAFX_SDK_DIR", "AFX_SDK_ROOT"]
        .iter()
        .filter_map(|v| std::env::var_os(v).map(PathBuf::from))
        .chain([PathBuf::from(r"C:\Program Files\NVIDIA Corporation\NVIDIA Audio Effects SDK")]);
    candidates.into_iter().find(|p| find_file(p, &|n| n.eq_ignore_ascii_case(DLL_NAME), 3).is_some())
}

/// Recherche récursive (profondeur limitée) d'un fichier dont le nom satisfait `pred`.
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

/// Modèle de suppression de bruit 48 kHz (hors variante « dereverb »).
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

/// Contrôle rapide de disponibilité (sans charger CUDA) pour l'interface.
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

/// Effet « denoiser » chargé, prêt à traiter des blocs mono 48 kHz.
pub struct Denoiser {
    api: Api,
    module: HMODULE,
    handle: *mut c_void,
    pub frame: usize,
    intensity: f32,
}

fn cstr(s: &str) -> CString {
    CString::new(s).expect("chaîne sans zéro")
}

impl Denoiser {
    pub fn load(intensity: f32) -> Result<Denoiser, Unavailable> {
        let dir = sdk_dir().ok_or(Unavailable::NotInstalled)?;
        let dll = find_file(&dir, &|n| n.eq_ignore_ascii_case(DLL_NAME), 3).ok_or(Unavailable::NotInstalled)?;
        let model = find_model(&dir).ok_or(Unavailable::NotInstalled)?;
        let fail = |what: &str, code: i32| Unavailable::Failed(format!("{what} (code {code})"));
        // Chargement « paresseux » des modules CUDA : sans lui, le premier chargement peut
        // prendre plus d'une minute et occuper bien plus de mémoire (mesuré : 100 s contre 0,3 s).
        // SAFETY: modifié avant tout chargement de CUDA dans ce processus.
        unsafe {
            std::env::set_var("CUDA_MODULE_LOADING", "LAZY");
        }
        // SAFETY: chargement d'une DLL NVIDIA signée depuis son dossier d'installation (ses
        // dépendances sont résolues à côté d'elle) ; signatures conformes au guide du SDK.
        unsafe {
            let module = LoadLibraryExW(&HSTRING::from(dll.as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH)
                .map_err(|e| Unavailable::Failed(format!("chargement de {DLL_NAME} : {}", e.message())))?;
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
                return Err(fail("création de l'effet", code));
            }
            let mut d = Denoiser { api, module, handle, frame: 0, intensity: -1.0 };
            let model = cstr(&model.to_string_lossy());
            let code = (d.api.set_string)(handle, cstr("model_path").as_ptr(), model.as_ptr());
            if code != STATUS_SUCCESS {
                return Err(fail("modèle", code));
            }
            d.set_u32_any(&["input_sample_rate", "sample_rate"], 48_000).map_err(|c| fail("fréquence 48 kHz", c))?;
            // Le paquet 1.x n'accepte pas ce paramètre (code 3 : paramètre inconnu) : l'effet y est
            // mono par défaut. On ne l'impose donc que si la version le connaît.
            if let Err(code) = d.set_u32_any(&["num_input_channels", "num_channels"], 1) {
                crate::settings::log(&format!("Moteur NVIDIA : nombre de canaux non réglable (code {code}), mono par défaut"));
            }
            d.set_intensity(intensity);
            let code = (d.api.load)(handle);
            if code != STATUS_SUCCESS {
                // NVAFX_STATUS_GPU_UNSUPPORTED / NO_SUPPORTED_GPU_FOUND : carte sans cœurs Tensor
                return Err(fail("chargement du modèle sur la carte graphique", code));
            }
            let frame = d.get_u32_any(&["num_samples_per_input_frame", "num_samples_per_frame"]).map_err(|c| fail("taille de trame", c))?;
            if frame == 0 || frame > 48_000 {
                return Err(Unavailable::Failed(format!("taille de trame inattendue : {frame}")));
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

    /// Intensité 0…1 (1 = suppression maximale).
    pub fn set_intensity(&mut self, value: f32) {
        let value = value.clamp(0.0, 1.0);
        if (value - self.intensity).abs() < 0.001 {
            return;
        }
        let name = cstr("intensity_ratio");
        // SAFETY: effet valide ; la liste d'un élément vit pendant l'appel.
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

    /// Traite une trame de `self.frame` échantillons (entrée → sortie).
    pub fn run(&mut self, input: &[f32], output: &mut [f32]) -> bool {
        let inputs = [input.as_ptr()];
        let mut outputs = [output.as_mut_ptr()];
        // SAFETY: tampons d'au moins `frame` échantillons, un canal, effet chargé.
        unsafe { (self.api.run)(self.handle, inputs.as_ptr(), outputs.as_mut_ptr(), self.frame as u32, 1) == STATUS_SUCCESS }
    }
}

impl Drop for Denoiser {
    /// Détruit l'effet puis décharge la DLL NVIDIA et ses dépendances (CUDA, TensorRT…), qui
    /// représentent l'essentiel de la mémoire du moteur.
    fn drop(&mut self) {
        // SAFETY: effet créé par load(), détruit une seule fois ; plus aucun appel à la DLL ensuite.
        unsafe {
            (self.api.destroy)(self.handle);
            let _ = FreeLibrary(self.module);
        }
    }
}

/// Une carte NVIDIA est-elle présente ? (énumération DXGI, sans charger CUDA)
pub fn nvidia_gpu_present() -> bool {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
    // SAFETY: énumération DXGI en lecture seule.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return false };
        (0..16).map_while(|i| factory.EnumAdapters1(i).ok()).any(|a| a.GetDesc1().map(|d| d.VendorId == 0x10DE).unwrap_or(false))
    }
}
