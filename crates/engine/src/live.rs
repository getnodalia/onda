// SPDX-License-Identifier: MIT OR Apache-2.0
//! Playing from another thread. The interface holds a [`Controller`], the audio callback a
//! [`Processor`]. The callback never waits: it only takes a lock that is free, and it hands old
//! engines back to be freed on the interface's side.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use onda_project::{Id, Layout, MAX_OUTPUTS};

use crate::{Engine, Level};

/// Strips whose levels are reported.
const METERS: usize = 513;
const QUEUE: usize = 256;

enum Command {
    Load(Engine),
    Play,
    Stop,
    Seek(u64),
    SetLoop(Option<(u64, u64)>),
    Metronome(bool),
    Note { track: Id, pitch: u8, velocity: u8 },
}

#[derive(Default)]
struct Meter {
    id: AtomicU64,
    left: AtomicU32,
    right: AtomicU32,
    channels: [AtomicU32; MAX_OUTPUTS],
}

struct Shared {
    commands: Mutex<VecDeque<Command>>,
    retired: Mutex<Vec<Engine>>,
    position: AtomicU64,
    playing: AtomicBool,
    meters: Vec<Meter>,
}

/// The interface's side.
pub struct Controller {
    shared: Arc<Shared>,
}

/// The audio callback's side.
pub struct Processor {
    shared: Arc<Shared>,
    engine: Option<Engine>,
    /// Old engines waiting to be handed back.
    old: Vec<Engine>,
}

impl std::fmt::Debug for Controller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Controller").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Processor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Processor").finish_non_exhaustive()
    }
}

pub fn live() -> (Controller, Processor) {
    let shared = Arc::new(Shared {
        commands: Mutex::new(VecDeque::with_capacity(QUEUE)),
        retired: Mutex::new(Vec::with_capacity(QUEUE)),
        position: AtomicU64::new(0),
        playing: AtomicBool::new(false),
        meters: (0..METERS).map(|_| Meter::default()).collect(),
    });
    (
        Controller {
            shared: shared.clone(),
        },
        Processor {
            shared,
            engine: None,
            old: Vec::with_capacity(QUEUE),
        },
    )
}

impl Controller {
    fn send(&self, command: Command) {
        let mut queue = self
            .shared
            .commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // A callback that stopped running must not let the queue grow for ever.
        if queue.len() >= QUEUE {
            queue.pop_front();
        }
        queue.push_back(command);
    }

    /// Swap in a newly compiled project; playback carries on from where it is.
    pub fn load(&self, engine: Engine) {
        self.collect();
        self.send(Command::Load(engine));
    }

    /// Free the engines the callback has finished with.
    pub fn collect(&self) {
        let old: Vec<Engine> = {
            let mut retired = self
                .shared
                .retired
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            retired.drain(..).collect()
        };
        drop(old);
    }

