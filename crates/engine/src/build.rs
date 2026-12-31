// SPDX-License-Identifier: MIT OR Apache-2.0
//! Turning a project into strips. All memory the audio thread needs is taken here.

use std::collections::HashSet;

use onda_dsp::{EffectKind, ParamInfo, ParamScale, create};
use onda_project::{Content, MAX_OUTPUTS, Output, Project, Target, Track, TrackKind};

use crate::{
    CHUNK, ClipPlayer, Curve, Engine, EngineError, Feed, Lag, Level, MediaPool, NoteEvent, Slot,
    Strip, groups,
    instruments::{Instrument, instrument_params},
    surround::{Panner, Position},
};

impl Engine {
    /// Compile `project`. Every audio clip's media must be in `media`, at the project's rate.
    pub fn new(project: &Project, media: &MediaPool) -> Result<Self, EngineError> {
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

        let mut strips = Vec::with_capacity(tracks.len());
        for (i, track) in tracks.iter().enumerate() {
            let mut strip = strip(project, media, track)?;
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

fn strip(project: &Project, media: &MediaPool, track: &Track) -> Result<Strip, EngineError> {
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

    let instrument = track.instrument.as_ref().map(|i| {
        let sample = i.media.and_then(|id| media.get(&id).cloned());
        Instrument::new(i.kind, &i.params, sample, rate as f32)
    });

    let mut slots = Vec::new();
    for device in track.inserts.iter().filter(|d| d.enabled) {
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
        let curves = track
            .lanes
            .iter()
            .filter_map(|lane| match &lane.target {
                Target::Param { device: d, param } if *d == device.id => {
                    let index = kind.param(param)?;
                    let mut curve = curve(project, track, &lane.target)?;
                    curve.ratio = kind.params().get(index).is_some_and(ratio);
                    Some((index, curve))
                }
                _ => None,
            })
            .collect();
        slots.push(Slot {
            device: device.id,
            kind,
            effect,
            more,
            info,
            values,
            curves,
        });
    }

    let instrument_curves = track
        .instrument
        .as_ref()
        .map(|i| {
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

/// Delay the shorter paths so everything reaching a strip is in time. Returns the total latency.
fn compensate(strips: &mut [Strip]) -> usize {
    let mut input = vec![0usize; strips.len()];
    let mut output = vec![0usize; strips.len()];
    for (i, strip) in strips.iter().enumerate() {
        let own: usize = strip.slots.iter().map(|s| s.effect.latency()).sum();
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
