// SPDX-License-Identifier: MIT OR Apache-2.0
//! The audio callback must not allocate: an allocation can wait on a lock and break the audio.
//! This counts allocations made by the thread while it processes.
// A counting allocator cannot be written without `unsafe`; nothing else here uses it.
// Helpers outside `#[test]` functions may unwrap too: a failing test should fail loudly.
#![allow(clippy::unwrap_used)]
#![allow(unsafe_code)]

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::{Builder, ramp};
use onda_dsp::EffectKind;
use onda_engine::{Engine, live};
use onda_project::{InstrumentKind, Lane, Point, Send, Target, TrackKind};
use onda_time::PPQ;

struct Counting;

thread_local! {
    static WATCHING: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    if WATCHING.get() {
        COUNT.set(COUNT.get() + 1);
    }
}

// SAFETY: every call is passed to the system allocator unchanged; only a counter is added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's contract is passed through.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        count();
        // SAFETY: `ptr` came from `System` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count();
        // SAFETY: the caller's contract is passed through.
        unsafe { System.realloc(ptr, layout, size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn watched(work: impl FnOnce()) -> usize {
    COUNT.set(0);
    WATCHING.set(true);
    work();
    WATCHING.set(false);
    COUNT.get()
}

/// Every effect, every instrument, a bus, a send and automation.
fn everything() -> Builder {
    let mut b = Builder::default();
    let audio = b.audio(0, vec![ramp(48_000), ramp(48_000)]);
    let bus = b.track(TrackKind::Bus);
    b.get(audio).sends.push(Send {
        target: bus,
        level_db: -6.0,
        pre_fader: false,
    });
    for kind in EffectKind::ALL {
        b.device(audio, kind.id(), &[]);
    }
    let reverb = b.device(bus, "reverb", &[]);
    for kind in InstrumentKind::ALL {
        let track = b.track(TrackKind::Instrument);
        if let Some(i) = &mut b.get(track).instrument {
            i.kind = kind;
        }
        b.notes(track, 0, 2 * PPQ, &[(0, PPQ, 36), (PPQ / 2, PPQ, 60)]);
    }
    let points = |values: [f32; 2]| {
        vec![
            Point {
                at: 0,
                value: values[0],
                hold: false,
                curve: 0.0,
            },
            Point {
                at: PPQ,
                value: values[1],
                hold: false,
                curve: 0.0,
            },
        ]
    };
    b.get(bus).lanes.push(Lane {
        target: Target::Volume,
        points: points([-12.0, 0.0]),
    });
    b.get(bus).lanes.push(Lane {
        target: Target::Param {
            device: reverb,
            param: "size".into(),
        },
        points: points([0.5, 2.0]),
    });
    b
}

#[test]
fn surround_processing_never_allocates() {
    let mut b = everything();
    b.project.layout = onda_project::Layout::Immersive916;
    for track in &mut b.project.tracks {
        track.surround.lfe_db = -6.0;
        track.surround.height = 0.3;
        track.lanes.push(Lane {
            target: Target::Front,
            points: vec![
                Point {
                    at: 0,
                    value: 1.0,
                    hold: false,
                    curve: 0.0,
                },
                Point {
                    at: PPQ,
                    value: -1.0,
                    hold: false,
                    curve: 0.0,
                },
            ],
        });
    }
    b.device(0, "compressor", &[]);
    let mut engine = Engine::new(&b.project, &b.media).unwrap();
    engine.play();
    let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
    let mut out = vec![vec![0.0f32; 512]; 16];
    let allocations = watched(|| {
        for _ in 0..50 {
            engine.process(&mut l, &mut r);
            engine.process_channels(&mut out);
        }
    });
    assert_eq!(allocations, 0);
}

#[test]
fn processing_never_allocates() {
    let b = everything();
    let mut engine = Engine::new(&b.project, &b.media).unwrap();
    engine.set_loop(Some((0, 30_000)));
    engine.play();
    let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
    let allocations = watched(|| {
        for _ in 0..200 {
            engine.process(&mut l, &mut r);
        }
        engine.stop();
        engine.process(&mut l, &mut r);
    });
    assert_eq!(allocations, 0);
}

#[test]
fn the_live_callback_never_allocates_even_while_swapping_projects() {
    let b = everything();
    let (controller, mut processor) = live();
    let (mut l, mut r) = (vec![0.0; 256], vec![0.0; 256]);
    controller.load(Engine::new(&b.project, &b.media).unwrap());
    controller.play();
    assert_eq!(watched(|| processor.process(&mut l, &mut r)), 0);
    for _ in 0..4 {
        controller.load(Engine::new(&b.project, &b.media).unwrap());
        controller.note(2, 60, 100);
        controller.seek(100);
        let allocations = watched(|| {
            for _ in 0..8 {
                processor.process(&mut l, &mut r);
            }
        });
        assert_eq!(allocations, 0);
    }
    assert!(controller.playing());
    assert!(controller.position() > 100);
    controller.collect();
}

#[test]
fn the_counter_sees_an_allocation() {
    let seen = watched(|| drop(std::hint::black_box(vec![1u8; 64])));
    assert!(seen > 0);
}
