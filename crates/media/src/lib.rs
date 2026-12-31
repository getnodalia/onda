// SPDX-License-Identifier: MIT OR Apache-2.0
//! Onda's own readers and writers for audio and MIDI files: WAV (including RF64/BWF), AIFF/AIFC,
//! FLAC and Standard MIDI Files.
//!
//! Every file is untrusted: sizes are checked before anything is allocated, and a damaged file
//! gives an error instead of a crash.
#![forbid(unsafe_code)]

mod aiff;
mod bytes;
mod flac;
pub mod midi;
mod pcm;
mod wav;

pub use wav::Writer as WavWriter;

use std::fmt;
use std::path::Path;

/// Most channels a file may have.
pub const MAX_CHANNELS: usize = 64;
/// Most samples, across all channels, decoded from one file (1 GiB as `f32`).
pub const MAX_SAMPLES: usize = 1 << 28;
/// Largest file read.
pub const MAX_FILE_BYTES: u64 = 2 << 30;

/// Decoded audio: one buffer per channel, all the same length.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioData {
    pub sample_rate: u32,
    pub channels: Vec<Vec<f32>>,
}

impl AudioData {
    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    pub fn seconds(&self) -> f64 {
        self.frames() as f64 / f64::from(self.sample_rate.max(1))
    }

    /// One channel, or the last one for an index past the end (so mono plays on both sides).
    pub fn channel(&self, index: usize) -> &[f32] {
        self.channels
            .get(index)
            .or_else(|| self.channels.last())
            .map_or(&[], Vec::as_slice)
    }

    /// Whether the buffers agree with each other and fit the limits.
    fn check(&self) -> Result<(), MediaError> {
        let frames = self.frames();
        if self.channels.is_empty() || self.channels.len() > MAX_CHANNELS {
            return Err(MediaError::format(
                "between 1 and 64 channels are supported",
            ));
        }
        if self.channels.iter().any(|c| c.len() != frames) {
            return Err(MediaError::format("channels have different lengths"));
        }
        if self.sample_rate == 0 {
            return Err(MediaError::format("the sample rate is zero"));
        }
        check_size(self.channels.len(), frames as u64)
    }
}

pub(crate) fn check_size(channels: usize, frames: u64) -> Result<(), MediaError> {
    if frames.saturating_mul(channels.max(1) as u64) > MAX_SAMPLES as u64 {
        Err(MediaError::TooLarge)
    } else {
        Ok(())
    }
}

#[derive(Debug)]
pub enum MediaError {
    Io(std::io::Error),
    /// The file is damaged or is not what it claims to be.
    Format(String),
    /// A valid file of a kind Onda does not read.
    Unsupported(String),
    TooLarge,
}

impl MediaError {
    pub(crate) fn format(message: impl Into<String>) -> Self {
        Self::Format(message.into())
    }

    pub(crate) fn unsupported(message: impl Into<String>) -> Self {
        Self::Unsupported(message.into())
    }
}

impl fmt::Display for MediaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Format(m) => write!(f, "damaged file: {m}"),
            Self::Unsupported(m) => write!(f, "unsupported: {m}"),
            Self::TooLarge => write!(f, "the audio is too large"),
        }
    }
}

impl std::error::Error for MediaError {}

impl From<std::io::Error> for MediaError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileFormat {
    Wav,
    Aiff,
    Flac,
}

impl FileFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Wav => "wav",
            Self::Aiff => "aiff",
            Self::Flac => "flac",
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "wav" | "wave" | "bwf" | "rf64" => Some(Self::Wav),
            "aif" | "aiff" | "aifc" => Some(Self::Aiff),
            "flac" => Some(Self::Flac),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    Int16,
    Int24,
    Int32,
    Float32,
}

impl SampleFormat {
    pub fn bits(self) -> u16 {
        match self {
            Self::Int16 => 16,
            Self::Int24 => 24,
            Self::Int32 | Self::Float32 => 32,
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self, Self::Float32)
    }
}

/// What a file said about itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioInfo {
    pub format: FileFormat,
    pub bits: u16,
    pub float: bool,
    /// The file ended before its header said it would; what was there was kept.
    pub truncated: bool,
}

/// Read a whole WAV, AIFF or FLAC file from its bytes, recognised by content.
pub fn decode(data: &[u8]) -> Result<(AudioData, AudioInfo), MediaError> {
    let (audio, info) = match data.get(..4) {
        Some(b"RIFF" | b"RF64" | b"BW64") => wav::decode(data)?,
        Some(b"FORM") => aiff::decode(data)?,
        Some(b"fLaC") => flac::decode(data)?,
        _ if data.starts_with(b"ID3") => flac::decode(data)?,
        _ => return Err(MediaError::unsupported("not a WAV, AIFF or FLAC file")),
    };
    audio.check()?;
    Ok((audio, info))
}

pub fn read_file(path: &Path) -> Result<(AudioData, AudioInfo), MediaError> {
    let size = std::fs::metadata(path)?.len();
    if size > MAX_FILE_BYTES {
        return Err(MediaError::TooLarge);
    }
    decode(&std::fs::read(path)?)
}

/// Encode audio. Integer output is dithered; the same input always gives the same bytes.
pub fn encode(
    audio: &AudioData,
    format: FileFormat,
    sample: SampleFormat,
) -> Result<Vec<u8>, MediaError> {
    audio.check()?;
    match format {
        FileFormat::Wav => wav::encode(audio, sample, None),
        FileFormat::Aiff => aiff::encode(audio, sample),
        FileFormat::Flac => flac::encode(audio, sample),
    }
}

/// Encode a WAV whose channel mask says which speakers the channels are for (0: unspecified).
pub fn encode_wav(
    audio: &AudioData,
    sample: SampleFormat,
    mask: u32,
) -> Result<Vec<u8>, MediaError> {
    audio.check()?;
    wav::encode(audio, sample, Some(mask))
}

/// Encode and write a file, replacing it only once the new one is complete on disk.
pub fn write_file(
    path: &Path,
    audio: &AudioData,
    format: FileFormat,
    sample: SampleFormat,
) -> Result<(), MediaError> {
    let data = encode(audio, format, sample)?;
    write_atomic(path, &data)?;
    Ok(())
}

/// Write beside the target and rename over it, so a full disk or a crash leaves the old file.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| std::io::Error::other("the path has no file name"))?;
    let temporary = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&temporary)?;
        file.write_all(data)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        // Best effort: the error that matters is the first one.
        let _ = std::fs::remove_file(&temporary);
    }
    result
}
