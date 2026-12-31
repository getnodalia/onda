// SPDX-License-Identifier: MIT OR Apache-2.0
//! The score of an instrument track, drawn on Nodui. Every sign is drawn here from lines and
//! rectangles; no music font is used.

use std::cell::RefCell;
use std::rc::Rc;

use nodui_kit_core::event::{Button, Event};
use nodui_kit_core::geometry::{Constraints, Point, Size};
use nodui_kit_core::scene::{Color, Painter, Stroke};
use nodui_kit_core::tree::{EventCx, LayoutCx, Widget};
use nodui_kit_core::view::View;
use onda_notation::{Clef, Element, Kind, Measure, Score, Staff};
use onda_project::{Id, Project, TrackKind};
use onda_time::PPQ;

use crate::draw::{label, rect};
use crate::shared::{Action, Model, Shared};

/// The space between two lines of a staff.
const SP: f32 = 8.0;
const STAFF: f32 = 4.0 * SP;
/// Between the two staves of a grand staff.
const BRACE_GAP: f32 = 6.0 * SP;
/// Above and below each system.
const MARGIN: f32 = 5.0 * SP;
const LEFT: f32 = 24.0;

/// The track whose score is shown: the selected one, else the roll's, else the first with notes.
pub(crate) fn shown_track(project: &Project, selected: Option<Id>, roll: Option<Id>) -> Option<Id> {
    let instrument = |id: Id| {
        project
            .track(id)
            .filter(|t| t.kind == TrackKind::Instrument)
            .map(|t| t.id)
    };
    selected
        .and_then(instrument)
        .or_else(|| {
            roll.and_then(|clip| project.clip_owner(clip))
                .and_then(instrument)
        })
        .or_else(|| {
            project
                .tracks
                .iter()
                .find(|t| t.kind == TrackKind::Instrument && !t.clips.is_empty())
                .map(|t| t.id)
        })
}

/// Where a bar sits on the page and where each of its moments is.
struct Bar {
    x: f32,
    width: f32,
    /// `(tick, x)` of every onset, in order.
    onsets: Vec<(u64, f32)>,
}

struct System {
    top: f32,
    measures: std::ops::Range<usize>,
    bars: Vec<Bar>,
}

#[derive(Default)]
struct Page {
    systems: Vec<System>,
    height: f32,
}

fn quarters(ticks: u64) -> f32 {
    ticks as f32 / PPQ as f32
}

/// The natural positions of a bar's onsets, from its left edge, and its width.
fn measure_width(measure: &Measure, length: u64) -> (Vec<(u64, f32)>, f32) {
    let mut onsets: Vec<(u64, bool)> = measure
        .staves
        .iter()
        .flat_map(|s| s.elements.iter())
        .map(|e| (e.at, e.heads.iter().any(|h| h.accidental.is_some())))
        .collect();
    onsets.sort_unstable();
    onsets.dedup_by(|later, kept| {
        let same = later.0 == kept.0;
        if same {
            kept.1 |= later.1;
        }
        same
    });
    let end = measure.start.saturating_add(length);
    let mut x = 1.2 * SP;
    let mut out = Vec::with_capacity(onsets.len());
    for (i, &(at, accidental)) in onsets.iter().enumerate() {
        if accidental {
            x += 1.2 * SP;
        }
        out.push((at, x));
        let next = onsets.get(i + 1).map_or(end, |o| o.0);
        x += SP * (1.4 + 2.6 * quarters(next.saturating_sub(at)).sqrt());
    }
    (out, x.max(8.0 * SP))
}

/// The room the clef and key take at the start of a system.
fn head_width(score: &Score, first: bool) -> f32 {
    let key = f32::from(score.fifths.unsigned_abs()) * 1.1 * SP;
    let time = if first { 2.6 * SP } else { 0.0 };
    4.0 * SP + key + time
}

fn staves(score: &Score) -> usize {
    score.measures.first().map_or(1, |m| m.staves.len().max(1))
}

fn system_height(score: &Score) -> f32 {
    let n = staves(score) as f32;
    n * STAFF + (n - 1.0) * BRACE_GAP
}

