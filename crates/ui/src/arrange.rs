// SPDX-License-Identifier: MIT OR Apache-2.0
//! The arrangement: ruler, track headers and clips on a timeline, drawn on Nodui. The pointer
//! does what the active [`Tool`] says; [`overlay`] paints the icons Nodui cannot draw.

use std::time::Instant;

use egui::Painter as EguiPainter;
use nodalia_theme::for_egui::color as egui_color;
use nodui_kit_core::event::{Button, Cursor, Event, Modifiers, Pointer};
use nodui_kit_core::geometry::{Constraints, Point, Rect, Size};
use nodui_kit_core::scene::{Color, Painter, Stroke};
use nodui_kit_core::tree::{EventCx, LayoutCx, Widget};
use nodui_kit_core::view::View;
use onda_dsp::ParamScale;
use onda_project::{
    Clip, Content, Id, Point as ProjectPoint, Project, Target, Track, TrackKind, slide,
};
use onda_session::{LaneInfo, target_text};
use onda_time::Tick;
use serde_json::json;

use crate::automation;
use crate::draw::{chip, label, line, outline, rect};
use crate::icons::{self, Ink};
use crate::mixer::{fader_db, fader_position};
use crate::shared::{Action, Level, Model, Shared, Tool, beats};
use crate::theme::{palette_of, track_color};

pub(crate) const HEADER: f32 = 212.0;
pub(crate) const RULER: f32 = 34.0;
pub(crate) const LANE: f32 = 78.0;
const EDGE: f32 = 7.0;
/// Height of a clip's title strip.
const TITLE: f32 = 17.0;
/// The volume slider of a track header, from and to.
const VOLUME: (f32, f32) = (20.0, 140.0);

#[derive(Debug)]
enum Drag {
    Move {
        /// Every clip being moved, with its track and start in beats.
        clips: Vec<(Id, Id, f64)>,
        primary: Id,
        /// Beats from the primary clip's start to where it was grabbed.
        grab: f64,
        /// How far the clips have moved.
        delta: f64,
        /// The track a single clip is over.
        over: Option<Id>,
    },
    Trim {
        clip: Id,
        left: bool,
        from: f64,
        at: f64,
    },
    Fade {
        clip: Id,
        fade_in: bool,
        /// Beats from the clip's edge.
        beats: f64,
    },
    Seek,
    Loop {
        anchor: f64,
        end: f64,
    },
    Marquee {
        from: Point,
        to: Point,
        add: bool,
    },
    Draw {
        track: Id,
        from: f64,
        to: f64,
    },
    Volume {
        track: Id,
    },
    Point {
        track: Id,
        target: Target,
        /// The point being moved, or a new one.
        from: Option<f64>,
        at: f64,
        value: f32,
        hold: bool,
        curve: f32,
    },
    /// Bending the slide that starts at a point.
    Bend {
        track: Id,
        target: Target,
        at: f64,
        value: f32,
        hold: bool,
        curve: f32,
        /// Where the pointer grabbed it, and which way up is for this slide.
        from_y: f32,
        curved: f32,
        rising: bool,
    },
}

pub(crate) struct Arrange {
    s: Shared,
    size: Size,
    drag: Option<Drag>,
    cursor: Cursor,
    last_down: Option<(Instant, Point)>,
}

fn x_of(m: &Model, beat: f64) -> f32 {
    HEADER + ((beat - m.scroll_x) * f64::from(m.zoom)) as f32
}

fn beat_of(m: &Model, x: f32) -> f64 {
    (m.scroll_x + f64::from(x - HEADER) / f64::from(m.zoom)).max(0.0)
}

fn lane_y(m: &Model, index: usize) -> f32 {
    RULER + index as f32 * LANE - m.scroll_y
}

fn lane_at(m: &Model, y: f32) -> Option<usize> {
    let index = ((y - RULER + m.scroll_y) / LANE).floor();
    (y >= RULER && index >= 0.0 && (index as usize) < m.project.tracks.len())
        .then_some(index as usize)
}

fn bar_beats(project: &Project) -> f64 {
    beats(project.tempo.signature.ticks_per_bar())
}

fn step(m: &Model) -> Option<f64> {
    m.snap.step(m.zoom, bar_beats(&m.project))
}

/// The nearest grid line, unless Alt is held or snapping is off.
fn snapped(m: &Model, beat: f64, modifiers: Modifiers) -> f64 {
    match step(m) {
        Some(g) if !modifiers.alt => ((beat / g).round() * g).max(0.0),
        _ => beat.max(0.0),
    }
}

/// The grid line at or before a beat.
fn floored(m: &Model, beat: f64) -> f64 {
    step(m).map_or(beat, |g| (beat / g).floor() * g).max(0.0)
}

/// Where a clip begins and ends, in beats.
fn span(project: &Project, clip: &Clip) -> (f64, f64) {
    (beats(clip.start), beats(project.clip_end_tick(clip)))
}

fn to_tick(beat: f64) -> Tick {
    (beat.max(0.0) * onda_time::PPQ as f64).round() as Tick
}

fn mute_chip(y: f32) -> Rect {
    rect(20.0, y + 32.0, 22.0, 19.0)
}

fn solo_chip(y: f32) -> Rect {
    rect(46.0, y + 32.0, 22.0, 19.0)
}

fn auto_chip(y: f32) -> Rect {
    rect(72.0, y + 32.0, 22.0, 19.0)
}

fn arm_chip(y: f32) -> Rect {
    rect(98.0, y + 32.0, 22.0, 19.0)
}

fn icon_rect(y: f32) -> Rect {
    rect(20.0, y + 8.0, 18.0, 18.0)
}

fn volume_rect(y: f32) -> Rect {
    rect(VOLUME.0 - 6.0, y + 56.0, VOLUME.1 - VOLUME.0 + 12.0, 16.0)
}

fn volume_at(x: f32) -> f32 {
    fader_db((x - VOLUME.0) / (VOLUME.1 - VOLUME.0))
}

/// Y of a value on a track's automation lane.
fn auto_y(y: f32, info: &LaneInfo, value: f32) -> f32 {
    y + LANE - 6.0 - info.position(value) * (LANE - 12.0)
}

fn auto_value(y: f32, info: &LaneInfo, at: f32) -> f32 {
    info.value_at((y + LANE - 6.0 - at) / (LANE - 12.0))
}

/// The automation lane a track shows, if it shows one.
fn shown(m: &Model, track: &Track) -> Option<LaneInfo> {
    automation::shown(
        &m.project,
        track,
        m.automation.get(&track.id)?,
        m.externals(),
    )
}

