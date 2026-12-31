// SPDX-License-Identifier: MIT OR Apache-2.0
//! The command registry. Times are in beats (quarter notes) unless a name says otherwise.

use std::collections::BTreeMap;
use std::path::Path;

use onda_dsp::{EffectKind, LoudnessMeter, ParamInfo, true_peak};
use onda_engine::{Externals, RenderOptions, instrument_params};
use onda_media::{AudioData, FileFormat, SampleFormat};
use onda_project::{
    AudioClip, Clip, Content, Device, Id, Instrument, InstrumentKind, Lane, Layout, LoopRegion,
    Marker, MidiClip, Note, Output, PALETTE, Point, Project, Send, Target, Track, TrackKind,
    is_external,
};
use onda_time::{PPQ, Tick, TimeSignature, clamp_milli_bpm};
use serde_json::{Value, json};

use crate::params::{Params, to_beats};
use crate::{CommandError, Owner, Session, demo, err, lane, lanes};

/// What a command is and takes.
#[derive(Clone, Copy, Debug)]
pub struct CommandInfo {
    pub id: &'static str,
    pub label: &'static str,
    pub params: &'static str,
}

macro_rules! commands {
    ($($id:literal, $label:literal, $params:literal;)*) => {
        /// Every command, in menu order.
        pub const COMMANDS: &[CommandInfo] = &[
            $(CommandInfo { id: $id, label: $label, params: $params },)*
        ];
    };
}

commands! {
    "file.new", "New project", "name?, sample_rate?";
    "file.demo", "Open the demo project", "";
    "file.open", "Open project", "path, recover?, untitled? (recovered work with no file yet)";
    "file.save", "Save project", "path?";
    "file.stems", "Export stems", "path (folder), format? (wav flac aiff)";
    "file.export", "Export mix", "path (.wav .aiff .flac), bits? (16 24 32 32f), start?, end?, downmix? (fold surround to stereo)";
    "media.import", "Import audio", "path, track?, at?";
    "midi.import", "Import MIDI file", "path, at?";
    "midi.export", "Export MIDI file", "path";
    "notation.export", "Export score (MusicXML)", "path, track?, key? (-7 flats..7 sharps)";
    "edit.undo", "Undo", "";
    "edit.redo", "Redo", "";
    "track.add", "Add track", "kind (audio instrument bus), name?, instrument? (synth sampler drums fm, or clap:ID)";
    "track.remove", "Delete track", "track";
    "track.set", "Change track", "track, name?, color? ([r,g,b]), volume_db?, pan?, mute?, solo?, arm?, output? (\"master\" or a bus id), front? (-1 back..1 front), height? (0..1), width? (0..1), lfe_db?";
    "track.move", "Move track", "track, index";
    "track.duplicate", "Duplicate track", "track";
    "send.set", "Set send", "track, bus, level_db?, pre_fader?, remove?";
    "instrument.set", "Change instrument", "track, kind? (synth sampler drums fm, or clap:ID), param?, value?, media?";
    "device.add", "Add effect", "track, kind, index?";
    "device.remove", "Remove effect", "device";
    "device.set", "Change effect", "device, param?, value?, enabled?";
    "device.move", "Move effect", "device, index";
    "clip.add_midi", "New MIDI clip", "track, at, length?";
    "clip.move", "Move clip", "clip, at?, track?";
    "clip.trim", "Trim clip", "clip, start?, end?";
    "clip.split", "Split clip", "clip, at";
    "clip.duplicate", "Duplicate clip", "clip, at?";
    "clip.delete", "Delete clip", "clip";
    "clip.set", "Change clip", "clip, name?, muted?, gain_db?, fade_in_s?, fade_out_s?, reverse?";
    "clip.insert", "Paste clip", "track, at, clip (a clip object)";
    "clip.normalize", "Normalize clip", "clip";
    "clip.stretch", "Time stretch clip", "clip, ratio (0.25..4)";
    "clip.pitch", "Transpose audio clip", "clip, semitones (-24..24)";
    "note.add", "Add note", "clip, at, length, pitch, velocity?";
    "note.remove", "Delete note", "clip, at, pitch";
    "note.set", "Change note", "clip, at, pitch, new_at?, new_pitch?, length?, velocity?";
    "midi.quantize", "Quantize notes", "clip, grid, strength? (0..1)";
    "midi.transpose", "Transpose notes", "clip, semitones";
    "automation.set", "Set automation point", "track, target (volume pan front height width lfe send:ID param:DEVICE:NAME instrument:NAME), at, value, hold?, curve? (-1..1)";
    "automation.remove", "Remove automation", "track, target, at?";
    "automation.targets", "List what can be automated", "track";
    "tempo.set", "Set tempo", "bpm, at?";
    "tempo.signature", "Set time signature", "beats, unit";
    "marker.add", "Add marker", "at, name?";
    "marker.remove", "Remove marker", "at";
    "loop.set", "Set loop", "start, end, enabled?";
    "project.layout", "Change output format", "layout (2.0 5.1 7.1 5.1.2 5.1.4 7.1.2 7.1.4 7.1.6 9.1.4 9.1.6)";
    "analyze.loudness", "Measure loudness", "";
    "clip.notes", "List notes", "clip";
    "project.catalog", "List effects and instruments, with their settings", "plugin?";
    "project.info", "Describe project", "";
}

