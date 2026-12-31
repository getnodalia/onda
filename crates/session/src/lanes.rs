// SPDX-License-Identifier: MIT OR Apache-2.0
//! What of a track can be automated, with the range of each control. The app draws lanes from this
//! and `automation.targets` lists it.

use std::borrow::Cow;
use std::collections::BTreeMap;

use onda_dsp::{EffectKind, ParamInfo, ParamScale};
use onda_engine::{Externals, instrument_params};
use onda_project::{Id, Project, SILENT_DB, Target, Track, TrackKind, limits};

/// What a control belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Track,
    Send(Id),
    Effect(Id, EffectKind),
    /// A third-party plug-in, by its device.
    Plugin(Id),
    Instrument,
}

/// One automatable control.
#[derive(Clone, Debug, PartialEq)]
pub struct LaneInfo {
    pub target: Target,
    pub owner: Owner,
    /// The parameter's id, such as `cutoff_hz`, and its English name.
    pub param: Cow<'static, str>,
    pub name: Cow<'static, str>,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    /// Its setting where there is no automation.
    pub value: f32,
    pub scale: ParamScale,
    /// Whether the bottom of the lane is silence rather than `min`.
    pub silence: bool,
}

impl LaneInfo {
    /// The value a point can really hold.
    pub fn accept(&self, value: f32) -> f32 {
        let min = if self.silence { SILENT_DB } else { self.min };
        if self.scale == ParamScale::Toggle {
            value.round().clamp(min, self.max)
        } else {
            value.clamp(min, self.max)
        }
    }

