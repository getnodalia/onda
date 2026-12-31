// SPDX-License-Identifier: MIT OR Apache-2.0
//! What the application and the plug-in host say to each other while a plug-in is running: frames
//! of a length, a kind and a body, over a connection on this computer only.
//!
//! Both ends treat the other as untrusted: the host runs third-party code.

use std::io::{self, Read, Write};

/// The variable that carries the secret the host must present when it connects.
pub const TOKEN_VARIABLE: &str = "ONDA_PLUGIN_TOKEN";
pub const TOKEN_BYTES: usize = 16;
/// The most samples of one channel in a block.
pub const MAX_BLOCK: usize = 4096;
/// The most parameter values sent at once.
pub const MAX_EVENTS: usize = 8192;
/// The most parameters of one plug-in.
pub const MAX_PARAMS: usize = 8192;
const MAX_TEXT: usize = 4096;
const MAX_FRAME: usize = 1 << 20;

/// A parameter value taking effect `time` samples into a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub time: u32,
    pub id: u32,
    pub value: f64,
}

/// A key going down `time` samples into a block, or up when `velocity` is 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    pub time: u32,
    pub key: u8,
    pub velocity: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Range {
    pub id: u32,
    pub min: f64,
    pub max: f64,
    pub default: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Open a plug-in and make it ready for stereo blocks of at most `max_frames`.
    Load {
        file: String,
        id: String,
        sample_rate: f64,
        max_frames: u32,
        values: Vec<Change>,
    },
    Process {
        steady_time: u64,
        changes: Vec<Change>,
        notes: Vec<Note>,
        left: Vec<f32>,
        right: Vec<f32>,
    },
    /// Forget echoes and everything else that is still sounding.
    Reset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    Loaded { latency: u32, params: Vec<Range> },
    Audio { left: Vec<f32>, right: Vec<f32> },
    Done,
    Error(String),
}

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[derive(Default)]
struct Body(Vec<u8>);

impl Body {
    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn f64(&mut self, value: f64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn count(&mut self, n: usize, most: usize) -> io::Result<()> {
        if n > most {
            return Err(bad("too much to send"));
        }
        self.u32(n as u32);
        Ok(())
    }

    fn text(&mut self, text: &str) -> io::Result<()> {
        self.count(text.len(), MAX_TEXT)?;
        self.0.extend_from_slice(text.as_bytes());
        Ok(())
    }

    fn samples(&mut self, left: &[f32], right: &[f32]) -> io::Result<()> {
        if left.len() != right.len() {
            return Err(bad("the two sides differ in length"));
        }
        self.count(left.len(), MAX_BLOCK)?;
        for x in left.iter().chain(right) {
            self.0.extend_from_slice(&x.to_le_bytes());
        }
        Ok(())
    }

    fn changes(&mut self, changes: &[Change]) -> io::Result<()> {
        self.count(changes.len(), MAX_EVENTS)?;
        for c in changes {
            self.u32(c.time);
            self.u32(c.id);
            self.f64(c.value);
        }
        Ok(())
    }

    fn notes(&mut self, notes: &[Note]) -> io::Result<()> {
        self.count(notes.len(), MAX_EVENTS)?;
        for n in notes {
            self.u32(n.time);
            self.0.extend_from_slice(&[n.key, n.velocity]);
        }
        Ok(())
    }

    fn send(self, to: &mut impl Write, kind: u8) -> io::Result<()> {
        let mut frame = Vec::with_capacity(self.0.len() + 5);
        frame.extend_from_slice(&((self.0.len() + 1) as u32).to_le_bytes());
        frame.push(kind);
        frame.extend_from_slice(&self.0);
        // In one write, so a small frame is one packet.
        to.write_all(&frame)?;
        to.flush()
    }
}

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn bytes(&mut self, n: usize) -> io::Result<&[u8]> {
        let (head, tail) = self
            .0
            .split_at_checked(n)
            .ok_or_else(|| bad("a frame ended early"))?;
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        self.bytes(N)?
            .try_into()
            .map_err(|_| bad("a frame ended early"))
    }

