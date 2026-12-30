// SPDX-License-Identifier: MIT OR Apache-2.0
//! Changing length without changing pitch, and pitch without changing length. Offline.
//!
//! The method is waveform-similarity overlap-add (Verhelst and Roelands, 1993): 40 ms windows are
//! taken from the input every `hop / ratio` samples and laid down every `hop` samples, each moved
//! by up to 10 ms so that it continues the one before it. Both channels move together.

use core::f64::consts::TAU;

use crate::resample;

/// The longest and shortest a sound can be made.
pub const MIN_STRETCH: f64 = 0.25;
pub const MAX_STRETCH: f64 = 4.0;
/// The widest pitch change, in semitones.
pub const MAX_SEMITONES: f64 = 24.0;

/// `channels` made `ratio` times as long, at the same pitch. The ratio is clamped to
/// [`MIN_STRETCH`]..[`MAX_STRETCH`]; channels keep their relative timing.
pub fn stretch(channels: &[Vec<f32>], ratio: f64, sample_rate: u32) -> Vec<Vec<f32>> {
    let frames = channels.iter().map(Vec::len).min().unwrap_or(0);
    let ratio = if ratio.is_finite() {
        ratio.clamp(MIN_STRETCH, MAX_STRETCH)
    } else {
        1.0
    };
    if frames == 0 || ratio == 1.0 {
        return channels.to_vec();
    }
    let rate = sample_rate.clamp(8_000, 768_000) as usize;
    let hop = (rate / 50).max(64);
    let size = hop * 2;
    let reach = rate / 100;
    let length = (frames as f64 * ratio).round() as usize;
    // What the search compares: all channels folded to one.
    let mono: Vec<f32> = (0..frames)
        .map(|i| {
            channels
                .iter()
                .map(|c| c.get(i).copied().unwrap_or(0.0))
                .filter(|x| x.is_finite())
                .sum()
        })
        .collect();
    let at = |signal: &[f32], i: usize| signal.get(i).copied().unwrap_or(0.0);
    let window: Vec<f32> = (0..size)
        .map(|i| (0.5 - 0.5 * (TAU * i as f64 / size as f64).cos()) as f32)
        .collect();
    let mut out = vec![vec![0.0f32; length]; channels.len()];
    let mut previous = 0usize;
    let mut placed = 0usize;
    let mut k = 0usize;
    while placed < length {
        let ideal = (k as f64 * hop as f64 / ratio).round() as usize;
        let from = if k == 0 {
            0
        } else {
            // What would have followed the last window had nothing been moved.
            let follow = previous + hop;
            let score = |start: usize, step: usize| {
                let (mut dot, mut energy) = (0.0f32, 1e-9f32);
                for i in (0..size).step_by(step) {
                    let x = at(&mono, start + i);
                    dot += x * at(&mono, follow + i);
                    energy += x * x;
                }
                dot / energy.sqrt()
            };
            let low = ideal.saturating_sub(reach);
            let high = ideal.saturating_add(reach).min(frames.saturating_sub(1));
            let best = |candidates: &mut dyn Iterator<Item = usize>, step: usize, from: usize| {
                candidates
                    .map(|c| (c, score(c, step)))
                    .fold(
                        (from, f32::NEG_INFINITY),
                        |a, b| {
                            if b.1 > a.1 { b } else { a }
                        },
                    )
                    .0
            };
            let start = ideal.min(high);
            let rough = best(&mut (low..=high.max(low)).step_by(4), 4, start);
            best(
                &mut (rough.saturating_sub(3).max(low)..=(rough + 3).min(high.max(low))),
                1,
                rough,
            )
        };
        for (source, target) in channels.iter().zip(out.iter_mut()) {
            for (i, w) in window.iter().enumerate() {
                let Some(slot) = target.get_mut(placed + i) else {
                    break;
                };
                // The very first half window has nothing to overlap with, so it is not faded.
                let w = if k == 0 && i < hop { 1.0 } else { *w };
                let x = at(source, from + i);
                if x.is_finite() {
                    *slot += x * w;
                }
            }
        }
        previous = from;
        placed += hop;
        k += 1;
    }
    out
}

/// `channels` moved by `semitones` without changing length.
pub fn pitch_shift(channels: &[Vec<f32>], semitones: f64, sample_rate: u32) -> Vec<Vec<f32>> {
    let semitones = if semitones.is_finite() {
        semitones.clamp(-MAX_SEMITONES, MAX_SEMITONES)
    } else {
        0.0
    };
    let frames = channels.iter().map(Vec::len).min().unwrap_or(0);
    if semitones == 0.0 || frames == 0 {
        return channels.to_vec();
    }
    let factor = 2f64.powf(semitones / 12.0);
    // Stretch by the factor, then play the result that much faster.
    stretch(channels, factor, sample_rate)
        .iter()
        .map(|c| {
            let mut out = resample(c, (factor * 1_000_000.0).round() as u32, 1_000_000);
            out.resize(frames, 0.0);
            out
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::{peak, sine};

    /// The frequency of a clean tone, from its rising zero crossings.
    fn frequency(signal: &[f32], rate: f32) -> f32 {
        let rising: Vec<usize> = signal
            .windows(2)
            .enumerate()
            .filter(|(_, w)| w[0] <= 0.0 && w[1] > 0.0)
            .map(|(i, _)| i)
            .collect();
        let (first, last) = (rising[0], *rising.last().unwrap());
        (rising.len() - 1) as f32 * rate / (last - first) as f32
    }

    #[test]
    fn stretching_keeps_pitch_and_level() {
        let tone = vec![sine(440.0, 0.5, 48_000.0, 48_000); 2];
        for ratio in [0.5, 0.8, 1.25, 2.0] {
            let out = stretch(&tone, ratio, 48_000);
            assert_eq!(out[0].len(), (48_000.0 * ratio).round() as usize);
            assert_eq!(out[0], out[1]);
            let middle = &out[0][4_000..out[0].len() - 4_000];
            let hz = frequency(middle, 48_000.0);
            assert!((hz - 440.0).abs() < 3.0, "{ratio}: {hz}");
            assert!(
                (peak(middle) - 0.5).abs() < 0.03,
                "{ratio}: {}",
                peak(middle)
            );
        }
    }

    #[test]
    fn shifting_moves_pitch_and_keeps_length() {
        let tone = vec![sine(440.0, 0.5, 48_000.0, 48_000)];
        for (semitones, expected) in [(12.0, 880.0), (-12.0, 220.0), (7.0, 659.26)] {
            let out = pitch_shift(&tone, semitones, 48_000);
            assert_eq!(out[0].len(), 48_000);
            let hz = frequency(&out[0][4_000..40_000], 48_000.0);
            assert!((hz - expected).abs() < expected * 0.01, "{semitones}: {hz}");
        }
    }

    #[test]
    fn odd_input_does_not_panic() {
        assert!(stretch(&[], 2.0, 48_000).is_empty());
        assert_eq!(stretch(&[vec![]], 2.0, 48_000), vec![Vec::<f32>::new()]);
        for ratio in [f64::NAN, f64::INFINITY, -1.0, 0.0, 100.0] {
            let out = stretch(&[vec![f32::NAN; 3]], ratio, 0);
            assert!(
                out[0]
                    .iter()
                    .all(|x| x.is_finite() || ratio.is_nan() || ratio.is_infinite())
            );
        }
        pitch_shift(&[vec![0.5; 7]], f64::NAN, u32::MAX);
        pitch_shift(&[vec![0.5; 7]], 1e9, 1);
    }
}
