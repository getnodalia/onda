// SPDX-License-Identifier: MIT OR Apache-2.0
//! Placing a track among the speakers of a surround format.
//!
//! A source is a point in the room. It is shared between the ear level and the overhead speakers
//! by its height, then between the two rows of speakers around it front to back, then between the
//! two speakers around it in each row. Every step keeps the power constant.

use onda_dsp::{Biquad, BiquadKind, Coefficients, db_to_gain};
use onda_project::{Layout, MAX_OUTPUTS, Surround};

/// One gain for each channel of a format.
pub type Gains = [f32; MAX_OUTPUTS];

/// Above this the LFE channel carries nothing.
const LFE_CUTOFF_HZ: f64 = 120.0;

/// The two of `count` ascending positions around `at`, and how far it is from the first to the
/// second.
fn bracket(positions: &[f32; MAX_OUTPUTS], count: usize, at: f32) -> (usize, usize, f32) {
    let used = positions.get(..count).unwrap_or(positions);
    let after = used.partition_point(|&p| p <= at);
    let Some(below) = after.checked_sub(1) else {
        return (0, 0, 0.0);
    };
    match (used.get(below), used.get(after)) {
        (Some(&a), Some(&b)) if b > a && at > a => (below, after, (at - a) / (b - a)),
        _ => (below, below, 0.0),
    }
}

/// Gains that keep the power of two neighbours at one.
fn equal_power(t: f32) -> (f32, f32) {
    let angle = t.clamp(0.0, 1.0) * core::f32::consts::FRAC_PI_2;
    let snap = |g: f32| if g < 1e-6 { 0.0 } else { g.min(1.0) };
    (snap(angle.cos()), snap(angle.sin()))
}

/// The distinct values of `of` among the speakers `keep` accepts, ascending.
fn distinct(
    layout: Layout,
    keep: impl Fn(usize) -> bool,
    of: impl Fn(usize) -> f32,
) -> ([f32; MAX_OUTPUTS], usize) {
    let mut values = [0.0; MAX_OUTPUTS];
    let mut count = 0;
    for i in (0..layout.channels()).filter(|&i| keep(i)) {
        let value = of(i);
        if !values.iter().take(count).any(|&v| v == value)
            && let Some(slot) = values.get_mut(count)
        {
            *slot = value;
            count += 1;
        }
    }
    if let Some(used) = values.get_mut(..count) {
        used.sort_unstable_by(f32::total_cmp);
    }
    (values, count)
}

/// Constant-power gains of a point at `x` (left -1 to right 1), `y` (back -1 to front 1) and `z`
/// (ear level 0 to overhead 1). The squares add up to one; the LFE channel gets nothing.
pub fn speaker_gains(layout: Layout, x: f32, y: f32, z: f32) -> Gains {
    let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
    let (x, y) = (clean(x).clamp(-1.0, 1.0), clean(y).clamp(-1.0, 1.0));
    let speakers = layout.speakers();
    let lfe = layout.lfe();
    let overhead = |i: usize| speakers.get(i).is_some_and(|s| s.z > 0.0);
    let (ear, top) = if (0..speakers.len()).any(overhead) {
        equal_power(clean(z))
    } else {
        (1.0, 0.0)
    };
    let mut gains = [0.0; MAX_OUTPUTS];
    for (above, weight) in [(false, ear), (true, top)] {
        if weight <= 0.0 {
            continue;
        }
        let in_layer = |i: usize| overhead(i) == above && Some(i) != lfe;
        let at = |i: usize| speakers.get(i).map_or((0.0, 0.0), |s| (s.x, s.y));
        let (rows, row_count) = distinct(layout, in_layer, |i| at(i).1);
        let (back, front, along) = bracket(&rows, row_count, y);
        let (to_back, to_front) = if back == front {
            (1.0, 0.0)
        } else {
            equal_power(along)
        };
        for (row, share) in [(back, to_back), (front, to_front)] {
            let Some(&row_y) = rows.get(row) else {
                continue;
            };
            if share <= 0.0 {
                continue;
            }
            let in_row = |i: usize| in_layer(i) && at(i).1 == row_y;
            let (columns, column_count) = distinct(layout, in_row, |i| at(i).0);
            let (left, right, across) = bracket(&columns, column_count, x);
            let (to_left, to_right) = if left == right {
                (1.0, 0.0)
            } else {
                equal_power(across)
            };
            for (column, pan) in [(left, to_left), (right, to_right)] {
                let Some(&column_x) = columns.get(column) else {
                    continue;
                };
                for (i, gain) in gains.iter_mut().enumerate().take(speakers.len()) {
                    if pan > 0.0 && in_row(i) && at(i).0 == column_x {
                        *gain += weight * share * pan;
                    }
                }
            }
        }
    }
    gains
}

