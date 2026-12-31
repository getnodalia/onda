// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::PathBuf;

use onda_engine::{RenderOptions, render};
use onda_session::{COMMANDS, Session, autosave_path, newer_autosave, parse_script, scriptable};
use serde_json::{Value, json};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("onda-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap()
}

fn mix(s: &Session) -> Vec<Vec<f32>> {
    render(s.project(), s.media(), RenderOptions::default())
        .unwrap()
        .channels
}

/// The project as a person sees it: the id counter only ever goes up, so undo leaves it.
fn content(s: &Session) -> onda_project::Project {
    let mut p = s.project().clone();
    p.next_id = 0;
    p
}

fn demo() -> Session {
    let mut s = Session::default();
    run(&mut s, "file.demo", json!({}));
    s
}

#[test]
fn the_demo_plays_and_starts_clean() {
    let s = demo();
    assert!(!s.dirty());
    assert!(s.can_undo().is_none());
    let audio = mix(&s);
    let peak = audio[0].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(peak > 0.2 && peak <= 1.0, "peak {peak}");
}

#[test]
fn saving_and_opening_renders_the_same_samples() {
    let dir = Folder::new("save");
    let mut s = demo();
    let written = run(&mut s, "file.save", json!({ "path": dir.file("song") }));
    assert!(written["path"].as_str().unwrap().ends_with("song.ond"));
    assert!(!s.dirty());
    let before = mix(&s);
    let mut opened = Session::default();
    let out = run(
        &mut opened,
        "file.open",
        json!({ "path": dir.file("song.ond") }),
    );
    assert_eq!(out["warnings"], json!([]));
    assert_eq!(mix(&opened), before);
}

#[test]
fn every_edit_can_be_undone_and_redone() {
    let mut s = demo();
    let start = content(&s);
    let track = s.project().tracks[0].id;
    let clip = s.project().tracks[0].clips[0].id;
    let edits = [
        ("track.set", json!({ "track": track, "volume_db": -12 })),
        ("clip.split", json!({ "clip": clip, "at": 3 })),
        ("clip.delete", json!({ "clip": clip })),
        ("track.add", json!({ "kind": "audio" })),
        ("tempo.set", json!({ "bpm": 90 })),
        ("track.remove", json!({ "track": track })),
    ];
    for (id, params) in &edits {
        run(&mut s, id, params.clone());
    }
    let end = content(&s);
    for _ in &edits {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(content(&s), start);
    for _ in &edits {
        run(&mut s, "edit.redo", json!({}));
    }
    assert_eq!(content(&s), end);
}

#[test]
fn a_gesture_is_one_undo_step() {
    let mut s = demo();
    let track = s.project().tracks[0].id;
    s.begin_gesture();
    for db in [-1, -2, -3] {
        run(
            &mut s,
            "track.set",
            json!({ "track": track, "volume_db": db }),
        );
    }
    s.end_gesture();
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.project().tracks[0].volume_db, -3.0);
    assert!(s.can_undo().is_none());
}

#[test]
fn splitting_audio_changes_nothing_you_hear() {
    for reverse in [false, true] {
        let mut s = demo();
        let clip = s
            .project()
            .tracks
            .iter()
            .find(|t| t.name == "Shaker")
            .unwrap()
            .clips[0]
            .id;
        run(
            &mut s,
            "clip.set",
            json!({ "clip": clip, "reverse": reverse }),
        );
        let before = mix(&s);
        run(&mut s, "clip.split", json!({ "clip": clip, "at": 13.5 }));
        assert_eq!(mix(&s), before, "reverse {reverse}");
    }
}

#[test]
fn trimming_and_extending_back_restores_the_clip() {
    for reverse in [false, true] {
        let mut s = demo();
        let clip = s
            .project()
            .tracks
            .iter()
            .find(|t| t.name == "Shaker")
            .unwrap()
            .clips[0]
            .id;
        run(
            &mut s,
            "clip.set",
            json!({ "clip": clip, "reverse": reverse }),
        );
        let before = s.project().clip(clip).cloned();
        run(
            &mut s,
            "clip.trim",
            json!({ "clip": clip, "start": 10, "end": 20 }),
        );
        run(
            &mut s,
            "clip.trim",
            json!({ "clip": clip, "start": 8, "end": 32 }),
        );
        let after = s.project().clip(clip).cloned();
        assert_eq!(after, before, "reverse {reverse}");
    }
}

