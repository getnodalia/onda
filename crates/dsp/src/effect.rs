// SPDX-License-Identifier: MIT OR Apache-2.0
//! The built-in effects behind one interface: a list of parameters and a stereo process.
//! The interface, the command line and automation all read the same parameter table.

use crate::modulation::{AutoFilter, Bitcrusher, Chorus, Phaser, Tremolo};
use crate::{
    Biquad, BiquadKind, Coefficients, Compressor, Delay, Gate, Limiter, Reverb, db_to_gain, finite,
};

/// How a control spreads its range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParamScale {
    Linear,
    /// Equal distances are equal ratios (frequencies, times).
    Log,
    /// On or off.
    Toggle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub scale: ParamScale,
}

impl ParamInfo {
    pub const fn linear(
        id: &'static str,
        name: &'static str,
        unit: &'static str,
        range: (f32, f32),
        default: f32,
    ) -> Self {
        Self {
            id,
            name,
            unit,
            min: range.0,
            max: range.1,
            default,
            scale: ParamScale::Linear,
        }
    }

    pub const fn log(
        id: &'static str,
        name: &'static str,
        unit: &'static str,
        range: (f32, f32),
        default: f32,
    ) -> Self {
        Self {
            id,
            name,
            unit,
            min: range.0,
            max: range.1,
            default,
            scale: ParamScale::Log,
        }
    }

    pub const fn toggle(id: &'static str, name: &'static str, on: bool) -> Self {
        Self {
            id,
            name,
            unit: "",
            min: 0.0,
            max: 1.0,
            default: if on { 1.0 } else { 0.0 },
            scale: ParamScale::Toggle,
        }
    }

    /// Bring a value into range; what is not a number becomes the default.
    pub fn clamp(&self, value: f32) -> f32 {
        if value.is_finite() {
            value.clamp(self.min, self.max)
        } else {
            self.default
        }
    }

    /// Position from 0 to 1 of a value along the control.
    pub fn normalised(&self, value: f32) -> f32 {
        let value = self.clamp(value);
        match self.scale {
            ParamScale::Log if self.min > 0.0 => {
                (value / self.min).ln() / (self.max / self.min).ln()
            }
            _ => (value - self.min) / (self.max - self.min),
        }
    }

    pub fn from_normalised(&self, position: f32) -> f32 {
        let position = if position.is_finite() {
            position.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let value = match self.scale {
            ParamScale::Log if self.min > 0.0 => self.min * (self.max / self.min).powf(position),
            ParamScale::Toggle => (position >= 0.5) as u8 as f32,
            _ => self.min + (self.max - self.min) * position,
        };
        self.clamp(value)
    }
}

/// A processor in a track's chain.
pub trait Effect: Send {
    /// Set a parameter by its index in [`EffectKind::params`]; the value is already in range.
    fn set(&mut self, index: usize, value: f32);
    fn process(&mut self, left: &mut [f32], right: &mut [f32]);
    /// Samples by which the output is behind the input.
    fn latency(&self) -> usize {
        0
    }
    /// Samples the effect keeps sounding after its input stops.
    fn tail(&self) -> usize {
        0
    }
    fn reset(&mut self);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EffectKind {
    Utility,
    Eq,
    Compressor,
    Limiter,
    Gate,
    Delay,
    Reverb,
    Saturator,
    Chorus,
    Phaser,
    AutoFilter,
    Tremolo,
    Bitcrusher,
}

impl EffectKind {
    pub const ALL: [Self; 13] = [
        Self::Utility,
        Self::Eq,
        Self::Compressor,
        Self::Limiter,
        Self::Gate,
        Self::Delay,
        Self::Reverb,
        Self::Saturator,
        Self::Chorus,
        Self::Phaser,
        Self::AutoFilter,
        Self::Tremolo,
        Self::Bitcrusher,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Utility => "utility",
            Self::Eq => "eq",
            Self::Compressor => "compressor",
            Self::Limiter => "limiter",
            Self::Gate => "gate",
            Self::Delay => "delay",
            Self::Reverb => "reverb",
            Self::Saturator => "saturator",
            Self::Chorus => "chorus",
            Self::Phaser => "phaser",
            Self::AutoFilter => "auto_filter",
            Self::Tremolo => "tremolo",
            Self::Bitcrusher => "bitcrusher",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Utility => "Utility",
            Self::Eq => "Equalizer",
            Self::Compressor => "Compressor",
            Self::Limiter => "Limiter",
            Self::Gate => "Gate",
            Self::Delay => "Delay",
            Self::Reverb => "Reverb",
            Self::Saturator => "Saturator",
            Self::Chorus => "Chorus",
            Self::Phaser => "Phaser",
            Self::AutoFilter => "Auto filter",
            Self::Tremolo => "Tremolo",
            Self::Bitcrusher => "Bit crusher",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }

