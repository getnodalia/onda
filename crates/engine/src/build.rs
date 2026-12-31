// SPDX-License-Identifier: MIT OR Apache-2.0
//! Turning a project into strips. All memory the audio thread needs is taken here.

use std::collections::HashSet;

use onda_dsp::{Effect, EffectKind, ParamInfo, ParamScale, create};
use onda_project::{
    Content, Device, Id, InstrumentKind, MAX_OUTPUTS, Output, Project, Target, Track, TrackKind,
    is_external,
};

use crate::{
    CHUNK, ClipPlayer, Curve, Engine, EngineError, Externals, Feed, Lag, Level, MediaPool,
    NoteEvent, Slot, SlotKind, Strip, groups,
    instruments::instrument_params,
    source::{PluginSource, Source},
    surround::{Panner, Position},
};

impl Engine {
    /// Compile `project`. Every audio clip's media must be in `media`, at the project's rate.
    /// Plug-ins are left out; see [`Engine::with_externals`].
    pub fn new(project: &Project, media: &MediaPool) -> Result<Self, EngineError> {
        Self::with_externals(project, media, None)
    }

    /// Compile `project` with its plug-ins taken from `externals`. One that cannot run is left out
    /// of its chain and reported by [`Engine::missing`].
    pub fn with_externals(
        project: &Project,
        media: &MediaPool,
        mut externals: Option<&mut dyn Externals>,
    ) -> Result<Self, EngineError> {
        project.validate().map_err(|e| EngineError(e.0))?;
        let order = project.processing_order().map_err(|e| EngineError(e.0))?;
        let rate = project.sample_rate;
        let mut tracks: Vec<&Track> = order
            .iter()
            .filter_map(|&i| project.tracks.get(i))
            .collect();
        tracks.push(&project.master);
        let master = tracks.len() - 1;
        let position_of = |id| tracks.iter().position(|t| t.id == id).unwrap_or(master);
        let audible = audible_tracks(&tracks);

        if let Some(externals) = &mut externals {
            let devices: Vec<Id> = tracks
                .iter()
                .flat_map(|t| &t.inserts)
                .map(|d| d.id)
                .chain(
                    tracks
                        .iter()
                        .filter(|t| t.instrument.as_ref().is_some_and(|i| i.plugin.is_some()))
                        .map(|t| t.id),
                )
                .collect();
            externals.keep(&devices);
        }
        let mut strips = Vec::with_capacity(tracks.len());
        let mut missing = Vec::new();
        for (i, track) in tracks.iter().enumerate() {
            let externals: Option<&mut dyn Externals> = match externals {
                Some(ref mut e) => Some(&mut **e),
                None => None,
            };
            let mut strip = strip(project, media, track, externals, &mut missing)?;
            strip.audible = i == master || (!track.mute && audible.contains(&track.id));
            if i == master {
                strip.audible = !track.mute;
            } else {
                let to = match track.output {
                    Output::Master => master,
                    Output::Bus(id) => position_of(id),
                };
                strip.feeds.push(Feed {
                    target: to,
                    to: tracks.get(to).map_or(0, |t| t.id),
                    level_db: 0.0,
                    curve: None,
                    pre_fader: false,
                    main: true,
                    gain: 1.0,
                    lag: Lag::default(),
                });
                for send in &track.sends {
                    strip.feeds.push(Feed {
                        target: position_of(send.target),
                        to: send.target,
                        level_db: send.level_db,
                        curve: curve(project, track, &Target::Send(send.target)),
                        pre_fader: send.pre_fader,
                        main: false,
                        gain: 0.0,
                        lag: Lag::default(),
                    });
                }
            }
            strips.push(strip);
        }

        let latency = compensate(&mut strips);
        debug_assert!(rate > 0);
        let mut engine = Self {
            click: crate::Click::new(project.tempo.clone()),
            sample_rate: rate,
            layout: project.layout,
            downmix: project.layout.downmix(),
            out: Box::new([[0.0; CHUNK]; MAX_OUTPUTS]),
            strips,
            position: 0,
            playing: false,
            loop_region: None,
            latency,
            missing,
        };
        engine.set_loop(project.loop_region.filter(|r| r.enabled).map(|r| {
            (
                project.tempo.sample_at(r.start, rate),
                project.tempo.sample_at(r.end, rate),
            )
        }));
        engine.seek(0);
        Ok(engine)
    }
}