/// Where the fade handles of an audio clip are, in x.
fn fade_handles(m: &Model, clip: &Clip) -> Option<(f32, f32)> {
    let Content::Audio(a) = &clip.content else {
        return None;
    };
    let tempo = &m.project.tempo;
    let rate = m.project.sample_rate;
    let start = tempo.sample_at(clip.start, rate);
    let at = |frame: u64| x_of(m, beats(tempo.tick_at(start + frame, rate)));
    Some((at(a.fade_in), at(a.frames.saturating_sub(a.fade_out))))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Body,
    Left,
    Right,
    FadeIn,
    FadeOut,
}

impl Arrange {
    pub fn view(s: Shared) -> View {
        let playhead = Playhead { s: s.clone() };
        View::new(
            Self {
                s,
                size: Size::ZERO,
                drag: None,
                cursor: Cursor::Default,
                last_down: None,
            },
            vec![View::new(playhead, Vec::new())],
        )
    }

    fn double(&mut self, at: Point) -> bool {
        let now = Instant::now();
        let double = self.last_down.is_some_and(|(then, p)| {
            now.duration_since(then).as_millis() < 400
                && (p.x - at.x).abs() < 6.0
                && (p.y - at.y).abs() < 6.0
        });
        self.last_down = (!double).then_some((now, at));
        double
    }

    /// The clip under a point of the lanes, and what part of it is there.
    fn hit(m: &Model, at: Point) -> Option<(Id, Id, Hit)> {
        let index = lane_at(m, at.y)?;
        let track = m.project.tracks.get(index)?;
        let y = lane_y(m, index);
        track.clips.iter().rev().find_map(|clip| {
            let (start, end) = span(&m.project, clip);
            let (x0, x1) = (x_of(m, start), x_of(m, end));
            (at.x >= x0 && at.x <= x1).then(|| {
                let top = at.y < y + 3.0 + TITLE + 6.0 && at.y > y + 3.0 + TITLE - 4.0;
                let fade = fade_handles(m, clip)
                    .filter(|_| top && m.clip == Some(clip.id))
                    .and_then(|(fi, fo)| {
                        if (at.x - fi).abs() < EDGE {
                            Some(Hit::FadeIn)
                        } else if (at.x - fo).abs() < EDGE {
                            Some(Hit::FadeOut)
                        } else {
                            None
                        }
                    });
                let part = fade.unwrap_or(if at.x - x0 < EDGE {
                    Hit::Left
                } else if x1 - at.x < EDGE {
                    Hit::Right
                } else {
                    Hit::Body
                });
                (track.id, clip.id, part)
            })
        })
    }

    fn ruler_down(&mut self, cx: &mut EventCx, p: &Pointer, double: bool) -> bool {
        let at = p.position;
        if at.x < HEADER {
            return false;
        }
        let m = self.s.model.borrow();
        let beat = beat_of(&m, at.x);
        let marker = m.project.markers.iter().find(|mk| {
            let x = x_of(&m, beats(mk.at));
            at.y < 16.0 && at.x >= x - 4.0 && at.x <= x + 90.0
        });
        if let Some(marker) = marker {
            let tick = marker.at;
            if m.tool == Tool::Eraser {
                self.s.run("marker.remove", json!({ "at": beats(tick) }));
            } else {
                self.s.push(Action::Seek(tick));
            }
            return true;
        }
        let beat = snapped(&m, beat, p.modifiers);
        if double {
            let number = m.project.markers.len() + 1;
            let name = format!("{} {number}", m.lang.tr("Marker"));
            self.s
                .run("marker.add", json!({ "at": beat, "name": name }));
            return true;
        }
        drop(m);
        if p.modifiers.shift {
            self.drag = Some(Drag::Loop {
                anchor: beat,
                end: beat,
            });
        } else {
            self.drag = Some(Drag::Seek);
            self.s.push(Action::Seek(to_tick(beat)));
        }
        cx.capture_pointer();
        true
    }

    fn header_down(&mut self, cx: &mut EventCx, p: &Pointer, double: bool) -> bool {
        let at = p.position;
        let m = self.s.model.borrow();
        let Some(index) = lane_at(&m, at.y) else {
            self.s.push(Action::Select {
                track: None,
                clip: None,
            });
            return true;
        };
        let Some(track) = m.project.tracks.get(index) else {
            return false;
        };
        let y = lane_y(&m, index);
        let id = track.id;
        if mute_chip(y).contains(at) {
            self.s
                .run("track.set", json!({ "track": id, "mute": !track.mute }));
        } else if solo_chip(y).contains(at) {
            self.s
                .run("track.set", json!({ "track": id, "solo": !track.solo }));
        } else if arm_chip(y).contains(at) && track.kind == TrackKind::Audio {
            self.s
                .run("track.set", json!({ "track": id, "arm": !track.arm }));
        } else if auto_chip(y).contains(at) {
            let target = automation::first(track);
            drop(m);
            let mut m = self.s.model.borrow_mut();
            if m.automation.remove(&id).is_none() {
                m.automation.insert(id, target);
            }
            drop(m);
            self.s.changed();
        } else if volume_rect(y).contains(at) {
            if double {
                self.s
                    .run("track.set", json!({ "track": id, "volume_db": 0 }));
            } else {
                self.s.push(Action::BeginGesture);
                self.s.run(
                    "track.set",
                    json!({ "track": id, "volume_db": volume_at(at.x) }),
                );
                self.drag = Some(Drag::Volume { track: id });
                cx.capture_pointer();
            }
        } else if double {
            self.s.push(Action::OpenDevices(id));
        }
        self.s.push(Action::Select {
            track: Some(id),
            clip: None,
        });
        true
    }

    /// The point of a lane near the pointer.
    fn point_at(
        m: &Model,
        track: &Track,
        info: &LaneInfo,
        y: f32,
        at: Point,
    ) -> Option<ProjectPoint> {
        track
            .lane(&info.target)?
            .points
            .iter()
            .find(|q| {
                (x_of(m, beats(q.at)) - at.x).abs() < 7.0
                    && (auto_y(y, info, q.value) - at.y).abs() < 9.0
            })
            .copied()
    }

