// SPDX-License-Identifier: MIT OR Apache-2.0
//! The sound card. `cpal` talks to the operating system; everything that makes sound is Onda's.
//!
//! This is the only crate that knows a device exists, so another backend replaces this file.
#![forbid(unsafe_code)]

mod ring;
mod take;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample, SupportedStreamConfig};
use onda_engine::Processor;

pub use ring::Ring;
pub use take::{TakeFile, leftover_takes};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IoError(pub String);

impl fmt::Display for IoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for IoError {}

impl From<cpal::Error> for IoError {
    fn from(e: cpal::Error) -> Self {
        Self(e.to_string())
    }
}

/// Frames handled at a time inside a device callback.
const BLOCK: usize = 512;

/// A playing output stream. Dropping it stops the sound.
pub struct Output {
    _stream: cpal::Stream,
    pub device: String,
    pub channels: u16,
    failed: Arc<AtomicBool>,
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Output")
            .field("device", &self.device)
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

fn name(device: &cpal::Device) -> String {
    device
        .description()
        .map_or_else(|_| "audio device".into(), |d| d.name().to_owned())
}

/// Most channels Onda plays at once.
const CHANNELS: usize = 16;

/// The device's configuration at `rate` with at least `wanted` channels when it has one,
/// preferring floating point.
fn pick(
    ranges: impl Iterator<Item = cpal::SupportedStreamConfigRange>,
    default: &SupportedStreamConfig,
    rate: u32,
    wanted: u16,
) -> Result<SupportedStreamConfig, IoError> {
    if default.sample_rate() == rate && default.channels() >= wanted {
        return Ok(*default);
    }
    let best = wanted.max(default.channels());
    ranges
        .filter_map(|r| r.try_with_sample_rate(rate))
        .min_by_key(|c| {
            (
                c.channels() < wanted,
                c.sample_format() != cpal::SampleFormat::F32,
                c.channels().abs_diff(best),
            )
        })
        .or_else(|| (default.sample_rate() == rate).then_some(*default))
        .ok_or_else(|| IoError(format!("the audio device cannot run at {rate} Hz")))
}

/// Which of Onda's channels the device's channel `i` plays. Onda keeps the WAVE order (front,
/// centre, LFE, rears, sides); ALSA puts the rears before the centre and LFE.
fn source(i: usize, format: usize, alsa: bool) -> usize {
    match (alsa && format >= 6, i) {
        (true, 2 | 3) => i + 2,
        (true, 4 | 5) => i - 2,
        _ => i,
    }
}

impl Output {
    /// Play what `processor` makes on the default output, at the project's `rate`. Ask for
    /// `wanted` channels; a device with fewer than the project's format plays its stereo fold-down.
    pub fn start(processor: Processor, rate: u32, wanted: u16) -> Result<Self, IoError> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| IoError("there is no audio output device".into()))?;
        let default = device.default_output_config()?;
        let config = pick(device.supported_output_configs()?, &default, rate, wanted)?;
        let failed = Arc::new(AtomicBool::new(false));
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => output::<f32>(&device, config, processor, &failed),
            cpal::SampleFormat::I16 => output::<i16>(&device, config, processor, &failed),
            cpal::SampleFormat::I32 => output::<i32>(&device, config, processor, &failed),
            cpal::SampleFormat::U16 => output::<u16>(&device, config, processor, &failed),
            other => Err(IoError(format!("unsupported device sample format {other}"))),
        }?;
        stream.play()?;
        Ok(Self {
            _stream: stream,
            device: name(&device),
            channels: config.channels(),
            failed,
        })
    }

    /// Whether the device has reported that it stopped.
    pub fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