#[test]
fn hostile_parameters_are_refused_and_change_nothing() {
    let mut s = demo();
    let start = content(&s);
    let values = [
        json!(null),
        json!(-1),
        json!(0),
        json!(1e300),
        json!(u64::MAX),
        json!("x"),
        json!("send:x"),
        json!([1]),
        json!({}),
    ];
    let names = [
        "track",
        "clip",
        "device",
        "bus",
        "at",
        "start",
        "end",
        "length",
        "grid",
        "index",
        "pitch",
        "velocity",
        "bpm",
        "beats",
        "unit",
        "value",
        "param",
        "kind",
        "target",
        "output",
        "media",
        "volume_db",
        "pan",
        "new_at",
        "new_pitch",
        "strength",
        "sample_rate",
        "ratio",
        "semitones",
        "muted",
        "color",
    ];
    for command in COMMANDS {
        // Commands that touch files are covered below.
        if command.id.starts_with("file.")
            || [
                "media.import",
                "midi.import",
                "midi.export",
                "notation.export",
            ]
            .contains(&command.id)
        {
            continue;
        }
        for value in &values {
            let params: serde_json::Map<String, Value> = names
                .iter()
                .map(|n| ((*n).to_owned(), value.clone()))
                .collect();
            let _ = s.execute(command.id, &Value::Object(params));
        }
        // Real ids with bad numbers reach further into each command.
        let (track, clip) = {
            let t = s.project().tracks.first().map_or(0, |t| t.id);
            let c = s
                .project()
                .tracks
                .iter()
                .flat_map(|t| &t.clips)
                .next()
                .map_or(0, |c| c.id);
            (t, c)
        };
        for value in &values {
            let _ = s.execute(
                command.id,
                &json!({
                    "track": track, "clip": clip, "at": value, "start": value, "end": value,
                    "length": value, "grid": value, "pitch": value, "value": value,
                    "target": "volume", "bpm": value, "index": value,
                    "ratio": value, "semitones": value, "muted": value, "color": value,
                }),
            );
        }
        s.project().validate().unwrap();
    }
    assert!(s.execute("nothing.here", &json!({})).is_err());
    while s.can_undo().is_some() {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(content(&s), start);
}

#[test]
fn a_broken_project_is_reported_and_its_autosave_recovers_it() {
    let dir = Folder::new("recover");
    let mut s = demo();
    run(&mut s, "file.save", json!({ "path": dir.file("a.ond") }));
    let track = s.project().tracks[0].id;
    run(
        &mut s,
        "track.set",
        json!({ "track": track, "name": "Changed" }),
    );
    std::thread::sleep(std::time::Duration::from_millis(20));
    s.autosave(&dir.0.join("unused.ond")).unwrap();
    let good = std::fs::read(dir.file("a.ond")).unwrap();
    std::fs::write(dir.file("a.ond"), &good[..good.len() / 2]).unwrap();
    // The damaged file is now newer than the autosave; make the autosave newer again.
    std::thread::sleep(std::time::Duration::from_millis(20));
    s.autosave(&dir.0.join("unused.ond")).unwrap();
    let mut other = Session::default();
    assert!(
        other
            .execute("file.open", &json!({ "path": dir.file("a.ond") }))
            .is_err()
    );
    run(
        &mut other,
        "file.open",
        json!({ "path": dir.file("a.ond"), "recover": true }),
    );
    assert_eq!(other.project().tracks[0].name, "Changed");
    assert!(other.dirty());
    run(&mut other, "file.save", json!({}));
    assert!(!autosave_path(&dir.0.join("a.ond")).exists());
}

#[test]
fn work_never_saved_is_recovered_without_taking_a_file_and_can_be_given_up() {
    let dir = Folder::new("untitled");
    let fallback = dir.0.join("untitled.ond");
    let mut s = demo();
    run(
        &mut s,
        "track.add",
        json!({ "kind": "audio", "name": "Kept" }),
    );
    s.autosave(&fallback).unwrap();
    assert!(newer_autosave(&fallback));
    let mut other = Session::default();
    run(
        &mut other,
        "file.open",
        json!({ "path": fallback, "recover": true, "untitled": true }),
    );
    assert!(other.project().tracks.iter().any(|t| t.name == "Kept"));
    assert!(other.path().is_none() && other.dirty());
    run(
        &mut other,
        "file.save",
        json!({ "path": dir.file("c.ond") }),
    );
    assert!(
        !autosave_path(&fallback).exists(),
        "the offer is not repeated"
    );

    s.autosave(&fallback).unwrap();
    s.discard_autosave().unwrap();
    assert!(!newer_autosave(&fallback));
}

#[test]
fn missing_audio_is_a_warning_and_the_rest_still_plays() {
    let dir = Folder::new("missing");
    let mut s = demo();
    run(&mut s, "file.save", json!({ "path": dir.file("b.ond") }));
    std::fs::remove_dir_all(dir.file("b Media")).unwrap();
    let mut other = Session::default();
    let out = run(
        &mut other,
        "file.open",
        json!({ "path": dir.file("b.ond") }),
    );
    assert_eq!(out["warnings"].as_array().unwrap().len(), 1);
    assert!(!mix(&other)[0].is_empty());
    // Saving again must not replace the missing audio with silence.
    run(&mut other, "file.save", json!({}));
    assert!(!PathBuf::from(dir.file("b Media")).exists());
}

#[test]
fn export_import_and_midi_round_trip() {
    let dir = Folder::new("export");
    let mut s = demo();
    let mixed = mix(&s);
    for (name, bits) in [("m.wav", "32f"), ("m.flac", "24"), ("m.aiff", "16")] {
        run(
            &mut s,
            "file.export",
            json!({ "path": dir.file(name), "bits": bits }),
        );
    }
    let mut other = Session::default();
    run(
        &mut other,
        "media.import",
        json!({ "path": dir.file("m.wav") }),
    );
    let back = mix(&other);
    assert_eq!(&back[0][..mixed[0].len()], &mixed[0][..]);
    run(&mut s, "midi.export", json!({ "path": dir.file("m.mid") }));
    let mut notes = Session::default();
    run(
        &mut notes,
        "midi.import",
        json!({ "path": dir.file("m.mid") }),
    );
    assert_eq!(notes.project().tracks.len(), 4);
    assert_eq!(notes.project().tempo.milli_bpm_at(0), 108_000);
    let report = run(&mut s, "analyze.loudness", json!({}));
    assert!(report["integrated_lufs"].as_f64().unwrap() < -5.0);
}

#[test]
fn the_score_is_written_as_musicxml() {
    let dir = Folder::new("score");
    let mut s = Session::default();
    run(&mut s, "file.demo", json!({}));
    let tracks = s
        .project()
        .tracks
        .iter()
        .filter(|t| t.instrument.is_some())
        .count();
    let out = run(
        &mut s,
        "notation.export",
        json!({ "path": dir.file("song") }),
    );
    assert_eq!(out["parts"].as_u64().unwrap() as usize, tracks);
    let xml = std::fs::read_to_string(dir.file("song.musicxml")).unwrap();
    assert_eq!(xml.matches("<part id=").count(), tracks);
    // Every part is as long as the longest.
    let bars: Vec<usize> = xml
        .split("<part id=")
        .skip(1)
        .map(|p| p.matches("<measure number=").count())
        .collect();
    assert!(bars.iter().all(|&b| b == bars[0]), "{bars:?}");
    let track = s
        .project()
        .tracks
        .iter()
        .find(|t| {
            t.instrument
                .as_ref()
                .is_some_and(|i| i.kind.id() != "drums")
        })
        .unwrap()
        .id;
    let one = run(
        &mut s,
        "notation.export",
        json!({ "path": dir.file("one.xml"), "track": track, "key": 99 }),
    );
    assert_eq!(one["parts"], 1);
    let xml = std::fs::read_to_string(dir.file("one.xml")).unwrap();
    assert!(xml.contains("<fifths>7</fifths>"));
    for bad in [json!({}), json!({ "path": dir.file("x"), "track": 9999 })] {
        assert!(s.execute("notation.export", &bad).is_err());
    }
    let mut empty = Session::default();
    assert!(
        empty
            .execute("notation.export", &json!({ "path": dir.file("none") }))
            .is_err()
    );
    assert!(!std::path::Path::new(&dir.file("none.musicxml")).exists());
}

/// The first clip of the track called `name`.
fn first_clip(s: &Session, name: &str) -> u64 {
    let track = s.project().tracks.iter().find(|t| t.name == name).unwrap();
    track.clips[0].id
}

fn peak(audio: &[Vec<f32>]) -> f32 {
    audio.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()))
}