/// Break the score into lines that fit `width`, and justify them.
fn layout_page(score: &Score, width: f32) -> Page {
    let length = score.signature.ticks_per_bar();
    let measured: Vec<_> = score
        .measures
        .iter()
        .map(|m| measure_width(m, length))
        .collect();
    let mut systems = Vec::new();
    let mut top = MARGIN;
    let mut at = 0;
    while at < measured.len() {
        let head = head_width(score, at == 0);
        let room = (width - LEFT * 2.0 - head).max(8.0 * SP);
        let mut used = 0.0;
        let mut end = at;
        while let Some((_, w)) = measured.get(end) {
            if end > at && used + w > room {
                break;
            }
            used += w;
            end += 1;
        }
        // A last line that is mostly empty keeps its natural spacing.
        let stretch = if end == measured.len() && used < room * 0.6 {
            1.0
        } else {
            room / used.max(1.0)
        };
        let mut x = LEFT + head;
        let bars = measured
            .get(at..end)
            .unwrap_or_default()
            .iter()
            .map(|(onsets, w)| {
                let bar = Bar {
                    x,
                    width: w * stretch,
                    onsets: onsets
                        .iter()
                        .map(|&(tick, dx)| (tick, x + dx * stretch))
                        .collect(),
                };
                x += w * stretch;
                bar
            })
            .collect();
        systems.push(System {
            top,
            measures: at..end,
            bars,
        });
        top += system_height(score) + MARGIN * 2.0;
        at = end;
    }
    Page {
        systems,
        height: top - MARGIN,
    }
}

// Drawing.

fn pt(x: f32, y: f32) -> Point {
    Point::new(x, y)
}

fn seg(p: &mut Painter, a: Point, b: Point, width: f32, color: Color) {
    p.line(vec![a, b], Stroke { width, color });
}

/// A smooth curve through `points`.
fn curve(points: &[Point]) -> Vec<Point> {
    let get = |i: isize| {
        let last = points.len().saturating_sub(1);
        usize::try_from(i)
            .ok()
            .map_or(points.first(), |i| points.get(i.min(last)))
            .copied()
            .unwrap_or(Point::ZERO)
    };
    let mut out = Vec::new();
    for i in 0..points.len().saturating_sub(1) {
        let i = i as isize;
        let (a, b, c, d) = (get(i - 1), get(i), get(i + 1), get(i + 2));
        for step in 0..6 {
            let t = step as f32 / 6.0;
            let spline = |a: f32, b: f32, c: f32, d: f32| {
                0.5 * (2.0 * b
                    + (c - a) * t
                    + (2.0 * a - 5.0 * b + 4.0 * c - d) * t * t
                    + (3.0 * b - a - 3.0 * c + d) * t * t * t)
            };
            out.push(pt(spline(a.x, b.x, c.x, d.x), spline(a.y, b.y, c.y, d.y)));
        }
    }
    if let Some(&last) = points.last() {
        out.push(last);
    }
    out
}

/// A tilted ellipse, filled or as a ring.
fn ellipse(p: &mut Painter, c: Point, rx: f32, ry: f32, tilt: f32, filled: bool, color: Color) {
    let (sin, cos) = tilt.sin_cos();
    let ring: Vec<Point> = (0..=20)
        .map(|i| {
            let a = i as f32 / 20.0 * std::f32::consts::TAU;
            let (x, y) = (rx * a.cos(), ry * a.sin());
            pt(c.x + x * cos - y * sin, c.y + x * sin + y * cos)
        })
        .collect();
    if filled {
        // Rows of the ellipse solved for x: A x² + B x y + C y² = 1.
        let a = (cos / rx).powi(2) + (sin / ry).powi(2);
        let b = 2.0 * sin * cos * (1.0 / (rx * rx) - 1.0 / (ry * ry));
        let d = (sin / rx).powi(2) + (cos / ry).powi(2);
        let reach = rx.max(ry);
        let mut y = -reach;
        while y <= reach {
            let under = (b * y).powi(2) - 4.0 * a * (d * y * y - 1.0);
            if under > 0.0 {
                let x0 = (-b * y - under.sqrt()) / (2.0 * a);
                let x1 = (-b * y + under.sqrt()) / (2.0 * a);
                seg(p, pt(c.x + x0, c.y + y), pt(c.x + x1, c.y + y), 1.0, color);
            }
            y += 0.6;
        }
    }
    let width = if filled { 0.8 } else { 1.5 };
    p.line(ring, Stroke { width, color });
}

/// Lines in staff spaces from `(x, base)`, up being positive.
fn glyph(p: &mut Painter, x: f32, base: f32, points: &[(f32, f32)], width: f32, color: Color) {
    let points: Vec<Point> = points
        .iter()
        .map(|&(dx, dy)| pt(x + dx * SP, base - dy * SP))
        .collect();
    p.line(curve(&points), Stroke { width, color });
}

