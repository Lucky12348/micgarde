//! `MicGarde.exe ui-snapshot <folder>`: renders the window in every reference state of the
//! mockup (both themes, both languages) to PNG files, without touching the real mic or
//! settings. Used to compare the UI with micgarde-maquette-v2.html and to check scaling
//! (run with the SLINT_SCALE_FACTOR environment variable set to 1.25 or 1.5).

use std::path::Path;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::{Gallery, MainWindow, Theme};

type Setup = fn(&MainWindow);

fn strings(items: &[&str]) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.iter().map(|s| SharedString::from(*s)).collect::<Vec<_>>()))
}

/// Common baseline: live mic, module active, RNNoise at 24 dB.
fn base(ui: &MainWindow) {
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    ui.set_devices(strings(&["Microphone (3- USB MICROPHONE)", "Headset for communication (Arctis 7 Chat)", "Microphone array (Realtek(R) Audio)"]));
    ui.set_device_index(0);
    ui.set_device_label("Microphone (3- USB MICROPHONE)".into());
    ui.set_toggle_keys(strings(&["CTRL", "F2"]));
    ui.set_ptt_keys(strings(&["F3"]));
    ui.set_mic_state(0);
    ui.set_raw_level(0.62);
    ui.set_clean_level(0.45);
    ui.set_raw_db("−12 dB".into());
    ui.set_clean_db("−18 dB".into());
    ui.set_noise_on(true);
    ui.set_step(3);
    ui.set_module_state(3);
    ui.set_tech_kind(2);
    ui.set_tech_cpu(2);
    ui.set_tech_rate(48);
    ui.set_beeps(true);
    ui.set_autostart(true);
    ui.set_badge_style(1);
    ui.set_badge_position(2);
    ui.set_engine_name("RNNoise".into());
    let row = |name: &str, help: &str, locked: bool| crate::EngineRow { name: name.into(), help: help.into(), locked, enabled: true };
    ui.set_engines(slint::ModelRc::new(slint::VecModel::from(vec![
        row("RNNoise", "Built-in · on the CPU", true),
        row("NVIDIA RTX", "NVIDIA engine to install (free)", true),
        row("RNNoise · voice", "Added · RNNoise", false),
    ])));
    let item = |name: &str, help: &str, state: i32| crate::CatalogRow { name: name.into(), help: help.into(), state };
    ui.set_catalog(slint::ModelRc::new(slint::VecModel::from(vec![
        item("DeepFilterNet 3", "Rikorose · MIT / Apache · 8 MB", 0),
        item("DeepFilterNet 3 · low latency", "Rikorose · MIT / Apache · 35 MB", 0),
        item("RNNoise · voice", "GregorR · public domain · 0.3 MB", 2),
        item("RNNoise · speech", "GregorR · public domain · 0.3 MB", 1),
        item("RNNoise · voice, any noise", "GregorR · public domain · 0.3 MB", 0),
    ])));
}

const SCENES: &[(&str, Setup)] = &[
    ("1-live", |_| {}),
    ("2-muted", |ui| {
        ui.set_mic_state(1);
        ui.set_clean_off(true);
        ui.set_clean_level(0.0);
        ui.set_clean_muted(true);
    }),
    ("3-onboarding", |ui| {
        ui.set_module_state(0);
        ui.set_clean_off(true);
        ui.set_clean_level(0.0);
        ui.set_clean_db("—".into());
    }),
    ("4-not-found", |ui| {
        ui.set_mic_state(2);
        ui.set_raw_off(true);
        ui.set_clean_off(true);
        ui.set_raw_level(0.0);
        ui.set_clean_level(0.0);
        ui.set_raw_db("—".into());
        ui.set_clean_db("—".into());
        ui.set_device_unplugged(true);
        ui.set_tech_kind(5);
    }),
    ("6b-installing", |ui| ui.set_module_state(1)),
    ("6g-other-account", |ui| ui.set_module_state(7)),
    ("7-update", |ui| ui.set_update_version("0.3.3".into())),
    ("7-small-screen", |ui| ui.set_available_height(582.0)),
    ("6c-ready", |ui| {
        ui.set_module_state(2);
        ui.set_tech_kind(1);
    }),
    ("6e-other-mic", |ui| {
        ui.set_module_state(4);
        ui.set_module_detail("Headset (Arctis 7 Chat)".into());
    }),
    ("6f-error", |ui| {
        ui.set_module_state(5);
        ui.set_module_detail("permission denied".into());
    }),
    ("5-settings", |ui| ui.set_tab(1)),
    ("5-settings-capture", |ui| {
        ui.set_tab(1);
        ui.set_capturing(2);
    }),
    ("5b-badge", |ui| ui.set_tab(2)),
    ("5c-badge-none", |ui| {
        ui.set_tab(2);
        ui.set_badge_style(0);
    }),
    ("5x-engine", |ui| {
        ui.set_tab(3);
        ui.set_nvidia_state(2);
    }),
    ("5y-catalog", |ui| {
        ui.set_tab(4);
        ui.set_model_busy(true);
    }),
];

