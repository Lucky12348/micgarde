//! Automatic update check against the project's published GitHub releases.
//!
//! Once after startup, then once a day, the latest release is read from the GitHub API
//! (HTTPS, no personal data: only a generic User-Agent). If it is newer than this build, the
//! app offers to install it. Installing downloads the installer and SHA256SUMS.txt of that
//! release over HTTPS, checks the installer's SHA-256 against it, then runs it silently; the
//! UAC prompt is the user's confirmation. The installer closes and restarts MicGarde.
//!
//! Network calls are blocking: call these functions off the UI thread.

use std::path::PathBuf;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const API_HOST: &str = "api.github.com";
const LATEST: &str = "/repos/Lucky12348/micgarde/releases/latest";
const AGENT: &str = "MicGarde-updater";
/// Largest download accepted (the installer is about 15 MB).
const MAX_BYTES: usize = 200 * 1024 * 1024;
/// Folder in %TEMP% receiving the downloaded installer.
const DOWNLOAD_DIR: &str = "MicGarde-update";

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    installer_url: String,
    installer_name: String,
    sums_url: String,
}

/// Removes the installer downloaded by a previous update (called at startup).
pub fn clean_download() {
    let _ = std::fs::remove_dir_all(std::env::temp_dir().join(DOWNLOAD_DIR));
}

/// "0.10.2" > "0.9.7"; non numeric parts count as 0.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> { v.trim_start_matches('v').split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (a, b) = (parse(candidate), parse(current));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

/// The latest published release if it is newer than this build.
pub fn check() -> Result<Option<Release>, String> {
    latest().map(|r| r.filter(|r| is_newer(&r.version, env!("CARGO_PKG_VERSION"))))
}

/// The latest published release, whatever its version.
pub fn latest() -> Result<Option<Release>, String> {
    let body = https_get(&format!("https://{API_HOST}{LATEST}"))?;
    let json: serde_json::Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let tag = json["tag_name"].as_str().ok_or("no tag in the latest release")?;
    let version = tag.trim_start_matches('v').to_string();
    let assets = json["assets"].as_array().ok_or("no files in the latest release")?;
    let asset = |pred: &dyn Fn(&str) -> bool| {
        assets.iter().find_map(|a| {
            let name = a["name"].as_str()?;
            let url = a["browser_download_url"].as_str()?;
            pred(name).then(|| (name.to_string(), url.to_string()))
        })
    };
    let (installer_name, installer_url) =
        asset(&|n: &str| n.starts_with("MicGarde-Setup-") && n.ends_with(".exe")).ok_or("no installer in the latest release")?;
    let (_, sums_url) = asset(&|n: &str| n == "SHA256SUMS.txt").ok_or("no checksums in the latest release")?;
    Ok(Some(Release { version, installer_url, installer_name, sums_url }))
}

/// Downloads the installer, checks its SHA-256 and starts it (silent install, UAC prompt).
pub fn install(release: &Release) -> Result<(), String> {
    let path = download_verified(release)?;
    // SAFETY: runs the file just written and verified; strings live during the call.
    let result = unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path.as_os_str()), w!("/SILENT /SUPPRESSMSGBOXES /NORESTART"), None, SW_SHOWNORMAL)
    };
    // ShellExecute returns a value > 32 on success (1223 = the user declined the UAC prompt).
    if result.0 as usize > 32 { Ok(()) } else { Err(format!("could not start the installer ({})", result.0 as usize)) }
}

/// Downloads the release's installer into a fresh temporary folder and checks its SHA-256
/// against the release's SHA256SUMS.txt. Returns the installer's path.
pub fn download_verified(release: &Release) -> Result<PathBuf, String> {
    if !is_safe_file_name(&release.installer_name) {
        return Err(format!("unexpected installer name: {}", release.installer_name));
    }
    let sums = String::from_utf8(https_get(&release.sums_url)?).map_err(|e| e.to_string())?;
    let expected = sums
        .lines()
        .find_map(|l| {
            let (hash, name) = l.split_once(char::is_whitespace)?;
            (name.trim() == release.installer_name).then(|| hash.trim().to_ascii_lowercase())
        })
        .ok_or("installer missing from SHA256SUMS.txt")?;
    let installer = https_get(&release.installer_url)?;
    let actual: String = sha256(&installer)?.iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        return Err("the downloaded installer does not match its checksum".into());
    }
    let dir = std::env::temp_dir().join(DOWNLOAD_DIR);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path: PathBuf = dir.join(&release.installer_name);
    std::fs::write(&path, &installer).map_err(|e| e.to_string())?;
    Ok(path)
}