pub(crate) fn execute(
    session: &mut Session,
    id: &str,
    params: &Value,
) -> Result<Value, CommandError> {
    let p = Params(params);
    let Some(info) = COMMANDS.iter().find(|c| c.id == id) else {
        return err(format!("unknown command {id:?}"));
    };
    let label = info.label;
    match id {
        "file.new" => {
            let rate = p
                .opt_id("sample_rate")?
                .map_or(Ok(Project::DEFAULT_SAMPLE_RATE), |r| {
                    u32::try_from(r)
                        .ok()
                        .filter(|r| (8_000..=384_000).contains(r))
                        .map_or_else(|| err("the sample rate is out of range"), Ok)
                })?;
            session.replace(Session::new(Project::new(
                p.opt_str("name")?.unwrap_or("Untitled"),
                rate,
            )));
            Ok(json!({}))
        }
        "file.demo" => {
            session.replace(demo::demo()?);
            Ok(json!({}))
        }
        "file.open" => {
            let (opened, warnings) = crate::files::open(
                Path::new(p.str("path")?),
                p.opt_bool("recover")?.unwrap_or(false),
            )?;
            session.replace(opened);
            if p.opt_bool("untitled")?.unwrap_or(false) {
                session.detach();
            }
            Ok(json!({ "warnings": warnings }))
        }
        "file.save" => {
            let path = match p.opt_str("path")? {
                Some(path) => path.into(),
                None => match session.path() {
                    Some(path) => path.to_path_buf(),
                    None => return err("the project has no file yet: give a path"),
                },
            };
            let written = crate::files::save(session, &path)?;
            Ok(json!({ "path": written }))
        }
        "file.export" => export(session, &p),
        "file.stems" => crate::process::stems(session, &p),
        "clip.normalize" => crate::process::normalize(session, &p),
        "clip.stretch" => crate::process::time_stretch(session, &p),
        "clip.pitch" => crate::process::transpose(session, &p),
        "media.import" => {
            let path = Path::new(p.str("path")?);
            crate::files::import(session, path, p.opt_id("track")?, p.opt_time("at")?)
        }
        "midi.import" => {
            let path = Path::new(p.str("path")?);
            crate::files::import_midi(session, path, p.opt_time("at")?.unwrap_or(0))
        }
        "midi.export" => crate::files::export_midi(session, Path::new(p.str("path")?)),
        "notation.export" => crate::notation::export(session, &p),
        "edit.undo" => Ok(json!({ "undone": session.step_back()? })),
        "edit.redo" => Ok(json!({ "redone": session.step_forward()? })),
        "analyze.loudness" => loudness(session),
        "automation.targets" => targets(session.project(), p.id("track")?, session.plugins()),
        "project.info" => Ok(info_json(session)),
        "project.catalog" => catalog_json(session.plugins(), p.opt_str("plugin")?),
        "clip.notes" => notes_json(session.project(), p.id("clip")?),
        _ => {
            // Out of the way while the project is changed, then back.
            let plugins = std::mem::take(&mut session.plugins);
            let known = plugins.0.as_deref().map(|p| p as &dyn Externals);
            let out = session.edit(label, |project| edit(project, id, &p, known));
            session.plugins = plugins;
            out
        }
    }
}

fn track_of<'a>(project: &'a mut Project, p: &Params) -> Result<&'a mut Track, CommandError> {
    let id = p.id("track")?;
    project
        .track_mut(id)
        .map_or_else(|| err(format!("there is no track {id}")), Ok)
}

fn clip_of<'a>(project: &'a mut Project, p: &Params) -> Result<&'a mut Clip, CommandError> {
    let id = p.id("clip")?;
    project
        .clip_mut(id)
        .map_or_else(|| err(format!("there is no clip {id}")), Ok)
}

fn midi_of<'a>(project: &'a mut Project, p: &Params) -> Result<&'a mut MidiClip, CommandError> {
    match &mut clip_of(project, p)?.content {
        Content::Midi(m) => Ok(m),
        Content::Audio(_) => err("that is not a MIDI clip"),
    }
}

fn device_of<'a>(project: &'a mut Project, p: &Params) -> Result<&'a mut Device, CommandError> {
    let id = p.id("device")?;
    project
        .tracks
        .iter_mut()
        .chain(std::iter::once(&mut project.master))
        .flat_map(|t| t.inserts.iter_mut())
        .find(|d| d.id == id)
        .map_or_else(|| err(format!("there is no effect {id}")), Ok)
}

/// The kind of a new effect: one of Onda's, or a plug-in that is installed.
fn effect_kind(name: &str, plugins: Option<&dyn Externals>) -> Result<String, CommandError> {
    if is_external(name) {
        return match plugins.and_then(|p| p.describe(name)) {
            Some(found) if found.instrument => err(format!(
                "{} is an instrument: set it on an instrument track, not among the effects",
                found.name
            )),
            Some(_) => Ok(name.to_owned()),
            None => err(format!("there is no plug-in {name:?}")),
        };
    }
    if let Some(kind) = EffectKind::from_id(name) {
        return Ok(kind.id().into());
    }
    let all: Vec<_> = EffectKind::ALL.iter().map(|k| k.id()).collect();
    err(format!(
        "no effect {name:?}; there is {} and plug-ins as clap:ID",
        all.join(", ")
    ))
}

/// The kind of an instrument: one of Onda's, or a plug-in instrument that is installed.
fn instrument_kind(
    name: &str,
    plugins: Option<&dyn Externals>,
) -> Result<(InstrumentKind, Option<String>), CommandError> {
    if is_external(name) {
        return match plugins.and_then(|p| p.describe(name)) {
            Some(found) if found.instrument => Ok((InstrumentKind::Clap, Some(name.to_owned()))),
            Some(found) => err(format!(
                "{} is an effect: add it to a track's effects",
                found.name
            )),
            None => err(format!("there is no plug-in {name:?}")),
        };
    }
    if let Some(kind) = InstrumentKind::from_id(name) {
        return Ok((kind, None));
    }
    let all: Vec<_> = InstrumentKind::ALL.iter().map(|k| k.id()).collect();
    err(format!(
        "no instrument {name:?}; there is {} and plug-ins as clap:ID",
        all.join(", ")
    ))
}

/// Set a plug-in's control, named by its number or its name, among the settings kept for it.
fn set_plugin_param(
    kind: &str,
    values: &mut BTreeMap<String, f32>,
    plugins: Option<&dyn Externals>,
    p: &Params,
) -> Result<(), CommandError> {
    let Some(found) = plugins.and_then(|x| x.describe(kind)) else {
        return err(format!("there is no plug-in {kind:?}"));
    };
    let name = p.str("param")?;
    let Some(param) = found
        .params
        .iter()
        .find(|x| x.id == name)
        .or_else(|| found.params.iter().find(|x| x.name == name))
    else {
        return err(format!("{} has no setting {name:?}", found.name));
    };
    let value = param.clamp(p.number("value")? as f32);
    values.insert(param.id.clone(), value);
    Ok(())
}

