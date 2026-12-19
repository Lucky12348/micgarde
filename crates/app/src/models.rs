//! Noise reduction models the user adds: a catalog of open-source models to download, model
//! files picked on disk, and removal. Files go to MODELS_DIR (Program Files), written by an
//! administrator subcommand: the audio service loads them.

use std::path::{Path, PathBuf};

use micgarde_shared::{is_valid_model_file, MODELS_DIR};

use crate::{elevate, update};

pub struct CatalogEntry {
    /// File name in MODELS_DIR.
    pub file: &'static str,
    pub name: &'static str,
    /// Author · licence · size, shown under the name.
    pub about: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

/// Verified open-source models (each hash was checked against a working load in the module).
pub const CATALOG: [CatalogEntry; 5] = [
    CatalogEntry {
        file: "DeepFilterNet3_onnx.tar.gz",
        name: "DeepFilterNet 3",
        about: "Rikorose · MIT / Apache · 8 MB",
        url: "https://github.com/Rikorose/DeepFilterNet/raw/v0.5.6/models/DeepFilterNet3_onnx.tar.gz",
        sha256: "c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616",
    },
    CatalogEntry {
        file: "DeepFilterNet3_ll_onnx.tar.gz",
        name: "DeepFilterNet 3 · low latency",
        about: "Rikorose · MIT / Apache · 35 MB",
        url: "https://github.com/Rikorose/DeepFilterNet/raw/v0.5.6/models/DeepFilterNet3_ll_onnx.tar.gz",
        sha256: "5998e58e8ba0e09bb76986ef97b84afa065a571ef282d4a1222f341e3251cf3a",
    },
    CatalogEntry {
        file: "rnnoise-voice.rnnn",
        name: "RNNoise · voice",
        about: "GregorR · public domain · 0.3 MB",
        url: "https://raw.githubusercontent.com/GregorR/rnnoise-models/master/beguiling-drafter-2018-08-30/bd.rnnn",
        sha256: "ae3f7411e1e6a884f839a4a145c394408398f09854dbc1216ee02faafc98a17b",
    },
    CatalogEntry {
        file: "rnnoise-speech.rnnn",
        name: "RNNoise · speech",
        about: "GregorR · public domain · 0.3 MB",
        url: "https://raw.githubusercontent.com/GregorR/rnnoise-models/master/somnolent-hogwash-2018-09-01/sh.rnnn",
        sha256: "70bb6685eb0c2a1d18e2918dca3fbfbd39317010b1802eb1b6ea73a92f3fdec0",
    },
    CatalogEntry {
        file: "rnnoise-any-noise.rnnn",
        name: "RNNoise · voice, any noise",
        about: "GregorR · public domain · 0.3 MB",
        url: "https://raw.githubusercontent.com/GregorR/rnnoise-models/master/leavened-quisling-2018-08-31/lq.rnnn",
        sha256: "1957528b752799fddf06270bc5469af7cf54c3badc358544ae2abed730943ff9",
    },
];

/// Largest model file accepted.
const MAX_SIZE: u64 = 200 * 1024 * 1024;

/// Model files installed in MODELS_DIR, sorted.
pub fn installed() -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(MODELS_DIR)
        .map(|dir| dir.filter_map(|e| e.ok()?.file_name().into_string().ok()).filter(|n| is_valid_model_file(n)).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// Name shown for an installed file: the catalog's, else the file name without extension.
pub fn display_name(file: &str, lang: crate::settings::Language) -> String {
    CATALOG.iter().find(|c| c.file == file).map_or_else(
        || file.trim_end_matches(".tar.gz").trim_end_matches(".rnnn").replace('_', " "),
        |c| crate::i18n::tr(lang, c.name).to_string(),
    )
}

pub fn is_rnnoise(file: &str) -> bool {
    file.ends_with(".rnnn")
}

/// Downloads a catalog model, checks its hash, then installs it (administrator prompt).
/// Call off the UI thread.
pub fn download(entry: &CatalogEntry) -> Result<(), String> {
    let data = update::https_get(entry.url)?;
    let actual: String = update::sha256(&data)?.iter().map(|b| format!("{b:02x}")).collect();
    if actual != entry.sha256 {
        return Err("the downloaded file is not the expected one".into());
    }
    let temp = std::env::temp_dir().join(format!("MicGarde-{}", entry.file));
    std::fs::write(&temp, &data).map_err(|e| e.to_string())?;
    let result = elevate::run(&["model-install", &temp.to_string_lossy(), entry.file]);
    let _ = std::fs::remove_file(&temp);
    result
}

/// File name a picked file gets in MODELS_DIR (unsupported characters replaced).
pub fn file_name_for(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let ext = [".tar.gz", ".rnnn"].into_iter().find(|e| name.to_ascii_lowercase().ends_with(e))?;
    let stem: String = name[..name.len() - ext.len()]
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' })
        .take(micgarde_shared::MODEL_NAME_MAX - ext.len())
        .collect();
    let file = format!("{}{ext}", stem.trim_start_matches('.'));
    is_valid_model_file(&file).then_some(file)
}

/// Installs a model file picked by the user (administrator prompt). Off the UI thread.
pub fn add_file(path: &Path) -> Result<String, String> {
    let name = file_name_for(path).ok_or("unsupported file (.tar.gz DeepFilterNet or .rnnn RNNoise)")?;
    check(path, &name)?;
    elevate::run(&["model-install", &path.to_string_lossy(), &name])?;
    Ok(name)
}

/// Removes an installed model (administrator prompt). Off the UI thread.
pub fn remove(name: &str) -> Result<(), String> {
    elevate::run(&["model-remove", name])
}

/// Quick check before installing: size and file signature (the module refuses anything it
/// cannot load anyway, without crashing).
fn check(path: &Path, name: &str) -> Result<(), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size == 0 || size > MAX_SIZE {
        return Err("file empty or too large".into());
    }
    let mut head = [0u8; 32];
    let n = std::io::Read::read(&mut std::fs::File::open(path).map_err(|e| e.to_string())?, &mut head).map_err(|e| e.to_string())?;
    let ok = if is_rnnoise(name) { head[..n].starts_with(b"rnnoise-nu model file version 1") } else { head[..n].starts_with(&[0x1f, 0x8b]) };
    if ok { Ok(()) } else { Err("not a noise reduction model".into()) }
}

/// `model-install <file> <name>` (administrator): copies the model into MODELS_DIR.
pub fn install_elevated(source: &str, name: &str) -> Result<(), String> {
    if !is_valid_model_file(name) {
        return Err(format!("invalid model name: {name}"));
    }
    let source = PathBuf::from(source);
    check(&source, name)?;
    std::fs::create_dir_all(MODELS_DIR).map_err(|e| e.to_string())?;
    let target = Path::new(MODELS_DIR).join(name);
    let partial = target.with_extension("part");
    std::fs::copy(&source, &partial).map_err(|e| format!("copy: {e}"))?;
    std::fs::rename(&partial, &target).map_err(|e| format!("copy: {e}"))
}

/// `model-remove <name>` (administrator).
pub fn remove_elevated(name: &str) -> Result<(), String> {
    if !is_valid_model_file(name) {
        return Err(format!("invalid model name: {name}"));
    }
    match std::fs::remove_file(Path::new(MODELS_DIR).join(name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// File picker for "Add from a file…" (its own STA thread, owned by the window).
pub fn pick_file(owner: isize, lang: crate::settings::Language) -> Option<PathBuf> {
    use windows::core::{w, HSTRING};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{FileOpenDialog, IFileOpenDialog, SIGDN_FILESYSPATH};
    // SAFETY: COM dialog on this thread only; strings live during the calls; the path
    // returned by GetDisplayName is freed.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let picked = (|| -> windows::core::Result<PathBuf> {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
            let label = HSTRING::from(crate::i18n::tr(lang, "Noise reduction models"));
            let filters = [COMDLG_FILTERSPEC { pszName: windows::core::PCWSTR(label.as_ptr()), pszSpec: w!("*.tar.gz;*.rnnn") }];
            dialog.SetFileTypes(&filters)?;
            dialog.Show(Some(HWND(owner as *mut _)))?;
            let item = dialog.GetResult()?;
            let raw = item.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = PathBuf::from(raw.to_string().unwrap_or_default());
            CoTaskMemFree(Some(raw.0 as *const _));
            Ok(path)
        })();
        CoUninitialize();
        picked.ok().filter(|p| !p.as_os_str().is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picked_file_names() {
        assert_eq!(file_name_for(Path::new(r"C:\x\My model (v2).rnnn")).as_deref(), Some("My_model__v2_.rnnn"));
        assert_eq!(file_name_for(Path::new(r"C:\x\DF.TAR.GZ")).as_deref(), Some("DF.tar.gz"));
        assert_eq!(file_name_for(Path::new(r"C:\x\model.onnx")), None);
        assert!(CATALOG.iter().all(|c| is_valid_model_file(c.file) && c.url.starts_with("https://")));
    }
}