fn audio_clip(s: &Session, id: u64) -> onda_project::AudioClip {
    match s.project().clip(id).unwrap().content {
        onda_project::Content::Audio(a) => a,
        onda_project::Content::Midi(_) => panic!("not audio"),
    }
}

#[test]
fn normalize_brings_the_peak_to_just_under_full_scale() {
    let mut s = demo();
    let clip = first_clip(&s, "Shaker");
    let out = run(&mut s, "clip.normalize", json!({ "clip": clip }));
    let gain = out["gain_db"].as_f64().unwrap() as f32;
    let media = &s.media()[&audio_clip(&s, clip).media];
    let loudest = peak(&media.channels) * 10f32.powf(gain / 20.0);
    assert!(
        (loudest - 10f32.powf(-0.1 / 20.0)).abs() < 1e-3,
        "{loudest}"
    );
}

#[test]
fn stretching_and_transposing_make_new_audio_and_undo_brings_the_old_back() {
    let mut s = demo();
    let clip = first_clip(&s, "Shaker");
    run(
        &mut s,
        "clip.set",
        json!({ "clip": clip, "fade_in_s": 0.5 }),
    );
    let before = audio_clip(&s, clip);
    let heard = mix(&s);
    run(
        &mut s,
        "clip.stretch",
        json!({ "clip": clip, "ratio": 1.5 }),
    );
    let stretched = audio_clip(&s, clip);
    assert_ne!(stretched.media, before.media);
    assert_eq!(stretched.frames, before.frames * 3 / 2);
    assert_eq!(stretched.fade_in, before.fade_in * 3 / 2);
    run(
        &mut s,
        "clip.pitch",
        json!({ "clip": clip, "semitones": 3 }),
    );
    assert_eq!(audio_clip(&s, clip).frames, stretched.frames);
    assert_ne!(audio_clip(&s, clip).media, stretched.media);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(audio_clip(&s, clip), before);
    assert_eq!(mix(&s), heard);
}

