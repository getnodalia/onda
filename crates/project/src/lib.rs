// SPDX-License-Identifier: MIT OR Apache-2.0
//! What an Onda project is: tracks, clips, notes, devices, automation and routing, and its file.
//!
//! A project file is untrusted: [`Project::validate`] refuses anything the engine could not play
//! safely, and every change the editor makes is checked the same way.
#![forbid(unsafe_code)]

mod file;
mod layout;
mod validate;

use std::collections::BTreeMap;

use onda_time::{TempoMap, Tick};
use serde::{Deserialize, Serialize};

pub use file::{EXTENSION, FORMAT, FORMAT_VERSION, MAX_PROJECT_BYTES, from_json, to_json};
pub use layout::{Layout, MAX_OUTPUTS, Speaker};
pub use validate::{Invalid, limits};

/// Identifies a track, clip, device or media entry within its project.
pub type Id = u64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub sample_rate: u32,
    /// The speaker format of the mix.
    #[serde(default)]
    pub layout: Layout,
    pub tempo: TempoMap,
    pub tracks: Vec<Track>,
    pub master: Track,
    #[serde(default)]
    pub media: Vec<MediaRef>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default)]
    pub loop_region: Option<LoopRegion>,
    /// The id the next new item gets. Ids are never reused.
    pub next_id: Id,
}

