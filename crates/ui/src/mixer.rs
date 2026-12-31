// SPDX-License-Identifier: MIT OR Apache-2.0
//! The mixer: one strip per track and the master, with faders, pan, meters and inserts.

use std::f32::consts::{PI, TAU};
use std::time::Instant;

use egui::Painter as EguiPainter;
use nodalia_theme::for_egui::color as egui_color;

use nodui_kit_core::event::{Button, Cursor, Event, Pointer};
use nodui_kit_core::geometry::{Constraints, Point, Rect, Size};
use nodui_kit_core::scene::{Color, Painter, Stroke};
use nodui_kit_core::tree::{EventCx, LayoutCx, Widget};
use nodui_kit_core::view::View;
use onda_dsp::{EffectKind, SILENCE_DB, gain_to_db};
use onda_project::{Id, MAX_OUTPUTS, Project, Track, TrackKind};
use serde_json::json;

use crate::draw::{chip, label, line, outline, rect};
use crate::i18n::Lang;
use crate::icons::{self, Ink};
use crate::plugins::device_name;
use crate::shared::{Action, Level, Model, Shared};
use crate::theme::{palette_of, track_color};

pub(crate) const STRIP: f32 = 112.0;
/// Where the list of inserts starts, and its rows.
const INSERTS_TOP: f32 = 46.0;
const INSERT_ROW: f32 = 19.0;
const INSERT_ROWS: usize = 5;
const SENDS_TOP: f32 = INSERTS_TOP + INSERT_ROW * INSERT_ROWS as f32 + 4.0;
/// Centre of the pan knob.
const PAN_Y: f32 = SENDS_TOP + 52.0;
const PAN_RADIUS: f32 = 13.0;
const FADER_TOP: f32 = PAN_Y + 38.0;
const BUTTONS: f32 = 30.0;
const FOOT: f32 = 26.0;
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
    Pan { track: Id, from: f32, at: Point },
    Place { track: Id, x: f32 },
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
        size.width - STRIP - 2.0
    } else {
        6.0 + index as f32 * STRIP - m.mixer_x
    }
}

/// The vertical extent of the fader.
fn fader_span(size: Size) -> (f32, f32) {
    let bottom = (size.height - BUTTONS - FOOT - 12.0).max(FADER_TOP + 40.0);
    (FADER_TOP, bottom)
}

fn pan_rect(x: f32) -> Rect {
    rect(
        x + STRIP * 0.5 - PAN_RADIUS - 6.0,
        PAN_Y - PAN_RADIUS - 4.0,
        PAN_RADIUS * 2.0 + 12.0,
        PAN_RADIUS * 2.0 + 8.0,
    )
}

/// Half the side of the surround pad that replaces the pan knob.
const PAD: f32 = 16.0;

fn pad_centre(x: f32) -> Point {
    Point::new(x + (STRIP - 6.0) * 0.5, PAN_Y)
}

/// Where in the room a point of the strip's pad is: left to right and back to front, -1 to 1.
fn pad_position(x: f32, at: Point) -> (f32, f32) {
    let centre = pad_centre(x);
    let round = |v: f32| (v.clamp(-1.0, 1.0) * 100.0).round() / 100.0;
    (
        round((at.x - centre.x) / PAD),
        round((centre.y - at.y) / PAD),
    )
}

/// Whether the strip places its track among the speakers, rather than panning it.
fn placed(m: &Model, track: &Track) -> bool {
    m.project.layout.is_surround() && matches!(track.kind, TrackKind::Audio | TrackKind::Instrument)
}

/// Whether the strip carries every channel of a surround mix.
fn full_format(m: &Model, track: &Track) -> bool {
    m.project.layout.is_surround() && matches!(track.kind, TrackKind::Bus | TrackKind::Master)
}

fn fader_rect(x: f32, size: Size) -> Rect {
    let (top, bottom) = fader_span(size);
    rect(x + 20.0, top - 8.0, 40.0, bottom - top + 16.0)
}

fn mute_chip(x: f32, size: Size) -> Rect {
    rect(
        x + STRIP * 0.5 - 32.0,
        size.height - BUTTONS - FOOT,
        28.0,
        21.0,
    )
}

fn solo_chip(x: f32, size: Size) -> Rect {
    rect(
        x + STRIP * 0.5 + 4.0,
        size.height - BUTTONS - FOOT,
        28.0,
        21.0,
    )
}

