// SPDX-License-Identifier: MIT OR Apache-2.0
//! Compressor, look-ahead limiter and gate. Stereo detection is linked, so the image never moves.

use crate::{db_to_gain, finite, gain_to_db, time_coefficient};

/// A feed-forward compressor with a soft knee, detecting on the louder channel's peak and
/// smoothing the gain reduction in decibels (Giannoulis, Massberg and Reiss, JAES 2012).
#[derive(Clone, Debug)]
pub struct Compressor {
    sample_rate: f32,
    pub threshold_db: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub makeup_db: f32,
    pub mix: f32,
    attack: f32,
    release: f32,
    reduction_db: f32,
}

impl Compressor {
    pub fn new(sample_rate: f32) -> Self {
        let mut this = Self {
            sample_rate,
            threshold_db: -18.0,
            ratio: 4.0,
            knee_db: 6.0,
            makeup_db: 0.0,
            mix: 1.0,
            attack: 0.0,
            release: 0.0,
            reduction_db: 0.0,
        };
        this.set_times(10.0, 120.0);
        this
    }

    pub fn set_attack(&mut self, ms: f32) {
        self.attack = time_coefficient(ms.clamp(0.0, 500.0) / 1000.0, self.sample_rate);
    }

    pub fn set_release(&mut self, ms: f32) {
        self.release = time_coefficient(ms.clamp(1.0, 5_000.0) / 1000.0, self.sample_rate);
    }

    pub fn set_times(&mut self, attack_ms: f32, release_ms: f32) {
        self.set_attack(attack_ms);
        self.set_release(release_ms);
    }

    /// The output level for an input level, before make-up gain.
    pub fn curve_db(&self, level_db: f32) -> f32 {
        let ratio = self.ratio.max(1.0);
        let over = level_db - self.threshold_db;
        let knee = self.knee_db.max(0.0);
        if 2.0 * over < -knee {
            level_db
        } else if 2.0 * over.abs() <= knee && knee > 0.0 {
            level_db + (1.0 / ratio - 1.0) * (over + knee / 2.0).powi(2) / (2.0 * knee)
        } else {
            self.threshold_db + over / ratio
        }
    }

    /// The gain reduction applied last, in decibels (zero or negative).
    pub fn reduction_db(&self) -> f32 {
        self.reduction_db
    }

    pub fn reset(&mut self) {
        self.reduction_db = 0.0;
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let makeup = db_to_gain(self.makeup_db);
        let mix = self.mix.clamp(0.0, 1.0);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (xl, xr) = (finite(*l), finite(*r));
            let level = gain_to_db(xl.abs().max(xr.abs()));
            let target = self.curve_db(level) - level;
            let c = if target < self.reduction_db {
                self.attack
            } else {
                self.release
            };
            self.reduction_db = c * self.reduction_db + (1.0 - c) * target;
            let gain = db_to_gain(self.reduction_db) * makeup;
            *l = xl * (1.0 - mix) + xl * gain * mix;
            *r = xr * (1.0 - mix) + xr * gain * mix;
        }
    }
}

/// A brick-wall limiter: it looks ahead, so no sample ever passes the ceiling.
///
/// The gain each sample needs is held down over the look-ahead window (sliding minimum), released
/// smoothly, and then averaged over the window, so the reduction arrives before the peak does.
#[derive(Clone, Debug)]
pub struct Limiter {
    sample_rate: f32,
    pub ceiling_db: f32,
    release: f32,
    delay: Vec<(f32, f32)>,
    write: usize,
    // Sliding minimum as a ring holding (index, gain) in increasing gain order.
    queue: Vec<(u64, f32)>,
    head: usize,
    len: usize,
    count: u64,
    released: f32,
    window: Vec<f32>,
    window_at: usize,
    window_sum: f64,
}

impl Limiter {
    /// Look-ahead in milliseconds.
    pub const LOOKAHEAD_MS: f32 = 3.0;

