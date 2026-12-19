//! Sample-rate conversion around the 48 kHz noise reduction, for mics running at another rate
//! (44.1 kHz USB mics, 16 kHz headsets, 96 kHz interfaces…).
//!
//! Windowed-sinc interpolation from a precomputed table: streaming, any ratio, no allocation
//! after creation (audiodg real-time thread).

use crate::dsp::{Fifo, SAMPLE_RATE};

/// Taps on each side of the interpolation point.
const HALF: usize = 16;
const TAPS: usize = 2 * HALF;
/// Kernel phases stored per input sample (linear interpolation in between).
const PHASES: usize = 256;
/// Output headroom at the mic rate: absorbs the ±1 sample jitter of each block.
const HEADROOM: usize = 64;

/// One-way streaming resampler.
struct Resampler {
    /// Input samples consumed per output sample.
    step: f64,
    /// (PHASES + 1) rows of TAPS coefficients.
    table: Vec<f32>,
    /// Pending input (history + new samples).
    buf: Vec<f32>,
    /// Position of the next output sample in `buf`, in input samples.
    pos: f64,
}

impl Resampler {
    fn new(from: u32, to: u32, max_input: usize) -> Self {
        let step = from as f64 / to as f64;
        // Low-pass below the lower of the two Nyquist frequencies (a little margin for the window).
        let cutoff = step.recip().min(1.0) * 0.95;
        let mut table = vec![0f32; (PHASES + 1) * TAPS];
        for (p, row) in table.chunks_exact_mut(TAPS).enumerate() {
            let frac = p as f64 / PHASES as f64;
            for (j, c) in row.iter_mut().enumerate() {
                // tap j covers input sample (i0 - HALF + 1 + j); t = distance to the output point
                let t = j as f64 - (HALF - 1) as f64 - frac;
                let x = std::f64::consts::PI * cutoff * t;
                let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                // Blackman window over (-HALF, HALF)
                let w = (t / HALF as f64 + 1.0) * std::f64::consts::PI;
                let window = 0.42 - 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                *c = (sinc * window) as f32;
            }
            // unity gain at DC for every phase
            let sum: f32 = row.iter().sum();
            row.iter_mut().for_each(|c| *c /= sum);
        }
        let mut buf = Vec::with_capacity(max_input + 2 * TAPS);
        buf.resize(HALF, 0.0); // silent history before the first sample
        Resampler {
            step,
            table,
            buf,
            pos: (HALF - 1) as f64,
        }
    }

    /// Converts `input`, appending the output to `out` (within its capacity).
    fn process(&mut self, input: &[f32], mut emit: impl FnMut(f32)) {
        let room = self.buf.capacity() - self.buf.len();
        self.buf.extend_from_slice(&input[..input.len().min(room)]);
        loop {
            let i0 = self.pos as usize;
            if i0 + HALF >= self.buf.len() {
                break;
            }
            let phase = (self.pos - i0 as f64) * PHASES as f64;
            let p = phase as usize;
            let mix = (phase - p as f64) as f32;
            let (a, b) = (
                &self.table[p * TAPS..][..TAPS],
                &self.table[(p + 1) * TAPS..][..TAPS],
            );
            let src = &self.buf[i0 + 1 - HALF..][..TAPS];
            let mut acc = 0f32;
            for k in 0..TAPS {
                acc += src[k] * (a[k] + (b[k] - a[k]) * mix);
            }
            emit(acc);
            self.pos += self.step;
        }
        // drop what no future output needs
        let keep_from = (self.pos as usize + 1)
            .saturating_sub(HALF)
            .min(self.buf.len());
        self.buf.drain(..keep_from);
        self.pos -= keep_from as f64;
    }
}

/// Mic rate → 48 kHz → processing → mic rate, block size preserved.
pub struct RateAdapter {
    up: Resampler,
    down: Resampler,
    /// Block converted to 48 kHz (preallocated).
    wide: Vec<f32>,
    out: Fifo,
}

impl RateAdapter {
    pub fn new(rate: u32, max_frames: usize) -> Self {
        let max_wide = max_frames * SAMPLE_RATE as usize / rate as usize + 2 * TAPS;
        let mut out = Fifo::new(max_frames * 2 + HEADROOM + 2 * TAPS);
        out.push(&[0.0; HEADROOM]);
        RateAdapter {
            up: Resampler::new(rate, SAMPLE_RATE, max_frames),
            down: Resampler::new(SAMPLE_RATE, rate, max_wide),
            wide: Vec::with_capacity(max_wide),
            out,
        }
    }

