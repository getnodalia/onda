// SPDX-License-Identifier: MIT OR Apache-2.0
//! The arrangement: ruler, track headers and clips on a timeline, drawn on Nodui.

use std::time::Instant;

use nodui_kit_core::event::{Button, Cursor, Event, Pointer};
use nodui_kit_core::geometry::{Constraints, Point, Rect, Size};
use nodui_kit_core::scene::Painter;
use nodui_kit_core::tree::{EventCx, LayoutCx, Widget};
use nodui_kit_core::view::View;
use onda_project::{Clip, Content, Id, Project, Target, Track, TrackKind};
use onda_time::Tick;
use serde_json::json;

use crate::draw::{chip, label, line, outline, rect};
use crate::shared::{Action, Model, Shared, beats, grid, snap};
use crate::theme::track_color;

pub(crate) const HEADER: f32 = 188.0;
pub(crate) const RULER: f32 = 28.0;
pub(crate) const LANE: f32 = 70.0;
const EDGE: f32 = 7.0;

#[derive(Clone, Copy, Debug)]
enum Drag {
    Move {
        clip: Id,
        /// Beats from the clip's start to where it was grabbed.
        grab: f64,
        from_start: f64,
        from_track: Id,
        start: f64,
        track: Id,
    },
    Trim {
        clip: Id,
        left: bool,
        from: f64,
        at: f64,
    },
    Seek,
    Loop {
        anchor: f64,
        end: f64,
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

/// Where a clip begins and ends, in beats.
fn span(project: &Project, clip: &Clip) -> (f64, f64) {
    (beats(clip.start), beats(project.clip_end_tick(clip)))
}

fn mute_chip(y: f32) -> Rect {
    rect(12.0, y + 38.0, 24.0, 20.0)
}

fn solo_chip(y: f32) -> Rect {
    rect(40.0, y + 38.0, 24.0, 20.0)
}

fn arm_chip(y: f32) -> Rect {
    rect(68.0, y + 38.0, 24.0, 20.0)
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

    /// The clip under a point of the lanes, and whether an edge (left or right) is there.
    fn hit(m: &Model, at: Point) -> Option<(Id, Id, Option<bool>)> {
        let track = m.project.tracks.get(lane_at(m, at.y)?)?;
        track.clips.iter().rev().find_map(|clip| {
            let (start, end) = span(&m.project, clip);
            let (x0, x1) = (x_of(m, start), x_of(m, end));
            (at.x >= x0 && at.x <= x1).then(|| {
                let edge = if at.x - x0 < EDGE {
                    Some(true)
                } else if x1 - at.x < EDGE {
                    Some(false)
                } else {
                    None
                };
                (track.id, clip.id, edge)
            })
        })
    }

    fn down(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        let double = self.double(at);
        let m = self.s.model.borrow();
        let bar = bar_beats(&m.project);
        let g = grid(m.zoom, bar);
        if at.y < RULER {
            if at.x < HEADER {
                return false;
            }
            let beat = beat_of(&m, at.x);
            let beat = if p.modifiers.alt { beat } else { snap(beat, g) };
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
            return true;
        }
        if at.x < HEADER {
            let Some(index) = lane_at(&m, at.y) else {
                return false;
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
            }
            self.s.push(Action::Select {
                track: Some(id),
                clip: None,
            });
            return true;
        }
        if let Some((track, clip, edge)) = Self::hit(&m, at) {
            let Some(c) = m.project.clip(clip) else {
                return true;
            };
            let (start, end) = span(&m.project, c);
            let midi = matches!(c.content, Content::Midi(_));
            let grab = beat_of(&m, at.x) - start;
            drop(m);
            self.s.push(Action::Select {
                track: Some(track),
                clip: Some(clip),
            });
            if double && midi {
                self.s.push(Action::OpenRoll(clip));
                return true;
            }
            self.drag = Some(match edge {
                Some(left) => {
                    let from = if left { start } else { end };
                    Drag::Trim {
                        clip,
                        left,
                        from,
                        at: from,
                    }
                }
                None => Drag::Move {
                    clip,
                    grab,
                    from_start: start,
                    from_track: track,
                    start,
                    track,
                },
            });
            cx.capture_pointer();
            return true;
        }
        let track = lane_at(&m, at.y).and_then(|i| m.project.tracks.get(i));
        let selected = track.map(|t| t.id);
        if double
            && let Some(t) = track
            && t.kind == TrackKind::Instrument
        {
            let at_beat = (beat_of(&m, at.x) / bar).floor() * bar;
            self.s.run(
                "clip.add_midi",
                json!({ "track": t.id, "at": at_beat.max(0.0) }),
            );
        }
        self.s.push(Action::Select {
            track: selected,
            clip: None,
        });
        true
    }

    fn moved(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        let m = self.s.model.borrow();
        let g = grid(m.zoom, bar_beats(&m.project));
        let snapped = |beat: f64| {
            if p.modifiers.alt {
                beat.max(0.0)
            } else {
                snap(beat, g)
            }
        };
        match &mut self.drag {
            None => {
                self.cursor = match Self::hit(&m, at) {
                    Some((_, _, Some(_))) if at.x > HEADER => Cursor::ResizeHorizontal,
                    Some(_) if at.x > HEADER => Cursor::Grab,
                    _ => Cursor::Default,
                };
                return false;
            }
            Some(Drag::Seek) => {
                let beat = snapped(beat_of(&m, at.x));
                drop(m);
                self.s.push(Action::Seek(to_tick(beat)));
                return true;
            }
            Some(Drag::Loop { end, .. }) => *end = snapped(beat_of(&m, at.x)),
            Some(Drag::Trim { at: edge, .. }) => *edge = snapped(beat_of(&m, at.x)),
            Some(Drag::Move {
                grab,
                start,
                track,
                from_track,
                ..
            }) => {
                *start = snapped(beat_of(&m, at.x) - *grab);
                let kind = m
                    .project
                    .track(*from_track)
                    .map_or(TrackKind::Audio, |t| t.kind);
                if let Some(t) = lane_at(&m, at.y).and_then(|i| m.project.tracks.get(i))
                    && t.kind == kind
                {
                    *track = t.id;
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
            Drag::Move {
                clip,
                from_start,
                from_track,
                start,
                track,
                ..
            } => {
                if (start - from_start).abs() > 1e-6 || track != from_track {
                    self.s.run(
                        "clip.move",
                        json!({ "clip": clip, "at": start, "track": track }),
                    );
                    self.s.push(Action::Select {
                        track: Some(track),
                        clip: Some(clip),
                    });
                }
            }
        }
        true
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

fn to_tick(beat: f64) -> Tick {
    (beat.max(0.0) * onda_time::PPQ as f64).round() as Tick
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
        let m = self.s.model.borrow();
        let c = m.colors;
        let lang = m.lang;
        p.fill(rect(0.0, 0.0, size.width, size.height), 0.0, c.sunken);
        let bar = bar_beats(&m.project);
        let g = grid(m.zoom, bar);

        // Lanes and grid.
        for index in 0..m.project.tracks.len() {
            let y = lane_y(&m, index);
            if y + LANE < RULER || y > size.height {
                continue;
            }
            let selected = m.project.tracks.get(index).map(|t| t.id) == m.track;
            if selected {
                p.fill(rect(HEADER, y, size.width - HEADER, LANE), 0.0, c.raised);
            }
            line(p, HEADER, y + LANE, size.width, y + LANE, c.line);
        }
        let first = (m.scroll_x / g).floor() * g;
        let mut beat = first;
        while x_of(&m, beat) < size.width {
            let x = x_of(&m, beat);
            if x >= HEADER {
                let on_bar = (beat / bar - (beat / bar).round()).abs() < 1e-6;
                let color = if on_bar {
                    c.strong_line.mix(c.sunken, 0.6)
                } else {
                    c.line
                };
                line(p, x, RULER, x, size.height, color);
            }
            beat += g;
        }

        // Loop region and ruler.
        p.fill(rect(0.0, 0.0, size.width, RULER), 0.0, c.panel);
        let loop_span = match self.drag {
            Some(Drag::Loop { anchor, end }) => Some((anchor.min(end), anchor.max(end), true)),
            _ => m
                .project
                .loop_region
                .map(|l| (beats(l.start), beats(l.end), l.enabled)),
        };
        if let Some((a, b, on)) = loop_span {
            let (x0, x1) = (x_of(&m, a).max(HEADER), x_of(&m, b).max(HEADER));
            let color = if on { c.accent } else { c.track };
            p.fill(rect(x0, RULER - 6.0, x1 - x0, 5.0), 2.0, color);
        }
        let step = if f64::from(m.zoom) * bar >= 34.0 {
            1
        } else {
            (34.0 / (f64::from(m.zoom) * bar)).ceil() as u64
        };
        let mut n = (m.scroll_x / bar).floor().max(0.0) as u64;
        n -= n % step;
        while x_of(&m, n as f64 * bar) < size.width {
            let x = x_of(&m, n as f64 * bar);
            if x >= HEADER {
                line(p, x, 16.0, x, RULER, c.strong_line);
                label(p, x + 4.0, 4.0, 48.0, 11.0, &format!("{}", n + 1), c.dim);
            }
            n += step;
        }
        for marker in &m.project.markers {
            let x = x_of(&m, beats(marker.at));
            if x >= HEADER && x < size.width {
                line(p, x, 2.0, x, RULER, c.accent);
                label(p, x + 22.0, 4.0, 110.0, 11.0, &marker.name, c.accent);
            }
        }
        line(p, 0.0, RULER, size.width, RULER, c.strong_line);

        // Clips.
        for (index, track) in m.project.tracks.iter().enumerate() {
            let y = lane_y(&m, index);
            if y + LANE < RULER || y > size.height {
                continue;
            }
            for clip in &track.clips {
                let mut shown = clip.clone();
                let mut y = y;
                match self.drag {
                    Some(Drag::Move {
                        clip: id,
                        start,
                        track: to,
                        ..
                    }) if id == clip.id => {
                        shown.start = to_tick(start);
                        if let Some(i) = m.project.tracks.iter().position(|t| t.id == to) {
                            y = lane_y(&m, i);
                        }
                    }
                    _ => {}
                }
                let (mut a, mut b) = span(&m.project, &shown);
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
                self.clip(p, &m, track, &shown, (a, b), y, size.width);
            }
            // Volume automation, if any.
            if let Some(lane) = track.lane(&Target::Volume) {
                let to_y =
                    |db: f32| y + LANE - 6.0 - (db + 48.0).clamp(0.0, 60.0) / 60.0 * (LANE - 12.0);
                let points: Vec<Point> = lane
                    .points
                    .iter()
                    .map(|pt| Point::new(x_of(&m, beats(pt.at)), to_y(pt.value)))
                    .collect();
                if let (Some(first), Some(last)) = (points.first().copied(), points.last().copied())
                {
                    let mut all = vec![Point::new(HEADER, first.y)];
                    all.extend(points.iter().copied().filter(|q| q.x >= HEADER));
                    all.push(Point::new(size.width.max(last.x), last.y));
                    p.line(
                        all,
                        nodui_kit_core::scene::Stroke {
                            width: 1.5,
                            color: c.warning,
                        },
                    );
                }
            }
        }

        // Track headers over everything scrolled under them.
        p.fill(rect(0.0, RULER, HEADER, size.height - RULER), 0.0, c.panel);
        line(p, HEADER, 0.0, HEADER, size.height, c.strong_line);
        for (index, track) in m.project.tracks.iter().enumerate() {
            let y = lane_y(&m, index);
            if y + LANE < RULER || y > size.height {
                continue;
            }
            if Some(track.id) == m.track {
                p.fill(rect(0.0, y, HEADER, LANE), 0.0, c.raised);
            }
            p.fill(rect(0.0, y, 4.0, LANE), 0.0, track_color(track.color));
            label(p, 12.0, y + 10.0, HEADER - 20.0, 13.0, &track.name, c.text);
            chip(p, mute_chip(y), "M", track.mute, c.warning, &c);
            chip(p, solo_chip(y), "S", track.solo, c.accent, &c);
            if track.kind == TrackKind::Audio {
                chip(p, arm_chip(y), "R", track.arm, c.danger, &c);
            }
            let kind = match track.kind {
                TrackKind::Audio => lang.tr("Audio"),
                TrackKind::Instrument => lang.tr("Instrument"),
                TrackKind::Bus => lang.tr("Bus"),
                TrackKind::Master => lang.tr("Master"),
            };
            label(p, 102.0, y + 41.0, 80.0, 11.0, kind, c.faint);
            line(p, 0.0, y + LANE, HEADER, y + LANE, c.line);
        }
        p.fill(rect(0.0, 0.0, HEADER, RULER), 0.0, c.panel);
        label(p, 12.0, 6.0, HEADER - 20.0, 12.0, lang.tr("Tracks"), c.dim);
        line(p, 0.0, RULER, HEADER, RULER, c.strong_line);
        if m.project.tracks.is_empty() {
            label(
                p,
                HEADER + 24.0,
                RULER + 24.0,
                size.width - HEADER - 48.0,
                14.0,
                lang.tr("Add a track or import audio to begin."),
                c.dim,
            );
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
    ) {
        let c = m.colors;
        let (x0, x1) = (x_of(m, a), x_of(m, b));
        if x1 < HEADER || x0 > width {
            return;
        }
        let color = track_color(track.color);
        let body = rect(x0, y + 3.0, x1 - x0, LANE - 6.0);
        let selected = m.clip == Some(clip.id);
        let fill = color.mix(c.panel, 0.72);
        outline(p, body, 5.0, fill, if selected { c.text } else { color });
        let title = if clip.name.is_empty() {
            &track.name
        } else {
            &clip.name
        };
        let left = x0.max(HEADER);
        label(
            p,
            left + 6.0,
            y + 5.0,
            x1 - left - 10.0,
            11.0,
            title,
            c.text,
        );
        let (top, bottom) = (y + 21.0, y + LANE - 6.0);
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
                    p.line(points, nodui_kit_core::scene::Stroke { width: 1.0, color });
                }
                // Fades.
                let x_frame = |frame: u64| {
                    let tick = tempo.tick_at(start + frame, rate);
                    x_of(m, beats(tick))
                };
                if audio.fade_in > 0 {
                    line(p, x0, bottom, x_frame(audio.fade_in), top, c.text);
                }
                if audio.fade_out > 0 {
                    line(
                        p,
                        x_frame(audio.frames - audio.fade_out),
                        top,
                        x1,
                        bottom,
                        c.text,
                    );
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
                    p.fill(rect(nx0, ny, nx1 - nx0 - 1.0, row.max(2.0)), 1.0, color);
                }
            }
        }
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
            line(p, x, 0.0, x, size.height, m.colors.text);
        }
    }
}
