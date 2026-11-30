//! Compiles the Slint UI, embeds the APO DLL into the executable and generates the icon (.ico)
//! and the exe's Windows metadata.

use std::path::{Path, PathBuf};

#[allow(dead_code)]
#[path = "src/icon.rs"]
mod icon;

/// .ico file (32-bit BMP images) from the drawing in src/icon.rs.
fn write_ico(path: &Path) {
    let sizes = [16u32, 24, 32, 48, 64, 256];
    let images: Vec<Vec<u8>> = sizes
        .iter()
        .map(|&s| {
            let rgba = icon::render(s, icon::MicState::Live);
            let mut bmp = Vec::new();
            bmp.extend_from_slice(&40u32.to_le_bytes());
            bmp.extend_from_slice(&(s as i32).to_le_bytes());
            bmp.extend_from_slice(&((s * 2) as i32).to_le_bytes()); // image + masque
            bmp.extend_from_slice(&1u16.to_le_bytes());
            bmp.extend_from_slice(&32u16.to_le_bytes());
            bmp.extend_from_slice(&[0u8; 24]);
            for y in (0..s).rev() {
                for x in 0..s {
                    let i = ((y * s + x) * 4) as usize;
                    bmp.extend_from_slice(&[rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
                }
            }
            let mask_row = s.div_ceil(32) * 4;
            bmp.extend(std::iter::repeat_n(0u8, (mask_row * s) as usize));
            bmp
        })
        .collect();
    let mut ico = Vec::new();
    ico.extend_from_slice(&[0, 0, 1, 0]);
    ico.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&s, img) in sizes.iter().zip(&images) {
        let dim = if s >= 256 { 0 } else { s as u8 };
        ico.extend_from_slice(&[dim, dim, 0, 0]);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(img.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        ico.extend(img);
    }
    std::fs::write(path, ico).expect("writing the .ico");
}

fn main() {
    // French is bundled into the executable (translations/fr/LC_MESSAGES/micgarde.po);
    // English is the source language of the `@tr` strings.
    let config = slint_build::CompilerConfiguration::new()
        .with_bundled_translations("translations")
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    slint_build::compile_with_config("ui/app.slint", config).expect("compiling the Slint UI");
    println!("cargo:rerun-if-changed=translations");

    // The APO DLL is built before the app (build.ps1) into the same profile folder.
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    // OUT_DIR = target/<profile>/build/<package>/out: the profile folder is the parent of "build".
    let profile_dir = out
        .ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "build"))
        .and_then(Path::parent)
        .expect("profile folder not found");
    let dll = profile_dir.join("micgarde_apo.dll");
    if !dll.exists() {
        panic!("{} not found: build the APO first (cargo build --release -p micgarde-apo, or build.ps1)", dll.display());
    }
    println!("cargo:rerun-if-changed={}", dll.display());
    println!("cargo:rustc-env=MICGARDE_APO_DLL={}", dll.display());
    println!("cargo:rerun-if-changed=src/icon.rs");

    let ico = out.join("micgarde.ico");
    write_ico(&ico);
    let mut res = winresource::WindowsResource::new();
    res.set_icon(ico.to_str().unwrap())
        .set("ProductName", "MicGarde")
        .set("FileDescription", "MicGarde - mic mute and noise reduction")
        .set("LegalCopyright", "MIT - MicGarde contributors");
    res.compile().expect("Windows resources (windres must be on PATH)");
}
