// SPDX-License-Identifier: MIT OR Apache-2.0
//! Saving, opening, autosave and import. Files are replaced only once complete, and nothing that
//! was on disk is deleted except Onda's own autosave.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use onda_dsp::resample;
use onda_media::{AudioData, FileFormat, SampleFormat, midi, read_file, write_atomic};
use onda_project::{
    AudioClip, Clip, Content, EXTENSION, Id, MAX_PROJECT_BYTES, MidiClip, Note, PALETTE, Project,
    Track, TrackKind, from_json, to_json,
};
use onda_time::{PPQ, Tick, clamp_milli_bpm};
use serde_json::{Value, json};

use crate::{CommandError, Session, err};

/// Where the autosave of a project file goes.
pub fn autosave_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".autosave");
    path.with_file_name(name)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or("audio")
        .chars()
        .take(64)
        .collect()
}

/// A name safe to use in a file name on every system.
pub(crate) fn safe(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "audio".into()
    } else {
        trimmed.into()
    }
}

/// Write the media of `session` beside `path`, updating the paths in `project`.
fn write_media(
    session: &Session,
    project: &mut Project,
    path: &Path,
) -> Result<HashMap<Id, PathBuf>, CommandError> {
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
    let folder = folder.unwrap_or_else(|| Path::new("."));
    let media_folder = format!("{} Media", safe(&stem(path)));
    let mut written = session.on_disk.clone();
    for media in &mut project.media {
        let Some(audio) = session.media.get(&media.id) else {
            continue;
        };
        // Missing audio stays where the project says it is; silence is never written over it.
        if audio.frames() == 0 {
            continue;
        }
        let relative = format!("{media_folder}/{}-{}.wav", media.id, safe(&media.name));
        let target = folder.join(&relative);
        if written.get(&media.id) != Some(&target) || !target.exists() {
            std::fs::create_dir_all(folder.join(&media_folder))?;
            onda_media::write_file(&target, audio, FileFormat::Wav, SampleFormat::Float32)?;
            written.insert(media.id, target);
        }
        media.path = relative;
    }
    Ok(written)
}

pub(crate) fn save(session: &mut Session, path: &Path) -> Result<PathBuf, CommandError> {
    let path = if path.extension().is_some_and(|e| e == EXTENSION) {
        path.to_path_buf()
    } else {
        let mut name = path.as_os_str().to_os_string();
        name.push(".");
        name.push(EXTENSION);
        name.into()
    };
    let mut project = session.project.clone();
    project.name = stem(&path);
    let written = write_media(session, &mut project, &path)?;
    let text = to_json(&project)?;
    write_atomic(&path, text.as_bytes())?;
    // Autosaves are older than what was just written.
    let autosave = autosave_path(&path);
    if autosave.exists() {
        std::fs::remove_file(autosave)?;
    }
    session.discard_autosave()?;
    session.project = project;
    session.on_disk = written;
    session.path = Some(path.clone());
    session.saved = session.revision;
    Ok(path)
}

impl Session {
    /// Write the unsaved state beside the project (or to `fallback` if it has no file yet).
    pub fn autosave(&mut self, fallback: &Path) -> Result<PathBuf, CommandError> {
        let base = self.path.clone().unwrap_or_else(|| fallback.to_path_buf());
        let mut project = self.project.clone();
        let written = write_media(self, &mut project, &base)?;
        let target = autosave_path(&base);
        write_atomic(&target, to_json(&project)?.as_bytes())?;
        self.on_disk = written;
        self.autosaved = Some(target.clone());
        Ok(target)
    }

    /// Remove the autosave this session wrote or recovered, once it has been saved or given up.
    pub fn discard_autosave(&mut self) -> Result<(), CommandError> {
        if let Some(path) = self.autosaved.take()
            && path.exists()
        {
            std::fs::remove_file(path)?;
        }
        Ok(())
    }
}

