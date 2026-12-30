// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mixer: one strip per track and the master, with faders, pan, meters and inserts.

use std::time::Instant;

use nodui_kit_core::event::{Button, Cursor, Event, Pointer};
use nodui_kit_core::geometry::{Constraints, Point, Rect, Size};
use nodui_kit_core::scene::Painter;
use nodui_kit_core::tree::{EventCx, LayoutCx, Widget};
use nodui_kit_core::view::View;
use onda_dsp::{EffectKind, SILENCE_DB, gain_to_db};
use onda_project::{Id, Project, Track, TrackKind};
use serde_json::json;

use crate::draw::{chip, label, line, outline, rect};
use crate::i18n::Lang;
use crate::shared::{Action, Model, Shared};
use crate::theme::track_color;

pub(crate) const STRIP: f32 = 92.0;
const HEAD: f32 = 26.0;
const INSERTS: f32 = 84.0;
const PAN: f32 = 26.0;
const BUTTONS: f32 = 28.0;
const FOOT: f32 = 22.0;
/// The fader position of 0 dB.
const UNITY: f32 = 0.793_7;

/// The level in dB at a fader position, 0 at the bottom to 1 (+6 dB) at the top.
pub(crate) fn fader_db(position: f32) -> f32 {
    if position <= 0.01 {
        SILENCE_DB
    } else {
        (60.0 * (position.min(1.0) / UNITY).log10()).clamp(SILENCE_DB, 6.0)
    }
}

pub(crate) fn fader_position(db: f32) -> f32 {
    if db <= SILENCE_DB {
        0.0
    } else {
        (UNITY * 10.0f32.powf(db / 60.0)).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    Fader { track: Id, grab: f32 },
    Pan { track: Id, from: f32, x: f32 },
}

pub(crate) struct Mixer {
    s: Shared,
    size: Size,
    drag: Option<Drag>,
    cursor: Cursor,
    last_down: Option<(Instant, Point)>,
}

fn strips(project: &Project) -> impl Iterator<Item = &Track> {
    project
        .tracks
        .iter()
        .chain(std::iter::once(&project.master))
}

fn strip_x(m: &Model, size: Size, index: usize) -> f32 {
    // The master stays at the right.
    if index == m.project.tracks.len() {
        size.width - STRIP - 4.0
    } else {
        4.0 + index as f32 * STRIP - m.mixer_x
    }
}

/// The vertical extent of the fader.
fn fader_span(size: Size) -> (f32, f32) {
    let top = HEAD + INSERTS + PAN + 12.0;
    let bottom = (size.height - BUTTONS - FOOT - 8.0).max(top + 40.0);
    (top, bottom)
}

fn pan_rect(x: f32) -> Rect {
    rect(x + 8.0, HEAD + INSERTS + 4.0, STRIP - 20.0, 14.0)
}

fn fader_rect(x: f32, size: Size) -> Rect {
    let (top, bottom) = fader_span(size);
    rect(x + 14.0, top - 8.0, 34.0, bottom - top + 16.0)
}

fn mute_chip(x: f32, size: Size) -> Rect {
    rect(x + 12.0, size.height - BUTTONS - FOOT, 26.0, 20.0)
}

fn solo_chip(x: f32, size: Size) -> Rect {
    rect(x + 46.0, size.height - BUTTONS - FOOT, 26.0, 20.0)
}

pub(crate) fn kind_name(lang: Lang, kind: &str) -> &'static str {
    match EffectKind::from_id(kind) {
        Some(EffectKind::Utility) => lang.tr("Utility"),
        Some(EffectKind::Eq) => lang.tr("EQ"),
        Some(EffectKind::Compressor) => lang.tr("Compressor"),
        Some(EffectKind::Limiter) => lang.tr("Limiter"),
        Some(EffectKind::Gate) => lang.tr("Gate"),
        Some(EffectKind::Delay) => lang.tr("Delay"),
        Some(EffectKind::Reverb) => lang.tr("Reverb"),
        Some(EffectKind::Saturator) => lang.tr("Saturator"),
        Some(EffectKind::Chorus) => lang.tr("Chorus"),
        Some(EffectKind::Phaser) => lang.tr("Phaser"),
        Some(EffectKind::AutoFilter) => lang.tr("Auto filter"),
        Some(EffectKind::Tremolo) => lang.tr("Tremolo"),
        Some(EffectKind::Bitcrusher) => lang.tr("Bit crusher"),
        None => lang.tr("Unknown"),
    }
}

impl Mixer {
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

    fn strip_at(&self, m: &Model, at: Point) -> Option<(usize, Id, f32)> {
        // The master covers what is scrolled under it, so look for it first.
        let count = m.project.tracks.len();
        let master_x = strip_x(m, self.size, count);
        if at.x >= master_x {
            return Some((count, m.project.master.id, master_x));
        }
        strips(&m.project)
            .take(count)
            .enumerate()
            .find_map(|(i, t)| {
                let x = strip_x(m, self.size, i);
                (at.x >= x && at.x < x + STRIP).then_some((i, t.id, x))
            })
    }

