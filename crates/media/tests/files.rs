// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every format written and read back, and every way of damaging a file answered with an error
//! instead of a crash.

// Helpers outside `#[test]` functions may unwrap too: a failing test should fail loudly.
#![allow(clippy::unwrap_used)]

use onda_media::{AudioData, FileFormat, SampleFormat, WavWriter, decode, encode};

fn tone(channels: usize, frames: usize) -> AudioData {
    AudioData {
        sample_rate: 48_000,
        channels: (0..channels)
            .map(|c| {
                (0..frames)
                    .map(|i| (i as f32 * 0.01 * (c + 1) as f32).sin() * 0.7)
                    .collect()
            })
            .collect(),
    }
}

const FORMATS: [FileFormat; 3] = [FileFormat::Wav, FileFormat::Aiff, FileFormat::Flac];
const SAMPLES: [SampleFormat; 4] = [
    SampleFormat::Int16,
    SampleFormat::Int24,
    SampleFormat::Int32,
    SampleFormat::Float32,
];

#[test]
fn every_format_round_trips_within_its_resolution() {
    for format in FORMATS {
        for sample in SAMPLES {
            for channels in [1, 2, 6] {
                let audio = tone(channels, 5_001);
                let Ok(bytes) = encode(&audio, format, sample) else {
                    assert!(format == FileFormat::Flac && sample.bits() == 32);
                    continue;
                };
                let (back, info) = decode(&bytes).unwrap();
                assert_eq!(info.format, format);
                assert_eq!(info.float, sample.is_float());
                assert_eq!(back.sample_rate, 48_000);
                assert_eq!(back.channels.len(), channels);
                assert_eq!(back.frames(), 5_001);
                let tolerance = match sample {
                    SampleFormat::Int16 => 2.0 / 32_768.0,
                    SampleFormat::Int24 => 2.0 / 8_388_608.0,
                    _ => 1e-7,
                };
                for (a, b) in audio.channels.iter().zip(&back.channels) {
                    for (x, y) in a.iter().zip(b) {
                        assert!((x - y).abs() <= tolerance, "{format:?} {sample:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn damaged_files_give_errors_not_crashes() {
    let audio = tone(2, 300);
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    for format in FORMATS {
        let good = encode(&audio, format, SampleFormat::Int16).unwrap();
        for cut in 0..good.len().min(600) {
            let _ = decode(&good[..cut]);
        }
        for _ in 0..3_000 {
            let mut bad = good.clone();
            for _ in 0..4 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                // Headers are where sizes live.
                let at = (seed as usize) % bad.len().min(96);
                bad[at] = (seed >> 24) as u8;
            }
            if let Ok((out, _)) = decode(&bad) {
                assert!(out.channels.iter().all(|c| c.len() == out.frames()));
            }
        }
    }
}

#[test]
fn an_impossible_size_is_refused_before_allocating() {
    let mut bytes = encode(&tone(1, 4), FileFormat::Flac, SampleFormat::Int16).unwrap();
    // The 36-bit total sample count in the stream information.
    bytes[21] |= 0x0F;
    bytes[22..26].fill(0xFF);
    assert!(decode(&bytes).is_err());
}

#[test]
fn a_wav_being_written_is_readable_at_every_point() {
    use std::io::Cursor;

    let mut file = Cursor::new(Vec::new());
    let mut writer = WavWriter::new(&mut file, 48_000, 2).unwrap();
    writer.push(&[0.25, -0.25, 0.5, -0.5]).unwrap();
    writer.push(&[0.75, -0.75]).unwrap();
    // A trailing half frame is not written.
    writer.push(&[1.0]).unwrap();
    assert_eq!(writer.frames(), 3);
    // Nothing finishes the file, as when the program dies mid-take.
    let (audio, info) = decode(file.get_ref()).unwrap();
    assert!(!info.truncated);
    assert_eq!(audio.sample_rate, 48_000);
    assert_eq!(
        audio.channels,
        [vec![0.25, 0.5, 0.75], vec![-0.25, -0.5, -0.75]]
    );
}

#[test]
fn a_wav_writer_refuses_channel_counts_it_cannot_describe() {
    let mut file = std::io::Cursor::new(Vec::new());
    assert!(WavWriter::new(&mut file, 48_000, 0).is_err());
    assert!(WavWriter::new(&mut file, 0, 2).is_err());
}
