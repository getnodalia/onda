// SPDX-License-Identifier: MIT OR Apache-2.0
//! Turning played notes into bars, staves and note values.

use std::collections::{BTreeMap, BTreeSet};

use onda_time::{PPQ, TimeSignature};

use crate::rhythm;
use crate::spelling::{detect_key, signature as key_alterations, spell};

/// The most notes read from one part.
pub const MAX_NOTES: usize = 50_000;
/// The most bars a score may have.
pub const MAX_BARS: u64 = 2_000;

/// A note as it was played.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputNote {
    pub start: u64,
    pub length: u64,
    pub pitch: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Whole,
    Half,
    Quarter,
    Eighth,
    Sixteenth,
}

/// A written duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Value {
    pub kind: Kind,
    pub dotted: bool,
    pub triplet: bool,
    /// How long it sounds, in ticks.
    pub length: u64,
}

impl Value {
    pub(crate) fn new(kind: Kind, dotted: bool, length: u64) -> Value {
        Value {
            kind,
            dotted,
            triplet: false,
            length,
        }
    }

    pub(crate) fn triplet(kind: Kind, length: u64) -> Value {
        Value {
            kind,
            dotted: false,
            triplet: true,
            length,
        }
    }
}

/// One note head.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Head {
    pub pitch: u8,
    /// Diatonic steps from C0, seven per octave: C4 is 28.
    pub step: i32,
    pub alter: i8,
    /// The accidental to print: -1 flat, 0 natural, 1 sharp.
    pub accidental: Option<i8>,
    pub tied_from: bool,
    pub tied_to: bool,
    /// Drawn as a cross: cymbals and hi-hats.
    pub cross: bool,
}

/// A chord or, with no heads, a rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    /// From the start of the score.
    pub at: u64,
    pub value: Value,
    pub heads: Vec<Head>,
    /// Elements with the same number share a beam.
    pub beam: Option<u32>,
    /// A rest that fills its bar, whatever the time signature.
    pub whole_bar: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clef {
    Treble,
    Bass,
    Percussion,
}

