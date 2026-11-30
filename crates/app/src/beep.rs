//! State change beeps, generated in memory (no .wav file) and played without blocking.

use std::sync::OnceLock;

use windows::core::PCWSTR;
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};

/// Sample rate: 48 kHz converts cleanly (integer ratio) to the usual 48 / 96 / 192 kHz outputs.
const RATE: u32 = 48_000;
/// Silence before and after the tone: each beep opens a new audio stream, and the stream start /
/// stop of some outputs (virtual mixers such as Voicemeeter) crackles if it lands on the tone.
const LEAD_IN: f32 = 0.040;
const TAIL: f32 = 0.030;
/// Raised-cosine fade in and out (10 ms): no click at the tone's edges.
const FADE: f32 = 0.010;

fn tone(frequency: f32, seconds: f32) -> Vec<u8> {
    let rate = RATE as f32;
    let (lead, body, tail) = ((rate * LEAD_IN) as u32, (rate * seconds) as u32, (rate * TAIL) as u32);
    let samples = lead + body + tail;
    let fade = rate * FADE;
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
        let v = if i < lead || i >= lead + body {
            0.0
        } else {
            let n = (i - lead) as f32;
            let edge = n.min(body as f32 - 1.0 - n);
            let envelope = if edge >= fade { 1.0 } else { 0.5 - 0.5 * (std::f32::consts::PI * edge / fade).cos() };
            (2.0 * std::f32::consts::PI * frequency * n / rate).sin() * envelope * 0.3
        };
        w.extend_from_slice(&((v * i16::MAX as f32).round() as i16).to_le_bytes());
    }
    w
}

#[cfg(test)]
mod tests {
    /// The tone starts and ends on silence and never jumps between two samples.
    #[test]
    fn tone_is_smooth() {
        for (f, s) in [(880.0, 0.09), (330.0, 0.14)] {
            let wav = super::tone(f, s);
            let pcm: Vec<i16> = wav[44..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            assert_eq!(pcm[0], 0);
            assert_eq!(*pcm.last().unwrap(), 0);
            // max step of a 0.3-amplitude sine at 880 Hz, 48 kHz is about 1130 units
            let max_step = pcm.windows(2).map(|p| (p[1] as i32 - p[0] as i32).abs()).max().unwrap();
            assert!(max_step < 1200, "step {max_step}");
        }
    }
}

static ON: OnceLock<Vec<u8>> = OnceLock::new();
static OFF: OnceLock<Vec<u8>> = OnceLock::new();

/// High pitch = mic live, low pitch = mic muted.
pub fn play(muted: bool) {
    let data = if muted { OFF.get_or_init(|| tone(330.0, 0.14)) } else { ON.get_or_init(|| tone(880.0, 0.09)) };
    // SAFETY: the buffer is 'static (OnceLock) so it stays valid during asynchronous playback.
    unsafe {
        let _ = PlaySoundW(PCWSTR(data.as_ptr() as *const u16), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}
