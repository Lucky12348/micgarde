//! MicGarde: mic mute (shortcuts, push-to-talk) and noise reduction (RNNoise, NVIDIA RTX…)
//! built into the mic as a Windows APO. A single executable: the APO is embedded in it.

#![windows_subsystem = "windows"]

mod afx;
mod apo_selftest;
mod apo_setup;
mod audio;
mod autostart;
mod beep;
mod control_client;
mod controller;
mod elevate;
mod engine;
mod hook;
mod i18n;
mod icon;
mod models;
mod monitor;
mod overlay;
mod settings;
mod snapshot;
mod theme;
mod tray;
mod update;
mod trust;
mod window_focus;

use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;

use controller::{post, Controller, Event, UiAction};
use slint::{CloseRequestResponse, ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};
use windows::core::HSTRING;
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
use windows::Win32::System::Threading::{CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE};

slint::include_modules!();

/// APO DLL, built before the app and embedded in the executable.
static APO_DLL: &[u8] = include_bytes!(env!("MICGARDE_APO_DLL"));

const USAGE: &str = "MicGarde [--tray]\n  apo-install <mic-id> <sid>  (administrator)\n  apo-uninstall               (administrator)\n  model-install <file> <name> (administrator)\n  model-remove <name>         (administrator)\n  apo-selftest <dll>\n  status\n  record <seconds> <file.wav> [--raw]\n  set on|off|<dB>\n  ui-snapshot <folder>\n  update-check [--download]";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("");
    let result = match command {
        "" | "--tray" => return run_gui(command != "--tray"),
        "apo-install" => match (args.get(2), args.get(3)) {
            (Some(id), Some(sid)) => apo_setup::install(APO_DLL, id, sid),
            _ => Err(USAGE.into()),
        },
        "apo-uninstall" => apo_setup::uninstall(),
        "model-install" => match (args.get(2), args.get(3)) {
            (Some(file), Some(name)) => models::install_elevated(file, name),
            _ => Err(USAGE.into()),
        },
        "model-remove" => args.get(2).map_or(Err(USAGE.into()), |name| models::remove_elevated(name)),
        "uninstall-cleanup" => uninstall_cleanup(),
        _ => {
            // Diagnostic commands: output goes to the console that started the exe.
            // SAFETY: attaches to the parent console, no effect if there is none.
            unsafe {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
            match command {
                "apo-selftest" => args.get(2).map_or(Err(USAGE.into()), |dll| apo_selftest::run(Path::new(dll))),
                "status" => status(),
                "engine-test" => engine_test(),
                "nvidia-test" => nvidia_test(),
                "set" => args.get(2).map_or(Err(USAGE.into()), |v| set(v)),
                "update-check" => update::diagnose(args.get(2).is_some_and(|a| a == "--download")),
                "ui-snapshot" => args.get(2).map_or(Err(USAGE.into()), |dir| snapshot::run(Path::new(dir))),
                "record" => match (args.get(2).and_then(|s| s.parse().ok()), args.get(3)) {
                    (Some(secs), Some(file)) => monitor::record(secs, Path::new(file), args.get(4).is_some_and(|a| a == "--raw")),
                    _ => Err(USAGE.into()),
                },
                _ => Err(USAGE.into()),
            }
        }
    };
    if let Err(e) = result {
        settings::log(&format!("{command}: {e}"));
        eprintln!("Error: {e}");
        std::process::exit(1);
    }
}

/// Called by the uninstaller (administrator): removes the audio module if installed and
/// the start-with-Windows entry. Never blocks uninstalling: errors are logged.
fn uninstall_cleanup() -> Result<(), String> {
    if apo_setup::read_installed_endpoint().is_some() {
        if let Err(e) = apo_setup::uninstall() {
            settings::log(&format!("Uninstalling the audio module: {e}"));
        }
    }
    autostart::set(false);
    Ok(())
}

fn status() -> Result<(), String> {
    let view = control_client::ControlView::open().ok_or("Module inactive (no open mic stream, or APO not installed)")?;
    let c = view.get();
    let (beat, misses) = (c.heartbeat.load(Relaxed), c.misses.load(Relaxed));
    let _ = c.take_peaks();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let (input, output) = c.take_peaks();
    let engine = if c.active_engine.load(Relaxed) == micgarde_shared::ENGINE_EXTERNAL { "NVIDIA" } else { "local model" };
    println!(
        "reduction: {} ({engine}) | strength: {} dB / {:.0} % | {} Hz | {} blocks/2 s | late: {} | DFN compute: {:.1} % of one core | peak in {:.4} → out {:.4}",
        if c.is_enabled() { "on" } else { "off" },
        c.atten_db(),
        c.intensity() * 100.0,
        c.sample_rate.load(Relaxed),
        c.heartbeat.load(Relaxed).wrapping_sub(beat),
        c.misses.load(Relaxed).wrapping_sub(misses),
        c.load() * 100.0,
        input,
        output
    );
    Ok(())
}

