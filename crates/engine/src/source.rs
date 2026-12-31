// SPDX-License-Identifier: MIT OR Apache-2.0
//! What plays a track's notes: one of Onda's instruments or a plug-in.

use onda_media::AudioData;

use crate::{CHUNK, Player, instruments::Instrument};

pub(crate) enum Source {
    Own(Box<Instrument>),
    Plugin(Box<PluginSource>),
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Own(instrument) => instrument.fmt(f),
            Self::Plugin(plugin) => f
                .debug_struct("PluginSource")
                .field("kind", &plugin.kind)
                .finish_non_exhaustive(),
        }
    }
}

/// A plug-in instrument with what the engine remembers about it.
pub(crate) struct PluginSource {
    kind: String,
    player: Box<dyn Player>,
    ranges: Vec<(f32, f32)>,
    values: Vec<f32>,
    /// The keys held down, one bit each.
    held: u128,
    /// The plug-in writes here and the result is added to the strip.
    sound: Box<[[f32; CHUNK]; 2]>,
}

impl PluginSource {
    pub fn new(
        kind: String,
        player: Box<dyn Player>,
        ranges: Vec<(f32, f32)>,
        values: Vec<f32>,
    ) -> Self {
        Self {
            kind,
            player,
            ranges,
            values,
            held: 0,
            sound: Box::new([[0.0; CHUNK]; 2]),
        }
    }

    fn release_all(&mut self) {
        while self.held != 0 {
            let pitch = self.held.trailing_zeros();
            self.held &= self.held - 1;
            self.player.note(pitch as u8, 0);
        }
    }
}

impl Source {
    pub fn set(&mut self, index: usize, value: f32) {
        match self {
            Self::Own(instrument) => instrument.set(index, value),
            Self::Plugin(p) => {
                let (Some(&(min, max)), Some(current)) =
                    (p.ranges.get(index), p.values.get_mut(index))
                else {
                    return;
                };
                let value = value.max(min).min(max);
                if value != *current {
                    *current = value;
                    p.player.set(index, value);
                }
            }
        }
    }

    /// Add the sound to the buffers.
    pub fn render(&mut self, left: &mut [f32], right: &mut [f32]) {
        match self {
            Self::Own(instrument) => instrument.render(left, right),
            Self::Plugin(p) => {
                for (left, right) in left.chunks_mut(CHUNK).zip(right.chunks_mut(CHUNK)) {
                    let frames = left.len().min(right.len());
                    let [a, b] = &mut *p.sound;
                    let (Some(a), Some(b)) = (a.get_mut(..frames), b.get_mut(..frames)) else {
                        return;
                    };
                    a.fill(0.0);
                    b.fill(0.0);
                    p.player.process(a, b);
                    for (to, from) in left.iter_mut().zip(a) {
                        *to += *from;
                    }
                    for (to, from) in right.iter_mut().zip(b) {
                        *to += *from;
                    }
                }
            }
        }
    }

    pub fn note_on(&mut self, pitch: u8, velocity: u8, seed: u64) {
        match self {
            Self::Own(instrument) => instrument.note_on(pitch, velocity, seed),
            Self::Plugin(p) => {
                let pitch = pitch.min(127);
                p.held |= 1 << pitch;
                p.player.note(pitch, velocity.max(1));
            }
        }
    }

    pub fn note_off(&mut self, pitch: u8) {
        match self {
            Self::Own(instrument) => instrument.note_off(pitch),
            Self::Plugin(p) => {
                let pitch = pitch.min(127);
                p.held &= !(1 << pitch);
                p.player.note(pitch, 0);
            }
        }
    }

    pub fn release_all(&mut self) {
        match self {
            Self::Own(instrument) => instrument.release_all(),
            Self::Plugin(p) => p.release_all(),
        }
    }

    pub fn silence(&mut self) {
        match self {
            Self::Own(instrument) => instrument.silence(),
            Self::Plugin(p) => {
                p.held = 0;
                p.player.reset();
            }
        }
    }

    /// Take over the sound of the instrument this one replaces, if they are the same.
    pub fn adopt(&mut self, old: &mut Source) -> bool {
        match (self, old) {
            (Self::Own(now), Self::Own(then)) => now.adopt(then),
            (Self::Plugin(now), Self::Plugin(then)) if now.kind == then.kind => {
                core::mem::swap(&mut now.player, &mut then.player);
                now.held = then.held;
                for (index, &value) in now.values.iter().enumerate() {
                    now.player.set(index, value);
                }
                true
            }
            _ => false,
        }
    }

    pub fn latency(&self) -> usize {
        match self {
            Self::Own(_) => 0,
            Self::Plugin(p) => p.player.latency(),
        }
    }

    pub fn tail(&self) -> usize {
        match self {
            Self::Own(_) => 0,
            Self::Plugin(p) => p.player.tail(),
        }
    }

    /// An instrument of Onda's own.
    pub fn own(
        kind: onda_project::InstrumentKind,
        params: &std::collections::BTreeMap<String, f32>,
        sample: Option<std::sync::Arc<AudioData>>,
        rate: f32,
    ) -> Self {
        Self::Own(Box::new(Instrument::new(kind, params, sample, rate)))
    }
}