#[test]
fn ids_are_never_reused_after_undo() {
    let mut s = demo();
    let first = run(&mut s, "track.add", json!({ "kind": "audio" }))["track"]
        .as_u64()
        .unwrap();
    run(&mut s, "edit.undo", json!({}));
    let second = run(&mut s, "track.add", json!({ "kind": "audio" }))["track"]
        .as_u64()
        .unwrap();
    assert!(second > first, "{first} then {second}");
}

#[test]
fn a_duplicated_track_has_its_own_ids_and_plays_the_same() {
    let mut s = demo();
    let lead = s
        .project()
        .tracks
        .iter()
        .find(|t| t.name == "Lead")
        .unwrap();
    let (id, clips) = (lead.id, lead.clips.len());
    let new = run(&mut s, "track.duplicate", json!({ "track": id }))["track"]
        .as_u64()
        .unwrap();
    s.project().validate().unwrap();
    let copy = s.project().tracks.iter().find(|t| t.id == new).unwrap();
    assert_eq!(copy.name, "Lead 2");
    assert_eq!(copy.clips.len(), clips);
    let original = s.project().tracks.iter().find(|t| t.id == id).unwrap();
    assert!(
        copy.clips
            .iter()
            .zip(&original.clips)
            .all(|(a, b)| a.id != b.id)
    );
    assert!(
        copy.inserts
            .iter()
            .zip(&original.inserts)
            .all(|(a, b)| a.id != b.id)
    );
}

#[test]
fn a_clip_can_be_pasted_and_a_bad_one_is_refused() {
    let mut s = demo();
    let id = first_clip(&s, "Bass");
    let clip = serde_json::to_value(s.project().clip(id).unwrap()).unwrap();
    let track = s
        .project()
        .tracks
        .iter()
        .find(|t| t.name == "Lead")
        .unwrap()
        .id;
    let new = run(
        &mut s,
        "clip.insert",
        json!({ "track": track, "at": 40, "clip": clip }),
    )["clip"]
        .as_u64()
        .unwrap();
    assert_ne!(new, id);
    assert!(s.project().clip(new).is_some());
    let before = content(&s);
    let bad = json!({ "id": 1, "name": "", "start": 0,
        "content": { "audio": { "media": 999_999, "offset": 0, "frames": 100,
            "gain_db": 0.0, "fade_in": 0, "fade_out": 0, "reverse": false } } });
    for clip in [bad, json!(null), json!("x"), json!({})] {
        let out = s.execute(
            "clip.insert",
            &json!({ "track": track, "at": 0, "clip": clip }),
        );
        assert!(out.is_err(), "{clip}");
    }
    assert_eq!(content(&s), before);
}

#[test]
fn a_muted_clip_is_silent() {
    let mut s = Session::default();
    let track = run(&mut s, "track.add", json!({ "kind": "instrument" }))["track"]
        .as_u64()
        .unwrap();
    let clip = run(
        &mut s,
        "clip.add_midi",
        json!({ "track": track, "at": 0, "length": 4 }),
    )["clip"]
        .as_u64()
        .unwrap();
    run(
        &mut s,
        "note.add",
        json!({ "clip": clip, "at": 0, "length": 1, "pitch": 60 }),
    );
    assert!(peak(&mix(&s)) > 0.01);
    run(&mut s, "clip.set", json!({ "clip": clip, "muted": true }));
    assert!(peak(&mix(&s)) < 1e-6);
}

#[test]
fn transposing_notes_moves_them_and_stops_at_the_ends() {
    let mut s = demo();
    let clip = first_clip(&s, "Bass");
    let pitches = |s: &Session| match &s.project().clip(clip).unwrap().content {
        onda_project::Content::Midi(m) => m.notes.iter().map(|n| n.pitch).collect::<Vec<_>>(),
        onda_project::Content::Audio(_) => panic!("not midi"),
    };
    let before = pitches(&s);
    run(
        &mut s,
        "midi.transpose",
        json!({ "clip": clip, "semitones": 12 }),
    );
    let after = pitches(&s);
    assert!(after.iter().zip(&before).all(|(a, b)| *a == *b + 12));
    let out = s.execute("midi.transpose", &json!({ "clip": clip, "semitones": 200 }));
    assert!(out.is_err());
    assert_eq!(pitches(&s), after);
}

#[test]
fn stems_are_one_file_per_playing_track_all_the_same_length() {
    let dir = Folder::new("stems");
    let mut s = demo();
    let out = run(&mut s, "file.stems", json!({ "path": dir.file("out") }));
    let files = out["files"].as_array().unwrap();
    assert_eq!(files.len(), 5);
    let mut lengths = Vec::new();
    for file in files {
        let path = std::path::Path::new(file.as_str().unwrap());
        let (audio, _) = onda_media::read_file(path).unwrap();
        lengths.push(audio.frames());
    }
    assert!(lengths.windows(2).all(|w| w[0] == w[1]), "{lengths:?}");
}

