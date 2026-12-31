// SPDX-License-Identifier: MIT OR Apache-2.0
//! Commands that work on audio itself: normalize, time stretch, transpose and stem export.

use std::path::{Path, PathBuf};

use onda_dsp::{MAX_SEMITONES, MAX_STRETCH, MIN_STRETCH, pitch_shift, stretch};
use onda_engine::{RenderOptions, render};
use onda_media::{AudioData, FileFormat, MAX_SAMPLES, SampleFormat};
use onda_project::{AudioClip, Content, Id, MediaRef, TrackKind, limits};
use serde_json::{Value, json};

use crate::params::Params;
use crate::{CommandError, Session, err};

/// The loudest sample a normalized clip reaches, in dBFS.
const NORMALIZED_DBFS: f32 = -0.1;

/// An audio clip and the samples it plays, one vector per channel, in file order.
fn region(session: &Session, id: Id) -> Result<(AudioClip, String, Vec<Vec<f32>>), CommandError> {
    let clip = session
        .project()
        .clip(id)
        .map_or_else(|| err(format!("there is no clip {id}")), Ok)?;
    let Content::Audio(audio) = clip.content else {
        return err("that is not an audio clip");
    };
    let Some(media) = session.media().get(&audio.media) else {
        return err("the clip's audio is missing");
    };
    let start = usize::try_from(audio.offset).unwrap_or(usize::MAX);
    let length = usize::try_from(audio.frames).unwrap_or(usize::MAX);
    let channels: Vec<Vec<f32>> = media
        .channels
        .iter()
        .map(|c| {
            let start = start.min(c.len());
            let end = start.saturating_add(length).min(c.len());
            c.get(start..end).unwrap_or(&[]).to_vec()
        })
        .collect();
    if channels.iter().all(Vec::is_empty) {
        return err("the clip's audio is missing");
    }
    Ok((audio, clip.name.clone(), channels))
}

pub(crate) fn normalize(session: &mut Session, p: &Params) -> Result<Value, CommandError> {
    let id = p.id("clip")?;
    let (_, _, channels) = region(session, id)?;
    let peak = channels
        .iter()
        .flatten()
        .filter(|x| x.is_finite())
        .fold(0.0f32, |m, x| m.max(x.abs()));
    if peak <= 0.0 {
        return err("the clip is silent");
    }
    let gain = (NORMALIZED_DBFS - onda_dsp::gain_to_db(peak)).clamp(onda_dsp::SILENCE_DB, 48.0);
    session.edit("Normalize clip", |project| {
        if let Some(clip) = project.clip_mut(id)
            && let Content::Audio(a) = &mut clip.content
        {
            a.gain_db = gain;
        }
        Ok(())
    })?;
    Ok(json!({ "gain_db": gain }))
}

/// Give a clip new audio made from its own. `scale` is how much longer it became.
fn replace(
    session: &mut Session,
    label: &'static str,
    id: Id,
    name: &str,
    channels: Vec<Vec<f32>>,
    scale: f64,
) -> Result<Value, CommandError> {
    let audio = AudioData {
        sample_rate: session.project().sample_rate,
        channels,
    };
    if audio.frames() == 0 {
        return err("there would be no audio left");
    }
    if audio.frames() as u64 > limits::MAX_MEDIA_FRAMES {
        return err("the result would be too long");
    }
    let reference = Session::media_ref(0, name, &audio);
    let media = session.edit(label, |project| {
        let media = project.allocate_id();
        let frames = reference.frames;
        project.media.push(MediaRef {
            id: media,
            ..reference.clone()
        });
        let Some(clip) = project.clip_mut(id) else {
            return err(format!("there is no clip {id}"));
        };
        if let Content::Audio(a) = &mut clip.content {
            let scaled = |x: u64| ((x as f64 * scale).round() as u64).min(frames);
            a.media = media;
            a.offset = 0;
            a.frames = frames;
            a.fade_in = scaled(a.fade_in);
            a.fade_out = scaled(a.fade_out).min(frames - a.fade_in);
        }
        Ok(media)
    })?;
    session.hold_audio(media, audio);
    Ok(json!({ "media": media }))
}

fn check_size(channels: &[Vec<f32>], scale: f64) -> Result<(), CommandError> {
    let samples: usize = channels.iter().map(Vec::len).sum();
    if samples as f64 * scale > MAX_SAMPLES as f64 {
        return err("the result would be too long");
    }
    Ok(())
}

pub(crate) fn time_stretch(session: &mut Session, p: &Params) -> Result<Value, CommandError> {
    let id = p.id("clip")?;
    let ratio = p.number("ratio")?;
    if !(MIN_STRETCH..=MAX_STRETCH).contains(&ratio) {
        return err("the ratio is between 0.25 and 4");
    }
    let (_, name, channels) = region(session, id)?;
    check_size(&channels, ratio)?;
    let channels = stretch(&channels, ratio, session.project().sample_rate);
    replace(session, "Time stretch clip", id, &name, channels, ratio)
}

pub(crate) fn transpose(session: &mut Session, p: &Params) -> Result<Value, CommandError> {
    let id = p.id("clip")?;
    let semitones = p.number("semitones")?;
    if !(-MAX_SEMITONES..=MAX_SEMITONES).contains(&semitones) {
        return err("the change is between -24 and 24 semitones");
    }
    let (_, name, channels) = region(session, id)?;
    check_size(&channels, MAX_STRETCH)?;
    let channels = pitch_shift(&channels, semitones, session.project().sample_rate);
    replace(session, "Transpose audio clip", id, &name, channels, 1.0)
}

/// One file per audio and instrument track, each with its sends, buses and the master, all the
/// same length so they line up.
pub(crate) fn stems(session: &Session, p: &Params) -> Result<Value, CommandError> {
    let folder = Path::new(p.str("path")?);
    let (format, extension) = match p.opt_str("format")? {
        None | Some("wav") => (FileFormat::Wav, "wav"),
        Some("flac") => (FileFormat::Flac, "flac"),
        Some("aiff") => (FileFormat::Aiff, "aiff"),
        Some(other) => return err(format!("no format {other:?}: wav, flac or aiff")),
    };
    let project = session.project();
    let end = render(project, session.media(), RenderOptions::default())?.frames() as u64;
    if end == 0 {
        return err("there is nothing to export");
    }
    let sources: Vec<(Id, String)> = project
        .tracks
        .iter()
        .filter(|t| matches!(t.kind, TrackKind::Audio | TrackKind::Instrument) && !t.mute)
        .map(|t| (t.id, t.name.clone()))
        .collect();
    if sources.is_empty() {
        return err("there are no tracks to export");
    }
    std::fs::create_dir_all(folder)?;
    let mut written: Vec<PathBuf> = Vec::new();
    for (i, (id, name)) in sources.into_iter().enumerate() {
        let mut solo = project.clone();
        for track in &mut solo.tracks {
            track.solo = track.id == id;
        }
        let audio = render(
            &solo,
            session.media(),
            RenderOptions {
                start: 0,
                end: Some(end),
                downmix: false,
            },
        )?;
        let path = folder.join(format!(
            "{:02} {}.{extension}",
            i + 1,
            crate::files::safe(&name)
        ));
        crate::commands::write_mix(&path, &audio, format, SampleFormat::Int24, solo.layout)?;
        written.push(path);
    }
    Ok(json!({ "files": written }))
}
