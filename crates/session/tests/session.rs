// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use onda_engine::{RenderOptions, render};
use onda_session::{COMMANDS, Session, autosave_path, newer_autosave};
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
    assert!(written["path"].as_str().unwrap().ends_with("song.onda"));
    assert!(!s.dirty());
    let before = mix(&s);
    let mut opened = Session::default();
    let out = run(
        &mut opened,
        "file.open",
        json!({ "path": dir.file("song.onda") }),
    );
    assert_eq!(out["warnings"], json!([]));
    assert_eq!(mix(&opened), before);
}

#[test]
fn every_edit_can_be_undone_and_redone() {
    let mut s = demo();
    let start = s.project().clone();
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
    let end = s.project().clone();
    for _ in &edits {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(s.project(), &start);
    for _ in &edits {
        run(&mut s, "edit.redo", json!({}));
    }
    assert_eq!(s.project(), &end);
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
    let start = s.project().clone();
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
    ];
    for command in COMMANDS {
        // Commands that touch files are covered below.
        if command.id.starts_with("file.")
            || command.id.starts_with("m") && command.id.contains('i')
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
                }),
            );
        }
        s.project().validate().unwrap();
    }
    assert!(s.execute("nothing.here", &json!({})).is_err());
    while s.can_undo().is_some() {
        run(&mut s, "edit.undo", json!({}));
    }
    assert_eq!(s.project(), &start);
}

#[test]
fn a_broken_project_is_reported_and_its_autosave_recovers_it() {
    let dir = Folder::new("recover");
    let mut s = demo();
    run(&mut s, "file.save", json!({ "path": dir.file("a.onda") }));
    let track = s.project().tracks[0].id;
    run(
        &mut s,
        "track.set",
        json!({ "track": track, "name": "Changed" }),
    );
    std::thread::sleep(std::time::Duration::from_millis(20));
    s.autosave(&dir.0.join("unused.onda")).unwrap();
    let good = std::fs::read(dir.file("a.onda")).unwrap();
    std::fs::write(dir.file("a.onda"), &good[..good.len() / 2]).unwrap();
    // The damaged file is now newer than the autosave; make the autosave newer again.
    std::thread::sleep(std::time::Duration::from_millis(20));
    s.autosave(&dir.0.join("unused.onda")).unwrap();
    let mut other = Session::default();
    assert!(
        other
            .execute("file.open", &json!({ "path": dir.file("a.onda") }))
            .is_err()
    );
    run(
        &mut other,
        "file.open",
        json!({ "path": dir.file("a.onda"), "recover": true }),
    );
    assert_eq!(other.project().tracks[0].name, "Changed");
    assert!(other.dirty());
    run(&mut other, "file.save", json!({}));
    assert!(!autosave_path(&dir.0.join("a.onda")).exists());
}

#[test]
fn work_never_saved_is_recovered_without_taking_a_file_and_can_be_given_up() {
    let dir = Folder::new("untitled");
    let fallback = dir.0.join("untitled.onda");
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
        json!({ "path": dir.file("c.onda") }),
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
    run(&mut s, "file.save", json!({ "path": dir.file("b.onda") }));
    std::fs::remove_dir_all(dir.file("b Media")).unwrap();
    let mut other = Session::default();
    let out = run(
        &mut other,
        "file.open",
        json!({ "path": dir.file("b.onda") }),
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