fn output<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: SupportedStreamConfig,
    mut processor: Processor,
    failed: &Arc<AtomicBool>,
) -> Result<cpal::Stream, IoError> {
    let channels = usize::from(config.channels()).max(1);
    let mut planes = Box::new([[0.0f32; BLOCK]; CHANNELS]);
    let alsa = cfg!(any(target_os = "linux", target_os = "freebsd"));
    let failed = failed.clone();
    Ok(device.build_output_stream(
        config.config(),
        move |data: &mut [T], _| {
            for block in data.chunks_mut(BLOCK * channels) {
                let frames = block.len() / channels;
                let format = processor.layout().channels();
                let mut out = planes
                    .each_mut()
                    .map(|p| p.get_mut(..frames).unwrap_or_default());
                if format > 2 && channels >= format {
                    let Some(out) = out.get_mut(..format) else {
                        return;
                    };
                    processor.process_channels(out);
                    for (n, frame) in block.chunks_mut(channels).enumerate() {
                        for (i, sample) in frame.iter_mut().enumerate() {
                            let from = out.get(source(i, format, alsa));
                            *sample =
                                T::from_sample(from.and_then(|c| c.get(n)).map_or(0.0, |x| *x));
                        }
                    }
                } else {
                    let [l, r, ..] = &mut out;
                    processor.process(l, r);
                    for ((frame, l), r) in block.chunks_mut(channels).zip(l.iter()).zip(r.iter()) {
                        if let [only] = frame {
                            *only = T::from_sample((l + r) * 0.5);
                            continue;
                        }
                        for (i, sample) in frame.iter_mut().enumerate() {
                            *sample = T::from_sample(match i {
                                0 => *l,
                                1 => *r,
                                _ => 0.0,
                            });
                        }
                    }
                }
            }
        },
        move |_| failed.store(true, Ordering::Relaxed),
        None,
    )?)
}

/// A recording from the default input, written to its file while it happens. Call
/// [`Recorder::finish`] to stop.
pub struct Recorder {
    // Dropped first, so that nothing arrives once the file is being closed.
    stream: cpal::Stream,
    file: TakeFile,
    ring: Arc<Ring>,
    pub device: String,
}

impl fmt::Debug for Recorder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Recorder")
            .field("device", &self.device)
            .field("frames", &self.frames())
            .finish_non_exhaustive()
    }
}

impl Recorder {
    /// Record at the project's `rate` into `path`, which must not exist. Mono and stereo inputs
    /// keep their channels; a device with more gives its first two.
    pub fn start(rate: u32, path: &Path) -> Result<Self, IoError> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or_else(|| IoError("there is no audio input device".into()))?;
        let default = device.default_input_config()?;
        let config = pick(device.supported_input_configs()?, &default, rate, 1)?;
        let channels = usize::from(config.channels()).clamp(1, 2);
        // Ten seconds, so a slow disk loses nothing.
        let ring = Arc::new(Ring::new(rate as usize * channels * 10));
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => input::<f32>(&device, config, ring.clone()),
            cpal::SampleFormat::I16 => input::<i16>(&device, config, ring.clone()),
            cpal::SampleFormat::I32 => input::<i32>(&device, config, ring.clone()),
            cpal::SampleFormat::U16 => input::<u16>(&device, config, ring.clone()),
            other => Err(IoError(format!("unsupported device sample format {other}"))),
        }?;
        let file = TakeFile::start(path, ring.clone(), rate, channels)?;
        stream.play()?;
        Ok(Self {
            stream,
            file,
            ring,
            device: name(&device),
        })
    }

    /// Frames recorded so far.
    pub fn frames(&self) -> u64 {
        self.file.frames()
    }

    /// Samples lost because nothing collected them in time.
    pub fn lost(&self) -> u64 {
        self.ring.lost()
    }

    /// Why nothing more is being written, if the take has stopped by itself.
    pub fn error(&self) -> Option<&str> {
        self.file.error()
    }

    /// Stop, and close the file. Returns it, with why it was cut short if it was.
    pub fn finish(self) -> (PathBuf, Option<String>) {
        let Self { stream, file, .. } = self;
        // Stop first so nothing arrives after the last collection; pausing may be unsupported.
        let _ = stream.pause();
        drop(stream);
        file.finish()
    }
}

fn input<T: SizedSample>(
    device: &cpal::Device,
    config: SupportedStreamConfig,
    ring: Arc<Ring>,
) -> Result<cpal::Stream, IoError>
where
    f32: FromSample<T>,
{
    let inputs = usize::from(config.channels()).max(1);
    let channels = inputs.min(2);
    Ok(device.build_input_stream(
        config.config(),
        move |data: &[T], _| {
            for frame in data.chunks_exact(inputs) {
                let mut out = [0.0f32; 2];
                for (o, x) in out.iter_mut().zip(frame) {
                    *o = <f32 as FromSample<T>>::from_sample_(*x);
                }
                if let Some(out) = out.get(..channels) {
                    ring.push_frame(out);
                }
            }
        },
        |_| {},
        None,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alsa_gets_the_rears_before_the_centre_and_the_lfe() {
        let order: Vec<usize> = (0..8).map(|i| source(i, 8, true)).collect();
        assert_eq!(order, [0, 1, 4, 5, 2, 3, 6, 7]);
        assert!((0..8).all(|i| source(i, 8, false) == i));
        assert!((0..2).all(|i| source(i, 2, true) == i));
    }
}
