// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda's audio engine: compiles a project into a graph of strips and plays it, live or offline.
//!
//! [`Engine::process`] never allocates, locks or does I/O, so it can run on the audio thread; a
//! test fails if it allocates. Positions are whole samples and rendering is deterministic.
#![forbid(unsafe_code)]

mod build;
mod external;
mod instruments;
mod live;
mod render;
mod source;
mod surround;

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use onda_dsp::{Effect, EffectKind, db_to_gain, pan_gains};
use onda_media::AudioData;
use onda_project::{Id, Layout, MAX_OUTPUTS, Surround, slide};
use onda_time::TempoMap;

use crate::surround::{Matrix, Panner, Position};

pub use external::{Description, ExternalParam, Externals, Player};
pub use instruments::{VOICES, instrument_params};
pub use live::{Controller, Processor, live};
pub use render::{RenderOptions, render, render_with};
pub use surround::{Gains, speaker_gains};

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
    /// The loudest channel on each side.
    pub left: f32,
    pub right: f32,
    /// Every channel of the strip, in the order of the format.
    pub channels: [f32; MAX_OUTPUTS],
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
    /// Position, value, hold and bend of each point.
    pub points: Vec<(u64, f32, bool, f32)>,
    /// Slide by ratio, for frequencies and times.
    pub ratio: bool,
}

impl Curve {
    fn value(&self, position: u64) -> Option<f32> {
        let after = self.points.partition_point(|p| p.0 <= position);
        let Some(i) = after.checked_sub(1) else {
            return self.points.first().map(|p| p.1);
        };
        let &(at, value, hold, curve) = self.points.get(i)?;
        match self.points.get(after) {
            Some(&(next, target, ..)) if !hold && next > at => {
                let t = (position - at) as f32 / (next - at) as f32;
                Some(slide(value, target, t, curve, self.ratio))
            }
            _ => Some(value),
        }
    }
}

/// What a slot runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SlotKind {
    Builtin(EffectKind),
    /// A plug-in, by the kind of its device.
    External(String),
}

pub(crate) struct Slot {
    pub device: Id,
    pub kind: SlotKind,
    /// The effect on the front pair, which is all there is on a stereo strip.
    pub effect: Box<dyn Effect>,
    /// One more for every other group of channels of a surround strip.
    pub more: Vec<Box<dyn Effect>>,
    /// The lowest and highest value of each control.
    pub ranges: Vec<(f32, f32)>,
    pub values: Vec<f32>,
    pub curves: Vec<(usize, Curve)>,
}

impl fmt::Debug for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Slot").finish_non_exhaustive()
    }
}

/// How a surround strip's channels are fed to effects, which are stereo: the pairs together, the
/// centre and the LFE each on their own.
pub(crate) fn groups(channels: usize) -> impl Iterator<Item = (usize, usize)> {
    let front = [(0, 1)].into_iter();
    let single = [(2, 2), (3, 3)]
        .into_iter()
        .take(if channels > 2 { 2 } else { 0 });
    let rest = (4..channels.saturating_sub(1))
        .step_by(2)
        .map(|i| (i, i + 1));
    front.chain(single).chain(rest)
}

impl Slot {
    fn set(&mut self, index: usize, value: f32) {
        self.effect.set(index, value);
        for effect in &mut self.more {
            effect.set(index, value);
        }
    }

    pub fn reset(&mut self) {
        self.effect.reset();
        for effect in &mut self.more {
            effect.reset();
        }
    }

    fn run(&mut self, buffers: &mut [[f32; CHUNK]], frames: usize) {
        let channels = buffers.len();
        let effects = core::iter::once(&mut self.effect).chain(&mut self.more);
        for (effect, (a, b)) in effects.zip(groups(channels)) {
            if a == b {
                let Some(only) = buffers.get_mut(a) else {
                    continue;
                };
                let mut copy = *only;
                if let (Some(l), Some(r)) = (only.get_mut(..frames), copy.get_mut(..frames)) {
                    effect.process(l, r);
                }
            } else if let Some((low, high)) = buffers.split_at_mut_checked(b)
                && let Some(l) = low.get_mut(a).and_then(|c| c.get_mut(..frames))
                && let Some(r) = high.first_mut().and_then(|c| c.get_mut(..frames))
            {
                effect.process(l, r);
            }
        }
    }
}