    fn automation_down(
        &mut self,
        cx: &mut EventCx,
        p: &Pointer,
        index: usize,
        double: bool,
    ) -> bool {
        let at = p.position;
        let m = self.s.model.borrow();
        let Some(track) = m.project.tracks.get(index) else {
            return false;
        };
        let y = lane_y(&m, index);
        let id = track.id;
        let Some(info) = shown(&m, track) else {
            return false;
        };
        let target = info.target.clone();
        let point = Self::point_at(&m, track, &info, y, at);
        if let Some(point) = point
            && (m.tool == Tool::Eraser || p.modifiers.command)
        {
            self.s.run(
                "automation.remove",
                json!({ "track": id, "target": target_text(&target), "at": beats(point.at) }),
            );
            return true;
        }
        if m.tool == Tool::Eraser {
            return true;
        }
        // Alt and drag on a slide bends it.
        if point.is_none() && p.modifiers.alt {
            let beat = beat_of(&m, at.x);
            let points = track.lane(&target).map_or(&[][..], |l| &l.points);
            let after = points.partition_point(|q| beats(q.at) <= beat);
            let pair = after
                .checked_sub(1)
                .and_then(|i| points.get(i))
                .zip(points.get(after));
            if let Some((a, b)) = pair
                && !a.hold
            {
                self.drag = Some(Drag::Bend {
                    track: id,
                    target,
                    at: beats(a.at),
                    value: a.value,
                    hold: a.hold,
                    curve: a.curve,
                    from_y: at.y,
                    curved: a.curve,
                    rising: b.value >= a.value,
                });
                self.cursor = Cursor::Grabbing;
                cx.capture_pointer();
            }
            return true;
        }
        let drawing = m.tool == Tool::Pencil || double;
        if point.is_none() && !drawing {
            self.s.push(Action::Select {
                track: Some(id),
                clip: None,
            });
            return true;
        }
        let beat = point.map_or_else(
            || snapped(&m, beat_of(&m, at.x), p.modifiers),
            |q| beats(q.at),
        );
        self.drag = Some(Drag::Point {
            track: id,
            target,
            from: point.map(|q| beats(q.at)),
            at: beat,
            value: auto_value(y, &info, at.y),
            hold: point.is_some_and(|q| q.hold),
            curve: point.map_or(0.0, |q| q.curve),
        });
        self.cursor = Cursor::Grabbing;
        cx.capture_pointer();
        cx.request_paint();
        true
    }

    fn down(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        let double = self.double(at);
        if at.y < RULER {
            return self.ruler_down(cx, p, double);
        }
        if at.x < HEADER {
            return self.header_down(cx, p, double);
        }
        let m = self.s.model.borrow();
        let index = lane_at(&m, at.y);
        if let Some(index) = index
            && m.project
                .tracks
                .get(index)
                .is_some_and(|t| m.automation.contains_key(&t.id))
        {
            drop(m);
            return self.automation_down(cx, p, index, double);
        }
        if let Some((track, clip, hit)) = Self::hit(&m, at) {
            drop(m);
            return self.clip_down(cx, p, (track, clip, hit), double);
        }
        let track = index.and_then(|i| m.project.tracks.get(i));
        let selected = track.map(|t| t.id);
        match m.tool {
            Tool::Pencil => {
                if let Some(t) = track
                    && t.kind == TrackKind::Instrument
                {
                    let from = floored(&m, beat_of(&m, at.x));
                    self.drag = Some(Drag::Draw {
                        track: t.id,
                        from,
                        to: from,
                    });
                    cx.capture_pointer();
                }
            }
            Tool::Pointer => {
                if double
                    && let Some(t) = track
                    && t.kind == TrackKind::Instrument
                {
                    let bar = bar_beats(&m.project);
                    let from = (beat_of(&m, at.x) / bar).floor() * bar;
                    self.s.run(
                        "clip.add_midi",
                        json!({ "track": t.id, "at": from.max(0.0) }),
                    );
                } else {
                    let add = p.modifiers.shift || p.modifiers.command;
                    self.drag = Some(Drag::Marquee {
                        from: at,
                        to: at,
                        add,
                    });
                    cx.capture_pointer();
                }
            }
            Tool::Knife | Tool::Eraser | Tool::Mute => {}
        }
        self.s.push(Action::Select {
            track: selected,
            clip: None,
        });
        true
    }

    fn clip_down(
        &mut self,
        cx: &mut EventCx,
        p: &Pointer,
        (track, clip, hit): (Id, Id, Hit),
        double: bool,
    ) -> bool {
        let at = p.position;
        let m = self.s.model.borrow();
        let Some(c) = m.project.clip(clip) else {
            return true;
        };
        let (start, end) = span(&m.project, c);
        match m.tool {
            Tool::Knife => {
                let cut = snapped(&m, beat_of(&m, at.x), p.modifiers);
                if cut > start && cut < end {
                    self.s.run("clip.split", json!({ "clip": clip, "at": cut }));
                }
                return true;
            }
            Tool::Eraser => {
                self.s.run("clip.delete", json!({ "clip": clip }));
                return true;
            }
            Tool::Mute => {
                self.s
                    .run("clip.set", json!({ "clip": clip, "muted": !c.muted }));
                return true;
            }
            Tool::Pointer | Tool::Pencil => {}
        }
        let midi = matches!(c.content, Content::Midi(_));
        if p.modifiers.shift || p.modifiers.command {
            let mut clips = m.selected.clone();
            if let Some(i) = clips.iter().position(|&x| x == clip) {
                clips.remove(i);
            } else {
                clips.push(clip);
            }
            let primary = clips.last().copied();
            self.s.push(Action::SelectClips { clips, primary });
            return true;
        }
        let group: Vec<Id> = if m.selected.contains(&clip) {
            m.selected.clone()
        } else {
            vec![clip]
        };
        self.s.push(Action::SelectClips {
            clips: group.clone(),
            primary: Some(clip),
        });
        if double && midi {
            self.s.push(Action::OpenRoll(clip));
            return true;
        }
        self.drag = Some(match hit {
            Hit::Left | Hit::Right => {
                let left = hit == Hit::Left;
                let from = if left { start } else { end };
                Drag::Trim {
                    clip,
                    left,
                    from,
                    at: from,
                }
            }
            Hit::FadeIn | Hit::FadeOut => {
                let fade_in = hit == Hit::FadeIn;
                let (fi, fo) = fade_handles(&m, c).unwrap_or_default();
                let length = if fade_in {
                    beat_of(&m, fi) - start
                } else {
                    end - beat_of(&m, fo)
                };
                Drag::Fade {
                    clip,
                    fade_in,
                    beats: length.max(0.0),
                }
            }
            Hit::Body => {
                let clips = group
                    .iter()
                    .filter_map(|&id| {
                        let owner = m.project.clip_owner(id)?;
                        let c = m.project.clip(id)?;
                        Some((id, owner, beats(c.start)))
                    })
                    .collect();
                Drag::Move {
                    clips,
                    primary: clip,
                    grab: beat_of(&m, at.x) - start,
                    delta: 0.0,
                    over: Some(track),
                }
            }
        });
        cx.capture_pointer();
        true
    }

