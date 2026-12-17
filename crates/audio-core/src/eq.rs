//! 10-band graphic equalizer (peaking biquads, RBJ cookbook).
//!
//! Runs on the decoder worker thread, after resampling and before the ring
//! buffer, so the realtime audio callback never pays for filtering.

pub const EQ_BANDS: usize = 10;
pub const EQ_FREQS: [f32; EQ_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
pub const EQ_GAIN_LIMIT_DB: f32 = 12.0;
/// Quality factor for octave-spaced bands.
const Q: f32 = 1.41;

#[derive(Clone, Copy, Default)]
struct FilterState {
    s1: f32,
    s2: f32,
}

impl FilterState {
    #[inline]
    fn process(&mut self, x: f32, c: &Coeffs) -> f32 {
        // Transposed direct form II.
        let y = c.b0 * x + self.s1;
        self.s1 = c.b1 * x - c.a1 * y + self.s2;
        self.s2 = c.b2 * x - c.a2 * y;
        y
    }
}

#[derive(Clone, Copy)]
struct Coeffs {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Coeffs {
    fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    fn peaking(freq: f32, gain_db: f32, sample_rate: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * freq / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * Q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }
}

struct Band {
    coeffs: Coeffs,
    active: bool,
    left: FilterState,
    right: FilterState,
}

pub struct EqProcessor {
    sample_rate: f32,
    enabled: bool,
    bands: [Band; EQ_BANDS],
}

impl EqProcessor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            sample_rate: sample_rate.max(1) as f32,
            enabled: false,
            bands: std::array::from_fn(|_| Band {
                coeffs: Coeffs::identity(),
                active: false,
                left: FilterState::default(),
                right: FilterState::default(),
            }),
        }
    }

    pub fn update(&mut self, enabled: bool, gains: &[f32; EQ_BANDS]) {
        self.enabled = enabled;
        for (i, band) in self.bands.iter_mut().enumerate() {
            let gain = gains[i].clamp(-EQ_GAIN_LIMIT_DB, EQ_GAIN_LIMIT_DB);
            // Keep the band safely inside Nyquist; low-rate outputs lose the top bands.
            let freq = EQ_FREQS[i].min(self.sample_rate * 0.45);
            let active = gain.abs() > 0.01 && freq > 20.0 && freq < self.sample_rate * 0.49;
            band.active = active;
            if active {
                band.coeffs = Coeffs::peaking(freq, gain, self.sample_rate);
            }
        }
    }

    /// Process interleaved stereo frames in place. Bypassed when disabled.
    #[inline]
    pub fn process(&mut self, stereo: &mut [f32]) {
        if !self.enabled {
            return;
        }
        for frame in stereo.chunks_exact_mut(2) {
            let mut left = frame[0];
            let mut right = frame[1];
            for band in self.bands.iter_mut() {
                if band.active {
                    let coeffs = band.coeffs;
                    left = band.left.process(left, &coeffs);
                    right = band.right.process(right, &coeffs);
                }
            }
            // Guard against clipping when several bands boost at once.
            frame[0] = left.clamp(-1.0, 1.0);
            frame[1] = right.clamp(-1.0, 1.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_eq_is_transparent() {
        let mut eq = EqProcessor::new(48_000);
        eq.update(true, &[0.0; EQ_BANDS]);
        let input = [0.1, -0.2, 0.3, -0.4];
        let mut output = input;
        eq.process(&mut output);
        assert_eq!(input, output);
    }

    #[test]
    fn boost_increases_energy_at_band_frequency() {
        let rate = 48_000.0f32;
        let freq = 1000.0f32;
        let sample_count = 4800usize;
        let mut signal = Vec::with_capacity(sample_count * 2);
        for n in 0..sample_count {
            let value = (2.0 * std::f32::consts::PI * freq * n as f32 / rate).sin() * 0.1;
            signal.push(value);
            signal.push(value);
        }

        let rms = |samples: &[f32]| -> f32 {
            let tail = &samples[samples.len() - 2000..];
            (tail.iter().map(|v| v * v).sum::<f32>() / tail.len() as f32).sqrt()
        };

        let baseline = rms(&signal);
        let mut eq = EqProcessor::new(48_000);
        let mut gains = [0.0f32; EQ_BANDS];
        gains[5] = 6.0; // 1 kHz band
        eq.update(true, &gains);
        let mut boosted = signal.clone();
        eq.process(&mut boosted);
        let after = rms(&boosted);
        assert!(
            after > baseline * 1.5,
            "expected a clear boost: {baseline} -> {after}"
        );
    }
}
