// SPDX-License-Identifier: MIT OR Apache-2.0
//! Putting played times on a grid and cutting them into note values a reader expects.

use std::collections::BTreeSet;

use onda_time::{PPQ, TimeSignature};

use crate::score::{Kind, Value};

const QUARTER: u64 = PPQ;
const SIXTEENTH: u64 = PPQ / 4;
const THIRD: u64 = PPQ / 3;

/// The quarter beats that read better in triplets than in sixteenths.
pub(crate) fn triplet_beats(times: impl Iterator<Item = u64>) -> BTreeSet<u64> {
    let mut error: std::collections::BTreeMap<u64, (u64, u64)> = Default::default();
    for time in times {
        let beat = time / QUARTER;
        let off = |unit: u64| {
            let rest = time % unit;
            rest.min(unit - rest)
        };
        let entry = error.entry(beat).or_default();
        entry.0 = entry.0.saturating_add(off(SIXTEENTH));
        entry.1 = entry.1.saturating_add(off(THIRD));
    }
    // Triplets only when they fit clearly better: played sixteenths are never exact.
    error
        .into_iter()
        .filter(|(_, (straight, thirds))| thirds.saturating_mul(2) < *straight)
        .map(|(beat, _)| beat)
        .collect()
}

/// The nearest grid point to `time`.
pub(crate) fn snap(time: u64, triplets: &BTreeSet<u64>) -> u64 {
    let unit = if triplets.contains(&(time / QUARTER)) {
        THIRD
    } else {
        SIXTEENTH
    };
    time.saturating_add(unit / 2) / unit * unit
}

/// The grid step where `time` is.
pub(crate) fn step(time: u64, triplets: &BTreeSet<u64>) -> u64 {
    if triplets.contains(&(time / QUARTER)) {
        THIRD
    } else {
        SIXTEENTH
    }
}

/// How long the group that beams and syncopation respect is: a beat, or three eighths in
/// compound time.
pub(crate) fn group(signature: TimeSignature) -> u64 {
    if signature.unit == 8 && signature.beats > 3 && signature.beats % 3 == 0 {
        QUARTER * 3 / 2
    } else {
        QUARTER
    }
}

const VALUES: [(u64, Kind, bool); 8] = [
    (QUARTER * 4, Kind::Whole, false),
    (QUARTER * 3, Kind::Half, true),
    (QUARTER * 2, Kind::Half, false),
    (QUARTER * 3 / 2, Kind::Quarter, true),
    (QUARTER, Kind::Quarter, false),
    (QUARTER * 3 / 4, Kind::Eighth, true),
    (QUARTER / 2, Kind::Eighth, false),
    (SIXTEENTH, Kind::Sixteenth, false),
];

/// Whether a value of `length` may start `at` ticks into a bar.
fn reads_well(at: u64, length: u64, signature: TimeSignature) -> bool {
    let group = group(signature);
    if length > group {
        let across_the_middle =
            signature.beats == 4 && signature.unit == 4 && length == QUARTER * 2 && at == QUARTER;
        return at.is_multiple_of(group) && !across_the_middle && (length < QUARTER * 4 || at == 0);
    }
    let grid = if length >= QUARTER / 2 {
        QUARTER / 2
    } else {
        SIXTEENTH
    };
    let syncopated = group == QUARTER && length == QUARTER;
    at.is_multiple_of(grid) && (syncopated || at % group + length <= group)
}

/// Cut the time from `from` to `to` of a bar starting at `bar` into tied values, as
/// `(position in the piece, value)`.
pub(crate) fn split(
    bar: u64,
    from: u64,
    to: u64,
    signature: TimeSignature,
    triplets: &BTreeSet<u64>,
) -> Vec<(u64, Value)> {
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        let beat = at / QUARTER;
        let beat_end = (beat + 1).saturating_mul(QUARTER);
        let whole_beats = at.is_multiple_of(QUARTER) && to >= beat_end;
        if triplets.contains(&beat) && !whole_beats {
            let length = beat_end.min(to) - at;
            let (length, kind) = if length >= THIRD * 2 {
                (THIRD * 2, Kind::Quarter)
            } else {
                (THIRD.min(length), Kind::Eighth)
            };
            out.push((at, Value::triplet(kind, length)));
            at = at.saturating_add(length.max(1));
            continue;
        }
        // Stop where a triplet beat begins.
        let mut end = to;
        if let Some(&next) = triplets.range(beat + 1..).next() {
            let start = next.saturating_mul(QUARTER);
            if start < end && to < start.saturating_add(QUARTER) {
                end = start;
            }
        }
        let found = VALUES.iter().find(|&&(length, ..)| {
            at.saturating_add(length) <= end
                && reads_well(at.saturating_sub(bar), length, signature)
        });
        let (length, value) = match found {
            Some(&(length, kind, dotted)) => (length, Value::new(kind, dotted, length)),
            None => {
                let length = SIXTEENTH.min(end - at);
                (length, Value::new(Kind::Sixteenth, false, length))
            }
        };
        out.push((at, value));
        at = at.saturating_add(length.max(1));
    }
    out
}
