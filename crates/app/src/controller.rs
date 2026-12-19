//! Application core, on the UI thread. State model:
//!   want_muted = the user's intent (toggle);
//!   ptt_held   = touche push-to-talk maintenue ;
//!   state applied to the mic = want_muted && !ptt_held.
//! If another app changes the mic state, we adopt that new state (no fighting).
//! On every mic (re)connection, the intent is applied again.
//!
//! Every event (keyboard hook, Core Audio, icon, window, system) arrives through
//! `post()`, which serializes them on the UI thread: no reentrancy is possible.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use slint::{ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, Timer, TimerMode, VecModel};
use windows::core::{w, HSTRING};
use windows::Win32::Media::Audio::eCapture;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::afx::{self, Unavailable};
use crate::audio::{Audio, AudioEvent, Device};
use crate::control_client::ControlView;
use crate::engine::{EngineStatus, ExternalEngine};
use crate::hook::{self, HookEvent};
use crate::icon::{self, MicState};
use crate::models;
use crate::monitor::{Mode, Monitor};
use crate::overlay::{Badge, Overlay, SystemEvent};
use crate::settings::{key_name, log, BadgeStyle, Engine, Language, Position, Settings, ThemeChoice};
use crate::tray::{self, Tray};
use crate::i18n::{self, tr};
use crate::{apo_setup, autostart, beep, elevate, theme, MainWindow, Theme};

const GITHUB: &str = "https://github.com/Lucky12348/micgarde";
const NVIDIA_DOWNLOAD: &str = "https://www.nvidia.com/en-us/geforce/broadcasting/broadcast-sdk/resources/";
/// Time without mic use before the NVIDIA engine is released.
const ENGINE_IDLE: Duration = Duration::from_secs(60);
/// Update checks: shortly after startup, then once a day.
const UPDATE_FIRST: Duration = Duration::from_secs(20);
const UPDATE_INTERVAL: Duration = Duration::from_secs(24 * 3600);
const VK_BACK: u32 = 0x08;
const VK_ESCAPE: u32 = 0x1B;

#[derive(Debug)]
pub enum Event {
    Hook(HookEvent),
    Audio(AudioEvent),
    System(SystemEvent),
    Menu(String),
    /// Left click on the notification icon: same effect as the shortcut.
    TrayClick,
    ShowWindow,
    WindowHidden,
    Tick,
    MeterTick,
    PttWatchdog,
    ModuleDone(Result<(), String>),
    /// A model was downloaded, added (its file name, to select it) or removed.
    ModelDone(Result<Option<String>, String>),
    /// Result of the background update check.
    UpdateChecked(Result<Option<crate::update::Release>, String>),
    /// The installer was started (it closes and restarts MicGarde), or failed.
    UpdateStarted(Result<(), String>),
    Ui(UiAction),
}

#[derive(Debug)]
pub enum UiAction {
    ToggleMute,
    ToggleListen,
    SelectDevice(usize),
    CaptureToggle,
    CapturePtt,
    SetNoise(bool),
    SetStep(i32),
    StepReleased,
    InstallModule,
    UninstallModule,
    DismissOnboarding,
    Beeps(bool),
    StartMuted(bool),
    Autostart(bool),
    AutoUpdate(bool),
    BadgeStyle(usize),
    BadgePosition(usize),
    BadgeLive(bool),
    OpenGithub,
    SelectEngine(usize),
    RemoveEngine(usize),
    DownloadModel(usize),
    AddModelFile,
    DownloadNvidia,
    SetTheme(usize),
    OpenLog,
    Minimize,
    InstallUpdate,
    SetLanguage(usize),
}

/// An engine the user can pick: a local model (MODEL_* or a file) or NVIDIA.
#[derive(Clone, PartialEq)]
enum EngineChoice {
    Local(String),
    Nvidia,
}

#[derive(Clone, Copy, PartialEq)]
enum Capture {
    None,
    Toggle,
    Ptt,
}

/// Audio module state (same numbering as the UI).
#[derive(Clone, Copy, PartialEq)]
enum Module {
    Absent = 0,
    Installing = 1,
    Ready = 2,
    Active = 3,
    OtherMic = 4,
    Error = 5,
    Outdated = 6,
    /// Installed and owned by another Windows account.
    OtherUser = 7,
}

thread_local! {
    static CONTROLLER: RefCell<Option<Controller>> = const { RefCell::new(None) };
}

/// Posts an event to the UI thread (callable from any thread).
pub fn post(event: Event) {
    let _ = slint::invoke_from_event_loop(move || {
        CONTROLLER.with(|c| {
            if let Some(controller) = c.borrow_mut().as_mut() {
                controller.handle(event);
            }
        })
    });
}

pub fn install(controller: Controller) {
    CONTROLLER.with(|c| *c.borrow_mut() = Some(controller));
}

pub fn shutdown() {
    CONTROLLER.with(|c| c.borrow_mut().take());
}

// ---------------------------------------------------------------- strength and levels

/// Slider steps: 0…9 → 6…60 dB in steps of 6; 10 → unlimited (Max).
fn step_to_db(step: i32) -> f32 {
    if step >= 10 { 100.0 } else { 6.0 + 6.0 * step.max(0) as f32 }
}

fn db_to_step(db: f32) -> i32 {
    if db >= 100.0 { 10 } else { (((db - 6.0) / 6.0).round() as i32).clamp(0, 9) }
}

/// NVIDIA engine intensity (0…1) for a step: 10 % at the first step, 100 % at Max.
fn step_to_ratio(step: i32) -> f32 {
    0.1 + 0.09 * step.clamp(0, 10) as f32
}