#[test]
fn a_surround_project_is_set_placed_saved_and_exported() {
    let folder = Folder::new("surround");
    let mut s = demo();
    run(&mut s, "project.layout", json!({"layout": "9.1.6"}));
    let track = s.project().tracks[0].id;
    run(
        &mut s,
        "track.set",
        json!({"track": track, "front": -0.5, "height": 0.75, "width": 0.25, "lfe_db": -6.0}),
    );
    assert_eq!(mix(&s).len(), 16);
    let info = run(&mut s, "project.info", json!({}));
    assert_eq!(info["layout"], "9.1.6");

    let wav = folder.file("mix.wav");
    run(&mut s, "file.export", json!({"path": wav}));
    let bytes = std::fs::read(&wav).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 16);
    let down = folder.file("down.wav");
    run(
        &mut s,
        "file.export",
        json!({"path": down, "downmix": true}),
    );
    let bytes = std::fs::read(&down).unwrap();
    assert_eq!(u16::from_le_bytes([bytes[22], bytes[23]]), 2);
    let flac = folder.file("mix.flac");
    assert!(s.execute("file.export", &json!({"path": flac})).is_err());

    let path = folder.file("song.ond");
    run(&mut s, "file.save", json!({"path": path}));
    let mut reopened = Session::default();
    run(&mut reopened, "file.open", json!({"path": path}));
    assert_eq!(
        reopened.project().layout,
        onda_project::Layout::Immersive916
    );
    assert_eq!(reopened.project().tracks[0].surround.height, 0.75);

    assert!(
        s.execute("project.layout", &json!({"layout": "11.1"}))
            .is_err()
    );
    assert!(
        s.execute("track.set", &json!({"track": track, "height": "up"}))
            .is_err()
    );
    assert_eq!(s.project().layout, onda_project::Layout::Immersive916);
    run(&mut s, "track.set", json!({"track": track, "height": 7.0}));
    assert_eq!(s.project().tracks[0].surround.height, 1.0);
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.project().layout, onda_project::Layout::Stereo);
}

#[test]
fn a_five_one_mix_says_which_speaker_each_channel_is() {
    let folder = Folder::new("mask");
    let mut s = demo();
    run(&mut s, "project.layout", json!({"layout": "5.1"}));
    let wav = folder.file("mix.wav");
    run(&mut s, "file.export", json!({"path": wav}));
    let bytes = std::fs::read(&wav).unwrap();
    // WAVE_FORMAT_EXTENSIBLE: the mask follows the format's first 20 bytes.
    assert_eq!(u16::from_le_bytes([bytes[20], bytes[21]]), 0xFFFE);
    assert_eq!(
        u32::from_le_bytes([bytes[40], bytes[41], bytes[42], bytes[43]]),
        0x3F
    );
}

#[test]
fn a_version_one_project_opens_as_stereo() {
    let folder = Folder::new("v1");
    let mut s = demo();
    let path = folder.file("old.ond");
    run(&mut s, "file.save", json!({"path": path}));
    let mut file: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    file["version"] = json!(1);
    file["project"].as_object_mut().unwrap().remove("layout");
    for track in file["project"]["tracks"].as_array_mut().unwrap() {
        track.as_object_mut().unwrap().remove("surround");
    }
    std::fs::write(&path, file.to_string()).unwrap();
    let mut reopened = Session::default();
    run(&mut reopened, "file.open", json!({"path": path}));
    assert_eq!(reopened.project().layout, onda_project::Layout::Stereo);
    assert_eq!(content(&reopened).tracks, content(&s).tracks);
}

#[test]
fn any_control_of_a_track_can_be_automated_and_nothing_else() {
    let mut s = demo();
    let track = s
        .project()
        .tracks
        .iter()
        .find(|t| t.instrument.is_some())
        .unwrap()
        .id;
    let targets = run(&mut s, "automation.targets", json!({ "track": track }));
    let names: Vec<&str> = targets
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["target"].as_str())
        .collect();
    assert!(names.contains(&"volume") && names.iter().any(|n| n.starts_with("instrument:")));
    // Every listed control takes a point, however wild the value, and keeps it in range.
    for t in targets.as_array().unwrap() {
        let target = &t["target"];
        for value in [-1e30, 1e30] {
            let set =
                json!({ "track": track, "target": target, "at": 1, "value": value, "curve": 9 });
            run(&mut s, "automation.set", set);
        }
    }
    s.project().validate().unwrap();
    for target in [
        "instrument:nothing",
        "param:999999:gain_db",
        "send:999999",
        "pitch",
    ] {
        let before = content(&s);
        let set = json!({ "track": track, "target": target, "at": 0, "value": 0 });
        assert!(s.execute("automation.set", &set).is_err(), "{target}");
        assert_eq!(content(&s), before);
    }
    assert!(
        s.execute("automation.targets", &json!({ "track": 999_999 }))
            .is_err()
    );
}

