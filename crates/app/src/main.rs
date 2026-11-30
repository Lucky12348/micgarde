//! MicGarde : coupure du micro (raccourcis, push-to-talk) et réduction de bruit DeepFilterNet3
//! intégrée au micro sous forme d'APO Windows. Un seul exécutable : l'APO y est embarqué.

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
mod icon;
mod overlay;
mod settings;
mod tray;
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

/// DLL de l'APO, compilée avant l'appli et intégrée à l'exécutable.
static APO_DLL: &[u8] = include_bytes!(env!("MICGARDE_APO_DLL"));

const USAGE: &str = "MicGarde [--tray]\n  apo-install <id-du-micro>   (administrateur)\n  apo-uninstall               (administrateur)\n  apo-selftest <dll>\n  status\n  set on|off|<dB>";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("");
    let result = match command {
        "" | "--tray" => return run_gui(command != "--tray"),
        "apo-install" => args.get(2).map_or(Err(USAGE.into()), |id| apo_setup::install(APO_DLL, id)),
        "apo-uninstall" => apo_setup::uninstall(),
        "uninstall-cleanup" => uninstall_cleanup(),
        _ => {
            // Commandes de diagnostic : sortie dans la console qui a lancé l'exe.
            // SAFETY: rattachement à la console parente, sans effet si aucune.
            unsafe {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
            match command {
                "apo-selftest" => args.get(2).map_or(Err(USAGE.into()), |dll| apo_selftest::run(Path::new(dll))),
                "status" => status(),
                "engine-test" => engine_test(),
                "nvidia-test" => nvidia_test(),
                "set" => args.get(2).map_or(Err(USAGE.into()), |v| set(v)),
                _ => Err(USAGE.into()),
            }
        }
    };
    if let Err(e) = result {
        settings::log(&format!("{command} : {e}"));
        eprintln!("Erreur : {e}");
        std::process::exit(1);
    }
}

/// Appelé par le désinstalleur (administrateur) : retire le module audio s'il est installé et
/// le lancement avec Windows. Ne bloque jamais la désinstallation : les erreurs sont journalisées.
fn uninstall_cleanup() -> Result<(), String> {
    if apo_setup::read_installed_endpoint().is_some() {
        if let Err(e) = apo_setup::uninstall() {
            settings::log(&format!("Désinstallation du module audio : {e}"));
        }
    }
    autostart::set(false);
    Ok(())
}