/// The clef; `bottom` is the staff's lowest line.
fn clef(p: &mut Painter, kind: Clef, x: f32, bottom: f32, ink: Color) {
    match kind {
        Clef::Treble => {
            glyph(
                p,
                x,
                bottom,
                &[
                    (1.45, 1.05),
                    (1.15, 1.2),
                    (1.0, 0.85),
                    (1.2, 0.5),
                    (1.75, 0.4),
                    (2.3, 0.75),
                    (2.4, 1.35),
                    (2.0, 1.95),
                    (1.3, 2.05),
                    (0.65, 1.65),
                    (0.3, 0.9),
                    (0.55, 0.25),
                    (1.2, -0.05),
                    (1.95, 0.0),
                ],
                1.5,
                ink,
            );
            glyph(
                p,
                x,
                bottom,
                &[
                    (0.3, 0.9),
                    (0.35, 1.8),
                    (0.9, 2.55),
                    (1.55, 3.3),
                    (2.0, 4.2),
                    (2.0, 5.0),
                    (1.7, 5.5),
                    (1.35, 5.25),
                    (1.15, 4.55),
                    (1.25, 3.6),
                    (1.5, 2.4),
                    (1.75, 1.2),
                    (2.0, -0.1),
                    (1.9, -1.0),
                    (1.45, -1.45),
                    (0.85, -1.3),
                ],
                1.5,
                ink,
            );
            ellipse(
                p,
                pt(x + 1.0 * SP, bottom + 1.0 * SP),
                3.0,
                3.0,
                0.0,
                true,
                ink,
            );
        }
        Clef::Bass => {
            glyph(
                p,
                x,
                bottom,
                &[
                    (0.5, 2.85),
                    (0.55, 3.55),
                    (1.15, 4.0),
                    (1.95, 3.85),
                    (2.35, 3.1),
                    (2.15, 2.1),
                    (1.4, 1.15),
                    (0.2, 0.45),
                ],
                2.0,
                ink,
            );
            ellipse(
                p,
                pt(x + 0.75 * SP, bottom - 3.0 * SP),
                3.2,
                3.2,
                0.0,
                true,
                ink,
            );
            for y in [3.5, 2.5] {
                ellipse(
                    p,
                    pt(x + 3.0 * SP, bottom - y * SP),
                    1.6,
                    1.6,
                    0.0,
                    true,
                    ink,
                );
            }
        }
        Clef::Percussion => {
            for dx in [0.8, 1.6] {
                p.fill(
                    rect(x + dx * SP, bottom - 3.0 * SP, 3.5, 2.0 * SP),
                    0.0,
                    ink,
                );
            }
        }
    }
}

fn accidental(p: &mut Painter, alter: i8, x: f32, y: f32, ink: Color) {
    let at = |dx: f32, dy: f32| pt(x + dx * SP, y + dy * SP);
    match alter {
        1 => {
            seg(p, at(-0.22, -1.2), at(-0.22, 1.4), 1.0, ink);
            seg(p, at(0.26, -1.4), at(0.26, 1.2), 1.0, ink);
            seg(p, at(-0.5, -0.3), at(0.55, -0.6), 2.4, ink);
            seg(p, at(-0.5, 0.65), at(0.55, 0.35), 2.4, ink);
        }
        -1 => {
            seg(p, at(-0.3, -1.8), at(-0.3, 0.55), 1.1, ink);
            let bowl = curve(&[
                at(-0.3, -0.25),
                at(0.15, -0.5),
                at(0.45, -0.3),
                at(0.3, 0.1),
                at(-0.3, 0.55),
            ]);
            p.line(
                bowl,
                Stroke {
                    width: 1.6,
                    color: ink,
                },
            );
        }
        _ => {
            seg(p, at(-0.3, -1.4), at(-0.3, 0.75), 1.0, ink);
            seg(p, at(0.3, -0.75), at(0.3, 1.4), 1.0, ink);
            seg(p, at(-0.3, -0.35), at(0.3, -0.55), 2.2, ink);
            seg(p, at(-0.3, 0.6), at(0.3, 0.4), 2.2, ink);
        }
    }
}

/// The order sharps and flats are written in, as steps on the treble staff.
const SHARPS: [i32; 7] = [38, 35, 39, 36, 33, 37, 34];
const FLATS: [i32; 7] = [34, 37, 33, 36, 32, 35, 31];

fn step_y(step: i32, clef: Clef, bottom: f32) -> f32 {
    bottom - (step - clef.bottom_line()) as f32 * SP * 0.5
}