/// An audio file kept beside the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MediaRef {
    pub id: Id,
    pub name: String,
    /// Relative to the project file, inside its media folder. Empty until first saved.
    #[serde(default)]
    pub path: String,
    /// Length at the project's sample rate.
    pub frames: u64,
    pub channels: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    Audio,
    Instrument,
    Bus,
    Master,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Output {
    #[default]
    Master,
    Bus(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Send {
    pub target: Id,
    pub level_db: f32,
    #[serde(default)]
    pub pre_fader: bool,
}

/// A track's place in a surround mix. Left and right is the track's pan.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Surround {
    /// From the back (-1) to the front (1).
    pub front: f32,
    /// From ear level (0) to overhead (1).
    pub height: f32,
    /// How far apart the two sides of a stereo source are placed: 0 to 1.
    pub width: f32,
    /// Level of the send to the low-frequency channel; [`SILENT_DB`] and below is off.
    pub lfe_db: f32,
}

/// The level that means a send is off.
pub const SILENT_DB: f32 = -96.0;

impl Default for Surround {
    fn default() -> Self {
        Self {
            front: 1.0,
            height: 0.0,
            width: 1.0,
            lfe_db: SILENT_DB,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    pub name: String,
    pub color: [u8; 3],
    pub kind: TrackKind,
    #[serde(default)]
    pub volume_db: f32,
    /// -1 left, 1 right.
    #[serde(default)]
    pub pan: f32,
    /// Where the track sits in a surround mix, besides left and right.
    #[serde(default)]
    pub surround: Surround,
    #[serde(default)]
    pub mute: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub arm: bool,
    #[serde(default)]
    pub output: Output,
    #[serde(default)]
    pub sends: Vec<Send>,
    #[serde(default)]
    pub instrument: Option<Instrument>,
    #[serde(default)]
    pub inserts: Vec<Device>,
    #[serde(default)]
    pub clips: Vec<Clip>,
    #[serde(default)]
    pub lanes: Vec<Lane>,
}

impl Track {
    pub fn new(id: Id, name: impl Into<String>, kind: TrackKind, color: [u8; 3]) -> Self {
        Self {
            id,
            name: name.into(),
            color,
            kind,
            volume_db: 0.0,
            pan: 0.0,
            surround: Surround::default(),
            mute: false,
            solo: false,
            arm: false,
            output: Output::Master,
            sends: Vec::new(),
            instrument: (kind == TrackKind::Instrument).then(Instrument::default),
            inserts: Vec::new(),
            clips: Vec::new(),
            lanes: Vec::new(),
        }
    }

    pub fn clip(&self, id: Id) -> Option<&Clip> {
        self.clips.iter().find(|c| c.id == id)
    }

    pub fn device(&self, id: Id) -> Option<&Device> {
        self.inserts.iter().find(|d| d.id == id)
    }

    pub fn lane(&self, target: &Target) -> Option<&Lane> {
        self.lanes.iter().find(|l| &l.target == target)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstrumentKind {
    #[default]
    Synth,
    Sampler,
    Drums,
    /// Two-operator frequency modulation.
    Fm,
    /// A CLAP plug-in, named by [`Instrument::plugin`].
    Clap,
}

impl InstrumentKind {
    /// Onda's own instruments.
    pub const ALL: [Self; 4] = [Self::Synth, Self::Sampler, Self::Drums, Self::Fm];

    pub fn id(self) -> &'static str {
        match self {
            Self::Synth => "synth",
            Self::Sampler => "sampler",
            Self::Drums => "drums",
            Self::Fm => "fm",
            Self::Clap => "clap",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.id() == id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    pub kind: InstrumentKind,
    /// Settings by parameter id; anything absent is at its default.
    #[serde(default)]
    pub params: BTreeMap<String, f32>,
    /// The sample a sampler plays.
    #[serde(default)]
    pub media: Option<Id>,
    /// The plug-in of a [`InstrumentKind::Clap`] instrument, as [`CLAP_PREFIX`] and its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plugin: Option<String>,
}

/// What a device's kind starts with when it is a CLAP plug-in: `clap:` and the plug-in's id.
pub const CLAP_PREFIX: &str = "clap:";

/// Whether a device is a third-party plug-in rather than one of Onda's effects. A project only
/// names a plug-in; which file holds it is found on the computer that opens the project.
pub fn is_external(kind: &str) -> bool {
    kind.starts_with(CLAP_PREFIX)
}

/// An effect in a track's chain, named by its kind id (`"eq"`, `"compressor"`…).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub id: Id,
    pub kind: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub params: BTreeMap<String, f32>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    #[serde(default)]
    pub name: String,
    pub start: Tick,
    pub content: Content,
    /// A muted clip is kept but not heard.
    #[serde(default)]
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    Audio(AudioClip),
    Midi(MidiClip),
}

/// A region of an audio file. Positions are frames at the project's sample rate, so editing is
/// sample-accurate whatever the tempo.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AudioClip {
    pub media: Id,
    pub offset: u64,
    pub frames: u64,
    #[serde(default)]
    pub gain_db: f32,
    #[serde(default)]
    pub fade_in: u64,
    #[serde(default)]
    pub fade_out: u64,
    #[serde(default)]
    pub reverse: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MidiClip {
    pub length: Tick,
    #[serde(default)]
    pub notes: Vec<Note>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// From the start of the clip.
    pub start: Tick,
    pub length: Tick,
    pub pitch: u8,
    pub velocity: u8,
}

/// What an automation lane moves.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Volume,
    Pan,
    /// Surround position from back to front.
    Front,
    /// Surround height.
    Height,
    /// Surround width of a stereo source.
    Width,
    /// Level of the send to the LFE channel.
    Lfe,
    Send(Id),
    Param {
        device: Id,
        param: String,
    },
    /// A setting of the track's instrument.
    Instrument(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub at: Tick,
    pub value: f32,
    /// Keep the value until the next point instead of sliding towards it.
    #[serde(default)]
    pub hold: bool,
    /// How the slide to the next point bends, -1 (quick at first) to 1 (slow at first).
    #[serde(default, skip_serializing_if = "straight")]
    pub curve: f32,
}

fn straight(curve: &f32) -> bool {
    *curve == 0.0
}

/// The value `t` (0 to 1) of the way from `a` to `b`, bent by `curve`. With `ratio` the slide
/// keeps equal steps equal ratios, which is how frequencies and times are heard.
pub fn slide(a: f32, b: f32, t: f32, curve: f32, ratio: bool) -> f32 {
    let t = bend(t, curve);
    if ratio && a > 0.0 && b > 0.0 {
        a * (b / a).powf(t)
    } else {
        a + (b - a) * t
    }
}

/// How far a slide has got at `t` (0 to 1) of the way, bent by `curve`.
pub fn bend(t: f32, curve: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if curve > 0.0 {
        t.powf(1.0 + 3.0 * curve.min(1.0))
    } else if curve < 0.0 {
        1.0 - (1.0 - t).powf(1.0 - 3.0 * curve.max(-1.0))
    } else {
        t
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lane {
    pub target: Target,
    /// Sorted by time.
    pub points: Vec<Point>,
}

impl Lane {
    /// The automated value at `tick`, or `None` for an empty lane. Before the first point it holds
    /// the first value, after the last the last.
    pub fn value_at(&self, tick: Tick) -> Option<f32> {
        let after = self.points.partition_point(|p| p.at <= tick);
        let Some(i) = after.checked_sub(1) else {
            return self.points.first().map(|p| p.value);
        };
        let a = self.points.get(i)?;
        match self.points.get(after) {
            Some(b) if !a.hold && b.at > a.at => {
                let t = (tick - a.at) as f64 / (b.at - a.at) as f64;
                Some(slide(a.value, b.value, t as f32, a.curve, false))
            }
            _ => Some(a.value),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub at: Tick,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopRegion {
    pub start: Tick,
    pub end: Tick,
    pub enabled: bool,
}

/// Track colours, cycled for new tracks.
pub const PALETTE: [[u8; 3]; 8] = [
    [0xD9, 0x6C, 0x5B],
    [0xD9, 0x97, 0x4F],
    [0xC9, 0xB4, 0x4A],
    [0x6F, 0xA8, 0x5E],
    [0x4C, 0xA5, 0x9A],
    [0x52, 0x8F, 0xC7],
    [0x8A, 0x7C, 0xC7],
    [0xC2, 0x6F, 0x9E],
];

impl Project {
    pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;

    pub fn new(name: impl Into<String>, sample_rate: u32) -> Self {
        Self {
            name: name.into(),
            sample_rate: sample_rate.clamp(validate::limits::MIN_SAMPLE_RATE, 384_000),
            layout: Layout::Stereo,
            tempo: TempoMap::default(),
            tracks: Vec::new(),
            master: Track::new(0, "Master", TrackKind::Master, [0x9A, 0x9A, 0x9A]),
            media: Vec::new(),
            markers: Vec::new(),
            loop_region: None,
            next_id: 1,
        }
    }

    pub fn allocate_id(&mut self) -> Id {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    /// Any track including the master, by id.
    pub fn track(&self, id: Id) -> Option<&Track> {
        if id == self.master.id {
            Some(&self.master)
        } else {
            self.tracks.iter().find(|t| t.id == id)
        }
    }

    pub fn track_mut(&mut self, id: Id) -> Option<&mut Track> {
        if id == self.master.id {
            Some(&mut self.master)
        } else {
            self.tracks.iter_mut().find(|t| t.id == id)
        }
    }

    pub fn media(&self, id: Id) -> Option<&MediaRef> {
        self.media.iter().find(|m| m.id == id)
    }

    /// The track that holds a clip.
    pub fn clip_owner(&self, clip: Id) -> Option<Id> {
        self.tracks
            .iter()
            .find(|t| t.clip(clip).is_some())
            .map(|t| t.id)
    }

    pub fn clip_mut(&mut self, clip: Id) -> Option<&mut Clip> {
        self.tracks
            .iter_mut()
            .flat_map(|t| t.clips.iter_mut())
            .find(|c| c.id == clip)
    }

    pub fn clip(&self, clip: Id) -> Option<&Clip> {
        self.tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .find(|c| c.id == clip)
    }

    /// The sample position where a clip ends.
    pub fn clip_end_sample(&self, clip: &Clip) -> u64 {
        let start = self.tempo.sample_at(clip.start, self.sample_rate);
        match &clip.content {
            Content::Audio(a) => start.saturating_add(a.frames),
            Content::Midi(m) => self
                .tempo
                .sample_at(clip.start.saturating_add(m.length), self.sample_rate),
        }
    }

    pub fn clip_end_tick(&self, clip: &Clip) -> Tick {
        match &clip.content {
            Content::Audio(_) => self
                .tempo
                .tick_at(self.clip_end_sample(clip), self.sample_rate),
            Content::Midi(m) => clip.start.saturating_add(m.length),
        }
    }

    /// The sample position where the last clip ends.
    pub fn end_sample(&self) -> u64 {
        self.tracks
            .iter()
            .flat_map(|t| t.clips.iter())
            .map(|c| self.clip_end_sample(c))
            .max()
            .unwrap_or(0)
    }
}
