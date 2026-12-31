// SPDX-License-Identifier: MIT OR Apache-2.0
//! Loudness after ITU-R BS.1770-4 and EBU R 128 (integrated, momentary, short-term, range after
//! EBU Tech 3342) and true peak by four-times oversampling.

use crate::{Biquad, Coefficients};
use core::f64::consts::PI;

/// The K-weighting filters at any sample rate, from the analogue prototype behind the
/// coefficients BS.1770 tabulates at 48 kHz.
fn k_weighting(rate: f64) -> [Coefficients; 2] {
    // Stage 1: a high shelf of about +4 dB.
    let (f0, gain_db, q) = (
        1_681.974_450_955_533,
        3.999_843_853_973_347,
        0.707_175_236_955_419_6,
    );
    let k = (PI * f0 / rate).tan();
    let vh = 10f64.powf(gain_db / 20.0);
    let vb = vh.powf(0.499_666_774_154_541_6);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Coefficients {
        b0: (vh + vb * k / q + k * k) / a0,
        b1: 2.0 * (k * k - vh) / a0,
        b2: (vh - vb * k / q + k * k) / a0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / q + k * k) / a0,
    };
    // Stage 2: the RLB high-pass.
    let (f0, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
    let k = (PI * f0 / rate).tan();
    let a0 = 1.0 + k / q + k * k;
    let highpass = Coefficients {
        b0: 1.0,
        b1: -2.0,
        b2: 1.0,
        a1: 2.0 * (k * k - 1.0) / a0,
        a2: (1.0 - k / q + k * k) / a0,
    };
    [shelf, highpass]
}

fn energy_to_lufs(energy: f64) -> f64 {
    if energy > 0.0 {
        -0.691 + 10.0 * energy.log10()
    } else {
        f64::NEG_INFINITY
    }
}

fn lufs_to_energy(lufs: f64) -> f64 {
    10f64.powf((lufs + 0.691) / 10.0)
}

/// What a measurement found. A value the material is too short or too quiet for is `None`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoudnessReport {
    pub integrated_lufs: Option<f64>,
    pub momentary_max_lufs: Option<f64>,
    pub short_term_max_lufs: Option<f64>,
    pub range_lu: Option<f64>,
    pub true_peak_dbtp: Option<f64>,
    pub sample_peak_dbfs: Option<f64>,
}

/// Feed audio in blocks, then ask for the report.
pub struct LoudnessMeter {
    filters: Vec<[Biquad; 2]>,
    /// How much each channel counts.
    weights: Vec<f64>,
    hop: usize,
    filled: usize,
    energy: Vec<f64>,
    /// Weighted mean square of every 100 ms piece, summed over channels.
    pieces: Vec<f64>,
}

/// Longest programme measured: a day of 100 ms pieces.
const MAX_PIECES: usize = 864_000;

impl LoudnessMeter {
    /// A meter for mono, stereo or 5.1 in the WAV order L R C LFE Ls Rs.
    pub fn new(sample_rate: u32, channels: usize) -> Self {
        let channels = channels.clamp(1, 8);
        let weights = (0..channels).map(|c| Self::weight(c, channels)).collect();
        Self::with_weights(sample_rate, weights)
    }

    /// A meter for any set of channels, given how much each one counts (ITU-R BS.1770-4: 1.41
    /// beside the listener, 0 for the LFE, 1 for the rest). At most 32 channels.
    pub fn with_weights(sample_rate: u32, mut weights: Vec<f64>) -> Self {
        weights.truncate(32);
        if weights.is_empty() {
            weights.push(1.0);
        }
        let rate = f64::from(sample_rate.clamp(8_000, 768_000));
        let channels = weights.len();
        let [shelf, highpass] = k_weighting(rate);
        Self {
            filters: vec![[Biquad::new(shelf), Biquad::new(highpass)]; channels],
            hop: (rate / 10.0).round() as usize,
            filled: 0,
            energy: vec![0.0; channels],
            pieces: Vec::new(),
            weights,
        }
    }