fn ratio_to_step(ratio: f32) -> i32 {
    (((ratio - 0.1) / 0.09).round() as i32).clamp(0, 10)
}

fn open_url(url: &str) {
    // SAFETY: the shell opens a constant URL.
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(url), None, None, SW_SHOWNORMAL);
    }
}

/// Linear peak → 0…1 on the -60…0 dBFS scale.
fn meter_level(peak: f32) -> f32 {
    if peak <= 0.001 { 0.0 } else { ((20.0 * peak.log10() + 60.0) / 60.0).clamp(0.0, 1.0) }
}

fn meter_db(peak: f32) -> String {
    if peak <= 0.001 { "—".into() } else { format!("−{:.0} dB", (-20.0 * peak.log10()).max(0.0)) }
}

fn state_image(state: MicState) -> Image {
    let rgba = icon::render(64, state);
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, 64, 64))
}

pub struct Controller {
    ui: slint::Weak<MainWindow>,
    settings: Settings,
    audio: Audio,
    overlay: Option<Overlay>,
    tray: Option<Tray>,
    want_muted: bool,
    ptt_held: bool,
    capture: Capture,
    control: Option<ControlView>,
    last_heartbeat: u32,
    apo_active: bool,
    module_busy: bool,
    module_error: Option<String>,
    devices: Vec<Device>,
    device_model: Rc<VecModel<SharedString>>,
    window_state: Option<MicState>,
    /// Current NVIDIA engine (or failed, to show the reason); None = DeepFilterNet.
    external: Option<ExternalEngine>,
    nvidia_gpu: bool,
    /// Last time an app was using the mic (module active): the NVIDIA engine is
    /// released after ENGINE_IDLE without use, to give back its ~350 MB of memory.
    last_stream: Option<std::time::Instant>,
    /// Newer release found by the update check.
    update: Option<crate::update::Release>,
    update_busy: bool,
    update_error: Option<String>,
    next_update_check: std::time::Instant,
    /// SID of this Windows account (the module's owner when installed from here).
    user_sid: Option<String>,
    /// The window was already placed this session (later shows keep where the user moved it).
    placed: bool,
    /// Foreground app running as administrator, which Windows shields from MicGarde's shortcuts.
    blocked_by: Option<String>,
    /// MicGarde's own capture while the window is open: meter (raw) or listening.
    monitor: Option<Monitor>,
    listening: bool,
    /// Rows of the Engines page, in display order.
    engine_rows: Vec<EngineChoice>,
    /// Catalog file being downloaded, or "" while adding/removing a file.
    model_busy: Option<String>,
    model_error: Option<String>,
    tick: Timer,
    meter_timer: Timer,
    ptt_timer: Timer,
}

impl Controller {
    pub fn new(ui: &MainWindow, audio: Audio, overlay: Option<Overlay>, tray: Option<Tray>) -> Controller {
        let (settings, first_run) = Settings::load();
        if first_run {
            autostart::set(true);
            settings.save();
        } else {
            autostart::repair();
        }
        let device_model = Rc::new(VecModel::default());
        ui.set_devices(ModelRc::from(device_model.clone()));
        ui.set_version(SharedString::from(env!("CARGO_PKG_VERSION")));

        let mut c = Controller {
            ui: ui.as_weak(),
            want_muted: true,
            settings,
            audio,
            overlay,
            tray,
            ptt_held: false,
            capture: Capture::None,
            control: None,
            last_heartbeat: 0,
            apo_active: false,
            module_busy: false,
            module_error: None,
            devices: Vec::new(),
            device_model,
            window_state: None,
            external: None,
            nvidia_gpu: afx::nvidia_gpu_present(),
            last_stream: None,
            update: None,
            update_busy: false,
            update_error: None,
            next_update_check: std::time::Instant::now() + UPDATE_FIRST,
            user_sid: apo_setup::current_user_sid(),
            placed: false,
            blocked_by: None,
            monitor: None,
            listening: false,
            engine_rows: Vec::new(),
            model_busy: None,
            model_error: None,
            tick: Timer::default(),
            meter_timer: Timer::default(),
            ptt_timer: Timer::default(),
        };
        hook::configure(c.settings.toggle_key, c.settings.toggle_mods, c.settings.ptt_key);
        if !c.settings.start_muted && c.attach_configured() {
            c.want_muted = c.audio.muted().unwrap_or(false);
        }
        c.apply_theme();
        c.apply_language();
        std::thread::spawn(crate::update::clean_download);
        c.refresh_devices();
        c.ensure_attached_and_apply();
        c.tick.start(TimerMode::Repeated, Duration::from_secs(1), || post(Event::Tick));
        log(&format!("Startup: mic {:?}", c.audio.device_name));
        c
    }