    /// Where `value` sits between the bottom (0) and the top (1) of a lane.
    pub fn position(&self, value: f32) -> f32 {
        let t = if self.scale == ParamScale::Log && self.min > 0.0 {
            (value.max(self.min) / self.min).ln() / (self.max / self.min).ln()
        } else {
            (value - self.min) / (self.max - self.min)
        };
        if t.is_finite() {
            t.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// The value at a height of a lane, the other way round from [`LaneInfo::position`].
    pub fn value_at(&self, position: f32) -> f32 {
        let t = if position.is_finite() {
            position.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.silence && t == 0.0 {
            return SILENT_DB;
        }
        let value = if self.scale == ParamScale::Log && self.min > 0.0 {
            self.min * (self.max / self.min).powf(t)
        } else {
            self.min + (self.max - self.min) * t
        };
        if self.scale == ParamScale::Toggle {
            value.round()
        } else {
            value.clamp(self.min, self.max)
        }
    }
}

fn mix(target: Target, param: &'static str, name: &'static str, value: f32) -> LaneInfo {
    let (unit, min, max) = match target {
        Target::Volume | Target::Send(_) | Target::Lfe => ("dB", -60.0, limits::MAX_VOLUME_DB),
        Target::Height | Target::Width => ("", 0.0, 1.0),
        _ => ("", -1.0, 1.0),
    };
    let owner = match target {
        Target::Send(bus) => Owner::Send(bus),
        _ => Owner::Track,
    };
    LaneInfo {
        silence: unit == "dB",
        target,
        owner,
        param: param.into(),
        name: name.into(),
        unit,
        min,
        max,
        value,
        scale: ParamScale::Linear,
    }
}

fn parameter(target: Target, owner: Owner, info: &ParamInfo, value: Option<f32>) -> LaneInfo {
    LaneInfo {
        target,
        owner,
        param: info.id.into(),
        name: info.name.into(),
        unit: info.unit,
        min: info.min,
        max: info.max,
        value: info.clamp(value.unwrap_or(info.default)),
        scale: info.scale,
        silence: false,
    }
}

/// Every control of a track, in the order a person looks for them. `surround` adds the controls
/// that only mean something in a surround mix and drops panning from buses. The controls of
/// plug-ins that are not installed cannot be listed.
fn all(track: &Track, surround: bool, plugins: Option<&dyn Externals>) -> Vec<LaneInfo> {
    let places = matches!(track.kind, TrackKind::Audio | TrackKind::Instrument);
    let mut out = vec![mix(Target::Volume, "volume", "Volume", track.volume_db)];
    if !surround || places {
        out.push(mix(Target::Pan, "pan", "Pan", track.pan));
    }
    if surround && places {
        let at = track.surround;
        out.push(mix(Target::Front, "front", "Front–back", at.front));
        out.push(mix(Target::Height, "height", "Height", at.height));
        out.push(mix(Target::Width, "width", "Width", at.width));
        out.push(mix(Target::Lfe, "lfe", "LFE send", at.lfe_db));
    }
    for send in &track.sends {
        out.push(mix(
            Target::Send(send.target),
            "send",
            "Send",
            send.level_db,
        ));
    }
    if let Some(instrument) = &track.instrument {
        if let Some(kind) = &instrument.plugin {
            plugin(
                kind,
                &instrument.params,
                Target::Instrument,
                Owner::Instrument,
                plugins,
                &mut out,
            );
        }
        for info in instrument_params(instrument.kind) {
            out.push(parameter(
                Target::Instrument(info.id.into()),
                Owner::Instrument,
                info,
                instrument.params.get(info.id).copied(),
            ));
        }
    }
    for device in &track.inserts {
        let Some(kind) = EffectKind::from_id(&device.kind) else {
            let id = device.id;
            plugin(
                &device.kind,
                &device.params,
                |param| Target::Param { device: id, param },
                Owner::Plugin(id),
                plugins,
                &mut out,
            );
            continue;
        };
        for info in kind.params() {
            out.push(parameter(
                Target::Param {
                    device: device.id,
                    param: info.id.into(),
                },
                Owner::Effect(device.id, kind),
                info,
                device.params.get(info.id).copied(),
            ));
        }
    }
    out
}

/// The controls of a plug-in: an effect, or a track's instrument.
fn plugin(
    kind: &str,
    values: &BTreeMap<String, f32>,
    target: impl Fn(String) -> Target,
    owner: Owner,
    plugins: Option<&dyn Externals>,
    out: &mut Vec<LaneInfo>,
) {
    let Some(found) = plugins.and_then(|p| p.describe(kind)) else {
        return;
    };
    for param in found.params {
        let value = values.get(&param.id).copied();
        out.push(LaneInfo {
            target: target(param.id.clone()),
            owner,
            param: param.id.clone().into(),
            name: param.name.clone().into(),
            unit: "",
            min: param.min,
            max: param.max,
            value: param.clamp(value.unwrap_or(param.default)),
            scale: if param.stepped && param.min == 0.0 && param.max == 1.0 {
                ParamScale::Toggle
            } else {
                ParamScale::Linear
            },
            silence: false,
        });
    }
}

fn track(project: &Project, id: Id) -> Option<&Track> {
    project
        .tracks
        .iter()
        .chain(std::iter::once(&project.master))
        .find(|t| t.id == id)
}

/// The controls of a track that can be automated in this project.
pub fn lanes(project: &Project, id: Id, plugins: Option<&dyn Externals>) -> Vec<LaneInfo> {
    track(project, id).map_or_else(Vec::new, |t| all(t, project.layout.is_surround(), plugins))
}

/// One control of a track, if the track has it. Surround controls exist in a stereo project too,
/// so a mix can be prepared before the format is chosen.
pub fn lane(
    project: &Project,
    id: Id,
    target: &Target,
    plugins: Option<&dyn Externals>,
) -> Option<LaneInfo> {
    let track = track(project, id)?;
    all(track, true, plugins)
        .into_iter()
        .chain(all(track, false, plugins))
        .find(|l| l.target == *target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lane_maps_heights_to_values_and_back() {
        let mut p = Project::new("Test", 48_000);
        let id = p.allocate_id();
        let mut track = Track::new(id, "Synth", TrackKind::Instrument, onda_project::PALETTE[0]);
        track.instrument = Some(onda_project::Instrument::default());
        p.tracks.push(track);
        let cutoff = lane(&p, id, &Target::Instrument("cutoff_hz".into()), None).unwrap();
        for value in [40.0, 440.0, 20_000.0] {
            let back = cutoff.value_at(cutoff.position(value));
            assert!((back - value).abs() < value * 1e-3, "{value} {back}");
        }
        assert_eq!(cutoff.position(f32::NAN), 0.0);
        assert_eq!(cutoff.value_at(f32::INFINITY), 40.0);
        assert!(
            lanes(&p, id, None)
                .iter()
                .all(|l| l.target != Target::Front)
        );
        assert!(lane(&p, id, &Target::Front, None).is_some());
        assert!(lane(&p, id, &Target::Instrument("nothing".into()), None).is_none());
    }
}
