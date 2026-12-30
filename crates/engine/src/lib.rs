// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda's audio engine: compiles a project into a graph of strips and plays it, live or offline.
//!
//! [`Engine::process`] never allocates, locks or does I/O, so it can run on the audio thread; a
//! test fails if it allocates. Positions are whole samples and rendering is deterministic.
#![forbid(unsafe_code)]

mod build;
mod instruments;
mod live;
mod render;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use onda_dsp::{Effect, EffectKind, ParamInfo, db_to_gain, pan_gains};
use onda_media::AudioData;
use onda_project::Id;
use onda_time::TempoMap;

pub use instruments::{VOICES, instrument_params};
pub use live::{Controller, Processor, live};
pub use render::{RenderOptions, render};

/// Audio files by media id, already at the project's sample rate.
pub type MediaPool = HashMap<Id, Arc<AudioData>>;

/// Automation and faders move once per this many samples.
pub const CHUNK: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineError(pub String);

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for EngineError {}

/// The level of one strip since it was last read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Level {
    pub left: f32,
    pub right: f32,
}

#[derive(Debug)]
pub(crate) struct ClipPlayer {
    pub start: u64,
    pub offset: u64,
    pub frames: u64,
    pub gain: f32,
    pub fade_in: u64,
    pub fade_out: u64,
    pub reverse: bool,
    pub audio: Arc<AudioData>,
}

