//! Shortcuts in games running as administrator (opt-in).
//!
//! While a window of an elevated process is in front, Windows hides every key from a
//! normal-rights app (UIPI): MicGarde's hook gets nothing. Only an administrator-level
//! process still sees those keys. So, once the user agrees (UAC prompt), a scheduled task
//! starts `MicGarde.exe key-relay` with administrator rights at logon: a bare keyboard
//! listener (Raw Input) that forwards keys to the app **only while an elevated window is in front** (otherwise
//! the app's own hook already sees them). Posting a message to a lower level is allowed.
//! The app itself (window, network, files) stays at normal rights.
//!
//! Safety:
//! - the task runs the installed executable only: a copy in a user-writable folder could be
//!   replaced, and would then run with administrator rights at every logon;
//! - only the two configured shortcut keys are relayed, and only to a window of this same
//!   executable: keys typed into an administrator window never leak to another program.

use std::cell::Cell;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use windows::core::{w, BSTR, HSTRING, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
use windows::Win32::System::TaskScheduler::{ITaskFolder, ITaskService, TaskScheduler, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThread, OpenProcess, SetThreadPriority, PROCESS_QUERY_LIMITED_INFORMATION, THREAD_PRIORITY_TIME_CRITICAL,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{FOLDERID_ProgramFiles, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{hook, settings};

const TASK_NAME: &str = "MicGarde Key Relay";
/// Message-only window of the app that receives the relayed keys (created by the hook thread).
pub const RELAY_CLASS: PCWSTR = w!("MicGarde.KeyRelay");
/// wParam = virtual key; lParam = bit 0: pressed, bits 8…: modifiers (`settings::MOD_*`).
pub const WM_RELAY_KEY: u32 = WM_APP + 1;

type Res<T> = Result<T, String>;

fn service() -> Res<(ITaskService, ITaskFolder)> {
    // SAFETY: COM initialized for this thread (no effect if it already is); local objects.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("Task Scheduler: {}", e.message()))?;
        let none = VARIANT::default();
        service.Connect(&none, &none, &none, &none).map_err(|e| format!("Task Scheduler: {}", e.message()))?;
        let folder = service.GetFolder(&BSTR::from(r"\")).map_err(|e| format!("Task Scheduler: {}", e.message()))?;
        Ok((service, folder))
    }
}

/// The option is on (the task exists and this account can read it).
pub fn is_installed() -> bool {
    // SAFETY: COM call on a valid folder.
    service().is_ok_and(|(_, folder)| unsafe { folder.GetTask(&BSTR::from(TASK_NAME)) }.is_ok())
}

/// Starts the relay now (at app startup: after an update the installer stopped it).
/// Allowed at normal rights: the task grants this account the right to run it.
pub fn start() {
    let result = service().and_then(|(_, folder)| {
        // SAFETY: COM calls on valid objects.
        unsafe {
            let task = folder.GetTask(&BSTR::from(TASK_NAME)).map_err(|e| e.message())?;
            task.Run(&VARIANT::default()).map(|_| ()).map_err(|e| e.message())
        }
    });
    if let Err(e) = result {
        crate::settings::log(&format!("Key relay: start failed: {e}"));
    }
}

/// Installed executable (Program Files): the only one the task may run.
fn installed_exe() -> Res<PathBuf> {
    let exe = std::env::current_exe().and_then(|p| p.canonicalize()).map_err(|e| e.to_string())?;
    // SAFETY: the returned string is copied, then freed by CoTaskMemFree.
    let program_files = unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_ProgramFiles, KF_FLAG_DEFAULT, None).map_err(|e| e.message())?;
        let path = PathBuf::from(raw.to_string().unwrap_or_default());
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as *const _));
        path.canonicalize().map_err(|e| e.to_string())?
    };
    if exe.starts_with(&program_files) {
        Ok(exe)
    } else {
        Err(format!("MicGarde must be installed (Program Files) to use this option, not run from {}", exe.display()))
    }
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// `MicGarde.exe key-relay-install <sid>` (administrator): creates the task for that account
/// and starts it.
pub fn install(sid: &str) -> Res<()> {
    if !micgarde_shared::is_valid_sid(sid) {
        return Err(format!("Invalid account identifier: {sid}"));
    }
    let exe = installed_exe()?;
    // Highest rights, only while this account is logged on (no password stored), started at
    // its logon, never stopped by the scheduler (no time limit, on battery too).
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>MicGarde: mic shortcuts in games running as administrator</Description></RegistrationInfo>
  <Triggers><LogonTrigger><UserId>{sid}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{}</Command><Arguments>key-relay</Arguments></Exec></Actions>
</Task>"#,
        xml_escape(&exe.to_string_lossy())
    );
    // Administrators and SYSTEM: full control; this account: read and run (so the app can
    // restart the relay), never modify.
    let sddl = format!("D:P(A;;FA;;;BA)(A;;FA;;;SY)(A;;GRGX;;;{sid})");
    let (_, folder) = service()?;
    // SAFETY: COM calls on valid objects with live strings.
    unsafe {
        let task = folder
            .RegisterTask(
                &BSTR::from(TASK_NAME),
                &BSTR::from(xml),
                TASK_CREATE_OR_UPDATE.0,
                &VARIANT::from(sid),
                &VARIANT::default(),
                TASK_LOGON_INTERACTIVE_TOKEN,
                &VARIANT::from(sddl.as_str()),
            )
            .map_err(|e| format!("Creating the task: {}", e.message()))?;
        task.Run(&VARIANT::default()).map_err(|e| format!("Starting the task: {}", e.message()))?;
    }
    Ok(())
}

