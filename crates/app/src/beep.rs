//! Bips de changement d'état, générés en mémoire (aucun fichier .wav) et joués sans bloquer.

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

fn tone(frequency: f32, seconds: f32) -> Vec<u8> {
    const RATE: u32 = 44_100;
    let samples = (RATE as f32 * seconds) as u32;
    let fade = RATE / 200; // 5 ms de fondu pour éviter les clics
    let mut w = Vec::with_capacity(44 + samples as usize * 2);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + samples * 2).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&RATE.to_le_bytes());
    w.extend_from_slice(&(RATE * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&(samples * 2).to_le_bytes());
    for i in 0..samples {
        let envelope = (i.min(samples - 1 - i) as f32 / fade as f32).min(1.0);
        let v = (2.0 * std::f32::consts::PI * frequency * i as f32 / RATE as f32).sin() * envelope * 0.3;
        w.extend_from_slice(&((v * i16::MAX as f32) as i16).to_le_bytes());
    }
    w
}

static ON: OnceLock<Vec<u8>> = OnceLock::new();
static OFF: OnceLock<Vec<u8>> = OnceLock::new();

/// Aigu = micro ouvert, grave = micro coupé.
pub fn play(muted: bool) {
    let data = if muted { OFF.get_or_init(|| tone(330.0, 0.14)) } else { ON.get_or_init(|| tone(880.0, 0.09)) };
    // SAFETY: le tampon est 'static (OnceLock) donc reste valide pendant la lecture asynchrone.
    unsafe {
        let _ = PlaySoundW(PCWSTR(data.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}
