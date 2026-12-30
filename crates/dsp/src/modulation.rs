// SPDX-License-Identifier: MIT OR Apache-2.0
//! Effects that move: chorus, phaser, auto filter, tremolo and bit crusher.
//!
//! Their low-frequency oscillators count samples from the last reset, so a render gives the same
//! bits whatever the block size. Filter coefficients follow every [`STEP`] samples.

use core::f32::consts::{PI, TAU};

use crate::{Effect, finite};

/// How often a moving filter is designed again.
const STEP: u32 = 16;

/// A sine oscillator that only counts, so it cannot drift with the block size.
#[derive(Clone, Copy, Default)]
struct Lfo {
    phase: f32,
    step: f32,
}

impl Lfo {
    fn rate(&mut self, hz: f32, sample_rate: f32) {
        self.step = (hz / sample_rate.max(1.0)).clamp(0.0, 0.5);
    }

    /// The value now, -1 to 1, at `offset` of a cycle ahead.
    fn at(&self, offset: f32) -> f32 {
        (TAU * (self.phase + offset)).sin()
    }

    fn advance(&mut self) {
        self.phase = (self.phase + self.step).fract();
    }
}

/// Two delayed copies, one per side, whose delay time sways.
pub(crate) struct Chorus {
    sample_rate: f32,
    lines: [Vec<f32>; 2],
    write: usize,
    lfo: Lfo,
    rate_hz: f32,
    depth_ms: f32,
    delay_ms: f32,
    mix: f32,
    spread: f32,
}

const CHORUS_MAX_MS: f32 = 50.0;

impl Chorus {
    pub(crate) fn new(sample_rate: f32) -> Self {
        let rate = sample_rate.clamp(1_000.0, 768_000.0);
        let length = (rate * CHORUS_MAX_MS / 1000.0) as usize + 4;
        Self {
            sample_rate: rate,
            lines: [vec![0.0; length], vec![0.0; length]],
            write: 0,
            lfo: Lfo::default(),
            rate_hz: 0.8,
            depth_ms: 4.0,
            delay_ms: 12.0,
            mix: 0.5,
            spread: 0.6,
        }
    }
}

impl Effect for Chorus {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.rate_hz = value,
            1 => self.depth_ms = value,
            2 => self.delay_ms = value,
            3 => self.mix = value / 100.0,
            4 => self.spread = value / 100.0,
            _ => {}
        }
        self.lfo.rate(self.rate_hz, self.sample_rate);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let length = self.lines[0].len();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let dry = [finite(*l), finite(*r)];
            let offsets = [0.0, 0.25 * self.spread];
            let mut wet = [0.0f32; 2];
            for ((line, out), (x, offset)) in self
                .lines
                .iter_mut()
                .zip(wet.iter_mut())
                .zip(dry.iter().zip(offsets))
            {
                if let Some(slot) = line.get_mut(self.write) {
                    *slot = *x;
                }
                let ms = (self.delay_ms + self.depth_ms * 0.5 * (1.0 + self.lfo.at(offset)))
                    .clamp(0.1, CHORUS_MAX_MS - 0.1);
                let behind = ms / 1000.0 * self.sample_rate;
                let whole = behind.floor();
                let part = behind - whole;
                let at = |n: usize| {
                    line.get((self.write + length - n % length) % length)
                        .copied()
                        .unwrap_or(0.0)
                };
                let n = whole as usize;
                *out = at(n) * (1.0 - part) + at(n + 1) * part;
            }
            self.write = (self.write + 1) % length.max(1);
            self.lfo.advance();
            *l = dry[0] * (1.0 - self.mix) + wet[0] * self.mix;
            *r = dry[1] * (1.0 - self.mix) + wet[1] * self.mix;
        }
    }

    fn tail(&self) -> usize {
        self.lines[0].len()
    }

    fn reset(&mut self) {
        for line in &mut self.lines {
            line.fill(0.0);
        }
        self.write = 0;
        self.lfo.phase = 0.0;
    }
}

const STAGES: usize = 6;

/// Six swept all-pass stages mixed with the dry signal, which carves moving notches.
pub(crate) struct Phaser {
    sample_rate: f32,
    lfo: Lfo,
    rate_hz: f32,
    depth: f32,
    center_hz: f32,
    feedback: f32,
    mix: f32,
    coefficient: [f32; 2],
    memory: [[(f32, f32); STAGES]; 2],
    last: [f32; 2],
    count: u32,
}