    fn u32(&mut self) -> io::Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> io::Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    fn f64(&mut self) -> io::Result<f64> {
        self.array().map(f64::from_le_bytes)
    }

    fn count(&mut self, most: usize) -> io::Result<usize> {
        let n = self.u32()? as usize;
        if n > most {
            return Err(bad("a count is out of range"));
        }
        Ok(n)
    }

    fn text(&mut self) -> io::Result<String> {
        let n = self.count(MAX_TEXT)?;
        Ok(String::from_utf8_lossy(self.bytes(n)?).into_owned())
    }

    fn samples(&mut self) -> io::Result<(Vec<f32>, Vec<f32>)> {
        let n = self.count(MAX_BLOCK)?;
        let mut side = || -> io::Result<Vec<f32>> {
            Ok(self
                .bytes(n * 4)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .map(|x| if x.is_finite() { x } else { 0.0 })
                .collect())
        };
        Ok((side()?, side()?))
    }

    fn changes(&mut self) -> io::Result<Vec<Change>> {
        let n = self.count(MAX_EVENTS)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(Change {
                time: self.u32()?,
                id: self.u32()?,
                value: self.f64()?,
            });
        }
        Ok(out)
    }

    fn notes(&mut self) -> io::Result<Vec<Note>> {
        let n = self.count(MAX_EVENTS)?;
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            let time = self.u32()?;
            let [key, velocity] = self.array()?;
            out.push(Note {
                time,
                key: key.min(127),
                velocity: velocity.min(127),
            });
        }
        Ok(out)
    }
}

/// The next frame: its kind and body.
fn frame(from: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut head = [0; 4];
    from.read_exact(&mut head)?;
    let length = u32::from_le_bytes(head) as usize;
    if length == 0 || length > MAX_FRAME {
        return Err(bad("a frame has an impossible length"));
    }
    let mut kind = [0; 1];
    from.read_exact(&mut kind)?;
    let mut body = vec![0; length - 1];
    from.read_exact(&mut body)?;
    Ok((kind[0], body))
}

impl Request {
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        let mut body = Body::default();
        let kind = match self {
            Self::Load {
                file,
                id,
                sample_rate,
                max_frames,
                values,
            } => {
                body.text(file)?;
                body.text(id)?;
                body.f64(*sample_rate);
                body.u32(*max_frames);
                body.changes(values)?;
                1
            }
            Self::Process {
                steady_time,
                changes,
                notes,
                left,
                right,
            } => {
                body.u64(*steady_time);
                body.changes(changes)?;
                body.notes(notes)?;
                body.samples(left, right)?;
                2
            }
            Self::Reset => 3,
        };
        body.send(to, kind)
    }

    pub fn read(from: &mut impl Read) -> io::Result<Self> {
        let (kind, body) = frame(from)?;
        let mut c = Cursor(&body);
        Ok(match kind {
            1 => Self::Load {
                file: c.text()?,
                id: c.text()?,
                sample_rate: c.f64()?,
                max_frames: c.u32()?,
                values: c.changes()?,
            },
            2 => {
                let steady_time = c.u64()?;
                let changes = c.changes()?;
                let notes = c.notes()?;
                let (left, right) = c.samples()?;
                Self::Process {
                    steady_time,
                    changes,
                    notes,
                    left,
                    right,
                }
            }
            3 => Self::Reset,
            _ => return Err(bad("an unknown request")),
        })
    }
}