#[test]
fn a_script_is_one_change_and_can_use_earlier_results() {
    let mut s = demo();
    let before = content(&s);
    let steps = parse_script(&json!({ "steps": [
        { "command": "track.add", "params": { "kind": "instrument", "name": "Bells" } },
        { "command": "clip.add_midi", "params": { "track": { "$ref": "1.track" }, "at": 0 } },
        { "command": "note.add",
          "params": { "clip": { "$ref": "2.clip" }, "at": 0, "length": 1, "pitch": 72 } },
    ]}))
    .unwrap();
    let results = s.run_script("Run script", &steps).unwrap();
    assert_eq!(results.len(), 3);
    let clip = results[1]["clip"].as_u64().unwrap();
    let notes = run(&mut s, "clip.notes", json!({ "clip": clip }));
    assert_eq!(notes["notes"][0]["pitch"], 72);
    assert_eq!(s.can_undo(), Some("Run script"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(content(&s).tracks, before.tracks);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(content(&s).tracks.len(), before.tracks.len() + 1);
}

#[test]
fn a_failed_script_leaves_the_project_and_its_history_as_they_were() {
    let mut s = demo();
    run(&mut s, "tempo.set", json!({ "bpm": 100 }));
    run(&mut s, "tempo.set", json!({ "bpm": 90 }));
    run(&mut s, "edit.undo", json!({}));
    let (before, revision, depth) = (content(&s), s.revision(), s.undo_depth());
    let steps = parse_script(&json!([
        { "command": "tempo.set", "params": { "bpm": 140 } },
        { "command": "track.add", "params": { "kind": "nothing" } },
    ]))
    .unwrap();
    let e = s.run_script("Run script", &steps).unwrap_err();
    assert!(e.0.contains("step 2"), "{e}");
    assert_eq!(content(&s).tracks, before.tracks);
    assert_eq!(content(&s).tempo, before.tempo);
    assert_eq!((s.revision(), s.undo_depth()), (revision, depth));
    assert!(s.can_redo().is_some(), "the redo list was lost");
}

#[test]
fn a_script_cannot_reach_files_or_the_history() {
    let mut s = demo();
    let depth = s.undo_depth();
    for command in COMMANDS {
        if command.params.contains("path") {
            assert!(!scriptable(command.id), "{} takes a file path", command.id);
        }
    }
    for id in [
        "file.new",
        "file.save",
        "edit.undo",
        "media.import",
        "no.such",
    ] {
        let steps = parse_script(&json!([
            { "command": "tempo.set", "params": { "bpm": 140 } },
            { "command": id },
        ]))
        .unwrap();
        assert!(s.run_script("Run script", &steps).is_err(), "{id}");
    }
    assert_eq!(s.undo_depth(), depth);
    for bad in [
        json!(null),
        json!([]),
        json!({ "steps": 3 }),
        json!([{ "params": {} }]),
        json!([{ "command": "tempo.set", "params": 3 }]),
    ] {
        assert!(parse_script(&bad).is_err(), "{bad}");
    }
}

#[test]
fn a_bad_reference_stops_the_script() {
    let mut s = demo();
    for path in ["2.track", "0.track", "1.nope", "x", "1.track.a"] {
        let steps = parse_script(&json!([
            { "command": "track.add", "params": { "kind": "audio" } },
            { "command": "track.set", "params": { "track": { "$ref": path }, "pan": 0.1 } },
        ]))
        .unwrap();
        assert!(s.run_script("Run script", &steps).is_err(), "{path}");
    }
    assert_eq!(content(&s).tracks, demo().project().tracks);
}

#[test]
fn the_history_counts_changes_past_the_ones_it_keeps() {
    let mut s = demo();
    let start = s.undo_depth();
    for i in 0..250 {
        run(&mut s, "tempo.set", json!({ "bpm": 100 + (i % 2) }));
    }
    assert_eq!(s.undo_depth(), start + 250);
}

/// A plug-in that multiplies by its "Gain", and one that plays notes.
#[derive(Default)]
struct FakePlugins {
    gain: Vec<onda_engine::ExternalParam>,
}

struct Multiply(f32);

/// An instrument that holds its setting times the velocity of the key down.
struct Level {
    gain: f32,
    velocity: f32,
}

impl onda_dsp::Effect for Level {
    fn set(&mut self, _: usize, value: f32) {
        self.gain = value;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        left.iter_mut()
            .chain(right.iter_mut())
            .for_each(|x| *x = self.gain * self.velocity);
    }

    fn reset(&mut self) {
        self.velocity = 0.0;
    }
}

impl onda_engine::Player for Level {
    fn note(&mut self, _: u8, velocity: u8) {
        self.velocity = f32::from(velocity) / 127.0;
    }
}

impl onda_dsp::Effect for Multiply {
    fn set(&mut self, _: usize, value: f32) {
        self.0 = value;
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        left.iter_mut()
            .chain(right.iter_mut())
            .for_each(|x| *x *= self.0);
    }

    fn reset(&mut self) {}
}

impl onda_engine::Externals for FakePlugins {
    fn describe(&self, kind: &str) -> Option<onda_engine::Description<'_>> {
        let (name, instrument) = match kind {
            "clap:test.gain" => ("Test Gain", false),
            "clap:test.synth" => ("Test Synth", true),
            _ => return None,
        };
        Some(onda_engine::Description {
            name,
            params: &self.gain,
            instrument,
        })
    }

    fn kinds(&self) -> Vec<String> {
        vec!["clap:test.gain".into(), "clap:test.synth".into()]
    }

    fn open(
        &mut self,
        device: &onda_project::Device,
        _sample_rate: u32,
        groups: usize,
    ) -> Result<Vec<Box<dyn onda_dsp::Effect>>, String> {
        let value = device.params.get("7").copied().unwrap_or(1.0);
        Ok((0..groups)
            .map(|_| Box::new(Multiply(value)) as Box<dyn onda_dsp::Effect>)
            .collect())
    }

    fn play(
        &mut self,
        device: &onda_project::Device,
        _sample_rate: u32,
    ) -> Result<Box<dyn onda_engine::Player>, String> {
        Ok(Box::new(Level {
            gain: device.params.get("7").copied().unwrap_or(1.0),
            velocity: 0.0,
        }))
    }
}

fn with_fake_plugins() -> Session {
    let mut s = Session::default();
    s.set_plugins(Box::new(FakePlugins {
        gain: vec![onda_engine::ExternalParam {
            id: "7".into(),
            name: "Gain".into(),
            min: 0.0,
            max: 2.0,
            default: 1.0,
            stepped: false,
        }],
    }));
    // Another project in the session keeps the plug-ins.
    run(&mut s, "file.demo", json!({}));
    s
}

#[test]
fn a_plugin_is_added_set_automated_and_heard() {
    let folder = Folder::new("plugin");
    let mut s = with_fake_plugins();
    let dry = run(&mut s, "analyze.loudness", json!({}));
    let added = run(
        &mut s,
        "device.add",
        json!({ "track": 0, "kind": "clap:test.gain" }),
    );
    let device = added["device"].as_u64().unwrap();
    // By name, and held inside the plug-in's range.
    run(
        &mut s,
        "device.set",
        json!({ "device": device, "param": "Gain", "value": -3.0 }),
    );
    let master = s.project().track(0).unwrap();
    assert_eq!(master.device(device).unwrap().params.get("7"), Some(&0.0));
    run(
        &mut s,
        "device.set",
        json!({ "device": device, "param": "7", "value": 0.5 }),
    );
    let wet = run(&mut s, "analyze.loudness", json!({}));
    let fall =
        dry["sample_peak_dbfs"].as_f64().unwrap() - wet["sample_peak_dbfs"].as_f64().unwrap();
    assert!((fall - 6.02).abs() < 0.05, "{fall}");

    let targets = run(&mut s, "automation.targets", json!({ "track": 0 }));
    let lane = targets
        .as_array()
        .or_else(|| targets["targets"].as_array())
        .unwrap()
        .iter()
        .find(|t| t["effect"] == "clap:test.gain")
        .unwrap()
        .clone();
    assert_eq!(lane["max"], 2.0);
    run(
        &mut s,
        "automation.set",
        json!({ "track": 0, "target": lane["target"], "at": 0, "value": 9.0 }),
    );
    let catalog = run(&mut s, "project.catalog", json!({}));
    assert_eq!(catalog["plugins"][0]["name"], "Test Gain");
    // Settings are listed for one plug-in at a time: there can be hundreds.
    assert!(catalog["plugins"][0]["params"].is_null());
    let one = run(
        &mut s,
        "project.catalog",
        json!({ "plugin": "clap:test.gain" }),
    );
    assert_eq!(one["params"][0]["name"], "Gain");

    // A computer without the plug-in opens the project, keeps the device and says it cannot mix.
    let path = folder.file("p.ond");
    run(&mut s, "file.save", json!({ "path": path }));
    let mut bare = Session::default();
    run(&mut bare, "file.open", json!({ "path": path }));
    assert!(bare.project().track(0).unwrap().device(device).is_some());
    let refused = bare.execute("analyze.loudness", &json!({})).unwrap_err();
    assert!(refused.0.contains("clap:test.gain"), "{refused}");
    let catalog = run(&mut bare, "project.catalog", json!({}));
    assert_eq!(catalog["plugins"].as_array().unwrap().len(), 0);
}

#[test]
fn a_plugin_that_cannot_be_used_is_refused() {
    let mut s = with_fake_plugins();
    let before = content(&s);
    for kind in ["clap:test.synth", "clap:test.missing", "clap:"] {
        assert!(
            s.execute("device.add", &json!({ "track": 0, "kind": kind }))
                .is_err(),
            "{kind}"
        );
    }
    assert_eq!(content(&s), before);
    let device = run(
        &mut s,
        "device.add",
        json!({ "track": 0, "kind": "clap:test.gain" }),
    )["device"]
        .clone();
    assert!(
        s.execute(
            "device.set",
            &json!({ "device": device, "param": "nope", "value": 1.0 })
        )
        .is_err()
    );
}

#[test]
fn a_plugin_instrument_plays_a_track_and_is_set_and_saved() {
    let folder = Folder::new("plugin-instrument");
    let mut s = with_fake_plugins();
    run(&mut s, "file.new", json!({}));
    let track = run(
        &mut s,
        "track.add",
        json!({ "kind": "instrument", "instrument": "clap:test.synth" }),
    )["track"]
        .clone();
    let clip = run(
        &mut s,
        "clip.add_midi",
        json!({ "track": track, "at": 0, "length": 4 }),
    )["clip"]
        .clone();
    run(
        &mut s,
        "note.add",
        json!({ "clip": clip, "at": 0, "length": 2, "pitch": 60, "velocity": 127 }),
    );
    let loud = run(&mut s, "analyze.loudness", json!({}));
    run(
        &mut s,
        "instrument.set",
        json!({ "track": track, "param": "Gain", "value": 0.5 }),
    );
    let quiet = run(&mut s, "analyze.loudness", json!({}));
    let fall =
        loud["sample_peak_dbfs"].as_f64().unwrap() - quiet["sample_peak_dbfs"].as_f64().unwrap();
    assert!((fall - 6.02).abs() < 0.05, "{fall}");

    let targets = run(&mut s, "automation.targets", json!({ "track": track }));
    let lane = targets
        .as_array()
        .or_else(|| targets["targets"].as_array())
        .unwrap()
        .iter()
        .find(|t| t["name"] == "Gain")
        .unwrap()
        .clone();
    run(
        &mut s,
        "automation.set",
        json!({ "track": track, "target": lane["target"], "at": 0, "value": 0.25 }),
    );
    let automated = run(&mut s, "analyze.loudness", json!({}));
    let fall = loud["sample_peak_dbfs"].as_f64().unwrap()
        - automated["sample_peak_dbfs"].as_f64().unwrap();
    assert!((fall - 12.04).abs() < 0.05, "{fall}");

    // Saved, it opens with the same instrument; without the plug-in it says it cannot mix.
    let path = folder.file("p.ond");
    run(&mut s, "file.save", json!({ "path": path }));
    let mut bare = Session::default();
    run(&mut bare, "file.open", json!({ "path": path }));
    let kept = bare
        .project()
        .tracks
        .iter()
        .find(|t| t.instrument.is_some());
    let kept = kept.and_then(|t| t.instrument.as_ref()).unwrap();
    assert_eq!(kept.plugin.as_deref(), Some("clap:test.synth"));
    let refused = bare.execute("analyze.loudness", &json!({})).unwrap_err();
    assert!(refused.0.contains("clap:test.synth"), "{refused}");

    // An effect cannot play notes, and back to Onda's synth its settings and lanes go.
    assert!(
        s.execute(
            "instrument.set",
            &json!({ "track": track, "kind": "clap:test.gain" })
        )
        .is_err()
    );
    run(
        &mut s,
        "instrument.set",
        json!({ "track": track, "kind": "synth" }),
    );
    let found = s.project().tracks.iter().find(|t| t.instrument.is_some());
    let found = found.unwrap();
    assert!(found.lanes.is_empty());
    let instrument = found.instrument.as_ref().unwrap();
    assert!(instrument.plugin.is_none() && instrument.params.is_empty());
}

#[test]
fn a_recorded_take_lands_where_it_was_recorded_at_the_project_rate() {
    let folder = Folder::new("take");
    let path = folder.0.join("take.wav");
    let audio = onda_media::AudioData {
        sample_rate: 24_000,
        channels: vec![vec![0.5; 2_400]],
    };
    onda_media::write_file(
        &path,
        &audio,
        onda_media::FileFormat::Wav,
        onda_media::SampleFormat::Float32,
    )
    .unwrap();
    let mut s = Session::default();
    let added = s.add_recording("Take 1", &path, None, 3_840).unwrap();
    let project = s.project();
    let track = project.track(added["track"].as_u64().unwrap()).unwrap();
    let clip = &track.clips[0];
    assert_eq!((clip.name.as_str(), clip.start), ("Take 1", 3_840));
    let media = s.audio(added["media"].as_u64().unwrap()).unwrap();
    // Twice the rate, twice the frames.
    assert_eq!((media.sample_rate, media.frames()), (48_000, 4_800));
    assert!(s.dirty());
    // An empty or missing file adds nothing.
    let before = content(&s);
    assert!(
        s.add_recording("Take 2", &folder.0.join("gone.wav"), None, 0)
            .is_err()
    );
    assert_eq!(content(&s), before);
}