    fn down(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        let now = Instant::now();
        let double = self.last_down.is_some_and(|(then, q)| {
            now.duration_since(then).as_millis() < 400 && (q.x - at.x).abs() < 6.0
        });
        self.last_down = (!double).then_some((now, at));
        let m = self.s.model.borrow();
        let Some((_, id, x)) = self.strip_at(&m, at) else {
            return false;
        };
        let Some(track) = strips(&m.project).find(|t| t.id == id) else {
            return false;
        };
        let (volume, pan) = (track.volume_db, track.pan);
        let is_master = track.kind == TrackKind::Master;
        if fader_rect(x, self.size).contains(at) {
            if double {
                self.s
                    .run("track.set", json!({ "track": id, "volume_db": 0 }));
                return true;
            }
            let (top, bottom) = fader_span(self.size);
            let knob = bottom - fader_position(volume) * (bottom - top);
            self.drag = Some(Drag::Fader {
                track: id,
                grab: if (at.y - knob).abs() < 9.0 {
                    at.y - knob
                } else {
                    0.0
                },
            });
            self.s.push(Action::BeginGesture);
            cx.capture_pointer();
            drop(m);
            return self.moved(cx, p);
        }
        if pan_rect(x).expand(4.0).contains(at) {
            if double {
                self.s.run("track.set", json!({ "track": id, "pan": 0 }));
                return true;
            }
            self.drag = Some(Drag::Pan {
                track: id,
                from: pan,
                x: at.x,
            });
            self.s.push(Action::BeginGesture);
            cx.capture_pointer();
            return true;
        }
        if mute_chip(x, self.size).contains(at) && !is_master {
            self.s
                .run("track.set", json!({ "track": id, "mute": !track.mute }));
        } else if solo_chip(x, self.size).contains(at) && !is_master {
            self.s
                .run("track.set", json!({ "track": id, "solo": !track.solo }));
        }
        drop(m);
        self.s.push(Action::Select {
            track: Some(id),
            clip: None,
        });
        true
    }

    fn moved(&mut self, cx: &mut EventCx, p: &Pointer) -> bool {
        let at = p.position;
        match self.drag {
            Some(Drag::Fader { track, grab }) => {
                let (top, bottom) = fader_span(self.size);
                let position = ((bottom - (at.y - grab)) / (bottom - top)).clamp(0.0, 1.0);
                let db = (fader_db(position) * 10.0).round() / 10.0;
                self.s
                    .run("track.set", json!({ "track": track, "volume_db": db }));
            }
            Some(Drag::Pan { track, from, x }) => {
                let pan = ((from + (at.x - x) / 60.0).clamp(-1.0, 1.0) * 100.0).round() / 100.0;
                self.s
                    .run("track.set", json!({ "track": track, "pan": pan }));
            }
            None => {
                let m = self.s.model.borrow();
                self.cursor = match self.strip_at(&m, at) {
                    Some((_, _, x)) if fader_rect(x, self.size).contains(at) => {
                        Cursor::ResizeVertical
                    }
                    Some((_, _, x)) if pan_rect(x).expand(4.0).contains(at) => {
                        Cursor::ResizeHorizontal
                    }
                    _ => Cursor::Default,
                };
                return false;
            }
        }
        cx.request_paint();
        true
    }

    fn up(&mut self) -> bool {
        if self.drag.take().is_some() {
            self.s.push(Action::EndGesture);
            return true;
        }
        false
    }
}

impl Widget for Mixer {
    fn layout(&mut self, _cx: &mut LayoutCx<'_>, constraints: Constraints) -> Size {
        let _ = self.s.version.get();
        self.size = constraints.max;
        self.size
    }