impl Reply {
    pub fn write(&self, to: &mut impl Write) -> io::Result<()> {
        let mut body = Body::default();
        let kind = match self {
            Self::Loaded { latency, params } => {
                body.u32(*latency);
                body.count(params.len(), MAX_PARAMS)?;
                for p in params {
                    body.u32(p.id);
                    body.f64(p.min);
                    body.f64(p.max);
                    body.f64(p.default);
                }
                1
            }
            Self::Audio { left, right } => {
                body.samples(left, right)?;
                2
            }
            Self::Done => 3,
            Self::Error(message) => {
                let mut end = message.len().min(MAX_TEXT);
                while !message.is_char_boundary(end) {
                    end -= 1;
                }
                body.text(message.get(..end).unwrap_or_default())?;
                4
            }
        };
        body.send(to, kind)
    }

    pub fn read(from: &mut impl Read) -> io::Result<Self> {
        let (kind, body) = frame(from)?;
        let mut c = Cursor(&body);
        Ok(match kind {
            1 => {
                let latency = c.u32()?;
                let n = c.count(MAX_PARAMS)?;
                let mut params = Vec::with_capacity(n);
                for _ in 0..n {
                    params.push(Range {
                        id: c.u32()?,
                        min: c.f64()?,
                        max: c.f64()?,
                        default: c.f64()?,
                    });
                }
                Self::Loaded { latency, params }
            }
            2 => {
                let (left, right) = c.samples()?;
                Self::Audio { left, right }
            }
            3 => Self::Done,
            4 => Self::Error(c.text()?),
            _ => return Err(bad("an unknown reply")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back() {
        let change = Change {
            time: 3,
            id: 7,
            value: 0.5,
        };
        let requests = [
            Request::Load {
                file: "/plugins/a.clap".into(),
                id: "dev.example.gain".into(),
                sample_rate: 48_000.0,
                max_frames: 512,
                values: vec![change],
            },
            Request::Process {
                steady_time: 9,
                changes: vec![change],
                notes: vec![Note {
                    time: 1,
                    key: 60,
                    velocity: 100,
                }],
                left: vec![0.25, -1.0],
                right: vec![0.5, 1.0],
            },
            Request::Reset,
        ];
        let replies = [
            Reply::Loaded {
                latency: 64,
                params: vec![Range {
                    id: 7,
                    min: 0.0,
                    max: 2.0,
                    default: 1.0,
                }],
            },
            Reply::Audio {
                left: vec![0.0],
                right: vec![1.0],
            },
            Reply::Done,
            Reply::Error("no".into()),
        ];
        let mut wire = Vec::new();
        for r in &requests {
            r.write(&mut wire).unwrap();
        }
        for r in &replies {
            r.write(&mut wire).unwrap();
        }
        let mut from = wire.as_slice();
        for r in &requests {
            assert_eq!(&Request::read(&mut from).unwrap(), r);
        }
        for r in &replies {
            assert_eq!(&Reply::read(&mut from).unwrap(), r);
        }
        assert!(from.is_empty());
    }

    #[test]
    fn impossible_sizes_are_refused_without_allocating() {
        let huge = u32::MAX.to_le_bytes();
        assert!(Reply::read(&mut huge.as_slice()).is_err());
        // A block that says it holds more samples than the frame does.
        let mut body = Body::default();
        body.u32(MAX_BLOCK as u32);
        let mut wire = Vec::new();
        body.send(&mut wire, 2).unwrap();
        assert!(Reply::read(&mut wire.as_slice()).is_err());
        let mut body = Body::default();
        body.u32(u32::MAX);
        let mut wire = Vec::new();
        body.send(&mut wire, 4).unwrap();
        assert!(Reply::read(&mut wire.as_slice()).is_err());
        assert!(Request::read(&mut [2, 0, 0, 0, 9, 0].as_slice()).is_err());
    }

    #[test]
    fn samples_that_are_not_numbers_become_silence() {
        let mut wire = Vec::new();
        Reply::Audio {
            left: vec![f32::NAN],
            right: vec![f32::INFINITY],
        }
        .write(&mut wire)
        .unwrap();
        assert_eq!(
            Reply::read(&mut wire.as_slice()).unwrap(),
            Reply::Audio {
                left: vec![0.0],
                right: vec![0.0],
            }
        );
    }
}
