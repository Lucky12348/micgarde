//! Constantes et structures partagées entre l'APO (chargé par audiodg.exe) et l'application.

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// CLSID COM de l'APO MicGarde.
pub const APO_CLSID: u128 = 0xA39C4BCE_1BCD_4E46_A3CB_DC4AE4483785;
pub const APO_CLSID_STR: &str = "{A39C4BCE-1BCD-4E46-A3CB-DC4AE4483785}";
pub const APO_NAME: &str = "MicGarde Noise Suppression";
pub const APO_COPYRIGHT: &str = "MicGarde contributors, MIT";

/// Version du protocole APO ↔ appli : l'appli propose de mettre à jour un module plus ancien.
pub const PROTOCOL: u32 = 3;

/// Ancien dossier de journal de l'APO (protocole ≤ 2), supprimé à l'installation.
pub const LEGACY_DATA_DIR: &str = r"C:\ProgramData\MicGarde";

/// Mémoire partagée de contrôle et événement « bloc audio disponible », créés par l'APO.
pub const CONTROL_NAME: &str = r"Global\MicGarde.Control.v2";
pub const AUDIO_EVENT_NAME: &str = r"Global\MicGarde.Audio.v2";
pub const CONTROL_MAGIC: u32 = u32::from_be_bytes(*b"MGC2");

/// Limite d'atténuation par défaut (dB) ; 100 = sans limite.
pub const DEFAULT_ATTEN_DB: f32 = 24.0;

/// Taille d'un bloc audio échangé (10 ms à 48 kHz) et nombre de blocs par anneau.
pub const FRAME: usize = 480;
pub const RING: usize = 16;
/// Retard (en blocs) entre l'envoi d'un bloc au moteur externe et sa restitution.
pub const EXTERNAL_LAG: u32 = 2;

/// Moteurs de réduction de bruit.
pub const ENGINE_DEEPFILTER: u32 = 0;
pub const ENGINE_EXTERNAL: u32 = 1;

/// Bloc de contrôle en mémoire partagée. Uniquement des atomiques : lisible et modifiable sans
/// verrou depuis le thread temps réel d'audiodg et depuis l'application.
///
/// - écrit par l'application : `enabled`, `atten_db`, `engine`, `external_beat`, `output`, `out_seq`
/// - écrit par l'APO : `heartbeat`, `sample_rate`, `in_peak`, `out_peak`, `load`, `input`,
///   `in_seq`, `active_engine`, `misses`
///
/// Échange audio : l'écrivain remplit le bloc `seq % RING` (Relaxed) puis publie `seq + 1`
/// (Release) ; le lecteur lit le compteur (Acquire) avant les échantillons.
#[repr(C)]
pub struct Control {
    pub magic: AtomicU32,
    pub enabled: AtomicU32,
    pub atten_db: AtomicU32,  // f32 (bits)
    pub heartbeat: AtomicU32, // incrémenté à chaque bloc traité
    pub sample_rate: AtomicU32,
    pub in_peak: AtomicU32,  // f32 >= 0 (bits) : l'ordre des bits suit l'ordre des valeurs
    pub out_peak: AtomicU32, // idem
    pub load: AtomicU32,     // f32 (bits) : temps de calcul / durée audio (DeepFilterNet)
    /// Moteur demandé par l'appli (ENGINE_*) ; l'APO ne l'utilise que si `external_beat` avance.
    pub engine: AtomicU32,
    pub external_beat: AtomicU32,
    /// Moteur réellement utilisé par l'APO (ENGINE_*).
    pub active_engine: AtomicU32,
    /// Blocs que le moteur externe n'a pas rendus à temps (remplacés par le son brut).
    pub misses: AtomicU32,
    /// Intensité pour le moteur externe (0…1, bits f32).
    pub intensity: AtomicU32,
    /// Instance d'APO (un flux micro) propriétaire du canal externe, et son battement : un seul
    /// flux à la fois envoie son audio à l'appli, les autres restent sur DeepFilterNet.
    pub owner: AtomicU32,
    pub owner_beat: AtomicU32,
    pub in_seq: AtomicU32,
    pub out_seq: AtomicU32,
    pub input: [[AtomicU32; FRAME]; RING],
    pub output: [[AtomicU32; FRAME]; RING],
}

impl Control {
    pub const SIZE: usize = std::mem::size_of::<Control>();

    /// Valeurs par défaut au premier mappage (mémoire initialement à zéro) : réduction active.
    pub fn init_if_new(&self) {
        if self.magic.compare_exchange(0, u32::MAX, Relaxed, Relaxed).is_ok() {
            self.enabled.store(1, Relaxed);
            self.atten_db.store(DEFAULT_ATTEN_DB.to_bits(), Relaxed);
            self.intensity.store(1.0f32.to_bits(), Relaxed);
            self.magic.store(CONTROL_MAGIC, Relaxed);
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Relaxed) != 0
    }

    /// Valeur bornée : la mémoire partagée est modifiable par d'autres processus.
    pub fn atten_db(&self) -> f32 {
        let v = f32::from_bits(self.atten_db.load(Relaxed));
        if v.is_finite() { v.clamp(0.0, 100.0) } else { DEFAULT_ATTEN_DB }
    }

    pub fn intensity(&self) -> f32 {
        let v = f32::from_bits(self.intensity.load(Relaxed));
        if v.is_finite() { v.clamp(0.0, 1.0) } else { 1.0 }
    }

    pub fn push_peaks(&self, input: f32, output: f32) {
        self.in_peak.fetch_max(input.abs().to_bits(), Relaxed);
        self.out_peak.fetch_max(output.abs().to_bits(), Relaxed);
    }

    /// Lit puis remet à zéro les crêtes (côté application).
    pub fn take_peaks(&self) -> (f32, f32) {
        (f32::from_bits(self.in_peak.swap(0, Relaxed)), f32::from_bits(self.out_peak.swap(0, Relaxed)))
    }

    pub fn load(&self) -> f32 {
        f32::from_bits(self.load.load(Relaxed))
    }

    pub fn write_frame(slot: &[AtomicU32; FRAME], samples: &[f32]) {
        for (cell, s) in slot.iter().zip(samples) {
            cell.store(s.to_bits(), Relaxed);
        }
    }

    pub fn read_frame(slot: &[AtomicU32; FRAME], samples: &mut [f32]) {
        for (cell, s) in slot.iter().zip(samples.iter_mut()) {
            *s = f32::from_bits(cell.load(Relaxed));
        }
    }
}
