// SPDX-License-Identifier: MIT OR Apache-2.0
//! Plug-ins as the engine's effects, through real host processes.
#![allow(clippy::unwrap_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use onda_engine::{Engine, Externals, MediaPool, RenderOptions, render, render_with};
use onda_media::AudioData;
use onda_plugins::{Rack, Scan, Scanned, describe};
use onda_project::{
    AudioClip, Clip, Content, Device, Instrument, InstrumentKind, Lane, MediaRef, MidiClip, Note,
    Point, Project, Target, Track, TrackKind,
};
use onda_time::Tick;

const GAIN: &str = "clap:dev.getnodalia.test.gain";
const TONE: &str = "clap:dev.getnodalia.test.tone";
const FRAMES: usize = 24_000;

fn host() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_onda-plugin-host"))
}

fn scan() -> Scan {
    let file = format!(
        "{}testplugin{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let file: PathBuf = host().parent().unwrap().join("examples").join(file);
    let report = describe(host(), &file, Duration::from_secs(30)).unwrap();
    Scan {
        plugins: report.plugins,
        failures: Vec::new(),
    }
}

/// A tone on one track, with a device of `kind` if one is given.
fn project(kind: Option<&str>, peak: f32) -> (Project, MediaPool) {
    let mut project = Project::new("test", 48_000);
    let (media, track, clip) = (
        project.allocate_id(),
        project.allocate_id(),
        project.allocate_id(),
    );
    let signal: Vec<f32> = (0..FRAMES)
        .map(|i| (i as f32 * 0.05).sin() * peak)
        .collect();
    project.media.push(MediaRef {
        id: media,
        name: "tone".into(),
        path: String::new(),
        frames: FRAMES as u64,
        channels: 2,
    });
    let mut one = Track::new(track, "Tone", TrackKind::Audio, [0; 3]);
    one.clips.push(Clip {
        id: clip,
        name: String::new(),
        start: 0,
        muted: false,
        content: Content::Audio(AudioClip {
            media,
            offset: 0,
            frames: FRAMES as u64,
            gain_db: 0.0,
            fade_in: 0,
            fade_out: 0,
            reverse: false,
        }),
    });
    if let Some(kind) = kind {
        let device = project.allocate_id();
        one.inserts.push(Device {
            id: device,
            kind: kind.into(),
            enabled: true,
            params: [("7".to_owned(), 0.5)].into_iter().collect(),
        });
    }
    project.tracks.push(one);
    let pool = MediaPool::from([(
        media,
        Arc::new(AudioData {
            sample_rate: 48_000,
            channels: vec![signal.clone(), signal],
        }),
    )]);
    (project, pool)
}

fn offline(project: &Project, pool: &MediaPool, rack: &mut Rack) -> Result<AudioData, String> {
    render_with(project, pool, RenderOptions::default(), Some(rack)).map_err(|e| e.0)
}

#[test]
fn a_render_runs_through_the_plug_in_in_step_with_the_mix() {
    let (dry, pool) = project(None, 0.5);
    let dry = render(&dry, &pool, RenderOptions::default()).unwrap();
    let (wet, pool) = project(Some(GAIN), 0.5);
    let mut rack = Rack::offline(host().to_path_buf(), &scan());
    let wet = offline(&wet, &pool, &mut rack).unwrap();
    // The plug-in's gain is 0.5 and its delay is made up for.
    for (i, (&d, &w)) in dry.channels[0].iter().zip(&wet.channels[0]).enumerate() {
        assert!((w - d * 0.5).abs() < 1e-6, "sample {i}: {w} for {d}");
    }
    assert!(wet.frames() >= dry.frames());
    assert!(rack.failures().is_empty());
}

#[test]
fn automation_moves_a_plug_in_control() {
    let (mut wet, pool) = project(Some(GAIN), 0.5);
    let device = wet.tracks[0].inserts[0].id;
    let half: Tick = wet.tempo.tick_at(12_000, 48_000);
    let point = |at, value| Point {
        at,
        value,
        curve: 0.0,
        hold: true,
    };
    wet.tracks[0].lanes.push(Lane {
        target: Target::Param {
            device,
            param: "7".into(),
        },
        points: vec![point(0, 0.0), point(half, 2.0)],
    });
    let mut rack = Rack::offline(host().to_path_buf(), &scan());
    let out = offline(&wet, &pool, &mut rack).unwrap();
    let quiet = out.channels[0][2_000..10_000]
        .iter()
        .fold(0.0f32, |m, x| m.max(x.abs()));
    let loud = out.channels[0][14_000..20_000]
        .iter()
        .fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(quiet < 1e-6, "{quiet}");
    assert!((loud - 1.0).abs() < 0.01, "{loud}");
}

#[test]
fn a_plug_in_that_is_missing_or_an_instrument_fails_a_render_and_is_left_out_live() {
    for kind in ["clap:dev.example.absent", TONE] {
        let (wet, pool) = project(Some(kind), 0.5);
        let mut rack = Rack::offline(host().to_path_buf(), &scan());
        assert!(offline(&wet, &pool, &mut rack).is_err(), "{kind}");
        assert!(render(&wet, &pool, RenderOptions::default()).is_err());
        let engine = Engine::with_externals(&wet, &pool, Some(&mut rack)).unwrap();
        assert_eq!(engine.missing().len(), 1, "{kind}");
    }
}

#[test]
fn a_plug_in_that_crashes_fails_the_render() {
    // The test gain aborts its process on a signal this loud.
    let (wet, pool) = project(Some(GAIN), 2_000.0);
    let mut rack = Rack::offline(host().to_path_buf(), &scan());
    let error = offline(&wet, &pool, &mut rack).unwrap_err();
    assert!(error.contains("crashed"), "{error}");
}

/// Play `project` in real time and return what comes out, lined up with the timeline.
fn play(engine: &mut Engine, frames: usize) -> Vec<f32> {
    let latency = engine.latency();
    let mut out = Vec::new();
    let (mut left, mut right) = ([0.0; 256], [0.0; 256]);
    // Let the plug-in load while stopped.
    let wait = Instant::now();
    while wait.elapsed() < Duration::from_secs(2) {
        engine.process(&mut left, &mut right);
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.play();
    while out.len() < frames + latency {
        engine.process(&mut left, &mut right);
        out.extend_from_slice(&left);
        std::thread::sleep(Duration::from_millis(6));
    }
    out.drain(..latency);
    out
}

#[test]
fn playing_goes_through_the_plug_in_and_survives_its_crash() {
    let scan = scan();
    let (dry, pool) = project(None, 0.5);
    let dry = render(&dry, &pool, RenderOptions::default()).unwrap();
    let (wet, pool) = project(Some(GAIN), 0.5);
    let mut rack = Rack::live(host().to_path_buf(), &scan);
    let mut engine = Engine::with_externals(&wet, &pool, Some(&mut rack)).unwrap();
    assert!(engine.missing().is_empty());
    let out = play(&mut engine, 8_000);
    for i in 0..8_000 {
        let (w, d) = (out[i], dry.channels[0][i]);
        assert!((w - d * 0.5).abs() < 1e-6, "sample {i}: {w} for {d}");
    }
    assert!(rack.failures().is_empty());

    // Crashing, it is bypassed: the track is heard as it is.
    let (mut loud, pool) = project(Some(GAIN), 2_000.0);
    loud.tracks[0].inserts[0].id = 900;
    loud.next_id = 901;
    let mut engine = Engine::with_externals(&loud, &pool, Some(&mut rack)).unwrap();
    play(&mut engine, 8_000);
    // An aborted process can take seconds to go (the system writes its dump), and the track is
    // silent until then, so wait for the crash to be noticed before listening.
    let wait = Instant::now();
    let (mut left, mut right) = ([0.0; 256], [0.0; 256]);
    while !rack.failures().iter().any(|f| f.contains("crashed")) {
        assert!(wait.elapsed() < Duration::from_secs(30), "no crash noticed");
        engine.process(&mut left, &mut right);
        std::thread::sleep(Duration::from_millis(5));
    }
    engine.stop();
    engine.seek(0);
    let out = play(&mut engine, 8_000);
    // The master does not clip, so the unprocessed signal comes through at full size.
    assert!(out[100..8_000].iter().any(|x| x.abs() > 1_500.0));
}

#[test]
fn a_scanned_rack_looks_for_plugins_when_one_is_asked_about() {
    let folder = std::env::temp_dir().join(format!("onda-scanned-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = format!(
        "{}testplugin{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let built = host().parent().unwrap().join("examples").join(file);
    let mut rack = Scanned::new(host().to_owned(), vec![folder.clone()]);
    // Copied only now, after the rack was made: nothing has been looked for yet.
    std::fs::copy(built, folder.join("test.clap")).unwrap();
    let (wet, pool) = project(Some(GAIN), 0.5);
    let mix = render_with(&wet, &pool, RenderOptions::default(), Some(&mut rack)).unwrap();
    let (dry, pool) = project(None, 0.5);
    let dry = render(&dry, &pool, RenderOptions::default()).unwrap();
    assert!((mix.channels[0][100] - dry.channels[0][100] * 0.5).abs() < 1e-6);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// An instrument track playing `kind`, with one note from `from` to `to` samples.
fn played(kind: &str, from: u64, to: u64) -> Project {
    let mut project = Project::new("test", 48_000);
    let (track, clip) = (project.allocate_id(), project.allocate_id());
    let mut one = Track::new(track, "Keys", TrackKind::Instrument, [0; 3]);
    one.instrument = Some(Instrument {
        kind: InstrumentKind::Clap,
        plugin: Some(kind.into()),
        ..Instrument::default()
    });
    let start = project.tempo.tick_at(from, 48_000);
    let end = project.tempo.tick_at(to, 48_000);
    one.clips.push(Clip {
        id: clip,
        name: String::new(),
        start: 0,
        muted: false,
        content: Content::Midi(MidiClip {
            length: end * 2,
            notes: vec![Note {
                start,
                length: end - start,
                pitch: 60,
                velocity: 127,
            }],
        }),
    });
    project.tracks.push(one);
    project
}

#[test]
fn an_instrument_plug_in_plays_its_notes_on_their_samples() {
    let project = played(TONE, 4_800, 14_400);
    let mut rack = Rack::offline(host().to_path_buf(), &scan());
    let out = offline(&project, &MediaPool::new(), &mut rack).unwrap();
    let left = &out.channels[0];
    let level = left[6_000];
    assert!(level > 0.5, "{level}");
    for (i, &x) in left.iter().enumerate().take(20_000) {
        let held = (4_800..14_400).contains(&i);
        assert_eq!(x, if held { level } else { 0.0 }, "sample {i}");
    }
    assert!(rack.failures().is_empty());

    // An effect is not an instrument.
    let wrong = played(GAIN, 4_800, 14_400);
    let error = offline(&wrong, &MediaPool::new(), &mut rack).unwrap_err();
    assert!(error.contains("not an instrument"), "{error}");
}

#[test]
fn an_instrument_plug_in_plays_live_and_stops_with_the_transport() {
    let project = played(TONE, 2_400, 480_000);
    let mut rack = Rack::live(host().to_path_buf(), &scan());
    let mut engine = Engine::with_externals(&project, &MediaPool::new(), Some(&mut rack)).unwrap();
    assert!(engine.missing().is_empty());
    let out = play(&mut engine, 8_000);
    let level = out[4_000];
    assert!(level > 0.5, "{level}");
    assert!(out[..2_400].iter().all(|&x| x == 0.0));
    assert!(out[2_400..8_000].iter().all(|&x| x == level));
    // Stopped, the held note is let go.
    engine.stop();
    let (mut left, mut right) = ([0.0; 256], [0.0; 256]);
    for _ in 0..80 {
        engine.process(&mut left, &mut right);
        std::thread::sleep(Duration::from_millis(6));
    }
    assert!(left.iter().all(|&x| x == 0.0), "{}", left[0]);
    assert!(rack.failures().is_empty());
}