fn key_signature(p: &mut Painter, fifths: i8, kind: Clef, x: f32, bottom: f32, ink: Color) {
    let (steps, alter) = if fifths >= 0 {
        (SHARPS, 1)
    } else {
        (FLATS, -1)
    };
    // The bass staff writes the same signs two octaves and a third lower.
    let lower = if kind == Clef::Bass { 14 } else { 0 };
    for (i, step) in steps
        .iter()
        .take(usize::from(fifths.unsigned_abs()))
        .enumerate()
    {
        let y = step_y(step - lower, kind, bottom);
        accidental(p, alter, x + i as f32 * 1.1 * SP + 0.6 * SP, y, ink);
    }
}

fn rest(p: &mut Painter, element: &Element, x: f32, bottom: f32, ink: Color) {
    match element.value.kind {
        Kind::Whole => p.fill(
            rect(x - 0.7 * SP, bottom - 3.0 * SP, 1.4 * SP, SP * 0.55),
            0.0,
            ink,
        ),
        Kind::Half => p.fill(
            rect(x - 0.7 * SP, bottom - 2.55 * SP, 1.4 * SP, SP * 0.55),
            0.0,
            ink,
        ),
        Kind::Quarter => glyph(
            p,
            x - 0.6 * SP,
            bottom,
            &[
                (0.35, 3.5),
                (1.0, 2.75),
                (0.55, 2.05),
                (1.1, 1.25),
                (0.55, 1.35),
                (0.4, 0.95),
                (0.85, 0.5),
            ],
            2.0,
            ink,
        ),
        Kind::Eighth | Kind::Sixteenth => {
            let extra = element.value.kind == Kind::Sixteenth;
            let low = if extra { 0.2 } else { 1.0 };
            seg(
                p,
                pt(x + 0.6 * SP, bottom - 2.9 * SP),
                pt(x - 0.25 * SP, bottom - low * SP),
                1.3,
                ink,
            );
            let flags: &[f32] = if extra { &[0.0, 1.0] } else { &[0.0] };
            for &down in flags {
                let shift = down * 0.42;
                ellipse(
                    p,
                    pt(x - (0.4 + shift) * SP, bottom - (2.6 - down) * SP),
                    2.4,
                    2.4,
                    0.0,
                    true,
                    ink,
                );
                glyph(
                    p,
                    x - shift * SP,
                    bottom - (2.6 - down) * SP,
                    &[(-0.3, -0.15), (0.1, -0.15), (0.55, 0.3)],
                    1.3,
                    ink,
                );
            }
        }
    }
    if element.value.dotted {
        ellipse(
            p,
            pt(x + 1.1 * SP, bottom - 2.5 * SP),
            1.5,
            1.5,
            0.0,
            true,
            ink,
        );
    }
}

/// Whether a group's stems point up: away from the head farthest from the middle line. Drum
/// parts in one voice keep them all up.
fn stems_up(elements: &[&Element], clef: Clef) -> bool {
    if clef == Clef::Percussion {
        return true;
    }
    let middle = clef.bottom_line() + 4;
    let steps = elements.iter().flat_map(|e| e.heads.iter().map(|h| h.step));
    let above = steps.clone().map(|s| s - middle).max().unwrap_or(0);
    let below = steps.map(|s| middle - s).max().unwrap_or(0);
    below > above
}

/// Where a head was drawn, to tie it to the next one.
#[derive(Clone, Copy)]
struct Drawn {
    system: usize,
    staff: usize,
    pitch: u8,
    x: f32,
    y: f32,
    up: bool,
}

struct Ties {
    open: Vec<Drawn>,
}

fn tie(p: &mut Painter, x0: f32, x1: f32, y: f32, up: bool, ink: Color) {
    // Ties curve away from the stem.
    let side = if up { 1.0 } else { -1.0 };
    let y = y + side * SP * 0.55;
    let span = (x1 - x0).max(SP);
    let points = curve(&[
        pt(x0, y),
        pt(x0 + span * 0.25, y + side * SP * 0.55),
        pt(x0 + span * 0.75, y + side * SP * 0.55),
        pt(x1, y),
    ]);
    p.line(
        points,
        Stroke {
            width: 1.4,
            color: ink,
        },
    );
}