fn param_in(list: &'static [ParamInfo], name: &str) -> Result<&'static ParamInfo, CommandError> {
    list.iter().find(|i| i.id == name).map_or_else(
        || {
            let names: Vec<_> = list.iter().map(|i| i.id).collect();
            err(format!(
                "no setting {name:?}; there is {}",
                names.join(", ")
            ))
        },
        Ok,
    )
}

fn set_param(
    values: &mut BTreeMap<String, f32>,
    list: &'static [ParamInfo],
    p: &Params,
) -> Result<(), CommandError> {
    let info = param_in(list, p.str("param")?)?;
    let value = info.clamp(p.number("value")? as f32);
    values.insert(info.id.into(), value);
    Ok(())
}

fn parse_target(text: &str) -> Result<Target, CommandError> {
    let mut parts = text.splitn(3, ':');
    match (parts.next(), parts.next(), parts.next()) {
        (Some("volume"), None, None) => Ok(Target::Volume),
        (Some("pan"), None, None) => Ok(Target::Pan),
        (Some("front"), None, None) => Ok(Target::Front),
        (Some("height"), None, None) => Ok(Target::Height),
        (Some("width"), None, None) => Ok(Target::Width),
        (Some("lfe"), None, None) => Ok(Target::Lfe),
        (Some("instrument"), Some(name), None) => Ok(Target::Instrument(name.into())),
        (Some("send"), Some(id), None) => id
            .parse()
            .map(Target::Send)
            .or_else(|_| err("send:ID needs a bus id")),
        (Some("param"), Some(device), Some(name)) => match device.parse() {
            Ok(device) => Ok(Target::Param {
                device,
                param: name.into(),
            }),
            Err(_) => err("param:DEVICE:NAME needs an effect id"),
        },
        _ => err(
            "the target is volume, pan, front, height, width, lfe, send:ID, param:DEVICE:NAME \
             or instrument:NAME",
        ),
    }
}

/// How `automation.set` writes a target.
pub fn target_text(target: &Target) -> String {
    match target {
        Target::Volume => "volume".into(),
        Target::Pan => "pan".into(),
        Target::Front => "front".into(),
        Target::Height => "height".into(),
        Target::Width => "width".into(),
        Target::Lfe => "lfe".into(),
        Target::Send(bus) => format!("send:{bus}"),
        Target::Param { device, param } => format!("param:{device}:{param}"),
        Target::Instrument(param) => format!("instrument:{param}"),
    }
}

fn targets(
    project: &Project,
    track: Id,
    plugins: Option<&dyn Externals>,
) -> Result<Value, CommandError> {
    let found = lanes(project, track, plugins);
    if found.is_empty() {
        return err(format!("there is no track {track}"));
    }
    Ok(found
        .iter()
        .map(|l| {
            json!({
                "target": target_text(&l.target),
                "name": l.name,
                "unit": l.unit,
                "min": l.min,
                "max": l.max,
                "value": l.value,
                "effect": match l.owner {
                    Owner::Effect(_, kind) => Some(kind.id().to_owned()),
                    Owner::Plugin(device) => project
                        .track(track)
                        .and_then(|t| t.device(device))
                        .map(|d| d.kind.clone()),
                    _ => None,
                },
            })
        })
        .collect())
}

/// Delete the clip and return it with its track's id.
fn take_clip(project: &mut Project, id: Id) -> Result<(Id, Clip), CommandError> {
    for track in &mut project.tracks {
        if let Some(i) = track.clips.iter().position(|c| c.id == id) {
            return Ok((track.id, track.clips.remove(i)));
        }
    }
    err(format!("there is no clip {id}"))
}

fn place_clip(project: &mut Project, track: Id, clip: Clip) -> Result<(), CommandError> {
    let Some(track) = project.track_mut(track) else {
        return err(format!("there is no track {track}"));
    };
    let at = track.clips.partition_point(|c| c.start <= clip.start);
    track.clips.insert(at, clip);
    Ok(())
}

/// The part of an audio clip from `skip` frames in, `frames` long.
fn part(audio: AudioClip, skip: u64, frames: u64) -> AudioClip {
    let offset = if audio.reverse {
        // A reversed clip starts at the far end of its region.
        audio.offset + (audio.frames - skip - frames)
    } else {
        audio.offset + skip
    };
    let fade_in = if skip == 0 {
        audio.fade_in.min(frames)
    } else {
        0
    };
    let fade_out = if skip + frames == audio.frames {
        audio.fade_out.min(frames - fade_in)
    } else {
        0
    };
    AudioClip {
        offset,
        frames,
        fade_in,
        fade_out,
        ..audio
    }
}

/// Cut `clip` at `at`, keeping the first piece and returning the second.
fn split(project: &mut Project, clip: Id, at: Tick) -> Result<Id, CommandError> {
    let new_id = project.allocate_id();
    let tempo = project.tempo.clone();
    let rate = project.sample_rate;
    let (track, mut left) = take_clip(project, clip)?;
    if at <= left.start || at >= project.clip_end_tick(&left) {
        return err("the split point is outside the clip");
    }
    let mut right = left.clone();
    right.id = new_id;
    right.start = at;
    match (&mut left.content, &mut right.content) {
        (Content::Audio(a), Content::Audio(b)) => {
            let head = tempo.sample_at(at, rate) - tempo.sample_at(left.start, rate);
            if head == 0 || head >= a.frames {
                return err("the split point is outside the clip");
            }
            let whole = *a;
            *a = part(whole, 0, head);
            *b = part(whole, head, whole.frames - head);
        }
        (Content::Midi(a), Content::Midi(b)) => {
            let cut = at - left.start;
            b.length = a.length - cut;
            a.length = cut;
            a.notes.retain(|n| n.start < cut);
            for n in &mut a.notes {
                n.length = n.length.min(cut - n.start);
            }
            b.notes.retain_mut(|n| {
                if n.start >= cut {
                    n.start -= cut;
                    true
                } else {
                    false
                }
            });
        }
        _ => return err("that clip cannot be split"),
    }
    place_clip(project, track, left)?;
    place_clip(project, track, right)?;
    Ok(new_id)
}

fn trim(
    project: &mut Project,
    clip: Id,
    start: Option<Tick>,
    end: Option<Tick>,
) -> Result<(), CommandError> {
    let tempo = project.tempo.clone();
    let rate = project.sample_rate;
    let (track, mut clip) = take_clip(project, clip)?;
    let old_start = clip.start;
    let new_start = start.unwrap_or(old_start);
    let new_end = end.unwrap_or_else(|| project.clip_end_tick(&clip));
    if new_end <= new_start {
        return err("a clip cannot end before it starts");
    }
    match &mut clip.content {
        Content::Audio(a) => {
            let media_frames = project.media(a.media).map_or(0, |m| m.frames);
            // Work in frames of the media, counted in playing order.
            let (before, after) = if a.reverse {
                (media_frames - a.offset - a.frames, a.offset)
            } else {
                (a.offset, media_frames - a.offset - a.frames)
            };
            let s0 = tempo.sample_at(old_start, rate) as i128;
            let from = (tempo.sample_at(new_start, rate) as i128 - s0).max(-(before as i128));
            let to = match end {
                Some(end) => tempo.sample_at(end, rate) as i128 - s0,
                None => a.frames as i128,
            }
            .min(a.frames as i128 + after as i128);
            if to <= from {
                return err("there is no audio left in that range");
            }
            let frames = (to - from) as u64;
            let first = before as i128 + from;
            a.offset = if a.reverse {
                (media_frames as i128 - first - frames as i128) as u64
            } else {
                first as u64
            };
            a.frames = frames;
            a.fade_in = a.fade_in.min(frames);
            a.fade_out = a.fade_out.min(frames - a.fade_in);
            clip.start = if from == tempo.sample_at(new_start, rate) as i128 - s0 {
                new_start
            } else {
                tempo.tick_at((s0 + from).max(0) as u64, rate)
            };
        }
        Content::Midi(m) => {
            if new_start >= old_start {
                let cut = new_start - old_start;
                m.notes.retain_mut(|n| {
                    if n.start >= cut {
                        n.start -= cut;
                        true
                    } else {
                        false
                    }
                });
            } else {
                for n in &mut m.notes {
                    n.start += old_start - new_start;
                }
            }
            clip.start = new_start;
            m.length = new_end - new_start;
            let length = m.length;
            m.notes.retain(|n| n.start < length);
        }
    }
    place_clip(project, track, clip)
}

/// A copy of a track beside the original, with new ids for everything inside it.
fn duplicate_track(project: &mut Project, id: Id) -> Result<Value, CommandError> {
    let Some(from) = project.tracks.iter().position(|t| t.id == id) else {
        return err(format!("there is no track {id}"));
    };
    let Some(mut copy) = project.tracks.get(from).cloned() else {
        return err(format!("there is no track {id}"));
    };
    copy.id = project.allocate_id();
    copy.name = format!("{} 2", copy.name).chars().take(64).collect();
    copy.arm = false;
    for clip in &mut copy.clips {
        clip.id = project.allocate_id();
    }
    let mut devices = std::collections::HashMap::new();
    for device in &mut copy.inserts {
        let new = project.allocate_id();
        devices.insert(device.id, new);
        device.id = new;
    }
    for lane in &mut copy.lanes {
        if let Target::Param { device, .. } = &mut lane.target
            && let Some(new) = devices.get(device)
        {
            *device = *new;
        }
    }
    let new = copy.id;
    project.tracks.insert(from + 1, copy);
    Ok(json!({ "track": new }))
}

fn edit(
    project: &mut Project,
    id: &str,
    p: &Params,
    plugins: Option<&dyn Externals>,
) -> Result<Value, CommandError> {
    match id {
        "track.add" => {
            let kind = match p.str("kind")? {
                "audio" => TrackKind::Audio,
                "instrument" => TrackKind::Instrument,
                "bus" => TrackKind::Bus,
                other => return err(format!("no track kind {other:?}")),
            };
            let new = project.allocate_id();
            let color = PALETTE[project.tracks.len() % PALETTE.len()];
            let count = project.tracks.iter().filter(|t| t.kind == kind).count() + 1;
            let default = match kind {
                TrackKind::Audio => format!("Audio {count}"),
                TrackKind::Instrument => format!("Instrument {count}"),
                _ => format!("Bus {count}"),
            };
            let name = p.opt_str("name")?.map_or(default, str::to_owned);
            let mut track = Track::new(new, name, kind, color);
            if let Some(instrument) = p.opt_str("instrument")? {
                if track.kind != TrackKind::Instrument {
                    return err("only instrument tracks have an instrument");
                }
                let (kind, plugin) = instrument_kind(instrument, plugins)?;
                track.instrument = Some(Instrument {
                    kind,
                    plugin,
                    ..Instrument::default()
                });
            }
            project.tracks.push(track);
            Ok(json!({ "track": new }))
        }
        "track.remove" => {
            let gone = p.id("track")?;
            let before = project.tracks.len();
            project.tracks.retain(|t| t.id != gone);
            if project.tracks.len() == before {
                return err(format!("there is no track {gone}"));
            }
            for track in &mut project.tracks {
                if track.output == Output::Bus(gone) {
                    track.output = Output::Master;
                }
                track.sends.retain(|s| s.target != gone);
                track.lanes.retain(|l| l.target != Target::Send(gone));
            }
            Ok(json!({}))
        }
        "track.set" => {
            let output = match p.0.get("output") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s == "master" => Some(Output::Master),
                Some(_) => Some(Output::Bus(p.id("output")?)),
            };
            let color = match p.0.get("color") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    serde_json::from_value::<[u8; 3]>(v.clone())
                        .or_else(|_| err("color is three numbers from 0 to 255"))?,
                ),
            };
            let track = track_of(project, p)?;
            if let Some(name) = p.opt_str("name")? {
                track.name = name.into();
            }
            if let Some(color) = color {
                track.color = color;
            }
            if let Some(db) = p.opt_number("volume_db")? {
                track.volume_db =
                    (db as f32).clamp(onda_dsp::SILENCE_DB, onda_project::limits::MAX_VOLUME_DB);
            }
            if let Some(pan) = p.opt_number("pan")? {
                track.pan = (pan as f32).clamp(-1.0, 1.0);
            }
            if let Some(front) = p.opt_number("front")? {
                track.surround.front = (front as f32).clamp(-1.0, 1.0);
            }
            if let Some(height) = p.opt_number("height")? {
                track.surround.height = (height as f32).clamp(0.0, 1.0);
            }
            if let Some(width) = p.opt_number("width")? {
                track.surround.width = (width as f32).clamp(0.0, 1.0);
            }
            if let Some(db) = p.opt_number("lfe_db")? {
                track.surround.lfe_db =
                    (db as f32).clamp(onda_dsp::SILENCE_DB, onda_project::limits::MAX_VOLUME_DB);
            }
            if let Some(v) = p.opt_bool("mute")? {
                track.mute = v;
            }
            if let Some(v) = p.opt_bool("solo")? {
                track.solo = v;
            }
            if let Some(v) = p.opt_bool("arm")? {
                track.arm = v;
            }
            if let Some(output) = output {
                track.output = output;
            }
            Ok(json!({}))
        }
        "track.move" => {
            let moved = p.id("track")?;
            let index = p.id("index")?;
            let Some(from) = project.tracks.iter().position(|t| t.id == moved) else {
                return err(format!("there is no track {moved}"));
            };
            let track = project.tracks.remove(from);
            let to = usize::try_from(index)
                .unwrap_or(usize::MAX)
                .min(project.tracks.len());
            project.tracks.insert(to, track);
            Ok(json!({}))
        }
        "track.duplicate" => duplicate_track(project, p.id("track")?),
        "send.set" => {
            let bus = p.id("bus")?;
            let track = track_of(project, p)?;
            if p.opt_bool("remove")? == Some(true) {
                track.sends.retain(|s| s.target != bus);
                track.lanes.retain(|l| l.target != Target::Send(bus));
                return Ok(json!({}));
            }
            let level = p.opt_number("level_db")?.map(|db| {
                (db as f32).clamp(onda_dsp::SILENCE_DB, onda_project::limits::MAX_VOLUME_DB)
            });
            let pre = p.opt_bool("pre_fader")?;
            match track.sends.iter_mut().find(|s| s.target == bus) {
                Some(send) => {
                    send.level_db = level.unwrap_or(send.level_db);
                    send.pre_fader = pre.unwrap_or(send.pre_fader);
                }
                None => track.sends.push(Send {
                    target: bus,
                    level_db: level.unwrap_or(-12.0),
                    pre_fader: pre.unwrap_or(false),
                }),
            }
            Ok(json!({}))
        }
        "instrument.set" => {
            let kind = match p.opt_str("kind")? {
                Some(k) => Some(instrument_kind(k, plugins)?),
                None => None,
            };
            let media = p.opt_id("media")?;
            let track = track_of(project, p)?;
            let Some(instrument) = &mut track.instrument else {
                return err("that track has no instrument");
            };
            if let Some((kind, plugin)) = kind
                && (kind != instrument.kind || plugin != instrument.plugin)
            {
                instrument.kind = kind;
                instrument.plugin = plugin;
                instrument.params.clear();
                // The automation was of the other instrument's settings.
                track
                    .lanes
                    .retain(|l| !matches!(l.target, Target::Instrument(_)));
            }
            if media.is_some() {
                instrument.media = media;
            }
            if p.has("param") {
                match &instrument.plugin {
                    Some(kind) => set_plugin_param(kind, &mut instrument.params, plugins, p)?,
                    None => set_param(
                        &mut instrument.params,
                        instrument_params(instrument.kind),
                        p,
                    )?,
                }
            }
            Ok(json!({}))
        }
        "device.add" => {
            let kind = effect_kind(p.str("kind")?, plugins)?;
            let new = project.allocate_id();
            let index = p.opt_id("index")?;
            let track = track_of(project, p)?;
            let at = index.map_or(track.inserts.len(), |i| {
                usize::try_from(i)
                    .unwrap_or(usize::MAX)
                    .min(track.inserts.len())
            });
            track.inserts.insert(
                at,
                Device {
                    id: new,
                    kind,
                    enabled: true,
                    params: BTreeMap::new(),
                },
            );
            Ok(json!({ "device": new }))
        }
        "device.remove" => {
            let gone = device_of(project, p)?.id;
            for track in project
                .tracks
                .iter_mut()
                .chain(std::iter::once(&mut project.master))
            {
                track.inserts.retain(|d| d.id != gone);
                track.lanes.retain(
                    |l| !matches!(l.target, Target::Param { device, .. } if device == gone),
                );
            }
            Ok(json!({}))
        }
        "device.set" => {
            let device = device_of(project, p)?;
            if let Some(enabled) = p.opt_bool("enabled")? {
                device.enabled = enabled;
            }
            if p.has("param") {
                if is_external(&device.kind) {
                    set_plugin_param(&device.kind, &mut device.params, plugins, p)?;
                } else {
                    let Some(kind) = EffectKind::from_id(&device.kind) else {
                        return err("unknown effect");
                    };
                    set_param(&mut device.params, kind.params(), p)?;
                }
            }
            Ok(json!({}))
        }
        "device.move" => {
            let moved = device_of(project, p)?.id;
            let index = usize::try_from(p.id("index")?).unwrap_or(usize::MAX);
            for track in project
                .tracks
                .iter_mut()
                .chain(std::iter::once(&mut project.master))
            {
                if let Some(from) = track.inserts.iter().position(|d| d.id == moved) {
                    let device = track.inserts.remove(from);
                    track.inserts.insert(index.min(track.inserts.len()), device);
                    break;
                }
            }
            Ok(json!({}))
        }
        "clip.add_midi" => {
            let at = p.time("at")?;
            let bar = project.tempo.signature.ticks_per_bar();
            let length = p.opt_time("length")?.unwrap_or(bar);
            let new = project.allocate_id();
            let track = track_of(project, p)?.id;
            place_clip(
                project,
                track,
                Clip {
                    id: new,
                    name: String::new(),
                    start: at,
                    content: Content::Midi(MidiClip {
                        length,
                        notes: Vec::new(),
                    }),
                    muted: false,
                },
            )?;
            Ok(json!({ "clip": new }))
        }
        "clip.move" => {
            let clip_id = p.id("clip")?;
            let (from, mut clip) = take_clip(project, clip_id)?;
            if let Some(at) = p.opt_time("at")? {
                clip.start = at;
            }
            let to = p.opt_id("track")?.unwrap_or(from);
            place_clip(project, to, clip)?;
            Ok(json!({}))
        }
        "clip.trim" => {
            trim(
                project,
                p.id("clip")?,
                p.opt_time("start")?,
                p.opt_time("end")?,
            )?;
            Ok(json!({}))
        }
        "clip.split" => {
            let new = split(project, p.id("clip")?, p.time("at")?)?;
            Ok(json!({ "clip": new }))
        }
        "clip.duplicate" => {
            let source = p.id("clip")?;
            let (track, clip) = take_clip(project, source)?;
            let mut copy = clip.clone();
            copy.id = project.allocate_id();
            copy.start = p
                .opt_time("at")?
                .unwrap_or_else(|| project.clip_end_tick(&clip));
            let new = copy.id;
            place_clip(project, track, clip)?;
            place_clip(project, track, copy)?;
            Ok(json!({ "clip": new }))
        }
        "clip.insert" => {
            let at = p.time("at")?;
            let Some(value) = p.0.get("clip") else {
                return err("\"clip\" must be a clip object");
            };
            let mut clip: Clip = serde_json::from_value(value.clone())
                .or_else(|e| err(format!("that is not a clip: {e}")))?;
            let track = track_of(project, p)?.id;
            clip.id = project.allocate_id();
            clip.start = at;
            let new = clip.id;
            place_clip(project, track, clip)?;
            Ok(json!({ "clip": new }))
        }
        "clip.delete" => {
            take_clip(project, p.id("clip")?)?;
            Ok(json!({}))
        }
        "clip.set" => {
            let rate = f64::from(project.sample_rate);
            let fade = |key: &str| -> Result<Option<u64>, CommandError> {
                Ok(p.opt_number(key)?.map(|s| (s.max(0.0) * rate) as u64))
            };
            let (fade_in, fade_out) = (fade("fade_in_s")?, fade("fade_out_s")?);
            let clip = clip_of(project, p)?;
            if let Some(name) = p.opt_str("name")? {
                clip.name = name.into();
            }
            if let Some(muted) = p.opt_bool("muted")? {
                clip.muted = muted;
            }
            match &mut clip.content {
                Content::Audio(a) => {
                    if let Some(db) = p.opt_number("gain_db")? {
                        a.gain_db = (db as f32).clamp(onda_dsp::SILENCE_DB, 48.0);
                    }
                    if let Some(f) = fade_in {
                        a.fade_in = f.min(a.frames);
                        a.fade_out = a.fade_out.min(a.frames - a.fade_in);
                    }
                    if let Some(f) = fade_out {
                        a.fade_out = f.min(a.frames);
                        a.fade_in = a.fade_in.min(a.frames - a.fade_out);
                    }
                    if let Some(r) = p.opt_bool("reverse")? {
                        a.reverse = r;
                    }
                }
                Content::Midi(_) => {
                    if fade_in.is_some() || fade_out.is_some() || p.has("gain_db") {
                        return err("gain and fades belong to audio clips");
                    }
                }
            }
            Ok(json!({}))
        }
        "note.add" => {
            let start = p.time("at")?;
            let length = p.time("length")?.max(1);
            let pitch = p.byte("pitch", 127)?;
            let velocity = if p.has("velocity") {
                p.byte("velocity", 127)?.max(1)
            } else {
                100
            };
            let clip = midi_of(project, p)?;
            if start >= clip.length {
                return err("the note starts after the clip ends");
            }
            if clip
                .notes
                .iter()
                .any(|n| n.pitch == pitch && n.start == start)
            {
                return err("there is already a note there");
            }
            let at = clip.notes.partition_point(|n| n.start <= start);
            clip.notes.insert(
                at,
                Note {
                    start,
                    length,
                    pitch,
                    velocity,
                },
            );
            Ok(json!({}))
        }
        "note.remove" | "note.set" => {
            let start = p.time("at")?;
            let pitch = p.byte("pitch", 127)?;
            let clip = midi_of(project, p)?;
            let Some(i) = clip
                .notes
                .iter()
                .position(|n| n.pitch == pitch && n.start == start)
            else {
                return err("there is no note there");
            };
            let mut note = clip.notes.remove(i);
            if id == "note.set" {
                if let Some(at) = p.opt_time("new_at")? {
                    note.start = at.min(clip.length.saturating_sub(1));
                }
                if p.has("new_pitch") {
                    note.pitch = p.byte("new_pitch", 127)?;
                }
                if let Some(length) = p.opt_time("length")? {
                    note.length = length.max(1);
                }
                if p.has("velocity") {
                    note.velocity = p.byte("velocity", 127)?.max(1);
                }
                let at = clip.notes.partition_point(|n| n.start <= note.start);
                clip.notes.insert(at, note);
            }
            Ok(json!({}))
        }
        "midi.quantize" => {
            let grid = p.time("grid")?;
            if grid == 0 {
                return err("the grid cannot be zero");
            }
            let strength = p.opt_number("strength")?.unwrap_or(1.0).clamp(0.0, 1.0);
            let clip = midi_of(project, p)?;
            let length = clip.length;
            for note in &mut clip.notes {
                let target = (note.start + grid / 2) / grid * grid;
                let moved = note.start as f64 + (target as f64 - note.start as f64) * strength;
                note.start = (moved.round() as u64).min(length.saturating_sub(1));
            }
            clip.notes.sort_by_key(|n| n.start);
            Ok(json!({}))
        }
        "midi.transpose" => {
            let semitones = p.number("semitones")?.round();
            if !(-127.0..=127.0).contains(&semitones) {
                return err("the change is between -127 and 127 semitones");
            }
            let semitones = semitones as i32;
            let clip = midi_of(project, p)?;
            for note in &mut clip.notes {
                note.pitch = (i32::from(note.pitch) + semitones).clamp(0, 127) as u8;
            }
            // Notes pushed against an end of the keyboard may now coincide.
            let mut seen = std::collections::HashSet::new();
            clip.notes.retain(|n| seen.insert((n.start, n.pitch)));
            Ok(json!({}))
        }
        "automation.set" => {
            let target = parse_target(p.str("target")?)?;
            let at = p.time("at")?;
            let value = p.number("value")? as f32;
            let hold = p.opt_bool("hold")?.unwrap_or(false);
            let curve = p.opt_number("curve")?.unwrap_or(0.0) as f32;
            let id = track_of(project, p)?.id;
            let Some(info) = lane(project, id, &target, plugins) else {
                return err("that track has no such control");
            };
            let value = info.accept(value);
            let curve = curve.clamp(-1.0, 1.0);
            let track = track_of(project, p)?;
            let index = match track.lanes.iter().position(|l| l.target == target) {
                Some(i) => i,
                None => {
                    track.lanes.push(Lane {
                        target,
                        points: Vec::new(),
                    });
                    track.lanes.len() - 1
                }
            };
            if let Some(lane) = track.lanes.get_mut(index) {
                lane.points.retain(|pt| pt.at != at);
                let i = lane.points.partition_point(|pt| pt.at < at);
                lane.points.insert(
                    i,
                    Point {
                        at,
                        value,
                        hold,
                        curve,
                    },
                );
            }
            Ok(json!({}))
        }
        "automation.remove" => {
            let target = parse_target(p.str("target")?)?;
            let at = p.opt_time("at")?;
            let track = track_of(project, p)?;
            if let Some(at) = at {
                for lane in track.lanes.iter_mut().filter(|l| l.target == target) {
                    lane.points.retain(|pt| pt.at != at);
                }
                track.lanes.retain(|l| !l.points.is_empty());
            } else {
                track.lanes.retain(|l| l.target != target);
            }
            Ok(json!({}))
        }
        "tempo.set" => {
            let bpm = p.number("bpm")?;
            if !(20.0..=999.0).contains(&bpm) {
                return err("the tempo is between 20 and 999 beats per minute");
            }
            let at = p.opt_time("at")?.unwrap_or(0);
            project
                .tempo
                .set(at, clamp_milli_bpm((bpm * 1000.0).round() as u32));
            Ok(json!({}))
        }
        "tempo.signature" => {
            let signature = TimeSignature {
                beats: p.byte("beats", 32)?,
                unit: p.byte("unit", 32)?,
            };
            if !signature.is_valid() {
                return err("that time signature is not supported");
            }
            project.tempo.signature = signature;
            Ok(json!({}))
        }
        "marker.add" => {
            let at = p.time("at")?;
            let name = p
                .opt_str("name")?
                .map_or_else(|| format!("{}", project.markers.len() + 1), str::to_owned);
            project.markers.retain(|m| m.at != at);
            let i = project.markers.partition_point(|m| m.at < at);
            project.markers.insert(i, Marker { at, name });
            Ok(json!({}))
        }
        "marker.remove" => {
            let at = p.time("at")?;
            project.markers.retain(|m| m.at != at);
            Ok(json!({}))
        }
        "project.layout" => {
            let name = p.str("layout")?;
            project.layout = Layout::from_id(name).map_or_else(
                || {
                    let all: Vec<_> = Layout::ALL.iter().map(|l| l.id()).collect();
                    err(format!("no format {name:?}; there is {}", all.join(", ")))
                },
                Ok,
            )?;
            Ok(json!({}))
        }
        "loop.set" => {
            let (start, end) = (p.time("start")?, p.time("end")?);
            if end <= start {
                return err("the loop must end after it starts");
            }
            project.loop_region = Some(LoopRegion {
                start,
                end,
                enabled: p.opt_bool("enabled")?.unwrap_or(true),
            });
            Ok(json!({}))
        }
        _ => err(format!("unknown command {id:?}")),
    }
}

