// SPDX-License-Identifier: MIT OR Apache-2.0
//! Standard MIDI Files (formats 0 and 1): notes, tempo and time signature.

use crate::MediaError;
use crate::bytes::Cursor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Note {
    /// Start in file ticks.
    pub start: u64,
    pub length: u64,
    pub channel: u8,
    pub pitch: u8,
    pub velocity: u8,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Track {
    pub name: String,
    pub notes: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiFile {
    pub ticks_per_quarter: u16,
    pub tracks: Vec<Track>,
    /// `(tick, microseconds per quarter)`.
    pub tempos: Vec<(u64, u32)>,
    /// Numerator and denominator of the first time signature.
    pub signature: (u8, u8),
}

/// Most notes read from one file.
const MAX_NOTES: usize = 1 << 20;
const MAX_TICK: u64 = 1 << 40;

fn corrupt(what: &str) -> MediaError {
    MediaError::format(format!("MIDI: {what}"))
}

fn variable(c: &mut Cursor) -> Result<u32, MediaError> {
    let mut value = 0u32;
    for _ in 0..4 {
        let byte = c.u8()?;
        value = (value << 7) | u32::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(corrupt("a length longer than four bytes"))
}

fn read_track(body: &[u8], file: &mut MidiFile, total: &mut usize) -> Result<(), MediaError> {
    let mut c = Cursor::new(body);
    let mut track = Track::default();
    let mut time = 0u64;
    let mut status = 0u8;
    // Notes waiting for their release, per channel and pitch.
    let mut open: Vec<Vec<usize>> = vec![Vec::new(); 16 * 128];
    while c.remaining() > 0 {
        time = time
            .saturating_add(u64::from(variable(&mut c)?))
            .min(MAX_TICK);
        let mut byte = c.u8()?;
        let first_data;
        if byte & 0x80 == 0 {
            if status == 0 {
                return Err(corrupt("data before any status"));
            }
            first_data = Some(byte);
            byte = status;
        } else {
            first_data = None;
        }
        match byte {
            0xFF => {
                let kind = c.u8()?;
                let len = variable(&mut c)? as usize;
                let data = c.take(len)?;
                status = 0;
                match (kind, data) {
                    (0x2F, _) => break,
                    (0x03, name) if track.name.is_empty() => {
                        track.name = String::from_utf8_lossy(name).chars().take(256).collect();
                    }
                    (0x51, &[a, b, d]) if file.tempos.len() < 100_000 => {
                        let us = u32::from_be_bytes([0, a, b, d]);
                        if us > 0 {
                            file.tempos.push((time, us));
                        }
                    }
                    (0x58, &[num, den, ..]) if time == 0 && num > 0 && den < 7 => {
                        file.signature = (num, 1 << den);
                    }
                    _ => {}
                }
            }
            0xF0 | 0xF7 => {
                let len = variable(&mut c)? as usize;
                c.take(len)?;
                status = 0;
            }
            0x80..=0xEF => {
                status = byte;
                let kind = byte & 0xF0;
                let channel = byte & 0x0F;
                let a = match first_data {
                    Some(d) => d,
                    None => c.u8()?,
                };
                let b = if matches!(kind, 0xC0 | 0xD0) {
                    0
                } else {
                    c.u8()?
                };
                if a > 127 || b > 127 {
                    return Err(corrupt("data byte out of range"));
                }
                let key = usize::from(channel) * 128 + usize::from(a);
                if kind == 0x90 && b > 0 {
                    *total += 1;
                    if *total > MAX_NOTES {
                        return Err(MediaError::TooLarge);
                    }
                    if let Some(stack) = open.get_mut(key) {
                        stack.push(track.notes.len());
                    }
                    track.notes.push(Note {
                        start: time,
                        length: 0,
                        channel,
                        pitch: a,
                        velocity: b,
                    });
                } else if (kind == 0x80 || kind == 0x90)
                    && let Some(index) = open.get_mut(key).and_then(Vec::pop)
                    && let Some(note) = track.notes.get_mut(index)
                {
                    note.length = time - note.start;
                }
            }
            _ => return Err(corrupt("a system message inside a track")),
        }
    }
    // Notes never released last until the end of the track.
    for stack in open {
        for index in stack {
            if let Some(note) = track.notes.get_mut(index) {
                note.length = time - note.start;
            }
        }
    }
    file.tracks.push(track);
    Ok(())
}

pub fn decode(data: &[u8]) -> Result<MidiFile, MediaError> {
    let mut c = Cursor::new(data);
    if &c.array::<4>()? != b"MThd" {
        return Err(corrupt("no header"));
    }
    let size = c.u32_be()? as usize;
    let mut header = Cursor::new(c.take(size)?);
    let format = header.u16_be()?;
    let _declared = header.u16_be()?;
    let division = header.u16_be()?;
    if format > 1 {
        return Err(MediaError::unsupported(
            "MIDI files of independent sequences",
        ));
    }
    if division & 0x8000 != 0 || division == 0 {
        return Err(MediaError::unsupported("SMPTE-timed MIDI files"));
    }
    let mut file = MidiFile {
        ticks_per_quarter: division,
        tracks: Vec::new(),
        tempos: Vec::new(),
        signature: (4, 4),
    };
    let mut total = 0;
    while c.remaining() >= 8 && file.tracks.len() < 1_024 {
        let id: [u8; 4] = c.array()?;
        let size = c.u32_be()? as usize;
        let body = c.take(size)?;
        if &id == b"MTrk" {
            read_track(body, &mut file, &mut total)?;
        }
    }
    file.tempos.sort_by_key(|t| t.0);
    Ok(file)
}

fn put_variable(out: &mut Vec<u8>, value: u64) {
    let value = value.min(0x0FFF_FFFF) as u32;
    let mut started = false;
    for shift in [21, 14, 7] {
        let part = (value >> shift) & 0x7F;
        if part != 0 || started {
            out.push(0x80 | part as u8);
            started = true;
        }
    }
    out.push((value & 0x7F) as u8);
}

fn put_track(out: &mut Vec<u8>, mut events: Vec<(u64, u8, Vec<u8>)>) {
    // At the same instant releases come before new notes.
    events.sort_by_key(|e| (e.0, e.1));
    let mut body = Vec::new();
    let mut time = 0;
    for (at, _, bytes) in events {
        put_variable(&mut body, at - time);
        time = at;
        body.extend_from_slice(&bytes);
    }
    body.extend_from_slice(&[0, 0xFF, 0x2F, 0]);
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(&body);
}

/// Write a format 1 file: one track for tempo and signature, then one per track.
pub fn encode(file: &MidiFile) -> Vec<u8> {
    let count = file.tracks.len().min(1_023);
    let mut out = Vec::new();
    out.extend_from_slice(b"MThd");
    out.extend_from_slice(&6u32.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&(count as u16 + 1).to_be_bytes());
    out.extend_from_slice(&file.ticks_per_quarter.max(1).to_be_bytes());

    let mut meta: Vec<(u64, u8, Vec<u8>)> = Vec::new();
    let denominator = file.signature.1.max(1).trailing_zeros() as u8;
    meta.push((
        0,
        0,
        vec![0xFF, 0x58, 4, file.signature.0, denominator, 24, 8],
    ));
    for &(at, us) in &file.tempos {
        let [_, a, b, c] = us.min(0x00FF_FFFF).to_be_bytes();
        meta.push((at, 1, vec![0xFF, 0x51, 3, a, b, c]));
    }
    put_track(&mut out, meta);

    for track in file.tracks.iter().take(count) {
        let mut events = Vec::new();
        if !track.name.is_empty() {
            let name = track.name.as_bytes();
            let mut bytes = vec![0xFF, 0x03];
            put_variable(&mut bytes, name.len() as u64);
            bytes.extend_from_slice(name);
            events.push((0, 0, bytes));
        }
        for note in &track.notes {
            let channel = note.channel & 0x0F;
            let pitch = note.pitch.min(127);
            events.push((
                note.start,
                2,
                vec![0x90 | channel, pitch, note.velocity.clamp(1, 127)],
            ));
            events.push((
                note.start.saturating_add(note.length.max(1)),
                1,
                vec![0x80 | channel, pitch, 0],
            ));
        }
        put_track(&mut out, events);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> MidiFile {
        let note = |start, pitch| Note {
            start,
            length: 480,
            channel: 0,
            pitch,
            velocity: 100,
        };
        MidiFile {
            ticks_per_quarter: 480,
            tracks: vec![Track {
                name: "Lead".into(),
                notes: vec![note(0, 60), note(480, 60), note(100_000, 72)],
            }],
            tempos: vec![(0, 500_000), (960, 400_000)],
            signature: (3, 8),
        }
    }

    #[test]
    fn a_file_round_trips() {
        let file = sample();
        let mut back = decode(&encode(&file)).unwrap();
        // The tempo track comes back as an empty first track.
        assert!(back.tracks.remove(0).notes.is_empty());
        assert_eq!(back, file);
    }

    #[test]
    fn damage_never_panics() {
        let good = encode(&sample());
        for cut in 0..good.len() {
            let _ = decode(&good[..cut]);
        }
        for at in 0..good.len() {
            for bit in 0..8 {
                let mut bad = good.clone();
                bad[at] ^= 1 << bit;
                let _ = decode(&bad);
            }
        }
    }
}