/// With any track soloed, only soloed tracks, what feeds them and what they feed are heard.
fn audible_tracks(tracks: &[&Track]) -> HashSet<u64> {
    let targets = |t: &Track| {
        let output = match t.output {
            Output::Bus(id) => Some(id),
            Output::Master => None,
        };
        output
            .into_iter()
            .chain(t.sends.iter().map(|s| s.target))
            .collect::<Vec<_>>()
    };
    let soloed: HashSet<u64> = tracks.iter().filter(|t| t.solo).map(|t| t.id).collect();
    if soloed.is_empty() {
        return tracks.iter().map(|t| t.id).collect();
    }
    // Downstream of a solo: in mixing order, every target comes after its source.
    let mut down = soloed.clone();
    for track in tracks {
        if down.contains(&track.id) {
            down.extend(targets(track));
        }
    }
    let mut up = soloed;
    for track in tracks.iter().rev() {
        if targets(track).iter().any(|id| up.contains(id)) {
            up.insert(track.id);
        }
    }
    down.union(&up).copied().collect()
}

fn ratio(info: &ParamInfo) -> bool {
    info.scale == ParamScale::Log && info.min > 0.0
}

fn curve(project: &Project, track: &Track, target: &Target) -> Option<Curve> {
    let lane = track.lane(target)?;
    if lane.points.is_empty() {
        return None;
    }
    Some(Curve {
        ratio: false,
        points: lane
            .points
            .iter()
            .map(|p| {
                (
                    project.tempo.sample_at(p.at, project.sample_rate),
                    p.value,
                    p.hold,
                    p.curve,
                )
            })
            .collect(),
    })
}