    pub fn play(&self) {
        self.send(Command::Play);
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    pub fn seek(&self, position: u64) {
        self.send(Command::Seek(position));
        self.shared.position.store(position, Ordering::Relaxed);
    }

    pub fn set_loop(&self, region: Option<(u64, u64)>) {
        self.send(Command::SetLoop(region));
    }

    pub fn set_metronome(&self, on: bool) {
        self.send(Command::Metronome(on));
    }

    pub fn note(&self, track: Id, pitch: u8, velocity: u8) {
        self.send(Command::Note {
            track,
            pitch,
            velocity,
        });
    }

    pub fn position(&self) -> u64 {
        self.shared.position.load(Ordering::Relaxed)
    }

    pub fn playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    /// The peak of a track since the last read.
    pub fn level(&self, track: Id) -> Level {
        for meter in &self.shared.meters {
            if meter.id.load(Ordering::Relaxed) == track + 1 {
                let read = |v: &AtomicU32| f32::from_bits(v.swap(0, Ordering::Relaxed));
                let mut channels = [0.0; MAX_OUTPUTS];
                for (out, channel) in channels.iter_mut().zip(&meter.channels) {
                    *out = read(channel);
                }
                return Level {
                    left: read(&meter.left),
                    right: read(&meter.right),
                    channels,
                };
            }
        }
        Level::default()
    }
}

impl Processor {
    /// Apply what the interface asked for, if it is not in the middle of asking.
    fn receive(&mut self) {
        let Ok(mut queue) = self.shared.commands.try_lock() else {
            return;
        };
        while let Some(command) = queue.pop_front() {
            match command {
                Command::Load(mut new) => {
                    if let Some(mut old) = self.engine.take() {
                        new.seek(old.position);
                        if old.playing {
                            new.play();
                        }
                        new.inherit(&mut old);
                        // Full only if the interface stopped collecting; then the engine is kept
                        // until it can be handed back.
                        self.old.push(old);
                    } else {
                        new.seek(self.shared.position.load(Ordering::Relaxed));
                    }
                    self.engine = Some(new);
                }
                Command::Play => {
                    if let Some(engine) = &mut self.engine {
                        engine.play();
                    }
                }
                Command::Stop => {
                    if let Some(engine) = &mut self.engine {
                        engine.stop();
                    }
                }
                Command::Seek(to) => {
                    if let Some(engine) = &mut self.engine {
                        engine.seek(to);
                    }
                }
                Command::SetLoop(region) => {
                    if let Some(engine) = &mut self.engine {
                        engine.set_loop(region);
                    }
                }
                Command::Metronome(on) => {
                    if let Some(engine) = &mut self.engine {
                        engine.set_metronome(on);
                    }
                }
                Command::Note {
                    track,
                    pitch,
                    velocity,
                } => {
                    if let Some(engine) = &mut self.engine {
                        engine.note(track, pitch, velocity);
                    }
                }
            }
        }
    }

    fn retire(&mut self) {
        if self.old.is_empty() {
            return;
        }
        if let Ok(mut retired) = self.shared.retired.try_lock() {
            while retired.len() < retired.capacity() {
                let Some(engine) = self.old.pop() else {
                    break;
                };
                retired.push(engine);
            }
        }
    }

    /// Fill a stereo output. Safe to call from the audio callback.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.receive();
        self.retire();
        match &mut self.engine {
            Some(engine) => engine.process(left, right),
            None => {
                left.fill(0.0);
                right.fill(0.0);
            }
        }
        self.report();
    }

    /// The format of what is loaded, after applying what the interface asked for.
    pub fn layout(&mut self) -> Layout {
        self.receive();
        self.engine
            .as_ref()
            .map_or_else(Layout::default, Engine::layout)
    }

    /// Fill one buffer for every channel of the format. Safe to call from the audio callback.
    pub fn process_channels<B: AsMut<[f32]>>(&mut self, out: &mut [B]) {
        self.receive();
        self.retire();
        match &mut self.engine {
            Some(engine) => engine.process_channels(out),
            None => {
                for buffer in out {
                    buffer.as_mut().fill(0.0);
                }
            }
        }
        self.report();
    }

    /// Tell the interface where playback is and how loud each strip was.
    fn report(&mut self) {
        let Some(engine) = &mut self.engine else {
            return;
        };
        self.shared
            .position
            .store(engine.position, Ordering::Relaxed);
        self.shared.playing.store(engine.playing, Ordering::Relaxed);
        for (strip, meter) in engine.strips.iter_mut().zip(&self.shared.meters) {
            let level = core::mem::take(&mut strip.level);
            meter.id.store(strip.id + 1, Ordering::Relaxed);
            // Keep the loudest until the interface reads it.
            meter
                .left
                .fetch_max(level.left.to_bits(), Ordering::Relaxed);
            meter
                .right
                .fetch_max(level.right.to_bits(), Ordering::Relaxed);
            for (out, value) in meter.channels.iter().zip(level.channels) {
                out.fetch_max(value.to_bits(), Ordering::Relaxed);
            }
        }
    }
}