    pub fn params(self) -> &'static [ParamInfo] {
        match self {
            Self::Utility => {
                const {
                    &[
                        ParamInfo::linear("gain_db", "Gain", "dB", (-48.0, 24.0), 0.0),
                        ParamInfo::linear("width", "Width", "%", (0.0, 200.0), 100.0),
                        ParamInfo::toggle("invert_left", "Invert left", false),
                        ParamInfo::toggle("invert_right", "Invert right", false),
                        ParamInfo::toggle("mono", "Mono", false),
                    ]
                }
            }
            Self::Eq => {
                const {
                    &[
                        ParamInfo::log("highpass_hz", "High-pass", "Hz", (10.0, 2_000.0), 10.0),
                        ParamInfo::log("low_hz", "Low shelf", "Hz", (30.0, 1_000.0), 120.0),
                        ParamInfo::linear("low_db", "Low gain", "dB", (-24.0, 24.0), 0.0),
                        ParamInfo::log("mid1_hz", "Mid 1", "Hz", (50.0, 10_000.0), 500.0),
                        ParamInfo::linear("mid1_db", "Mid 1 gain", "dB", (-24.0, 24.0), 0.0),
                        ParamInfo::log("mid1_q", "Mid 1 Q", "", (0.1, 18.0), 1.0),
                        ParamInfo::log("mid2_hz", "Mid 2", "Hz", (100.0, 18_000.0), 3_000.0),
                        ParamInfo::linear("mid2_db", "Mid 2 gain", "dB", (-24.0, 24.0), 0.0),
                        ParamInfo::log("mid2_q", "Mid 2 Q", "", (0.1, 18.0), 1.0),
                        ParamInfo::log("high_hz", "High shelf", "Hz", (1_000.0, 18_000.0), 8_000.0),
                        ParamInfo::linear("high_db", "High gain", "dB", (-24.0, 24.0), 0.0),
                        ParamInfo::log("lowpass_hz", "Low-pass", "Hz", (200.0, 22_000.0), 22_000.0),
                    ]
                }
            }
            Self::Compressor => {
                const {
                    &[
                        ParamInfo::linear("threshold_db", "Threshold", "dB", (-60.0, 0.0), -18.0),
                        ParamInfo::log("ratio", "Ratio", ":1", (1.0, 30.0), 4.0),
                        ParamInfo::log("attack_ms", "Attack", "ms", (0.05, 250.0), 10.0),
                        ParamInfo::log("release_ms", "Release", "ms", (5.0, 2_000.0), 120.0),
                        ParamInfo::linear("knee_db", "Knee", "dB", (0.0, 24.0), 6.0),
                        ParamInfo::linear("makeup_db", "Make-up", "dB", (-12.0, 24.0), 0.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 100.0),
                    ]
                }
            }
            Self::Limiter => {
                const {
                    &[
                        ParamInfo::linear("input_db", "Input gain", "dB", (-12.0, 24.0), 0.0),
                        ParamInfo::linear("ceiling_db", "Ceiling", "dB", (-24.0, 0.0), -0.3),
                        ParamInfo::log("release_ms", "Release", "ms", (1.0, 1_000.0), 80.0),
                    ]
                }
            }
            Self::Gate => {
                const {
                    &[
                        ParamInfo::linear("threshold_db", "Threshold", "dB", (-80.0, 0.0), -40.0),
                        ParamInfo::linear("range_db", "Range", "dB", (-96.0, 0.0), -80.0),
                        ParamInfo::log("attack_ms", "Attack", "ms", (0.05, 100.0), 1.0),
                        ParamInfo::linear("hold_ms", "Hold", "ms", (0.0, 500.0), 20.0),
                        ParamInfo::log("release_ms", "Release", "ms", (5.0, 2_000.0), 100.0),
                    ]
                }
            }
            Self::Delay => {
                const {
                    &[
                        ParamInfo::log("time_ms", "Time", "ms", (1.0, 4_000.0), 375.0),
                        ParamInfo::linear("feedback", "Feedback", "%", (0.0, 95.0), 35.0),
                        ParamInfo::log("damping_hz", "Damping", "Hz", (200.0, 20_000.0), 8_000.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 25.0),
                        ParamInfo::toggle("ping_pong", "Ping-pong", false),
                    ]
                }
            }
            Self::Reverb => {
                const {
                    &[
                        ParamInfo::linear("size", "Size", "", (0.25, 2.0), 1.0),
                        ParamInfo::log("decay_s", "Decay", "s", (0.1, 20.0), 1.8),
                        ParamInfo::log("damping_hz", "Damping", "Hz", (500.0, 20_000.0), 6_000.0),
                        ParamInfo::linear("predelay_ms", "Pre-delay", "ms", (0.0, 250.0), 15.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 25.0),
                    ]
                }
            }
            Self::Saturator => {
                const {
                    &[
                        ParamInfo::linear("drive_db", "Drive", "dB", (0.0, 36.0), 6.0),
                        ParamInfo::linear("output_db", "Output", "dB", (-24.0, 12.0), -3.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 100.0),
                    ]
                }
            }
            Self::Chorus => {
                const {
                    &[
                        ParamInfo::log("rate_hz", "Rate", "Hz", (0.05, 8.0), 0.8),
                        ParamInfo::linear("depth_ms", "Depth", "ms", (0.0, 15.0), 4.0),
                        ParamInfo::linear("delay_ms", "Delay", "ms", (1.0, 30.0), 12.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 50.0),
                        ParamInfo::linear("spread", "Stereo spread", "%", (0.0, 100.0), 60.0),
                    ]
                }
            }
            Self::Phaser => {
                const {
                    &[
                        ParamInfo::log("rate_hz", "Rate", "Hz", (0.05, 8.0), 0.4),
                        ParamInfo::linear("depth", "Depth", "%", (0.0, 100.0), 70.0),
                        ParamInfo::log("center_hz", "Center", "Hz", (100.0, 4_000.0), 700.0),
                        ParamInfo::linear("feedback", "Feedback", "%", (0.0, 90.0), 40.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 50.0),
                    ]
                }
            }
            Self::AutoFilter => {
                const {
                    &[
                        ParamInfo::log("rate_hz", "Rate", "Hz", (0.05, 20.0), 0.5),
                        ParamInfo::linear("depth_oct", "Depth", "oct", (0.0, 5.0), 2.0),
                        ParamInfo::log("cutoff_hz", "Cutoff", "Hz", (60.0, 8_000.0), 800.0),
                        ParamInfo::linear("resonance", "Resonance", "%", (0.0, 95.0), 40.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 100.0),
                    ]
                }
            }
            Self::Tremolo => {
                const {
                    &[
                        ParamInfo::log("rate_hz", "Rate", "Hz", (0.1, 20.0), 5.0),
                        ParamInfo::linear("depth", "Depth", "%", (0.0, 100.0), 60.0),
                        ParamInfo::linear("shape", "Shape", "%", (0.0, 100.0), 0.0),
                        ParamInfo::toggle("auto_pan", "Auto pan", false),
                    ]
                }
            }
            Self::Bitcrusher => {
                const {
                    &[
                        ParamInfo::linear("bits", "Bits", "", (1.0, 16.0), 8.0),
                        ParamInfo::linear("downsample", "Downsample", "×", (1.0, 64.0), 6.0),
                        ParamInfo::linear("mix", "Mix", "%", (0.0, 100.0), 100.0),
                    ]
                }
            }
        }
    }

