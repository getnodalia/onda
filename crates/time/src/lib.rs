// SPDX-License-Identifier: MIT OR Apache-2.0
//! Musical time and sample time, in integers.
//!
//! Positions on the timeline are [`Tick`]s ([`PPQ`] per quarter note), so editing never
//! accumulates rounding. A [`TempoMap`] turns them into sample positions with 32 fractional bits,
//! computed from whole numbers: the same project gives the same samples on every machine.
#![forbid(unsafe_code)]

use serde::{Deserialize, Serialize};

/// A position or a length on the musical timeline.
pub type Tick = u64;

/// Ticks in a quarter note.
pub const PPQ: u64 = 15_360;

/// The furthest position a project may reach (about 71 million quarter notes).
pub const MAX_TICK: Tick = 1 << 40;

/// Slowest and fastest tempo, in thousandths of a beat per minute.
pub const MIN_MILLI_BPM: u32 = 20_000;
pub const MAX_MILLI_BPM: u32 = 999_000;

/// Highest sample rate the conversions accept.
pub const MAX_SAMPLE_RATE: u32 = 768_000;

const FRAC: u32 = 32;

/// A tempo change: from `at`, the music runs at `milli_bpm` / 1000 quarter notes per minute.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TempoChange {
    pub at: Tick,
    pub milli_bpm: u32,
}

/// Beats per bar and the note that counts as a beat.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSignature {
    pub beats: u8,
    pub unit: u8,
}

impl Default for TimeSignature {
    fn default() -> Self {
        Self { beats: 4, unit: 4 }
    }
}

impl TimeSignature {
    pub fn is_valid(self) -> bool {
        (1..=64).contains(&self.beats) && matches!(self.unit, 1 | 2 | 4 | 8 | 16 | 32)
    }

    pub fn ticks_per_beat(self) -> u64 {
        PPQ * 4 / u64::from(self.unit.max(1))
    }

    pub fn ticks_per_bar(self) -> u64 {
        self.ticks_per_beat() * u64::from(self.beats.max(1))
    }
}

/// A bar, a beat and the ticks into it, all counted from 1 except the ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BarPosition {
    pub bar: u64,
    pub beat: u64,
    pub tick: u64,
}

/// The tempo along the timeline. Always has a change at tick 0.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TempoMap {
    changes: Vec<TempoChange>,
    #[serde(default)]
    pub signature: TimeSignature,
}

impl Default for TempoMap {
    fn default() -> Self {
        Self::constant(120_000)
    }
}

/// Clamp a tempo to what the engine plays.
pub fn clamp_milli_bpm(milli_bpm: u32) -> u32 {
    milli_bpm.clamp(MIN_MILLI_BPM, MAX_MILLI_BPM)
}

impl TempoMap {
    pub fn constant(milli_bpm: u32) -> Self {
        Self {
            changes: vec![TempoChange {
                at: 0,
                milli_bpm: clamp_milli_bpm(milli_bpm),
            }],
            signature: TimeSignature::default(),
        }
    }

    pub fn changes(&self) -> &[TempoChange] {
        &self.changes
    }

    /// Set the tempo from `at` on, until the next change.
    pub fn set(&mut self, at: Tick, milli_bpm: u32) {
        let at = at.min(MAX_TICK);
        let milli_bpm = clamp_milli_bpm(milli_bpm);
        match self.changes.binary_search_by_key(&at, |c| c.at) {
            Ok(i) => {
                if let Some(c) = self.changes.get_mut(i) {
                    c.milli_bpm = milli_bpm;
                }
            }
            Err(i) => self.changes.insert(i, TempoChange { at, milli_bpm }),
        }
    }

    /// Remove the change at `at`. The one at tick 0 stays.
    pub fn remove(&mut self, at: Tick) -> bool {
        match self.changes.binary_search_by_key(&at, |c| c.at) {
            Ok(i) if at != 0 => {
                self.changes.remove(i);
                true
            }
            _ => false,
        }
    }

    /// Whether the map, as read from a file, can be used.
    pub fn is_valid(&self) -> bool {
        self.signature.is_valid()
            && self.changes.first().is_some_and(|c| c.at == 0)
            && self.changes.len() <= 10_000
            && self.changes.windows(2).all(|w| match w {
                [a, b] => a.at < b.at,
                _ => true,
            })
            && self
                .changes
                .iter()
                .all(|c| c.at <= MAX_TICK && (MIN_MILLI_BPM..=MAX_MILLI_BPM).contains(&c.milli_bpm))
    }

    pub fn milli_bpm_at(&self, tick: Tick) -> u32 {
        let i = self.changes.partition_point(|c| c.at <= tick);
        self.changes
            .get(i.saturating_sub(1))
            .map_or(120_000, |c| clamp_milli_bpm(c.milli_bpm))
    }

    /// The sample position of `tick`, with 32 fractional bits.
    fn fixed_at(&self, tick: Tick, sample_rate: u32) -> u128 {
        let tick = tick.min(MAX_TICK);
        let mut total = 0u128;
        let mut at = 0;
        let mut milli_bpm = self.milli_bpm_at(0);
        for change in self.changes.iter().skip(1) {
            if change.at >= tick {
                break;
            }
            total += span(change.at.saturating_sub(at), milli_bpm, sample_rate);
            at = change.at;
            milli_bpm = clamp_milli_bpm(change.milli_bpm);
        }
        total + span(tick.saturating_sub(at), milli_bpm, sample_rate)
    }

