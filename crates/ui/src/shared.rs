// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the widgets draw from and write to. They never change the project themselves: they queue
//! [`Action`]s that the window applies through the session's commands.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use nodui_kit_core::reactive::Signal;
use onda_engine::Externals;
use onda_media::AudioData;
use onda_plugins::Rack;
use onda_project::{Id, MAX_OUTPUTS, Project, Target};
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
    /// Select several clips; `primary` is the one the panels show.
    SelectClips {
        clips: Vec<Id>,
        primary: Option<Id>,
    },
    /// Open the editor on a track's devices.
    OpenDevices(Id),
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
    /// The plug-ins found on this computer, to name devices and offer effects.
    pub plugins: Option<Rc<Rack>>,
    pub project: Project,
    /// The revision `project` was copied at.
    pub revision: u64,
    pub peaks: HashMap<Id, Rc<Peaks>>,
    pub colors: Colors,
    pub lang: Lang,
    pub track: Option<Id>,
    pub clip: Option<Id>,
    /// Every selected clip, the primary one included.
    pub selected: Vec<Id>,
    pub tool: Tool,
    pub snap: Snap,
    /// Tracks that show an automation lane for editing, and of which control.
    pub automation: HashMap<Id, Target>,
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
    /// How far the score is scrolled down.
    pub score_y: f32,
}

impl Model {
    /// The plug-ins, if any have been found.
    pub fn externals(&self) -> Option<&dyn Externals> {
        self.plugins.as_deref().map(|p| p as &dyn Externals)
    }
}

/// The level of a track: what the meters show now, and the highest peak of the last moments.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Level {
    pub track: Id,
    pub left: f32,
    pub right: f32,
    pub hold: f32,
    /// One for every speaker, on buses and the master of a surround mix.
    pub channels: [f32; MAX_OUTPUTS],
}

#[derive(Clone)]
pub(crate) struct Shared {
    pub model: Rc<RefCell<Model>>,
    /// Bumped whenever the model changes, so widgets that read it draw again.
    pub version: Signal<u64>,
    /// The playhead, in beats.
    pub playhead: Signal<f64>,
    /// Levels of the tracks and the master.
    pub levels: Signal<Rc<Vec<Level>>>,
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

/// What the pointer does in the arrangement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tool {
    #[default]
    Pointer,
    Pencil,
    Knife,
    Eraser,
    Mute,
}

impl Tool {
    pub const ALL: [Self; 5] = [
        Self::Pointer,
        Self::Pencil,
        Self::Knife,
        Self::Eraser,
        Self::Mute,
    ];

    /// The Nodalia icon of the tool.
    pub fn icon(self) -> &'static str {
        match self {
            Self::Pointer => "select",
            Self::Pencil => "pencil",
            Self::Knife => "knife",
            Self::Eraser => "eraser",
            Self::Mute => "mute",
        }
    }

    pub fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Pointer => lang.tr("Pointer"),
            Self::Pencil => lang.tr("Pencil"),
            Self::Knife => lang.tr("Knife"),
            Self::Eraser => lang.tr("Eraser"),
            Self::Mute => lang.tr("Mute tool"),
        }
    }

    /// What the tool does, for the status bar.
    pub fn hint(self, lang: Lang) -> &'static str {
        match self {
            Self::Pointer => lang.tr("Drag to move, trim or fade. Drag empty space to select."),
            Self::Pencil => lang.tr("Drag on an instrument track to draw a clip."),
            Self::Knife => lang.tr("Click a clip to split it."),
            Self::Eraser => lang.tr("Click to delete clips, markers and automation points."),
            Self::Mute => lang.tr("Click a clip to mute or unmute it."),
        }
    }
}

/// The grid that dragging sticks to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Snap {
    #[default]
    Auto,
    Bar,
    Beat,
    Eighth,
    Sixteenth,
    ThirtySecond,
    Off,
}

impl Snap {
    pub const ALL: [Self; 7] = [
        Self::Auto,
        Self::Bar,
        Self::Beat,
        Self::Eighth,
        Self::Sixteenth,
        Self::ThirtySecond,
        Self::Off,
    ];

    pub fn label(self, lang: Lang) -> &'static str {
        match self {
            Self::Auto => lang.tr("Auto grid"),
            Self::Bar => lang.tr("Bar"),
            Self::Beat => "1/4",
            Self::Eighth => "1/8",
            Self::Sixteenth => "1/16",
            Self::ThirtySecond => "1/32",
            Self::Off => lang.tr("No snap"),
        }
    }

    /// The step in beats at a zoom, or `None` when snapping is off.
    pub fn step(self, zoom: f32, bar: f64) -> Option<f64> {
        match self {
            Self::Auto => Some(grid(zoom, bar)),
            Self::Bar => Some(bar.max(0.25)),
            Self::Beat => Some(1.0),
            Self::Eighth => Some(0.5),
            Self::Sixteenth => Some(0.25),
            Self::ThirtySecond => Some(0.125),
            Self::Off => None,
        }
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
