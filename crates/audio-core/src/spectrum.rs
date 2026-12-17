//! Spectrum analysis for the visualizer.
//!
//! Runs on the decoder worker thread on the final (EQ'd, resampled) stereo
//! output. Produces 32 logarithmically spaced band values in 0..=1. The UI only
//! receives these small snapshots, never raw audio.

use std::sync::Arc;

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};

pub const SPECTRUM_BANDS: usize = 32;
const FFT_SIZE: usize = 2048;
/// Run an FFT every HOP_SIZE new mono samples (~21 ms at 48 kHz).
const HOP_SIZE: usize = 1024;
const MIN_FREQ: f32 = 30.0;
const MAX_FREQ: f32 = 16000.0;
const DB_FLOOR: f32 = -58.0;

pub struct SpectrumAnalyzer {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    scratch: Vec<Complex<f32>>,
    ring: Vec<f32>,
    ring_pos: usize,
    filled: usize,
    since_fft: usize,
    bin_ranges: [(usize, usize); SPECTRUM_BANDS],
    buffer: Vec<Complex<f32>>,
    scale: f32,
}

impl SpectrumAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let scratch = vec![Complex::default(); fft.get_inplace_scratch_len()];
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|n| {
                let phase = 2.0 * std::f32::consts::PI * n as f32 / (FFT_SIZE as f32 - 1.0);
                0.5 - 0.5 * phase.cos()
            })
            .collect();

        let rate = sample_rate.max(1) as f32;
        let max_freq = MAX_FREQ.min(rate * 0.5 * 0.92);
        let bin_width = rate / FFT_SIZE as f32;
        let mut bin_ranges = [(0usize, 0usize); SPECTRUM_BANDS];
        for (band, slot) in bin_ranges.iter_mut().enumerate() {
            let f_lo = MIN_FREQ * (max_freq / MIN_FREQ).powf(band as f32 / SPECTRUM_BANDS as f32);
            let f_hi =
                MIN_FREQ * (max_freq / MIN_FREQ).powf((band + 1) as f32 / SPECTRUM_BANDS as f32);
            let lo = ((f_lo / bin_width).floor() as usize).clamp(1, FFT_SIZE / 2 - 1);
            let hi = ((f_hi / bin_width).ceil() as usize).clamp(lo + 1, FFT_SIZE / 2);
            *slot = (lo, hi);
        }

        Self {
            fft,
            window,
            scratch,
            ring: vec![0.0; FFT_SIZE],
            ring_pos: 0,
            filled: 0,
            since_fft: 0,
            bin_ranges,
            buffer: vec![Complex::default(); FFT_SIZE],
            scale: 1.0 / (FFT_SIZE as f32 / 2.0),
        }
    }

    /// Feed interleaved stereo frames. Returns fresh band values whenever an
    /// FFT ran (roughly every 21 ms). When `compute` is false the ring still
    /// advances, so enabling the visualizer mid-playback starts immediately.
    pub fn push(&mut self, stereo: &[f32], compute: bool) -> Option<[f32; SPECTRUM_BANDS]> {
        for frame in stereo.chunks_exact(2) {
            let mono = (frame[0] + frame[1]) * 0.5;
            self.ring[self.ring_pos] = mono;
            self.ring_pos = (self.ring_pos + 1) % FFT_SIZE;
            if self.filled < FFT_SIZE {
                self.filled += 1;
            }
            self.since_fft += 1;
        }

        if !compute || self.filled < FFT_SIZE || self.since_fft < HOP_SIZE {
            return None;
        }
        self.since_fft = 0;
        Some(self.analyze())
    }

    fn analyze(&mut self) -> [f32; SPECTRUM_BANDS] {
        for (i, slot) in self.buffer.iter_mut().enumerate() {
            let sample = self.ring[(self.ring_pos + i) % FFT_SIZE] * self.window[i];
            *slot = Complex::new(sample, 0.0);
        }
        self.fft
            .process_with_scratch(&mut self.buffer, &mut self.scratch);

        let mut bands = [0f32; SPECTRUM_BANDS];
        for (band, &(lo, hi)) in self.bin_ranges.iter().enumerate() {
            let mut power = 0.0f32;
            for bin in lo..hi {
                let value = self.buffer[bin];
                power += value.re * value.re + value.im * value.im;
            }
            let count = (hi - lo).max(1) as f32;
            let magnitude = (power / count).sqrt() * self.scale;
            let db = 20.0 * (magnitude + 1e-9).log10();
            let normalized = ((db - DB_FLOOR) / -DB_FLOOR).clamp(0.0, 1.0);
            // Gentle high-frequency tilt so cymbals/hats stay visible next to bass.
            let tilt = 1.0 + 0.35 * band as f32 / (SPECTRUM_BANDS - 1) as f32;
            bands[band] = (normalized * tilt).clamp(0.0, 1.0);
        }
        bands
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_tone_peaks_in_expected_band() {
        let rate = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(rate);
        let mut latest = None;

        // 0.5 s of a 440 Hz sine, fed in 512-frame chunks.
        for chunk in 0..47 {
            let mut stereo = Vec::with_capacity(512 * 2);
            for n in 0..512 {
                let t = (chunk * 512 + n) as f32 / rate as f32;
                let value = (2.0 * std::f32::consts::PI * 440.0 * t).sin() * 0.8;
                stereo.push(value);
                stereo.push(value);
            }
            if let Some(bands) = analyzer.push(&stereo, true) {
                latest = Some(bands);
            }
        }

        let bands = latest.expect("FFT should have run");
        let peak = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .map(|(i, _)| i)
            .unwrap();
        assert!(
            (11..=15).contains(&peak),
            "440 Hz should peak around band 13, got band {peak}: {bands:?}"
        );
        assert!(bands[peak] > 0.4, "peak level too low: {}", bands[peak]);
    }

    #[test]
    fn below_fft_window_returns_nothing() {
        let mut analyzer = SpectrumAnalyzer::new(48_000);
        let stereo = vec![0.1f32; 200 * 2];
        assert!(analyzer.push(&stereo, true).is_none());
    }
}