/// `MicGarde.exe update-check [--download]`: shows the latest release; with --download, also
/// downloads and verifies its installer (without running it).
pub fn diagnose(download: bool) -> Result<(), String> {
    let Some(release) = latest()? else { return Err("no published release".into()) };
    println!(
        "latest release: {} ({}), this build: {}",
        release.version,
        if is_newer(&release.version, env!("CARGO_PKG_VERSION")) { "newer" } else { "not newer" },
        env!("CARGO_PKG_VERSION")
    );
    if download {
        let path = download_verified(&release)?;
        println!("installer downloaded and checksum verified: {}", path.display());
    }
    Ok(())
}

fn is_safe_file_name(name: &str) -> bool {
    !name.is_empty() && name.len() < 100 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) && !name.contains("..")
}

pub(crate) fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    let mut out = [0u8; 32];
    // SAFETY: one-shot hash with the system SHA-256 provider into a local buffer.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    if status.is_ok() { Ok(out) } else { Err(format!("SHA-256 failed ({:#x})", status.0)) }
}

/// Closes a WinHTTP handle when dropped.
struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: handle opened by WinHTTP, closed once.
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// HTTPS GET (redirects followed, HTTPS only), body of a 200 response.
pub(crate) fn https_get(url: &str) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("https://").ok_or("only HTTPS is allowed")?;
    let (host, path) = rest.split_once('/').map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    let error = |what: &str, e: windows::core::Error| format!("{what}: {}", e.message());
    // SAFETY: WinHTTP calls with live strings; every handle is closed by `Handle`.
    unsafe {
        let session = Handle(WinHttpOpen(&HSTRING::from(AGENT), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(error("network", windows::core::Error::from_thread()));
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let connect = Handle(WinHttpConnect(session.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0));
        if connect.0.is_null() {
            return Err(error("connection", windows::core::Error::from_thread()));
        }
        let request = Handle(WinHttpOpenRequest(connect.0, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE));
        if request.0.is_null() {
            return Err(error("request", windows::core::Error::from_thread()));
        }
        let headers: Vec<u16> = "Accept: application/vnd.github+json, application/octet-stream\r\n".encode_utf16().collect();
        WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0).map_err(|e| error("send", e))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| error("response", e))?;
        let mut status = 0u32;
        let mut size = 4u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status as *mut u32).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(|e| error("status", e))?;
        if status != 200 {
            return Err(format!("HTTP {status} for {host}"));
        }
        let mut body = Vec::new();
        loop {
            let mut available = 0u32;
            WinHttpQueryDataAvailable(request.0, &mut available).map_err(|e| error("read", e))?;
            if available == 0 {
                break;
            }
            let start = body.len();
            body.resize(start + available as usize, 0);
            let mut read = 0u32;
            WinHttpReadData(request.0, body[start..].as_mut_ptr().cast(), available, &mut read).map_err(|e| error("read", e))?;
            body.truncate(start + read as usize);
            if body.len() > MAX_BYTES {
                return Err("download too large".into());
            }
        }
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_order() {
        assert!(super::is_newer("0.3.0", "0.2.0"));
        assert!(super::is_newer("v0.10.0", "0.9.9"));
        assert!(super::is_newer("1.0", "0.9.9"));
        assert!(!super::is_newer("0.2.0", "0.2.0"));
        assert!(!super::is_newer("0.1.9", "0.2.0"));
    }

    #[test]
    fn installer_names() {
        assert!(super::is_safe_file_name("MicGarde-Setup-0.3.0.exe"));
        assert!(!super::is_safe_file_name("..\\evil.exe"));
        assert!(!super::is_safe_file_name("a b.exe"));
    }

    #[test]
    fn sha256_known_value() {
        let hash: String = super::sha256(b"abc").unwrap().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
