//! Réglages utilisateur, en JSON dans %APPDATA%\MicGarde\settings.json (écriture atomique).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Position du badge à l'écran (ordre = grille 3 colonnes × 2 lignes du sélecteur).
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

    pub fn label(self) -> &'static str {
        match self {
            Position::TopLeft => "En haut à gauche",
            Position::TopCenter => "En haut au centre",
            Position::TopRight => "En haut à droite",
            Position::BottomLeft => "En bas à gauche",
            Position::BottomCenter => "En bas au centre",
            Position::BottomRight => "En bas à droite",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Position::TopLeft => "haut gauche",
            Position::TopCenter => "haut",
            Position::TopRight => "haut droite",
            Position::BottomLeft => "bas gauche",
            Position::BottomCenter => "bas",
            Position::BottomRight => "bas droite",
        }
    }
}

/// Moteur de réduction de bruit (ordre = liste de la sous-vue Réglages › Moteur).
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug, Default)]
pub enum Engine {
    /// DeepFilterNet3 sur le processeur, dans le module audio : fonctionne sur tous les PC.
    #[default]
    DeepFilter,
    /// NVIDIA Audio Effects sur une carte RTX (qualité NVIDIA Broadcast).
    Nvidia,
}

/// Style du badge « micro coupé » (ordre = liste de la sous-vue Réglages › Badge).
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

    pub fn label(self) -> &'static str {
        match self {
            BadgeStyle::None => "Désactivé",
            BadgeStyle::Label => "Étiquette",
            BadgeStyle::Icon => "Icône seule",
            BadgeStyle::Bar => "Barre",
            BadgeStyle::Frame => "Cadre",
        }
    }

    /// Ramène une position à une position valide pour ce style : la barre n'existe qu'en haut
    /// ou en bas (centre), l'icône du cadre ne se place que dans un coin.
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

/// Modificateurs du raccourci de bascule (masque : 1 Ctrl, 2 Alt, 4 Maj, 8 Win).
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
    /// 0 = push-to-talk désactivé.
    pub ptt_key: u32,
    pub beeps: bool,
    pub badge_style: BadgeStyle,
    pub badge_position: Position,
    /// Badge vert « EN DIRECT » quand le micro est ouvert.
    pub badge_live: bool,
    pub start_muted: bool,
    pub noise_enabled: bool,
    /// DeepFilterNet : limite d'atténuation en dB ; 100 = sans limite.
    pub noise_atten_db: f32,
    /// NVIDIA : intensité 0…1 (1 = réglage par défaut de NVIDIA Broadcast).
    pub nvidia_intensity: f32,
    /// « Plus tard » sur l'invitation à installer la réduction de bruit.
    pub onboarding_dismissed: bool,
    pub engine: Engine,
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
    /// Retourne aussi `true` si c'est le premier lancement (aucun fichier).
    pub fn load() -> (Settings, bool) {
        match std::fs::read_to_string(file()) {
            Ok(text) => {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
                let settings = if value.get("DeviceId").is_some() {
                    log("Réglages de l'ancienne version (C#) repris");
                    Settings::from_legacy(&value)
                } else {
                    serde_json::from_value(value).unwrap_or_else(|e| {
                        log(&format!("Réglages illisibles, valeurs par défaut : {e}"));
                        Settings::default()
                    })
                };
                (settings, false)
            }
            Err(_) => (Settings::default(), true),
        }
    }

    /// Reprise des réglages du prototype C# (mêmes codes de touches et de modificateurs,
    /// coin du badge stocké en entier 0…3 dans le même ordre).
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
            log(&format!("Sauvegarde des réglages impossible : {e}"));
        }
    }
}

/// Nom lisible d'une touche (code virtuel Windows).
pub fn key_name(vk: u32, mods: u32) -> String {
    if vk == 0 {
        return "—".into();
    }
    let mut parts: Vec<String> = Vec::new();
    for (bit, name) in [(MOD_CTRL, "CTRL"), (MOD_ALT, "ALT"), (MOD_SHIFT, "MAJ"), (MOD_WIN, "WIN")] {
        if mods & bit != 0 {
            parts.push(name.into());
        }
    }
    let key = match vk {
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(String::from).unwrap_or_default(),
        0x60..=0x69 => format!("NUM{}", vk - 0x60),
        0x20 => "ESPACE".into(),
        0x09 => "TAB".into(),
        0x14 => "VERR.MAJ".into(),
        0x13 => "PAUSE".into(),
        0x91 => "ARRÊT.DÉFIL".into(),
        0x2D => "INSER".into(),
        0x24 => "DÉBUT".into(),
        0x23 => "FIN".into(),
        0x21 => "PG.PRÉC".into(),
        0x22 => "PG.SUIV".into(),
        0x05 => "SOURIS 4".into(),
        0x06 => "SOURIS 5".into(),
        0x04 => "CLIC MOLETTE".into(),
        0xC0 => "²".into(),
        _ => format!("TOUCHE {vk:#04X}"),
    };
    parts.push(key);
    parts.join("+")
}

/// Journal de l'application (%APPDATA%\MicGarde\micgarde.log), limité à 512 Ko.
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
