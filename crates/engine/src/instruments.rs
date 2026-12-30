// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda's built-in instruments: a polyphonic synthesiser, a sample player and a synthesised drum
//! kit. Every voice is made up front, and noise is seeded from the note, so a render always comes
//! out the same.

use std::collections::BTreeMap;
use std::sync::Arc;

use onda_dsp::{ParamInfo, db_to_gain};
use onda_media::AudioData;
use onda_project::InstrumentKind;

pub const VOICES: usize = 32;

const SYNTH: [ParamInfo; 8] = [
    ParamInfo::linear("wave", "Waveform", "", (0.0, 3.0), 0.0),
    ParamInfo::log("attack_ms", "Attack", "ms", (0.5, 5_000.0), 4.0),
    ParamInfo::log("decay_ms", "Decay", "ms", (1.0, 5_000.0), 180.0),
    ParamInfo::linear("sustain", "Sustain", "%", (0.0, 100.0), 70.0),
    ParamInfo::log("release_ms", "Release", "ms", (1.0, 8_000.0), 220.0),
    ParamInfo::log("cutoff_hz", "Cutoff", "Hz", (40.0, 20_000.0), 6_000.0),
    ParamInfo::linear("resonance", "Resonance", "%", (0.0, 95.0), 15.0),
    ParamInfo::linear("gain_db", "Gain", "dB", (-48.0, 12.0), -12.0),
];

const SAMPLER: [ParamInfo; 4] = [
    ParamInfo::linear("root", "Root note", "", (0.0, 127.0), 60.0),
    ParamInfo::log("attack_ms", "Attack", "ms", (0.5, 5_000.0), 1.0),
    ParamInfo::log("release_ms", "Release", "ms", (1.0, 8_000.0), 80.0),
    ParamInfo::linear("gain_db", "Gain", "dB", (-48.0, 12.0), 0.0),
];

const DRUMS: [ParamInfo; 3] = [
    ParamInfo::linear("tune", "Tune", "st", (-12.0, 12.0), 0.0),
    ParamInfo::linear("decay", "Decay", "%", (25.0, 300.0), 100.0),
    ParamInfo::linear("gain_db", "Gain", "dB", (-48.0, 12.0), -6.0),
];

/// The settings an instrument has.
pub fn instrument_params(kind: InstrumentKind) -> &'static [ParamInfo] {
    match kind {
        InstrumentKind::Synth => &SYNTH,
        InstrumentKind::Sampler => &SAMPLER,
        InstrumentKind::Drums => &DRUMS,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Idle,
    Attack,
    Decay,
    Release,
}

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    stage: Stage,
    pitch: u8,
    velocity: f32,
    level: f32,
    /// Oscillator phase 0..1, or the position in a sample.
    phase: f64,
    step: f64,
    age: u64,
    time: u32,
    noise: u32,
    low: f32,
    band: f32,
}

#[derive(Clone, Copy, Debug)]
struct Envelope {
    attack: f32,
    decay: f32,
    sustain: f32,
    release: f32,
}

#[derive(Debug)]
pub(crate) struct Instrument {
    kind: InstrumentKind,
    rate: f32,
    values: [f32; 8],
    voices: [Voice; VOICES],
    sample: Option<Arc<AudioData>>,
    counter: u64,
}

/// A correction that removes most of the aliasing of a hard edge (two-sample PolyBLEP).
fn poly_blep(phase: f64, step: f64) -> f64 {
    if phase < step {
        let t = phase / step;
        t + t - t * t - 1.0
    } else if phase > 1.0 - step {
        let t = (phase - 1.0) / step;
        t * t + t + t + 1.0
    } else {
        0.0
    }
}

fn frequency(pitch: f32) -> f32 {
    440.0 * 2f32.powf((pitch - 69.0) / 12.0)
}

impl Instrument {
    pub fn new(
        kind: InstrumentKind,
        params: &BTreeMap<String, f32>,
        sample: Option<Arc<AudioData>>,
        rate: f32,
    ) -> Self {
        let mut values = [0.0; 8];
        for (value, info) in values.iter_mut().zip(instrument_params(kind)) {
            *value = info.clamp(params.get(info.id).copied().unwrap_or(info.default));
        }
        Self {
            kind,
            rate,
            values,
            voices: [Voice::default(); VOICES],
            sample,
            counter: 0,
        }
    }

    fn value(&self, index: usize) -> f32 {
        self.values.get(index).copied().unwrap_or(0.0)
    }

    /// Carry on with the voices `old` was sounding, if it is the same instrument.
    pub fn adopt(&mut self, old: &mut Instrument) -> bool {
        let same_sample = match (&self.sample, &old.sample) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if self.kind != old.kind || !same_sample {
            return false;
        }
        core::mem::swap(&mut self.voices, &mut old.voices);
        self.counter = old.counter;
        true
    }