/// Tests the APO ↔ app channel with a test engine (gain -12 dB) for 8 s: the module
/// must be installed (up to date) and an app must be listening to the mic.
fn engine_test() -> Result<(), String> {
    let view = control_client::ControlView::open().ok_or("Module inactive (no app is listening to the mic, or module not installed/up to date)")?;
    let c = view.get();
    let misses = c.misses.load(Relaxed);
    let engine = engine::ExternalEngine::start_kind(engine::Kind::TestGain(0.25), 1.0);
    std::thread::sleep(std::time::Duration::from_secs(2));
    let (seq0, out0, miss0) = (c.in_seq.load(Relaxed), c.out_seq.load(Relaxed), c.misses.load(Relaxed));
    let _ = c.take_peaks();
    std::thread::sleep(std::time::Duration::from_secs(6));
    let (input, output) = c.take_peaks();
    let (seq1, out1, miss1) = (c.in_seq.load(Relaxed), c.out_seq.load(Relaxed), c.misses.load(Relaxed));
    println!(
        "active engine: {} | blocks sent: {} | returned: {} | late: {} (before the test: {}) | peak in {:.4} → out {:.4} (expected ≈ ×0.25)",
        c.active_engine.load(Relaxed) == micgarde_shared::ENGINE_EXTERNAL,
        seq1.wrapping_sub(seq0),
        out1.wrapping_sub(out0),
        miss1.wrapping_sub(miss0),
        miss0.wrapping_sub(misses),
        input,
        output
    );
    drop(engine);
    Ok(())
}

/// Loads the real NVIDIA engine and has it process 5 s of white noise (no voice): time per
/// block and achieved reduction. Does not touch the mic.
fn nvidia_test() -> Result<(), String> {
    let started = std::time::Instant::now();
    let mut d = afx::Denoiser::load(1.0).map_err(|e| format!("{e:?}"))?;
    println!("engine loaded in {} ms, {}-sample frames", started.elapsed().as_millis(), d.frame);
    let mut seed = 0x2468_ace1u32;
    let mut input = vec![0f32; d.frame];
    let mut output = vec![0f32; d.frame];
    let (mut rms_in, mut rms_out, mut worst, mut total) = (0f64, 0f64, 0f64, 0f64);
    let blocks = 500;
    for b in 0..blocks {
        for s in input.iter_mut() {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            *s = (seed as f32 / u32::MAX as f32 - 0.5) * 0.2;
        }
        let t = std::time::Instant::now();
        if !d.run(&input, &mut output) {
            return Err(format!("processing failed at block {b}"));
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        total += ms;
        if b >= 10 {
            worst = worst.max(ms);
        }
        if b >= blocks / 2 {
            rms_in += input.iter().map(|x| (x * x) as f64).sum::<f64>();
            rms_out += output.iter().map(|x| (x * x) as f64).sum::<f64>();
        }
    }
    println!(
        "{blocks} blocks: {:.2} ms average, {:.2} ms worst (10 ms budget) | noise: {:.1} dB",
        total / blocks as f64,
        worst,
        10.0 * (rms_out.max(1e-20) / rms_in).log10()
    );
    if std::env::args().any(|a| a == "--hold") {
        println!("loaded: ready to measure");
        std::thread::sleep(std::time::Duration::from_secs(5)); // memory measurement with the engine loaded
        drop(d);
        println!("unloaded: ready to measure");
        std::thread::sleep(std::time::Duration::from_secs(5)); // measurement after unloading
    }
    Ok(())
}

fn set(value: &str) -> Result<(), String> {
    let view = control_client::ControlView::open().ok_or("Module inactif")?;
    let c = view.get();
    match value {
        "on" => c.enabled.store(1, Relaxed),
        "off" => c.enabled.store(0, Relaxed),
        db => c.atten_db.store(db.parse::<f32>().map_err(|_| USAGE.to_string())?.to_bits(), Relaxed),
    }
    Ok(())
}

/// One instance per settings folder: a second instance asks the first one
/// to open its window. An isolated copy (another %APPDATA%) can run alongside.
/// Returns false if an instance is already running.
fn claim_single_instance() -> bool {
    // FNV-1a of the settings folder (case-insensitive, like Windows paths).
    let folder = settings::folder().to_string_lossy().to_lowercase();
    let hash = folder.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    let mutex_name = HSTRING::from(format!(r"Local\MicGarde.Instance.{hash:016x}"));
    let event_name = HSTRING::from(format!(r"Local\MicGarde.Show.{hash:016x}"));
    // SAFETY: session-named objects; the handles stay open for the process lifetime.
    unsafe {
        let _mutex = CreateMutexW(None, true, &mutex_name);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(event) = OpenEventW(EVENT_MODIFY_STATE, false, &event_name) {
                let _ = SetEvent(event);
            }
            return false;
        }
        if let Ok(event) = CreateEventW(None, false, false, &event_name) {
            let raw = event.0 as isize;
            std::thread::spawn(move || loop {
                WaitForSingleObject(HANDLE(raw as *mut _), INFINITE);
                post(Event::ShowWindow);
            });
        }
        true
    }
}

fn app_icon() -> Image {
    let rgba = icon::render(64, icon::MicState::Live);
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, 64, 64))
}