    pub fn handle(&mut self, event: Event) {
        match event {
            Event::Hook(HookEvent::Toggle) => self.toggle(),
            Event::Hook(HookEvent::PttDown) => self.ptt_press(),
            Event::Hook(HookEvent::PttUp) => self.ptt_release(),
            Event::Hook(HookEvent::Captured(vk, mods)) => self.captured(vk, mods),
            Event::Audio(AudioEvent::MuteChanged) => self.sync_from_device(),
            Event::Audio(AudioEvent::DevicesChanged) => self.devices_changed(),
            Event::System(SystemEvent::Lock) => {
                hook::reset_ptt();
                self.ptt_release();
            }
            Event::System(SystemEvent::Unlock) => self.sync_from_device(),
            Event::System(SystemEvent::Resume) => {
                self.audio.detach(); // audio objects may be stale after sleep
                self.ensure_attached_and_apply();
            }
            Event::System(SystemEvent::ThemeChanged) => {
                self.apply_theme();
                self.refresh();
            }
            Event::System(SystemEvent::DisplayChanged) => {
                if let Some(o) = &self.overlay {
                    o.invalidate();
                }
                self.refresh();
            }
            Event::Menu(id) => match id.as_str() {
                tray::MENU_OPEN => self.show_window(),
                tray::MENU_TOGGLE => self.toggle(),
                tray::MENU_NOISE => self.set_noise(!self.settings.noise_enabled),
                tray::MENU_UPDATE => self.install_update(),
                tray::MENU_QUIT => {
                    hook::stop();
                    let _ = slint::quit_event_loop();
                }
                _ => {}
            },
            // Mic not found: left click does nothing (the icon already says so).
            Event::TrayClick => {
                if self.audio.muted().is_some() {
                    self.toggle();
                }
            }
            Event::ShowWindow => self.show_window(),
            Event::WindowHidden => {
                self.meter_timer.stop();
                self.listening = false;
                self.monitor = None;
                if self.capture != Capture::None {
                    hook::cancel_capture();
                    self.capture = Capture::None;
                }
            }
            Event::Tick => self.on_tick(),
            Event::MeterTick => self.on_meter_tick(),
            Event::PttWatchdog => {
                // Safety net: lost key release (lock screen, UAC…) → the mic does not stay open.
                if self.settings.ptt_key == 0 || !hook::is_key_down(self.settings.ptt_key) {
                    hook::reset_ptt();
                    self.ptt_release();
                }
            }
            Event::ModelDone(result) => {
                self.model_busy = None;
                match result {
                    Ok(Some(added)) => {
                        self.settings.engine = Engine::DeepFilter;
                        self.settings.model = added;
                        self.settings.save();
                        self.external = None;
                        self.reconcile_engine();
                        self.push_control();
                    }
                    Ok(None) => {}
                    Err(e) => {
                        log(&format!("Model: {e}"));
                        self.model_error = Some(i18n::module_error(self.settings.language, &e));
                    }
                }
                self.refresh();
            }
            Event::ModuleDone(result) => {
                self.module_busy = false;
                self.module_error = result.err();
                if let Some(m) = &self.module_error {
                    log(&format!("Audio module: {m}"));
                }
                self.control = None;
                self.refresh();
            }
            Event::UpdateChecked(Ok(release)) => {
                if let Some(r) = &release {
                    log(&format!("Update available: {}", r.version));
                }
                self.update = release;
                self.refresh();
            }
            Event::UpdateChecked(Err(e)) => log(&format!("Update check: {e}")),
            Event::UpdateStarted(result) => {
                self.update_busy = false;
                self.update_error = result.err();
                if let Some(e) = &self.update_error {
                    log(&format!("Update: {e}"));
                }
                self.refresh();
            }
            Event::Ui(action) => self.ui_action(action),
        }
    }