/// Draw the heads, accidentals, ledger lines and dots of a chord; returns the stem's x.
fn heads(
    p: &mut Painter,
    element: &Element,
    clef: Clef,
    x: f32,
    bottom: f32,
    up: bool,
    ink: Color,
) {
    let filled = !matches!(element.value.kind, Kind::Whole | Kind::Half);
    let mut ordered = element.heads.clone();
    ordered.sort_by_key(|h| h.step);
    let mut previous: Option<(i32, bool)> = None;
    for head in &ordered {
        // Heads a second apart sit on both sides of the stem.
        let aside = previous.is_some_and(|(step, aside)| !aside && head.step - step <= 1);
        previous = Some((head.step, aside));
        let shift = if aside {
            if up { 1.2 * SP } else { -1.2 * SP }
        } else {
            0.0
        };
        let cx = x + shift;
        let y = step_y(head.step, clef, bottom);
        // Ledger lines.
        let mut line_y = bottom + SP;
        while line_y <= y + 0.5 {
            seg(
                p,
                pt(cx - 0.95 * SP, line_y),
                pt(cx + 0.95 * SP, line_y),
                1.0,
                ink,
            );
            line_y += SP;
        }
        line_y = bottom - STAFF - SP;
        while line_y >= y - 0.5 {
            seg(
                p,
                pt(cx - 0.95 * SP, line_y),
                pt(cx + 0.95 * SP, line_y),
                1.0,
                ink,
            );
            line_y -= SP;
        }
        if head.cross {
            for side in [-1.0, 1.0] {
                seg(
                    p,
                    pt(cx - 0.55 * SP, y - 0.5 * SP * side),
                    pt(cx + 0.55 * SP, y + 0.5 * SP * side),
                    1.5,
                    ink,
                );
            }
        } else if element.value.kind == Kind::Whole {
            ellipse(p, pt(cx, y), 0.8 * SP, 0.46 * SP, 0.0, false, ink);
        } else {
            ellipse(p, pt(cx, y), 0.66 * SP, 0.46 * SP, -0.35, filled, ink);
        }
        if let Some(alter) = head.accidental {
            accidental(p, alter, x - 1.6 * SP, y, ink);
        }
        if element.value.dotted {
            let on_line = (head.step - clef.bottom_line()).rem_euclid(2) == 0;
            let dy = if on_line { -SP * 0.5 } else { 0.0 };
            ellipse(p, pt(x + 1.3 * SP, y + dy), 1.5, 1.5, 0.0, true, ink);
        }
    }
}

struct StaffDraw<'a> {
    staff: &'a Staff,
    bar: &'a Bar,
    bottom: f32,
    system: usize,
    index: usize,
}

/// The x of an element in its bar.
fn x_at(bar: &Bar, at: u64) -> f32 {
    bar.onsets
        .iter()
        .find(|&&(tick, _)| tick == at)
        .map_or(bar.x, |&(_, x)| x)
}