    fn hover(&mut self, at: Point) {
        let m = self.s.model.borrow();
        self.cursor = if at.y < RULER || at.x < HEADER {
            Cursor::Default
        } else if lane_at(&m, at.y)
            .and_then(|i| m.project.tracks.get(i))
            .is_some_and(|t| m.automation.contains_key(&t.id))
        {
            Cursor::Crosshair
        } else {
            match (m.tool, Self::hit(&m, at)) {
                (Tool::Pointer, Some((_, _, Hit::Left | Hit::Right))) => Cursor::ResizeHorizontal,
                (Tool::Pointer, Some((_, _, Hit::FadeIn | Hit::FadeOut))) => Cursor::Hand,
                (Tool::Pointer, Some(_)) => Cursor::Grab,
                (Tool::Pencil | Tool::Knife, _) => Cursor::Crosshair,
                (Tool::Eraser | Tool::Mute, Some(_)) => Cursor::Hand,
                _ => Cursor::Default,
            }
        };
    }

    fn moved(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        if self.drag.is_none() {
            self.hover(at);
            return false;
        }
        let m = self.s.model.borrow();
        let beat = beat_of(&m, at.x);
        match &mut self.drag {
            None => return false,
            Some(Drag::Seek) => {
                let beat = snapped(&m, beat, p.modifiers);
                drop(m);
                self.s.push(Action::Seek(to_tick(beat)));
                return true;
            }
            Some(Drag::Volume { track }) => {
                self.s.run(
                    "track.set",
                    json!({ "track": track, "volume_db": volume_at(at.x) }),
                );
            }
            Some(Drag::Loop { end, .. }) => *end = snapped(&m, beat, p.modifiers),
            Some(Drag::Trim { at: edge, .. }) => *edge = snapped(&m, beat, p.modifiers),
            Some(Drag::Fade {
                clip,
                fade_in,
                beats: length,
            }) => {
                if let Some(c) = m.project.clip(*clip) {
                    let (start, end) = span(&m.project, c);
                    let value = if *fade_in { beat - start } else { end - beat };
                    *length = value.clamp(0.0, end - start);
                }
            }
            Some(Drag::Marquee { to, .. }) => *to = at,
            Some(Drag::Draw { from, to, .. }) => {
                *to = snapped(&m, beat, p.modifiers).max(*from);
            }
            Some(Drag::Point {
                track,
                at: t,
                value,
                ..
            }) => {
                if let Some(i) = m.project.tracks.iter().position(|x| x.id == *track)
                    && let Some(info) = m.project.tracks.get(i).and_then(|x| shown(&m, x))
                {
                    *t = snapped(&m, beat, p.modifiers);
                    *value = auto_value(lane_y(&m, i), &info, at.y);
                }
            }
            Some(Drag::Bend {
                from_y,
                curve,
                curved,
                rising,
                ..
            }) => {
                // The line follows the pointer: slow-at-first sits low going up, high going down.
                let pull = (at.y - *from_y) / (LANE * 0.5);
                *curved = (*curve + if *rising { pull } else { -pull }).clamp(-1.0, 1.0);
            }
            Some(Drag::Move {
                clips,
                primary,
                grab,
                delta,
                over,
            }) => {
                let Some(&(_, from_track, start)) = clips.iter().find(|c| c.0 == *primary) else {
                    return true;
                };
                let earliest = clips.iter().map(|c| c.2).fold(f64::MAX, f64::min);
                *delta = (snapped(&m, beat - *grab, p.modifiers) - start).max(-earliest);
                if clips.len() == 1 {
                    let kind = m
                        .project
                        .track(from_track)
                        .map_or(TrackKind::Audio, |t| t.kind);
                    if let Some(t) = lane_at(&m, at.y).and_then(|i| m.project.tracks.get(i))
                        && t.kind == kind
                    {
                        *over = Some(t.id);
                    }
                }
                self.cursor = Cursor::Grabbing;
            }
        }
        cx.request_paint();
        true
    }

    fn up(&mut self, cx: &mut EventCx) -> bool {
        let Some(drag) = self.drag.take() else {
            return false;
        };
        cx.request_paint();
        match drag {
            Drag::Seek => {}
            Drag::Volume { .. } => self.s.push(Action::EndGesture),
            Drag::Loop { anchor, end } => {
                let (start, end) = (anchor.min(end), anchor.max(end));
                if end - start > 0.01 {
                    self.s
                        .run("loop.set", json!({ "start": start, "end": end }));
                }
            }
            Drag::Trim {
                clip,
                left,
                from,
                at,
            } => {
                if (at - from).abs() > 1e-6 {
                    let key = if left { "start" } else { "end" };
                    let mut params = json!({ "clip": clip });
                    params[key] = json!(at);
                    self.s.run("clip.trim", params);
                }
            }
            Drag::Fade {
                clip,
                fade_in,
                beats: length,
            } => {
                let m = self.s.model.borrow();
                if let Some(c) = m.project.clip(clip) {
                    let (start, end) = span(&m.project, c);
                    let tempo = &m.project.tempo;
                    let rate = m.project.sample_rate;
                    let edge = if fade_in {
                        start + length
                    } else {
                        end - length
                    };
                    let a = tempo.sample_at(to_tick(edge), rate);
                    let b = tempo.sample_at(to_tick(if fade_in { start } else { end }), rate);
                    let seconds = a.abs_diff(b) as f64 / f64::from(rate.max(1));
                    let key = if fade_in { "fade_in_s" } else { "fade_out_s" };
                    let mut params = json!({ "clip": clip });
                    params[key] = json!(seconds);
                    self.s.run("clip.set", params);
                }
            }
            Drag::Marquee { from, to, add } => self.marquee(from, to, add),
            Drag::Draw { track, from, to } => {
                let m = self.s.model.borrow();
                let length = if to - from < 0.01 {
                    bar_beats(&m.project)
                } else {
                    to - from
                };
                self.s.run(
                    "clip.add_midi",
                    json!({ "track": track, "at": from, "length": length }),
                );
            }
            Drag::Point {
                track,
                target,
                from,
                at,
                value,
                hold,
                curve,
            } => {
                let target = target_text(&target);
                self.s.push(Action::BeginGesture);
                if let Some(from) = from
                    && (from - at).abs() > 1e-9
                {
                    self.s.run(
                        "automation.remove",
                        json!({ "track": track, "target": target, "at": from }),
                    );
                }
                self.s.run(
                    "automation.set",
                    json!({
                        "track": track, "target": target, "at": at,
                        "value": value, "hold": hold, "curve": curve,
                    }),
                );
                self.s.push(Action::EndGesture);
            }
            Drag::Bend {
                track,
                target,
                at,
                value,
                hold,
                curved,
                ..
            } => self.s.run(
                "automation.set",
                json!({
                    "track": track, "target": target_text(&target), "at": at,
                    "value": value, "hold": hold, "curve": curved,
                }),
            ),
            Drag::Move {
                clips,
                primary,
                delta,
                over,
                ..
            } => {
                let single = clips.len() == 1;
                let moved = delta.abs() > 1e-6
                    || single && clips.first().is_some_and(|c| Some(c.1) != over);
                if moved {
                    self.s.push(Action::BeginGesture);
                    for &(clip, track, start) in &clips {
                        let to = if single { over.unwrap_or(track) } else { track };
                        self.s.run(
                            "clip.move",
                            json!({ "clip": clip, "at": start + delta, "track": to }),
                        );
                    }
                    self.s.push(Action::EndGesture);
                    self.s.push(Action::SelectClips {
                        clips: clips.iter().map(|c| c.0).collect(),
                        primary: Some(primary),
                    });
                }
            }
        }
        true
    }