fn export(session: &mut Session, p: &Params) -> Result<Value, CommandError> {
    let path = Path::new(p.str("path")?);
    let Some(format) = FileFormat::from_path(path) else {
        return err("export to a .wav, .aiff or .flac file");
    };
    let bits = match p.0.get("bits") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(v) => Some(v.to_string()),
    };
    let sample = match bits.as_deref() {
        Some("16") => SampleFormat::Int16,
        None | Some("24") => SampleFormat::Int24,
        Some("32") => SampleFormat::Int32,
        Some("32f" | "float") => SampleFormat::Float32,
        Some(other) => return err(format!("no bit depth {other:?}: 16, 24, 32 or 32f")),
    };
    let project = session.project().clone();
    let at = |key: &str| -> Result<Option<u64>, CommandError> {
        Ok(p.opt_time(key)?
            .map(|t| project.tempo.sample_at(t, project.sample_rate)))
    };
    let options = RenderOptions {
        start: at("start")?.unwrap_or(0),
        end: at("end")?,
        downmix: p.opt_bool("downmix")?.unwrap_or(false),
    };
    let audio = session.mix(&project, options)?;
    if audio.frames() == 0 {
        return err("there is nothing to export in that range");
    }
    let layout = if options.downmix {
        Layout::Stereo
    } else {
        project.layout
    };
    write_mix(path, &audio, format, sample, layout)?;
    let peak = audio
        .channels
        .iter()
        .flatten()
        .fold(0.0f32, |m, x| m.max(x.abs()));
    Ok(json!({
        "path": path,
        "layout": layout.id(),
        "seconds": audio.seconds(),
        "sample_peak_dbfs": onda_dsp::gain_to_db(peak),
        "clipped": !sample.is_float() && peak > 1.0,
    }))
}