impl Clef {
    /// The step written on the lowest line.
    pub fn bottom_line(self) -> i32 {
        match self {
            Clef::Treble | Clef::Percussion => 30,
            Clef::Bass => 18,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Staff {
    pub clef: Clef,
    pub elements: Vec<Element>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measure {
    pub start: u64,
    pub staves: Vec<Staff>,
}

#[derive(Clone, Debug)]
pub struct Score {
    pub signature: TimeSignature,
    /// Sharps in the key signature, or flats if negative.
    pub fifths: i8,
    pub measures: Vec<Measure>,
}

impl Score {
    /// Add bars of rest until there are `bars` of them.
    pub fn extend(&mut self, bars: usize) {
        let length = self.signature.ticks_per_bar();
        while let Some(last) = self.measures.last()
            && self.measures.len() < bars
        {
            let start = last.start.saturating_add(length);
            let staves = last
                .staves
                .iter()
                .map(|staff| Staff {
                    clef: staff.clef,
                    elements: vec![whole_rest(start, length)],
                })
                .collect();
            self.measures.push(Measure { start, staves });
        }
    }
}

fn whole_rest(at: u64, bar: u64) -> Element {
    Element {
        at,
        value: Value::new(Kind::Whole, false, bar),
        heads: Vec::new(),
        beam: None,
        whole_bar: true,
    }
}

/// How to write a part.
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub signature: TimeSignature,
    /// The key signature, or `None` to read it from the notes.
    pub fifths: Option<i8>,
    /// The notes are drums, named by their General MIDI numbers.
    pub percussion: bool,
}

/// Where a General MIDI drum is written: step, and whether the head is a cross.
fn drum(pitch: u8) -> (i32, bool) {
    match pitch {
        35 | 36 => (31, false),
        37 | 39 => (35, true),
        41 | 43 => (33, false),
        45 | 47 => (36, false),
        48 | 50 => (37, false),
        42 | 46 => (39, true),
        44 => (29, true),
        49 | 52 | 55 | 57 => (40, true),
        51 | 53 | 59 => (38, true),
        _ => (35, false),
    }
}

fn head(pitch: u8, options: &Options, fifths: i8) -> Head {
    let (step, alter, cross) = if options.percussion {
        let (step, cross) = drum(pitch);
        (step, 0, cross)
    } else {
        let (step, alter) = spell(pitch, fifths);
        (step, alter, false)
    };
    Head {
        pitch,
        step,
        alter,
        accidental: None,
        tied_from: false,
        tied_to: false,
        cross,
    }
}

struct Chord {
    start: u64,
    end: u64,
    pitches: BTreeSet<u8>,
}

/// The notes of one staff as a single line of chords on the grid.
fn chords(notes: &[InputNote], options: &Options, triplets: &BTreeSet<u64>) -> Vec<Chord> {
    let mut by_start: BTreeMap<u64, Chord> = BTreeMap::new();
    for note in notes {
        let start = rhythm::snap(note.start, triplets);
        let mut end = rhythm::snap(note.start.saturating_add(note.length), triplets);
        if end <= start {
            end = start.saturating_add(rhythm::step(start, triplets));
        }
        let chord = by_start.entry(start).or_insert(Chord {
            start,
            end,
            pitches: BTreeSet::new(),
        });
        chord.end = chord.end.max(end);
        chord.pitches.insert(note.pitch);
    }
    let mut out: Vec<Chord> = by_start.into_values().collect();
    let group = rhythm::group(options.signature).max(1);
    let starts: Vec<u64> = out.iter().map(|c| c.start).collect();
    for (i, chord) in out.iter_mut().enumerate() {
        let beat_end = (chord.start / group + 1).saturating_mul(group);
        let next = starts.get(i + 1).copied();
        if options.percussion {
            // A drum hit is written up to the next one, or to the end of its beat.
            chord.end = next.map_or(beat_end, |n| n.min(beat_end));
            continue;
        }
        // Short gaps are how the notes were played, not rests to read.
        let reach = next.unwrap_or(beat_end);
        let short = chord.end < reach && reach - chord.end <= reach.saturating_sub(chord.start) / 2;
        // A single line: the next chord ends this one.
        if short || next.is_some_and(|n| chord.end > n) {
            chord.end = reach;
        }
    }
    out
}

/// One staff's elements, bar by bar.
fn write_staff(
    chords: &[Chord],
    options: &Options,
    fifths: i8,
    bars: u64,
    triplets: &BTreeSet<u64>,
) -> Vec<Vec<Element>> {
    let bar = options.signature.ticks_per_bar().max(1);
    let total = bars.saturating_mul(bar);
    let mut measures: Vec<Vec<Element>> = (0..bars).map(|_| Vec::new()).collect();
    // The line as stretches of sound and silence that cover the whole score.
    let mut at = 0;
    let mut stretches: Vec<(u64, u64, Option<&Chord>)> = Vec::new();
    for chord in chords {
        let start = chord.start.min(total);
        let end = chord.end.min(total);
        if start > at {
            stretches.push((at, start, None));
        }
        if end > start {
            stretches.push((start, end, Some(chord)));
            at = end;
        }
    }
    if at < total {
        stretches.push((at, total, None));
    }
    for (start, end, chord) in stretches {
        let mut from = start;
        while from < end {
            let index = from / bar;
            let bar_start = index.saturating_mul(bar);
            let to = end.min(bar_start.saturating_add(bar));
            let Some(measure) = usize::try_from(index)
                .ok()
                .and_then(|i| measures.get_mut(i))
            else {
                break;
            };
            if chord.is_none() && from == bar_start && to == bar_start.saturating_add(bar) {
                measure.push(whole_rest(from, bar));
            } else {
                for (at, value) in rhythm::split(bar_start, from, to, options.signature, triplets) {
                    let heads = chord.map_or_else(Vec::new, |c| {
                        c.pitches
                            .iter()
                            .map(|&p| {
                                let mut head = head(p, options, fifths);
                                head.tied_from = at > start;
                                head.tied_to = at.saturating_add(value.length) < end;
                                head
                            })
                            .collect()
                    });
                    measure.push(Element {
                        at,
                        value,
                        heads,
                        beam: None,
                        whole_bar: false,
                    });
                }
            }
            from = to;
        }
    }
    measures
}

/// Print an accidental where a note differs from the key or from an earlier note in its bar.
fn mark_accidentals(elements: &mut [Element], fifths: i8) {
    let key = key_alterations(fifths);
    let mut written: BTreeMap<i32, i8> = BTreeMap::new();
    for head in elements.iter_mut().flat_map(|e| e.heads.iter_mut()) {
        if head.tied_from {
            continue;
        }
        let letter = usize::try_from(head.step.rem_euclid(7)).unwrap_or(0);
        let expected = written
            .get(&head.step)
            .copied()
            .unwrap_or_else(|| key.get(letter).copied().unwrap_or(0));
        if head.alter != expected {
            head.accidental = Some(head.alter);
            written.insert(head.step, head.alter);
        }
    }
}

/// Beam the eighths and sixteenths that follow each other inside a beat.
fn beam(elements: &mut [Element], group: u64, next: &mut u32) {
    let beamable =
        |e: &Element| !e.heads.is_empty() && matches!(e.value.kind, Kind::Eighth | Kind::Sixteenth);
    let mut start = 0;
    while start < elements.len() {
        let Some(first) = elements.get(start) else {
            break;
        };
        let beat = first.at / group.max(1);
        let mut end = start + 1;
        if beamable(first) {
            while elements
                .get(end)
                .is_some_and(|e| beamable(e) && e.at / group.max(1) == beat)
            {
                end += 1;
            }
        }
        if end - start > 1 {
            for element in elements.iter_mut().take(end).skip(start) {
                element.beam = Some(*next);
            }
            *next = next.saturating_add(1);
        }
        start = end;
    }
}

/// Write `notes` as a score that lasts at least `length` ticks.
pub fn arrange(notes: &[InputNote], length: u64, options: Options) -> Score {
    let bar = options.signature.ticks_per_bar().max(1);
    let limit = bar.saturating_mul(MAX_BARS);
    let notes: Vec<InputNote> = notes
        .iter()
        .filter(|n| n.length > 0 && n.pitch < 128 && n.start < limit)
        .take(MAX_NOTES)
        .map(|n| InputNote {
            length: n.length.min(limit - n.start),
            ..*n
        })
        .collect();
    let fifths = if options.percussion {
        0
    } else {
        options
            .fifths
            .unwrap_or_else(|| detect_key(notes.iter().map(|n| (n.pitch, n.length))))
            .clamp(-7, 7)
    };

    let low = notes.iter().map(|n| n.pitch).min();
    let high = notes.iter().map(|n| n.pitch).max();
    let staves: Vec<(Clef, Vec<InputNote>)> = if options.percussion {
        vec![(Clef::Percussion, notes.clone())]
    } else if low.is_none_or(|low| low >= 55) {
        vec![(Clef::Treble, notes.clone())]
    } else if high.is_some_and(|high| high <= 64) {
        vec![(Clef::Bass, notes.clone())]
    } else {
        let (upper, lower) = notes.iter().partition(|n| n.pitch >= 60);
        vec![(Clef::Treble, upper), (Clef::Bass, lower)]
    };

    let written: Vec<(Clef, BTreeSet<u64>, Vec<Chord>)> = staves
        .into_iter()
        .map(|(clef, notes)| {
            let triplets = rhythm::triplet_beats(
                notes
                    .iter()
                    .flat_map(|n| [n.start, n.start.saturating_add(n.length)]),
            );
            let chords = chords(&notes, &options, &triplets);
            (clef, triplets, chords)
        })
        .collect();
    let last = written
        .iter()
        .flat_map(|(_, _, chords)| chords.iter().map(|c| c.end))
        .max()
        .unwrap_or(0);
    // A clip's end rarely needs a bar of its own for a few stray ticks.
    let end = last.max(length.saturating_sub(PPQ / 4));
    let bars = end.div_ceil(bar).clamp(1, MAX_BARS);

    let mut measures: Vec<Measure> = (0..bars)
        .map(|i| Measure {
            start: i.saturating_mul(bar),
            staves: Vec::new(),
        })
        .collect();
    let group = rhythm::group(options.signature);
    let mut beams = 0;
    for (clef, triplets, chords) in written {
        let staff = write_staff(&chords, &options, fifths, bars, &triplets);
        for (measure, mut elements) in measures.iter_mut().zip(staff) {
            if !options.percussion {
                mark_accidentals(&mut elements, fifths);
            }
            beam(&mut elements, group, &mut beams);
            measure.staves.push(Staff { clef, elements });
        }
    }
    Score {
        signature: options.signature,
        fifths,
        measures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q: u64 = PPQ;

    fn options() -> Options {
        Options {
            signature: TimeSignature { beats: 4, unit: 4 },
            fifths: Some(0),
            percussion: false,
        }
    }

    fn note(start: u64, length: u64, pitch: u8) -> InputNote {
        InputNote {
            start,
            length,
            pitch,
        }
    }

    fn line(score: &Score, measure: usize, staff: usize) -> &[Element] {
        &score.measures[measure].staves[staff].elements
    }

    /// Every bar of every staff is filled exactly.
    fn full_bars(score: &Score) {
        let bar = score.signature.ticks_per_bar();
        for measure in &score.measures {
            for staff in &measure.staves {
                let mut at = measure.start;
                for element in &staff.elements {
                    assert_eq!(element.at, at, "a gap or an overlap");
                    at += element.value.length;
                }
                assert_eq!(at, measure.start + bar);
            }
        }
    }

    #[test]
    fn loosely_played_quarters_read_as_quarters() {
        let played = [
            note(10, Q - 900, 60),
            note(Q - 200, Q * 7 / 8, 62),
            note(Q * 2 + 100, Q * 3 / 4, 64),
            note(Q * 3, Q - 50, 65),
        ];
        let score = arrange(&played, Q * 4, options());
        full_bars(&score);
        assert_eq!(score.measures.len(), 1);
        let kinds: Vec<_> = line(&score, 0, 0).iter().map(|e| e.value.kind).collect();
        assert_eq!(kinds, [Kind::Quarter; 4]);
    }

    #[test]
    fn a_note_over_the_bar_line_is_tied() {
        let score = arrange(&[note(Q * 3, Q * 2, 60)], 0, options());
        full_bars(&score);
        assert_eq!(score.measures.len(), 2);
        let first = line(&score, 0, 0).last().unwrap();
        let second = line(&score, 1, 0).first().unwrap();
        assert!(first.heads[0].tied_to && !first.heads[0].tied_from);
        assert!(second.heads[0].tied_from && !second.heads[0].tied_to);
    }

    #[test]
    fn an_empty_part_is_one_bar_of_rest() {
        let score = arrange(&[], 0, options());
        assert_eq!(score.measures.len(), 1);
        assert!(line(&score, 0, 0)[0].whole_bar);
    }

    #[test]
    fn a_wide_range_uses_two_staves() {
        let score = arrange(&[note(0, Q, 36), note(0, Q, 72)], 0, options());
        full_bars(&score);
        let clefs: Vec<_> = score.measures[0].staves.iter().map(|s| s.clef).collect();
        assert_eq!(clefs, [Clef::Treble, Clef::Bass]);
    }

    #[test]
    fn an_accidental_is_printed_once_in_a_bar() {
        let played = [
            note(0, Q, 66),
            note(Q, Q, 66),
            note(Q * 2, Q, 65),
            note(Q * 4, Q, 66),
        ];
        let score = arrange(&played, 0, options());
        let marks = |m: usize| -> Vec<Option<i8>> {
            line(&score, m, 0)
                .iter()
                .flat_map(|e| e.heads.iter().map(|h| h.accidental))
                .collect()
        };
        assert_eq!(marks(0), [Some(1), None, Some(0)]);
        assert_eq!(marks(1), [Some(1)]);
    }

    #[test]
    fn three_notes_in_a_beat_are_a_triplet_and_beamed() {
        let third = Q / 3;
        let played = [
            note(0, third, 60),
            note(third + 40, third, 62),
            note(third * 2 - 30, third, 64),
        ];
        let score = arrange(&played, 0, options());
        full_bars(&score);
        let beat = &line(&score, 0, 0)[..3];
        assert!(
            beat.iter()
                .all(|e| e.value.triplet && e.beam == beat[0].beam)
        );
        assert!(beat[0].beam.is_some());
    }

    #[test]
    fn drums_keep_their_places() {
        let mut drums = options();
        drums.percussion = true;
        let score = arrange(&[note(0, 100, 36), note(0, 100, 42)], 0, drums);
        full_bars(&score);
        let heads = &line(&score, 0, 0)[0].heads;
        assert_eq!(heads.len(), 2);
        assert!(heads.iter().any(|h| h.cross && h.step == 39));
        assert_eq!(score.fifths, 0);
    }

    #[test]
    fn other_time_signatures_fill_their_bars() {
        for (beats, unit) in [(3, 4), (6, 8), (7, 8), (2, 2), (5, 16)] {
            let mut options = options();
            options.signature = TimeSignature { beats, unit };
            let played: Vec<_> = (0..40u64)
                .map(|i| note(i * 1_731, 500 + i * 97, 50 + (i % 30) as u8))
                .collect();
            full_bars(&arrange(&played, 0, options));
        }
    }

    #[test]
    fn a_shorter_part_is_filled_with_rests() {
        let mut score = arrange(&[note(0, Q, 36), note(0, Q, 72)], 0, options());
        score.extend(3);
        full_bars(&score);
        assert_eq!(score.measures.len(), 3);
        assert_eq!(score.measures[2].staves.len(), 2);
    }

    #[test]
    fn absurd_positions_and_lengths_are_cut() {
        let played = [
            note(u64::MAX - 1, u64::MAX, 60),
            note(0, u64::MAX, 61),
            note(5, 0, 62),
            note(0, Q, 200),
        ];
        let score = arrange(&played, u64::MAX, options());
        assert_eq!(score.measures.len() as u64, MAX_BARS);
    }
}