/// The inserts and sends of a strip: clicking them opens the devices.
fn device_area(x: f32) -> Rect {
    rect(x + 8.0, INSERTS_TOP, STRIP - 20.0, SENDS_TOP - INSERTS_TOP)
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

/// An arc of a pan knob, -1 to 1 spread over 270 degrees.
fn arc(centre: Point, radius: f32, from: f32, to: f32) -> Vec<Point> {
    let angle = |v: f32| PI * 1.5 + v * PI * 0.75;
    let steps = (((to - from).abs() * PI * 0.75 / TAU * 40.0).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let a = angle(from + (to - from) * i as f32 / steps as f32);
            Point::new(centre.x + radius * a.cos(), centre.y + radius * a.sin())
        })
        .collect()
}

fn pan_text(pan: f32) -> String {
    let percent = (pan * 100.0).round() as i32;
    match percent.cmp(&0) {
        std::cmp::Ordering::Equal => "C".to_owned(),
        std::cmp::Ordering::Less => format!("L{}", -percent),
        std::cmp::Ordering::Greater => format!("R{percent}"),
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
                grab: if (at.y - knob).abs() < 10.0 {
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
        if placed(&m, track) && pan_rect(x).contains(at) {
            if double {
                self.s
                    .run("track.set", json!({ "track": id, "pan": 0, "front": 1 }));
                return true;
            }
            self.drag = Some(Drag::Place { track: id, x });
            self.s.push(Action::BeginGesture);
            cx.capture_pointer();
            drop(m);
            return self.moved(cx, p);
        }
        if !full_format(&m, track) && pan_rect(x).contains(at) {
            if double {
                self.s.run("track.set", json!({ "track": id, "pan": 0 }));
                return true;
            }
            self.drag = Some(Drag::Pan {
                track: id,
                from: pan,
                at,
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
        } else if device_area(x).contains(at) || double {
            self.s.push(Action::OpenDevices(id));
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
            Some(Drag::Pan {
                track,
                from,
                at: start,
            }) => {
                let travel = (at.x - start.x) - (at.y - start.y);
                let pan = ((from + travel / 80.0).clamp(-1.0, 1.0) * 100.0).round() / 100.0;
                self.s
                    .run("track.set", json!({ "track": track, "pan": pan }));
            }
            Some(Drag::Place { track, x }) => {
                let (pan, front) = pad_position(x, at);
                self.s.run(
                    "track.set",
                    json!({ "track": track, "pan": pan, "front": front }),
                );
            }
            None => {
                let m = self.s.model.borrow();
                self.cursor = match self.strip_at(&m, at) {
                    Some((_, _, x)) if fader_rect(x, self.size).contains(at) => {
                        Cursor::ResizeVertical
                    }
                    Some((_, id, x)) if pan_rect(x).contains(at) => {
                        match strips(&m.project).find(|t| t.id == id) {
                            Some(t) if placed(&m, t) => Cursor::Hand,
                            Some(t) if full_format(&m, t) => Cursor::Default,
                            _ => Cursor::ResizeHorizontal,
                        }
                    }
                    Some((_, _, x)) if device_area(x).contains(at) => Cursor::Hand,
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

    fn strip(
        &self,
        p: &mut Painter,
        m: &Model,
        size: Size,
        track: &Track,
        x: f32,
        level: Option<&Level>,
    ) {
        let c = m.colors;
        let lang = m.lang;
        let selected = m.track == Some(track.id);
        let body = rect(x, 6.0, STRIP - 6.0, size.height - 12.0);
        outline(
            p,
            body,
            12.0,
            if selected { c.raised } else { c.sunken },
            if selected { c.accent } else { c.line },
        );
        p.fill(
            rect(x + 12.0, 6.0, STRIP - 30.0, 3.0),
            1.5,
            track_color(track.color),
        );
        let name = if track.kind == TrackKind::Master {
            lang.tr("Master")
        } else {
            &track.name
        };
        // The icon is painted by the overlay, left of the name.
        label(p, x + 34.0, 20.0, STRIP - 44.0, 12.5, name, c.text);
        // Inserts.
        let shown = if track.inserts.len() > INSERT_ROWS {
            INSERT_ROWS - 1
        } else {
            track.inserts.len()
        };
        for i in 0..INSERT_ROWS {
            let y = INSERTS_TOP + i as f32 * INSERT_ROW;
            let slot = rect(x + 8.0, y, STRIP - 22.0, INSERT_ROW - 3.0);
            let device = track.inserts.get(i).filter(|_| i < shown);
            match device {
                Some(device) => {
                    p.fill(slot, 5.0, c.control);
                    let dot = if device.enabled { c.accent } else { c.faint };
                    p.fill(rect(x + 13.0, y + 6.0, 4.0, 4.0), 2.0, dot);
                    let ink = if device.enabled { c.text } else { c.faint };
                    label(
                        p,
                        x + 22.0,
                        y + 1.0,
                        STRIP - 40.0,
                        10.5,
                        &device_name(lang, m.externals(), &device.kind),
                        ink,
                    );
                }
                None if i == shown && track.inserts.len() > shown => {
                    label(
                        p,
                        x + 14.0,
                        y + 1.0,
                        STRIP - 30.0,
                        10.5,
                        &format!("+{}", track.inserts.len() - shown),
                        c.dim,
                    );
                }
                None => {
                    p.fill(slot, 5.0, c.track.mix(c.sunken, 0.88));
                }
            }
        }
        // Sends.
        for (i, send) in track.sends.iter().take(2).enumerate() {
            let y = SENDS_TOP + i as f32 * 13.0;
            let bus = m
                .project
                .track(send.target)
                .map_or("?", |t| t.name.as_str());
            label(
                p,
                x + 10.0,
                y,
                STRIP - 26.0,
                10.0,
                &format!("→ {bus}  {:.0}", send.level_db),
                c.dim,
            );
        }
        if placed(m, track) {
            self.pad(p, m, track, x);
        } else if full_format(m, track) {
            label(
                p,
                x + (STRIP - 6.0) * 0.5 - 14.0,
                PAN_Y - 7.0,
                40.0,
                12.0,
                m.project.layout.id(),
                c.dim,
            );
        } else {
            self.pan(p, m, track, x);
        }
        self.fader(p, m, size, track, x, level);
        if track.kind != TrackKind::Master {
            chip(p, mute_chip(x, size), "M", track.mute, c.warning, &c);
            chip(p, solo_chip(x, size), "S", track.solo, c.accent, &c);
        }
        let text = if track.volume_db <= SILENCE_DB {
            "-∞ dB".to_owned()
        } else {
            format!("{:+.1} dB", track.volume_db)
        };
        label(
            p,
            x + STRIP * 0.5 - 24.0,
            size.height - FOOT + 2.0,
            64.0,
            11.0,
            &text,
            c.text,
        );
    }

    fn pan(&self, p: &mut Painter, m: &Model, track: &Track, x: f32) {
        let c = m.colors;
        let centre = Point::new(x + (STRIP - 6.0) * 0.5, PAN_Y);
        outline(
            p,
            rect(centre.x - 8.0, centre.y - 8.0, 16.0, 16.0),
            8.0,
            c.control,
            c.line,
        );
        let ring = |width, color| Stroke { width, color };
        p.line(arc(centre, PAN_RADIUS, -1.0, 1.0), ring(3.0, c.track));
        if track.pan.abs() > 0.005 {
            p.line(arc(centre, PAN_RADIUS, 0.0, track.pan), ring(3.0, c.accent));
        }
        let a = PI * 1.5 + track.pan * PI * 0.75;
        p.line(
            vec![
                Point::new(centre.x + 2.0 * a.cos(), centre.y + 2.0 * a.sin()),
                Point::new(centre.x + 8.0 * a.cos(), centre.y + 8.0 * a.sin()),
            ],
            ring(2.0, c.text),
        );
        label(
            p,
            centre.x - 14.0,
            PAN_Y + PAN_RADIUS + 4.0,
            32.0,
            10.0,
            &pan_text(track.pan),
            c.dim,
        );
    }

    /// The room seen from above, with the speakers at ear level and where the track is.
    fn pad(&self, p: &mut Painter, m: &Model, track: &Track, x: f32) {
        let c = m.colors;
        let centre = pad_centre(x);
        outline(
            p,
            rect(
                centre.x - PAD - 3.0,
                centre.y - PAD - 3.0,
                PAD * 2.0 + 6.0,
                PAD * 2.0 + 6.0,
            ),
            6.0,
            c.control,
            c.line,
        );
        let at = |x: f32, y: f32| Point::new(centre.x + x * PAD, centre.y - y * PAD);
        for speaker in m.project.layout.speakers() {
            if speaker.z > 0.0 || speaker.name == "LFE" {
                continue;
            }
            let s = at(speaker.x, speaker.y);
            p.fill(rect(s.x - 1.5, s.y - 1.5, 3.0, 3.0), 1.5, c.faint);
        }
        let place = &track.surround;
        let left = at((track.pan - place.width).clamp(-1.0, 1.0), place.front);
        let right = at((track.pan + place.width).clamp(-1.0, 1.0), place.front);
        p.line(
            vec![left, right],
            Stroke {
                width: 1.5,
                color: c.accent,
            },
        );
        let dot = at(track.pan, place.front);
        p.fill(rect(dot.x - 3.5, dot.y - 3.5, 7.0, 7.0), 3.5, c.accent);
    }

    fn fader(
        &self,
        p: &mut Painter,
        m: &Model,
        size: Size,
        track: &Track,
        x: f32,
        level: Option<&Level>,
    ) {
        let c = m.colors;
        let (top, bottom) = fader_span(size);
        let span = bottom - top;
        p.fill(rect(x + 38.0, top, 4.0, span), 2.0, c.track);
        for db in [6.0, 0.0, -6.0, -12.0, -24.0, -48.0] {
            let y = bottom - fader_position(db) * span;
            line(p, x + 18.0, y, x + 23.0, y, c.strong_line);
            label(
                p,
                x + 6.0,
                y - 14.0,
                20.0,
                9.0,
                &format!("{db:.0}"),
                c.faint,
            );
        }
        let knob = bottom - fader_position(track.volume_db) * span;
        p.fill(rect(x + 38.0, knob, 4.0, bottom - knob), 2.0, c.accent);
        outline(
            p,
            rect(x + 26.0, knob - 9.0, 28.0, 18.0),
            6.0,
            c.control,
            c.strong_line,
        );
        line(p, x + 31.0, knob, x + 49.0, knob, c.text);
        // Meters, with the recent peak.
        let height_of =
            |value: f32| ((gain_to_db(value).max(-60.0) + 60.0) / 66.0).clamp(0.0, 1.0) * span;
        let color_of = |value: f32| -> Color {
            let db = gain_to_db(value);
            if db > -0.1 {
                c.danger
            } else if db > -12.0 {
                c.warning
            } else {
                c.success
            }
        };
        let hold = level.map_or(0.0, |l| l.hold);
        // One bar for each side, or one for every speaker of a bus or master in surround.
        let stereo = [
            level.map_or(0.0, |l| l.left),
            level.map_or(0.0, |l| l.right),
        ];
        let (values, from, step): (&[f32], f32, f32) = if full_format(m, track) {
            let count = m.project.layout.channels();
            let values = level.map_or(&[0.0; MAX_OUTPUTS][..], |l| &l.channels[..]);
            (
                values.get(..count).unwrap_or(values),
                x + 61.0,
                44.0 / count as f32,
            )
        } else {
            (&stereo, x + 66.0, 9.0)
        };
        let width = (step - 0.75).min(6.0);
        for (i, &value) in values.iter().enumerate() {
            let mx = from + i as f32 * step;
            p.fill(rect(mx, top, width, span), width * 0.33, c.track);
            if value > 0.0 {
                let height = height_of(value);
                p.fill(
                    rect(mx, bottom - height, width, height),
                    width * 0.33,
                    color_of(value),
                );
            }
        }
        if hold > 0.0 {
            let y = bottom - height_of(hold);
            let across = step * values.len().saturating_sub(1) as f32 + width;
            p.fill(rect(from, y - 1.0, across, 2.0), 1.0, color_of(hold));
            let db = gain_to_db(hold);
            label(
                p,
                x + 64.0,
                top - 14.0,
                36.0,
                9.0,
                &format!("{db:.0}"),
                color_of(hold),
            );
        }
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
        p.fill(rect(0.0, 0.0, size.width, size.height), 0.0, c.panel);
        for (index, track) in strips(&m.project).enumerate() {
            let x = strip_x(&m, size, index);
            if x + STRIP < 0.0 || x > size.width {
                continue;
            }
            if track.kind == TrackKind::Master {
                // Tracks scrolled under the master are hidden by it.
                p.fill(rect(x - 6.0, 0.0, STRIP + 8.0, size.height), 0.0, c.panel);
            }
            let level = levels.iter().find(|l| l.track == track.id);
            self.strip(p, &m, size, track, x, level);
        }
        line(
            p,
            size.width - STRIP - 6.0,
            8.0,
            size.width - STRIP - 6.0,
            size.height - 8.0,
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

/// The strips' icons, painted by egui over the Nodui view at `area`.
pub(crate) fn overlay(painter: &EguiPainter, area: egui::Rect, m: &Model) {
    let palette = palette_of(m.colors.dark);
    let painter = painter.with_clip_rect(area.intersect(painter.clip_rect()));
    let size = Size::new(area.width(), area.height());
    let master_x = strip_x(m, size, m.project.tracks.len());
    for (index, track) in strips(&m.project).enumerate() {
        let x = strip_x(m, size, index);
        if x + STRIP < 0.0
            || x > size.width
            || (track.kind != TrackKind::Master && x + 28.0 > master_x)
        {
            continue;
        }
        let r = egui::Rect::from_min_size(
            area.min + egui::vec2(x + 10.0, 18.0),
            egui::vec2(20.0, 20.0),
        );
        let instrument = track.instrument.as_ref().map(|i| i.kind);
        icons::paint(
            &painter,
            r,
            17.0,
            icons::track(track.kind, instrument),
            Ink::Node {
                ink: egui_color(palette.text_primary),
                accent: egui_color(palette.accent_default),
                dark: m.colors.dark,
            },
        );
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
