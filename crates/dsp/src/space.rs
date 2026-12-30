// SPDX-License-Identifier: MIT OR Apache-2.0
//! Delay and reverb.

use crate::{finite, flush};

/// A stereo delay with feedback, a damping low-pass in the loop and ping-pong.
#[derive(Clone, Debug)]
pub struct Delay {
    sample_rate: f32,
    lines: [Vec<f32>; 2],
    write: usize,
    pub time_samples: usize,
    pub feedback: f32,
    pub mix: f32,
    pub ping_pong: bool,
    damp: f32,
    state: [f32; 2],
}

impl Delay {
    pub const MAX_SECONDS: f32 = 4.0;

    pub fn new(sample_rate: f32) -> Self {
        let size = ((sample_rate * Self::MAX_SECONDS) as usize).clamp(2, 1 << 23);
        let mut this = Self {
            sample_rate,
            lines: [vec![0.0; size], vec![0.0; size]],
            write: 0,
            time_samples: 1,
            feedback: 0.35,
            mix: 0.25,
            ping_pong: false,
            damp: 0.0,
            state: [0.0; 2],
        };
        this.set_time_ms(375.0);
        this.set_damping_hz(8_000.0);
        this
    }

    pub fn set_time_ms(&mut self, ms: f32) {
        let max = self.lines[0].len() - 1;
        self.time_samples = ((ms.max(0.0) / 1000.0 * self.sample_rate) as usize).clamp(1, max);
    }

    pub fn set_damping_hz(&mut self, hz: f32) {
        let hz = hz.clamp(100.0, self.sample_rate * 0.45);
        self.damp = (-core::f32::consts::TAU * hz / self.sample_rate).exp();
    }

    /// Samples until the echoes fall 60 dB.
    pub fn tail(&self) -> usize {
        let fb = self.feedback.clamp(0.0, 0.95);
        let echoes = if fb > 0.001 {
            (0.001f32.ln() / fb.ln()).ceil() as usize
        } else {
            1
        };
        self.time_samples.saturating_mul(echoes.min(1_000))
    }

    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.state = [0.0; 2];
        self.write = 0;
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let size = self.lines[0].len();
        let fb = self.feedback.clamp(0.0, 0.95);
        let mix = self.mix.clamp(0.0, 1.0);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let input = [finite(*l), finite(*r)];
            let read = (self.write + size - self.time_samples) % size;
            let mut wet = [0.0f32; 2];
            for ch in 0..2 {
                let out = self.lines[ch][read];
                self.state[ch] = (1.0 - self.damp) * out + self.damp * self.state[ch];
                self.state[ch] = flush(f64::from(self.state[ch])) as f32;
                wet[ch] = self.state[ch];
            }
            let feed = if self.ping_pong {
                [(input[0] + input[1]) * 0.5 + wet[1] * fb, wet[0] * fb]
            } else {
                [input[0] + wet[0] * fb, input[1] + wet[1] * fb]
            };
            for ch in 0..2 {
                self.lines[ch][self.write] = feed[ch];
            }
            self.write = (self.write + 1) % size;
            *l = input[0] * (1.0 - mix) + wet[0] * mix;
            *r = input[1] * (1.0 - mix) + wet[1] * mix;
        }
    }
}

const LINES: usize = 8;
/// Delay lengths in seconds, chosen apart so their echoes do not line up.
const LENGTHS: [f32; LINES] = [
    0.0297, 0.0371, 0.0411, 0.0437, 0.0533, 0.0613, 0.0671, 0.0797,
];
const MAX_SIZE: f32 = 2.0;

/// A feedback delay network of eight lines mixed by a Hadamard matrix (Jot and Chaigne, 1991),
/// with pre-delay, damping and a decay time.
#[derive(Clone, Debug)]
pub struct Reverb {
    sample_rate: f32,
    lines: Vec<Vec<f32>>,
    at: [usize; LINES],
    length: [usize; LINES],
    gain: [f32; LINES],
    low: [f32; LINES],
    damp: f32,
    predelay: Vec<f32>,
    pre_at: usize,
    pre_len: usize,
    size: f32,
    decay: f32,
    pub mix: f32,
}

impl Reverb {
    pub const MAX_PREDELAY_MS: f32 = 250.0;

    pub fn new(sample_rate: f32) -> Self {
        let lines = LENGTHS
            .iter()
            .map(|s| vec![0.0; (s * MAX_SIZE * sample_rate) as usize + 2])
            .collect();
        let mut this = Self {
            sample_rate,
            lines,
            at: [0; LINES],
            length: [1; LINES],
            gain: [0.0; LINES],
            low: [0.0; LINES],
            damp: 0.0,
            predelay: vec![0.0; (Self::MAX_PREDELAY_MS / 1000.0 * sample_rate) as usize + 1],
            pre_at: 0,
            pre_len: 0,
            size: 1.0,
            decay: 1.8,
            mix: 0.25,
        };
        this.update();
        this.set_damping_hz(6_000.0);
        this.set_predelay_ms(15.0);
        this
    }

