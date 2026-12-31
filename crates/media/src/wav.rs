// SPDX-License-Identifier: MIT OR Apache-2.0
//! RIFF/WAVE, RF64 and BW64 (ITU-R BS.2088), and Broadcast Wave as a WAV with extra chunks.

use std::io::{Seek, SeekFrom, Write};

use crate::bytes::Cursor;
use crate::pcm::{self, Dither, Layout};
use crate::{
    AudioData, AudioInfo, FileFormat, MAX_CHANNELS, MAX_SAMPLES, MediaError, SampleFormat,
    check_size,
};

const PCM: u16 = 1;
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;
/// The tail shared by the standard sub-format identifiers.
const GUID_TAIL: [u8; 14] = [
    0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
];

struct Format {
    tag: u16,
    channels: usize,
    rate: u32,
    bits: u16,
}

impl Format {
    fn read(chunk: &[u8]) -> Result<Self, MediaError> {
        let mut c = Cursor::new(chunk);
        let mut tag = c.u16_le()?;
        let channels = usize::from(c.u16_le()?);
        let rate = c.u32_le()?;
        let _bytes_per_second = c.u32_le()?;
        let _block_align = c.u16_le()?;
        let bits = c.u16_le()?;
        if tag == EXTENSIBLE {
            let _size = c.u16_le()?;
            let _valid_bits = c.u16_le()?;
            let _mask = c.u32_le()?;
            tag = c.u16_le()?;
        }
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(MediaError::format(format!("{channels} channels")));
        }
        if rate == 0 {
            return Err(MediaError::format("the sample rate is zero"));
        }
        Ok(Self {
            tag,
            channels,
            rate,
            bits,
        })
    }

    fn layout(&self) -> Result<Layout, MediaError> {
        match (self.tag, self.bits) {
            (PCM, 8) => Ok(Layout::Uint8),
            (PCM, 16 | 24 | 32) => Ok(Layout::Int {
                bytes: usize::from(self.bits / 8),
                big: false,
            }),
            (FLOAT, 32) => Ok(Layout::Float32 { big: false }),
            (FLOAT, 64) => Ok(Layout::Float64 { big: false }),
            (tag, bits) => Err(MediaError::unsupported(format!(
                "WAV encoding {tag} with {bits} bits"
            ))),
        }
    }
}

pub fn decode(data: &[u8]) -> Result<(AudioData, AudioInfo), MediaError> {
    let mut c = Cursor::new(data);
    let riff: [u8; 4] = c.array()?;
    let _size = c.u32_le()?;
    if &c.array::<4>()? != b"WAVE" {
        return Err(MediaError::format("a RIFF file that is not WAVE"));
    }
    let large = &riff != b"RIFF";
    let mut format = None;
    let mut data_size_64 = None;
    let mut samples = None;
    let mut truncated = false;
    // Every chunk moves the cursor forward, so this ends.
    while c.remaining() >= 8 {
        let id: [u8; 4] = c.array()?;
        let mut size = u64::from(c.u32_le()?);
        if &id == b"data" && large && size == u64::from(u32::MAX) {
            size = data_size_64.ok_or_else(|| MediaError::format("RF64 without a ds64 chunk"))?;
        }
        let want = usize::try_from(size).unwrap_or(usize::MAX);
        let body = c.take_up_to(want);
        match &id {
            b"ds64" => {
                let mut d = Cursor::new(body);
                let _riff_size = d.u64_le()?;
                data_size_64 = Some(d.u64_le()?);
            }
            b"fmt " => format = Some(Format::read(body)?),
            b"data" => {
                truncated = body.len() < want;
                samples = Some(body);
            }
            _ => {}
        }
        // Chunks are padded to even sizes.
        c.skip(want & 1);
    }
    let format = format.ok_or_else(|| MediaError::format("no format chunk"))?;
    let samples = samples.ok_or_else(|| MediaError::format("no data chunk"))?;
    let layout = format.layout()?;
    let frames = samples.len() / (layout.bytes() * format.channels);
    check_size(format.channels, frames as u64)?;
    Ok((
        AudioData {
            sample_rate: format.rate,
            channels: pcm::deinterleave(samples, format.channels, layout),
        },
        AudioInfo {
            format: FileFormat::Wav,
            bits: format.bits,
            float: format.tag == FLOAT,
            truncated,
        },
    ))
}

/// A 32-bit float WAV written as the sound arrives. The sizes in its header are kept current, so
/// what has been written stays readable even if nothing ever finishes it.
#[derive(Debug)]
pub struct Writer<W> {
    out: W,
    channels: usize,
    header: usize,
    samples: usize,
    bytes: Vec<u8>,
}

