// SPDX-License-Identifier: MIT OR Apache-2.0
//! Keys and note names.

/// Pitch class of C D E F G A B.
const NATURAL: [u8; 7] = [0, 2, 4, 5, 7, 9, 11];
/// The order sharps are added to a key signature, as letter indices. Flats go the other way.
const SHARPS: [usize; 7] = [3, 0, 4, 1, 5, 2, 6];

/// How a key signature of `fifths` (sharps if positive, flats if negative) alters each letter.
pub(crate) fn signature(fifths: i8) -> [i8; 7] {
    let mut out = [0; 7];
    let count = usize::from(fifths.unsigned_abs().min(7));
    for i in 0..count {
        let letter = if fifths > 0 {
            SHARPS.get(i)
        } else {
            SHARPS.get(6 - i)
        };
        if let Some(slot) = letter.and_then(|&l| out.get_mut(l)) {
            *slot = fifths.signum();
        }
    }
    out
}

/// The diatonic step (seven per octave, C4 is 28) and alteration of a MIDI pitch in a key.
pub(crate) fn spell(pitch: u8, fifths: i8) -> (i32, i8) {
    let class = i32::from(pitch % 12);
    let key = signature(fifths);
    let find = |alter_of: &dyn Fn(usize) -> i8| {
        (0..7).find(|&l| {
            let natural = i32::from(NATURAL.get(l).copied().unwrap_or(0));
            (natural + i32::from(alter_of(l))).rem_euclid(12) == class
        })
    };
    let chromatic = if fifths >= 0 { 1 } else { -1 };
    let (letter, alter) = find(&|l| key.get(l).copied().unwrap_or(0))
        .map(|l| (l, key.get(l).copied().unwrap_or(0)))
        .or_else(|| find(&|_| 0).map(|l| (l, 0)))
        .or_else(|| find(&|_| chromatic).map(|l| (l, chromatic)))
        .unwrap_or((0, 0));
    // The octave is that of the letter: B sharp 3 sounds as C 4.
    let octave = (i32::from(pitch) - i32::from(alter)).div_euclid(12) - 1;
    (octave * 7 + letter as i32, alter)
}

/// Major and minor key profiles (Krumhansl and Kessler).
const MAJOR: [f64; 12] = [
    6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88,
];
const MINOR: [f64; 12] = [
    6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17,
];
/// Sharps or flats of the major key on each pitch class.
const FIFTHS: [i8; 12] = [0, -5, 2, -3, 4, -1, 6, 1, -4, 3, -2, 5];

/// The key signature that best fits the notes, as `(pitch, how long it sounds)`.
pub fn detect_key(notes: impl Iterator<Item = (u8, u64)>) -> i8 {
    let mut heard = [0.0_f64; 12];
    for (pitch, length) in notes {
        if let Some(slot) = heard.get_mut(usize::from(pitch % 12)) {
            *slot += length as f64;
        }
    }
    let mean = heard.iter().sum::<f64>() / 12.0;
    let mut best = (0.0, 0);
    for (profile, minor) in [(MAJOR, false), (MINOR, true)] {
        let average = profile.iter().sum::<f64>() / 12.0;
        let spread = profile
            .iter()
            .map(|p| (p - average).powi(2))
            .sum::<f64>()
            .sqrt();
        for tonic in 0..12_usize {
            let score: f64 = profile
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let h = heard.get((tonic + i) % 12).copied().unwrap_or(0.0);
                    (p - average) * (h - mean)
                })
                .sum::<f64>()
                / spread;
            if score > best.0 {
                // A minor key is written like the major key three semitones up.
                let major = if minor { (tonic + 3) % 12 } else { tonic };
                best = (score, FIFTHS.get(major).copied().unwrap_or(0));
            }
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_found_and_notes_spelled_in_them() {
        let scale = |tonic: u8, steps: [u8; 8]| steps.into_iter().map(move |s| (tonic + s, 100));
        assert_eq!(detect_key(scale(60, [0, 2, 4, 5, 7, 9, 11, 12])), 0);
        assert_eq!(detect_key(scale(62, [0, 2, 4, 5, 7, 9, 11, 12])), 2);
        assert_eq!(detect_key(scale(65, [0, 2, 4, 5, 7, 9, 11, 12])), -1);
        assert_eq!(detect_key(std::iter::empty()), 0);
        // F sharp 4 in G major is in the signature; F natural is not.
        assert_eq!(spell(66, 1), (31, 1));
        assert_eq!(spell(65, 1), (31, 0));
        // B flat in F major, and the same key sound as A sharp in G.
        assert_eq!(spell(70, -1), (34, -1));
        assert_eq!(spell(70, 1), (33, 1));
        // C flat major's C flat sits in the octave of its letter.
        assert_eq!(spell(59, -7), (28, -1));
    }
}