    /// The channel weights of BS.1770: surrounds count 1.41 and an LFE channel is left out, with
    /// channels in the WAV order L R C LFE Ls Rs.
    fn weight(channel: usize, channels: usize) -> f64 {
        match (channels, channel) {
            (6, 3) => 0.0,
            (6, 4 | 5) | (5, 3 | 4) => 1.41,
            _ => 1.0,
        }
    }

    pub fn push(&mut self, channels: &[&[f32]]) {
        let count = self.filters.len();
        let frames = channels
            .iter()
            .take(count)
            .map(|c| c.len())
            .min()
            .unwrap_or(0);
        for i in 0..frames {
            for (ch, data) in channels.iter().take(count).enumerate() {
                let x = f64::from(crate::finite(data.get(i).copied().unwrap_or(0.0)));
                if let Some([shelf, highpass]) = self.filters.get_mut(ch) {
                    let y = highpass.step(shelf.step(x));
                    if let Some(e) = self.energy.get_mut(ch) {
                        *e += y * y;
                    }
                }
            }
            self.filled += 1;
            if self.filled == self.hop {
                let sum: f64 = self
                    .energy
                    .iter()
                    .enumerate()
                    .zip(&self.weights)
                    .map(|((_, e), weight)| weight * e / self.hop as f64)
                    .sum();
                if self.pieces.len() < MAX_PIECES {
                    self.pieces.push(sum);
                }
                self.energy.fill(0.0);
                self.filled = 0;
            }
        }
    }

    /// Mean energy of each window of `pieces` 100 ms pieces, moving one piece at a time.
    fn windows(&self, pieces: usize) -> impl Iterator<Item = f64> + '_ {
        self.pieces
            .windows(pieces)
            .map(move |w| w.iter().sum::<f64>() / pieces as f64)
    }

    /// Loudness of the last 400 ms.
    pub fn momentary_lufs(&self) -> Option<f64> {
        self.recent(4)
    }

    /// Loudness of the last 3 s.
    pub fn short_term_lufs(&self) -> Option<f64> {
        self.recent(30)
    }

    fn recent(&self, pieces: usize) -> Option<f64> {
        let start = self.pieces.len().checked_sub(pieces)?;
        let sum: f64 = self.pieces.get(start..)?.iter().sum();
        Some(energy_to_lufs(sum / pieces as f64)).filter(|v| v.is_finite())
    }

    /// Integrated loudness with the absolute (-70 LUFS) and relative (-10 LU) gates.
    pub fn integrated_lufs(&self) -> Option<f64> {
        let absolute = lufs_to_energy(-70.0);
        let gated = |threshold: f64| {
            let (sum, n) = self
                .windows(4)
                .filter(|&e| e > threshold)
                .fold((0.0, 0u64), |(s, n), e| (s + e, n + 1));
            (n > 0).then_some(sum / n as f64)
        };
        let relative = gated(absolute)? * 0.1;
        gated(relative.max(absolute)).map(energy_to_lufs)
    }

    fn range_lu(&self) -> Option<f64> {
        let absolute = lufs_to_energy(-70.0);
        let mut values: Vec<f64> = self.windows(30).filter(|&e| e > absolute).collect();
        if values.is_empty() {
            return None;
        }
        let relative = values.iter().sum::<f64>() / values.len() as f64 * 0.01;
        values.retain(|&e| e > relative);
        values.sort_by(f64::total_cmp);
        let last = values.len().checked_sub(1)?;
        let at = |p: f64| values.get((last as f64 * p).round() as usize).copied();
        Some(energy_to_lufs(at(0.95)?) - energy_to_lufs(at(0.10)?))
    }

    pub fn report(&self) -> LoudnessReport {
        let max = |pieces| {
            self.windows(pieces)
                .map(energy_to_lufs)
                .filter(|v| v.is_finite())
                .max_by(f64::total_cmp)
        };
        LoudnessReport {
            integrated_lufs: self.integrated_lufs(),
            momentary_max_lufs: max(4),
            short_term_max_lufs: max(30),
            range_lu: self.range_lu(),
            true_peak_dbtp: None,
            sample_peak_dbfs: None,
        }
    }
}

const OVERSAMPLE: usize = 4;
const TAPS: usize = 12;

