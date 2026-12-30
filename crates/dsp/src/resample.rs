// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sample-rate conversion by windowed-sinc interpolation (Kaiser window). Offline: files are
//! converted when they are loaded, so the audio thread never resamples.

use core::f64::consts::PI;

const ZEROS: usize = 24;
const BETA: f64 = 8.96;
/// Positions tabulated between two zero crossings; values in between are interpolated.
const STEPS: usize = 512;

/// The zeroth modified Bessel function of the first kind.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    for k in 1..40 {
        term *= (x / (2.0 * f64::from(k))).powi(2);
        sum += term;
        if term < 1e-16 * sum {
            break;
        }
    }
    sum
}

/// Convert one channel from `from` Hz to `to` Hz. Returns a copy when the rates match or either
/// is zero.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 || to == 0 || input.is_empty() {
        return input.to_vec();
    }
    let ratio = f64::from(to) / f64::from(from);
    // Downsampling lowers the cut-off so nothing folds back.
    let cutoff = ratio.min(1.0) * 0.97;
    let half = ZEROS as f64 / cutoff;
    let i0_beta = bessel_i0(BETA);
    let table: Vec<f64> = (0..=ZEROS * STEPS + 1)
        .map(|i| {
            let t = i as f64 / STEPS as f64;
            if t >= ZEROS as f64 {
                return 0.0;
            }
            let sinc = if t == 0.0 {
                1.0
            } else {
                (PI * t).sin() / (PI * t)
            };
            let edge = t / ZEROS as f64;
            sinc * bessel_i0(BETA * (1.0 - edge * edge).sqrt()) / i0_beta
        })
        .collect();
    let kernel = |distance: f64| {
        let at = distance.abs() * cutoff * STEPS as f64;
        let i = at as usize;
        match (table.get(i), table.get(i + 1)) {
            (Some(a), Some(b)) => a + (b - a) * (at - i as f64),
            _ => 0.0,
        }
    };
    let frames = ((input.len() as u128 * u128::from(to)).div_ceil(u128::from(from))) as usize;
    let mut out = Vec::with_capacity(frames);
    for n in 0..frames {
        let centre = n as f64 / ratio;
        let first = (centre - half).ceil().max(0.0) as usize;
        let last = ((centre + half).floor() as usize).min(input.len() - 1);
        let mut y = 0.0;
        for (i, &x) in input.iter().enumerate().take(last + 1).skip(first) {
            y += f64::from(crate::finite(x)) * kernel(i as f64 - centre);
        }
        out.push((y * cutoff) as f32);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::{peak, sine};

    #[test]
    fn a_tone_keeps_its_pitch_and_level() {
        let input = sine(1_000.0, 0.5, 44_100.0, 44_100);
        let out = resample(&input, 44_100, 48_000);
        assert_eq!(out.len(), 48_000);
        let want = sine(1_000.0, 0.5, 48_000.0, 48_000);
        let worst = out
            .iter()
            .zip(&want)
            .skip(1_000)
            .take(46_000)
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(worst < 1e-3, "{worst}");
    }

    #[test]
    fn downsampling_removes_what_would_alias() {
        let input = sine(20_000.0, 0.5, 48_000.0, 48_000);
        let out = resample(&input, 48_000, 22_050);
        assert!(peak(&out[500..21_000]) < 0.001, "{}", peak(&out));
        assert_eq!(resample(&input, 48_000, 48_000), input);
        assert!(resample(&[], 1, 2).is_empty());
    }
}