    fn ui_action(&mut self, action: UiAction) {
        match action {
            UiAction::ToggleMute => self.toggle(),
            UiAction::ToggleListen => {
                self.listening = !self.listening;
                self.sync_monitor();
                self.refresh();
            }
            UiAction::SelectDevice(i) => {
                if let Some(d) = self.devices.get(i).cloned() {
                    self.select_device(&d.id);
                }
            }
            UiAction::CaptureToggle => self.start_capture(Capture::Toggle),
            UiAction::CapturePtt => self.start_capture(Capture::Ptt),
            UiAction::SetNoise(on) => self.set_noise(on),
            UiAction::SetStep(step) => {
                // Each engine keeps its own strength: a step does not have the same effect on both.
                match self.settings.engine {
                    Engine::DeepFilter => self.settings.noise_atten_db = step_to_db(step),
                    Engine::Nvidia => {
                        self.settings.nvidia_intensity = step_to_ratio(step);
                        if let Some(e) = &self.external {
                            e.set_intensity(self.settings.nvidia_intensity);
                        }
                    }
                }
                self.push_control();
                self.refresh();
            }
            UiAction::StepReleased => self.settings.save(),
            UiAction::InstallModule => self.run_module(true),
            UiAction::UninstallModule => self.run_module(false),
            UiAction::DismissOnboarding => self.update(|s| s.onboarding_dismissed = true),
            UiAction::Beeps(on) => self.update(|s| s.beeps = on),
            UiAction::StartMuted(on) => self.update(|s| s.start_muted = on),
            UiAction::Autostart(on) => {
                autostart::set(on);
                self.refresh();
            }
            UiAction::AutoUpdate(on) => self.update(|s| s.auto_update = on),
            UiAction::BadgeStyle(i) => self.update(|s| {
                s.badge_style = BadgeStyle::ALL[i.min(4)];
                s.badge_position = s.badge_style.fit(s.badge_position);
            }),
            UiAction::BadgePosition(i) => self.update(|s| s.badge_position = s.badge_style.fit(Position::ALL[i.min(5)])),
            UiAction::BadgeLive(on) => self.update(|s| s.badge_live = on),
            UiAction::SetTheme(i) => {
                self.settings.theme = ThemeChoice::ALL[i.min(2)];
                self.settings.save();
                self.apply_theme();
                self.refresh();
            }
            UiAction::OpenGithub => open_url(GITHUB),
            UiAction::SetLanguage(i) => {
                self.settings.language = if i == 0 { Language::French } else { Language::English };
                self.settings.save();
                self.apply_language();
                self.refresh();
            }
            UiAction::InstallUpdate => self.install_update(),
            UiAction::OpenLog => open_url(&crate::settings::folder().join("micgarde.log").to_string_lossy()),
            UiAction::Minimize => {
                if let Some(ui) = self.ui.upgrade() {
                    ui.window().set_minimized(true);
                }
            }
            UiAction::DownloadNvidia => open_url(NVIDIA_DOWNLOAD),
            UiAction::SelectEngine(i) => {
                match self.engine_rows.get(i).cloned() {
                    Some(EngineChoice::Nvidia) => self.settings.engine = Engine::Nvidia,
                    Some(EngineChoice::Local(name)) => {
                        self.settings.engine = Engine::DeepFilter;
                        self.settings.model = name;
                    }
                    None => return,
                }
                self.settings.save();
                self.model_error = None;
                self.external = None; // a new choice restarts the engine (or retries after a failure)
                self.reconcile_engine();
                self.push_control();
                self.refresh();
            }
            UiAction::RemoveEngine(i) => {
                let Some(EngineChoice::Local(name)) = self.engine_rows.get(i).cloned() else { return };
                if self.model_busy.is_some() || !micgarde_shared::is_valid_model_file(&name) {
                    return;
                }
                if self.settings.model == name {
                    // back to the built-in model first: the module drops the file before it goes
                    self.settings.model = String::new();
                    self.settings.save();
                    self.push_control();
                }
                self.start_model_job(String::new(), move || models::remove(&name).map(|()| None));
            }
            UiAction::DownloadModel(i) => {
                let Some(entry) = models::CATALOG.get(i) else { return };
                if self.model_busy.is_none() {
                    self.start_model_job(entry.file.to_string(), move || models::download(entry).map(|()| Some(entry.file.to_string())));
                }
            }
            UiAction::AddModelFile => {
                if self.model_busy.is_some() {
                    return;
                }
                let owner = self.ui.upgrade().and_then(|ui| crate::window_focus::hwnd_of(ui.window())).map_or(0, |h| h.0 as isize);
                let lang = self.settings.language;
                self.start_model_job(String::new(), move || match models::pick_file(owner, lang) {
                    Some(path) => models::add_file(&path).map(Some),
                    None => Ok(None), // cancelled
                });
            }
        }
    }

    /// Runs a model download / add / removal off the UI thread (it shows a UAC prompt).
    fn start_model_job(&mut self, busy: String, job: impl FnOnce() -> Result<Option<String>, String> + Send + 'static) {
        self.model_busy = Some(busy);
        self.model_error = None;
        self.refresh();
        std::thread::spawn(move || post(Event::ModelDone(job())));
    }

    /// Engines page rows: built-in models, NVIDIA, then the added model files.
    fn engine_list(&self, installed: &[String]) -> Vec<(EngineChoice, crate::EngineRow)> {
        let lang = self.settings.language;
        let row = |name: String, help: String, locked: bool, enabled: bool| crate::EngineRow { name: name.into(), help: help.into(), locked, enabled };
        let nvidia_help = match self.nvidia_state() {
            0 => tr(lang, "NVIDIA Broadcast quality · on the RTX graphics card"),
            1 => tr(lang, "Requires an NVIDIA RTX card"),
            _ => tr(lang, "NVIDIA engine to install (free)"),
        };
        let mut rows = vec![
            (EngineChoice::Local(String::new()), row("RNNoise".into(), tr(lang, "Built-in · on the CPU").into(), true, true)),
            (EngineChoice::Nvidia, row("NVIDIA RTX".into(), nvidia_help.into(), true, self.nvidia_state() == 0)),
        ];
        for file in installed {
            let kind = if models::is_rnnoise(file) { "RNNoise" } else { "DeepFilterNet" };
            rows.push((EngineChoice::Local(file.clone()), row(models::display_name(file, lang), format!("{} · {kind}", tr(lang, "Added")), false, true)));
        }
        rows
    }

    /// Name of the engine in use, for the status card and Settings.
    fn engine_name(&self) -> String {
        match (self.settings.engine, self.settings.model.as_str()) {
            (Engine::Nvidia, _) => "NVIDIA RTX".into(),
            (_, micgarde_shared::MODEL_DEFAULT | micgarde_shared::MODEL_RNNOISE) => "RNNoise".into(),
            (_, file) => models::display_name(file, self.settings.language),
        }
    }

    /// Starts or stops the NVIDIA engine according to the user's choice and the module state.
    fn reconcile_engine(&mut self) {
        let (module, _) = self.module_state();
        let in_use = self.apo_active || self.last_stream.is_some_and(|t| t.elapsed() < ENGINE_IDLE);
        // Not tied to the on/off switch: reloading the model takes seconds, so switching
        // reduction back on must find the engine ready (the module bypasses it while off).
        let wanted = self.settings.engine == Engine::Nvidia
            && in_use
            && matches!(module, Module::Ready | Module::Active);
        if wanted && self.external.is_none() {
            self.external = Some(ExternalEngine::start(self.settings.nvidia_intensity));
        } else if !wanted && self.external.is_some() {
            self.external = None;
        }
        if self.external.is_none() {
            if let Some(view) = &self.control {
                view.get().engine.store(micgarde_shared::ENGINE_DEEPFILTER, Relaxed);
            }
        }
    }