/// The largest magnitude of the signal between its samples, as a linear value, found by
/// interpolating four times with a windowed-sinc filter.
pub fn true_peak(signal: &[f32]) -> f32 {
    let mut phases = [[0.0f32; TAPS]; OVERSAMPLE];
    for (p, taps) in phases.iter_mut().enumerate() {
        let frac = p as f64 / OVERSAMPLE as f64;
        for (k, tap) in taps.iter_mut().enumerate() {
            let t = k as f64 - (TAPS / 2 - 1) as f64 - frac;
            let sinc = if t == 0.0 {
                1.0
            } else {
                (PI * t).sin() / (PI * t)
            };
            let window = 0.5 + 0.5 * (PI * t / (TAPS / 2) as f64).cos();
            *tap = (sinc * window) as f32;
        }
        let sum: f32 = taps.iter().sum();
        for tap in taps.iter_mut() {
            *tap /= sum;
        }
    }
    let mut peak = signal
        .iter()
        .fold(0.0f32, |m, &x| m.max(crate::finite(x).abs()));
    let before = TAPS / 2 - 1;
    for i in 0..signal.len() {
        for taps in phases.iter().skip(1) {
            let mut y = 0.0;
            for (k, tap) in taps.iter().enumerate() {
                let at = (i + k).checked_sub(before);
                let x = at.and_then(|at| signal.get(at)).copied().unwrap_or(0.0);
                y += crate::finite(x) * tap;
            }
            peak = peak.max(y.abs());
        }
    }
    peak
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::sine;

    fn integrated(rate: u32, freq: f32, level_db: f32, seconds: u32) -> f64 {
        let tone = sine(
            freq,
            crate::db_to_gain(level_db),
            rate as f32,
            (rate * seconds) as usize,
        );
        let mut meter = LoudnessMeter::new(rate, 2);
        for block in tone.chunks(1_000) {
            meter.push(&[block, block]);
        }
        meter.integrated_lufs().unwrap_or(f64::NAN)
    }

    /// EBU Tech 3341 case 1: a stereo 1 kHz sine at -23 dBFS reads -23 LUFS.
    #[test]
    fn a_stereo_tone_reads_its_level() {
        for rate in [44_100, 48_000, 96_000] {
            let lufs = integrated(rate, 1_000.0, -23.0, 20);
            assert!((lufs - -23.0).abs() < 0.1, "{rate}: {lufs}");
        }
        let lufs = integrated(48_000, 1_000.0, -33.0, 20);
        assert!((lufs - -33.0).abs() < 0.1, "{lufs}");
    }

    /// EBU Tech 3341 case 3: quiet parts around the programme are gated out.
    #[test]
    fn gating_ignores_the_quiet_parts() {
        let rate = 48_000;
        let tone = |db: f32, s: u32| {
            sine(
                1_000.0,
                crate::db_to_gain(db),
                rate as f32,
                (rate * s) as usize,
            )
        };
        let mut meter = LoudnessMeter::new(rate, 2);
        for part in [tone(-36.0, 10), tone(-23.0, 60), tone(-36.0, 10)] {
            meter.push(&[&part, &part]);
        }
        let lufs = meter.integrated_lufs().unwrap_or(f64::NAN);
        assert!((lufs - -23.0).abs() < 0.1, "{lufs}");
    }

    #[test]
    fn silence_has_no_loudness() {
        let mut meter = LoudnessMeter::new(48_000, 1);
        meter.push(&[&vec![0.0; 96_000]]);
        assert_eq!(meter.report().integrated_lufs, None);
        assert_eq!(meter.report().momentary_max_lufs, None);
    }

    #[test]
    fn true_peak_sees_between_the_samples() {
        // A sine at a quarter of the rate, sampled 45 degrees off its crests.
        let signal: Vec<f32> = (0..1_000)
            .map(|i| (core::f32::consts::FRAC_PI_2 * i as f32 + core::f32::consts::FRAC_PI_4).sin())
            .collect();
        let sample_peak = crate::test_signals::peak(&signal);
        assert!(sample_peak < 0.71);
        let peak = true_peak(&signal);
        assert!((0.98..1.03).contains(&peak), "{peak}");
    }
}