/// Write a mix in `layout`. A surround WAV says which speakers its channels are for, where the
/// format can.
pub(crate) fn write_mix(
    path: &Path,
    audio: &AudioData,
    format: FileFormat,
    sample: SampleFormat,
    layout: Layout,
) -> Result<(), CommandError> {
    if !layout.is_surround() {
        onda_media::write_file(path, audio, format, sample)?;
        return Ok(());
    }
    if format != FileFormat::Wav {
        return err("export surround mixes to .wav, or fold them down to stereo");
    }
    let data = onda_media::encode_wav(audio, sample, layout.wav_mask())?;
    onda_media::write_atomic(path, &data)?;
    Ok(())
}

fn loudness(session: &mut Session) -> Result<Value, CommandError> {
    let project = session.project().clone();
    let audio = session.mix(&project, RenderOptions::default())?;
    let channels: Vec<&[f32]> = audio.channels.iter().map(Vec::as_slice).collect();
    let weights = session.project().layout.loudness_weights();
    let mut meter = LoudnessMeter::with_weights(audio.sample_rate, weights);
    meter.push(&channels);
    let report = meter.report();
    let sample_peak = audio
        .channels
        .iter()
        .flatten()
        .fold(0.0f32, |m, x| m.max(x.abs()));
    let inter = channels.iter().map(|c| true_peak(c)).fold(0.0f32, f32::max);
    let db = |x: f32| (x > 0.0).then(|| onda_dsp::gain_to_db(x));
    Ok(json!({
        "seconds": audio.seconds(),
        "integrated_lufs": report.integrated_lufs,
        "momentary_max_lufs": report.momentary_max_lufs,
        "short_term_max_lufs": report.short_term_max_lufs,
        "range_lu": report.range_lu,
        "true_peak_dbtp": db(inter),
        "sample_peak_dbfs": db(sample_peak),
    }))
}