    /// 0 available, 1 no NVIDIA RTX card, 2 NVIDIA package to install.
    fn nvidia_state(&self) -> i32 {
        match afx::availability(self.nvidia_gpu) {
            Ok(()) => 0,
            Err(Unavailable::NoNvidiaGpu) => 1,
            Err(_) => 2,
        }
    }

    /// Applies the theme choice (Windows' app mode for "System"); instant, no restart.
    fn apply_theme(&mut self) {
        if let Some(tray) = &mut self.tray {
            tray.set_light_taskbar(theme::taskbar_is_light());
        }
        if let Some(ui) = self.ui.upgrade() {
            let dark = theme::is_dark(self.settings.theme);
            ui.global::<Theme>().set_dark(dark);
            theme::set_menus_dark(dark);
            ui.set_theme_choice(ThemeChoice::ALL.iter().position(|t| *t == self.settings.theme).unwrap_or(0) as i32);
        }
    }

    /// Applies the UI language everywhere (window, notification menu, badge); no restart.
    fn apply_language(&mut self) {
        let lang = self.settings.language;
        if let Err(e) = slint::select_bundled_translation(if lang == Language::French { "fr" } else { "" }) {
            log(&format!("Language: {e:?}"));
        }
        if let Some(tray) = &mut self.tray {
            tray.set_language(lang);
        }
        if let Some(o) = &self.overlay {
            o.invalidate();
        }
    }

    fn update(&mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.settings.save();
        self.refresh();
    }

    // ---------------------------------------------------------------- mic

    fn effective_muted(&self) -> bool {
        self.want_muted && !self.ptt_held
    }

    fn toggle(&mut self) {
        self.want_muted = !self.want_muted;
        self.apply_from_user();
    }

    fn ptt_press(&mut self) {
        if self.ptt_held {
            return;
        }
        self.ptt_held = true;
        self.ptt_timer.start(TimerMode::Repeated, Duration::from_millis(200), || post(Event::PttWatchdog));
        self.apply_from_user();
    }

    fn ptt_release(&mut self) {
        if !self.ptt_held {
            return;
        }
        self.ptt_held = false;
        self.ptt_timer.stop();
        self.apply_from_user();
    }

    fn apply_from_user(&mut self) {
        let before = self.audio.muted();
        self.ensure_attached_and_apply();
        let after = self.audio.muted();
        if let (Some(after), true) = (after, self.settings.beeps) {
            if Some(after) != before {
                beep::play(after);
            }
        }
    }

    fn attach_configured(&mut self) -> bool {
        let Some(id) = self.settings.device_id.clone().or_else(|| self.audio.default_capture_id()) else { return false };
        if !self.audio.attach(&id) {
            return false;
        }
        if self.settings.device_id.as_deref() != Some(&id) || self.settings.device_name != self.audio.device_name {
            self.settings.device_id = Some(id);
            self.settings.device_name = self.audio.device_name.clone();
            self.settings.save();
        }
        true
    }

    fn ensure_attached_and_apply(&mut self) {
        if self.audio.is_attached() || self.attach_configured() {
            let target = self.effective_muted();
            self.audio.set_muted(target);
        }
        self.refresh();
    }

    fn sync_from_device(&mut self) {
        if !self.audio.is_attached() {
            return self.ensure_attached_and_apply();
        }
        if let (Some(muted), false) = (self.audio.muted(), self.ptt_held) {
            self.want_muted = muted;
        }
        self.refresh();
    }

    fn devices_changed(&mut self) {
        if self.audio.is_attached() && !self.audio.is_device_active() {
            self.audio.detach();
        }
        self.refresh_devices();
        if self.audio.is_attached() { self.refresh() } else { self.ensure_attached_and_apply() }
    }

    fn select_device(&mut self, id: &str) {
        if self.audio.device_id.as_deref() == Some(id) {
            return;
        }
        self.audio.detach();
        self.settings.device_id = Some(id.to_string());
        self.settings.device_name = None;
        self.settings.save();
        self.control = None;
        self.ensure_attached_and_apply();
    }

    fn refresh_devices(&mut self) {
        let list = self.audio.list(eCapture);
        if list != self.devices {
            self.device_model.set_vec(list.iter().map(|d| SharedString::from(d.name.as_str())).collect::<Vec<_>>());
            self.devices = list;
        }
    }

    // ---------------------------------------------------------------- raccourcis

    fn start_capture(&mut self, which: Capture) {
        self.capture = which;
        hook::start_capture();
        self.refresh();
    }

    /// Escape cancels, Backspace disables the shortcut; a key already used by
    /// the other shortcut is ignored.
    fn captured(&mut self, vk: u32, mods: u32) {
        let which = std::mem::replace(&mut self.capture, Capture::None);
        match (which, vk) {
            (_, VK_ESCAPE) | (Capture::None, _) => {}
            (Capture::Toggle, VK_BACK) => self.settings.toggle_key = 0,
            (Capture::Ptt, VK_BACK) => self.settings.ptt_key = 0,
            (Capture::Toggle, vk) if vk != self.settings.ptt_key => {
                self.settings.toggle_key = vk;
                self.settings.toggle_mods = mods;
            }
            (Capture::Ptt, vk) if vk != self.settings.toggle_key => self.settings.ptt_key = vk,
            _ => {}
        }
        self.ptt_release();
        hook::configure(self.settings.toggle_key, self.settings.toggle_mods, self.settings.ptt_key);
        self.settings.save();
        self.refresh();
    }

    // ---------------------------------------------------------------- noise reduction (module)

