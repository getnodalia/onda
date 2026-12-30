// SPDX-License-Identifier: MIT OR Apache-2.0
//! A short piece made entirely by Onda: its instruments, its effects and audio it generates.

use onda_media::AudioData;
use serde_json::{Value, json};

use crate::{CommandError, Session};

fn run(s: &mut Session, id: &str, params: Value) -> Result<Value, CommandError> {
    s.execute(id, &params)
}

fn new_id(value: &Value, key: &str) -> u64 {
    value.get(key).and_then(Value::as_u64).unwrap_or(0)
}

/// A soft shaker: short bursts of filtered noise on every sixteenth.
fn shaker(rate: u32, bpm: f64, beats: usize) -> AudioData {
    let beat = f64::from(rate) * 60.0 / bpm;
    let frames = (beat * beats as f64) as usize;
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    let mut seed = 0x1234_5678u32;
    let mut last = 0.0f32;
    for i in 0..frames {
        let position = i as f64 / (beat / 4.0);
        let step = position as usize;
        let into = (position.fract() * beat / 4.0) / f64::from(rate);
        let accent = if step % 4 == 2 { 1.0 } else { 0.55 };
        let envelope = (into / 0.006).min(1.0) * (-into * 45.0).exp();
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let white = seed as f32 / u32::MAX as f32 - 0.5;
        // A first difference keeps only the bright part.
        let bright = white - last;
        last = white;
        let value = bright * (envelope * accent) as f32 * 0.35;
        let side = if step.is_multiple_of(2) { 0.8 } else { 1.0 };
        left[i] = value * side;
        right[i] = value * (1.8 - side);
    }
    AudioData {
        sample_rate: rate,
        channels: vec![left, right],
    }
}