    /// Select the clips a rubber band touches.
    fn marquee(&self, from: Point, to: Point, add: bool) {
        let m = self.s.model.borrow();
        if (from.x - to.x).abs() < 3.0 && (from.y - to.y).abs() < 3.0 {
            return;
        }
        let (a, b) = (beat_of(&m, from.x.min(to.x)), beat_of(&m, from.x.max(to.x)));
        let (top, bottom) = (from.y.min(to.y), from.y.max(to.y));
        let mut clips = if add { m.selected.clone() } else { Vec::new() };
        for (i, track) in m.project.tracks.iter().enumerate() {
            let y = lane_y(&m, i);
            if y + LANE < top || y > bottom {
                continue;
            }
            for clip in &track.clips {
                let (start, end) = span(&m.project, clip);
                if start < b && end > a && !clips.contains(&clip.id) {
                    clips.push(clip.id);
                }
            }
        }
        let primary = clips.first().copied();
        self.s.push(Action::SelectClips { clips, primary });
    }

    fn wheel(&mut self, delta: Point) -> bool {
        let mut m = self.s.model.borrow_mut();
        let beats = f64::from(delta.x) / f64::from(m.zoom);
        let end = beats_end(&m.project);
        m.scroll_x = (m.scroll_x + beats).clamp(0.0, end);
        let height = m.project.tracks.len() as f32 * LANE + 40.0;
        let max = (height - (self.size.height - RULER)).max(0.0);
        m.scroll_y = (m.scroll_y + delta.y).clamp(0.0, max);
        drop(m);
        self.s.changed();
        true
    }
}

fn beats_end(project: &Project) -> f64 {
    let last = project
        .tracks
        .iter()
        .flat_map(|t| &t.clips)
        .map(|c| beats(project.clip_end_tick(c)))
        .fold(0.0, f64::max);
    last + bar_beats(project) * 4.0
}

impl Widget for Arrange {
    fn layout(&mut self, cx: &mut LayoutCx<'_>, constraints: Constraints) -> Size {
        let _ = self.s.version.get();
        let size = constraints.max;
        self.size = size;
        if cx.child_count() > 0 {
            cx.layout_child(0, Constraints::tight(size));
            cx.place_child(0, Point::ZERO);
        }
        size
    }

    fn paint(&self, p: &mut Painter, size: Size) {
        let _ = self.s.version.get();
        let levels = self.s.levels.get();
        let m = self.s.model.borrow();
        let c = m.colors;
        p.fill(rect(0.0, 0.0, size.width, size.height), 0.0, c.panel);
        self.paint_grid(p, &m, size);
        self.paint_clips(p, &m, size);
        self.paint_ruler(p, &m, size);
        self.paint_headers(p, &m, size, &levels);
        if let Some(Drag::Marquee { from, to, .. }) = self.drag {
            let (x, y) = (from.x.min(to.x).max(HEADER), from.y.min(to.y).max(RULER));
            let r = rect(x, y, from.x.max(to.x) - x, from.y.max(to.y) - y);
            outline(p, r, 4.0, c.selection.mix(c.panel, 0.5), c.accent);
        }
    }

    fn event(&mut self, cx: &mut EventCx, event: &Event) -> bool {
        match event {
            Event::PointerDown {
                pointer,
                button: Button::Primary,
            } => self.down(cx, pointer),
            Event::PointerMove(pointer) => self.moved(cx, pointer),
            Event::PointerUp {
                button: Button::Primary,
                ..
            } => self.up(cx),
            Event::PointerCancel => {
                if matches!(self.drag, Some(Drag::Volume { .. })) {
                    self.s.push(Action::EndGesture);
                }
                self.drag = None;
                cx.request_paint();
                true
            }
            Event::Wheel { delta, .. } => self.wheel(*delta),
            _ => false,
        }
    }

    fn cursor(&self) -> Option<Cursor> {
        Some(self.cursor)
    }

    fn clips(&self) -> bool {
        true
    }
}

impl Arrange {
    fn paint_grid(&self, p: &mut Painter, m: &Model, size: Size) {
        let c = m.colors;
        for index in 0..m.project.tracks.len() {
            let y = lane_y(m, index);
            if y + LANE < RULER || y > size.height {
                continue;
            }
            if m.project.tracks.get(index).map(|t| t.id) == m.track {
                p.fill(rect(HEADER, y, size.width - HEADER, LANE), 0.0, c.raised);
            }
            line(p, HEADER, y + LANE, size.width, y + LANE, c.line);
        }
        let bar = bar_beats(&m.project);
        let g = m.snap.step(m.zoom, bar).unwrap_or(1.0).max(0.125);
        // Never denser than a line every six points.
        let g = if f64::from(m.zoom) * g < 6.0 { bar } else { g };
        let mut beat = (m.scroll_x / g).floor() * g;
        while x_of(m, beat) < size.width {
            let x = x_of(m, beat);
            if x >= HEADER {
                let on_bar = (beat / bar - (beat / bar).round()).abs() < 1e-6;
                let color = if on_bar {
                    c.strong_line.mix(c.panel, 0.6)
                } else {
                    c.line.mix(c.panel, 0.45)
                };
                line(p, x, RULER, x, size.height, color);
            }
            beat += g;
        }
    }

