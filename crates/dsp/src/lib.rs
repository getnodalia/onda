// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda's signal processing, written for Onda: filters, dynamics, delay, reverb, modulation,
//! metering, loudness, resampling, time stretching and an FFT.
//!
//! Every processor allocates when it is made and never again, so it can run on the audio thread.
#![forbid(unsafe_code)]

mod biquad;
mod dynamics;
mod effect;
mod fft;
mod loudness;
mod modulation;
mod resample;
mod space;
mod stretch;

pub use biquad::{Biquad, BiquadKind, Coefficients};
pub use dynamics::{Compressor, Gate, Limiter};
pub use effect::{Effect, EffectKind, ParamInfo, ParamScale, create};
pub use fft::{Complex, fft, magnitude_spectrum};
pub use loudness::{LoudnessMeter, LoudnessReport, true_peak};
pub use resample::resample;
pub use space::{Delay, Reverb};
pub use stretch::{MAX_SEMITONES, MAX_STRETCH, MIN_STRETCH, pitch_shift, stretch};

/// Decibels to a linear gain. Anything at or below [`SILENCE_DB`] is silence.
pub fn db_to_gain(db: f32) -> f32 {
    if db <= SILENCE_DB || db.is_nan() {
        0.0
    } else {
        10f32.powf(db.min(48.0) / 20.0)
    }
}

/// A linear gain to decibels, never below [`SILENCE_DB`].
pub fn gain_to_db(gain: f32) -> f32 {
    if gain > 0.0 {
        (20.0 * gain.log10()).max(SILENCE_DB)
    } else {
        SILENCE_DB
    }
}

/// What a fader at its bottom stands for.
pub const SILENCE_DB: f32 = -96.0;

/// Left and right gains of a mono-compatible constant-power pan, `pan` from -1 (left) to 1 (right).
/// The centre is unity on both sides, as a stereo balance control behaves.
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let pan = if pan.is_finite() {
        pan.clamp(-1.0, 1.0)
    } else {
        0.0
    };
    if pan == 0.0 {
        // Exactly unity, so an untouched track passes through bit for bit.
        return (1.0, 1.0);
    }
    let angle = (pan + 1.0) * core::f32::consts::FRAC_PI_4;
    let norm = core::f32::consts::SQRT_2;
    ((angle.cos() * norm).min(1.0), (angle.sin() * norm).min(1.0))
}

/// Replace what is not a number, so one bad sample cannot poison a filter's memory.
#[inline]
pub(crate) fn finite(x: f32) -> f32 {
    if x.is_finite() { x } else { 0.0 }
}

/// Tiny values decay into denormals, which are slow; flush them.
#[inline]
pub(crate) fn flush(x: f64) -> f64 {
    if x.abs() < 1e-30 { 0.0 } else { x }
}

/// One-pole smoothing coefficient that covers about 63 % of a step in `seconds`.
pub(crate) fn time_coefficient(seconds: f32, sample_rate: f32) -> f32 {
    if seconds <= 0.0 || sample_rate <= 0.0 {
        0.0
    } else {
        (-1.0 / (seconds * sample_rate)).exp()
    }
}

#[cfg(test)]
pub(crate) mod test_signals {
    pub fn sine(freq: f32, amp: f32, sample_rate: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                let t = i as f64 / f64::from(sample_rate);
                (core::f64::consts::TAU * f64::from(freq) * t).sin() as f32 * amp
            })
            .collect()
    }

    pub fn peak(signal: &[f32]) -> f32 {
        signal.iter().fold(0.0, |m, x| m.max(x.abs()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gains_and_decibels() {
        assert!((db_to_gain(-6.0206) - 0.5).abs() < 1e-4);
        assert_eq!(db_to_gain(-200.0), 0.0);
        assert_eq!(db_to_gain(f32::NAN), 0.0);
        assert!((gain_to_db(1.0)).abs() < 1e-6);
        assert_eq!(gain_to_db(0.0), SILENCE_DB);
    }

    #[test]
    fn pan_is_unity_in_the_centre_and_silences_one_side_at_the_ends() {
        let (l, r) = pan_gains(0.0);
        assert!((l - 1.0).abs() < 1e-6 && (r - 1.0).abs() < 1e-6);
        let (l, r) = pan_gains(-1.0);
        assert!((l - 1.0).abs() < 1e-6 && r.abs() < 1e-6);
    }
}
