//! User settings, as JSON in %APPDATA%\MicGarde\settings.json (atomic write).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// On-screen badge position (order = the picker's 3 columns × 2 rows grid).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Position {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl Position {
    pub const ALL: [Position; 6] =
        [Position::TopLeft, Position::TopCenter, Position::TopRight, Position::BottomLeft, Position::BottomCenter, Position::BottomRight];

    pub fn is_top(self) -> bool {
        matches!(self, Position::TopLeft | Position::TopCenter | Position::TopRight)
    }
}

/// Noise reduction engine (order = list in the Settings › Engine sub-view).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum Engine {
    /// DeepFilterNet3 on the CPU, inside the audio module: works on every PC.
    #[default]
    DeepFilter,
    /// NVIDIA Audio Effects on an RTX card (NVIDIA Broadcast quality).
    Nvidia,
}

/// Window theme (order = the Appearance › Theme segmented control).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum ThemeChoice {
    #[default]
    Dark,
    Light,
    /// Follows Windows' "app mode" (AppsUseLightTheme), live.
    System,
}

impl ThemeChoice {
    pub const ALL: [ThemeChoice; 3] = [ThemeChoice::Dark, ThemeChoice::Light, ThemeChoice::System];
}

/// UI language (order = the Appearance › Language segmented control).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Language {
    French,
    English,
}

impl Default for Language {
    /// Windows' display language: French for fr-*, English otherwise.
    fn default() -> Self {
        let mut buffer = [0u16; 85];
        // SAFETY: local buffer with its length; returns the number of characters written.
        let len = unsafe { windows::Win32::Globalization::GetUserDefaultLocaleName(&mut buffer) };
        let name = String::from_utf16_lossy(&buffer[..(len.max(1) as usize - 1)]);
        if name.to_ascii_lowercase().starts_with("fr") { Language::French } else { Language::English }
    }
}

/// "Mic muted" badge style (order = list in the Settings › Badge sub-view).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum BadgeStyle {
    None,
    Label,
    Icon,
    Bar,
    Frame,
}

impl BadgeStyle {
    pub const ALL: [BadgeStyle; 5] = [BadgeStyle::None, BadgeStyle::Label, BadgeStyle::Icon, BadgeStyle::Bar, BadgeStyle::Frame];

    /// Brings a position back to one that is valid for this style: the bar only exists at the top
    /// or bottom (center), the frame's icon only goes in a corner.
    pub fn fit(self, p: Position) -> Position {
        match self {
            BadgeStyle::Bar => if p.is_top() { Position::TopCenter } else { Position::BottomCenter },
            BadgeStyle::Frame => match p {
                Position::TopCenter => Position::TopRight,
                Position::BottomCenter => Position::BottomRight,
                other => other,
            },
            _ => p,
        }
    }
}

/// Toggle shortcut modifiers (mask: 1 Ctrl, 2 Alt, 4 Shift, 8 Win).
pub const MOD_CTRL: u32 = 1;
pub const MOD_ALT: u32 = 2;
pub const MOD_SHIFT: u32 = 4;
pub const MOD_WIN: u32 = 8;

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(default)]
pub struct Settings {
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub toggle_key: u32,
    pub toggle_mods: u32,
    /// 0 = push-to-talk disabled.
    pub ptt_key: u32,
    pub beeps: bool,
    pub badge_style: BadgeStyle,
    pub badge_position: Position,
    /// Green "LIVE" badge while the mic is open.
    pub badge_live: bool,
    pub start_muted: bool,
    pub noise_enabled: bool,
    /// DeepFilterNet: attenuation limit in dB; 100 = unlimited.
    pub noise_atten_db: f32,
    /// NVIDIA: intensity 0…1 (1 = NVIDIA Broadcast's default setting).
    pub nvidia_intensity: f32,
    /// "Later" on the invitation to install noise reduction.
    pub onboarding_dismissed: bool,
    pub engine: Engine,
    pub theme: ThemeChoice,
    /// Defaults to Windows' language on first run, then saved.
    pub language: Language,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            device_id: None,
            device_name: None,
            toggle_key: 0x71, // F2
            toggle_mods: 0,
            ptt_key: 0x72, // F3
            beeps: true,
            badge_style: BadgeStyle::Label,
            badge_position: Position::TopRight,
            badge_live: false,
            start_muted: true,
            noise_enabled: true,
            noise_atten_db: micgarde_shared::DEFAULT_ATTEN_DB,
            nvidia_intensity: 1.0,
            onboarding_dismissed: false,
            engine: Engine::DeepFilter,
            theme: ThemeChoice::Dark,
            language: Language::default(),
        }
    }
}

pub fn folder() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("MicGarde")
}

fn file() -> PathBuf {
    folder().join("settings.json")
}