    fn paint_ruler(&self, p: &mut Painter, m: &Model, size: Size) {
        let c = m.colors;
        p.fill(rect(HEADER, 0.0, size.width - HEADER, RULER), 0.0, c.sunken);
        let loop_span = match self.drag {
            Some(Drag::Loop { anchor, end }) => Some((anchor.min(end), anchor.max(end), true)),
            _ => m
                .project
                .loop_region
                .map(|l| (beats(l.start), beats(l.end), l.enabled)),
        };
        if let Some((a, b, on)) = loop_span {
            let (x0, x1) = (x_of(m, a).max(HEADER), x_of(m, b).max(HEADER));
            let color = if on { c.accent } else { c.track };
            p.fill(rect(x0, RULER - 9.0, x1 - x0, 7.0), 3.5, color);
        }
        let bar = bar_beats(&m.project);
        let width = f64::from(m.zoom) * bar;
        let step = if width >= 34.0 {
            1
        } else {
            (34.0 / width.max(0.1)).ceil() as u64
        };
        let mut n = (m.scroll_x / bar).floor().max(0.0) as u64;
        n -= n % step.max(1);
        while x_of(m, n as f64 * bar) < size.width {
            let x = x_of(m, n as f64 * bar);
            if x >= HEADER {
                line(p, x, 20.0, x, RULER - 10.0, c.strong_line);
                label(p, x + 4.0, 17.0, 48.0, 10.5, &format!("{}", n + 1), c.dim);
            }
            n += step.max(1);
        }
        for marker in &m.project.markers {
            let x = x_of(m, beats(marker.at));
            if x >= HEADER && x < size.width {
                let w = 8.0 + marker.name.chars().count() as f32 * 6.2;
                p.fill(rect(x, 2.0, w.min(96.0), 13.0), 3.0, c.accent);
                label(p, x + 4.0, 2.5, 90.0, 10.0, &marker.name, c.on_accent);
            }
        }
        line(p, 0.0, RULER, size.width, RULER, c.line);
    }

    fn paint_clips(&self, p: &mut Painter, m: &Model, size: Size) {
        let c = m.colors;
        for (index, track) in m.project.tracks.iter().enumerate() {
            let y = lane_y(m, index);
            if y + LANE < RULER || y > size.height {
                continue;
            }
            let automating = shown(m, track);
            for clip in &track.clips {
                let mut moving = clip.clone();
                let mut y = y;
                if let Some(Drag::Move {
                    clips, delta, over, ..
                }) = &self.drag
                    && let Some(grabbed) = clips.iter().find(|x| x.0 == clip.id)
                {
                    moving.start = to_tick(grabbed.2 + delta);
                    if clips.len() == 1
                        && let Some(i) =
                            over.and_then(|to| m.project.tracks.iter().position(|t| t.id == to))
                    {
                        y = lane_y(m, i);
                    }
                }
                let (mut a, mut b) = span(&m.project, &moving);
                if let Some(Drag::Trim {
                    clip: id, left, at, ..
                }) = self.drag
                    && id == clip.id
                {
                    if left {
                        a = at.min(b - 0.05);
                    } else {
                        b = at.max(a + 0.05);
                    }
                }
                self.clip(
                    p,
                    m,
                    track,
                    &moving,
                    (a, b),
                    y,
                    size.width,
                    automating.is_some(),
                );
            }
            if let Some(Drag::Draw {
                track: id,
                from,
                to,
            }) = self.drag
                && id == track.id
            {
                let (x0, x1) = (x_of(m, from).max(HEADER), x_of(m, to).max(HEADER));
                let color = track_color(track.color);
                outline(
                    p,
                    rect(x0, y + 3.0, x1 - x0, LANE - 6.0),
                    7.0,
                    color.mix(c.panel, 0.7),
                    color,
                );
            }
            if let Some(info) = automating {
                self.automation(p, m, track, &info, y, size.width);
            } else if let Some(lane) = track.lane(&Target::Volume)
                && let Some(info) =
                    automation::shown(&m.project, track, &Target::Volume, m.externals())
            {
                let points = curve(m, &info, &lane.points, y, size);
                p.line(
                    points,
                    Stroke {
                        width: 1.2,
                        color: c.warning.mix(c.panel, 0.4),
                    },
                );
            }
        }
        if m.project.tracks.is_empty() {
            label(
                p,
                HEADER + 24.0,
                RULER + 24.0,
                size.width - HEADER - 48.0,
                14.0,
                m.lang.tr("Add a track or import audio to begin."),
                c.dim,
            );
        }
    }

    /// The editable lane of a track.
    fn automation(
        &self,
        p: &mut Painter,
        m: &Model,
        track: &Track,
        info: &LaneInfo,
        y: f32,
        width: f32,
    ) {
        let c = m.colors;
        let mut points: Vec<ProjectPoint> = track
            .lane(&info.target)
            .map(|l| l.points.clone())
            .unwrap_or_default();
        let mut dragged = None;
        match &self.drag {
            Some(Drag::Point {
                track: id,
                target,
                from,
                at,
                value,
                hold,
                curve,
            }) if *id == track.id && *target == info.target => {
                if let Some(from) = *from {
                    points.retain(|q| (beats(q.at) - from).abs() > 1e-9);
                }
                let at_tick = to_tick(*at);
                points.retain(|q| q.at != at_tick);
                points.push(ProjectPoint {
                    at: at_tick,
                    value: *value,
                    hold: *hold,
                    curve: *curve,
                });
                points.sort_by_key(|q| q.at);
                dragged = Some((*at, *value));
            }
            Some(Drag::Bend {
                track: id,
                target,
                at,
                curved,
                ..
            }) if *id == track.id && *target == info.target => {
                for q in &mut points {
                    if (beats(q.at) - at).abs() < 1e-9 {
                        q.curve = *curved;
                    }
                }
            }
            _ => {}
        }
        let size = Size::new(width, 0.0);
        // Where zero is, or where the control sits without automation.
        let rest = if info.min < 0.0 && info.max > 0.0 {
            0.0
        } else {
            info.value
        };
        let rest = auto_y(y, info, rest);
        line(p, HEADER, rest, width, rest, c.line);
        let line_points = if points.is_empty() {
            let flat = auto_y(y, info, info.value);
            vec![Point::new(HEADER, flat), Point::new(width, flat)]
        } else {
            curve(m, info, &points, y, size)
        };
        p.line(
            line_points,
            Stroke {
                width: 2.0,
                color: c.accent,
            },
        );
        for q in &points {
            let (x, py) = (x_of(m, beats(q.at)), auto_y(y, info, q.value));
            if x >= HEADER - 4.0 && x <= width {
                outline(p, rect(x - 4.0, py - 4.0, 8.0, 8.0), 4.0, c.panel, c.accent);
            }
        }
        let name = automation::label(m.lang, &m.project, track, info, m.externals());
        let wide = (name.chars().count() as f32 * 6.4 + 14.0).min(width - HEADER - 12.0);
        outline(
            p,
            rect(HEADER + 6.0, y + 6.0, wide.max(0.0), 17.0),
            6.0,
            c.panel,
            c.line,
        );
        label(p, HEADER + 13.0, y + 8.0, wide - 10.0, 11.0, &name, c.text);
        if let Some((at, value)) = dragged {
            let x = x_of(m, at) + 8.0;
            label(
                p,
                x,
                auto_y(y, info, value) - 16.0,
                80.0,
                11.0,
                &automation::value(m.lang, info, value),
                c.text,
            );
        }
    }

