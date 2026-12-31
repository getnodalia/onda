// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the engine must get right: exact samples, exact timing, the same result every time.

// Helpers outside `#[test]` functions may unwrap too: a failing test should fail loudly.
#![allow(clippy::unwrap_used)]

mod common;

use common::{Builder, ramp};
use onda_dsp::EffectKind;
use onda_engine::{Engine, MediaPool, RenderOptions, live, render};
use onda_project::{
    Device, Instrument, InstrumentKind, Lane, Layout, Output, Point, Project, Send, Target, Track,
    TrackKind,
};
use onda_time::PPQ;

fn mix(builder: &Builder) -> Vec<f32> {
    render(&builder.project, &builder.media, RenderOptions::default())
        .unwrap()
        .channels
        .remove(0)
}

#[test]
fn an_untouched_clip_renders_bit_for_bit() {
    let mut b = Builder::default();
    let source = ramp(10_000);
    b.audio(PPQ, vec![source.clone()]);
    let out = mix(&b);
    // One beat at 120 BPM and 48 kHz.
    let start = 24_000;
    assert!(out[..start].iter().all(|&x| x == 0.0));
    assert_eq!(&out[start..start + source.len()], source.as_slice());
    assert!(out[start + source.len()..].iter().all(|&x| x == 0.0));
}

#[test]
fn faders_mute_and_solo_shape_the_mix() {
    let mut b = Builder::default();
    let a = b.audio(0, vec![vec![0.5; 1_000]]);
    let c = b.audio(0, vec![vec![0.25; 1_000]]);
    assert_eq!(mix(&b)[500], 0.75);
    b.get(a).volume_db = -6.020_6;
    assert!((mix(&b)[500] - 0.5).abs() < 1e-5);
    b.get(a).mute = true;
    assert_eq!(mix(&b)[500], 0.25);
    b.get(a).mute = false;
    b.get(a).volume_db = 0.0;
    b.get(c).solo = true;
    assert_eq!(mix(&b)[500], 0.25);
}

#[test]
fn buses_and_sends_carry_their_tracks_and_solo_keeps_them() {
    let mut b = Builder::default();
    let a = b.audio(0, vec![vec![0.5; 1_000]]);
    let other = b.audio(0, vec![vec![0.125; 1_000]]);
    let bus = b.track(TrackKind::Bus);
    let fx = b.track(TrackKind::Bus);
    b.get(a).output = Output::Bus(bus);
    b.get(a).sends.push(Send {
        target: fx,
        level_db: 0.0,
        pre_fader: false,
    });
    b.get(bus).volume_db = -6.020_6;
    assert!((mix(&b)[500] - (0.25 + 0.5 + 0.125)).abs() < 1e-5);
    b.get(a).solo = true;
    assert!((mix(&b)[500] - 0.75).abs() < 1e-5);
    b.get(a).solo = false;
    b.get(other).solo = true;
    assert_eq!(mix(&b)[500], 0.125);
}

#[test]
fn pre_fader_sends_ignore_the_fader() {
    let mut b = Builder::default();
    let a = b.audio(0, vec![vec![0.5; 1_000]]);
    let fx = b.track(TrackKind::Bus);
    b.get(a).volume_db = -96.0;
    b.get(a).sends.push(Send {
        target: fx,
        level_db: 0.0,
        pre_fader: true,
    });
    assert_eq!(mix(&b)[500], 0.5);
}

#[test]
fn notes_start_on_their_sample_and_render_the_same_every_time() {
    let mut b = Builder::default();
    let synth = b.track(TrackKind::Instrument);
    let drums = b.track(TrackKind::Instrument);
    if let Some(i) = &mut b.get(drums).instrument {
        i.kind = InstrumentKind::Drums;
    }
    b.notes(synth, PPQ / 2, PPQ, &[(0, PPQ / 2, 69)]);
    b.notes(drums, PPQ, PPQ, &[(0, PPQ / 4, 36), (PPQ / 2, 100, 38)]);
    b.device(synth, "reverb", &[]);
    let first = render(&b.project, &b.media, RenderOptions::default()).unwrap();
    let again = render(&b.project, &b.media, RenderOptions::default()).unwrap();
    assert_eq!(first, again);
    let out = &first.channels[0];
    assert!(out[..12_000].iter().all(|&x| x == 0.0));
    assert!(out[12_001..12_200].iter().any(|&x| x != 0.0));
    assert!(out.iter().all(|x| x.is_finite()));
}