    pub fn note_on(&mut self, pitch: u8, velocity: u8, seed: u64) {
        self.counter += 1;
        // A free voice, else the one released longest ago, else the oldest.
        let index = self
            .voices
            .iter()
            .enumerate()
            .min_by_key(|(_, v)| match v.stage {
                Stage::Idle => (0, 0),
                Stage::Release => (1, v.age),
                _ => (2, v.age),
            })
            .map_or(0, |(i, _)| i);
        let age = self.counter;
        let rate = self.rate;
        let root = self.value(0);
        let kind = self.kind;
        let sample_rate = self.sample.as_ref().map_or(0, |s| s.sample_rate);
        let Some(voice) = self.voices.get_mut(index) else {
            return;
        };
        let step = match kind {
            InstrumentKind::Sampler => {
                f64::from(2f32.powf((f32::from(pitch) - root) / 12.0)) * f64::from(sample_rate)
                    / f64::from(rate)
            }
            _ => f64::from(frequency(f32::from(pitch)) / rate),
        };
        *voice = Voice {
            stage: Stage::Attack,
            pitch,
            velocity: f32::from(velocity.min(127)) / 127.0,
            step,
            age,
            // Never zero, which would stop the noise generator.
            noise: (seed.wrapping_mul(2_654_435_761) as u32) | 1,
            ..Voice::default()
        };
    }

    pub fn note_off(&mut self, pitch: u8) {
        // Drum hits play out on their own.
        if self.kind == InstrumentKind::Drums {
            return;
        }
        for voice in &mut self.voices {
            if voice.pitch == pitch && matches!(voice.stage, Stage::Attack | Stage::Decay) {
                voice.stage = Stage::Release;
            }
        }
    }

    pub fn release_all(&mut self) {
        for voice in &mut self.voices {
            if voice.stage != Stage::Idle {
                voice.stage = Stage::Release;
            }
        }
    }

    pub fn silence(&mut self) {
        self.voices = [Voice::default(); VOICES];
    }