    /// The first sample at or after `tick`.
    pub fn sample_at(&self, tick: Tick, sample_rate: u32) -> u64 {
        let fixed = self.fixed_at(tick, sample_rate);
        u64::try_from((fixed + ((1 << FRAC) - 1)) >> FRAC).unwrap_or(u64::MAX)
    }

    /// The last tick at or before `sample`.
    pub fn tick_at(&self, sample: u64, sample_rate: u32) -> Tick {
        let target = u128::from(sample) << FRAC;
        let mut start = 0u128;
        let mut at = 0;
        let mut milli_bpm = self.milli_bpm_at(0);
        for change in self.changes.iter().skip(1) {
            let end = start + span(change.at.saturating_sub(at), milli_bpm, sample_rate);
            if end > target {
                break;
            }
            start = end;
            at = change.at;
            milli_bpm = clamp_milli_bpm(change.milli_bpm);
        }
        let rate = u128::from(sample_rate.clamp(1, MAX_SAMPLE_RATE));
        // `target` is below 2^96 and the factor below 2^34, so this cannot overflow.
        let ticks = (target.saturating_sub(start)) * u128::from(PPQ) * u128::from(milli_bpm)
            / ((60_000u128 * rate) << FRAC);
        at.saturating_add(u64::try_from(ticks).unwrap_or(u64::MAX))
            .min(MAX_TICK)
    }

    pub fn bar_position(&self, tick: Tick) -> BarPosition {
        let bar = self.signature.ticks_per_bar();
        let beat = self.signature.ticks_per_beat();
        BarPosition {
            bar: tick / bar + 1,
            beat: (tick % bar) / beat + 1,
            tick: tick % beat,
        }
    }

    /// Minutes and seconds at `tick`, for a time ruler.
    pub fn seconds_at(&self, tick: Tick) -> f64 {
        self.sample_at(tick, 48_000) as f64 / 48_000.0
    }
}

/// How many samples, with 32 fractional bits, `ticks` take at a tempo.
fn span(ticks: u64, milli_bpm: u32, sample_rate: u32) -> u128 {
    let rate = u128::from(sample_rate.clamp(1, MAX_SAMPLE_RATE));
    // 2^40 ticks * 2^16 (60 000) * 2^20 (rate) * 2^32 fits in 128 bits.
    ((u128::from(ticks) * 60_000 * rate) << FRAC) / (u128::from(PPQ) * u128::from(milli_bpm.max(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_quarter_at_120_is_half_a_second() {
        let map = TempoMap::constant(120_000);
        assert_eq!(map.sample_at(PPQ, 48_000), 24_000);
        assert_eq!(map.tick_at(24_000, 48_000), PPQ);
        assert_eq!(map.tick_at(23_999, 48_000), PPQ - 1);
    }

    #[test]
    fn tempo_changes_accumulate_without_drift() {
        let mut map = TempoMap::constant(120_000);
        map.set(4 * PPQ, 90_000);
        // Four quarters at 120 (2 s) then four at 90 (2.666… s).
        assert_eq!(map.sample_at(8 * PPQ, 48_000), 96_000 + 128_000);
        // A thousand changes of an awkward tempo end where one does.
        let mut many = TempoMap::constant(97_301);
        for i in 1..1000 {
            many.set(i * 7, 97_301);
        }
        let one = TempoMap::constant(97_301);
        let end = 100_000 * PPQ;
        assert!(
            many.sample_at(end, 44_100)
                .abs_diff(one.sample_at(end, 44_100))
                <= 1
        );
    }

    #[test]
    fn ticks_and_samples_round_trip() {
        let mut map = TempoMap::constant(133_333);
        map.set(PPQ * 3 + 17, 71_000);
        for tick in [0, 1, 999, PPQ, PPQ * 3 + 17, PPQ * 50] {
            let sample = map.sample_at(tick, 44_100);
            assert!(map.tick_at(sample, 44_100).abs_diff(tick) <= 1, "{tick}");
        }
    }

    #[test]
    fn bars_and_beats() {
        let map = TempoMap {
            signature: TimeSignature { beats: 3, unit: 8 },
            ..TempoMap::default()
        };
        let position = map.bar_position(PPQ / 2 * 4 + 5);
        assert_eq!((position.bar, position.beat, position.tick), (2, 2, 5));
    }

    #[test]
    fn hostile_maps_are_refused() {
        let late_start = TempoMap {
            changes: vec![TempoChange {
                at: 5,
                milli_bpm: 120_000,
            }],
            signature: TimeSignature::default(),
        };
        assert!(!late_start.is_valid());
        let zero_tempo = TempoMap {
            changes: vec![TempoChange {
                at: 0,
                milli_bpm: 0,
            }],
            signature: TimeSignature::default(),
        };
        assert!(!zero_tempo.is_valid());
        // Even an invalid map never divides by zero.
        assert!(zero_tempo.sample_at(PPQ, 48_000) > 0);
    }
}