    /// The index of a parameter by its id.
    pub fn param(self, id: &str) -> Option<usize> {
        self.params().iter().position(|p| p.id == id)
    }
}

/// Make an effect at its default settings.
pub fn create(kind: EffectKind, sample_rate: f32) -> Box<dyn Effect> {
    let mut effect: Box<dyn Effect> = match kind {
        EffectKind::Utility => Box::new(Utility::default()),
        EffectKind::Eq => Box::new(Equalizer::new(sample_rate)),
        EffectKind::Compressor => Box::new(Compressor::new(sample_rate)),
        EffectKind::Limiter => Box::new(LimiterEffect {
            limiter: Limiter::new(sample_rate),
            input: 1.0,
        }),
        EffectKind::Gate => Box::new(Gate::new(sample_rate)),
        EffectKind::Delay => Box::new(Delay::new(sample_rate)),
        EffectKind::Reverb => Box::new(Reverb::new(sample_rate)),
        EffectKind::Saturator => Box::new(Saturator::default()),
        EffectKind::Chorus => Box::new(Chorus::new(sample_rate)),
        EffectKind::Phaser => Box::new(Phaser::new(sample_rate)),
        EffectKind::AutoFilter => Box::new(AutoFilter::new(sample_rate)),
        EffectKind::Tremolo => Box::new(Tremolo::new(sample_rate)),
        EffectKind::Bitcrusher => Box::new(Bitcrusher::default()),
    };
    for (i, p) in kind.params().iter().enumerate() {
        effect.set(i, p.default);
    }
    effect
}

#[derive(Default)]
struct Utility {
    gain: f32,
    width: f32,
    invert_left: bool,
    invert_right: bool,
    mono: bool,
}

impl Effect for Utility {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.gain = db_to_gain(value),
            1 => self.width = value / 100.0,
            2 => self.invert_left = value >= 0.5,
            3 => self.invert_right = value >= 0.5,
            4 => self.mono = value >= 0.5,
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let sl = if self.invert_left { -1.0 } else { 1.0 };
        let sr = if self.invert_right { -1.0 } else { 1.0 };
        let width = if self.mono { 0.0 } else { self.width };
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let (a, b) = (finite(*l) * sl, finite(*r) * sr);
            let mid = (a + b) * 0.5;
            let side = (a - b) * 0.5 * width;
            *l = (mid + side) * self.gain;
            *r = (mid - side) * self.gain;
        }
    }

    fn reset(&mut self) {}
}