#[test]
fn chunk_size_does_not_change_the_result() {
    let mut b = Builder::default();
    b.audio(0, vec![ramp(20_000)]);
    let synth = b.track(TrackKind::Instrument);
    b.notes(synth, 0, PPQ, &[(100, 3_000, 60), (5_000, 2_000, 64)]);
    let whole = mix(&b);
    for size in [1, 64, 97, 1_024] {
        let mut engine = Engine::new(&b.project, &b.media).unwrap();
        engine.play();
        let mut left = vec![0.0; whole.len()];
        let mut right = vec![0.0; whole.len()];
        for (l, r) in left.chunks_mut(size).zip(right.chunks_mut(size)) {
            engine.process(l, r);
        }
        // Blocks only move where automation is sampled; without any, they are identical.
        if size % 64 == 0 {
            assert_eq!(left, whole, "{size}");
        } else {
            let worst = left
                .iter()
                .zip(&whole)
                .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
            assert!(worst < 1e-3, "{size}: {worst}");
        }
    }
}

#[test]
fn latency_is_compensated_between_tracks_and_trimmed_from_renders() {
    let mut b = Builder::default();
    let mut click = vec![0.0; 2_000];
    click[1_000] = 0.25;
    let limited = b.audio(0, vec![click.clone()]);
    b.audio(0, vec![click]);
    b.device(limited, "limiter", &[("ceiling_db", 0.0)]);
    let engine = Engine::new(&b.project, &b.media).unwrap();
    assert!(engine.latency() > 0);
    let out = mix(&b);
    assert_eq!(out[1_000], 0.5);
    assert_eq!(out.iter().filter(|&&x| x != 0.0).count(), 1);
}

#[test]
fn automation_moves_the_fader() {
    let mut b = Builder::default();
    let a = b.audio(0, vec![vec![0.5; 48_000]]);
    b.get(a).lanes.push(Lane {
        target: Target::Volume,
        points: vec![
            Point {
                at: 0,
                value: -96.0,
                hold: true,
                curve: 0.0,
            },
            Point {
                at: PPQ,
                value: -6.020_6,
                hold: true,
                curve: 0.0,
            },
        ],
    });
    let out = mix(&b);
    assert_eq!(out[10_000], 0.0);
    assert!((out[30_000] - 0.25).abs() < 1e-5);
}

#[test]
fn the_loop_repeats_the_region_while_playing() {
    let mut b = Builder::default();
    let mut source = vec![0.0; 4_000];
    source[100] = 0.5;
    b.audio(0, vec![source]);
    let mut engine = Engine::new(&b.project, &b.media).unwrap();
    engine.set_loop(Some((0, 1_000)));
    engine.play();
    let (mut l, mut r) = (vec![0.0; 3_500], vec![0.0; 3_500]);
    engine.process(&mut l, &mut r);
    let hits: Vec<usize> = (0..l.len()).filter(|&i| l[i] != 0.0).collect();
    assert_eq!(hits, [100, 1_100, 2_100, 3_100]);
    assert_eq!(engine.position(), 500);
}

#[test]
fn a_broken_project_does_not_compile() {
    let mut b = Builder::default();
    let a = b.audio(0, vec![vec![0.5; 100]]);
    b.media.clear();
    assert!(Engine::new(&b.project, &b.media).is_err());
    b.get(a).clips.clear();
    b.device(a, "no such effect", &[]);
    assert!(Engine::new(&b.project, &b.media).is_err());
}

