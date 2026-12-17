//! ReplayGain gain calculation.
//!
//! Track metadata supplies `(gain_db, peak)` pairs (read by app-core from
//! ReplayGain tags). The engine applies the resulting linear gain to each
//! track's samples right after decoding/resampling.

/// Converts a ReplayGain value into a safe linear multiplier.
///
/// - No gain tag (or non-finite) -> 1.0 (unchanged).
/// - Negative gain (attenuation) -> 10^(dB/20), clamped to 0.01..=4.0.
/// - Positive gain (boost) -> applied only if a valid peak is known, and then
///   limited to `1 / peak` to avoid clipping. Without peak information a
///   boost is ignored (gain stays 1.0).
pub fn linear_gain(gain_db: Option<f32>, peak: Option<f32>) -> f32 {
    let Some(db) = gain_db.filter(|value| value.is_finite()) else {
        return 1.0;
    };
    let mut gain = 10f32.powf(db.clamp(-60.0, 24.0) / 20.0);
    if gain > 1.0 {
        match peak.filter(|value| value.is_finite() && *value > 0.0) {
            Some(peak) => gain = gain.min(1.0 / peak),
            None => gain = 1.0,
        }
    }
    gain.clamp(0.01, 4.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_or_invalid_gain_is_unity() {
        assert_eq!(linear_gain(None, None), 1.0);
        assert_eq!(linear_gain(Some(f32::NAN), Some(0.5)), 1.0);
        assert_eq!(linear_gain(Some(f32::INFINITY), None), 1.0);
    }

    #[test]
    fn attenuation_is_exact_db_conversion() {
        let half = linear_gain(Some(-6.0206), None);
        assert!((half - 0.5).abs() < 0.001, "half gain: {half}");
        // Very negative values are clamped instead of muting completely.
        assert_eq!(linear_gain(Some(-500.0), None), 0.01);
    }

    #[test]
    fn boost_requires_peak_and_is_limited_by_peak() {
        // Boost without peak info is ignored.
        assert_eq!(linear_gain(Some(6.0), None), 1.0);
        // 12 dB = ~3.98x, but peak 0.8 limits gain to 1.25.
        let limited = linear_gain(Some(12.0), Some(0.8));
        assert!((limited - 1.25).abs() < 0.001, "limited gain: {limited}");
        // A peak low enough that the boost fits is applied normally.
        let full = linear_gain(Some(6.0), Some(0.1));
        assert!((full - 10f32.powf(0.3)).abs() < 0.001, "full gain: {full}");
        // Invalid peaks are treated as missing.
        assert_eq!(linear_gain(Some(6.0), Some(0.0)), 1.0);
        assert_eq!(linear_gain(Some(6.0), Some(f32::NAN)), 1.0);
    }
}