    fn set_noise(&mut self, on: bool) {
        self.settings.noise_enabled = on;
        self.settings.save();
        self.push_control();
        self.refresh();
    }

    /// The app's settings are authoritative: they are copied into the module's shared memory.
    fn push_control(&self) {
        if let Some(view) = &self.control {
            let c = view.get();
            c.enabled.store(self.settings.noise_enabled as u32, Relaxed);
            c.atten_db.store(self.settings.noise_atten_db.to_bits(), Relaxed);
            c.intensity.store(self.settings.nvidia_intensity.to_bits(), Relaxed);
            if c.model().as_deref() != Some(self.settings.model.as_str()) {
                c.set_model(&self.settings.model);
            }
        }
    }

    fn run_module(&mut self, install: bool) {
        if self.module_busy {
            return;
        }
        let device = self.settings.device_id.clone();
        let sid = apo_setup::current_user_sid();
        if install && (device.is_none() || sid.is_none()) {
            return;
        }
        self.module_busy = true;
        self.module_error = None;
        self.refresh();
        std::thread::spawn(move || {
            let result = match device {
                Some(id) if install => elevate::run(&["apo-install", &id, sid.as_deref().unwrap_or_default()]),
                _ => elevate::run(&["apo-uninstall"]),
            };
            post(Event::ModuleDone(result));
        });
    }

    fn module_state(&self) -> (Module, String) {
        if self.module_busy {
            return (Module::Installing, String::new());
        }
        if let Some(e) = &self.module_error {
            return (Module::Error, i18n::module_error(self.settings.language, e));
        }
        let installed = apo_setup::read_installed_endpoint();
        let current = self.settings.device_id.as_deref().and_then(|id| apo_setup::endpoint_key(id).ok());
        let owner = apo_setup::read_installed_owner();
        match (installed, current) {
            (None, _) => (Module::Absent, String::new()),
            (Some(_), _) if owner.is_some() && owner != self.user_sid => (Module::OtherUser, String::new()),
            (Some(i), Some(c)) if i == c && apo_setup::read_installed_protocol() < micgarde_shared::PROTOCOL => {
                (Module::Outdated, String::new())
            }
            (Some(i), Some(c)) if i == c => (if self.apo_active { Module::Active } else { Module::Ready }, String::new()),
            (Some(i), _) => {
                let name = self.devices.iter().find(|d| d.id.ends_with(&i)).map_or_else(|| i.clone(), |d| d.name.clone());
                (Module::OtherMic, name)
            }
        }
    }

    // ---------------------------------------------------------------- minuteries

    /// Daily update check, in the background.
    fn maybe_check_update(&mut self) {
        if !self.settings.check_updates || std::time::Instant::now() < self.next_update_check {
            return;
        }
        self.next_update_check = std::time::Instant::now() + UPDATE_INTERVAL;
        std::thread::spawn(|| post(Event::UpdateChecked(crate::update::check())));
    }

    fn install_update(&mut self) {
        let Some(release) = self.update.clone() else { return };
        if self.update_busy {
            return;
        }
        self.update_busy = true;
        self.update_error = None;
        self.refresh();
        std::thread::spawn(move || post(Event::UpdateStarted(crate::update::install(&release))));
    }

    /// Automatic updates: installs a found release once the user is not busy. Windows says
    /// so through the notification state (no full-screen game or app, no presentation), so
    /// the installer's UAC prompt never pops up over a game. A failure or a declined prompt
    /// is not retried before the next check.
    fn maybe_auto_install(&mut self) {
        if !self.settings.auto_update || self.update.is_none() || self.update_busy || self.update_error.is_some() {
            return;
        }
        // SAFETY: plain query, no side effect.
        let free = unsafe { windows::Win32::UI::Shell::SHQueryUserNotificationState() }
            .is_ok_and(|s| s == windows::Win32::UI::Shell::QUNS_ACCEPTS_NOTIFICATIONS);
        if free {
            log("Installing the update automatically");
            self.install_update();
        }
    }

    fn on_tick(&mut self) {
        self.maybe_check_update();
        self.maybe_auto_install();
        let blocked = hook::elevated_foreground();
        if blocked != self.blocked_by {
            if let Some(name) = &blocked {
                log(&format!("Shortcuts blocked by Windows while {name} is in front: it runs as administrator, MicGarde does not"));
            }
            self.blocked_by = blocked;
        }
        if self.control.is_none() {
            self.control = ControlView::open();
            self.push_control();
        }
        if let Some(view) = &self.control {
            let c = view.get();
            let beat = c.heartbeat.load(Relaxed);
            self.apo_active = beat != self.last_heartbeat;
            self.last_heartbeat = beat;
            if self.apo_active {
                self.last_stream = Some(std::time::Instant::now());
            }
            // The module may have been recreated (audio service restart) with its defaults.
            if c.is_enabled() != self.settings.noise_enabled
                || c.atten_db() != self.settings.noise_atten_db
                || c.model().as_deref() != Some(self.settings.model.as_str())
            {
                self.push_control();
            }
        } else {
            self.apo_active = false;
        }
        self.reconcile_engine();
        self.sync_from_device();
    }