/// `MicGarde.exe key-relay-uninstall` (administrator): stops the relay and deletes the task.
pub fn uninstall() -> Res<()> {
    let (_, folder) = service()?;
    // SAFETY: COM calls on valid objects.
    unsafe {
        if let Ok(task) = folder.GetTask(&BSTR::from(TASK_NAME)) {
            let _ = task.Stop(0);
            folder.DeleteTask(&BSTR::from(TASK_NAME), 0).map_err(|e| format!("Deleting the task: {}", e.message()))?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- relay process (administrator)

thread_local! {
    /// Last foreground window seen and whether its process is elevated.
    static FOREGROUND: Cell<(isize, bool)> = const { Cell::new((0, false)) };
    /// Last app window found and whether to send it keys.
    static TARGET: Cell<(isize, bool)> = const { Cell::new((0, false)) };
    /// Shortcut keys (toggle, push-to-talk), settings file date, time of the last check.
    static KEYS: Cell<(u32, u32, Option<SystemTime>, Option<Instant>)> = const { Cell::new((0, 0, None, None)) };
}

/// (elevated, executable path) of a window's process.
fn window_process(hwnd: HWND) -> Option<(bool, String)> {
    let mut pid = 0u32;
    // SAFETY: read-only queries; the handle is closed by `Owned`.
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = windows::core::Owned::new(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?);
        Some((hook::is_elevated(*process)?, hook::image_path(*process)?))
    }
}

/// The configured shortcut keys, reread when the settings file changes (checked at most once
/// a second, and only while an administrator window is in front).
fn is_shortcut(vk: u32) -> bool {
    let (mut toggle, mut ptt, mut date, checked) = KEYS.get();
    if checked.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
        let now = std::fs::metadata(settings::folder().join("settings.json")).and_then(|m| m.modified()).ok();
        if now != date || checked.is_none() {
            let (s, _) = settings::Settings::load();
            (toggle, ptt, date) = (s.toggle_key, s.ptt_key, now);
        }
        KEYS.set((toggle, ptt, date, Some(Instant::now())));
    }
    vk != 0 && (vk == toggle || vk == ptt)
}

fn forward(vk: u32, down: bool) {
    // SAFETY: read-only window queries and a posted message.
    unsafe {
        let foreground = GetForegroundWindow();
        let (last, elevated) = FOREGROUND.get();
        let elevated = if foreground.0 as isize == last { elevated } else { window_process(foreground).is_some_and(|(e, _)| e) };
        FOREGROUND.set((foreground.0 as isize, elevated));
        // Not elevated: the app's own hook sees this key.
        if !elevated || !is_shortcut(vk) {
            return;
        }
        let Ok(target) = FindWindowExW(Some(HWND_MESSAGE), None, RELAY_CLASS, PCWSTR::null()) else { return };
        let (last, send) = TARGET.get();
        // Only MicGarde itself, and not when it runs as administrator (it then sees every key
        // on its own: no double toggle).
        let send = if target.0 as isize == last {
            send
        } else {
            let own = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
            window_process(target).is_some_and(|(e, path)| !e && own.is_some_and(|o| std::path::Path::new(&path).canonicalize().is_ok_and(|p| p == o)))
        };
        TARGET.set((target.0 as isize, send));
        if send {
            let lparam = (down as isize) | ((hook::current_mods() as isize) << 8);
            let _ = PostMessageW(Some(target), WM_RELAY_KEY, WPARAM(vk as usize), LPARAM(lparam));
        }
    }
}

unsafe extern "system" fn relay_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_INPUT {
        if let Some((vk, down)) = hook::raw_key(lparam) {
            forward(vk, down);
        }
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// `MicGarde.exe key-relay`: runs until the session ends (one per session).
pub fn run() -> Res<()> {
    // SAFETY: session-named mutex kept for the process lifetime; window created and pumped
    // on this thread.
    unsafe {
        let _mutex = CreateMutexW(None, true, &HSTRING::from(r"Local\MicGarde.KeyRelay"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Ok(());
        }
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        hook::input_window(w!("MicGarde.KeyRelayInput"), Some(relay_proc)).ok_or("keyboard input unavailable")?;
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}