fn strip(
    project: &Project,
    media: &MediaPool,
    track: &Track,
    mut externals: Option<&mut dyn Externals>,
    missing: &mut Vec<(Id, String)>,
) -> Result<Strip, EngineError> {
    let rate = project.sample_rate;
    let mixes = matches!(track.kind, TrackKind::Bus | TrackKind::Master);
    let channels = if mixes { project.layout.channels() } else { 2 };
    let panner = (!mixes && project.layout.is_surround()).then(|| {
        let at = Position {
            pan: track.pan,
            place: track.surround,
        };
        Panner::new(project.layout, at, rate)
    });
    let mut clips = Vec::new();
    let mut events = Vec::new();
    for clip in track.clips.iter().filter(|c| !c.muted) {
        match &clip.content {
            Content::Audio(a) => {
                let audio = media.get(&a.media).ok_or_else(|| {
                    EngineError(format!("the audio of clip {} is not loaded", clip.id))
                })?;
                clips.push(ClipPlayer {
                    start: project.tempo.sample_at(clip.start, rate),
                    offset: a.offset,
                    frames: a.frames,
                    gain: onda_dsp::db_to_gain(a.gain_db),
                    fade_in: a.fade_in,
                    fade_out: a.fade_out,
                    reverse: a.reverse,
                    audio: audio.clone(),
                });
            }
            Content::Midi(m) => {
                for note in &m.notes {
                    let start = clip.start.saturating_add(note.start);
                    let end = start
                        .saturating_add(note.length)
                        .min(clip.start.saturating_add(m.length));
                    events.push(NoteEvent {
                        at: project.tempo.sample_at(start, rate),
                        velocity: note.velocity,
                        pitch: note.pitch,
                    });
                    events.push(NoteEvent {
                        at: project.tempo.sample_at(end, rate),
                        velocity: 0,
                        pitch: note.pitch,
                    });
                }
            }
        }
    }
    // At the same sample, releases come before new notes.
    events.sort_by_key(|e| (e.at, e.velocity != 0));

    // A plug-in instrument's settings, to find the ones that are automated.
    let mut controls = Vec::new();
    let instrument = match &track.instrument {
        None => None,
        Some(i) if i.kind == InstrumentKind::Clap => {
            let externals: Option<&mut dyn Externals> = match externals {
                Some(ref mut e) => Some(&mut **e),
                None => None,
            };
            match external_instrument(project, track, i, externals) {
                Ok((source, params)) => {
                    controls = params;
                    Some(source)
                }
                Err(why) => {
                    missing.push((track.id, why));
                    None
                }
            }
        }
        Some(i) => {
            let sample = i.media.and_then(|id| media.get(&id).cloned());
            Some(Source::own(i.kind, &i.params, sample, rate as f32))
        }
    };

    let mut slots = Vec::new();
    for device in track.inserts.iter().filter(|d| d.enabled) {
        if is_external(&device.kind) {
            let externals: Option<&mut dyn Externals> = match externals {
                Some(ref mut e) => Some(&mut **e),
                None => None,
            };
            match external_slot(project, track, device, externals, channels) {
                Ok(slot) => slots.push(slot),
                Err(why) => missing.push((device.id, why)),
            }
            continue;
        }
        let kind = EffectKind::from_id(&device.kind)
            .ok_or_else(|| EngineError(format!("unknown effect {:?}", device.kind)))?;
        let info = kind.params();
        let mut effect = create(kind, rate as f32);
        let mut more: Vec<_> = groups(channels)
            .skip(1)
            .map(|_| create(kind, rate as f32))
            .collect();
        let values: Vec<f32> = info
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let value = p.clamp(device.params.get(p.id).copied().unwrap_or(p.default));
                effect.set(i, value);
                for effect in &mut more {
                    effect.set(i, value);
                }
                value
            })
            .collect();
        let curves = device_curves(project, track, device.id, |param| {
            let index = kind.param(param)?;
            Some((index, info.get(index).is_some_and(ratio)))
        });
        slots.push(Slot {
            device: device.id,
            kind: SlotKind::Builtin(kind),
            effect,
            more,
            ranges: info.iter().map(|p| (p.min, p.max)).collect(),
            values,
            curves,
        });
    }

    let instrument_curves = track
        .instrument
        .as_ref()
        .map(|i| {
            if i.kind == InstrumentKind::Clap {
                return controls
                    .iter()
                    .enumerate()
                    .filter_map(|(n, id)| {
                        let target = Target::Instrument(id.clone());
                        Some((n, curve(project, track, &target)?))
                    })
                    .collect();
            }
            instrument_params(i.kind)
                .iter()
                .enumerate()
                .filter_map(|(n, p)| {
                    let target = Target::Instrument(p.id.into());
                    let mut curve = curve(project, track, &target)?;
                    curve.ratio = ratio(p);
                    Some((n, curve))
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(Strip {
        id: track.id,
        clips,
        events,
        next_event: 0,
        instrument,
        instrument_curves,
        slots,
        volume_db: track.volume_db,
        pan: track.pan,
        place: track.surround,
        audible: true,
        volume_curve: curve(project, track, &Target::Volume),
        pan_curve: curve(project, track, &Target::Pan),
        place_curves: [Target::Front, Target::Height, Target::Width, Target::Lfe]
            .map(|target| curve(project, track, &target)),
        panner,
        feeds: Vec::new(),
        gain: (0.0, 0.0),
        buffers: vec![[0.0; CHUNK]; channels],
        level: Level::default(),
    })
}

/// The automation of one device: `find` gives a control's index and whether it slides by ratio.
fn device_curves(
    project: &Project,
    track: &Track,
    device: Id,
    find: impl Fn(&str) -> Option<(usize, bool)>,
) -> Vec<(usize, Curve)> {
    track
        .lanes
        .iter()
        .filter_map(|lane| match &lane.target {
            Target::Param { device: d, param } if *d == device => {
                let (index, ratio) = find(param)?;
                let mut curve = curve(project, track, &lane.target)?;
                curve.ratio = ratio;
                Some((index, curve))
            }
            _ => None,
        })
        .collect()
}

fn external_slot(
    project: &Project,
    track: &Track,
    device: &Device,
    externals: Option<&mut dyn Externals>,
    channels: usize,
) -> Result<Slot, String> {
    let externals =
        externals.ok_or_else(|| format!("the plug-in {:?} cannot be used here", device.kind))?;
    let params = externals
        .describe(&device.kind)
        .map(|d| d.params.to_vec())
        .ok_or_else(|| format!("the plug-in {:?} is not installed", device.kind))?;
    let count = groups(channels).count();
    let mut effects = externals
        .open(device, project.sample_rate, count)?
        .into_iter();
    let effect: Box<dyn Effect> = effects
        .next()
        .ok_or_else(|| "the plug-in did not start".to_owned())?;
    let more: Vec<_> = effects.collect();
    if more.len() + 1 != count {
        return Err("the plug-in did not start".to_owned());
    }
    Ok(Slot {
        device: device.id,
        kind: SlotKind::External(device.kind.clone()),
        effect,
        more,
        ranges: params.iter().map(|p| (p.min, p.max)).collect(),
        values: params
            .iter()
            .map(|p| p.clamp(device.params.get(&p.id).copied().unwrap_or(p.default)))
            .collect(),
        curves: device_curves(project, track, device.id, |name| {
            Some((params.iter().position(|p| p.id == name)?, false))
        }),
    })
}

/// The track's plug-in instrument, and the ids of its settings in order.
fn external_instrument(
    project: &Project,
    track: &Track,
    instrument: &onda_project::Instrument,
    externals: Option<&mut dyn Externals>,
) -> Result<(Source, Vec<String>), String> {
    let kind = instrument.plugin.clone().unwrap_or_default();
    let externals = externals.ok_or_else(|| format!("the plug-in {kind:?} cannot be used here"))?;
    let params = externals
        .describe(&kind)
        .map(|d| d.params.to_vec())
        .ok_or_else(|| format!("the plug-in {kind:?} is not installed"))?;
    let device = Device {
        id: track.id,
        kind: kind.clone(),
        enabled: true,
        params: instrument.params.clone(),
    };
    let player = externals.play(&device, project.sample_rate)?;
    let ranges = params.iter().map(|p| (p.min, p.max)).collect();
    let values = params
        .iter()
        .map(|p| p.clamp(device.params.get(&p.id).copied().unwrap_or(p.default)))
        .collect();
    Ok((
        Source::Plugin(Box::new(PluginSource::new(kind, player, ranges, values))),
        params.into_iter().map(|p| p.id).collect(),
    ))
}

/// Delay the shorter paths so everything reaching a strip is in time. Returns the total latency.
fn compensate(strips: &mut [Strip]) -> usize {
    let mut input = vec![0usize; strips.len()];
    let mut output = vec![0usize; strips.len()];
    for (i, strip) in strips.iter().enumerate() {
        let instrument = strip.instrument.as_ref().map_or(0, Source::latency);
        let own = instrument
            + strip
                .slots
                .iter()
                .map(|s| s.effect.latency())
                .sum::<usize>();
        let out = input.get(i).copied().unwrap_or(0) + own;
        if let Some(o) = output.get_mut(i) {
            *o = out;
        }
        for feed in &strip.feeds {
            if let Some(t) = input.get_mut(feed.target) {
                *t = (*t).max(out);
            }
        }
    }
    for (i, strip) in strips.iter_mut().enumerate() {
        let out = output.get(i).copied().unwrap_or(0);
        for feed in &mut strip.feeds {
            let at = input.get(feed.target).copied().unwrap_or(out);
            feed.lag = Lag::new(at.saturating_sub(out), strip.buffers.len());
        }
    }
    output.last().copied().unwrap_or(0)
}