/// A delay line that lines up paths with different latencies.
#[derive(Debug, Default)]
pub(crate) struct Lag {
    buffer: Vec<f32>,
    /// Channels in one frame.
    width: usize,
    at: usize,
}

impl Lag {
    pub fn new(frames: usize, width: usize) -> Self {
        Self {
            buffer: vec![0.0; frames * width],
            width,
            at: 0,
        }
    }

    /// Put `frame` in and take the one from `frames` ago out, in place.
    #[inline]
    fn push(&mut self, frame: &mut [f32]) {
        let start = self.at * self.width;
        let Some(held) = self.buffer.get_mut(start..start + frame.len()) else {
            return;
        };
        held.swap_with_slice(frame);
        self.at += 1;
        if self.at * self.width >= self.buffer.len() {
            self.at = 0;
        }
    }

    fn clear(&mut self) {
        self.buffer.fill(0.0);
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
    pub instrument: Option<source::Source>,
    /// Automated instrument settings, by their index.
    pub instrument_curves: Vec<(usize, Curve)>,
    pub slots: Vec<Slot>,
    pub volume_db: f32,
    pub pan: f32,
    pub place: Surround,
    pub audible: bool,
    pub volume_curve: Option<Curve>,
    pub pan_curve: Option<Curve>,
    /// Front, height, width and LFE level of the surround position.
    pub place_curves: [Option<Curve>; 4],
    /// Set on the tracks of a surround mix.
    pub panner: Option<Panner>,
    pub feeds: Vec<Feed>,
    /// Left and right fader gains at the end of the last chunk.
    pub gain: (f32, f32),
    /// The strip's own sound: two channels for a track, the format's for a bus or the master.
    pub buffers: Vec<[f32; CHUNK]>,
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
        let gain = db_to_gain(volume.min(onda_project::limits::MAX_VOLUME_DB));
        // In a surround mix the panner places the track, and a bus has no position of its own.
        if self.panner.is_some() || self.buffers.len() > 2 {
            return (gain, gain);
        }
        let (l, r) = pan_gains(self.pan_at(position));
        (l * gain, r * gain)
    }

    fn pan_at(&self, position: u64) -> f32 {
        self.pan_curve
            .as_ref()
            .and_then(|c| c.value(position))
            .unwrap_or(self.pan)
    }

    fn position_at(&self, position: u64) -> Position {
        let [front, height, width, lfe_db] = &self.place_curves;
        let value = |curve: &Option<Curve>, set: f32| {
            curve
                .as_ref()
                .and_then(|c| c.value(position))
                .unwrap_or(set)
        };
        Position {
            pan: self.pan_at(position),
            place: Surround {
                front: value(front, self.place.front),
                height: value(height, self.place.height),
                width: value(width, self.place.width),
                lfe_db: value(lfe_db, self.place.lfe_db),
            },
        }
    }

    /// Fill this strip's buffer with its own sound: clips and instrument.
    fn source(&mut self, position: u64, frames: usize, playing: bool) {
        let [left, right, ..] = self.buffers.as_mut_slice() else {
            return;
        };
        let left = left.get_mut(..frames).unwrap_or_default();
        let right = right.get_mut(..frames).unwrap_or_default();
        if playing {
            for clip in &self.clips {
                clip.mix(position, left, right);
            }
        }
        let Some(instrument) = &mut self.instrument else {
            return;
        };
        for (index, curve) in &self.instrument_curves {
            if let Some(value) = curve.value(position) {
                instrument.set(*index, value);
            }
        }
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
                let (Some(&(min, max)), Some(current), Some(value)) = (
                    slot.ranges.get(*index),
                    slot.values.get_mut(*index),
                    curve.value(position),
                ) else {
                    continue;
                };
                let value = value.max(min).min(max);
                if value != *current {
                    *current = value;
                    slot.effect.set(*index, value);
                    for effect in &mut slot.more {
                        effect.set(*index, value);
                    }
                }
            }
            slot.run(&mut self.buffers, frames);
        }
    }

    /// Jump the automation and faders to `position` without ramps.
    fn settle(&mut self, position: u64) {
        self.gain = self.target_gain(position);
        let at = self.position_at(position);
        if let Some(panner) = &mut self.panner {
            panner.current = panner.target(at);
        }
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
    pub(crate) layout: Layout,
    /// Each channel's share in the left and right of a stereo fold-down.
    pub(crate) downmix: Vec<(f32, f32)>,
    /// The chunk just made, one buffer per channel of the format.
    pub(crate) out: Box<[[f32; CHUNK]; MAX_OUTPUTS]>,
    /// Strips in mixing order; the master is last.
    pub(crate) strips: Vec<Strip>,
    pub(crate) position: u64,
    pub(crate) playing: bool,
    pub(crate) loop_region: Option<(u64, u64)>,
    pub(crate) latency: usize,
    /// Devices that are not running, each with why.
    pub(crate) missing: Vec<(Id, String)>,
}