    pub fn new(sample_rate: f32) -> Self {
        let look = ((Self::LOOKAHEAD_MS / 1000.0 * sample_rate) as usize).clamp(1, 1 << 14);
        let mut this = Self {
            sample_rate,
            ceiling_db: -0.3,
            release: 0.0,
            delay: vec![(0.0, 0.0); look],
            write: 0,
            queue: vec![(0, 1.0); look + 1],
            head: 0,
            len: 0,
            count: 0,
            released: 1.0,
            window: vec![1.0; look],
            window_at: 0,
            window_sum: look as f64,
        };
        this.set_release(80.0);
        this
    }

    pub fn set_release(&mut self, ms: f32) {
        self.release = time_coefficient(ms.clamp(1.0, 2_000.0) / 1000.0, self.sample_rate);
    }

    pub fn latency(&self) -> usize {
        self.delay.len()
    }

    pub fn reset(&mut self) {
        self.delay.fill((0.0, 0.0));
        self.write = 0;
        self.head = 0;
        self.len = 0;
        self.count = 0;
        self.released = 1.0;
        self.window.fill(1.0);
        self.window_at = 0;
        self.window_sum = self.window.len() as f64;
    }

    fn minimum(&mut self, gain: f32) -> f32 {
        let cap = self.queue.len();
        let span = self.delay.len() as u64;
        // Drop what is larger than the newcomer: it can never be the minimum again.
        while self.len > 0 {
            let back = (self.head + self.len - 1) % cap;
            if self.queue.get(back).is_some_and(|e| e.1 >= gain) {
                self.len -= 1;
            } else {
                break;
            }
        }
        // Drop what left the window.
        while self.len > 0
            && self
                .queue
                .get(self.head)
                .is_some_and(|e| e.0 + span < self.count)
        {
            self.head = (self.head + 1) % cap;
            self.len -= 1;
        }
        let at = (self.head + self.len) % cap;
        if let Some(slot) = self.queue.get_mut(at) {
            *slot = (self.count, gain);
        }
        self.len += 1;
        self.queue.get(self.head).map_or(gain, |e| e.1)
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let ceiling = db_to_gain(self.ceiling_db.min(0.0));
        let look = self.delay.len();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (xl, xr) = (finite(*l), finite(*r));
            let peak = xl.abs().max(xr.abs());
            let needed = if peak > ceiling { ceiling / peak } else { 1.0 };
            let held = self.minimum(needed);
            self.count += 1;
            // Falls at once, rises with the release time; never above `held`.
            self.released = if held < self.released {
                held
            } else {
                held - (held - self.released) * self.release
            };
            if let Some(slot) = self.window.get_mut(self.window_at) {
                self.window_sum += f64::from(self.released) - f64::from(*slot);
                *slot = self.released;
            }
            self.window_at = (self.window_at + 1) % look;
            if self.window_at == 0 {
                // Recompute once per turn so rounding cannot build up.
                self.window_sum = self.window.iter().map(|&g| f64::from(g)).sum();
            }
            let gain = (self.window_sum / look as f64) as f32;
            let (dl, dr) = self.delay.get(self.write).copied().unwrap_or((0.0, 0.0));
            if let Some(slot) = self.delay.get_mut(self.write) {
                *slot = (xl, xr);
            }
            self.write = (self.write + 1) % look;
            *l = (dl * gain).clamp(-ceiling, ceiling);
            *r = (dr * gain).clamp(-ceiling, ceiling);
        }
    }
}

/// A noise gate with attack, hold and release.
#[derive(Clone, Debug)]
pub struct Gate {
    sample_rate: f32,
    pub threshold_db: f32,
    pub range_db: f32,
    attack: f32,
    release: f32,
    hold: u32,
    held: u32,
    gain: f32,
    envelope: f32,
    detector_release: f32,
}

impl Gate {
    pub fn new(sample_rate: f32) -> Self {
        let mut this = Self {
            sample_rate,
            threshold_db: -40.0,
            range_db: -80.0,
            attack: 0.0,
            release: 0.0,
            hold: 0,
            held: 0,
            gain: 0.0,
            envelope: 0.0,
            detector_release: time_coefficient(0.01, sample_rate),
        };
        this.set_attack(1.0);
        this.set_hold(20.0);
        this.set_release(100.0);
        this
    }

    pub fn set_attack(&mut self, ms: f32) {
        self.attack = time_coefficient(ms.clamp(0.0, 500.0) / 1000.0, self.sample_rate);
    }