    fn paint_headers(&self, p: &mut Painter, m: &Model, size: Size, levels: &[Level]) {
        let c = m.colors;
        let lang = m.lang;
        p.fill(rect(0.0, RULER, HEADER, size.height - RULER), 0.0, c.panel);
        for (index, track) in m.project.tracks.iter().enumerate() {
            let y = lane_y(m, index);
            if y + LANE < RULER || y > size.height {
                continue;
            }
            let selected = Some(track.id) == m.track;
            let card = rect(4.0, y + 2.0, HEADER - 8.0, LANE - 4.0);
            p.fill(card, 9.0, if selected { c.hover } else { c.sunken });
            p.fill(
                rect(9.0, y + 9.0, 4.0, LANE - 18.0),
                2.0,
                track_color(track.color),
            );
            label(p, 44.0, y + 9.0, HEADER - 70.0, 13.0, &track.name, c.text);
            chip(p, mute_chip(y), "M", track.mute, c.warning, &c);
            chip(p, solo_chip(y), "S", track.solo, c.accent, &c);
            if track.kind == TrackKind::Audio {
                chip(p, arm_chip(y), "R", track.arm, c.danger, &c);
            }
            let on = m.automation.contains_key(&track.id);
            chip(p, auto_chip(y), "A", on, c.accent, &c);
            // Volume.
            let (x0, x1) = VOLUME;
            let mid = y + 64.0;
            p.fill(rect(x0, mid - 2.0, x1 - x0, 4.0), 2.0, c.track);
            let at = x0 + fader_position(track.volume_db) * (x1 - x0);
            p.fill(rect(x0, mid - 2.0, at - x0, 4.0), 2.0, c.accent);
            outline(
                p,
                rect(at - 5.0, mid - 5.0, 10.0, 10.0),
                5.0,
                c.raised,
                c.accent,
            );
            let db = if track.volume_db <= -60.0 {
                "-∞".to_owned()
            } else {
                format!("{:+.1}", track.volume_db)
            };
            label(p, x1 + 14.0, mid - 7.0, 40.0, 10.5, &db, c.dim);
            // Meter.
            let level = levels.iter().find(|l| l.track == track.id);
            let (left, right) = level.map_or((0.0, 0.0), |l| (l.left, l.right));
            for (i, value) in [left, right].into_iter().enumerate() {
                let x = HEADER - 19.0 + i as f32 * 6.0;
                let height = LANE - 18.0;
                p.fill(rect(x, y + 9.0, 4.0, height), 2.0, c.track);
                let fill = meter(value) * height;
                let color = if value >= 1.0 {
                    c.danger
                } else if value > 0.7 {
                    c.warning
                } else {
                    c.success
                };
                p.fill(rect(x, y + 9.0 + height - fill, 4.0, fill), 2.0, color);
            }
        }
        p.fill(rect(0.0, 0.0, HEADER, RULER), 0.0, c.panel);
        label(p, 14.0, 9.0, HEADER - 20.0, 12.0, lang.tr("Tracks"), c.dim);
        line(p, 0.0, RULER, HEADER, RULER, c.line);
        line(p, HEADER, 0.0, HEADER, size.height, c.line);
    }

