// SPDX-License-Identifier: MIT OR Apache-2.0
//! Output formats from stereo to 9.1.6, and where each speaker stands.
//!
//! Channels are always in one order: L R C LFE, rear surrounds, side surrounds, wides, then the
//! heights from front to back. Where a WAV channel mask can express a format, that order is the
//! mask's order.

use serde::{Deserialize, Serialize};

/// The most channels a format has.
pub const MAX_OUTPUTS: usize = 16;

/// A speaker: its short name and its place. `x` runs from left (-1) to right (1), `y` from the back
/// (-1) to the front (1), and `z` is 1 for a speaker overhead.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Speaker {
    pub name: &'static str,
    pub x: f32,
    pub y: f32,
    pub z: f32,
    /// Its bit in a WAV channel mask, if the format has one for it.
    pub wav_bit: Option<u32>,
    /// How far from straight ahead it is, in degrees, for loudness weighting.
    pub azimuth: f32,
}

macro_rules! speaker {
    ($name:literal, $x:literal, $y:literal, $z:literal, $bit:expr, $az:literal) => {
        Speaker {
            name: $name,
            x: $x,
            y: $y,
            z: $z,
            wav_bit: $bit,
            azimuth: $az,
        }
    };
}

const L: Speaker = speaker!("L", -1.0, 1.0, 0.0, Some(0x1), 30.0);
const R: Speaker = speaker!("R", 1.0, 1.0, 0.0, Some(0x2), 30.0);
const C: Speaker = speaker!("C", 0.0, 1.0, 0.0, Some(0x4), 0.0);
const LFE: Speaker = speaker!("LFE", 0.0, 1.0, 0.0, Some(0x8), 0.0);
/// The surrounds of 5.1, at about 110 degrees.
const LS: Speaker = speaker!("Ls", -1.0, -1.0, 0.0, Some(0x10), 110.0);
const RS: Speaker = speaker!("Rs", 1.0, -1.0, 0.0, Some(0x20), 110.0);
const LRS: Speaker = speaker!("Lrs", -1.0, -1.0, 0.0, Some(0x10), 135.0);
const RRS: Speaker = speaker!("Rrs", 1.0, -1.0, 0.0, Some(0x20), 135.0);
const LSS: Speaker = speaker!("Lss", -1.0, 0.0, 0.0, Some(0x200), 90.0);
const RSS: Speaker = speaker!("Rss", 1.0, 0.0, 0.0, Some(0x400), 90.0);
const LW: Speaker = speaker!("Lw", -1.0, 0.5, 0.0, None, 60.0);
const RW: Speaker = speaker!("Rw", 1.0, 0.5, 0.0, None, 60.0);
const LTF: Speaker = speaker!("Ltf", -1.0, 1.0, 1.0, Some(0x1000), 45.0);
const RTF: Speaker = speaker!("Rtf", 1.0, 1.0, 1.0, Some(0x4000), 45.0);
const LTM: Speaker = speaker!("Ltm", -1.0, 0.0, 1.0, None, 90.0);
const RTM: Speaker = speaker!("Rtm", 1.0, 0.0, 1.0, None, 90.0);
const LTR: Speaker = speaker!("Ltr", -1.0, -1.0, 1.0, Some(0x8000), 135.0);
const RTR: Speaker = speaker!("Rtr", 1.0, -1.0, 1.0, Some(0x20000), 135.0);

/// The speaker format of the mix.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    #[serde(rename = "2.0")]
    Stereo,
    #[serde(rename = "5.1")]
    Surround51,
    #[serde(rename = "7.1")]
    Surround71,
    #[serde(rename = "5.1.2")]
    Immersive512,
    #[serde(rename = "5.1.4")]
    Immersive514,
    #[serde(rename = "7.1.2")]
    Immersive712,
    #[serde(rename = "7.1.4")]
    Immersive714,
    #[serde(rename = "7.1.6")]
    Immersive716,
    #[serde(rename = "9.1.4")]
    Immersive914,
    #[serde(rename = "9.1.6")]
    Immersive916,
}

impl Layout {
    pub const ALL: [Self; 10] = [
        Self::Stereo,
        Self::Surround51,
        Self::Surround71,
        Self::Immersive512,
        Self::Immersive514,
        Self::Immersive712,
        Self::Immersive714,
        Self::Immersive716,
        Self::Immersive914,
        Self::Immersive916,
    ];

