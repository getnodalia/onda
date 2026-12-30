// SPDX-License-Identifier: MIT OR Apache-2.0
//! Interleaved sample bytes to channel buffers and back.

/// How samples are laid out in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Unsigned 8-bit (WAV).
    Uint8,
    /// Signed integer of `bytes` bytes.
    Int {
        bytes: usize,
        big: bool,
    },
    Float32 {
        big: bool,
    },
    Float64 {
        big: bool,
    },
}

impl Layout {
    pub fn bytes(self) -> usize {
        match self {
            Self::Uint8 => 1,
            Self::Int { bytes, .. } => bytes,
            Self::Float32 { .. } => 4,
            Self::Float64 { .. } => 8,
        }
    }

    fn read(self, raw: &[u8]) -> f32 {
        // `raw` is exactly `self.bytes()` long; short input reads as silence.
        let mut b = [0u8; 8];
        for (to, from) in b.iter_mut().zip(raw) {
            *to = *from;
        }
        match self {
            Self::Uint8 => (f32::from(b[0]) - 128.0) / 128.0,
            Self::Int { bytes, big } => {
                let bytes = bytes.clamp(1, 4);
                let mut word = [0u8; 4];
                // Left-justify in 32 bits so the sign comes out right.
                for (i, out) in word.iter_mut().take(bytes).enumerate() {
                    let from = if big { i } else { bytes - 1 - i };
                    *out = b.get(from).copied().unwrap_or(0);
                }
                (f64::from(i32::from_be_bytes(word)) / 2_147_483_648.0) as f32
            }
            Self::Float32 { big } => {
                let word = [b[0], b[1], b[2], b[3]];
                let v = if big {
                    f32::from_be_bytes(word)
                } else {
                    f32::from_le_bytes(word)
                };
                if v.is_finite() { v } else { 0.0 }
            }
            Self::Float64 { big } => {
                let v = if big {
                    f64::from_be_bytes(b)
                } else {
                    f64::from_le_bytes(b)
                };
                if v.is_finite() { v as f32 } else { 0.0 }
            }
        }
    }
}

/// Split interleaved bytes into `channels` buffers of whole frames.
pub fn deinterleave(data: &[u8], channels: usize, layout: Layout) -> Vec<Vec<f32>> {
    let step = layout.bytes();
    let frame = step * channels.max(1);
    let frames = data.len() / frame;
    let mut out: Vec<Vec<f32>> = (0..channels).map(|_| Vec::with_capacity(frames)).collect();
    for block in data.chunks_exact(frame) {
        for (channel, raw) in out.iter_mut().zip(block.chunks_exact(step)) {
            channel.push(layout.read(raw));
        }
    }
    out
}

/// A small deterministic noise source for dither.
#[derive(Debug)]
pub struct Dither(u64);

impl Default for Dither {
    fn default() -> Self {
        Self(0x9E37_79B9_7F4A_7C15)
    }
}

impl Dither {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Quantise to a signed integer of `bits` bits with triangular dither of one step. Silence
    /// stays digital silence, and full scale clips instead of wrapping.
    pub fn quantise(&mut self, x: f32, bits: u16) -> i32 {
        let scale = (1u64 << (bits.clamp(8, 32) - 1)) as f64;
        let x = if x.is_finite() { f64::from(x) } else { 0.0 };
        let mut v = x * scale;
        // A 24-bit or wider step is below what `f32` can hold; dithering it adds nothing.
        if x != 0.0 && bits < 24 && v.fract() != 0.0 {
            v += self.uniform() - self.uniform();
        }
        v.round().clamp(-scale, scale - 1.0) as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_read_with_their_sign() {
        let l = Layout::Int {
            bytes: 3,
            big: false,
        };
        let data = [0x00, 0x00, 0x80, 0xFF, 0xFF, 0x7F];
        let out = deinterleave(&data, 1, l);
        assert_eq!(out[0][0], -1.0);
        assert!((out[0][1] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn dither_keeps_silence_and_clips() {
        let mut d = Dither::default();
        assert_eq!(d.quantise(0.0, 16), 0);
        assert_eq!(d.quantise(2.0, 16), 32_767);
        assert_eq!(d.quantise(-2.0, 16), -32_768);
        assert_eq!(d.quantise(0.5, 16), 16_384);
    }
}