/// One bar of one staff: rests, chords, stems, beams, flags, ties and triplet marks.
fn draw_staff(p: &mut Painter, d: &StaffDraw<'_>, ties: &mut Ties, ink: Color) {
    let clef = d.staff.clef;
    let elements = &d.staff.elements;
    let mut i = 0;
    while let Some(first) = elements.get(i) {
        let mut end = i + 1;
        if first.beam.is_some() {
            while elements.get(end).is_some_and(|e| e.beam == first.beam) {
                end += 1;
            }
        }
        let group: Vec<&Element> = elements.iter().take(end).skip(i).collect();
        i = end;
        if first.heads.is_empty() {
            let x = if first.whole_bar {
                d.bar.x + d.bar.width * 0.5
            } else {
                x_at(d.bar, first.at)
            };
            rest(p, first, x, d.bottom, ink);
            continue;
        }
        let up = stems_up(&group, clef);
        let dir = if up { -1.0 } else { 1.0 };
        let stem_dx = if up { 0.6 * SP } else { -0.6 * SP };
        // A group's beam is level, far enough from the head nearest to it.
        let reach = |e: &Element| {
            let steps = e.heads.iter().map(|h| h.step);
            let tip = if up { steps.max() } else { steps.min() };
            step_y(tip.unwrap_or(0), clef, d.bottom) + dir * 3.5 * SP
        };
        let beam_y = group
            .iter()
            .map(|e| reach(e))
            .fold(None, |best: Option<f32>, y| {
                Some(best.map_or(y, |b| if up { b.min(y) } else { b.max(y) }))
            })
            .unwrap_or(d.bottom);
        for (n, element) in group.iter().enumerate() {
            let x = x_at(d.bar, element.at);
            heads(p, element, clef, x, d.bottom, up, ink);
            let low = element.heads.iter().map(|h| h.step);
            let far = if up { low.min() } else { low.max() };
            let from = step_y(far.unwrap_or(0), clef, d.bottom);
            if element.value.kind != Kind::Whole {
                let tip = if group.len() > 1 {
                    beam_y
                } else {
                    reach(element)
                };
                seg(p, pt(x + stem_dx, from), pt(x + stem_dx, tip), 1.2, ink);
                let flags = match element.value.kind {
                    Kind::Eighth => 1,
                    Kind::Sixteenth => 2,
                    _ => 0,
                };
                if group.len() == 1 {
                    for flag in 0..flags {
                        let y = tip - dir * flag as f32 * 0.9 * SP;
                        let at = |dx: f32, dy: f32| pt(x + stem_dx + dx * SP, y - dir * dy * SP);
                        p.line(
                            curve(&[at(0.0, 0.0), at(0.8, 0.8), at(1.05, 1.6), at(0.75, 2.4)]),
                            Stroke {
                                width: 1.6,
                                color: ink,
                            },
                        );
                    }
                } else if flags == 2 {
                    // The second beam reaches a neighbouring sixteenth, or is a stub.
                    let y = beam_y - dir * 0.8 * SP;
                    let other = |e: Option<&&Element>| {
                        e.filter(|e| e.value.kind == Kind::Sixteenth)
                            .map(|e| x_at(d.bar, e.at) + stem_dx)
                    };
                    let next = other(group.get(n + 1));
                    let previous = other(n.checked_sub(1).and_then(|p| group.get(p)));
                    let here = x + stem_dx;
                    match (next, previous) {
                        (Some(next), _) => seg(p, pt(here, y), pt(next, y), 3.6, ink),
                        (None, Some(_)) => {}
                        (None, None) => {
                            let side = if n + 1 < group.len() { 1.0 } else { -1.0 };
                            seg(p, pt(here, y), pt(here + side * SP, y), 3.6, ink);
                        }
                    }
                }
            }
            // Ties.
            for head in &element.heads {
                let y = step_y(head.step, clef, d.bottom);
                if head.tied_from {
                    let found = ties
                        .open
                        .iter()
                        .position(|t| t.staff == d.index && t.pitch == head.pitch);
                    if let Some(found) = found {
                        let from = ties.open.swap_remove(found);
                        if from.system == d.system {
                            tie(p, from.x + 0.8 * SP, x - 0.8 * SP, y, from.up, ink);
                        } else {
                            // Across a line break the tie is drawn in two halves.
                            tie(
                                p,
                                from.x + 0.8 * SP,
                                from.x + 3.0 * SP,
                                from.y,
                                from.up,
                                ink,
                            );
                            tie(p, x - 2.4 * SP, x - 0.8 * SP, y, up, ink);
                        }
                    }
                }
                if head.tied_to {
                    ties.open.push(Drawn {
                        system: d.system,
                        staff: d.index,
                        pitch: head.pitch,
                        x,
                        y,
                        up,
                    });
                }
            }
        }
        if group.len() > 1
            && let (Some(a), Some(b)) = (group.first(), group.last())
        {
            seg(
                p,
                pt(x_at(d.bar, a.at) + stem_dx - 0.6, beam_y),
                pt(x_at(d.bar, b.at) + stem_dx + 0.6, beam_y),
                3.6,
                ink,
            );
        }
    }
    triplet_marks(p, d, ink);
}

fn triplet_marks(p: &mut Painter, d: &StaffDraw<'_>, ink: Color) {
    let mut beats: Vec<u64> = d
        .staff
        .elements
        .iter()
        .filter(|e| e.value.triplet)
        .map(|e| e.at / PPQ)
        .collect();
    beats.dedup();
    for beat in beats {
        let inside: Vec<&Element> = d
            .staff
            .elements
            .iter()
            .filter(|e| e.value.triplet && e.at / PPQ == beat)
            .collect();
        let (Some(a), Some(b)) = (inside.first(), inside.last()) else {
            continue;
        };
        let x = (x_at(d.bar, a.at) + x_at(d.bar, b.at)) * 0.5;
        let up = stems_up(&inside, d.staff.clef);
        let y = if up {
            d.bottom - STAFF - 4.2 * SP
        } else {
            d.bottom + 2.6 * SP
        };
        label(p, x - 3.0, y, 16.0, 12.0, "3", ink);
    }
}

struct Ink {
    note: Color,
    staff: Color,
    number: Color,
}