impl Phaser {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.clamp(1_000.0, 768_000.0),
            lfo: Lfo::default(),
            rate_hz: 0.4,
            depth: 0.7,
            center_hz: 700.0,
            feedback: 0.4,
            mix: 0.5,
            coefficient: [0.0; 2],
            memory: [[(0.0, 0.0); STAGES]; 2],
            last: [0.0; 2],
            count: 0,
        }
    }
}

impl Effect for Phaser {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.rate_hz = value,
            1 => self.depth = value / 100.0,
            2 => self.center_hz = value,
            3 => self.feedback = value / 100.0,
            4 => self.mix = value / 100.0,
            _ => {}
        }
        self.lfo.rate(self.rate_hz, self.sample_rate);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.count == 0 {
                for (side, c) in self.coefficient.iter_mut().enumerate() {
                    let sweep = self.lfo.at(side as f32 * 0.25) * self.depth * 2.0;
                    let hz =
                        (self.center_hz * 2f32.powf(sweep)).clamp(20.0, self.sample_rate * 0.45);
                    let t = (PI * hz / self.sample_rate).tan();
                    *c = (t - 1.0) / (t + 1.0);
                }
            }
            self.count = (self.count + 1) % STEP;
            self.lfo.advance();
            for (side, x) in [l, r].into_iter().enumerate() {
                let dry = finite(*x);
                let (Some(a), Some(memory), Some(last)) = (
                    self.coefficient.get(side).copied(),
                    self.memory.get_mut(side),
                    self.last.get_mut(side),
                ) else {
                    continue;
                };
                let mut y = dry + *last * self.feedback * 0.95;
                for (x1, y1) in memory.iter_mut() {
                    let out = a * y + *x1 - a * *y1;
                    *x1 = y;
                    *y1 = finite(out);
                    y = *y1;
                }
                *last = y.clamp(-16.0, 16.0);
                *x = dry * (1.0 - self.mix) + y * self.mix;
            }
        }
    }

    fn reset(&mut self) {
        self.memory = [[(0.0, 0.0); STAGES]; 2];
        self.last = [0.0; 2];
        self.lfo.phase = 0.0;
        self.count = 0;
    }
}

/// A resonant low-pass whose cut-off sways.
pub(crate) struct AutoFilter {
    sample_rate: f32,
    lfo: Lfo,
    rate_hz: f32,
    depth_oct: f32,
    cutoff_hz: f32,
    resonance: f32,
    mix: f32,
    g: f32,
    state: [(f32, f32); 2],
    count: u32,
}

impl AutoFilter {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.clamp(1_000.0, 768_000.0),
            lfo: Lfo::default(),
            rate_hz: 0.5,
            depth_oct: 2.0,
            cutoff_hz: 800.0,
            resonance: 0.4,
            mix: 1.0,
            g: 0.0,
            state: [(0.0, 0.0); 2],
            count: 0,
        }
    }
}

impl Effect for AutoFilter {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.rate_hz = value,
            1 => self.depth_oct = value,
            2 => self.cutoff_hz = value,
            3 => self.resonance = value / 100.0,
            4 => self.mix = value / 100.0,
            _ => {}
        }
        self.lfo.rate(self.rate_hz, self.sample_rate);
        self.count = 0;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let k = 2.0 - 1.9 * self.resonance.clamp(0.0, 0.95) / 0.95;
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.count == 0 {
                let hz = (self.cutoff_hz * 2f32.powf(self.lfo.at(0.0) * self.depth_oct))
                    .clamp(20.0, self.sample_rate * 0.45);
                self.g = (PI * hz / self.sample_rate).tan();
            }
            self.count = (self.count + 1) % STEP;
            self.lfo.advance();
            let g = self.g;
            let a1 = 1.0 / (1.0 + g * (g + k));
            let a2 = g * a1;
            for (x, (low, band)) in [l, r].into_iter().zip(self.state.iter_mut()) {
                let dry = finite(*x);
                let v3 = dry - *low;
                let v1 = a1 * *band + a2 * v3;
                let v2 = *low + a2 * *band + g * a2 * v3;
                *band = finite(2.0 * v1 - *band);
                *low = finite(2.0 * v2 - *low);
                *x = dry * (1.0 - self.mix) + v2 * self.mix;
            }
        }
    }

    fn reset(&mut self) {
        self.state = [(0.0, 0.0); 2];
        self.lfo.phase = 0.0;
        self.count = 0;
    }
}

/// Volume sway; with `pan` on, the sides move against each other.
pub(crate) struct Tremolo {
    sample_rate: f32,
    lfo: Lfo,
    rate_hz: f32,
    depth: f32,
    shape: f32,
    pan: bool,
}