#[test]
fn reloading_the_project_keeps_what_was_sounding() {
    let mut project = Project::new("tail", 48_000);
    let id = project.allocate_id();
    let reverb = project.allocate_id();
    let mut track = Track::new(id, "Keys", TrackKind::Instrument, [0, 0, 0]);
    track.instrument = Some(Instrument {
        kind: InstrumentKind::Synth,
        params: Default::default(),
        media: None,
        plugin: None,
    });
    track.inserts.push(Device {
        id: reverb,
        kind: EffectKind::Reverb.id().into(),
        enabled: true,
        params: Default::default(),
    });
    project.tracks.push(track);
    let media = MediaPool::new();
    let (controller, mut processor) = live();
    controller.load(Engine::new(&project, &media).unwrap());
    let mut left = [0.0f32; 512];
    let mut right = [0.0f32; 512];
    controller.note(id, 60, 100);
    for _ in 0..40 {
        processor.process(&mut left, &mut right);
    }
    // Let the key go: what is left is the release and the reverb tail.
    controller.note(id, 60, 0);
    for _ in 0..40 {
        processor.process(&mut left, &mut right);
    }
    let before = left.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(before > 1e-4, "no tail to keep: {before}");
    controller.load(Engine::new(&project, &media).unwrap());
    processor.process(&mut left, &mut right);
    let after = left.iter().fold(0.0f32, |m, x| m.max(x.abs()));
    assert!(
        after > before * 0.5,
        "the tail was cut: {before} then {after}"
    );
}

fn instrument(b: &mut Builder, kind: InstrumentKind, params: &[(&str, f32)]) -> u64 {
    let track = b.track(TrackKind::Instrument);
    if let Some(i) = &mut b.get(track).instrument {
        i.kind = kind;
        i.params = params.iter().map(|&(k, v)| (k.into(), v)).collect();
    }
    b.notes(track, 0, PPQ, &[(0, PPQ / 2, 57)]);
    track
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0, |m, x| m.max(x.abs()))
}

#[test]
fn every_instrument_sounds_and_stays_finite_at_its_extremes() {
    for kind in InstrumentKind::ALL {
        for value in [-1e30f32, 0.0, 1e30] {
            let mut b = Builder::default();
            let params: Vec<(&str, f32)> = onda_engine::instrument_params(kind)
                .iter()
                .filter(|p| p.id != "gain_db")
                .map(|p| (p.id, value))
                .collect();
            instrument(&mut b, kind, &params);
            assert!(mix(&b).iter().all(|x| x.is_finite()), "{kind:?} {value}");
        }
        if kind != InstrumentKind::Sampler {
            let mut b = Builder::default();
            instrument(&mut b, kind, &[]);
            assert!(peak(&mix(&b)) > 0.001, "{kind:?} is silent");
        }
    }
}

#[test]
fn unison_and_fm_change_the_sound_and_render_the_same_every_time() {
    let sound = |kind, params: &[(&str, f32)]| {
        let mut b = Builder::default();
        instrument(&mut b, kind, params);
        mix(&b)
    };
    let plain = sound(InstrumentKind::Synth, &[]);
    let wide = sound(InstrumentKind::Synth, &[("unison", 7.0), ("sub", 50.0)]);
    assert_ne!(plain, wide);
    assert_eq!(
        wide,
        sound(InstrumentKind::Synth, &[("unison", 7.0), ("sub", 50.0)])
    );
    let dull = sound(InstrumentKind::Fm, &[("index", 0.0)]);
    let bright = sound(InstrumentKind::Fm, &[("index", 8.0)]);
    assert_ne!(dull, bright);
}