impl Engine {
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// The speaker format of the mix.
    pub fn layout(&self) -> Layout {
        self.layout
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

    /// Devices left out of their chain because their plug-in cannot run, each with why.
    pub fn missing(&self) -> &[(Id, String)] {
        &self.missing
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
                slot.reset();
            }
            for feed in &mut strip.feeds {
                feed.lag.clear();
            }
            if let Some(panner) = &mut strip.panner {
                for filter in &mut panner.filter {
                    filter.reset();
                }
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
            if let (Some(now), Some(then)) = (&mut strip.panner, &mut before.panner)
                && now.layout == then.layout
            {
                // Glide from where it was to where it is set now.
                now.current = then.current;
                now.at = then.at;
                now.filter.swap_with_slice(&mut then.filter);
            }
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
                if let Some(same) = same
                    && same.more.len() == slot.more.len()
                {
                    core::mem::swap(&mut slot.effect, &mut same.effect);
                    for (mine, theirs) in slot.more.iter_mut().zip(&mut same.more) {
                        core::mem::swap(mine, theirs);
                    }
                    for index in 0..slot.values.len() {
                        if let Some(&value) = slot.values.get(index) {
                            slot.set(index, value);
                        }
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
                    if same.lag.buffer.len() == feed.lag.buffer.len()
                        && same.lag.width == feed.lag.width
                    {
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

    /// Produce the next `left.len()` samples in stereo; a surround mix is folded down.
    pub fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let total = left.len().min(right.len());
        let mut done = 0;
        while done < total {
            let frames = self.advance(total - done);
            if let (Some(l), Some(r)) = (
                left.get_mut(done..done + frames),
                right.get_mut(done..done + frames),
            ) {
                if self.layout.is_surround() {
                    l.fill(0.0);
                    r.fill(0.0);
                    for (channel, &(to_left, to_right)) in self.out.iter().zip(&self.downmix) {
                        for ((l, r), &x) in l.iter_mut().zip(r.iter_mut()).zip(channel) {
                            *l += x * to_left;
                            *r += x * to_right;
                        }
                    }
                } else {
                    let [first, second, ..] = &*self.out;
                    l.copy_from_slice(first.get(..frames).unwrap_or(&[]));
                    r.copy_from_slice(second.get(..frames).unwrap_or(&[]));
                }
            }
            done += frames;
        }
    }

    /// Produce the next samples with one buffer for every channel of [`Engine::layout`]. Buffers
    /// beyond the format's channels are filled with silence.
    pub fn process_channels<B: AsMut<[f32]>>(&mut self, out: &mut [B]) {
        let total = out.iter_mut().map(|b| b.as_mut().len()).min().unwrap_or(0);
        let channels = self.layout.channels();
        let mut done = 0;
        while done < total {
            let frames = self.advance(total - done);
            for (i, buffer) in out.iter_mut().enumerate() {
                let Some(to) = buffer.as_mut().get_mut(done..done + frames) else {
                    continue;
                };
                match self.out.get(i).filter(|_| i < channels) {
                    Some(from) => to.copy_from_slice(from.get(..frames).unwrap_or(&[])),
                    None => to.fill(0.0),
                }
            }
            done += frames;
        }
    }

    /// Make the next chunk, at most `limit` samples long, into `self.out`.
    fn advance(&mut self, limit: usize) -> usize {
        let mut frames = limit.min(CHUNK);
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
        if let Some(master) = self.strips.last() {
            for (out, buffer) in self.out.iter_mut().zip(&master.buffers) {
                *out = *buffer;
            }
        }
        if self.click.on
            && self.playing
            && let [left, right, ..] = &mut *self.out
            && let (Some(l), Some(r)) = (left.get_mut(..frames), right.get_mut(..frames))
        {
            self.click.mix(from, self.sample_rate, l, r);
        }
        frames
    }

    fn chunk(&mut self, frames: usize) {
        let (position, playing) = (self.position, self.playing);
        for strip in &mut self.strips {
            for buffer in &mut strip.buffers {
                buffer.fill(0.0);
            }
        }
        let speakers = self.layout.speakers();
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
            let channels = strip.buffers.len().min(MAX_OUTPUTS);
            let mut post = [[0.0f32; CHUNK]; MAX_OUTPUTS];
            for (c, (out, buffer)) in post.iter_mut().zip(&strip.buffers).enumerate() {
                let (from, step) = if c % 2 == 0 {
                    (from.0, step.0)
                } else {
                    (from.1, step.1)
                };
                let mut peak = 0.0f32;
                for (n, (out, &x)) in out.iter_mut().zip(buffer).take(frames).enumerate() {
                    *out = x * (from + step * (n + 1) as f32);
                    peak = peak.max(out.abs());
                }
                if let Some(level) = strip.level.channels.get_mut(c) {
                    *level = level.max(peak);
                }
                let side = if channels > 2 {
                    speakers.get(c).map_or(0.0, |s| s.x)
                } else if c == 0 {
                    -1.0
                } else {
                    1.0
                };
                if side <= 0.0 {
                    strip.level.left = strip.level.left.max(peak);
                }
                if side >= 0.0 {
                    strip.level.right = strip.level.right.max(peak);
                }
            }
            strip.gain = target;

            let at = strip.position_at(position);
            let placing = strip.panner.as_mut().map(|p| (p.current, p.target(at)));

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
                let source = if feed.pre_fader { None } else { Some(&post) };
                for n in 0..frames {
                    let gain = start + step * (n + 1) as f32;
                    let mut frame = [0.0f32; MAX_OUTPUTS];
                    for (c, out) in frame.iter_mut().enumerate().take(channels) {
                        let buffer = match source {
                            Some(post) => post.get(c),
                            None => strip.buffers.get(c),
                        };
                        *out = buffer.and_then(|b| b.get(n)).copied().unwrap_or(0.0) * gain;
                    }
                    let frame = frame.get_mut(..channels).unwrap_or_default();
                    feed.lag.push(frame);
                    match (&placing, frame) {
                        (Some((was, goes)), [left, right]) => {
                            let t = (n + 1) as f32 / frames as f32;
                            place(&mut to.buffers, n, (*left, *right), was, goes, t);
                            // The LFE is a send of the main output, not of the other sends.
                            if feed.main
                                && let Some(panner) = &mut strip.panner
                                && let Some(lfe) = panner.lfe
                                && (was.lfe > 0.0 || goes.lfe > 0.0)
                            {
                                let level = was.lfe + (goes.lfe - was.lfe) * t;
                                let low = panner.low_pass((*left + *right) * 0.5 * level);
                                if let Some(out) =
                                    to.buffers.get_mut(lfe).and_then(|b| b.get_mut(n))
                                {
                                    *out += low;
                                }
                            }
                        }
                        (_, frame) => {
                            for (buffer, &x) in to.buffers.iter_mut().zip(frame.iter()) {
                                if let Some(out) = buffer.get_mut(n) {
                                    *out += x;
                                }
                            }
                        }
                    }
                }
            }
            if let (Some(panner), Some((_, goes))) = (&mut strip.panner, placing) {
                panner.current = goes;
            }
            // The master has no feeds: its buffers are the output, so apply its fader in place.
            if strip.feeds.is_empty() {
                for (buffer, out) in strip.buffers.iter_mut().zip(&post) {
                    *buffer = *out;
                }
            }
        }
    }
}

/// Add one stereo sample into every channel, `t` of the way from one set of gains to the next.
#[inline]
fn place(
    buffers: &mut [[f32; CHUNK]],
    n: usize,
    (left, right): (f32, f32),
    was: &Matrix,
    goes: &Matrix,
    t: f32,
) {
    let gains = was
        .left
        .iter()
        .zip(&goes.left)
        .zip(was.right.iter().zip(&goes.right));
    for (buffer, ((&l0, &l1), (&r0, &r1))) in buffers.iter_mut().zip(gains) {
        if let Some(out) = buffer.get_mut(n) {
            *out += left * (l0 + (l1 - l0) * t) + right * (r0 + (r1 - r0) * t);
        }
    }
}