    /// Add this instrument's sound to the buffers.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        match self.kind {
            InstrumentKind::Synth => self.render_synth(left, right),
            InstrumentKind::Sampler => self.render_sampler(left, right),
            InstrumentKind::Drums => self.render_drums(left, right),
        }
    }

    fn envelope(&self, attack_ms: f32, decay_ms: f32, sustain: f32, release_ms: f32) -> Envelope {
        let per_sample = |ms: f32| 1.0 / (ms.max(0.1) / 1000.0 * self.rate).max(1.0);
        Envelope {
            attack: per_sample(attack_ms),
            // Exponential decay and release that cover 60 dB in their time.
            decay: (-6.9 * per_sample(decay_ms)).exp(),
            sustain,
            release: (-6.9 * per_sample(release_ms)).exp(),
        }
    }

    fn advance(voice: &mut Voice, env: Envelope) -> f32 {
        match voice.stage {
            Stage::Idle => {}
            Stage::Attack => {
                voice.level += env.attack;
                if voice.level >= 1.0 {
                    voice.level = 1.0;
                    voice.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                voice.level = env.sustain + (voice.level - env.sustain) * env.decay;
            }
            Stage::Release => {
                voice.level *= env.release;
                if voice.level < 1e-4 {
                    voice.level = 0.0;
                    voice.stage = Stage::Idle;
                }
            }
        }
        voice.level
    }

    fn render_synth(&mut self, left: &mut [f32], right: &mut [f32]) {
        let wave = self.value(0).round() as u8;
        let env = self.envelope(
            self.value(1),
            self.value(2),
            self.value(3) / 100.0,
            self.value(4),
        );
        // A state-variable low-pass (trapezoidal integration), stable at any cut-off.
        let g = (core::f32::consts::PI * self.value(5).min(self.rate * 0.45) / self.rate).tan();
        let k = 2.0 - 1.9 * (self.value(6) / 95.0);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let gain = db_to_gain(self.value(7));
        for voice in &mut self.voices {
            if voice.stage == Stage::Idle {
                continue;
            }
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let amplitude = Self::advance(voice, env) * voice.velocity * gain;
                let p = voice.phase;
                let dt = voice.step.min(0.45);
                let raw = match wave {
                    0 => 2.0 * p - 1.0 - poly_blep(p, dt),
                    1 => {
                        let square = if p < 0.5 { 1.0 } else { -1.0 };
                        square + poly_blep(p, dt) - poly_blep((p + 0.5) % 1.0, dt)
                    }
                    2 => (core::f64::consts::TAU * p).sin(),
                    _ => 4.0 * (p - 0.5).abs() - 1.0,
                } as f32;
                voice.phase = (p + dt) % 1.0;
                let v3 = raw - voice.low;
                let v1 = a1 * voice.band + a2 * v3;
                let v2 = voice.low + a2 * voice.band + g * a2 * v3;
                voice.band = 2.0 * v1 - voice.band;
                voice.low = 2.0 * v2 - voice.low;
                let out = v2 * amplitude;
                *l += out;
                *r += out;
            }
        }
    }

    fn render_sampler(&mut self, left: &mut [f32], right: &mut [f32]) {
        let env = self.envelope(self.value(1), 1.0, 1.0, self.value(2));
        let gain = db_to_gain(self.value(3));
        let Some(sample) = self.sample.as_deref() else {
            return;
        };
        let (a, b) = (sample.channel(0), sample.channel(1));
        for voice in &mut self.voices {
            if voice.stage == Stage::Idle {
                continue;
            }
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let at = voice.phase as usize;
                if at >= a.len() {
                    voice.stage = Stage::Idle;
                    break;
                }
                let amplitude = Self::advance(voice, env) * voice.velocity * gain;
                let frac = (voice.phase - at as f64) as f32;
                let lerp = |c: &[f32]| {
                    let x = c.get(at).copied().unwrap_or(0.0);
                    let y = c.get(at + 1).copied().unwrap_or(0.0);
                    x + (y - x) * frac
                };
                *l += lerp(a) * amplitude;
                *r += lerp(b) * amplitude;
                voice.phase += voice.step;
            }
        }
    }

    fn render_drums(&mut self, left: &mut [f32], right: &mut [f32]) {
        let tune = 2f32.powf(self.value(0) / 12.0);
        let stretch = self.value(1) / 100.0;
        let gain = db_to_gain(self.value(2));
        let rate = self.rate;
        for voice in &mut self.voices {
            if voice.stage == Stage::Idle {
                continue;
            }
            // (tone Hz, pitch drop Hz, tone level, noise level, noise brightness, length s)
            let (hz, drop, tone, noise, bright, length) = match voice.pitch {
                35 | 36 => (48.0, 110.0, 1.0, 0.02, 0.0, 0.45),
                37 => (820.0, 0.0, 0.5, 0.3, 0.6, 0.05),
                38 | 40 => (185.0, 60.0, 0.5, 0.7, 0.4, 0.22),
                39 => (0.0, 0.0, 0.0, 0.9, 0.55, 0.2),
                41 | 43 => (85.0, 50.0, 0.9, 0.05, 0.0, 0.4),
                45 | 47 => (120.0, 60.0, 0.9, 0.05, 0.0, 0.35),
                48 | 50 => (170.0, 70.0, 0.9, 0.05, 0.0, 0.3),
                42 | 44 => (0.0, 0.0, 0.0, 0.6, 0.95, 0.06),
                46 => (0.0, 0.0, 0.0, 0.6, 0.95, 0.35),
                49 | 57 => (0.0, 0.0, 0.0, 0.7, 0.85, 1.4),
                51 | 59 => (520.0, 0.0, 0.12, 0.35, 0.92, 0.9),
                _ => (330.0, 0.0, 0.7, 0.1, 0.5, 0.12),
            };
            let length = (length * stretch * rate).max(1.0);
            let pole = (-core::f32::consts::TAU * (300.0 + bright * bright * 9_000.0) / rate).exp();
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                let t = voice.time as f32 / length;
                if t >= 1.0 {
                    voice.stage = Stage::Idle;
                    break;
                }
                // Falls 60 dB over the length, with a half-millisecond start against clicks.
                let amplitude = (-6.9 * t).exp() * (voice.time as f32 / (0.0005 * rate)).min(1.0);
                let seconds = voice.time as f32 / rate;
                let sweep = drop * (-seconds * 30.0).exp();
                voice.phase = (voice.phase + f64::from((hz + sweep) * tune / rate)) % 1.0;
                voice.noise ^= voice.noise << 13;
                voice.noise ^= voice.noise >> 17;
                voice.noise ^= voice.noise << 5;
                let white = (voice.noise as f32 / u32::MAX as f32) * 2.0 - 1.0;
                // What is left after a low-pass is the bright part of the noise.
                voice.low = (1.0 - pole) * white + pole * voice.low;
                let hiss = if bright > 0.0 {
                    white - voice.low
                } else {
                    white
                };
                let body = (core::f32::consts::TAU * voice.phase as f32).sin();
                let out = (body * tone + hiss * noise) * amplitude * voice.velocity * gain;
                *l += out;
                *r += out;
                voice.time = voice.time.saturating_add(1);
            }
        }
    }
}
