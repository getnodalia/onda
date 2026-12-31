// SPDX-License-Identifier: MIT OR Apache-2.0
//! The invariants every project keeps, and the order its tracks are mixed in.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Component, Path};

use onda_time::MAX_TICK;

use crate::{Content, Id, InstrumentKind, Output, Project, Target, Track, TrackKind, is_external};

pub mod limits {
    pub const MIN_SAMPLE_RATE: u32 = 8_000;
    pub const MAX_SAMPLE_RATE: u32 = 384_000;
    pub const MAX_TRACKS: usize = 512;
    pub const MAX_CLIPS_PER_TRACK: usize = 8_192;
    pub const MAX_NOTES_PER_CLIP: usize = 1 << 16;
    pub const MAX_NOTES: usize = 1 << 20;
    pub const MAX_DEVICES_PER_TRACK: usize = 32;
    pub const MAX_DEVICES: usize = 1_024;
    /// Bytes of a plug-in device's kind, and settings it may keep.
    pub const MAX_PLUGIN_KIND: usize = 256;
    pub const MAX_PLUGIN_PARAMS: usize = 8_192;
    pub const MAX_SENDS_PER_TRACK: usize = 16;
    pub const MAX_LANES_PER_TRACK: usize = 128;
    pub const MAX_POINTS_PER_LANE: usize = 1 << 16;
    pub const MAX_MEDIA: usize = 8_192;
    pub const MAX_MEDIA_FRAMES: u64 = 1 << 28;
    pub const MAX_MARKERS: usize = 4_096;
    pub const MAX_NAME: usize = 256;
    pub const MAX_VOLUME_DB: f32 = 12.0;
}

/// Why a project cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(pub String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Invalid {}

fn check(ok: bool, what: impl FnOnce() -> String) -> Result<(), Invalid> {
    if ok { Ok(()) } else { Err(Invalid(what())) }
}

fn name(value: &str, what: &str) -> Result<(), Invalid> {
    check(value.len() <= limits::MAX_NAME, || {
        format!("the {what} name is too long")
    })
}