const EQ_BANDS: usize = 6;

/// High-pass, low shelf, two bells, high shelf and low-pass.
struct Equalizer {
    sample_rate: f32,
    values: [f32; 12],
    filters: [[Biquad; 2]; EQ_BANDS],
    active: [bool; EQ_BANDS],
}

impl Equalizer {
    fn new(sample_rate: f32) -> Self {
        let mut values = [0.0; 12];
        for (v, p) in values.iter_mut().zip(EffectKind::Eq.params()) {
            *v = p.default;
        }
        let mut this = Self {
            sample_rate,
            values,
            filters: [[Biquad::default(); 2]; EQ_BANDS],
            active: [false; EQ_BANDS],
        };
        this.update();
        this
    }

    fn design(&self) -> [(bool, Coefficients); EQ_BANDS] {
        let v = self.values.map(f64::from);
        let rate = f64::from(self.sample_rate);
        let d = |kind, f, q, g| Coefficients::design(kind, f, q, g, rate);
        [
            (v[0] > 10.5, d(BiquadKind::HighPass, v[0], 0.707, 0.0)),
            (v[2] != 0.0, d(BiquadKind::LowShelf, v[1], 0.707, v[2])),
            (v[4] != 0.0, d(BiquadKind::Peak, v[3], v[5], v[4])),
            (v[7] != 0.0, d(BiquadKind::Peak, v[6], v[8], v[7])),
            (v[10] != 0.0, d(BiquadKind::HighShelf, v[9], 0.707, v[10])),
            (v[11] < 21_999.0, d(BiquadKind::LowPass, v[11], 0.707, 0.0)),
        ]
    }

    fn update(&mut self) {
        for (i, (active, c)) in self.design().into_iter().enumerate() {
            self.active[i] = active;
            for f in &mut self.filters[i] {
                f.set(c);
            }
        }
    }
}

impl Effect for Equalizer {
    fn set(&mut self, index: usize, value: f32) {
        if let Some(v) = self.values.get_mut(index) {
            *v = value;
            self.update();
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        // A flat equalizer passes audio through untouched, so clean it here too.
        for x in left.iter_mut().chain(right.iter_mut()) {
            *x = finite(*x);
        }
        for (band, active) in self.filters.iter_mut().zip(self.active) {
            if active {
                band[0].process(left);
                band[1].process(right);
            }
        }
    }

    fn reset(&mut self) {
        for band in &mut self.filters {
            band[0].reset();
            band[1].reset();
        }
    }
}

impl Effect for Compressor {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.threshold_db = value,
            1 => self.ratio = value,
            2 => self.set_attack(value),
            3 => self.set_release(value),
            4 => self.knee_db = value,
            5 => self.makeup_db = value,
            6 => self.mix = value / 100.0,
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        Compressor::process(self, left, right);
    }