    pub fn set_size(&mut self, size: f32) {
        self.size = size.clamp(0.25, MAX_SIZE);
        self.update();
    }

    pub fn set_decay(&mut self, seconds: f32) {
        self.decay = seconds.clamp(0.1, 20.0);
        self.update();
    }

    pub fn set_damping_hz(&mut self, hz: f32) {
        let hz = hz.clamp(500.0, self.sample_rate * 0.45);
        self.damp = (-core::f32::consts::TAU * hz / self.sample_rate).exp();
    }

    pub fn set_predelay_ms(&mut self, ms: f32) {
        let max = self.predelay.len() - 1;
        self.pre_len =
            ((ms.clamp(0.0, Self::MAX_PREDELAY_MS) / 1000.0 * self.sample_rate) as usize).min(max);
    }

    pub fn tail(&self) -> usize {
        ((self.decay * self.sample_rate) as usize).saturating_add(self.pre_len)
    }

    fn update(&mut self) {
        for i in 0..LINES {
            let max = self.lines[i].len() - 1;
            let n = ((LENGTHS[i] * self.size * self.sample_rate) as usize).clamp(1, max);
            self.length[i] = n;
            // Each pass through line i must lose its share of 60 dB per `decay` seconds.
            self.gain[i] = 10f32.powf(-3.0 * n as f32 / (self.decay * self.sample_rate));
            self.at[i] %= n;
        }
    }

    pub fn reset(&mut self) {
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.predelay.fill(0.0);
        self.at = [0; LINES];
        self.low = [0.0; LINES];
        self.pre_at = 0;
    }

    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let mix = self.mix.clamp(0.0, 1.0);
        let pre_size = self.predelay.len();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (xl, xr) = (finite(*l), finite(*r));
            self.predelay[self.pre_at] = (xl + xr) * 0.5;
            let input = self.predelay[(self.pre_at + pre_size - self.pre_len) % pre_size];
            self.pre_at = (self.pre_at + 1) % pre_size;

            let mut out = [0.0f32; LINES];
            for i in 0..LINES {
                let v = self.lines[i][self.at[i]];
                self.low[i] = (1.0 - self.damp) * v + self.damp * self.low[i];
                self.low[i] = flush(f64::from(self.low[i])) as f32;
                out[i] = self.low[i] * self.gain[i];
            }
            // Fast Hadamard transform, scaled to keep the energy.
            let mut h = out;
            let mut step = 1;
            while step < LINES {
                let mut i = 0;
                while i < LINES {
                    for j in i..i + step {
                        let (a, b) = (h[j], h[j + step]);
                        h[j] = a + b;
                        h[j + step] = a - b;
                    }
                    i += step * 2;
                }
                step *= 2;
            }
            let scale = 1.0 / (LINES as f32).sqrt();
            for i in 0..LINES {
                self.lines[i][self.at[i]] = input * 0.5 + h[i] * scale;
                self.at[i] = (self.at[i] + 1) % self.length[i];
            }
            let wet_l = out[0] - out[2] + out[4] - out[6];
            let wet_r = out[1] - out[3] + out[5] - out[7];
            *l = xl * (1.0 - mix) + wet_l * mix;
            *r = xr * (1.0 - mix) + wet_r * mix;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gain_to_db;
    use crate::test_signals::peak;

    #[test]
    fn echoes_arrive_on_time_and_shrink_by_the_feedback() {
        let mut delay = Delay::new(48_000.0);
        delay.set_time_ms(10.0);
        delay.set_damping_hz(1e9);
        delay.feedback = 0.5;
        delay.mix = 1.0;
        let mut l = vec![0.0; 2_000];
        l[0] = 1.0;
        let mut r = l.clone();
        delay.process(&mut l, &mut r);
        assert_eq!(peak(&l[..480]), 0.0);
        let first = peak(&l[480..960]);
        let second = peak(&l[960..1_440]);
        assert!(
            first > 0.9 && (second / first - 0.5).abs() < 0.1,
            "{first} {second}"
        );
    }

    #[test]
    fn the_reverb_decays_about_sixty_decibels_in_its_decay_time() {
        let mut reverb = Reverb::new(48_000.0);
        reverb.set_decay(1.0);
        reverb.set_predelay_ms(0.0);
        reverb.set_damping_hz(1e9);
        reverb.mix = 1.0;
        let mut l = vec![0.0; 96_000];
        l[0] = 1.0;
        let mut r = l.clone();
        reverb.process(&mut l, &mut r);
        let energy = |a: &[f32]| (a.iter().map(|x| x * x).sum::<f32>() / a.len() as f32).sqrt();
        let drop = gain_to_db(energy(&l[4_800..9_600])) - gain_to_db(energy(&l[52_800..57_600]));
        assert!((45.0..75.0).contains(&drop), "{drop}");
        assert!(l.iter().all(|x| x.is_finite()));
    }
}