/// A media path stays inside the project's folder.
fn contained(path: &str) -> bool {
    path.len() <= 1_024
        && !path.contains('\0')
        && !path.contains('\\')
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

impl Project {
    /// The tracks (by index into `tracks`) in an order where every track comes before the buses it
    /// feeds. Fails on a routing loop or a target that is not a bus.
    pub fn processing_order(&self) -> Result<Vec<usize>, Invalid> {
        let index: HashMap<Id, usize> = self
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.id, i))
            .collect();
        let bus = |id: Id| -> Result<usize, Invalid> {
            index
                .get(&id)
                .copied()
                .filter(|&i| self.tracks.get(i).is_some_and(|t| t.kind == TrackKind::Bus))
                .ok_or_else(|| Invalid(format!("routing to {id}, which is not a bus")))
        };
        let mut edges: Vec<Vec<usize>> = vec![Vec::new(); self.tracks.len()];
        let mut waiting = vec![0usize; self.tracks.len()];
        for (i, track) in self.tracks.iter().enumerate() {
            let mut targets = Vec::new();
            if let Output::Bus(id) = track.output {
                targets.push(bus(id)?);
            }
            for send in &track.sends {
                targets.push(bus(send.target)?);
            }
            for target in targets {
                if let Some(list) = edges.get_mut(i) {
                    list.push(target);
                }
                if let Some(count) = waiting.get_mut(target) {
                    *count += 1;
                }
            }
        }
        let mut order: Vec<usize> = (0..self.tracks.len())
            .filter(|&i| waiting.get(i) == Some(&0))
            .collect();
        let mut at = 0;
        while let Some(&i) = order.get(at) {
            at += 1;
            for &target in edges.get(i).map_or(&[][..], Vec::as_slice) {
                if let Some(count) = waiting.get_mut(target) {
                    *count -= 1;
                    if *count == 0 {
                        order.push(target);
                    }
                }
            }
        }
        check(order.len() == self.tracks.len(), || {
            "the routing loops back on itself".into()
        })?;
        Ok(order)
    }

    pub fn validate(&self) -> Result<(), Invalid> {
        check(
            (limits::MIN_SAMPLE_RATE..=limits::MAX_SAMPLE_RATE).contains(&self.sample_rate),
            || format!("sample rate {} is out of range", self.sample_rate),
        )?;
        check(self.tempo.is_valid(), || "the tempo map is invalid".into())?;
        name(&self.name, "project")?;
        check(self.tracks.len() <= limits::MAX_TRACKS, || {
            "too many tracks".into()
        })?;
        check(self.media.len() <= limits::MAX_MEDIA, || {
            "too many media files".into()
        })?;
        check(self.markers.len() <= limits::MAX_MARKERS, || {
            "too many markers".into()
        })?;
        check(self.master.kind == TrackKind::Master, || {
            "the master track is not a master".into()
        })?;
        check(
            self.master.clips.is_empty()
                && self.master.sends.is_empty()
                && self.master.instrument.is_none()
                && self.master.output == Output::Master,
            || "the master track only mixes".into(),
        )?;

        let mut ids = HashSet::new();
        let mut unique = |id: Id| {
            check(id < self.next_id && ids.insert(id), || {
                format!("the id {id} is repeated or beyond the next id")
            })
        };
        let mut media = HashMap::new();
        for m in &self.media {
            unique(m.id)?;
            name(&m.name, "media")?;
            check(m.frames <= limits::MAX_MEDIA_FRAMES, || {
                "a media file is too long".into()
            })?;
            check(m.path.is_empty() || contained(&m.path), || {
                format!("media path {:?} leaves the project folder", m.path)
            })?;
            media.insert(m.id, m);
        }
        for marker in &self.markers {
            check(marker.at <= MAX_TICK, || "a marker is out of range".into())?;
            name(&marker.name, "marker")?;
        }
        if let Some(region) = self.loop_region {
            check(region.start < region.end && region.end <= MAX_TICK, || {
                "the loop region is empty".into()
            })?;
        }

        let mut notes = 0usize;
        let mut devices = 0usize;
        for track in std::iter::once(&self.master).chain(&self.tracks) {
            unique(track.id)?;
            name(&track.name, "track")?;
            check(
                track.volume_db.is_finite()
                    && track.volume_db <= limits::MAX_VOLUME_DB
                    && track.pan.is_finite()
                    && (-1.0..=1.0).contains(&track.pan),
                || format!("{}: volume or pan out of range", track.name),
            )?;
            let place = track.surround;
            check(
                (-1.0..=1.0).contains(&place.front)
                    && (0.0..=1.0).contains(&place.height)
                    && (0.0..=1.0).contains(&place.width)
                    && place.lfe_db.is_finite()
                    && place.lfe_db <= limits::MAX_VOLUME_DB,
                || format!("{}: surround position out of range", track.name),
            )?;
            check(
                (track.kind == TrackKind::Instrument) == track.instrument.is_some(),
                || format!("{}: only instrument tracks have an instrument", track.name),
            )?;
            if let Some(instrument) = &track.instrument {
                let named = instrument
                    .plugin
                    .as_ref()
                    .is_some_and(|kind| is_external(kind) && kind.len() <= limits::MAX_PLUGIN_KIND);
                check(
                    (instrument.kind == InstrumentKind::Clap) == named
                        && (instrument.plugin.is_none() || named),
                    || format!("{}: the plug-in instrument is not named right", track.name),
                )?;
                check(
                    instrument.params.len() <= limits::MAX_PLUGIN_PARAMS
                        && instrument.params.keys().all(|k| k.len() <= 64),
                    || "an instrument has too many settings".into(),
                )?;
                finite_params(instrument.params.values())?;
                if let Some(id) = instrument.media {
                    check(media.contains_key(&id), || "missing sampler media".into())?;
                }
            }
            check(track.inserts.len() <= limits::MAX_DEVICES_PER_TRACK, || {
                "too many devices on a track".into()
            })?;
            devices += track.inserts.len();
            for device in &track.inserts {
                unique(device.id)?;
                let (kind, params) = if is_external(&device.kind) {
                    (limits::MAX_PLUGIN_KIND, limits::MAX_PLUGIN_PARAMS)
                } else {
                    (64, 64)
                };
                check(
                    device.kind.len() <= kind && device.params.len() <= params,
                    || "a device has too many settings".into(),
                )?;
                check(device.params.keys().all(|k| k.len() <= 64), || {
                    "a device setting has too long a name".into()
                })?;
                finite_params(device.params.values())?;
            }
            check(track.sends.len() <= limits::MAX_SENDS_PER_TRACK, || {
                "too many sends on a track".into()
            })?;
            for send in &track.sends {
                check(
                    send.level_db.is_finite() && send.level_db <= limits::MAX_VOLUME_DB,
                    || "a send level is out of range".into(),
                )?;
            }
            validate_lanes(track)?;
            check(track.clips.len() <= limits::MAX_CLIPS_PER_TRACK, || {
                "too many clips on a track".into()
            })?;
            for clip in &track.clips {
                unique(clip.id)?;
                name(&clip.name, "clip")?;
                check(clip.start <= MAX_TICK, || "a clip is out of range".into())?;
                match &clip.content {
                    Content::Audio(a) => {
                        check(track.kind == TrackKind::Audio, || {
                            format!("{}: audio clips go on audio tracks", track.name)
                        })?;
                        let Some(m) = media.get(&a.media) else {
                            return Err(Invalid(format!("clip {} has no media", clip.id)));
                        };
                        check(
                            a.frames > 0
                                && a.offset
                                    .checked_add(a.frames)
                                    .is_some_and(|e| e <= m.frames),
                            || format!("clip {} reaches past its media", clip.id),
                        )?;
                        check(
                            a.gain_db.is_finite()
                                && a.gain_db <= 48.0
                                && a.fade_in.saturating_add(a.fade_out) <= a.frames,
                            || format!("clip {}: gain or fades out of range", clip.id),
                        )?;
                    }
                    Content::Midi(m) => {
                        check(track.kind == TrackKind::Instrument, || {
                            format!("{}: MIDI clips go on instrument tracks", track.name)
                        })?;
                        check(m.length > 0 && m.length <= MAX_TICK, || {
                            format!("clip {} has no length", clip.id)
                        })?;
                        check(m.notes.len() <= limits::MAX_NOTES_PER_CLIP, || {
                            "too many notes in a clip".into()
                        })?;
                        notes += m.notes.len();
                        for note in &m.notes {
                            check(
                                note.pitch < 128
                                    && (1..128).contains(&note.velocity)
                                    && note.length > 0
                                    && note.start < m.length
                                    && note.length <= MAX_TICK,
                                || format!("clip {}: a note is out of range", clip.id),
                            )?;
                        }
                    }
                }
            }
        }
        check(notes <= limits::MAX_NOTES, || "too many notes".into())?;
        check(devices <= limits::MAX_DEVICES, || "too many devices".into())?;
        self.processing_order()?;
        Ok(())
    }
}

