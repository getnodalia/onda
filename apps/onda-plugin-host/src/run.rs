// SPDX-License-Identifier: MIT OR Apache-2.0
//! Running one plug-in for the application: requests arrive over a connection on this computer and
//! each is answered before the next is read.

use std::io::ErrorKind;
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;

use onda_clap::{Activation, Event, Instance, Library};
use onda_plugins::protocol::{Change, Note, Range, Reply, Request, TOKEN_VARIABLE};

struct Running {
    plugin: Instance,
    activation: Activation,
    /// Values to hand over with the next block.
    pending: Vec<Change>,
    inputs: Vec<Vec<f32>>,
    outputs: Vec<Vec<f32>>,
}

fn load(
    file: &str,
    id: &str,
    sample_rate: f64,
    max_frames: u32,
    values: Vec<Change>,
) -> Result<(Running, Reply), String> {
    let library = Library::open(Path::new(file)).map_err(|e| e.to_string())?;
    let mut plugin = Instance::create(&library, id).map_err(|e| e.to_string())?;
    let activation = Activation {
        sample_rate,
        max_frames,
    };
    plugin.activate(activation).map_err(|e| e.to_string())?;
    let params = plugin
        .params()
        .into_iter()
        .map(|p| Range {
            id: p.id,
            min: p.min,
            max: p.max,
            default: p.default,
        })
        .collect();
    let reply = Reply::Loaded {
        latency: plugin.latency(),
        params,
    };
    let inputs = vec![Vec::new(); plugin.ports().input_channels()];
    let outputs = vec![Vec::new(); plugin.ports().output_channels()];
    Ok((
        Running {
            plugin,
            activation,
            pending: values,
            inputs,
            outputs,
        },
        reply,
    ))
}

impl Running {
    /// Feed the plug-in's first port and read its first port. A mono port takes the mix of both
    /// sides and gives it to both; other ports hear silence.
    fn process(
        &mut self,
        steady_time: u64,
        changes: &[Change],
        notes: &[Note],
        left: Vec<f32>,
        right: Vec<f32>,
    ) -> Result<Reply, String> {
        let frames = left.len();
        if frames == 0 {
            return Ok(Reply::Audio { left, right });
        }
        if self.plugin.take_restart() {
            self.plugin
                .activate(self.activation)
                .map_err(|e| e.to_string())?;
        }
        let first_in = self.plugin.ports().inputs.first().copied().unwrap_or(0);
        for (i, channel) in self.inputs.iter_mut().enumerate() {
            channel.clear();
            channel.resize(frames, 0.0);
            match (first_in, i) {
                (1, 0) => {
                    for ((to, l), r) in channel.iter_mut().zip(&left).zip(&right) {
                        *to = (l + r) * 0.5;
                    }
                }
                (2.., 0) => channel.copy_from_slice(&left),
                (2.., 1) => channel.copy_from_slice(&right),
                _ => {}
            }
        }
        let events: Vec<Event> = std::mem::take(&mut self.pending)
            .iter()
            .map(|c| (0, c))
            .chain(changes.iter().map(|c| (c.time, c)))
            .map(|(time, c)| Event::Param {
                time,
                id: c.id,
                value: c.value,
            })
            .chain(notes.iter().map(|n| {
                let velocity = f64::from(n.velocity) / 127.0;
                if n.velocity == 0 {
                    Event::NoteOff {
                        time: n.time,
                        key: n.key,
                        velocity,
                    }
                } else {
                    Event::NoteOn {
                        time: n.time,
                        key: n.key,
                        velocity,
                    }
                }
            }))
            .collect();
        self.plugin
            .process(
                frames,
                &self.inputs,
                &mut self.outputs,
                &events,
                steady_time,
            )
            .map_err(|e| e.to_string())?;
        let first_out = self.plugin.ports().outputs.first().copied().unwrap_or(0);
        let mut channels = self.outputs.iter();
        Ok(match (first_out, channels.next(), channels.next()) {
            // A plug-in with nothing to say, such as a meter, leaves the sound as it was.
            (0, ..) | (_, None, _) => Reply::Audio { left, right },
            (1, Some(only), _) => Reply::Audio {
                left: only.clone(),
                right: only.clone(),
            },
            (_, Some(l), Some(r)) => Reply::Audio {
                left: l.clone(),
                right: r.clone(),
            },
            (_, Some(only), None) => Reply::Audio {
                left: only.clone(),
                right: only.clone(),
            },
        })
    }
}

/// Connect to the application on `port` and serve it until it goes away.
pub fn run(port: u16) -> Result<(), String> {
    let secret = std::env::var(TOKEN_VARIABLE).map_err(|_| "no token".to_owned())?;
    let secret: Vec<u8> = secret
        .as_bytes()
        .chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|p| u8::from_str_radix(p, 16).ok())
                .ok_or_else(|| "a bad token".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).map_err(|e| e.to_string())?;
    let _ = stream.set_nodelay(true);
    std::io::Write::write_all(&mut stream, &secret).map_err(|e| e.to_string())?;
    let mut running: Option<Running> = None;
    loop {
        let request = match Request::read(&mut stream) {
            Ok(request) => request,
            // The application closed the connection: there is nothing left to do.
            Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        let reply = match request {
            Request::Load {
                file,
                id,
                sample_rate,
                max_frames,
                values,
            } => {
                running = None;
                load(&file, &id, sample_rate, max_frames, values).map(|(loaded, reply)| {
                    running = Some(loaded);
                    reply
                })
            }
            Request::Process {
                steady_time,
                changes,
                notes,
                left,
                right,
            } => running
                .as_mut()
                .ok_or_else(|| "nothing is loaded".to_owned())
                .and_then(|r| r.process(steady_time, &changes, &notes, left, right)),
            Request::Reset => running
                .as_mut()
                .ok_or_else(|| "nothing is loaded".to_owned())
                .and_then(|r| {
                    r.plugin.activate(r.activation).map_err(|e| e.to_string())?;
                    Ok(Reply::Done)
                }),
        };
        reply
            .unwrap_or_else(Reply::Error)
            .write(&mut stream)
            .map_err(|e| e.to_string())?;
    }
}