/// What a track is set to, at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Position {
    pub pan: f32,
    pub place: Surround,
}

/// The gains of a stereo source into every channel: from its left side, from its right side, and
/// the level of its mono sum into the LFE.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Matrix {
    pub left: Gains,
    pub right: Gains,
    pub lfe: f32,
}

impl Matrix {
    pub fn new(layout: Layout, at: Position) -> Self {
        let Position { pan, place } = at;
        let side = |x: f32| speaker_gains(layout, x, place.front, place.height);
        let mut left = side(pan - place.width);
        let mut right = side(pan + place.width);
        // The two sides of a mono clip add up where they share a speaker. Scale them so it stays
        // as loud when the sides are brought together as when they are apart.
        let together: f32 = left
            .iter()
            .zip(&right)
            .map(|(l, r)| (l + r) * (l + r))
            .sum();
        if together > 2.0 {
            let scale = (2.0 / together).sqrt();
            for gain in left.iter_mut().chain(right.iter_mut()) {
                *gain *= scale;
            }
        }
        Self {
            left,
            right,
            lfe: db_to_gain(place.lfe_db.min(onda_project::limits::MAX_VOLUME_DB)),
        }
    }
}

/// A track's panner: where it is now, and the filter of its LFE send.
#[derive(Debug)]
pub(crate) struct Panner {
    pub layout: Layout,
    pub lfe: Option<usize>,
    /// The position of `current`, so gains are only worked out when something moves.
    pub at: Position,
    pub current: Matrix,
    pub filter: [Biquad; 2],
}

impl Panner {
    pub fn new(layout: Layout, at: Position, sample_rate: u32) -> Self {
        let low = Coefficients::design(
            BiquadKind::LowPass,
            LFE_CUTOFF_HZ,
            core::f64::consts::FRAC_1_SQRT_2,
            0.0,
            f64::from(sample_rate),
        );
        Self {
            layout,
            lfe: layout.lfe(),
            at,
            current: Matrix::new(layout, at),
            filter: [Biquad::new(low), Biquad::new(low)],
        }
    }

    /// The gains to reach by the end of the next chunk.
    pub fn target(&mut self, at: Position) -> Matrix {
        if at == self.at {
            self.current
        } else {
            self.at = at;
            Matrix::new(self.layout, at)
        }
    }

    pub fn low_pass(&mut self, sample: f32) -> f32 {
        let [first, second] = &mut self.filter;
        second.step(first.step(f64::from(sample))) as f32
    }
}

#[cfg(test)]
mod tests {
    use onda_project::Layout;

    use super::speaker_gains;

    fn only(layout: Layout, x: f32, y: f32, z: f32) -> Vec<&'static str> {
        let gains = speaker_gains(layout, x, y, z);
        layout
            .speakers()
            .iter()
            .zip(gains)
            .filter(|(_, g)| *g > 0.0)
            .map(|(s, _)| s.name)
            .collect()
    }

    #[test]
    fn a_source_on_a_speaker_plays_only_there() {
        for layout in Layout::ALL {
            for speaker in layout.speakers().iter().filter(|s| s.name != "LFE") {
                let found = only(layout, speaker.x, speaker.y, speaker.z);
                assert_eq!(found, [speaker.name], "{} {}", layout.id(), speaker.name);
            }
        }
        assert_eq!(only(Layout::Immersive916, -1.0, 0.5, 0.0), ["Lw"]);
        assert_eq!(only(Layout::Surround51, 0.0, 1.0, 1.0), ["C"]);
    }

    #[test]
    fn power_is_the_same_everywhere() {
        for layout in Layout::ALL {
            for x in [-1.0, -0.6, 0.0, 0.25, 1.0] {
                for y in [-1.0, -0.3, 0.0, 0.5, 0.75, 1.0] {
                    for z in [0.0, 0.4, 1.0] {
                        let gains = speaker_gains(layout, x, y, z);
                        let power: f32 = gains.iter().map(|g| g * g).sum();
                        assert!((power - 1.0).abs() < 1e-4, "{} {x} {y} {z}", layout.id());
                        if let Some(lfe) = layout.lfe() {
                            assert_eq!(gains.get(lfe), Some(&0.0));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn hostile_positions_give_finite_gains() {
        let gains = speaker_gains(Layout::Immersive714, f32::NAN, f32::INFINITY, -5.0);
        assert!(gains.iter().all(|g| g.is_finite()));
    }
}