/// Windows does not call the global keyboard hook while our window has focus, so the
/// keys received by the window are forwarded to it (shortcuts and capture).
fn forward_window_keys(window: &slint::Window) {
    use slint::winit_030::winit::event::{ElementState, WindowEvent};
    use slint::winit_030::winit::platform::scancode::PhysicalKeyExtScancode;
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VSC_TO_VK_EX};

    window.on_winit_window_event(|_, event| {
        let WindowEvent::KeyboardInput { event, is_synthetic: false, .. } = event else { return EventResult::Propagate };
        let Some(scancode) = event.physical_key.to_scancode() else { return EventResult::Propagate };
        // SAFETY: plain keyboard code conversion, no side effect.
        let vk = unsafe { MapVirtualKeyW(scancode, MAPVK_VSC_TO_VK_EX) };
        if vk != 0 && hook::handle_key(vk, event.state == ElementState::Pressed) {
            EventResult::PreventDefault
        } else {
            EventResult::Propagate
        }
    });
}

fn run_gui(show: bool) {
    if !claim_single_instance() {
        return;
    }
    // SAFETY: COM initialization of the UI thread (STA), before any Core Audio use.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let ui = match MainWindow::new() {
        Ok(ui) => ui,
        Err(e) => return settings::log(&format!("Could not create the UI: {e}")),
    };
    ui.set_app_icon(app_icon());
    forward_window_keys(ui.window());
    let ui_post = |action: UiAction| post(Event::Ui(action));
    ui.on_toggle_mute(move || ui_post(UiAction::ToggleMute));
    ui.on_select_device(move |i| ui_post(UiAction::SelectDevice(i.max(0) as usize)));
    ui.on_capture_toggle(move || ui_post(UiAction::CaptureToggle));
    ui.on_capture_ptt(move || ui_post(UiAction::CapturePtt));
    ui.on_set_noise(move |on| ui_post(UiAction::SetNoise(on)));
    ui.on_set_step(move |s| ui_post(UiAction::SetStep(s)));
    ui.on_step_released(move || ui_post(UiAction::StepReleased));
    ui.on_install_module(move || ui_post(UiAction::InstallModule));
    ui.on_uninstall_module(move || ui_post(UiAction::UninstallModule));
    ui.on_dismiss_onboarding(move || ui_post(UiAction::DismissOnboarding));
    ui.on_set_beeps(move |on| ui_post(UiAction::Beeps(on)));
    ui.on_toggle_listen(move || ui_post(UiAction::ToggleListen));
    ui.on_set_start_muted(move |on| ui_post(UiAction::StartMuted(on)));
    ui.on_set_autostart(move |on| ui_post(UiAction::Autostart(on)));
    ui.on_set_auto_update(move |on| ui_post(UiAction::AutoUpdate(on)));
    ui.on_set_badge_style(move |i| ui_post(UiAction::BadgeStyle(i.max(0) as usize)));
    ui.on_set_badge_position(move |i| ui_post(UiAction::BadgePosition(i.max(0) as usize)));
    ui.on_set_badge_live(move |on| ui_post(UiAction::BadgeLive(on)));
    ui.on_open_github(move || ui_post(UiAction::OpenGithub));
    ui.on_select_engine(move |i| ui_post(UiAction::SelectEngine(i.max(0) as usize)));
    ui.on_remove_engine(move |i| ui_post(UiAction::RemoveEngine(i.max(0) as usize)));
    ui.on_download_model(move |i| ui_post(UiAction::DownloadModel(i.max(0) as usize)));
    ui.on_add_model_file(move || ui_post(UiAction::AddModelFile));
    ui.on_download_nvidia(move || ui_post(UiAction::DownloadNvidia));
    ui.on_set_theme(move |i| ui_post(UiAction::SetTheme(i.max(0) as usize)));
    ui.on_open_log(move || ui_post(UiAction::OpenLog));
    ui.on_minimize(move || ui_post(UiAction::Minimize));
    ui.on_install_update(move || ui_post(UiAction::InstallUpdate));
    ui.on_set_language(move |i| ui_post(UiAction::SetLanguage(i.max(0) as usize)));
    ui.window().on_close_requested(|| {
        post(Event::WindowHidden);
        CloseRequestResponse::HideWindow
    });

    let audio = match audio::Audio::new(|e| post(Event::Audio(e))) {
        Ok(a) => a,
        Err(e) => return settings::log(&format!("Core Audio unavailable: {}", e.message())),
    };
    let overlay = overlay::Overlay::new(|e| post(Event::System(e)));
    let tray = tray::Tray::new(|| post(Event::TrayClick), |id| post(Event::Menu(id.to_string())))
        .map_err(|e| settings::log(&format!("Notification icon unavailable: {e}")))
        .ok();
    if !hook::start(|e| post(Event::Hook(e))) {
        settings::log("Keyboard shortcuts unavailable (hook refused)");
    }

    controller::install(Controller::new(&ui, audio, overlay, tray));
    if show {
        post(Event::ShowWindow);
    }
    if let Err(e) = slint::run_event_loop_until_quit() {
        settings::log(&format!("Event loop: {e}"));
    }
    hook::stop();
    controller::shutdown();
}
