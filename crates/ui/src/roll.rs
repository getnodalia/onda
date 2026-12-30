// SPDX-License-Identifier: MIT OR Apache-2.0
//! The piano roll of one MIDI clip: keys, notes and velocities.

use std::time::Instant;

use nodui_kit_core::event::{Button, Cursor, Event, Pointer};
use nodui_kit_core::geometry::{Constraints, Point, Size};
use nodui_kit_core::scene::Painter;
use nodui_kit_core::tree::{EventCx, LayoutCx, Widget};
use nodui_kit_core::view::View;
use onda_project::{Content, Id, MidiClip, Note};
use onda_time::Tick;
use serde_json::json;

use crate::draw::{label, line, outline, rect};
use crate::shared::{Action, Model, Shared, beats, grid, snap};
use crate::theme::track_color;

pub(crate) const KEYS: f32 = 52.0;
const RULER: f32 = 20.0;
pub(crate) const ROW: f32 = 13.0;
const VELOCITY: f32 = 54.0;
const EDGE: f32 = 6.0;

#[derive(Clone, Copy, Debug)]
enum Drag {
    Key(u8),
    Move {
        at: Tick,
        pitch: u8,
        grab: f64,
        start: f64,
        to_pitch: u8,
    },
    Resize {
        at: Tick,
        pitch: u8,
        end: f64,
    },
    Velocity {
        at: Tick,
        pitch: u8,
        value: u8,
    },
}

pub(crate) struct Roll {
    s: Shared,
    size: Size,
    drag: Option<Drag>,
    cursor: Cursor,
    last_down: Option<(Instant, Point)>,
}

/// The clip in the roll and its track.
fn open(m: &Model) -> Option<(Id, &MidiClip, [u8; 3])> {
    let id = m.roll?;
    m.project.tracks.iter().find_map(|t| {
        let clip = t.clip(id)?;
        match &clip.content {
            Content::Midi(midi) => Some((t.id, midi, t.color)),
            Content::Audio(_) => None,
        }
    })
}

fn x_of(m: &Model, beat: f64) -> f32 {
    KEYS + ((beat - m.roll_x) * f64::from(m.roll_zoom)) as f32
}

fn beat_of(m: &Model, x: f32) -> f64 {
    (m.roll_x + f64::from(x - KEYS) / f64::from(m.roll_zoom)).max(0.0)
}

fn y_of(m: &Model, pitch: u8) -> f32 {
    RULER + f32::from(127 - pitch) * ROW - m.roll_y
}

fn pitch_at(m: &Model, y: f32) -> u8 {
    let row = ((y - RULER + m.roll_y) / ROW).floor().clamp(0.0, 127.0);
    127 - row as u8
}

fn black(pitch: u8) -> bool {
    matches!(pitch % 12, 1 | 3 | 6 | 8 | 10)
}

fn note_name(pitch: u8) -> String {
    const NAMES: [&str; 12] = [
        "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
    ];
    let name = NAMES.get(usize::from(pitch % 12)).copied().unwrap_or("?");
    format!("{name}{}", i32::from(pitch / 12) - 1)
}

/// The note under a point and whether its right edge is there.
fn note_at(m: &Model, clip: &MidiClip, at: Point) -> Option<(Note, bool)> {
    clip.notes.iter().rev().find_map(|n| {
        let x0 = x_of(m, beats(n.start));
        let x1 = x_of(m, beats(n.start + n.length));
        let y = y_of(m, n.pitch);
        (at.x >= x0 && at.x <= x1.max(x0 + 4.0) && at.y >= y && at.y < y + ROW)
            .then_some((*n, x1 - at.x < EDGE))
    })
}

impl Roll {
    pub fn view(s: Shared) -> View {
        View::new(
            Self {
                s,
                size: Size::ZERO,
                drag: None,
                cursor: Cursor::Default,
                last_down: None,
            },
            Vec::new(),
        )
    }

    fn notes_bottom(&self) -> f32 {
        (self.size.height - VELOCITY).max(RULER)
    }

