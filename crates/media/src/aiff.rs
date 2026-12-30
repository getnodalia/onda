// SPDX-License-Identifier: MIT OR Apache-2.0
//! AIFF and AIFF-C (Apple's "Audio Interchange File Format" specification 1.3): big-endian
//! chunks, uncompressed, little-endian (`sowt`) and floating-point audio.

use crate::bytes::Cursor;
use crate::pcm::{self, Dither, Layout};
use crate::{AudioData, AudioInfo, FileFormat, MAX_CHANNELS, MediaError, SampleFormat, check_size};

/// An IEEE 754 80-bit extended float, which AIFF uses for the sample rate.
fn read_extended(bytes: [u8; 10]) -> f64 {
    let exponent = i32::from(u16::from_be_bytes([bytes[0], bytes[1]]) & 0x7FFF);
    let mut mantissa = [0; 8];
    mantissa.copy_from_slice(&bytes[2..]);
    let mantissa = u64::from_be_bytes(mantissa) as f64;
    mantissa * 2f64.powi((exponent - 16_383 - 63).clamp(-1_100, 1_100))
}

fn write_extended(value: u32) -> [u8; 10] {
    let mut out = [0; 10];
    if value == 0 {
        return out;
    }
    let shift = value.leading_zeros();
    let exponent = (16_383 + 31 - shift) as u16;
    out[..2].copy_from_slice(&exponent.to_be_bytes());
    let mantissa = u64::from(value) << (32 + shift);
    out[2..].copy_from_slice(&mantissa.to_be_bytes());
    out
}

struct Common {
    channels: usize,
    frames: u32,
    bits: u16,
    rate: u32,
    compression: [u8; 4],
}

impl Common {
    fn read(body: &[u8], aifc: bool) -> Result<Self, MediaError> {
        let mut c = Cursor::new(body);
        let channels = usize::from(c.u16_be()?);
        let frames = c.u32_be()?;
        let bits = c.u16_be()?;
        let rate = read_extended(c.array()?);
        let compression = if aifc { c.array()? } else { *b"NONE" };
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(MediaError::format(format!("{channels} channels")));
        }
        if !(1.0..=4_000_000.0).contains(&rate) {
            return Err(MediaError::format("an impossible sample rate"));
        }
        Ok(Self {
            channels,
            frames,
            bits,
            rate: rate.round() as u32,
            compression,
        })
    }

    fn layout(&self) -> Result<Layout, MediaError> {
        let bytes = usize::from(self.bits.div_ceil(8));
        match &self.compression {
            b"NONE" | b"twos" if (1..=4).contains(&bytes) => Ok(Layout::Int { bytes, big: true }),
            b"sowt" if (1..=4).contains(&bytes) => Ok(Layout::Int { bytes, big: false }),
            b"fl32" | b"FL32" => Ok(Layout::Float32 { big: true }),
            b"fl64" | b"FL64" => Ok(Layout::Float64 { big: true }),
            other => Err(MediaError::unsupported(format!(
                "AIFF-C encoding {} with {} bits",
                String::from_utf8_lossy(other),
                self.bits
            ))),
        }
    }
}

pub fn decode(data: &[u8]) -> Result<(AudioData, AudioInfo), MediaError> {
    let mut c = Cursor::new(data);
    if &c.array::<4>()? != b"FORM" {
        return Err(MediaError::format("not an AIFF file"));
    }
    let _size = c.u32_be()?;
    let kind: [u8; 4] = c.array()?;
    let aifc = match &kind {
        b"AIFF" => false,
        b"AIFC" => true,
        _ => return Err(MediaError::unsupported("an IFF file that is not audio")),
    };
    let mut common = None;
    let mut sound = None;
    while c.remaining() >= 8 {
        let id: [u8; 4] = c.array()?;
        let want = c.u32_be()? as usize;
        let body = c.take_up_to(want);
        match &id {
            b"COMM" => common = Some(Common::read(body, aifc)?),
            b"SSND" => {
                let mut s = Cursor::new(body);
                let offset = s.u32_be()? as usize;
                let _block = s.u32_be()?;
                s.skip(offset);
                sound = Some(s.take_up_to(s.remaining()));
            }
            _ => {}
        }
        c.skip(want & 1);
    }
    let common = common.ok_or_else(|| MediaError::format("no COMM chunk"))?;
    let layout = common.layout()?;
    let sound = sound.unwrap_or(&[]);
    let frame = layout.bytes() * common.channels;
    let available = sound.len() / frame;
    let frames = (common.frames as usize).min(available);
    check_size(common.channels, frames as u64)?;
    let used = sound.get(..frames * frame).unwrap_or(sound);
    Ok((
        AudioData {
            sample_rate: common.rate,
            channels: pcm::deinterleave(used, common.channels, layout),
        },
        AudioInfo {
            format: FileFormat::Aiff,
            bits: common.bits,
            float: matches!(layout, Layout::Float32 { .. } | Layout::Float64 { .. }),
            truncated: frames < common.frames as usize,
        },
    ))
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

pub fn encode(audio: &AudioData, sample: SampleFormat) -> Result<Vec<u8>, MediaError> {
    let channels = audio.channels.len();
    let frames = audio.frames();
    let bytes = usize::from(sample.bits() / 8);
    frames
        .checked_mul(channels * bytes)
        .filter(|&n| n < (u32::MAX - 1024) as usize)
        .ok_or(MediaError::TooLarge)?;

    let mut common = Vec::new();
    common.extend_from_slice(&(channels as u16).to_be_bytes());
    common.extend_from_slice(&(frames as u32).to_be_bytes());
    common.extend_from_slice(&sample.bits().to_be_bytes());
    common.extend_from_slice(&write_extended(audio.sample_rate));
    if sample.is_float() {
        common.extend_from_slice(b"fl32");
        common.extend_from_slice(&[0, 0]);
    }

    let mut sound = vec![0; 8];
    let mut dither = Dither::default();
    for i in 0..frames {
        for channel in &audio.channels {
            let x = channel.get(i).copied().unwrap_or(0.0);
            if sample.is_float() {
                sound.extend_from_slice(&x.to_be_bytes());
            } else {
                let v = dither.quantise(x, sample.bits()).to_be_bytes();
                sound.extend_from_slice(v.get(4 - bytes..).unwrap_or(&v));
            }
        }
    }

    let mut body = Vec::with_capacity(sound.len() + 64);
    if sample.is_float() {
        body.extend_from_slice(b"AIFC");
        chunk(&mut body, b"FVER", &0xA280_5140u32.to_be_bytes());
    } else {
        body.extend_from_slice(b"AIFF");
    }
    chunk(&mut body, b"COMM", &common);
    chunk(&mut body, b"SSND", &sound);
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extended_rates_round_trip() {
        for rate in [1, 8_000, 44_100, 48_000, 96_000, 192_000, 384_000] {
            assert_eq!(read_extended(write_extended(rate)), f64::from(rate));
        }
        // The bytes every AIFF of 44.1 kHz carries.
        assert_eq!(write_extended(44_100)[..4], [0x40, 0x0E, 0xAC, 0x44]);
    }
}