    /// The name people use, such as `7.1.4`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Stereo => "2.0",
            Self::Surround51 => "5.1",
            Self::Surround71 => "7.1",
            Self::Immersive512 => "5.1.2",
            Self::Immersive514 => "5.1.4",
            Self::Immersive712 => "7.1.2",
            Self::Immersive714 => "7.1.4",
            Self::Immersive716 => "7.1.6",
            Self::Immersive914 => "9.1.4",
            Self::Immersive916 => "9.1.6",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|l| l.id() == id)
    }

    /// The speakers in channel order.
    pub fn speakers(self) -> &'static [Speaker] {
        match self {
            Self::Stereo => &[L, R],
            Self::Surround51 => &[L, R, C, LFE, LS, RS],
            Self::Surround71 => &[L, R, C, LFE, LRS, RRS, LSS, RSS],
            Self::Immersive512 => &[L, R, C, LFE, LS, RS, LTM, RTM],
            Self::Immersive514 => &[L, R, C, LFE, LS, RS, LTF, RTF, LTR, RTR],
            Self::Immersive712 => &[L, R, C, LFE, LRS, RRS, LSS, RSS, LTM, RTM],
            Self::Immersive714 => &[L, R, C, LFE, LRS, RRS, LSS, RSS, LTF, RTF, LTR, RTR],
            Self::Immersive716 => &[
                L, R, C, LFE, LRS, RRS, LSS, RSS, LTF, RTF, LTM, RTM, LTR, RTR,
            ],
            Self::Immersive914 => &[L, R, C, LFE, LRS, RRS, LSS, RSS, LW, RW, LTF, RTF, LTR, RTR],
            Self::Immersive916 => &[
                L, R, C, LFE, LRS, RRS, LSS, RSS, LW, RW, LTF, RTF, LTM, RTM, LTR, RTR,
            ],
        }
    }

    pub fn channels(self) -> usize {
        self.speakers().len()
    }

    pub fn is_surround(self) -> bool {
        self != Self::Stereo
    }

    /// Whether there is a channel for low-frequency effects.
    pub fn lfe(self) -> Option<usize> {
        self.speakers().iter().position(|s| s.name == "LFE")
    }

    /// The WAV channel mask, or 0 where the format has speakers a mask cannot name.
    pub fn wav_mask(self) -> u32 {
        let mut mask = 0;
        for speaker in self.speakers() {
            match speaker.wav_bit {
                Some(bit) => mask |= bit,
                None => return 0,
            }
        }
        mask
    }

    /// How much each channel counts towards loudness (ITU-R BS.1770-4): the LFE not at all, the
    /// speakers beside the listener 1.41, the rest 1.
    pub fn loudness_weights(self) -> Vec<f64> {
        self.speakers()
            .iter()
            .map(|s| {
                if s.name == "LFE" {
                    0.0
                } else if s.z == 0.0 && (60.0..=120.0).contains(&s.azimuth) {
                    1.41
                } else {
                    1.0
                }
            })
            .collect()
    }

    /// The gain of each channel into the left and right of a stereo fold-down (ITU-R BS.775: centre
    /// and surrounds at -3 dB, LFE left out).
    pub fn downmix(self) -> Vec<(f32, f32)> {
        const HALF_POWER: f32 = core::f32::consts::FRAC_1_SQRT_2;
        self.speakers()
            .iter()
            .map(|s| match s.name {
                "L" => (1.0, 0.0),
                "R" => (0.0, 1.0),
                "C" => (HALF_POWER, HALF_POWER),
                "LFE" => (0.0, 0.0),
                _ if s.x < 0.0 => (HALF_POWER, 0.0),
                _ => (0.0, HALF_POWER),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, MAX_OUTPUTS};

    #[test]
    fn every_layout_has_the_channels_its_name_says() {
        for layout in Layout::ALL {
            let parts: Vec<usize> = layout
                .id()
                .split('.')
                .filter_map(|p| p.parse().ok())
                .collect();
            assert_eq!(
                parts.iter().sum::<usize>(),
                layout.channels(),
                "{}",
                layout.id()
            );
            let heights = layout.speakers().iter().filter(|s| s.z > 0.0).count();
            assert_eq!(
                heights,
                parts.get(2).copied().unwrap_or(0),
                "{}",
                layout.id()
            );
            assert!(layout.channels() <= MAX_OUTPUTS);
            assert_eq!(Layout::from_id(layout.id()), Some(layout));
        }
    }

    #[test]
    fn wav_masks_list_channels_in_mask_order() {
        for layout in Layout::ALL {
            if layout.wav_mask() == 0 {
                continue;
            }
            let bits: Vec<u32> = layout.speakers().iter().filter_map(|s| s.wav_bit).collect();
            assert!(bits.windows(2).all(|w| w[0] < w[1]), "{}", layout.id());
        }
        assert_eq!(Layout::Surround51.wav_mask(), 0x3F);
        assert_eq!(Layout::Surround71.wav_mask(), 0x63F);
        assert_eq!(Layout::Immersive714.wav_mask(), 0x2D63F);
        assert_eq!(Layout::Immersive916.wav_mask(), 0);
    }
}