impl<W: Write + Seek> Writer<W> {
    /// Write the header of an empty file to `out`, which must be empty.
    pub fn new(mut out: W, rate: u32, channels: usize) -> Result<Self, MediaError> {
        if channels == 0 || channels > MAX_CHANNELS || rate == 0 {
            return Err(MediaError::format(format!(
                "{channels} channels at {rate} Hz"
            )));
        }
        let empty = AudioData {
            sample_rate: rate,
            channels: vec![Vec::new(); channels],
        };
        let header = encode(&empty, SampleFormat::Float32, None)?;
        out.write_all(&header)?;
        Ok(Self {
            out,
            channels,
            header: header.len(),
            samples: 0,
            bytes: Vec::new(),
        })
    }

    pub fn frames(&self) -> u64 {
        (self.samples / self.channels) as u64
    }

    /// Append interleaved samples. A trailing part of a frame is left out. Fails once the file
    /// would be larger than Onda reads back, with everything up to then still in it.
    pub fn push(&mut self, samples: &[f32]) -> Result<(), MediaError> {
        let whole = samples.len() - samples.len() % self.channels;
        let room = MAX_SAMPLES - MAX_SAMPLES % self.channels - self.samples;
        self.bytes.clear();
        for x in samples.iter().take(whole.min(room)) {
            self.bytes.extend_from_slice(&x.to_le_bytes());
        }
        if !self.bytes.is_empty() {
            self.out.write_all(&self.bytes)?;
            self.samples += self.bytes.len() / 4;
            self.sizes()?;
        }
        if whole > room {
            return Err(MediaError::TooLarge);
        }
        Ok(())
    }

    /// Bring the three lengths in the header up to date and go back to the end.
    fn sizes(&mut self) -> Result<(), MediaError> {
        let data = self.samples * 4;
        let end = self.header + data;
        for (at, value) in [
            (4, end - 8),
            (self.header - 12, self.samples / self.channels),
            (self.header - 4, data),
        ] {
            let value = u32::try_from(value).map_err(|_| MediaError::TooLarge)?;
            self.out.seek(SeekFrom::Start(at as u64))?;
            self.out.write_all(&value.to_le_bytes())?;
        }
        self.out.seek(SeekFrom::Start(end as u64))?;
        Ok(())
    }
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

/// Encode as WAV. `mask` says which speakers the channels are for; without it one is chosen from
/// the channel count.
pub fn encode(
    audio: &AudioData,
    sample: SampleFormat,
    mask: Option<u32>,
) -> Result<Vec<u8>, MediaError> {
    let channels = audio.channels.len();
    let frames = audio.frames();
    let bytes = usize::from(sample.bits() / 8);
    let data_len = frames
        .checked_mul(channels * bytes)
        .filter(|&n| n < (u32::MAX - 1024) as usize)
        .ok_or(MediaError::TooLarge)?;

    let tag = if sample.is_float() { FLOAT } else { PCM };
    let extensible = channels > 2 || (!sample.is_float() && sample.bits() > 16);
    let mut fmt = Vec::with_capacity(40);
    fmt.extend_from_slice(&(if extensible { EXTENSIBLE } else { tag }).to_le_bytes());
    fmt.extend_from_slice(&(channels as u16).to_le_bytes());
    fmt.extend_from_slice(&audio.sample_rate.to_le_bytes());
    let per_second = u64::from(audio.sample_rate) * (channels * bytes) as u64;
    fmt.extend_from_slice(&u32::try_from(per_second).unwrap_or(u32::MAX).to_le_bytes());
    fmt.extend_from_slice(&((channels * bytes) as u16).to_le_bytes());
    fmt.extend_from_slice(&sample.bits().to_le_bytes());
    if extensible {
        fmt.extend_from_slice(&22u16.to_le_bytes());
        fmt.extend_from_slice(&sample.bits().to_le_bytes());
        let mask = mask.unwrap_or(match channels {
            1 => 0x4,
            2 => 0x3,
            6 => 0x3F,
            _ => 0,
        });
        fmt.extend_from_slice(&mask.to_le_bytes());
        fmt.extend_from_slice(&tag.to_le_bytes());
        fmt.extend_from_slice(&GUID_TAIL);
    }

    let mut data = Vec::with_capacity(data_len);
    let mut dither = Dither::default();
    for i in 0..frames {
        for channel in &audio.channels {
            let x = channel.get(i).copied().unwrap_or(0.0);
            if sample.is_float() {
                data.extend_from_slice(&x.to_le_bytes());
            } else {
                let v = dither.quantise(x, sample.bits()).to_le_bytes();
                data.extend_from_slice(v.get(..bytes).unwrap_or(&v));
            }
        }
    }

    let mut body = Vec::with_capacity(data.len() + 128);
    body.extend_from_slice(b"WAVE");
    chunk(&mut body, b"fmt ", &fmt);
    if tag == FLOAT {
        chunk(&mut body, b"fact", &(frames as u32).to_le_bytes());
    }
    chunk(&mut body, b"data", &data);
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}