    /// Runs `process` on the 48 kHz version of `io`, then writes the result back at the mic rate.
    pub fn run(&mut self, io: &mut [f32], process: impl FnOnce(&mut [f32])) {
        self.wide.clear();
        let wide = &mut self.wide;
        self.up.process(io, |s| {
            if wide.len() < wide.capacity() {
                wide.push(s)
            }
        });
        process(&mut self.wide);
        let out = &mut self.out;
        self.down.process(&self.wide, |s| out.push(&[s]));
        self.out.pop(io);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 kHz sine through mic rate → 48 kHz → mic rate in uneven blocks: same level, no click.
    #[test]
    fn round_trip_keeps_a_clean_sine() {
        for rate in [16_000u32, 22_050, 32_000, 44_100, 96_000] {
            let mut adapter = RateAdapter::new(rate, 4096);
            let mut out = Vec::new();
            let mut n = 0usize;
            let base = rate as usize / 100; // ~10 ms blocks, with jitter
            for i in 0..300 {
                let block = base + (i * 37) % (base / 4);
                let mut io: Vec<f32> =
                    (0..block).map(|k| (2.0 * std::f32::consts::PI * 1000.0 * (n + k) as f32 / rate as f32).sin() * 0.5).collect();
                n += block;
                adapter.run(&mut io, |wide| assert!(!wide.is_empty()));
                out.extend(io);
            }
            let tail = &out[out.len() / 2..];
            let peak = tail.iter().fold(0f32, |m, s| m.max(s.abs()));
            assert!((peak - 0.5).abs() < 0.01, "{rate} Hz: peak {peak}");
            // steepest slope of the sine: 2π·1000/rate·0.5 per sample; anything clearly above is a click
            let slope = 2.0 * std::f32::consts::PI * 1000.0 / rate as f32 * 0.5;
            let max_step = tail.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
            assert!(max_step < slope * 1.1, "{rate} Hz: click {max_step} > {slope}");
        }
    }
}

#[cfg(test)]
mod chain {
    use super::*;
    use crate::dsp::Dsp;

    /// Voice-like signal (harmonics, 3 Hz envelope) plus noise, through the real chain in
    /// 441-frame blocks: the output must have no block-periodic discontinuity.
    #[test]
    #[ignore]
    fn default_model_at_44100_has_no_clicks() {
        let rate = 44_100u32;
        let block = 441;
        let mut adapter = RateAdapter::new(rate, block);
        let mut dsp = Dsp::new(crate::model::Model::load("", 30.0).unwrap());
        let mut seed = 1u32;
        let mut out = Vec::new();
        for b in 0..600 {
            let mut io: Vec<f32> = (0..block)
                .map(|k| {
                    let t = (b * block + k) as f32 / rate as f32;
                    let env = 0.5 + 0.5 * (2.0 * std::f32::consts::PI * 3.0 * t).sin();
                    let voice: f32 = (1..8).map(|h| (2.0 * std::f32::consts::PI * 220.0 * h as f32 * t).sin() / h as f32).sum();
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    voice * 0.2 * env + (seed as f32 / u32::MAX as f32 - 0.5) * 0.02
                })
                .collect();
            adapter.run(&mut io, |wide| dsp.process(wide, true, 30.0, None));
            out.extend(io);
        }
        let tail = &out[out.len() / 3..];
        let mut energy = vec![0f64; block];
        for i in 1..tail.len() - 1 {
            let dd = (tail[i + 1] - 2.0 * tail[i] + tail[i - 1]) as f64;
            energy[i % block] += dd * dd;
        }
        let mean = energy.iter().sum::<f64>() / block as f64;
        let max = energy.iter().cloned().fold(0.0, f64::max);
        println!("max/mean phase energy {:.2}", max / mean);
        assert!(max / mean < 3.0, "block-periodic clicks: {:.2}", max / mean);
    }
}

#[cfg(test)]
mod models {
    use crate::model::Model;

    /// Built-in models load; MICGARDE_MODELS (folder) adds files to try, refused or not.
    #[test]
    #[ignore]
    fn models_load() {
        for name in ["", "rnnoise"] {
            assert!(Model::load(name, 30.0).is_ok(), "{name}");
        }
        assert!(Model::load("../evil.rnnn", 30.0).is_err());
        if let Ok(dir) = std::env::var("MICGARDE_MODELS") {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                println!("{}: {:?}", path.display(), Model::load_path(&path, 30.0).map(|_| "ok"));
            }
        }
    }
}
