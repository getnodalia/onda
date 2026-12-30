// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the widgets draw from and write to. They never change the project themselves: they queue
//! [`Action`]s that the window applies through the session's commands.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use nodui_kit_core::reactive::Signal;
use onda_media::AudioData;
use onda_project::{Id, Project};
use onda_time::{PPQ, Tick};
use serde_json::Value;

use crate::i18n::Lang;
use crate::theme::Colors;

/// Samples per waveform bucket.
pub(crate) const BUCKET: usize = 128;

/// The lowest and highest sample of each bucket, over all channels.
#[derive(Debug, Default)]
pub(crate) struct Peaks(pub Vec<(f32, f32)>);

impl Peaks {
    pub fn new(audio: &AudioData) -> Self {
        let frames = audio.frames();
        let mut out = vec![(0.0f32, 0.0f32); frames.div_ceil(BUCKET)];
        for channel in &audio.channels {
            for (slot, chunk) in out.iter_mut().zip(channel.chunks(BUCKET)) {
                for &x in chunk {
                    slot.0 = slot.0.min(x);
                    slot.1 = slot.1.max(x);
                }
            }
        }
        Self(out)
    }

    /// The range between two frames.
    pub fn range(&self, from: u64, to: u64) -> (f32, f32) {
        let a = usize::try_from(from).unwrap_or(usize::MAX) / BUCKET;
        let b = usize::try_from(to).unwrap_or(usize::MAX).div_ceil(BUCKET);
        let b = b.max(a.saturating_add(1)).min(self.0.len());
        self.0
            .get(a..b)
            .unwrap_or_default()
            .iter()
            .fold((0.0, 0.0), |m, p| (m.0.min(p.0), m.1.max(p.1)))
    }
}

#[derive(Debug)]
pub(crate) enum Action {
    Run(&'static str, Value),
    /// The edits until [`Action::EndGesture`] are one undo step.
    BeginGesture,
    EndGesture,
    Select {
        track: Option<Id>,
        clip: Option<Id>,
    },
    Seek(Tick),
    OpenRoll(Id),
    Audition {
        track: Id,
        pitch: u8,
        velocity: u8,
    },
}

#[derive(Debug)]
pub(crate) struct Model {
    pub project: Project,
    pub peaks: HashMap<Id, Rc<Peaks>>,
    pub colors: Colors,
    pub lang: Lang,
    pub track: Option<Id>,
    pub clip: Option<Id>,
    /// The clip open in the piano roll.
    pub roll: Option<Id>,
    /// The note selected in the piano roll, by start and pitch.
    pub note: Option<(Tick, u8)>,
    /// Arrangement: points per beat and the beat at the left edge.
    pub zoom: f32,
    pub scroll_x: f64,
    pub scroll_y: f32,
    pub roll_zoom: f32,
    pub roll_x: f64,
    pub roll_y: f32,
    pub mixer_x: f32,
}

#[derive(Clone)]
pub(crate) struct Shared {
    pub model: Rc<RefCell<Model>>,
    /// Bumped whenever the model changes, so widgets that read it draw again.
    pub version: Signal<u64>,
    /// The playhead, in beats.
    pub playhead: Signal<f64>,
    /// Peak levels of the tracks and the master, left and right.
    pub levels: Signal<Rc<Vec<(Id, f32, f32)>>>,
    pub actions: Rc<RefCell<Vec<Action>>>,
}

impl Shared {
    pub fn new(model: Model) -> Self {
        Self {
            model: Rc::new(RefCell::new(model)),
            version: Signal::new(0),
            playhead: Signal::new(0.0),
            levels: Signal::new(Rc::new(Vec::new())),
            actions: Rc::default(),
        }
    }

    pub fn changed(&self) {
        self.version.update(|v| *v += 1);
    }

    pub fn push(&self, action: Action) {
        self.actions.borrow_mut().push(action);
    }

    pub fn run(&self, id: &'static str, params: Value) {
        self.push(Action::Run(id, params));
    }
}

pub(crate) fn beats(tick: Tick) -> f64 {
    tick as f64 / PPQ as f64
}

/// The grid that suits a zoom, in beats.
pub(crate) fn grid(zoom: f32, bar: f64) -> f64 {
    if zoom >= 90.0 {
        0.25
    } else if zoom >= 45.0 {
        0.5
    } else if zoom >= 18.0 {
        1.0
    } else {
        bar.max(1.0)
    }
}

pub(crate) fn snap(beat: f64, grid: f64) -> f64 {
    ((beat / grid).round() * grid).max(0.0)
}
