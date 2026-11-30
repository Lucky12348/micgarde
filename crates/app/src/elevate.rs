//! Relaunches MicGarde with administrator rights (UAC prompt) for a subcommand.

use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

/// Error when the user declines the UAC prompt.
pub const PERMISSION_DENIED: &str = "Administrator permission denied";
/// Start of the error when the administrator command fails.
pub const FAILED_PREFIX: &str = "Failed (code ";

/// Runs `micgarde.exe <args>` as administrator and waits for it. Call off the UI thread.
pub fn run(args: &[&str]) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let params = args.iter().map(|a| format!("\"{a}\"")).collect::<Vec<_>>().join(" ");
    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: w!("runas"),
        lpFile: windows::core::PCWSTR(file.as_ptr()),
        lpParameters: windows::core::PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: initialized structure, strings alive during the call; handle closed at the end.
    unsafe {
        ShellExecuteExW(&mut info).map_err(|_| PERMISSION_DENIED.to_string())?;
        if info.hProcess.is_invalid() {
            return Err("Administrator process not found".into());
        }
        let waited = WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 {
            return Err("Waiting for the administrator process was interrupted".into());
        }
        if code == 0 { Ok(()) } else { Err(format!("{FAILED_PREFIX}{code}): see %APPDATA%\\MicGarde\\micgarde.log")) }
    }
}