    fn down(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        let now = Instant::now();
        let double = self.last_down.is_some_and(|(then, q)| {
            now.duration_since(then).as_millis() < 400
                && (q.x - at.x).abs() < 6.0
                && (q.y - at.y).abs() < 6.0
        });
        self.last_down = (!double).then_some((now, at));
        let m = self.s.model.borrow();
        let Some((track, clip, _)) = open(&m) else {
            return false;
        };
        let Some(clip_id) = m.roll else {
            return false;
        };
        if at.y < RULER {
            return true;
        }
        if at.y >= self.notes_bottom() {
            // A velocity stem.
            let hit = clip
                .notes
                .iter()
                .min_by(|a, b| {
                    let d = |n: &Note| (x_of(&m, beats(n.start)) - at.x).abs();
                    d(a).total_cmp(&d(b))
                })
                .filter(|n| (x_of(&m, beats(n.start)) - at.x).abs() < 8.0);
            let Some(n) = hit.copied() else {
                return true;
            };
            self.drag = Some(Drag::Velocity {
                at: n.start,
                pitch: n.pitch,
                value: n.velocity,
            });
            cx.capture_pointer();
            drop(m);
            return self.moved(cx, p);
        }
        let pitch = pitch_at(&m, at.y);
        if at.x < KEYS {
            self.drag = Some(Drag::Key(pitch));
            self.s.push(Action::Audition {
                track,
                pitch,
                velocity: 100,
            });
            cx.capture_pointer();
            return true;
        }
        if let Some((n, edge)) = note_at(&m, clip, at) {
            if double {
                self.s.run(
                    "note.remove",
                    json!({ "clip": clip_id, "at": beats(n.start), "pitch": n.pitch }),
                );
                return true;
            }
            let grab = beat_of(&m, at.x) - beats(n.start);
            drop(m);
            self.s.model.borrow_mut().note = Some((n.start, n.pitch));
            self.s.push(Action::Audition {
                track,
                pitch: n.pitch,
                velocity: n.velocity,
            });
            self.drag = Some(if edge {
                Drag::Resize {
                    at: n.start,
                    pitch: n.pitch,
                    end: beats(n.start + n.length),
                }
            } else {
                Drag::Move {
                    at: n.start,
                    pitch: n.pitch,
                    grab,
                    start: beats(n.start),
                    to_pitch: n.pitch,
                }
            });
            cx.capture_pointer();
            self.s.changed();
            return true;
        }
        if double {
            let g = grid(m.roll_zoom, 4.0).min(1.0);
            let start = (beat_of(&m, at.x) / g).floor() * g;
            self.s.run(
                "note.add",
                json!({ "clip": clip_id, "at": start, "length": g, "pitch": pitch }),
            );
        }
        drop(m);
        self.s.model.borrow_mut().note = None;
        self.s.changed();
        true
    }