/// Whether there is an autosave of `path` holding changes the project file does not have.
pub fn newer_autosave(path: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (modified(&autosave_path(path)), modified(path)) {
        (Some(autosave), Some(project)) => autosave > project,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Open a project. Problems that do not stop it loading come back as warnings.
pub(crate) fn open(path: &Path, recover: bool) -> Result<(Session, Vec<String>), CommandError> {
    let mut warnings = Vec::new();
    let autosave = autosave_path(path);
    let newer = newer_autosave(path);
    if recover && !newer {
        return err("there is no newer autosave to recover");
    }
    let source = if recover { &autosave } else { path };
    if std::fs::metadata(source)?.len() > MAX_PROJECT_BYTES as u64 {
        return err("the project file is too large");
    }
    let project = from_json(&std::fs::read_to_string(source)?)?;
    if newer && !recover {
        warnings.push("there is a newer autosave; open it with recover".into());
    }
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
    let folder = folder.unwrap_or_else(|| Path::new("."));
    let mut session = Session::new(project);
    let media = session.project.media.clone();
    for m in &media {
        let target = folder.join(&m.path);
        let loaded = if m.path.is_empty() {
            Err("it was never saved".to_owned())
        } else {
            load_audio(&target, session.project.sample_rate).map_err(|e| e.0)
        };
        match loaded {
            Ok(audio) => {
                session.hold_audio(m.id, audio);
                session.on_disk.insert(m.id, target);
            }
            Err(e) => {
                warnings.push(format!("audio {:?} is missing: {e}", m.name));
                session.hold_audio(
                    m.id,
                    AudioData {
                        sample_rate: session.project.sample_rate,
                        channels: vec![Vec::new()],
                    },
                );
            }
        }
    }
    session.path = Some(path.to_path_buf());
    if recover {
        // What was recovered is not in the project file yet.
        session.revision = 1;
        session.autosaved = Some(autosave);
    }
    Ok((session, warnings))
}

/// Read an audio file and convert it to the project's rate.
fn load_audio(path: &Path, rate: u32) -> Result<AudioData, CommandError> {
    let (audio, _) = read_file(path)?;
    if audio.sample_rate == rate {
        return Ok(audio);
    }
    let frames = audio.frames() as u128 * u128::from(rate) / u128::from(audio.sample_rate.max(1));
    if frames > u128::from(onda_project::limits::MAX_MEDIA_FRAMES) {
        return err("the audio is too long");
    }
    Ok(AudioData {
        sample_rate: rate,
        channels: audio
            .channels
            .iter()
            .map(|c| resample(c, audio.sample_rate, rate))
            .collect(),
    })
}

pub(crate) fn import(
    session: &mut Session,
    path: &Path,
    track: Option<Id>,
    at: Option<Tick>,
) -> Result<Value, CommandError> {
    let audio = load_audio(path, session.project.sample_rate)?;
    if audio.frames() == 0 {
        return err("the file has no audio");
    }
    place_audio(session, &stem(path), audio, track, at.unwrap_or(0))
}

impl Session {
    /// Add a take from its file as a clip called `name`, converting it to the project's rate if it
    /// was recorded at another.
    pub fn add_recording(
        &mut self,
        name: &str,
        path: &Path,
        track: Option<Id>,
        at: Tick,
    ) -> Result<Value, CommandError> {
        let audio = load_audio(path, self.project.sample_rate)?;
        self.add_audio(name, audio, track, at)
    }

    /// Add recorded or generated audio (at the project's rate) as a clip.
    pub fn add_audio(
        &mut self,
        name: &str,
        audio: AudioData,
        track: Option<Id>,
        at: Tick,
    ) -> Result<Value, CommandError> {
        if audio.sample_rate != self.project.sample_rate || audio.frames() == 0 {
            return err("the audio does not match the project");
        }
        place_audio(self, name, audio, track, at)
    }
}

pub(crate) fn place_audio(
    session: &mut Session,
    name: &str,
    audio: AudioData,
    track: Option<Id>,
    at: Tick,
) -> Result<Value, CommandError> {
    let reference = Session::media_ref(0, name, &audio);
    let out = session.edit("Import audio", |project| {
        let media = project.allocate_id();
        let clip = project.allocate_id();
        let track = match track {
            Some(id) => id,
            None => {
                let id = project.allocate_id();
                let color = PALETTE[project.tracks.len() % PALETTE.len()];
                project.tracks.push(Track::new(
                    id,
                    reference.name.clone(),
                    TrackKind::Audio,
                    color,
                ));
                id
            }
        };
        let frames = reference.frames;
        project.media.push(onda_project::MediaRef {
            id: media,
            ..reference.clone()
        });
        let Some(t) = project.track_mut(track) else {
            return err(format!("there is no track {track}"));
        };
        let i = t.clips.partition_point(|c| c.start <= at);
        t.clips.insert(
            i,
            Clip {
                id: clip,
                name: reference.name.clone(),
                start: at,
                content: Content::Audio(AudioClip {
                    media,
                    offset: 0,
                    frames,
                    gain_db: 0.0,
                    fade_in: 0,
                    fade_out: 0,
                    reverse: false,
                }),
                muted: false,
            },
        );
        Ok((track, clip, media))
    })?;
    let (track, clip, media) = out;
    session.hold_audio(media, audio);
    Ok(json!({ "track": track, "clip": clip, "media": media }))
}

/// Scale a file's ticks to Onda's.
fn scaled(tick: u64, division: u16) -> Tick {
    (u128::from(tick) * u128::from(PPQ) / u128::from(division.max(1)))
        .min(u128::from(onda_time::MAX_TICK / 2)) as Tick
}

pub(crate) fn import_midi(
    session: &mut Session,
    path: &Path,
    at: Tick,
) -> Result<Value, CommandError> {
    if std::fs::metadata(path)?.len() > 16 << 20 {
        return err("the MIDI file is too large");
    }
    let file = midi::decode(&std::fs::read(path)?)?;
    let division = file.ticks_per_quarter;
    let name = stem(path);
    let empty = session.project.tracks.is_empty();
    let tracks = session.edit("Import MIDI file", |project| {
        // An empty project takes the file's tempo and metre.
        if empty && at == 0 {
            for &(tick, us) in &file.tempos {
                let milli =
                    u32::try_from(60_000_000_000 / u64::from(us.max(1))).unwrap_or(u32::MAX);
                project
                    .tempo
                    .set(scaled(tick, division), clamp_milli_bpm(milli));
            }
            let signature = onda_time::TimeSignature {
                beats: file.signature.0,
                unit: file.signature.1,
            };
            if signature.is_valid() {
                project.tempo.signature = signature;
            }
        }
        let bar = project.tempo.signature.ticks_per_bar();
        let mut made = Vec::new();
        for source in file.tracks.iter().filter(|t| !t.notes.is_empty()) {
            let id = project.allocate_id();
            let clip = project.allocate_id();
            let color = PALETTE[project.tracks.len() % PALETTE.len()];
            let title = if source.name.is_empty() {
                format!("{name} {}", made.len() + 1)
            } else {
                source.name.chars().take(64).collect()
            };
            let mut track = Track::new(id, title, TrackKind::Instrument, color);
            // Channel 10 is percussion.
            if source.notes.iter().all(|n| n.channel == 9)
                && let Some(i) = &mut track.instrument
            {
                i.kind = onda_project::InstrumentKind::Drums;
            }
            let mut notes: Vec<Note> = source
                .notes
                .iter()
                .map(|n| Note {
                    start: scaled(n.start, division),
                    length: scaled(n.length, division).max(1),
                    pitch: n.pitch,
                    velocity: n.velocity,
                })
                .collect();
            notes.sort_by_key(|n| n.start);
            let end = notes
                .iter()
                .map(|n| n.start + n.length)
                .max()
                .unwrap_or(bar);
            track.clips.push(Clip {
                id: clip,
                name: String::new(),
                start: at,
                content: Content::Midi(MidiClip {
                    length: end.div_ceil(bar.max(1)).max(1) * bar,
                    notes,
                }),
                muted: false,
            });
            project.tracks.push(track);
            made.push(id);
        }
        if made.is_empty() {
            return err("the file has no notes");
        }
        Ok(made)
    })?;
    Ok(json!({ "tracks": tracks }))
}

pub(crate) fn export_midi(session: &Session, path: &Path) -> Result<Value, CommandError> {
    let project = session.project();
    const DIVISION: u16 = 960;
    let scale = |tick: Tick| tick / (PPQ / u64::from(DIVISION));
    let tracks: Vec<midi::Track> = project
        .tracks
        .iter()
        .filter(|t| t.kind == TrackKind::Instrument)
        .map(|t| {
            let channel = match &t.instrument {
                Some(i) if i.kind == onda_project::InstrumentKind::Drums => 9,
                _ => 0,
            };
            midi::Track {
                name: t.name.clone(),
                notes: t
                    .clips
                    .iter()
                    .filter_map(|c| match &c.content {
                        Content::Midi(m) => Some((c.start, m)),
                        Content::Audio(_) => None,
                    })
                    .flat_map(|(start, m)| {
                        m.notes.iter().map(move |n| midi::Note {
                            start: scale(start + n.start),
                            length: scale(n.length.min(m.length.saturating_sub(n.start))).max(1),
                            channel,
                            pitch: n.pitch,
                            velocity: n.velocity,
                        })
                    })
                    .collect(),
            }
        })
        .collect();
    if tracks.iter().all(|t| t.notes.is_empty()) {
        return err("there are no notes to export");
    }
    let file = midi::MidiFile {
        ticks_per_quarter: DIVISION,
        tempos: project
            .tempo
            .changes()
            .iter()
            .map(|c| {
                let us = 60_000_000_000 / u64::from(c.milli_bpm.max(1));
                (scale(c.at), u32::try_from(us).unwrap_or(u32::MAX))
            })
            .collect(),
        signature: (project.tempo.signature.beats, project.tempo.signature.unit),
        tracks,
    };
    write_atomic(path, &midi::encode(&file))?;
    Ok(json!({ "path": path }))
}