impl ClipPlayer {
    fn mix(&self, position: u64, left: &mut [f32], right: &mut [f32]) {
        let end = self.start.saturating_add(self.frames);
        let block_end = position.saturating_add(left.len() as u64);
        if position >= end || block_end <= self.start {
            return;
        }
        let (a, b) = (self.audio.channel(0), self.audio.channel(1));
        let first = self.start.saturating_sub(position) as usize;
        for (i, (l, r)) in left
            .iter_mut()
            .zip(right.iter_mut())
            .enumerate()
            .skip(first)
        {
            let into = position + i as u64 - self.start;
            if into >= self.frames {
                break;
            }
            let mut gain = self.gain;
            if into < self.fade_in {
                gain *= into as f32 / self.fade_in as f32;
            }
            let left_to_go = self.frames - into;
            if left_to_go < self.fade_out {
                gain *= left_to_go as f32 / self.fade_out as f32;
            }
            let frame = if self.reverse {
                self.frames - 1 - into
            } else {
                into
            };
            let at = usize::try_from(self.offset.saturating_add(frame)).unwrap_or(usize::MAX);
            *l += a.get(at).copied().unwrap_or(0.0) * gain;
            *r += b.get(at).copied().unwrap_or(0.0) * gain;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NoteEvent {
    pub at: u64,
    /// Zero releases the pitch.
    pub velocity: u8,
    pub pitch: u8,
}

/// An automation lane with its points in samples.
#[derive(Debug)]
pub(crate) struct Curve {
    pub points: Vec<(u64, f32, bool)>,
}

impl Curve {
    fn value(&self, position: u64) -> Option<f32> {
        let after = self.points.partition_point(|p| p.0 <= position);
        let Some(i) = after.checked_sub(1) else {
            return self.points.first().map(|p| p.1);
        };
        let &(at, value, hold) = self.points.get(i)?;
        match self.points.get(after) {
            Some(&(next, target, _)) if !hold && next > at => {
                let t = (position - at) as f32 / (next - at) as f32;
                Some(value + (target - value) * t)
            }
            _ => Some(value),
        }
    }
}

pub(crate) struct Slot {
    pub device: Id,
    pub kind: EffectKind,
    pub effect: Box<dyn Effect>,
    pub info: &'static [ParamInfo],
    pub values: Vec<f32>,
    pub curves: Vec<(usize, Curve)>,
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot").finish_non_exhaustive()
    }
}

/// A delay line that lines up paths with different latencies.
#[derive(Debug, Default)]
pub(crate) struct Lag {
    buffer: Vec<(f32, f32)>,
    at: usize,
}

impl Lag {
    pub fn new(samples: usize) -> Self {
        Self {
            buffer: vec![(0.0, 0.0); samples],
            at: 0,
        }
    }

    #[inline]
    fn push(&mut self, frame: (f32, f32)) -> (f32, f32) {
        let Some(slot) = self.buffer.get_mut(self.at) else {
            return frame;
        };
        let out = core::mem::replace(slot, frame);
        self.at = (self.at + 1) % self.buffer.len();
        out
    }

    fn clear(&mut self) {
        self.buffer.fill((0.0, 0.0));
    }
}

/// A feed from one strip into a later one.
#[derive(Debug)]
pub(crate) struct Feed {
    pub target: usize,
    /// The id of the strip at `target`.
    pub to: Id,
    pub level_db: f32,
    pub curve: Option<Curve>,
    pub pre_fader: bool,
    /// The main output, which goes at unity after the fader.
    pub main: bool,
    pub gain: f32,
    pub lag: Lag,
}

#[derive(Debug)]
pub(crate) struct Strip {
    pub id: Id,
    pub clips: Vec<ClipPlayer>,
    pub events: Vec<NoteEvent>,
    pub next_event: usize,
    pub instrument: Option<instruments::Instrument>,
    pub slots: Vec<Slot>,
    pub volume_db: f32,
    pub pan: f32,
    pub audible: bool,
    pub volume_curve: Option<Curve>,
    pub pan_curve: Option<Curve>,
    pub feeds: Vec<Feed>,
    /// Left and right fader gains at the end of the last chunk.
    pub gain: (f32, f32),
    pub left: [f32; CHUNK],
    pub right: [f32; CHUNK],
    pub level: Level,
}

impl Strip {
    fn target_gain(&mut self, position: u64) -> (f32, f32) {
        if !self.audible {
            return (0.0, 0.0);
        }
        let volume = self
            .volume_curve
            .as_ref()
            .and_then(|c| c.value(position))
            .unwrap_or(self.volume_db);
        let pan = self
            .pan_curve
            .as_ref()
            .and_then(|c| c.value(position))
            .unwrap_or(self.pan);
        let gain = db_to_gain(volume.min(onda_project::limits::MAX_VOLUME_DB));
        let (l, r) = pan_gains(pan);
        (l * gain, r * gain)
    }

    /// Fill this strip's buffer with its own sound: clips and instrument.
    fn source(&mut self, position: u64, frames: usize, playing: bool) {
        let left = self.left.get_mut(..frames).unwrap_or_default();
        let right = self.right.get_mut(..frames).unwrap_or_default();
        if playing {
            for clip in &self.clips {
                clip.mix(position, left, right);
            }
        }
        let Some(instrument) = &mut self.instrument else {
            return;
        };
        let mut done = 0;
        if playing {
            let end = position.saturating_add(frames as u64);
            while let Some(&event) = self.events.get(self.next_event) {
                if event.at >= end {
                    break;
                }
                self.next_event += 1;
                // Render up to the event, so notes start on their sample.
                let at = (event.at.saturating_sub(position) as usize).clamp(done, frames);
                if let (Some(l), Some(r)) = (left.get_mut(done..at), right.get_mut(done..at)) {
                    instrument.render(l, r);
                }
                done = at;
                if event.velocity == 0 {
                    instrument.note_off(event.pitch);
                } else {
                    instrument.note_on(event.pitch, event.velocity, event.at ^ self.id << 40);
                }
            }
        }
        if let (Some(l), Some(r)) = (left.get_mut(done..), right.get_mut(done..)) {
            instrument.render(l, r);
        }
    }

    fn process(&mut self, position: u64, frames: usize) {
        for slot in &mut self.slots {
            for (index, curve) in &slot.curves {
                let (Some(info), Some(current), Some(value)) = (
                    slot.info.get(*index),
                    slot.values.get_mut(*index),
                    curve.value(position),
                ) else {
                    continue;
                };
                let value = info.clamp(value);
                if value != *current {
                    *current = value;
                    slot.effect.set(*index, value);
                }
            }
            if let (Some(l), Some(r)) = (self.left.get_mut(..frames), self.right.get_mut(..frames))
            {
                slot.effect.process(l, r);
            }
        }
    }

    /// Jump the automation and faders to `position` without ramps.
    fn settle(&mut self, position: u64) {
        self.gain = self.target_gain(position);
        for feed in &mut self.feeds {
            let db = feed
                .curve
                .as_ref()
                .and_then(|c| c.value(position))
                .unwrap_or(feed.level_db);
            feed.gain = if feed.main { 1.0 } else { db_to_gain(db) };
        }
    }
}

/// The metronome: where the beats fall, and the click that is sounding.
#[derive(Debug)]
pub(crate) struct Click {
    pub tempo: TempoMap,
    pub on: bool,
    left: u32,
    length: u32,
    phase: f32,
    step: f32,
}

impl Click {
    pub fn new(tempo: TempoMap) -> Self {
        Self {
            tempo,
            on: false,
            left: 0,
            length: 1,
            phase: 0.0,
            step: 0.0,
        }
    }

    /// Add the click to the output, starting a new one on every beat in the range.
    fn mix(&mut self, position: u64, rate: u32, left: &mut [f32], right: &mut [f32]) {
        let beat = self.tempo.signature.ticks_per_beat().max(1);
        let bar = u64::from(self.tempo.signature.beats.max(1));
        let end = position.saturating_add(left.len() as u64);
        let mut n = self.tempo.tick_at(position, rate) / beat;
        let mut next = self.tempo.sample_at(n.saturating_mul(beat), rate);
        // A beat at or just before the first sample has been clicked already.
        let mut guard = 0;
        while next < position && guard < 4 {
            n += 1;
            next = self.tempo.sample_at(n.saturating_mul(beat), rate);
            guard += 1;
        }
        for (i, (l, r)) in left.iter_mut().zip(right.iter_mut()).enumerate() {
            let at = position.saturating_add(i as u64);
            if at == next && at < end {
                let hz = if n.is_multiple_of(bar) {
                    1_760.0
                } else {
                    1_175.0
                };
                self.length = (rate / 25).max(1);
                self.left = self.length;
                self.phase = 0.0;
                self.step = core::f32::consts::TAU * hz / rate.max(1) as f32;
                n += 1;
                next = self.tempo.sample_at(n.saturating_mul(beat), rate);
            }
            if self.left > 0 {
                let fade = self.left as f32 / self.length as f32;
                let sample = self.phase.sin() * fade * fade * 0.4;
                self.phase += self.step;
                self.left -= 1;
                *l += sample;
                *r += sample;
            }
        }
    }
}

/// A compiled project, ready to play.
#[derive(Debug)]
pub struct Engine {
    pub(crate) click: Click,
    pub(crate) sample_rate: u32,
    /// Strips in mixing order; the master is last.
    pub(crate) strips: Vec<Strip>,
    pub(crate) position: u64,
    pub(crate) playing: bool,
    pub(crate) loop_region: Option<(u64, u64)>,
    pub(crate) latency: usize,
}

impl Engine {
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Samples by which the output is behind the timeline.
    pub fn latency(&self) -> usize {
        self.latency
    }

    pub fn position(&self) -> u64 {
        self.position
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    /// Click on every beat while playing. It is never part of a render unless turned on.
    pub fn set_metronome(&mut self, on: bool) {
        self.click.on = on;
    }

    pub fn play(&mut self) {
        self.playing = true;
    }

    pub fn stop(&mut self) {
        self.playing = false;
        for strip in &mut self.strips {
            if let Some(instrument) = &mut strip.instrument {
                instrument.release_all();
            }
        }
    }

    /// Stop every sound at once, including echoes and reverb tails.
    pub fn reset(&mut self) {
        for strip in &mut self.strips {
            if let Some(instrument) = &mut strip.instrument {
                instrument.silence();
            }
            for slot in &mut strip.slots {
                slot.effect.reset();
            }
            for feed in &mut strip.feeds {
                feed.lag.clear();
            }
            strip.level = Level::default();
        }
    }

    pub fn seek(&mut self, position: u64) {
        self.position = position.min(u64::MAX / 2);
        let position = self.position;
        for strip in &mut self.strips {
            strip.next_event = strip.events.partition_point(|e| e.at < position);
            if let Some(instrument) = &mut strip.instrument {
                instrument.release_all();
            }
            strip.settle(position);
        }
    }

    pub fn set_loop(&mut self, region: Option<(u64, u64)>) {
        self.loop_region = region.filter(|(start, end)| end > start);
    }

    /// Take over what `old` was still sounding (echoes, reverb tails, held notes and where the
    /// faders were), so an edit while playing is not heard as a restart. Nothing is allocated:
    /// state is swapped, and `old` is only good to be dropped afterwards.
    pub(crate) fn inherit(&mut self, old: &mut Engine) {
        self.click.on = old.click.on;
        if old.sample_rate != self.sample_rate {
            return;
        }
        for strip in &mut self.strips {
            let Some(before) = old.strips.iter_mut().find(|s| s.id == strip.id) else {
                continue;
            };
            strip.gain = before.gain;
            if let (Some(now), Some(then)) = (&mut strip.instrument, &mut before.instrument)
                && now.adopt(then)
                && strip.events != before.events
            {
                // A sounding note may have lost its end.
                now.release_all();
            }
            for slot in &mut strip.slots {
                let same = before
                    .slots
                    .iter_mut()
                    .find(|s| s.device == slot.device && s.kind == slot.kind);
                if let Some(same) = same {
                    core::mem::swap(&mut slot.effect, &mut same.effect);
                    for (index, value) in slot.values.iter().enumerate() {
                        slot.effect.set(index, *value);
                    }
                }
            }
            for feed in &mut strip.feeds {
                let same = before
                    .feeds
                    .iter_mut()
                    .find(|f| f.to == feed.to && f.main == feed.main);
                if let Some(same) = same {
                    feed.gain = same.gain;
                    if same.lag.buffer.len() == feed.lag.buffer.len() {
                        core::mem::swap(&mut feed.lag, &mut same.lag);
                    }
                }
            }
        }
    }

    /// Play or silence a note on a track's instrument, for auditioning.
    pub fn note(&mut self, track: Id, pitch: u8, velocity: u8) {
        if let Some(strip) = self.strips.iter_mut().find(|s| s.id == track)
            && let Some(instrument) = &mut strip.instrument
        {
            if velocity == 0 {
                instrument.note_off(pitch);
            } else {
                instrument.note_on(pitch, velocity, u64::from(pitch));
            }
        }
    }

    /// Each strip's track id and peak level since the last call.
    pub fn take_levels(&mut self) -> impl Iterator<Item = (Id, Level)> + '_ {
        self.strips
            .iter_mut()
            .map(|s| (s.id, core::mem::take(&mut s.level)))
    }

    /// Produce the next `left.len()` samples.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let total = left.len().min(right.len());
        let mut done = 0;
        while done < total {
            let mut frames = (total - done).min(CHUNK);
            let from = self.position;
            if self.playing
                && let Some((start, end)) = self.loop_region
                && self.position < end
            {
                frames = frames.min(usize::try_from(end - self.position).unwrap_or(CHUNK));
                self.chunk(frames);
                self.position += frames as u64;
                if self.position >= end {
                    self.seek(start);
                }
            } else {
                self.chunk(frames);
                if self.playing {
                    self.position = self.position.saturating_add(frames as u64);
                }
            }
            if let (Some(master), Some(l), Some(r)) = (
                self.strips.last(),
                left.get_mut(done..done + frames),
                right.get_mut(done..done + frames),
            ) {
                l.copy_from_slice(master.left.get(..frames).unwrap_or(&[]));
                r.copy_from_slice(master.right.get(..frames).unwrap_or(&[]));
            }
            if self.click.on
                && self.playing
                && let (Some(l), Some(r)) = (
                    left.get_mut(done..done + frames),
                    right.get_mut(done..done + frames),
                )
            {
                self.click.mix(from, self.sample_rate, l, r);
            }
            done += frames;
        }
    }

    fn chunk(&mut self, frames: usize) {
        let (position, playing) = (self.position, self.playing);
        for strip in &mut self.strips {
            strip.left.fill(0.0);
            strip.right.fill(0.0);
        }
        for i in 0..self.strips.len() {
            // Strips only feed later ones, so the borrow splits cleanly.
            let (done, later) = self.strips.split_at_mut(i + 1);
            let Some(strip) = done.last_mut() else {
                continue;
            };
            strip.source(position, frames, playing);
            strip.process(position, frames);

            let target = strip.target_gain(position);
            let from = strip.gain;
            let step = (
                (target.0 - from.0) / frames as f32,
                (target.1 - from.1) / frames as f32,
            );
            let mut post = [(0.0f32, 0.0f32); CHUNK];
            let mut level = strip.level;
            for (n, (out, (&l, &r))) in post
                .iter_mut()
                .zip(strip.left.iter().zip(&strip.right))
                .take(frames)
                .enumerate()
            {
                let k = (n + 1) as f32;
                *out = (l * (from.0 + step.0 * k), r * (from.1 + step.1 * k));
                level.left = level.left.max(out.0.abs());
                level.right = level.right.max(out.1.abs());
            }
            strip.level = level;
            strip.gain = target;

            for feed in &mut strip.feeds {
                let goal = if !strip.audible {
                    0.0
                } else if feed.main {
                    1.0
                } else {
                    let db = feed
                        .curve
                        .as_ref()
                        .and_then(|c| c.value(position))
                        .unwrap_or(feed.level_db);
                    db_to_gain(db.min(onda_project::limits::MAX_VOLUME_DB))
                };
                let start = feed.gain;
                let step = (goal - start) / frames as f32;
                feed.gain = goal;
                let Some(to) = feed
                    .target
                    .checked_sub(i + 1)
                    .and_then(|t| later.get_mut(t))
                else {
                    continue;
                };
                for n in 0..frames {
                    let gain = start + step * (n + 1) as f32;
                    let frame = if feed.pre_fader {
                        (
                            strip.left.get(n).copied().unwrap_or(0.0),
                            strip.right.get(n).copied().unwrap_or(0.0),
                        )
                    } else {
                        post.get(n).copied().unwrap_or_default()
                    };
                    let (l, r) = feed.lag.push((frame.0 * gain, frame.1 * gain));
                    if let (Some(a), Some(b)) = (to.left.get_mut(n), to.right.get_mut(n)) {
                        *a += l;
                        *b += r;
                    }
                }
            }
            // The master has no feeds: its buffer is the output, so apply its fader in place.
            if strip.feeds.is_empty() {
                for ((l, r), out) in strip.left.iter_mut().zip(&mut strip.right).zip(post) {
                    *l = out.0;
                    *r = out.1;
                }
            }
        }
    }
}