fn info_json(session: &Session) -> Value {
    let project = session.project();
    let tracks: Vec<Value> = project
        .tracks
        .iter()
        .chain(std::iter::once(&project.master))
        .map(|t| {
            json!({
                "id": t.id,
                "name": t.name,
                "kind": t.kind,
                "volume_db": t.volume_db,
                "pan": t.pan,
                "surround": t.surround,
                "mute": t.mute,
                "solo": t.solo,
                "output": match t.output {
                    Output::Master => json!("master"),
                    Output::Bus(bus) => json!(bus),
                },
                "sends": t.sends.iter().map(|s| json!({
                    "bus": s.target, "level_db": s.level_db, "pre_fader": s.pre_fader,
                })).collect::<Vec<_>>(),
                "automated": t.lanes.iter().map(|l| target_text(&l.target)).collect::<Vec<_>>(),
                "instrument": t.instrument.as_ref().map(|i| json!({
                    "kind": i.plugin.clone().unwrap_or_else(|| i.kind.id().into()),
                    "params": i.params,
                })),
                "effects": t.inserts.iter().map(|d| json!({
                    "id": d.id, "kind": d.kind, "enabled": d.enabled, "params": d.params,
                })).collect::<Vec<_>>(),
                "clips": t.clips.iter().map(|c| json!({
                    "id": c.id,
                    "at": to_beats(c.start),
                    "end": to_beats(project.clip_end_tick(c)),
                    "type": match c.content { Content::Audio(_) => "audio", Content::Midi(_) => "midi" },
                    "notes": match &c.content { Content::Midi(m) => Some(m.notes.len()), Content::Audio(_) => None },
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "name": project.name,
        "sample_rate": project.sample_rate,
        "layout": project.layout.id(),
        "bpm": project.tempo.milli_bpm_at(0) as f64 / 1000.0,
        "signature": [project.tempo.signature.beats, project.tempo.signature.unit],
        "beats": project.end_sample() as f64 / f64::from(project.sample_rate)
            * project.tempo.milli_bpm_at(0) as f64 / 60_000.0,
        "seconds": project.end_sample() as f64 / f64::from(project.sample_rate),
        "ppq": PPQ,
        "tracks": tracks,
    })
}

fn param_json(params: &[ParamInfo]) -> Vec<Value> {
    params
        .iter()
        .map(|p| {
            json!({
                "id": p.id, "name": p.name, "unit": p.unit,
                "min": p.min, "max": p.max, "default": p.default,
            })
        })
        .collect()
}

/// Every plug-in, without its settings: there can be hundreds, with hundreds of settings each.
fn plugins_json(plugins: &dyn Externals) -> Vec<Value> {
    plugins
        .kinds()
        .iter()
        .filter_map(|kind| {
            let found = plugins.describe(kind)?;
            Some(json!({ "kind": kind, "name": found.name, "instrument": found.instrument }))
        })
        .collect()
}

/// One plug-in with its settings.
fn plugin_json(plugins: Option<&dyn Externals>, kind: &str) -> Result<Value, CommandError> {
    let Some(found) = plugins.and_then(|p| p.describe(kind)) else {
        return err(format!("there is no plug-in {kind:?}"));
    };
    let params: Vec<Value> = found
        .params
        .iter()
        .map(|p| {
            json!({ "id": p.id, "name": p.name, "min": p.min, "max": p.max, "default": p.default })
        })
        .collect();
    Ok(json!({
        "kind": kind,
        "name": found.name,
        "instrument": found.instrument,
        "params": params,
    }))
}

fn catalog_json(plugins: Option<&dyn Externals>, one: Option<&str>) -> Result<Value, CommandError> {
    if let Some(kind) = one {
        return plugin_json(plugins, kind);
    }
    let effects: Vec<Value> = EffectKind::ALL
        .iter()
        .map(|k| json!({ "kind": k.id(), "name": k.name(), "params": param_json(k.params()) }))
        .collect();
    let instruments: Vec<Value> = InstrumentKind::ALL
        .iter()
        .map(|&k| json!({ "kind": k.id(), "params": param_json(instrument_params(k)) }))
        .collect();
    let plugins = plugins.map(plugins_json).unwrap_or_default();
    Ok(json!({ "effects": effects, "instruments": instruments, "plugins": plugins }))
}

fn notes_json(project: &Project, clip: Id) -> Result<Value, CommandError> {
    let Some(found) = project
        .tracks
        .iter()
        .flat_map(|t| t.clips.iter())
        .find(|c| c.id == clip)
    else {
        return err(format!("there is no clip {clip}"));
    };
    let Content::Midi(midi) = &found.content else {
        return err("that is not a MIDI clip");
    };
    let notes: Vec<Value> = midi
        .notes
        .iter()
        .map(|n| {
            json!({
                "at": to_beats(n.start), "length": to_beats(n.length),
                "pitch": n.pitch, "velocity": n.velocity,
            })
        })
        .collect();
    Ok(
        json!({ "clip": clip, "at": to_beats(found.start), "length": to_beats(midi.length), "notes": notes }),
    )
}