    /// Window open: keeps MicGarde's own capture of the chosen mic running, so the "Your mic"
    /// meter moves even when no app uses the mic (raw stream, the audio module stays idle), or
    /// plays the mic back while the user listens. A stream that failed is not retried until
    /// the mic or the mode changes.
    fn sync_monitor(&mut self) {
        let wanted = match (self.audio.is_attached(), self.audio.device_id.as_deref()) {
            (true, Some(id)) => Some((id.to_string(), if self.listening { Mode::Listen } else { Mode::Meter })),
            _ => None,
        };
        let current = self.monitor.as_ref().map(|m| (m.device_id.clone(), m.mode));
        if wanted != current {
            self.monitor = None; // stops the previous stream before opening the next one
            self.monitor = wanted.map(|(id, mode)| Monitor::start(&id, mode));
        }
    }

    fn on_meter_tick(&mut self) {
        let Some(ui) = self.ui.upgrade() else { return };
        self.sync_monitor();
        let muted = self.audio.muted();
        let own = self.monitor.as_ref().filter(|m| !m.is_finished()).map(Monitor::take_peak);
        let (raw, clean) = match (&self.control, self.apo_active) {
            (Some(view), true) => {
                let (i, o) = view.get().take_peaks();
                (i, Some(o))
            }
            _ => (own.unwrap_or_else(|| self.audio.peak()), None),
        };
        ui.set_raw_level(meter_level(raw));
        ui.set_raw_db(if muted.is_none() { "—".into() } else { meter_db(raw).into() });
        ui.set_raw_off(muted.is_none());
        match (muted, clean) {
            (Some(true), _) => {
                ui.set_clean_level(0.0);
                ui.set_clean_db("".into());
                ui.set_clean_muted(true);
                ui.set_clean_off(true);
            }
            (Some(false), Some(o)) => {
                ui.set_clean_level(meter_level(o));
                ui.set_clean_db(meter_db(o).into());
                ui.set_clean_muted(false);
                ui.set_clean_off(false);
            }
            _ => {
                ui.set_clean_level(0.0);
                ui.set_clean_db("—".into());
                ui.set_clean_muted(false);
                ui.set_clean_off(true);
            }
        }
    }

    fn show_window(&mut self) {
        if let Some(ui) = self.ui.upgrade() {
            // First appearance of the session: bottom-right corner, next to the notification icon.
            // On a small screen the window gets shorter and its content scrolls.
            if !self.placed {
                self.placed = true;
                let theme = ui.global::<Theme>();
                let available = crate::window_focus::available_height().unwrap_or(theme.get_win_h());
                ui.set_available_height(available);
                crate::window_focus::place_bottom_right(ui.window(), theme.get_win_w(), theme.get_win_h().min(available));
            }
            let _ = ui.show();
            // show() does nothing on a window that is visible but behind others: bring it
            // to the foreground explicitly (also after creation, on the next turn).
            crate::window_focus::bring_to_front(ui.window());
            let weak = ui.as_weak();
            slint::Timer::single_shot(Duration::from_millis(60), move || {
                if let Some(ui) = weak.upgrade() {
                    crate::window_focus::bring_to_front(ui.window());
                }
            });
            self.window_state = None; // forces the window icon update
            self.refresh();
            self.meter_timer.start(TimerMode::Repeated, Duration::from_millis(33), || post(Event::MeterTick));
        }
    }

    // ---------------------------------------------------------------- affichage