    #[allow(clippy::too_many_arguments)]
    fn clip(
        &self,
        p: &mut Painter,
        m: &Model,
        track: &Track,
        clip: &Clip,
        (a, b): (f64, f64),
        y: f32,
        width: f32,
        faded: bool,
    ) {
        let c = m.colors;
        let (x0, x1) = (x_of(m, a), x_of(m, b));
        if x1 < HEADER || x0 > width {
            return;
        }
        let mut color = track_color(track.color);
        if clip.muted || faded {
            color = color.mix(c.panel, 0.55);
        }
        let selected = m.selected.contains(&clip.id);
        let body = rect(x0, y + 3.0, (x1 - x0).max(3.0), LANE - 6.0);
        let tint = if c.dark { 0.68 } else { 0.78 };
        let fill = color.mix(c.panel, tint);
        let radius = 7.0f32.min(body.width() * 0.5);
        p.fill(body, radius, fill);
        // The title strip: rounded at the top only.
        let strip = color.mix(c.panel, if c.dark { 0.35 } else { 0.45 });
        p.fill(rect(x0, y + 3.0, body.width(), TITLE), radius, strip);
        p.fill(
            rect(x0, y + 3.0 + TITLE - radius, body.width(), radius),
            0.0,
            strip,
        );
        if selected {
            p.push(nodui_kit_core::scene::Command::Rect {
                rect: body,
                radius,
                fill: Color::rgba(0, 0, 0, 0),
                stroke: Stroke {
                    width: 2.0,
                    color: c.accent,
                },
            });
        }
        let title = if clip.name.is_empty() {
            &track.name
        } else {
            &clip.name
        };
        let left = x0.max(HEADER);
        label(
            p,
            left + 7.0,
            y + 4.0,
            x1 - left - 10.0,
            11.0,
            title,
            c.text,
        );
        let (top, bottom) = (y + 3.0 + TITLE + 2.0, y + LANE - 6.0);
        let ink = if clip.muted { c.faint } else { color };
        match &clip.content {
            Content::Audio(audio) => {
                let Some(peaks) = m.peaks.get(&audio.media) else {
                    return;
                };
                let tempo = &m.project.tempo;
                let rate = m.project.sample_rate;
                let start = tempo.sample_at(clip.start, rate);
                let mid = (top + bottom) * 0.5;
                let half = (bottom - top) * 0.5 * onda_dsp::db_to_gain(audio.gain_db).min(4.0);
                let from = left.max(x0 + 1.0);
                let to = x1.min(width);
                let mut points = Vec::with_capacity(((to - from).max(0.0) as usize + 1) * 2);
                let frame_at = |x: f32| {
                    let s = tempo.sample_at(to_tick(beat_of(m, x)), rate);
                    s.saturating_sub(start).min(audio.frames.saturating_sub(1))
                };
                let mut x = from;
                let mut previous = frame_at(x);
                while x < to {
                    let next = frame_at(x + 1.0);
                    let (mut lo, mut hi) = (previous, next.max(previous + 1));
                    if audio.reverse {
                        (lo, hi) = (
                            audio.frames.saturating_sub(hi),
                            audio.frames.saturating_sub(lo),
                        );
                    }
                    let (min, max) = peaks.range(audio.offset + lo, audio.offset + hi);
                    points.push(Point::new(x, mid - (max * half).min((bottom - top) * 0.5)));
                    points.push(Point::new(x, mid - (min * half).max((top - bottom) * 0.5)));
                    previous = next;
                    x += 1.0;
                }
                if points.len() > 1 {
                    p.line(
                        points,
                        Stroke {
                            width: 1.0,
                            color: ink,
                        },
                    );
                }
                let (mut fi, mut fo) = fade_handles(m, clip).unwrap_or((x0, x1));
                if let Some(Drag::Fade {
                    clip: id,
                    fade_in,
                    beats: length,
                }) = self.drag
                    && id == clip.id
                {
                    if fade_in {
                        fi = x_of(m, a + length);
                    } else {
                        fo = x_of(m, b - length);
                    }
                }
                if fi > x0 + 0.5 {
                    line(p, x0, bottom, fi, top, c.text);
                }
                if fo < x1 - 0.5 {
                    line(p, fo, top, x1, bottom, c.text);
                }
                if m.clip == Some(clip.id) {
                    for x in [fi, fo] {
                        outline(
                            p,
                            rect(x - 4.0, top - 6.0, 8.0, 8.0),
                            4.0,
                            c.panel,
                            c.accent,
                        );
                    }
                }
            }
            Content::Midi(midi) => {
                let (mut low, mut high) = (127u8, 0u8);
                for n in &midi.notes {
                    low = low.min(n.pitch);
                    high = high.max(n.pitch);
                }
                if low > high {
                    return;
                }
                let span = f32::from(high - low + 1).max(12.0);
                let row = (bottom - top) / span;
                for n in &midi.notes {
                    let s = a + beats(n.start);
                    let e = s + beats(n.length);
                    let nx0 = x_of(m, s).max(HEADER);
                    let nx1 = x_of(m, e.min(b)).max(nx0 + 1.0);
                    if x_of(m, s) > x1 || nx0 > width {
                        continue;
                    }
                    let ny = bottom - f32::from(n.pitch - low + 1) * row;
                    p.fill(rect(nx0, ny, nx1 - nx0 - 1.0, row.max(2.0)), 1.0, ink);
                }
            }
        }
    }
}

/// A meter's height for a linear level: -60 dB at the bottom, 0 dB at the top.
pub(crate) fn meter(level: f32) -> f32 {
    ((onda_dsp::gain_to_db(level) + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// An automation line across the whole lane, holding its first and last values outside them.
/// Slides are drawn the way they sound: bent, and by ratio for frequencies and times.
fn curve(m: &Model, info: &LaneInfo, points: &[ProjectPoint], y: f32, size: Size) -> Vec<Point> {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return Vec::new();
    };
    let at = |q: &ProjectPoint| x_of(m, beats(q.at));
    let ratio = info.scale == ParamScale::Log && info.min > 0.0;
    let mut all = vec![Point::new(HEADER, auto_y(y, info, first.value))];
    let mut add = |x: f32, value: f32| {
        if x >= HEADER && x <= size.width + 16.0 {
            all.push(Point::new(x, auto_y(y, info, value)));
        }
    };
    add(at(first), first.value);
    for (a, b) in points.iter().zip(points.iter().skip(1)) {
        let (from, to) = (at(a), at(b));
        if a.hold {
            add(to, a.value);
        } else {
            let steps = ((to - from) / 4.0).clamp(1.0, 64.0) as u16;
            for i in 1..steps {
                let t = f32::from(i) / f32::from(steps);
                add(
                    from + (to - from) * t,
                    slide(a.value, b.value, t, a.curve, ratio),
                );
            }
        }
        add(to, b.value);
    }
    let end = auto_y(y, info, last.value);
    if let Some(left) = all.last().copied()
        && left.x < size.width
    {
        all.push(Point::new(size.width, end));
    }
    // A lane scrolled past its last point is flat at that value.
    if at(last) < HEADER {
        all = vec![Point::new(HEADER, end), Point::new(size.width, end)];
    }
    all
}

/// The track icons, painted by egui over the Nodui view at `area`.
pub(crate) fn overlay(painter: &EguiPainter, area: egui::Rect, m: &Model) {
    let palette = palette_of(m.colors.dark);
    let clip = egui::Rect::from_min_max(
        egui::pos2(area.min.x, area.min.y + RULER),
        egui::pos2(area.min.x + HEADER, area.max.y),
    );
    let painter = painter.with_clip_rect(clip.intersect(painter.clip_rect()));
    for (index, track) in m.project.tracks.iter().enumerate() {
        let y = lane_y(m, index);
        if y + LANE < RULER || y > area.height() {
            continue;
        }
        let r = icon_rect(y);
        let r = egui::Rect::from_min_size(
            area.min + egui::vec2(r.min.x, r.min.y),
            egui::vec2(r.width(), r.height()),
        );
        let kind = track.instrument.as_ref().map(|i| i.kind);
        icons::paint(
            &painter,
            r,
            18.0,
            icons::track(track.kind, kind),
            Ink::Node {
                ink: egui_color(palette.text_primary),
                accent: egui_color(palette.accent_default),
                dark: m.colors.dark,
            },
        );
    }
}

/// The line that moves while playing, drawn on its own so that only it is painted again.
struct Playhead {
    s: Shared,
}

impl Widget for Playhead {
    fn layout(&mut self, _cx: &mut LayoutCx<'_>, constraints: Constraints) -> Size {
        constraints.max
    }

    fn paint(&self, p: &mut Painter, size: Size) {
        let _ = self.s.version.get();
        let beat = self.s.playhead.get();
        let m = self.s.model.borrow();
        let x = x_of(&m, beat);
        if x >= HEADER && x <= size.width {
            p.fill(
                rect(x - 1.0, RULER - 10.0, 2.0, size.height),
                1.0,
                m.colors.accent,
            );
            p.fill(rect(x - 6.0, RULER - 13.0, 12.0, 7.0), 3.0, m.colors.accent);
        }
    }
}
