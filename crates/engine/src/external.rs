// SPDX-License-Identifier: MIT OR Apache-2.0
//! Effects that are not Onda's own: third-party plug-ins. The engine only sees an [`Effect`]; how
//! and where the plug-in runs is the business of whoever implements [`Externals`].

use onda_dsp::Effect;
use onda_project::{Device, Id};

/// A control of a plug-in. [`Effect::set`] counts them in the order they are listed.
#[derive(Clone, Debug, PartialEq)]
pub struct ExternalParam {
    /// What the project file calls it.
    pub id: String,
    pub name: String,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    /// Only whole values.
    pub stepped: bool,
}

impl ExternalParam {
    pub fn clamp(&self, value: f32) -> f32 {
        if !value.is_finite() {
            return self.default;
        }
        let value = if self.stepped { value.round() } else { value };
        value.clamp(self.min, self.max)
    }
}

/// A plug-in that could be used.
#[derive(Clone, Copy, Debug)]
pub struct Description<'a> {
    pub name: &'a str,
    pub params: &'a [ExternalParam],
    /// Plays notes rather than changing sound.
    pub instrument: bool,
}

/// A running plug-in instrument. It takes notes and makes sound: [`Effect::process`] is given
/// silence.
pub trait Player: Effect {
    /// Start a note `velocity` loud, or end it when `velocity` is 0, at the next sample processed.
    fn note(&mut self, pitch: u8, velocity: u8);
}

/// Where plug-ins come from.
pub trait Externals {
    /// What a kind of device is, or `None` if there is no such plug-in.
    fn describe(&self, kind: &str) -> Option<Description<'_>>;

    /// The kind of every plug-in there is, sorted by name.
    fn kinds(&self) -> Vec<String>;

    /// One running effect for each of the `groups` stereo groups of a strip, already set to the
    /// device's settings. Returns why the plug-in cannot run otherwise.
    fn open(
        &mut self,
        device: &Device,
        sample_rate: u32,
        groups: usize,
    ) -> Result<Vec<Box<dyn Effect>>, String>;

    /// A running instrument, already set to the device's settings; the device stands for the
    /// instrument of the track whose id it has. Returns why it cannot run otherwise.
    fn play(&mut self, device: &Device, _sample_rate: u32) -> Result<Box<dyn Player>, String> {
        Err(format!(
            "the plug-in {:?} cannot be used as an instrument here",
            device.kind
        ))
    }

    /// Only these devices and plug-in instruments (by their track's id) are in the project now;
    /// anything running for others can be closed.
    fn keep(&mut self, _devices: &[Id]) {}

    /// What has gone wrong in effects already open, since the last call.
    fn failures(&mut self) -> Vec<String> {
        Vec::new()
    }
}