impl Tremolo {
    pub(crate) fn new(sample_rate: f32) -> Self {
        Self {
            sample_rate: sample_rate.clamp(1_000.0, 768_000.0),
            lfo: Lfo::default(),
            rate_hz: 5.0,
            depth: 0.6,
            shape: 0.0,
            pan: false,
        }
    }
}

impl Effect for Tremolo {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.rate_hz = value,
            1 => self.depth = value / 100.0,
            2 => self.shape = value / 100.0,
            3 => self.pan = value >= 0.5,
            _ => {}
        }
        self.lfo.rate(self.rate_hz, self.sample_rate);
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        // From a sine towards a square by driving it into a soft clipper.
        let drive = 1.0 + self.shape * 12.0;
        let norm = 1.0 / drive.tanh();
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let wave = (self.lfo.at(0.0) * drive).tanh() * norm;
            self.lfo.advance();
            let gain = |w: f32| 1.0 - self.depth * 0.5 * (1.0 + w);
            *l = finite(*l) * gain(wave);
            *r = finite(*r) * gain(if self.pan { -wave } else { wave });
        }
    }

    fn reset(&mut self) {
        self.lfo.phase = 0.0;
    }
}

/// Fewer bits and a lower sample rate, for grit.
#[derive(Default)]
pub(crate) struct Bitcrusher {
    bits: f32,
    every: u32,
    mix: f32,
    held: [f32; 2],
    count: u32,
}

impl Effect for Bitcrusher {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.bits = value,
            1 => self.every = value.round().clamp(1.0, 64.0) as u32,
            2 => self.mix = value / 100.0,
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let steps = 2f32.powf(self.bits.clamp(1.0, 16.0) - 1.0);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let dry = [finite(*l), finite(*r)];
            if self.count == 0 {
                self.held = dry.map(|x| (x * steps).round() / steps);
            }
            self.count = (self.count + 1) % self.every.max(1);
            *l = dry[0] * (1.0 - self.mix) + self.held[0] * self.mix;
            *r = dry[1] * (1.0 - self.mix) + self.held[1] * self.mix;
        }
    }

    fn reset(&mut self) {
        self.held = [0.0; 2];
        self.count = 0;
    }
}

#[cfg(test)]
mod tests {
    use crate::test_signals::{peak, sine};
    use crate::{EffectKind, create};

    const MOVING: [EffectKind; 5] = [
        EffectKind::Chorus,
        EffectKind::Phaser,
        EffectKind::AutoFilter,
        EffectKind::Tremolo,
        EffectKind::Bitcrusher,
    ];

    #[test]
    fn moving_effects_change_the_sound_and_do_not_depend_on_the_block_size() {
        let input = sine(330.0, 0.5, 48_000.0, 48_000);
        for kind in MOVING {
            let render = |block: usize| {
                let mut effect = create(kind, 48_000.0);
                let (mut l, mut r) = (input.clone(), input.clone());
                for (a, b) in l.chunks_mut(block).zip(r.chunks_mut(block)) {
                    effect.process(a, b);
                }
                (l, r)
            };
            let (l, r) = render(48_000);
            assert!(l != input, "{} did nothing", kind.id());
            assert!(peak(&l) <= 4.0 && peak(&r) <= 4.0, "{}", kind.id());
            assert_eq!(render(77), (l, r), "{}", kind.id());
        }
    }

    #[test]
    fn a_full_depth_tremolo_reaches_silence_and_full_scale() {
        let mut tremolo = create(EffectKind::Tremolo, 48_000.0);
        tremolo.set(1, 100.0);
        let (mut l, mut r) = (vec![0.5; 48_000], vec![0.5; 48_000]);
        tremolo.process(&mut l, &mut r);
        let low = l.iter().fold(f32::MAX, |m, x| m.min(x.abs()));
        assert!(low < 1e-3 && peak(&l) > 0.499);
    }

    #[test]
    fn a_crusher_holds_and_quantises() {
        let mut crusher = create(EffectKind::Bitcrusher, 48_000.0);
        crusher.set(0, 2.0);
        crusher.set(1, 8.0);
        let mut l = sine(1_000.0, 0.9, 48_000.0, 64);
        let mut r = l.clone();
        crusher.process(&mut l, &mut r);
        assert!(l.chunks(8).all(|c| c.iter().all(|x| *x == c[0])));
        assert!(l.iter().all(|x| (x * 2.0).fract() == 0.0));
    }
}
