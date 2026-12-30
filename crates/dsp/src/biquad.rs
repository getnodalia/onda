// SPDX-License-Identifier: MIT OR Apache-2.0
//! Second-order filters with the responses of Robert Bristow-Johnson's "Audio EQ Cookbook"
//! (a public W3C note), run in transposed direct form II with `f64` state.

use crate::flush;
use core::f64::consts::TAU;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BiquadKind {
    LowPass,
    HighPass,
    Peak,
    LowShelf,
    HighShelf,
}

/// Normalised coefficients (`a0` = 1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coefficients {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coefficients {
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    pub fn design(kind: BiquadKind, freq: f64, q: f64, gain_db: f64, sample_rate: f64) -> Self {
        let rate = sample_rate.max(1.0);
        let freq = if freq.is_finite() {
            freq.clamp(1.0, rate * 0.49)
        } else {
            1_000.0
        };
        let q = if q.is_finite() {
            q.clamp(0.05, 40.0)
        } else {
            0.707
        };
        let gain_db = if gain_db.is_finite() {
            gain_db.clamp(-48.0, 48.0)
        } else {
            0.0
        };
        let w0 = TAU * freq / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let a = 10f64.powf(gain_db / 40.0);
        let (b0, b1, b2, a0, a1, a2) = match kind {
            BiquadKind::LowPass => (
                (1.0 - cos) / 2.0,
                1.0 - cos,
                (1.0 - cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            BiquadKind::HighPass => (
                (1.0 + cos) / 2.0,
                -(1.0 + cos),
                (1.0 + cos) / 2.0,
                1.0 + alpha,
                -2.0 * cos,
                1.0 - alpha,
            ),
            BiquadKind::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            BiquadKind::LowShelf => {
                let root = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) - (a - 1.0) * cos + root),
                    2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                    a * ((a + 1.0) - (a - 1.0) * cos - root),
                    (a + 1.0) + (a - 1.0) * cos + root,
                    -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                    (a + 1.0) + (a - 1.0) * cos - root,
                )
            }
            BiquadKind::HighShelf => {
                let root = 2.0 * a.sqrt() * alpha;
                (
                    a * ((a + 1.0) + (a - 1.0) * cos + root),
                    -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                    a * ((a + 1.0) + (a - 1.0) * cos - root),
                    (a + 1.0) - (a - 1.0) * cos + root,
                    2.0 * ((a - 1.0) - (a + 1.0) * cos),
                    (a + 1.0) - (a - 1.0) * cos - root,
                )
            }
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// The gain in decibels this filter has at `freq`, from its transfer function.
    pub fn response_db(&self, freq: f64, sample_rate: f64) -> f64 {
        let w = TAU * freq / sample_rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let num_re = self.b0 + self.b1 * c1 + self.b2 * c2;
        let num_im = -(self.b1 * s1 + self.b2 * s2);
        let den_re = 1.0 + self.a1 * c1 + self.a2 * c2;
        let den_im = -(self.a1 * s1 + self.a2 * s2);
        let num = num_re * num_re + num_im * num_im;
        let den = den_re * den_re + den_im * den_im;
        10.0 * (num / den.max(1e-30)).max(1e-30).log10()
    }
}

/// One channel of a second-order filter.
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    c: Coefficients,
    z1: f64,
    z2: f64,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new(Coefficients::IDENTITY)
    }
}

impl Biquad {
    pub fn new(c: Coefficients) -> Self {
        Self {
            c,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn set(&mut self, c: Coefficients) {
        self.c = c;
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    pub fn step(&mut self, x: f64) -> f64 {
        let x = if x.is_finite() { x } else { 0.0 };
        let y = self.c.b0 * x + self.z1;
        self.z1 = flush(self.c.b1 * x - self.c.a1 * y + self.z2);
        self.z2 = flush(self.c.b2 * x - self.c.a2 * y);
        y
    }

    pub fn process(&mut self, buffer: &mut [f32]) {
        for x in buffer {
            *x = self.step(f64::from(*x)) as f32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gain_to_db;
    use crate::test_signals::sine;

    fn measured_db(kind: BiquadKind, fc: f64, q: f64, gain: f64, probe: f32) -> f32 {
        let c = Coefficients::design(kind, fc, q, gain, 48_000.0);
        let mut filter = Biquad::new(c);
        let mut signal = sine(probe, 0.5, 48_000.0, 48_000);
        filter.process(&mut signal);
        // RMS over whole cycles, so the sample grid cannot miss a crest.
        let tail = &signal[24_000..];
        let rms = (tail.iter().map(|x| x * x).sum::<f32>() / tail.len() as f32).sqrt();
        gain_to_db(rms * core::f32::consts::SQRT_2 / 0.5)
    }

    #[test]
    fn measured_response_matches_the_analytic_one() {
        for (kind, fc, q, gain) in [
            (BiquadKind::LowPass, 2_000.0, 0.707, 0.0),
            (BiquadKind::HighPass, 300.0, 0.707, 0.0),
            (BiquadKind::Peak, 1_000.0, 2.0, 9.0),
            (BiquadKind::LowShelf, 200.0, 0.707, -6.0),
            (BiquadKind::HighShelf, 5_000.0, 0.707, 4.0),
        ] {
            let c = Coefficients::design(kind, fc, q, gain, 48_000.0);
            for probe in [100.0f32, 1_000.0, 3_000.0] {
                let analytic = c.response_db(f64::from(probe), 48_000.0) as f32;
                let measured = measured_db(kind, fc, q, gain, probe);
                assert!(
                    (analytic - measured).abs() < 0.05,
                    "{kind:?} at {probe}: {analytic} vs {measured}"
                );
            }
        }
    }

    #[test]
    fn a_peak_filter_boosts_its_centre_by_its_gain() {
        let c = Coefficients::design(BiquadKind::Peak, 1_000.0, 1.0, 6.0, 44_100.0);
        assert!((c.response_db(1_000.0, 44_100.0) - 6.0).abs() < 1e-6);
    }

    #[test]
    fn hostile_settings_stay_stable() {
        let c = Coefficients::design(BiquadKind::LowPass, f64::NAN, 0.0, 1e9, 48_000.0);
        let mut filter = Biquad::new(c);
        let mut signal = vec![f32::NAN, f32::INFINITY, 1.0, -1.0];
        filter.process(&mut signal);
        assert!(signal.iter().all(|x| x.is_finite()));
    }
}
