// SPDX-License-Identifier: MIT OR Apache-2.0
//! Music notation: turns played notes into a score (note values, rests, ties, beams, key,
//! spelling and clefs) and writes it as MusicXML. Drawing it is the app's job.
#![forbid(unsafe_code)]

mod musicxml;
mod rhythm;
mod score;
mod spelling;

pub use musicxml::{Part, musicxml};
pub use score::{
    Clef, Element, Head, InputNote, Kind, MAX_BARS, MAX_NOTES, Measure, Options, Score, Staff,
    Value, arrange,
};
pub use spelling::detect_key;