fn write_png(path: &Path, buffer: &slint::SharedPixelBuffer<slint::Rgba8Pixel>) -> Result<(), String> {
    write_rgba(path, buffer.width(), buffer.height(), buffer.as_bytes())
}

fn write_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(rgba).map_err(|e| e.to_string())
}

/// Notification icons (16 px, and 64 px to inspect) for dark and light taskbars, and the
/// on-screen badge in every style, muted and live, in both languages.
fn icons_and_badges(dir: &Path) -> Result<(), String> {
    use crate::icon::{render_for, MicState};
    use crate::overlay::{preview, Badge, Overlay};
    use crate::settings::{BadgeStyle, Position};
    for light in [false, true] {
        for (state, name) in [(MicState::Live, "live"), (MicState::Muted, "muted"), (MicState::Missing, "missing")] {
            for size in [16, 64] {
                let file = dir.join(format!("tray-{name}-{}-{size}.png", if light { "light" } else { "dark" }));
                write_rgba(&file, size, size, &render_for(size, state, light))?;
            }
        }
    }
    let _overlay = Overlay::new(|_| {}); // loads the badge font into GDI
    let cases = [
        (BadgeStyle::Label, Position::TopRight, "label"),
        (BadgeStyle::Label, Position::TopCenter, "label-top-center"),
        (BadgeStyle::Icon, Position::TopRight, "icon"),
        (BadgeStyle::Bar, Position::TopCenter, "bar-top"),
        (BadgeStyle::Bar, Position::BottomCenter, "bar-bottom"),
        (BadgeStyle::Frame, Position::TopRight, "frame"),
    ];
    for (style, position, name) in cases {
        for (live, text, suffix) in [(false, "MICRO COUP\u{c9}", "muted-fr"), (false, "MUTED", "muted-en"), (true, "EN DIRECT", "live-fr"), (true, "LIVE", "live-en")] {
            let (w, h, x, y, rgba) = preview(Badge { style, position, live, text });
            let file = dir.join(format!("badge-{name}-{suffix}.png"));
            write_rgba(&file, w, h, &rgba)?;
            println!("{} at {x},{y}", file.display());
        }
    }
    Ok(())
}

pub fn run(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    icons_and_badges(dir)?;
    for (lang, suffix) in [("fr", "fr"), ("", "en")] {
    for dark in [true, false] {
        let gallery = Gallery::new().map_err(|e| e.to_string())?;
        gallery.global::<Theme>().set_dark(dark);
        gallery.window().set_position(slint::PhysicalPosition::new(-20_000, -20_000));
        gallery.show().map_err(|e| e.to_string())?;
        let shot = gallery.window().take_snapshot().map_err(|e| e.to_string())?;
        let _ = gallery.hide();
        let file = dir.join(format!("components-{}-{suffix}.png", if dark { "dark" } else { "light" }));
        write_png(&file, &shot)?;
        println!("{}", file.display());

        for (name, setup) in SCENES {
            let ui = MainWindow::new().map_err(|e| e.to_string())?;
            ui.global::<Theme>().set_dark(dark);
            slint::select_bundled_translation(lang).map_err(|e| format!("{e:?}"))?;
            ui.set_language(if lang == "fr" { 0 } else { 1 });
            base(&ui);
            setup(&ui);
            // Off screen: the window must exist for the renderer, but never shows up.
            ui.window().set_position(slint::PhysicalPosition::new(-20_000, -20_000));
            ui.show().map_err(|e| e.to_string())?;
            let shot = ui.window().take_snapshot().map_err(|e| e.to_string())?;
            let _ = ui.hide();
            let file = dir.join(format!("{name}-{}-{suffix}.png", if dark { "dark" } else { "light" }));
            write_png(&file, &shot)?;
            println!("{}", file.display());
        }
    }
    }
    Ok(())
}
