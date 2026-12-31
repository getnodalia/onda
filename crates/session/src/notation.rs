// SPDX-License-Identifier: MIT OR Apache-2.0
//! The score of the instrument tracks, on screen and as MusicXML.

use std::path::{Path, PathBuf};

use onda_media::write_atomic;
use onda_notation::{
    InputNote, MAX_BARS, MAX_NOTES, Options, Part, Score, arrange, detect_key, musicxml,
};
use onda_project::{Content, Id, InstrumentKind, Project, Track, TrackKind};
use serde_json::{Value, json};

use crate::params::Params;
use crate::{CommandError, Session, err};

fn percussion(track: &Track) -> bool {
    track
        .instrument
        .as_ref()
        .is_some_and(|i| i.kind == InstrumentKind::Drums)
}

/// What a track plays, on the timeline, and where its last clip ends.
fn notes(track: &Track) -> (Vec<InputNote>, u64) {
    let mut notes = Vec::new();
    let mut end = 0;
    for clip in track.clips.iter().filter(|c| !c.muted) {
        let Content::Midi(midi) = &clip.content else {
            continue;
        };
        end = end.max(clip.start.saturating_add(midi.length));
        notes.extend(
            midi.notes
                .iter()
                .filter(|n| n.start < midi.length)
                .map(|n| InputNote {
                    start: clip.start.saturating_add(n.start),
                    length: n.length.min(midi.length - n.start),
                    pitch: n.pitch,
                }),
        );
    }
    (notes, end)
}

/// The key signature the whole project reads best in, drums aside.
pub fn score_key(project: &Project) -> i8 {
    let all: Vec<InputNote> = project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Instrument && !percussion(t))
        .flat_map(|t| notes(t).0)
        .collect();
    detect_key(all.iter().map(|n| (n.pitch, n.length)))
}

fn write(project: &Project, track: &Track, fifths: i8) -> Score {
    let (notes, end) = notes(track);
    arrange(
        &notes,
        end,
        Options {
            signature: project.tempo.signature,
            fifths: Some(fifths),
            percussion: percussion(track),
        },
    )
}

/// The score of an instrument track, or `None` if `track` is not one.
pub fn score(project: &Project, track: Id, fifths: Option<i8>) -> Option<Score> {
    let track = project.track(track)?;
    (track.kind == TrackKind::Instrument)
        .then(|| write(project, track, fifths.unwrap_or_else(|| score_key(project))))
}

pub(crate) fn export(session: &Session, p: &Params) -> Result<Value, CommandError> {
    let project = session.project();
    let mut path = PathBuf::from(p.str("path")?);
    let known = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("musicxml") || e.eq_ignore_ascii_case("xml"));
    if !known {
        let mut name = path.into_os_string();
        name.push(".musicxml");
        path = name.into();
    }
    let fifths = match p.opt_number("key")? {
        Some(key) => key.clamp(-7.0, 7.0).round() as i8,
        None => score_key(project),
    };
    let tracks: Vec<&Track> = match p.opt_id("track")? {
        Some(id) => match project.track(id) {
            Some(t) if t.kind == TrackKind::Instrument => vec![t],
            Some(_) => return err("only instrument tracks have a score"),
            None => return err(format!("there is no track {id}")),
        },
        None => project
            .tracks
            .iter()
            .filter(|t| t.kind == TrackKind::Instrument)
            .collect(),
    };
    let limit = project
        .tempo
        .signature
        .ticks_per_bar()
        .saturating_mul(MAX_BARS);
    let mut parts = Vec::new();
    let mut total = 0usize;
    for track in tracks {
        let (played, _) = notes(track);
        if played.is_empty() {
            continue;
        }
        // A score that silently left notes out would be taken for the whole piece.
        total = total.saturating_add(played.len());
        if total > MAX_NOTES {
            return err(format!("too many notes for a score (over {MAX_NOTES})"));
        }
        if played.iter().any(|n| n.start >= limit) {
            return err(format!("too long for a score (over {MAX_BARS} bars)"));
        }
        parts.push(Part {
            name: track.name.clone(),
            score: write(project, track, fifths),
        });
    }
    if parts.is_empty() {
        return err("there are no notes to write");
    }
    // Every part has the same number of bars.
    let bars = parts.iter().map(|p| p.score.measures.len()).max();
    for part in &mut parts {
        part.score.extend(bars.unwrap_or(0));
    }
    write_atomic(Path::new(&path), musicxml(&project.name, &parts).as_bytes())?;
    Ok(json!({ "path": path, "parts": parts.len() }))
}