    fn reset(&mut self) {
        Compressor::reset(self);
    }
}

struct LimiterEffect {
    limiter: Limiter,
    input: f32,
}

impl Effect for LimiterEffect {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.input = db_to_gain(value),
            1 => self.limiter.ceiling_db = value,
            2 => self.limiter.set_release(value),
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for x in left.iter_mut().chain(right.iter_mut()) {
            *x *= self.input;
        }
        self.limiter.process(left, right);
    }

    fn latency(&self) -> usize {
        self.limiter.latency()
    }

    fn reset(&mut self) {
        self.limiter.reset();
    }
}

impl Effect for Gate {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.threshold_db = value,
            1 => self.range_db = value,
            2 => self.set_attack(value),
            3 => self.set_hold(value),
            4 => self.set_release(value),
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        Gate::process(self, left, right);
    }

    fn reset(&mut self) {
        Gate::reset(self);
    }
}

impl Effect for Delay {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.set_time_ms(value),
            1 => self.feedback = value / 100.0,
            2 => self.set_damping_hz(value),
            3 => self.mix = value / 100.0,
            4 => self.ping_pong = value >= 0.5,
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        Delay::process(self, left, right);
    }

    fn tail(&self) -> usize {
        Delay::tail(self)
    }

    fn reset(&mut self) {
        Delay::reset(self);
    }
}

impl Effect for Reverb {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.set_size(value),
            1 => self.set_decay(value),
            2 => self.set_damping_hz(value),
            3 => self.set_predelay_ms(value),
            4 => self.mix = value / 100.0,
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        Reverb::process(self, left, right);
    }

    fn tail(&self) -> usize {
        Reverb::tail(self)
    }

    fn reset(&mut self) {
        Reverb::reset(self);
    }
}

/// A `tanh` soft clipper whose full scale stays at full scale.
#[derive(Default)]
struct Saturator {
    drive: f32,
    output: f32,
    mix: f32,
}

impl Effect for Saturator {
    fn set(&mut self, index: usize, value: f32) {
        match index {
            0 => self.drive = db_to_gain(value),
            1 => self.output = db_to_gain(value),
            2 => self.mix = value / 100.0,
            _ => {}
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let norm = 1.0 / self.drive.max(1e-3).tanh();
        for x in left.iter_mut().chain(right.iter_mut()) {
            let dry = finite(*x);
            let wet = (dry * self.drive).tanh() * norm * self.output;
            *x = dry * (1.0 - self.mix) + wet * self.mix;
        }
    }

    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_signals::{peak, sine};

    #[test]
    fn every_effect_survives_every_setting_and_bad_input() {
        for kind in EffectKind::ALL {
            let mut effect = create(kind, 44_100.0);
            for extreme in 0..3 {
                for (i, p) in kind.params().iter().enumerate() {
                    let v = [p.min, p.max, p.default][extreme];
                    effect.set(i, v);
                }
                let mut l = sine(440.0, 0.8, 44_100.0, 2_048);
                l[10] = f32::NAN;
                l[11] = f32::INFINITY;
                let mut r = l.clone();
                effect.process(&mut l, &mut r);
                assert!(l.iter().chain(&r).all(|x| x.is_finite()), "{}", kind.id());
                // Every band of the equalizer at +24 dB stacks up, but stays bounded.
                assert!(peak(&l) < 1e5, "{}", kind.id());
                effect.reset();
            }
        }
    }

    #[test]
    fn a_flat_equalizer_changes_nothing() {
        let mut eq = create(EffectKind::Eq, 48_000.0);
        let clean = sine(1_000.0, 0.5, 48_000.0, 1_000);
        let (mut l, mut r) = (clean.clone(), clean.clone());
        eq.process(&mut l, &mut r);
        assert_eq!(l, clean);
    }

    #[test]
    fn normalised_positions_round_trip() {
        for kind in EffectKind::ALL {
            for p in kind.params() {
                let back = p.from_normalised(p.normalised(p.default));
                assert!((back - p.default).abs() <= p.default.abs() * 1e-4 + 1e-4);
            }
        }
    }
}