fn status() -> Result<(), String> {
    let view = control_client::ControlView::open().ok_or("Module inactif (aucun flux micro ouvert, ou APO non installé)")?;
    let c = view.get();
    let (beat, misses) = (c.heartbeat.load(Relaxed), c.misses.load(Relaxed));
    let _ = c.take_peaks();
    std::thread::sleep(std::time::Duration::from_secs(2));
    let (input, output) = c.take_peaks();
    let engine = if c.active_engine.load(Relaxed) == micgarde_shared::ENGINE_EXTERNAL { "NVIDIA" } else { "DeepFilterNet" };
    println!(
        "réduction : {} ({engine}) | intensité : {} dB / {:.0} % | {} Hz | {} blocs/2 s | en retard : {} | calcul DFN : {:.1} % d'un cœur | crête entrée {:.4} → sortie {:.4}",
        if c.is_enabled() { "active" } else { "désactivée" },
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

/// Teste le canal APO ↔ appli avec un moteur de test (gain -12 dB) pendant 8 s : le module
/// doit être installé (à jour) et une appli doit écouter le micro.
fn engine_test() -> Result<(), String> {
    let view = control_client::ControlView::open().ok_or("Module inactif (aucune appli n'écoute le micro, ou module non installé/à jour)")?;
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
        "moteur actif : {} | blocs envoyés : {} | rendus : {} | en retard : {} (avant le test : {}) | crête entrée {:.4} → sortie {:.4} (attendu ≈ ×0,25)",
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

/// Charge le vrai moteur NVIDIA et lui fait traiter 5 s de bruit blanc (sans voix) : temps par
/// bloc et réduction obtenue. Ne touche pas au micro.
fn nvidia_test() -> Result<(), String> {
    let started = std::time::Instant::now();
    let mut d = afx::Denoiser::load(1.0).map_err(|e| format!("{e:?}"))?;
    println!("moteur chargé en {} ms, trames de {} échantillons", started.elapsed().as_millis(), d.frame);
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
            return Err(format!("échec du traitement au bloc {b}"));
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
        "{blocks} blocs : {:.2} ms en moyenne, {:.2} ms au pire (budget 10 ms) | bruit : {:.1} dB",
        total / blocks as f64,
        worst,
        10.0 * (rms_out.max(1e-20) / rms_in).log10()
    );
    if std::env::args().any(|a| a == "--hold") {
        println!("chargé : mesure possible");
        std::thread::sleep(std::time::Duration::from_secs(5)); // mesure de la mémoire moteur chargé
        drop(d);
        println!("déchargé : mesure possible");
        std::thread::sleep(std::time::Duration::from_secs(5)); // mesure après déchargement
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

/// Instance unique par dossier de réglages : une seconde instance demande à la première
/// d'ouvrir sa fenêtre. Une copie isolée (autre %APPDATA%) peut tourner à côté.
/// Retourne false si une instance tourne déjà.
fn claim_single_instance() -> bool {
    // FNV-1a du dossier de réglages (insensible à la casse, comme les chemins Windows).
    let folder = settings::folder().to_string_lossy().to_lowercase();
    let hash = folder.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    let mutex_name = HSTRING::from(format!(r"Local\MicGarde.Instance.{hash:016x}"));
    let event_name = HSTRING::from(format!(r"Local\MicGarde.Show.{hash:016x}"));
    // SAFETY: objets nommés de session ; les handles restent ouverts pour la vie du processus.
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

/// Windows n'appelle pas le hook clavier global tant que notre fenêtre a le focus : on lui
/// transmet donc les touches reçues par la fenêtre (raccourcis et capture).
fn forward_window_keys(window: &slint::Window) {
    use slint::winit_030::winit::event::{ElementState, WindowEvent};
    use slint::winit_030::winit::platform::scancode::PhysicalKeyExtScancode;
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VSC_TO_VK_EX};

    window.on_winit_window_event(|_, event| {
        let WindowEvent::KeyboardInput { event, is_synthetic: false, .. } = event else { return EventResult::Propagate };
        let Some(scancode) = event.physical_key.to_scancode() else { return EventResult::Propagate };
        // SAFETY: simple conversion de code clavier, sans effet de bord.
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
    // SAFETY: initialisation COM du thread UI (STA), avant toute utilisation de Core Audio.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let ui = match MainWindow::new() {
        Ok(ui) => ui,
        Err(e) => return settings::log(&format!("Interface impossible : {e}")),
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
    ui.on_set_start_muted(move |on| ui_post(UiAction::StartMuted(on)));
    ui.on_set_autostart(move |on| ui_post(UiAction::Autostart(on)));
    ui.on_set_badge_style(move |i| ui_post(UiAction::BadgeStyle(i.max(0) as usize)));
    ui.on_set_badge_position(move |i| ui_post(UiAction::BadgePosition(i.max(0) as usize)));
    ui.on_set_badge_live(move |on| ui_post(UiAction::BadgeLive(on)));
    ui.on_open_github(move || ui_post(UiAction::OpenGithub));
    ui.on_set_engine(move |i| ui_post(UiAction::SetEngine(i.max(0) as usize)));
    ui.on_download_nvidia(move || ui_post(UiAction::DownloadNvidia));
    ui.window().on_close_requested(|| {
        post(Event::WindowHidden);
        CloseRequestResponse::HideWindow
    });

    let audio = match audio::Audio::new(|e| post(Event::Audio(e))) {
        Ok(a) => a,
        Err(e) => return settings::log(&format!("Core Audio indisponible : {}", e.message())),
    };
    let overlay = overlay::Overlay::new(|e| post(Event::System(e)));
    let tray = tray::Tray::new(|| post(Event::TrayClick), |id| post(Event::Menu(id.to_string())))
        .map_err(|e| settings::log(&format!("Icône de notification impossible : {e}")))
        .ok();
    if !hook::start(|e| post(Event::Hook(e))) {
        settings::log("Raccourcis clavier indisponibles (hook refusé)");
    }

    controller::install(Controller::new(&ui, audio, overlay, tray));
    if show {
        post(Event::ShowWindow);
    }
    if let Err(e) = slint::run_event_loop_until_quit() {
        settings::log(&format!("Boucle d'événements : {e}"));
    }
    hook::stop();
    controller::shutdown();
}