impl Settings {
    /// Also returns `true` on first run (no file).
    pub fn load() -> (Settings, bool) {
        match std::fs::read_to_string(file()) {
            Ok(text) => {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                let settings = if value.get("DeviceId").is_some() {
                    log("Settings from the old (C#) version imported");
                    Settings::from_legacy(&value)
                } else {
                    let badge_off = Settings::legacy_badge_off(&value);
                    let mut settings: Settings = serde_json::from_value(value).unwrap_or_else(|e| {
                        log(&format!("Unreadable settings, using defaults: {e}"));
                        Settings::default()
                    });
                    if badge_off {
                        log("Old \"badge off\" setting migrated to the None style");
                        settings.badge_style = BadgeStyle::None;
                    }
                    settings
                };
                (settings, false)
            }
            Err(_) => (Settings::default(), true),
        }
    }

    /// Older versions stored the badge as an on / off flag: off becomes the None style.
    fn legacy_badge_off(v: &serde_json::Value) -> bool {
        v.get("badge_style").is_none()
            && ["badge", "badge_enabled", "show_badge", "overlay"].iter().any(|k| v.get(*k).and_then(|x| x.as_bool()) == Some(false))
    }

    /// Imports the C# prototype's settings (same key and modifier codes,
    /// badge corner stored as an integer 0…3 in the same order).
    fn from_legacy(v: &serde_json::Value) -> Settings {
        let d = Settings::default();
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
        let num = |k: &str, def: u32| v.get(k).and_then(|x| x.as_u64()).map_or(def, |n| n as u32);
        let flag = |k: &str, def: bool| v.get(k).and_then(|x| x.as_bool()).unwrap_or(def);
        Settings {
            device_id: text("DeviceId"),
            device_name: text("DeviceName"),
            toggle_key: num("ToggleKey", d.toggle_key),
            toggle_mods: num("ToggleMods", d.toggle_mods),
            ptt_key: num("PttKey", d.ptt_key),
            beeps: flag("Beeps", d.beeps),
            badge_style: if flag("Overlay", true) { BadgeStyle::Label } else { BadgeStyle::None },
            badge_position: [Position::TopLeft, Position::TopRight, Position::BottomLeft, Position::BottomRight]
                .get(num("OverlayCorner", 1) as usize)
                .copied()
                .unwrap_or(d.badge_position),
            start_muted: flag("StartMuted", d.start_muted),
            ..d
        }
    }

    pub fn save(&self) {
        let result = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(folder())?;
            let tmp = file().with_extension("json.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
            std::fs::rename(tmp, file())
        })();
        if let Err(e) = result {
            log(&format!("Could not save settings: {e}"));
        }
    }
}

/// Readable name of a key (Windows virtual key code), in the UI language.
pub fn key_name(vk: u32, mods: u32, lang: Language) -> String {
    use crate::i18n::tr;
    if vk == 0 {
        return "—".into();
    }
    let mut parts: Vec<String> = Vec::new();
    for (bit, name) in [(MOD_CTRL, "CTRL"), (MOD_ALT, "ALT"), (MOD_SHIFT, "SHIFT"), (MOD_WIN, "WIN")] {
        if mods & bit != 0 {
            parts.push(tr(lang, name).into());
        }
    }
    let key = match vk {
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from).unwrap_or_default(),
        0x60..=0x69 => format!("NUM{}", vk - 0x60),
        0x20 => tr(lang, "SPACE").into(),
        0x09 => "TAB".into(),
        0x14 => tr(lang, "CAPS LOCK").into(),
        0x13 => "PAUSE".into(),
        0x91 => tr(lang, "SCROLL LOCK").into(),
        0x2D => tr(lang, "INS").into(),
        0x24 => tr(lang, "HOME").into(),
        0x23 => tr(lang, "END").into(),
        0x21 => tr(lang, "PG UP").into(),
        0x22 => tr(lang, "PG DN").into(),
        0x05 => tr(lang, "MOUSE 4").into(),
        0x06 => tr(lang, "MOUSE 5").into(),
        0x04 => tr(lang, "MIDDLE CLICK").into(),
        0xC0 => "²".into(),
        _ => format!("{} {vk:#04X}", tr(lang, "KEY")),
    };
    parts.push(key);
    parts.join("+")
}

/// Application log (%APPDATA%\MicGarde\micgarde.log), capped at 512 KB.
pub fn log(message: &str) {
    use std::io::Write;
    let path = folder().join("micgarde.log");
    let _ = std::fs::create_dir_all(folder());
    if std::fs::metadata(&path).map(|m| m.len() > 512 * 1024).unwrap_or(false) {
        let _ = std::fs::remove_file(&path);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "[{now}] {message}");
    }
}