/// One line of the score.
fn draw_system(
    p: &mut Painter,
    score: &Score,
    system: &System,
    number: usize,
    offset: f32,
    ties: &mut Ties,
    ink: &Ink,
) {
    let Some(first) = score.measures.get(system.measures.start) else {
        return;
    };
    let count = first.staves.len();
    let top = system.top - offset;
    let bottom_of = |i: usize| top + i as f32 * (STAFF + BRACE_GAP) + STAFF;
    let end = system.bars.last().map_or(LEFT, |b| b.x + b.width);
    let last_bottom = bottom_of(count.saturating_sub(1));
    for (i, staff) in first.staves.iter().enumerate() {
        let bottom = bottom_of(i);
        for line in 0..5 {
            let y = bottom - line as f32 * SP;
            seg(p, pt(LEFT, y), pt(end, y), 1.0, ink.staff);
        }
        clef(p, staff.clef, LEFT + 0.6 * SP, bottom, ink.note);
        if staff.clef != Clef::Percussion {
            key_signature(
                p,
                score.fifths,
                staff.clef,
                LEFT + 3.8 * SP,
                bottom,
                ink.note,
            );
        }
        if system.measures.start == 0 {
            let x = LEFT + 3.8 * SP + f32::from(score.fifths.unsigned_abs()) * 1.1 * SP;
            for (n, y) in [
                (score.signature.beats, bottom - STAFF),
                (score.signature.unit, bottom - STAFF * 0.5),
            ] {
                label(
                    p,
                    x + 0.3 * SP,
                    y - 0.2 * SP,
                    40.0,
                    2.3 * SP,
                    &n.to_string(),
                    ink.note,
                );
            }
        }
    }
    // Bar lines.
    seg(
        p,
        pt(LEFT, top),
        pt(LEFT, last_bottom),
        if count > 1 { 2.0 } else { 1.0 },
        ink.staff,
    );
    for bar in &system.bars {
        let x = bar.x + bar.width;
        seg(p, pt(x, top), pt(x, last_bottom), 1.0, ink.staff);
    }
    if system.measures.end == score.measures.len() {
        p.fill(rect(end - 1.0, top, 3.0, last_bottom - top), 0.0, ink.note);
        seg(
            p,
            pt(end - 5.0, top),
            pt(end - 5.0, last_bottom),
            1.0,
            ink.note,
        );
    }
    let measures = score
        .measures
        .get(system.measures.clone())
        .unwrap_or_default();
    label(
        p,
        LEFT,
        top - 3.0 * SP,
        40.0,
        11.0,
        &(system.measures.start + 1).to_string(),
        ink.number,
    );
    for (measure, bar) in measures.iter().zip(&system.bars) {
        for (i, staff) in measure.staves.iter().enumerate() {
            let draw = StaffDraw {
                staff,
                bar,
                bottom: bottom_of(i),
                system: number,
                index: i,
            };
            draw_staff(p, &draw, ties, ink.note);
        }
    }
}

/// Where a tick is on the page: the system and the x, between the onsets around it.
fn locate(score: &Score, page: &Page, tick: u64) -> Option<(usize, f32)> {
    let length = score.signature.ticks_per_bar().max(1);
    let index = usize::try_from(tick / length).ok()?;
    let (n, system) = page
        .systems
        .iter()
        .enumerate()
        .find(|(_, s)| s.measures.contains(&index))?;
    let bar = system.bars.get(index - system.measures.start)?;
    let mut from = (tick / length * length, bar.x);
    let mut to = (from.0 + length, bar.x + bar.width);
    for &(at, x) in &bar.onsets {
        if at <= tick {
            from = (at, x);
        } else {
            to = (at, x);
            break;
        }
    }
    let share = (tick - from.0) as f32 / (to.0.saturating_sub(from.0)).max(1) as f32;
    Some((n, from.1 + (to.1 - from.1) * share))
}

/// The tick under a point of the page.
fn tick_at(score: &Score, page: &Page, at: Point) -> Option<u64> {
    let height = system_height(score);
    let system = page
        .systems
        .iter()
        .find(|s| at.y >= s.top - MARGIN && at.y < s.top + height + MARGIN)?;
    let (i, bar) = system
        .bars
        .iter()
        .enumerate()
        .find(|(_, b)| at.x >= b.x && at.x < b.x + b.width)?;
    let start = score.measures.get(system.measures.start + i)?.start;
    let onset = bar
        .onsets
        .iter()
        .rev()
        .find(|&&(_, x)| x - SP <= at.x)
        .map_or(start, |&(tick, _)| tick);
    Some(onset)
}

/// The score and the page it was laid out on, kept until the project or the width changes.
struct Cached {
    revision: u64,
    track: Id,
    width: f32,
    score: Rc<Score>,
    page: Rc<Page>,
}

pub(crate) struct ScoreView {
    s: Shared,
    size: Size,
    cache: RefCell<Option<Cached>>,
}

impl ScoreView {
    pub fn view(s: Shared) -> View {
        View::new(
            Self {
                s,
                size: Size::ZERO,
                cache: RefCell::new(None),
            },
            Vec::new(),
        )
    }