pub(crate) fn demo() -> Result<Session, CommandError> {
    let mut s = Session::default();
    run(&mut s, "tempo.set", json!({ "bpm": 108 }))?;
    let add = |s: &mut Session, kind: &str, name: &str, instrument: Option<&str>| {
        run(
            s,
            "track.add",
            json!({ "kind": kind, "name": name, "instrument": instrument }),
        )
        .map(|v| new_id(&v, "track"))
    };
    let drums = add(&mut s, "instrument", "Drums", Some("drums"))?;
    let bass = add(&mut s, "instrument", "Bass", Some("synth"))?;
    let keys = add(&mut s, "instrument", "Keys", Some("synth"))?;
    let lead = add(&mut s, "instrument", "Lead", Some("synth"))?;
    let texture = add(&mut s, "audio", "Shaker", None)?;
    let room = add(&mut s, "bus", "Room", None)?;

    let clip = |s: &mut Session, track: u64, at: f64, length: f64| {
        run(
            s,
            "clip.add_midi",
            json!({ "track": track, "at": at, "length": length }),
        )
        .map(|v| new_id(&v, "clip"))
    };
    let note = |s: &mut Session, clip: u64, at: f64, length: f64, pitch: u8, velocity: u8| {
        run(
            s,
            "note.add",
            json!({ "clip": clip, "at": at, "length": length, "pitch": pitch, "velocity": velocity }),
        )
        .map(drop)
    };

    // Two bars of drums, repeated.
    let beat = clip(&mut s, drums, 0.0, 8.0)?;
    for bar in 0..2 {
        let b = f64::from(bar) * 4.0;
        for (at, pitch, velocity) in [
            (0.0, 36, 115),
            (1.0, 38, 100),
            (1.75, 36, 70),
            (2.0, 36, 108),
            (3.0, 38, 104),
        ] {
            note(&mut s, beat, b + at, 0.25, pitch, velocity)?;
        }
        for i in 0..8u32 {
            let velocity = if i.is_multiple_of(2) { 82 } else { 56 };
            note(&mut s, beat, b + f64::from(i) * 0.5, 0.2, 42, velocity)?;
        }
    }
    note(&mut s, beat, 7.5, 0.4, 46, 90)?;

    // Four chords over eight bars: D minor, B flat, F, C.
    let chords: [([u8; 3], u8); 4] = [
        ([62, 65, 69], 38),
        ([62, 65, 70], 34),
        ([60, 65, 69], 41),
        ([60, 64, 67], 36),
    ];
    let low = clip(&mut s, bass, 0.0, 16.0)?;
    let pads = clip(&mut s, keys, 0.0, 16.0)?;
    for (i, (chord, root)) in chords.iter().enumerate() {
        let at = i as f64 * 4.0;
        for (offset, length, pitch) in [
            (0.0, 0.75, *root),
            (1.5, 0.5, *root),
            (2.0, 0.75, *root + 12),
            (3.0, 0.75, *root + 7),
        ] {
            note(&mut s, low, at + offset, length, pitch, 104)?;
        }
        for &pitch in chord {
            note(&mut s, pads, at, 3.5, pitch, 72)?;
        }
    }
    let melody = clip(&mut s, lead, 8.0, 8.0)?;
    for (at, length, pitch) in [
        (0.0, 0.5, 69),
        (0.5, 0.5, 72),
        (1.0, 1.5, 74),
        (3.0, 0.5, 72),
        (3.5, 0.5, 69),
        (4.0, 2.0, 72),
        (6.5, 0.5, 67),
        (7.0, 1.0, 64),
    ] {
        note(&mut s, melody, at, length, pitch, 88)?;
    }

    for (source, length) in [(beat, 8u32), (low, 16), (pads, 16)] {
        for at in (length..32).step_by(length as usize) {
            run(
                &mut s,
                "clip.duplicate",
                json!({ "clip": source, "at": at }),
            )?;
        }
    }
    run(
        &mut s,
        "clip.duplicate",
        json!({ "clip": melody, "at": 24.0 }),
    )?;

    let audio = shaker(s.project().sample_rate, 108.0, 24);
    s.add_audio("Shaker", audio, Some(texture), crate::params::beats(8.0)?)?;

    let set = |s: &mut Session, track: u64, param: &str, value: f64| {
        run(
            s,
            "instrument.set",
            json!({ "track": track, "param": param, "value": value }),
        )
        .map(drop)
    };
    for (param, value) in [
        ("wave", 0.0),
        ("cutoff_hz", 520.0),
        ("decay_ms", 260.0),
        ("sustain", 45.0),
        ("gain_db", -9.0),
    ] {
        set(&mut s, bass, param, value)?;
    }
    for (param, value) in [
        ("wave", 3.0),
        ("attack_ms", 120.0),
        ("release_ms", 900.0),
        ("cutoff_hz", 2_400.0),
        ("gain_db", -15.0),
    ] {
        set(&mut s, keys, param, value)?;
    }
    for (param, value) in [("wave", 1.0), ("cutoff_hz", 2_100.0), ("gain_db", -18.0)] {
        set(&mut s, lead, param, value)?;
    }

    let device = |s: &mut Session, track: u64, kind: &str| {
        run(s, "device.add", json!({ "track": track, "kind": kind })).map(|v| new_id(&v, "device"))
    };
    let tune = |s: &mut Session, device: u64, param: &str, value: f64| {
        run(
            s,
            "device.set",
            json!({ "device": device, "param": param, "value": value }),
        )
        .map(drop)
    };
    let drum_comp = device(&mut s, drums, "compressor")?;
    tune(&mut s, drum_comp, "threshold_db", -16.0)?;
    let eq = device(&mut s, bass, "eq")?;
    tune(&mut s, eq, "high_db", -4.0)?;
    let delay = device(&mut s, lead, "delay")?;
    tune(&mut s, delay, "time_ms", 416.7)?;
    tune(&mut s, delay, "mix", 22.0)?;
    let verb = device(&mut s, room, "reverb")?;
    tune(&mut s, verb, "mix", 100.0)?;
    tune(&mut s, verb, "decay_s", 2.2)?;
    let master = s.project().master.id;
    let limiter = device(&mut s, master, "limiter")?;
    tune(&mut s, limiter, "input_db", 3.0)?;
    tune(&mut s, limiter, "ceiling_db", -1.0)?;

    for (track, level) in [(drums, -20.0), (keys, -10.0), (lead, -12.0)] {
        run(
            &mut s,
            "send.set",
            json!({ "track": track, "bus": room, "level_db": level }),
        )?;
    }
    for (track, volume, pan) in [
        (drums, -3.0, 0.0),
        (bass, -5.0, 0.0),
        (keys, -6.0, -0.25),
        (lead, -6.0, 0.2),
        (texture, -10.0, 0.0),
        (room, -4.0, 0.0),
    ] {
        run(
            &mut s,
            "track.set",
            json!({ "track": track, "volume_db": volume, "pan": pan }),
        )?;
    }
    for (at, value) in [(0.0, -18.0), (8.0, -6.0)] {
        run(
            &mut s,
            "automation.set",
            json!({ "track": keys, "target": "volume", "at": at, "value": value }),
        )?;
    }
    run(&mut s, "marker.add", json!({ "at": 0, "name": "Intro" }))?;
    run(&mut s, "marker.add", json!({ "at": 8, "name": "Theme" }))?;
    run(
        &mut s,
        "loop.set",
        json!({ "start": 8, "end": 24, "enabled": false }),
    )?;

    // The demo opens as a clean, finished project: nothing to undo or to save.
    s.undo.clear();
    s.redo.clear();
    s.project.name = "Demo".into();
    s.saved = s.revision;
    Ok(s)
}