fn finite_params<'a>(values: impl Iterator<Item = &'a f32>) -> Result<(), Invalid> {
    for v in values {
        check(v.is_finite(), || "a setting is not a number".into())?;
    }
    Ok(())
}

fn validate_lanes(track: &Track) -> Result<(), Invalid> {
    check(track.lanes.len() <= limits::MAX_LANES_PER_TRACK, || {
        "too many automation lanes".into()
    })?;
    for (i, lane) in track.lanes.iter().enumerate() {
        check(
            track.lanes.iter().take(i).all(|l| l.target != lane.target),
            || "two automation lanes for one control".into(),
        )?;
        match &lane.target {
            Target::Volume
            | Target::Pan
            | Target::Front
            | Target::Height
            | Target::Width
            | Target::Lfe => {}
            Target::Send(target) => check(track.sends.iter().any(|s| s.target == *target), || {
                "automation of a missing send".into()
            })?,
            Target::Param { device, param } => {
                check(param.len() <= 64 && track.device(*device).is_some(), || {
                    "automation of a missing device".into()
                })?
            }
            Target::Instrument(param) => {
                check(param.len() <= 64 && track.instrument.is_some(), || {
                    "automation of a missing instrument".into()
                })?
            }
        }
        check(lane.points.len() <= limits::MAX_POINTS_PER_LANE, || {
            "too many automation points".into()
        })?;
        check(
            lane.points.iter().all(|p| {
                p.value.is_finite() && (-1.0..=1.0).contains(&p.curve) && p.at <= MAX_TICK
            }) && lane.points.windows(2).all(|w| w[0].at <= w[1].at),
            || "automation points are out of order or out of range".into(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AudioClip, Clip, Lane, MediaRef, Point, Send, from_json, to_json};

    fn routed() -> Project {
        let mut p = Project::new("Song", 48_000);
        let audio = p.allocate_id();
        let verb = p.allocate_id();
        let drums = p.allocate_id();
        let media = p.allocate_id();
        let clip = p.allocate_id();
        p.media.push(MediaRef {
            id: media,
            name: "loop".into(),
            path: "Song Media/loop.wav".into(),
            frames: 48_000,
            channels: 2,
        });
        let mut a = Track::new(audio, "Audio", TrackKind::Audio, [1, 2, 3]);
        a.output = Output::Bus(drums);
        a.sends.push(Send {
            target: verb,
            level_db: -12.0,
            pre_fader: false,
        });
        a.clips.push(Clip {
            id: clip,
            name: "loop".into(),
            start: 0,
            content: Content::Audio(AudioClip {
                media,
                offset: 0,
                frames: 48_000,
                gain_db: 0.0,
                fade_in: 0,
                fade_out: 100,
                reverse: false,
            }),
            muted: false,
        });
        a.lanes.push(Lane {
            target: Target::Volume,
            points: vec![
                Point {
                    at: 0,
                    value: -6.0,
                    hold: false,
                    curve: 0.0,
                },
                Point {
                    at: 100,
                    value: 0.0,
                    hold: false,
                    curve: 0.0,
                },
            ],
        });
        p.tracks = vec![
            Track::new(verb, "Reverb", TrackKind::Bus, [0; 3]),
            a,
            Track::new(drums, "Drum bus", TrackKind::Bus, [0; 3]),
        ];
        p
    }

    #[test]
    fn a_project_round_trips_through_its_file() {
        let p = routed();
        p.validate().unwrap();
        let text = to_json(&p).unwrap();
        assert_eq!(from_json(&text).unwrap(), p);
        assert_eq!(p.end_sample(), 48_000);
    }

    #[test]
    fn buses_are_mixed_after_what_feeds_them() {
        assert_eq!(routed().processing_order().unwrap().first(), Some(&1));
    }

    #[test]
    fn automation_interpolates_and_holds() {
        let p = routed();
        let lane = p.tracks[1].lane(&Target::Volume).unwrap();
        assert_eq!(lane.value_at(0), Some(-6.0));
        assert_eq!(lane.value_at(50), Some(-3.0));
        assert_eq!(lane.value_at(1_000), Some(0.0));
    }

    #[test]
    fn broken_projects_are_refused() {
        let mut loops = routed();
        let (a, b) = (loops.tracks[0].id, loops.tracks[2].id);
        loops.tracks[0].output = Output::Bus(b);
        loops.tracks[2].output = Output::Bus(a);
        assert!(loops.validate().is_err());

        let mut past = routed();
        if let Content::Audio(c) = &mut past.tracks[1].clips[0].content {
            c.offset = u64::MAX;
        }
        assert!(past.validate().is_err());

        let mut escape = routed();
        escape.media[0].path = "../../etc/passwd".into();
        assert!(escape.validate().is_err());
        escape.media[0].path = "/etc/passwd".into();
        assert!(escape.validate().is_err());

        let mut nan = routed();
        nan.tracks[1].volume_db = f32::NAN;
        assert!(nan.validate().is_err());

        let mut twins = routed();
        twins.tracks[0].id = twins.tracks[2].id;
        assert!(twins.validate().is_err());
    }

    #[test]
    fn damaged_files_give_errors_not_crashes() {
        let text = to_json(&routed()).unwrap();
        for cut in (0..text.len()).step_by(7) {
            assert!(from_json(text.get(..cut).unwrap_or("")).is_err());
        }
        let bytes = text.as_bytes();
        for at in (0..bytes.len()).step_by(3) {
            for replacement in *b"9-\"{" {
                let mut bad = bytes.to_vec();
                bad[at] = replacement;
                if let Ok(s) = String::from_utf8(bad) {
                    let _ = from_json(&s);
                }
            }
        }
        assert!(from_json("{\"format\":\"onda-project\",\"version\":99,\"project\":{}}").is_err());
    }
}