#[test]
fn the_metronome_clicks_on_beats_only_while_playing() {
    let b = Builder::default();
    let mut engine = Engine::new(&b.project, &b.media).unwrap();
    let (mut l, mut r) = (vec![0.0; 48_000], vec![0.0; 48_000]);
    engine.set_metronome(true);
    engine.process(&mut l, &mut r);
    assert_eq!(peak(&l), 0.0);
    engine.play();
    engine.process(&mut l, &mut r);
    // 120 BPM: a beat every 24 000 samples, silent between them.
    assert!(peak(&l[..2_000]) > 0.05);
    assert_eq!(peak(&l[4_000..23_000]), 0.0);
    assert!(peak(&l[24_000..26_000]) > 0.05);
    engine.set_metronome(false);
    engine.process(&mut l, &mut r);
    assert_eq!(peak(&l), 0.0);
}

#[test]
fn renders_have_no_metronome() {
    let mut b = Builder::default();
    b.audio(0, vec![vec![0.0; 48_000]]);
    assert_eq!(peak(&mix(&b)), 0.0);
}

/// Every channel of the mix, in the project's format.
fn all(builder: &Builder) -> Vec<Vec<f32>> {
    render(&builder.project, &builder.media, RenderOptions::default())
        .unwrap()
        .channels
}

/// The names of the speakers that sound at `frame`.
fn sounding(layout: Layout, channels: &[Vec<f32>], frame: usize) -> Vec<&'static str> {
    layout
        .speakers()
        .iter()
        .zip(channels)
        .filter(|(_, c)| c.get(frame).is_some_and(|x| x.abs() > 1e-6))
        .map(|(s, _)| s.name)
        .collect()
}

#[test]
fn a_stereo_track_in_surround_keeps_to_the_front_pair() {
    let mut b = Builder::default();
    b.audio(0, vec![vec![0.5; 1_000], vec![0.25; 1_000]]);
    b.project.layout = Layout::Immersive916;
    let out = all(&b);
    assert_eq!(out.len(), 16);
    assert_eq!(sounding(b.project.layout, &out, 500), ["L", "R"]);
    assert!((out[0][500] - 0.5).abs() < 1e-6 && (out[1][500] - 0.25).abs() < 1e-6);
}

#[test]
fn the_surround_position_places_a_track_among_the_speakers() {
    let mut b = Builder::default();
    let t = b.audio(0, vec![vec![0.5; 1_000]]);
    b.project.layout = Layout::Immersive714;
    let place = |b: &mut Builder, pan, front, height, width| {
        let track = b.get(t);
        track.pan = pan;
        track.surround.front = front;
        track.surround.height = height;
        track.surround.width = width;
        sounding(b.project.layout, &all(b), 500)
    };
    assert_eq!(place(&mut b, -1.0, -1.0, 0.0, 0.0), ["Lrs"]);
    assert_eq!(place(&mut b, 1.0, 0.0, 0.0, 0.0), ["Rss"]);
    assert_eq!(place(&mut b, 0.0, 1.0, 0.0, 0.0), ["C"]);
    assert_eq!(place(&mut b, -1.0, -1.0, 1.0, 0.0), ["Ltr"]);
    assert_eq!(place(&mut b, 0.0, -1.0, 0.0, 1.0), ["Lrs", "Rrs"]);
    // A stereo project ignores where the track was in surround.
    b.project.layout = Layout::Stereo;
    let out = all(&b);
    assert_eq!((out[0][500], out[1][500]), (0.5, 0.5));
}