    fn moved(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        let bottom = self.notes_bottom();
        let m = self.s.model.borrow();
        let g = grid(m.roll_zoom, 4.0).min(1.0);
        let snapped = |beat: f64| {
            if p.modifiers.alt {
                beat.max(0.0)
            } else {
                snap(beat, g)
            }
        };
        match &mut self.drag {
            None => {
                self.cursor = match open(&m).and_then(|(_, clip, _)| note_at(&m, clip, at)) {
                    Some((_, true)) if at.y < bottom => Cursor::ResizeHorizontal,
                    Some(_) if at.y < bottom => Cursor::Grab,
                    _ if at.x < KEYS => Cursor::Hand,
                    _ => Cursor::Default,
                };
                return false;
            }
            Some(Drag::Key(_)) => return true,
            Some(Drag::Move {
                grab,
                start,
                to_pitch,
                ..
            }) => {
                *start = snapped(beat_of(&m, at.x) - *grab);
                *to_pitch = pitch_at(&m, at.y.min(bottom));
                self.cursor = Cursor::Grabbing;
            }
            Some(Drag::Resize { end, .. }) => *end = snapped(beat_of(&m, at.x)),
            Some(Drag::Velocity { value, .. }) => {
                let t = ((self.size.height - 4.0 - at.y) / (VELOCITY - 10.0)).clamp(0.0, 1.0);
                *value = ((t * 126.0).round() as u8 + 1).min(127);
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
        let m = self.s.model.borrow();
        let Some(clip) = m.roll else {
            return true;
        };
        let track = open(&m).map(|o| o.0);
        drop(m);
        let release = |pitch: u8| {
            if let Some(track) = track {
                self.s.push(Action::Audition {
                    track,
                    pitch,
                    velocity: 0,
                });
            }
        };
        match drag {
            Drag::Key(pitch) => release(pitch),
            Drag::Move {
                at,
                pitch,
                start,
                to_pitch,
                ..
            } => {
                release(pitch);
                if (start - beats(at)).abs() > 1e-6 || to_pitch != pitch {
                    self.s.run(
                        "note.set",
                        json!({ "clip": clip, "at": beats(at), "pitch": pitch,
                                "new_at": start, "new_pitch": to_pitch }),
                    );
                    self.s.model.borrow_mut().note =
                        Some(((start * onda_time::PPQ as f64).round() as Tick, to_pitch));
                }
            }
            Drag::Resize { at, pitch, end } => {
                release(pitch);
                let length = (end - beats(at)).max(1.0 / 32.0);
                self.s.run(
                    "note.set",
                    json!({ "clip": clip, "at": beats(at), "pitch": pitch, "length": length }),
                );
            }
            Drag::Velocity { at, pitch, value } => {
                self.s.run(
                    "note.set",
                    json!({ "clip": clip, "at": beats(at), "pitch": pitch, "velocity": value }),
                );
            }
        }
        true
    }

    fn wheel(&mut self, delta: Point) -> bool {
        let bottom = self.notes_bottom();
        let mut m = self.s.model.borrow_mut();
        let length = open(&m).map_or(4.0, |(_, c, _)| beats(c.length));
        let beats_moved = f64::from(delta.x) / f64::from(m.roll_zoom);
        m.roll_x = (m.roll_x + beats_moved).clamp(0.0, length);
        let max = (128.0 * ROW - (bottom - RULER)).max(0.0);
        m.roll_y = (m.roll_y + delta.y).clamp(0.0, max);
        drop(m);
        self.s.changed();
        true
    }
}

impl Widget for Roll {
    fn layout(&mut self, _cx: &mut LayoutCx<'_>, constraints: Constraints) -> Size {
        let _ = self.s.version.get();
        self.size = constraints.max;
        self.size
    }

    fn paint(&self, p: &mut Painter, size: Size) {
        let _ = self.s.version.get();
        let playhead = self.s.playhead.get();
        let m = self.s.model.borrow();
        let c = m.colors;
        p.fill(rect(0.0, 0.0, size.width, size.height), 0.0, c.sunken);
        let Some((_, clip, color)) = open(&m) else {
            label(
                p,
                24.0,
                24.0,
                size.width - 48.0,
                13.0,
                m.lang.tr("Double-click a MIDI clip to edit its notes."),
                c.dim,
            );
            return;
        };
        let bottom = self.notes_bottom();
        let color = track_color(color);
        // Rows.
        let top = pitch_at(&m, RULER);
        for i in 0..=((bottom - RULER) / ROW) as u8 + 1 {
            let Some(pitch) = top.checked_sub(i) else {
                break;
            };
            let y = y_of(&m, pitch);
            if black(pitch) {
                p.fill(rect(KEYS, y, size.width - KEYS, ROW), 0.0, c.panel);
            }
            if pitch % 12 == 0 {
                line(p, KEYS, y + ROW, size.width, y + ROW, c.strong_line);
            }
        }
        // Beat grid.
        let g = grid(m.roll_zoom, 4.0).min(1.0);
        let mut beat = (m.roll_x / g).floor() * g;
        while x_of(&m, beat) < size.width {
            let x = x_of(&m, beat);
            if x >= KEYS {
                let strong = (beat - beat.round()).abs() < 1e-6;
                line(
                    p,
                    x,
                    RULER,
                    x,
                    size.height,
                    if strong {
                        c.strong_line.mix(c.sunken, 0.6)
                    } else {
                        c.line
                    },
                );
            }
            beat += g;
        }
        // Outside the clip.
        let end = x_of(&m, beats(clip.length));
        if end < size.width {
            p.fill(
                rect(end, RULER, size.width - end, size.height - RULER),
                0.0,
                c.panel,
            );
        }
        // Notes.
        for n in &clip.notes {
            let mut start = beats(n.start);
            let mut length = beats(n.length);
            let mut pitch = n.pitch;
            let mut velocity = n.velocity;
            match self.drag {
                Some(Drag::Move {
                    at,
                    pitch: from,
                    start: s,
                    to_pitch,
                    ..
                }) if at == n.start && from == n.pitch => {
                    start = s;
                    pitch = to_pitch;
                }
                Some(Drag::Resize { at, pitch: of, end }) if at == n.start && of == n.pitch => {
                    length = (end - start).max(1.0 / 32.0);
                }
                Some(Drag::Velocity {
                    at,
                    pitch: of,
                    value,
                }) if at == n.start && of == n.pitch => {
                    velocity = value;
                }
                _ => {}
            }
            let x0 = x_of(&m, start);
            let x1 = x_of(&m, start + length);
            if x1 < KEYS || x0 > size.width {
                continue;
            }
            let y = y_of(&m, pitch);
            let selected = m.note == Some((n.start, n.pitch));
            let shade = color.mix(c.sunken, 0.45 * (1.0 - f32::from(velocity) / 127.0));
            if y >= RULER - ROW && y < bottom {
                outline(
                    p,
                    rect(
                        x0.max(KEYS),
                        y + 1.0,
                        (x1 - x0.max(KEYS)).max(3.0),
                        ROW - 2.0,
                    ),
                    2.0,
                    shade,
                    if selected { c.text } else { color },
                );
            }
            // Velocity stem.
            if x0 >= KEYS {
                let h = f32::from(velocity) / 127.0 * (VELOCITY - 10.0);
                p.fill(rect(x0, size.height - 4.0 - h, 3.0, h), 1.0, color);
                p.fill(rect(x0 - 1.0, size.height - 6.0 - h, 5.0, 5.0), 2.5, color);
            }
        }
        // Keys, over the rows.
        p.fill(rect(0.0, RULER, KEYS, bottom - RULER), 0.0, c.raised);
        for i in 0..=((bottom - RULER) / ROW) as u8 + 1 {
            let Some(pitch) = top.checked_sub(i) else {
                break;
            };
            let y = y_of(&m, pitch);
            if black(pitch) {
                p.fill(rect(0.0, y, KEYS * 0.65, ROW), 0.0, c.text);
            }
            line(p, 0.0, y + ROW, KEYS, y + ROW, c.line);
            if pitch % 12 == 0 && y + ROW <= bottom {
                label(
                    p,
                    KEYS - 24.0,
                    y - 1.0,
                    24.0,
                    10.0,
                    &note_name(pitch),
                    c.dim,
                );
            }
        }
        // Velocity lane and ruler.
        line(p, 0.0, bottom, size.width, bottom, c.strong_line);
        p.fill(
            rect(0.0, bottom + 1.0, KEYS, size.height - bottom),
            0.0,
            c.panel,
        );
        label(
            p,
            6.0,
            bottom + 8.0,
            KEYS - 8.0,
            10.0,
            m.lang.tr("Vel."),
            c.faint,
        );
        p.fill(rect(0.0, 0.0, size.width, RULER), 0.0, c.panel);
        let mut beat = m.roll_x.floor();
        while x_of(&m, beat) < size.width {
            let x = x_of(&m, beat);
            if x >= KEYS {
                let bar = (beat / 4.0).floor() as u64 + 1;
                let part = (beat % 4.0) as u64 + 1;
                label(p, x + 3.0, 3.0, 40.0, 10.0, &format!("{bar}.{part}"), c.dim);
            }
            beat += 1.0;
        }
        line(p, 0.0, RULER, size.width, RULER, c.strong_line);
        line(p, KEYS, 0.0, KEYS, size.height, c.strong_line);
        // Playhead, relative to the clip.
        if let Some(start) = m
            .roll
            .and_then(|id| m.project.clip(id))
            .map(|clip| beats(clip.start))
        {
            let x = x_of(&m, playhead - start);
            if playhead >= start && playhead - start <= beats(clip.length) && x >= KEYS {
                line(p, x, 0.0, x, size.height, c.text);
            }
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
                if let Some(Drag::Key(pitch)) = self.drag.take() {
                    let track = open(&self.s.model.borrow()).map(|o| o.0);
                    if let Some(track) = track {
                        self.s.push(Action::Audition {
                            track,
                            pitch,
                            velocity: 0,
                        });
                    }
                }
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