    pub fn set_hold(&mut self, ms: f32) {
        self.hold = (ms.clamp(0.0, 2_000.0) / 1000.0 * self.sample_rate) as u32;
    }

    pub fn set_release(&mut self, ms: f32) {
        self.release = time_coefficient(ms.clamp(1.0, 5_000.0) / 1000.0, self.sample_rate);
    }

    pub fn reset(&mut self) {
        self.gain = 0.0;
        self.envelope = 0.0;
        self.held = 0;
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let threshold = db_to_gain(self.threshold_db);
        let floor = db_to_gain(self.range_db);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (xl, xr) = (finite(*l), finite(*r));
            let peak = xl.abs().max(xr.abs());
            self.envelope = peak.max(self.envelope * self.detector_release);
            let target = if self.envelope >= threshold {
                self.held = self.hold;
                1.0
            } else if self.held > 0 {
                self.held -= 1;
                1.0
            } else {
                floor
            };
            let c = if target > self.gain {
                self.attack
            } else {
                self.release
            };
            self.gain = c * self.gain + (1.0 - c) * target;
            *l = xl * self.gain;
            *r = xr * self.gain;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::{peak, sine};

    #[test]
    fn the_compressor_reaches_its_static_curve() {
        let mut comp = Compressor::new(48_000.0);
        comp.threshold_db = -20.0;
        comp.ratio = 4.0;
        comp.knee_db = 0.0;
        comp.set_times(0.0, 3_000.0);
        let mut l = sine(1_000.0, db_to_gain(-8.0), 48_000.0, 48_000);
        let mut r = l.clone();
        comp.process(&mut l, &mut r);
        // 12 dB over at 4:1 leaves 3 dB over: -17 dB. The peak detector with a slow release holds
        // the peak value.
        let out = gain_to_db(peak(&l[40_000..]));
        assert!((out - -17.0).abs() < 0.2, "{out}");
    }

    #[test]
    fn the_knee_is_continuous() {
        let mut comp = Compressor::new(48_000.0);
        comp.knee_db = 12.0;
        let mut last = comp.curve_db(-60.0);
        for i in 1..=6_000 {
            let level = -60.0 + i as f32 * 0.01;
            let out = comp.curve_db(level);
            assert!(out >= last - 1e-4 && out - last < 0.02, "at {level}");
            last = out;
        }
    }

    #[test]
    fn the_limiter_never_passes_its_ceiling_and_delays_by_its_latency() {
        let mut limiter = Limiter::new(48_000.0);
        limiter.ceiling_db = -1.0;
        let ceiling = db_to_gain(-1.0);
        let mut l = sine(220.0, 3.0, 48_000.0, 24_000);
        l[12_000] = 20.0;
        let mut r = vec![0.0; l.len()];
        limiter.process(&mut l, &mut r);
        assert!(peak(&l) <= ceiling + 1e-6, "{}", peak(&l));
        assert!(peak(&l[..limiter.latency()]) == 0.0);

        // Below the ceiling it passes the signal unchanged, only later.
        limiter.reset();
        let clean = sine(220.0, 0.25, 48_000.0, 4_800);
        let mut l = clean.clone();
        let mut r = clean.clone();
        limiter.process(&mut l, &mut r);
        let d = limiter.latency();
        for i in d..l.len() {
            assert!((l[i] - clean[i - d]).abs() < 1e-6);
        }
    }

    #[test]
    fn the_gate_silences_noise_and_lets_signal_through() {
        let mut gate = Gate::new(48_000.0);
        gate.threshold_db = -30.0;
        let mut l = sine(500.0, db_to_gain(-50.0), 48_000.0, 24_000);
        let mut r = l.clone();
        gate.process(&mut l, &mut r);
        assert!(peak(&l[12_000..]) < db_to_gain(-90.0));
        let mut l = sine(500.0, db_to_gain(-10.0), 48_000.0, 24_000);
        let mut r = l.clone();
        gate.process(&mut l, &mut r);
        assert!((gain_to_db(peak(&l[12_000..])) - -10.0).abs() < 0.1);
    }
}