    fn refresh(&mut self) {
        let muted = self.audio.muted();
        let state = match muted {
            Some(true) => MicState::Muted,
            Some(false) => MicState::Live,
            None => MicState::Missing,
        };
        let lang = self.settings.language;
        let name = self.audio.device_name.clone().or(self.settings.device_name.clone()).unwrap_or_else(|| tr(lang, "No mic").into());
        let toggle = key_name(self.settings.toggle_key, self.settings.toggle_mods, lang);

        if let Some(tray) = &mut self.tray {
            tray.set_update(self.update.as_ref().map(|r| r.version.as_str()));
            let label = match state {
                MicState::Live => tr(lang, "live"),
                MicState::Muted => tr(lang, "muted"),
                MicState::Missing => tr(lang, "not found"),
            };
            let key = if self.settings.toggle_key == 0 { String::new() } else { toggle.clone() };
            tray.update(state, &format!("MicGarde — {name}: {label}"), self.settings.noise_enabled, &key);
        }

        if let Some(o) = &self.overlay {
            let s = &self.settings;
            let show = s.badge_style != BadgeStyle::None && (state == MicState::Muted || (state == MicState::Live && s.badge_live));
            if show {
                let live = state == MicState::Live;
                let text = tr(lang, if live { "LIVE" } else { "MUTED" });
                o.show(Badge { style: s.badge_style, position: s.badge_style.fit(s.badge_position), live, text });
            } else {
                o.hide();
            }
        }

        let Some(ui) = self.ui.upgrade() else { return };
        if !ui.window().is_visible() {
            return; // window closed: nothing to redraw
        }
        if self.window_state != Some(state) {
            ui.set_app_icon(state_image(state));
            self.window_state = Some(state);
        }
        ui.set_mic_state(match state {
            MicState::Live => 0,
            MicState::Muted => 1,
            MicState::Missing => 2,
        });
        let index = self.devices.iter().position(|d| Some(&d.id) == self.settings.device_id.as_ref()).map_or(-1, |i| i as i32);
        ui.set_device_index(index);
        ui.set_device_label(name.into());
        ui.set_device_unplugged(state == MicState::Missing && self.settings.device_id.is_some());
        let keys = |vk: u32, text: String| -> ModelRc<SharedString> {
            let parts: Vec<SharedString> = if vk == 0 { Vec::new() } else { text.split('+').map(SharedString::from).collect() };
            ModelRc::new(VecModel::from(parts))
        };
        ui.set_toggle_keys(keys(self.settings.toggle_key, toggle));
        ui.set_ptt_keys(keys(self.settings.ptt_key, key_name(self.settings.ptt_key, 0, lang)));
        ui.set_capturing(match self.capture {
            Capture::None => 0,
            Capture::Toggle => 1,
            Capture::Ptt => 2,
        });

        let step = match self.settings.engine {
            Engine::DeepFilter => db_to_step(self.settings.noise_atten_db),
            Engine::Nvidia => ratio_to_step(self.settings.nvidia_intensity),
        };
        let engine = self.settings.engine;
        ui.set_noise_on(self.settings.noise_enabled);
        ui.set_listening(self.listening);
        ui.set_step(step);
        ui.set_engine(if engine == Engine::Nvidia { 1 } else { 0 });
        ui.set_nvidia_state(self.nvidia_state());
        // Engines page and catalog; a removed model file falls back to the built-in one.
        let installed = models::installed();
        // "rnnoise" (older name of the built-in model) or a removed file: built-in RNNoise
        if !self.settings.model.is_empty() && (self.settings.model == micgarde_shared::MODEL_RNNOISE || !installed.contains(&self.settings.model)) && self.model_busy.is_none() {
            self.settings.model = String::new();
            self.settings.save();
            self.push_control();
        }
        let list = self.engine_list(&installed);
        let current = if engine == Engine::Nvidia { EngineChoice::Nvidia } else { EngineChoice::Local(self.settings.model.clone()) };
        ui.set_engine_index(list.iter().position(|(c, _)| *c == current).map_or(0, |i| i as i32));
        ui.set_engines(ModelRc::new(VecModel::from(list.iter().map(|(_, r)| r.clone()).collect::<Vec<_>>())));
        self.engine_rows = list.into_iter().map(|(c, _)| c).collect();
        ui.set_engine_name(self.engine_name().into());
        let catalog: Vec<crate::CatalogRow> = models::CATALOG
            .iter()
            .map(|c| crate::CatalogRow {
                name: tr(lang, c.name).into(),
                help: tr(lang, c.about).into(),
                state: if self.model_busy.as_deref() == Some(c.file) { 1 } else if installed.iter().any(|f| f == c.file) { 2 } else { 0 },
            })
            .collect();
        ui.set_catalog(ModelRc::new(VecModel::from(catalog)));
        ui.set_model_busy(self.model_busy.is_some());
        ui.set_model_error(self.model_error.clone().unwrap_or_default().into());
        let failed = self.control.as_ref().is_some_and(|v| {
            let c = v.get();
            let gen = c.model_gen.load(Relaxed);
            gen != 0 && c.model_failed.load(Relaxed) == gen
        });
        ui.set_model_failed(failed && engine == Engine::DeepFilter);
        // 0 DeepFilterNet, 1 starting, 2 idle, 3 loading, 4 running, 5 waiting, 6 error, 7 not found
        let status = match (&self.external, engine) {
            (_, Engine::DeepFilter) => 0,
            (None, Engine::Nvidia) if self.apo_active => 1,
            (None, Engine::Nvidia) => 2,
            (Some(e), Engine::Nvidia) => match e.status() {
                EngineStatus::Starting => 3,
                EngineStatus::Running => 4,
                EngineStatus::Waiting => 5,
                EngineStatus::Failed(Unavailable::Failed(why)) => {
                    ui.set_engine_error(why.into());
                    6
                }
                EngineStatus::Failed(_) => 7,
            },
        };
        ui.set_engine_status_kind(status);
        let (module, detail) = self.module_state();
        ui.set_module_state(module as i32);
        ui.set_module_detail(detail.into());
        // tech line: 0 off, 1 ready, 2 active DeepFilterNet, 3 active NVIDIA, 4 unsupported rate, 5 no mic
        let tech = match (module, &self.control) {
            _ if !self.settings.noise_enabled => 0,
            _ if state == MicState::Missing => 5,
            (Module::Active, Some(view)) => {
                let c = view.get();
                ui.set_tech_cpu((c.load() * 100.0).round().max(1.0) as i32);
                ui.set_tech_rate((c.sample_rate.load(Relaxed) / 1000) as i32);
                // the module converts any common rate to 48 kHz; only exotic rates stay unprocessed
                match (c.sample_rate.load(Relaxed), c.active_engine.load(Relaxed)) {
                    (8_000..=384_000, micgarde_shared::ENGINE_EXTERNAL) => 3,
                    (8_000..=384_000, _) => 2,
                    _ => 4,
                }
            }
            _ => 1,
        };
        ui.set_tech_kind(tech);
        ui.set_onboarding_dismissed(self.settings.onboarding_dismissed);

        let s = &self.settings;
        ui.set_beeps(s.beeps);
        ui.set_start_muted(s.start_muted);
        ui.set_autostart(autostart::is_enabled());
        ui.set_auto_update(s.auto_update);
        ui.set_badge_style(BadgeStyle::ALL.iter().position(|b| *b == s.badge_style).unwrap_or(1) as i32);
        ui.set_badge_position(Position::ALL.iter().position(|p| *p == s.badge_position).unwrap_or(2) as i32);
        ui.set_badge_live(s.badge_live);
        ui.set_language(if s.language == Language::French { 0 } else { 1 });
        ui.set_update_version(self.update.as_ref().map_or_else(SharedString::new, |r| r.version.as_str().into()));
        ui.set_update_busy(self.update_busy);
        ui.set_update_error(self.update_error.clone().unwrap_or_default().into());
    }
}