    fn paint(&self, p: &mut Painter, size: Size) {
        let _ = self.s.version.get();
        let levels = self.s.levels.get();
        let m = self.s.model.borrow();
        let c = m.colors;
        let lang = m.lang;
        p.fill(rect(0.0, 0.0, size.width, size.height), 0.0, c.sunken);
        for (index, track) in strips(&m.project).enumerate() {
            let x = strip_x(&m, size, index);
            if x + STRIP < 0.0 || x > size.width {
                continue;
            }
            let selected = m.track == Some(track.id);
            let body = rect(x, 4.0, STRIP - 4.0, size.height - 8.0);
            outline(
                p,
                body,
                8.0,
                if selected { c.raised } else { c.panel },
                if selected { c.strong_line } else { c.line },
            );
            p.fill(
                rect(x + 6.0, 8.0, STRIP - 16.0, 3.0),
                1.5,
                track_color(track.color),
            );
            let name = if track.kind == TrackKind::Master {
                lang.tr("Master")
            } else {
                &track.name
            };
            label(p, x + 8.0, 14.0, STRIP - 20.0, 12.0, name, c.text);
            for (i, device) in track.inserts.iter().take(4).enumerate() {
                let y = HEAD + 6.0 + i as f32 * 19.0;
                p.fill(rect(x + 6.0, y, STRIP - 16.0, 17.0), 4.0, c.control);
                let ink = if device.enabled { c.text } else { c.faint };
                label(
                    p,
                    x + 10.0,
                    y + 2.0,
                    STRIP - 24.0,
                    10.5,
                    kind_name(lang, &device.kind),
                    ink,
                );
            }
            if track.inserts.len() > 4 {
                label(
                    p,
                    x + 8.0,
                    HEAD + INSERTS,
                    60.0,
                    10.0,
                    &format!("+{}", track.inserts.len() - 4),
                    c.faint,
                );
            }
            // Pan.
            let pan = pan_rect(x);
            p.fill(
                rect(pan.min.x, pan.min.y + 5.0, pan.width(), 4.0),
                2.0,
                c.track,
            );
            let centre = pan.min.x + pan.width() * 0.5;
            let at = centre + track.pan * pan.width() * 0.5;
            p.fill(
                rect(centre.min(at), pan.min.y + 5.0, (at - centre).abs(), 4.0),
                2.0,
                c.accent,
            );
            p.fill(rect(at - 3.0, pan.min.y + 1.0, 6.0, 12.0), 3.0, c.text);
            // Fader.
            let (top, bottom) = fader_span(size);
            p.fill(rect(x + 29.0, top, 4.0, bottom - top), 2.0, c.track);
            for db in [6.0, 0.0, -6.0, -12.0, -24.0, -48.0] {
                let y = bottom - fader_position(db) * (bottom - top);
                line(p, x + 36.0, y, x + 41.0, y, c.strong_line);
            }
            let knob = bottom - fader_position(track.volume_db) * (bottom - top);
            outline(
                p,
                rect(x + 17.0, knob - 8.0, 28.0, 16.0),
                5.0,
                c.control,
                c.strong_line,
            );
            line(p, x + 21.0, knob, x + 41.0, knob, c.accent);
            // Meters.
            let level = levels.iter().find(|l| l.0 == track.id);
            for (i, value) in [level.map_or(0.0, |l| l.1), level.map_or(0.0, |l| l.2)]
                .into_iter()
                .enumerate()
            {
                let mx = x + 54.0 + i as f32 * 9.0;
                p.fill(rect(mx, top, 6.0, bottom - top), 2.0, c.track);
                if value > 0.0 {
                    let db = gain_to_db(value).max(-60.0);
                    let height = ((db + 60.0) / 66.0).clamp(0.0, 1.0) * (bottom - top);
                    let color = if db > -0.1 {
                        c.danger
                    } else if db > -12.0 {
                        c.warning
                    } else {
                        c.success
                    };
                    p.fill(rect(mx, bottom - height, 6.0, height), 2.0, color);
                }
            }
            if track.kind != TrackKind::Master {
                chip(p, mute_chip(x, size), "M", track.mute, c.warning, &c);
                chip(p, solo_chip(x, size), "S", track.solo, c.accent, &c);
            }
            let text = if track.volume_db <= SILENCE_DB {
                "-inf dB".to_owned()
            } else {
                format!("{:+.1} dB", track.volume_db)
            };
            label(
                p,
                x + 18.0,
                size.height - FOOT,
                STRIP - 24.0,
                11.0,
                &text,
                c.dim,
            );
        }
        line(
            p,
            size.width - STRIP - 8.0,
            4.0,
            size.width - STRIP - 8.0,
            size.height - 4.0,
            c.strong_line,
        );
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
            }
            | Event::PointerCancel => self.up(),
            Event::Wheel { delta, .. } => {
                let mut m = self.s.model.borrow_mut();
                let room = (m.project.tracks.len() as f32 * STRIP
                    - (self.size.width - STRIP - 16.0))
                    .max(0.0);
                m.mixer_x = (m.mixer_x + delta.x + delta.y).clamp(0.0, room);
                drop(m);
                self.s.changed();
                true
            }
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

#[cfg(test)]
mod tests {
    use super::{fader_db, fader_position};

    #[test]
    fn the_fader_scale_goes_both_ways() {
        assert!(fader_db(fader_position(0.0)).abs() < 1e-4);
        for db in [6.0, -3.0, -18.0, -40.0] {
            assert!((fader_db(fader_position(db)) - db).abs() < 1e-3, "{db}");
        }
        assert_eq!(fader_db(0.0), onda_dsp::SILENCE_DB);
        assert_eq!(fader_db(2.0), 6.0);
    }
}