#[test]
fn the_lfe_send_is_low_passed_and_the_downmix_leaves_it_out() {
    let mut b = Builder::default();
    let low: Vec<f32> = (0..48_000)
        .map(|i| (i as f32 * 40.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
        .collect();
    let high: Vec<f32> = (0..48_000)
        .map(|i| (i as f32 * 4_000.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5)
        .collect();
    let peak = |c: &[f32]| c[24_000..40_000].iter().fold(0.0f32, |m, x| m.max(x.abs()));
    b.project.layout = Layout::Surround51;
    let t = b.audio(0, vec![low]);
    b.get(t).surround.lfe_db = 0.0;
    let out = all(&b);
    assert!((peak(&out[3]) - 0.5).abs() < 0.02, "{}", peak(&out[3]));
    let folded = render(
        &b.project,
        &b.media,
        RenderOptions {
            downmix: true,
            ..RenderOptions::default()
        },
    )
    .unwrap();
    assert_eq!(folded.channels.len(), 2);
    assert!((peak(&folded.channels[0]) - 0.5).abs() < 1e-3);

    let mut b = Builder::default();
    b.project.layout = Layout::Surround51;
    let t = b.audio(0, vec![high]);
    b.get(t).surround.lfe_db = 0.0;
    assert!(peak(&all(&b)[3]) < 0.001);
}

#[test]
fn surround_buses_and_the_master_keep_every_channel() {
    let mut b = Builder::default();
    let t = b.audio(0, vec![vec![0.5; 2_000]]);
    let bus = b.track(TrackKind::Bus);
    b.project.layout = Layout::Immersive512;
    b.get(t).output = Output::Bus(bus);
    b.get(t).pan = 1.0;
    b.get(t).surround.width = 0.0;
    b.get(t).surround.front = -1.0;
    b.get(bus).volume_db = -6.020_6;
    b.device(bus, "utility", &[]);
    b.device(0, "utility", &[]);
    let out = all(&b);
    assert_eq!(sounding(b.project.layout, &out, 1_000), ["Rs"]);
    // Both sides of the mono clip meet in one speaker at the same power, then the bus takes 6 dB.
    let expected = 0.5 * std::f32::consts::SQRT_2 * 0.5;
    assert!((out[5][1_000] - expected).abs() < 1e-4, "{}", out[5][1_000]);
}

#[test]
fn automation_moves_a_track_from_front_to_back() {
    let mut b = Builder::default();
    let t = b.audio(0, vec![vec![0.5; 60_000]]);
    b.project.layout = Layout::Surround71;
    b.get(t).surround.width = 0.0;
    b.get(t).lanes.push(Lane {
        target: Target::Front,
        points: vec![
            Point {
                at: 0,
                value: 1.0,
                hold: false,
                curve: 0.0,
            },
            Point {
                at: 2 * PPQ,
                value: -1.0,
                hold: false,
                curve: 0.0,
            },
        ],
    });
    let out = all(&b);
    // At 120 BPM two beats are one second.
    assert_eq!(sounding(b.project.layout, &out, 0), ["C"]);
    assert_eq!(sounding(b.project.layout, &out, 50_000), ["Lrs", "Rrs"]);
}

#[test]
fn a_curved_slide_bends_between_its_points() {
    let run = |curve| {
        let mut b = Builder::default();
        let a = b.audio(0, vec![vec![0.5; 48_000]]);
        let point = |at, value| Point {
            at,
            value,
            hold: false,
            curve,
        };
        b.get(a).lanes.push(Lane {
            target: Target::Volume,
            points: vec![point(0, -40.0), point(PPQ * 2, 0.0)],
        });
        mix(&b)
    };
    // Halfway through the slide: slow at first stays lower, quick at first is already higher.
    let at = |out: &[f32]| out.get(24_000).copied().unwrap_or(0.0);
    let (slow, straight, quick) = (at(&run(1.0)), at(&run(0.0)), at(&run(-1.0)));
    assert!(
        slow < straight && straight < quick,
        "{slow} {straight} {quick}"
    );
    assert!((straight - 0.05).abs() < 1e-3, "{straight}");
}

#[test]
fn instrument_settings_follow_their_lane() {
    let run = |automated| {
        let mut b = Builder::default();
        let t = instrument(&mut b, InstrumentKind::Synth, &[("cutoff_hz", 18_000.0)]);
        if automated {
            b.get(t).lanes.push(Lane {
                target: Target::Instrument("cutoff_hz".into()),
                points: vec![Point {
                    at: 0,
                    value: 80.0,
                    hold: true,
                    curve: 0.0,
                }],
            });
        }
        mix(&b)
    };
    let (open, closed) = (run(false), run(true));
    assert!(peak(&closed) > 0.0 && peak(&closed) < peak(&open));
}