    fn laid_out(&self, m: &Model, width: f32) -> Option<(Rc<Score>, Rc<Page>)> {
        let track = shown_track(&m.project, m.track, m.roll)?;
        let mut cache = self.cache.borrow_mut();
        let fresh = cache.as_ref().is_some_and(|c| {
            c.revision == m.revision && c.track == track && (c.width - width).abs() < 0.5
        });
        if !fresh {
            let score = onda_session::score(&m.project, track, None)?;
            let page = layout_page(&score, width);
            *cache = Some(Cached {
                revision: m.revision,
                track,
                width,
                score: Rc::new(score),
                page: Rc::new(page),
            });
        }
        cache.as_ref().map(|c| (c.score.clone(), c.page.clone()))
    }

    fn scroll(&self, delta: f32) -> bool {
        let mut m = self.s.model.borrow_mut();
        let Some((_, page)) = self.laid_out(&m, self.size.width) else {
            return false;
        };
        let max = (page.height - self.size.height).max(0.0);
        m.score_y = (m.score_y + delta).clamp(0.0, max);
        drop(m);
        self.s.changed();
        true
    }

    fn click(&self, at: Point) -> bool {
        let m = self.s.model.borrow();
        let Some((score, page)) = self.laid_out(&m, self.size.width) else {
            return false;
        };
        let max = (page.height - self.size.height).max(0.0);
        let point = pt(at.x, at.y + m.score_y.clamp(0.0, max));
        let Some(tick) = tick_at(&score, &page, point) else {
            return false;
        };
        self.s.push(Action::Seek(tick));
        true
    }
}

impl Widget for ScoreView {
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
        let Some((score, page)) = self.laid_out(&m, size.width) else {
            label(
                p,
                24.0,
                24.0,
                size.width - 48.0,
                13.0,
                m.lang.tr("Select an instrument track to see its score."),
                c.dim,
            );
            return;
        };
        let offset = m.score_y.clamp(0.0, (page.height - size.height).max(0.0));
        let ink = Ink {
            note: c.text,
            staff: c.faint,
            number: c.dim,
        };
        let height = system_height(&score);
        let mut ties = Ties { open: Vec::new() };
        for (n, system) in page.systems.iter().enumerate() {
            let top = system.top - offset;
            if top + height + MARGIN < 0.0 || top - MARGIN > size.height {
                continue;
            }
            draw_system(p, &score, system, n, offset, &mut ties, &ink);
        }
        let tick = (playhead.max(0.0) * PPQ as f64) as u64;
        if let Some((n, x)) = locate(&score, &page, tick)
            && let Some(system) = page.systems.get(n)
        {
            let top = system.top - offset;
            p.fill(
                rect(x - 1.0, top - SP * 2.0, 2.0, height + SP * 4.0),
                1.0,
                c.accent,
            );
        }
    }

    fn event(&mut self, _cx: &mut EventCx, event: &Event) -> bool {
        match event {
            Event::PointerDown {
                pointer,
                button: Button::Primary,
                ..
            } => self.click(pointer.position),
            Event::Wheel { delta, .. } => self.scroll(delta.y),
            _ => false,
        }
    }

    fn clips(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use onda_notation::{InputNote, Options, arrange};
    use onda_time::TimeSignature;

    use super::*;

    fn score(notes: usize) -> Score {
        let notes: Vec<InputNote> = (0..notes as u64)
            .map(|i| InputNote {
                start: i * PPQ / 2,
                length: PPQ / 2,
                pitch: 48 + (i % 24) as u8,
            })
            .collect();
        arrange(
            &notes,
            0,
            Options {
                signature: TimeSignature { beats: 4, unit: 4 },
                fifths: None,
                percussion: false,
            },
        )
    }

    #[test]
    fn lines_hold_every_bar_once_and_fit_the_width() {
        let score = score(200);
        for width in [200.0, 640.0, 1400.0] {
            let page = layout_page(&score, width);
            let mut next = 0;
            for system in &page.systems {
                assert_eq!(system.measures.start, next);
                next = system.measures.end;
                assert_eq!(system.bars.len(), system.measures.len());
                let end = system.bars.last().map(|b| b.x + b.width).unwrap();
                if system.bars.len() > 1 {
                    assert!(end <= width - LEFT + 0.5, "{end} in {width}");
                }
            }
            assert_eq!(next, score.measures.len());
        }
    }

    #[test]
    fn a_moment_is_found_where_it_was_drawn() {
        let score = score(64);
        let page = layout_page(&score, 700.0);
        let tick = score.measures[5].start + PPQ * 2;
        let (n, x) = locate(&score, &page, tick).unwrap();
        let system = &page.systems[n];
        assert_eq!(tick_at(&score, &page, pt(x, system.top + 8.0)), Some(tick));
        assert_eq!(locate(&score, &page, u64::MAX / 2), None);
    }
}
