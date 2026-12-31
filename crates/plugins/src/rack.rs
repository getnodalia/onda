// SPDX-License-Identifier: MIT OR Apache-2.0
//! Running plug-ins as the engine's effects, each in a host process of its own.
//!
//! Offline, the engine waits for every block. Live, the audio thread only moves samples through
//! queues and a thread of the rack talks to the host, so the sound comes [`LEAD`] samples late and
//! the engine delays everything else to match. A plug-in that crashes is bypassed; its track keeps
//! playing.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, mpsc};
use std::thread::Thread;
use std::time::Duration;

use onda_dsp::Effect;
use onda_engine::{Description, ExternalParam, Externals, Player};
use onda_project::{CLAP_PREFIX, Device, Id};

use crate::client::Client;
use crate::protocol::{Change, MAX_EVENTS, Note, Reply, Request};
use crate::queue::{Queue, frame, samples};
use crate::{PluginReport, Scan};

/// How late a live plug-in's sound is, in samples, on top of the plug-in's own delay.
pub const LEAD: usize = 2048;
/// The largest block sent to a host.
const BLOCK: usize = 512;
/// The smallest block worth a round trip while playing.
const SMALL: usize = 64;
const QUEUE: usize = 1 << 15;
/// Seconds a plug-in is given to fall silent after its input ends.
const TAIL_SECONDS: usize = 4;
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const BLOCK_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct Plugin {
    name: String,
    file: PathBuf,
    id: String,
    instrument: bool,
    /// Delay in samples at 48 kHz.
    latency: u32,
    params: Vec<ExternalParam>,
    /// The plug-in's number for each control, in the same order.
    numbers: Vec<u32>,
}

impl Plugin {
    fn new(report: &PluginReport) -> Self {
        let params = report
            .params
            .iter()
            .map(|p| ExternalParam {
                id: p.id.to_string(),
                // Some plug-ins repeat the parameter's name as its group.
                name: if p.module.is_empty() || p.module.eq_ignore_ascii_case(&p.name) {
                    p.name.clone()
                } else {
                    format!("{}/{}", p.module, p.name)
                },
                min: p.min as f32,
                max: p.max as f32,
                default: p.default as f32,
                stepped: p.stepped,
            })
            .collect();
        Self {
            name: report.name.clone(),
            file: report.file.clone(),
            id: report.id.clone(),
            instrument: report.instrument(),
            latency: report.latency,
            params,
            numbers: report.params.iter().map(|p| p.id).collect(),
        }
    }

    fn values(&self, device: &Device) -> Vec<Change> {
        self.params
            .iter()
            .zip(&self.numbers)
            .take(MAX_EVENTS)
            .map(|(p, &id)| Change {
                time: 0,
                id,
                value: f64::from(p.clamp(device.params.get(&p.id).copied().unwrap_or(p.default))),
            })
            .collect()
    }

    fn latency_at(&self, rate: u32) -> usize {
        (u64::from(self.latency) * u64::from(rate) / 48_000) as usize
    }
}

/// What it takes to start one instance.
struct Start {
    host: PathBuf,
    request: Request,
    name: String,
}

impl Start {
    fn run(&self) -> Result<Client, String> {
        let explain = |e: String| format!("{}: {e}", self.name);
        let mut client = Client::start(&self.host).map_err(explain)?;
        match client.call(&self.request, LOAD_TIMEOUT).map_err(explain)? {
            Reply::Loaded { .. } => Ok(client),
            _ => Err(explain("the host answered out of turn".to_owned())),
        }
    }
}

type Failures = Arc<Mutex<Vec<String>>>;

fn record(failures: &Failures, why: String) {
    let mut list = failures.lock().unwrap_or_else(PoisonError::into_inner);
    if list.len() < 64 {
        list.push(why);
    }
}

fn process(
    client: &mut Client,
    steady_time: u64,
    changes: Vec<Change>,
    notes: Vec<Note>,
    left: Vec<f32>,
    right: Vec<f32>,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    let frames = left.len();
    let request = Request::Process {
        steady_time,
        changes,
        notes,
        left,
        right,
    };
    match client.call(&request, BLOCK_TIMEOUT)? {
        Reply::Audio { left, right } if left.len() == frames && right.len() == frames => {
            Ok((left, right))
        }
        _ => Err("the host answered out of turn".to_owned()),
    }
}

/// A plug-in the engine waits for. Blocks are whole, so the output is one block late.
struct Offline {
    client: Option<Client>,
    name: String,
    numbers: Vec<u32>,
    failures: Failures,
    input: (Vec<f32>, Vec<f32>),
    output: (Vec<f32>, Vec<f32>),
    at: usize,
    changes: Vec<Change>,
    notes: Vec<Note>,
    steady_time: u64,
    latency: usize,
    tail: usize,
}

impl Offline {
    fn run(&mut self) {
        let Some(client) = &mut self.client else {
            self.output.clone_from(&self.input);
            return;
        };
        let changes = std::mem::take(&mut self.changes);
        let notes = std::mem::take(&mut self.notes);
        match process(
            client,
            self.steady_time,
            changes,
            notes,
            self.input.0.clone(),
            self.input.1.clone(),
        ) {
            Ok(out) => self.output = out,
            Err(e) => {
                record(&self.failures, format!("{}: {e}", self.name));
                self.client = None;
                self.output.clone_from(&self.input);
            }
        }
    }
}

impl Effect for Offline {
    fn set(&mut self, index: usize, value: f32) {
        if let Some(&id) = self.numbers.get(index)
            && self.changes.len() < MAX_EVENTS
        {
            self.changes.push(Change {
                time: self.at as u32,
                id,
                value: f64::from(value),
            });
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            let at = self.at;
            let (Some(in_l), Some(in_r), Some(&out_l), Some(&out_r)) = (
                self.input.0.get_mut(at),
                self.input.1.get_mut(at),
                self.output.0.get(at),
                self.output.1.get(at),
            ) else {
                return;
            };
            (*in_l, *in_r) = (*l, *r);
            (*l, *r) = (out_l, out_r);
            self.at += 1;
            if self.at == BLOCK {
                self.run();
                self.steady_time += BLOCK as u64;
                self.at = 0;
            }
        }
    }

    fn latency(&self) -> usize {
        self.latency
    }

    fn tail(&self) -> usize {
        self.tail
    }

    fn reset(&mut self) {
        self.input.0.fill(0.0);
        self.input.1.fill(0.0);
        self.output.0.fill(0.0);
        self.output.1.fill(0.0);
        self.at = 0;
        if let Some(client) = &mut self.client
            && let Err(e) = client.call(&Request::Reset, BLOCK_TIMEOUT)
        {
            record(&self.failures, format!("{}: {e}", self.name));
            self.client = None;
        }
    }
}

impl Player for Offline {
    fn note(&mut self, pitch: u8, velocity: u8) {
        if self.notes.len() < MAX_EVENTS {
            self.notes.push(Note {
                time: self.at as u32,
                key: pitch,
                velocity,
            });
        }
    }
}

/// Marks an item of [`Io::changes`] as a key rather than a control's value.
const NOTE: u64 = 1 << 63;

/// What the audio thread, the interface and the worker share.
struct Io {
    input: Queue,
    output: Queue,
    /// Values set and keys pressed by the audio thread: the input frame they belong to, then
    /// control and value, or [`NOTE`], key and velocity.
    changes: Queue,
    /// Values set by the interface.
    asked: Mutex<Vec<Change>>,
    /// The last value of each control the audio thread sent, so repeats are not sent again.
    last: Vec<AtomicU32>,
    pushed: AtomicU64,
    /// Output frames that had not arrived when they were due, to be dropped when they do.
    late: AtomicUsize,
    stop: AtomicBool,
    reset: AtomicBool,
    worker: OnceLock<Thread>,
}

impl Io {
    fn wake(&self) {
        if let Some(worker) = self.worker.get() {
            worker.unpark();
        }
    }
}

/// One live instance: kept by the rack and by the effects made for it.
struct Voice {
    io: Arc<Io>,
    kind: String,
    rate: u32,
}

impl Drop for Voice {
    fn drop(&mut self) {
        self.io.stop.store(true, Ordering::Release);
        self.io.wake();
    }
}

struct Live {
    voice: Arc<Voice>,
    latency: usize,
}

impl Effect for Live {
    fn set(&mut self, index: usize, value: f32) {
        let io = &self.voice.io;
        let Some(last) = io.last.get(index) else {
            return;
        };
        if last.load(Ordering::Relaxed) == value.to_bits() {
            return;
        }
        let change = (index as u64) << 32 | u64::from(value.to_bits());
        if io.changes.push([io.pushed.load(Ordering::Relaxed), change]) {
            last.store(value.to_bits(), Ordering::Relaxed);
        }
    }

    fn process(&mut self, left: &mut [f32], right: &mut [f32]) {
        let io = &self.voice.io;
        let mut late = io.late.load(Ordering::Relaxed);
        let mut pushed = io.pushed.load(Ordering::Relaxed);
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            // A frame that does not fit is lost, and none is expected back for it.
            if !io.input.push(frame(*l, *r)) {
                (*l, *r) = (0.0, 0.0);
                continue;
            }
            pushed += 1;
            while late > 0 && io.output.pop().is_some() {
                late -= 1;
            }
            let out = if late == 0 { io.output.pop() } else { None };
            (*l, *r) = match out {
                Some(item) => samples(item),
                None => {
                    late += 1;
                    (0.0, 0.0)
                }
            };
        }
        io.late.store(late, Ordering::Relaxed);
        io.pushed.store(pushed, Ordering::Relaxed);
        io.wake();
    }

    fn latency(&self) -> usize {
        self.latency
    }

    fn reset(&mut self) {
        self.voice.io.reset.store(true, Ordering::Release);
        self.voice.io.wake();
    }
}

impl Player for Live {
    fn note(&mut self, pitch: u8, velocity: u8) {
        let io = &self.voice.io;
        let item = NOTE | u64::from(pitch) << 8 | u64::from(velocity);
        io.changes.push([io.pushed.load(Ordering::Relaxed), item]);
    }
}

/// Move blocks between the queues and the host until the voice is dropped.
fn work(io: &Io, start: Start, numbers: &[u32], failures: &Failures) {
    // Loading may take seconds: the sound goes through unchanged meanwhile.
    let (ready, loading) = mpsc::channel();
    let name = start.name.clone();
    std::thread::spawn(move || {
        let _ = ready.send(start.run());
    });
    let mut client = None;
    let mut waiting = true;
    let mut consumed = 0u64;
    while !io.stop.load(Ordering::Acquire) {
        if waiting {
            match loading.try_recv() {
                Ok(Ok(started)) => (client, waiting) = (Some(started), false),
                Ok(Err(e)) => {
                    record(failures, e);
                    waiting = false;
                }
                Err(mpsc::TryRecvError::Disconnected) => waiting = false,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if io.reset.swap(false, Ordering::AcqRel)
            && let Some(running) = &mut client
            && let Err(e) = running.call(&Request::Reset, BLOCK_TIMEOUT)
        {
            record(failures, format!("{name}: {e}"));
            client = None;
        }
        let frames = io.input.len().min(BLOCK);
        if frames < SMALL {
            std::thread::park_timeout(Duration::from_millis(2));
            continue;
        }
        let (mut left, mut right) = (Vec::with_capacity(frames), Vec::with_capacity(frames));
        while left.len() < frames {
            let Some(item) = io.input.pop() else {
                break;
            };
            let (l, r) = samples(item);
            left.push(l);
            right.push(r);
        }
        let end = consumed + left.len() as u64;
        // Until the host is running, the values stay queued.
        let mut changes = Vec::new();
        let mut notes = Vec::new();
        if client.is_some() {
            changes = std::mem::take(&mut *io.asked.lock().unwrap_or_else(PoisonError::into_inner));
            while changes.len() < MAX_EVENTS
                && notes.len() < MAX_EVENTS
                && let Some([at, change]) = io.changes.peek()
                && at < end
            {
                io.changes.pop();
                let time = at.saturating_sub(consumed) as u32;
                if change & NOTE != 0 {
                    let (key, velocity) = ((change >> 8) as u8, change as u8);
                    // A key pressed while the plug-in was still loading is too late to sound.
                    if velocity == 0 || at >= consumed {
                        notes.push(Note {
                            time,
                            key,
                            velocity,
                        });
                    }
                } else if let Some(&id) = numbers.get((change >> 32) as usize) {
                    changes.push(Change {
                        time,
                        id,
                        value: f64::from(f32::from_bits(change as u32)),
                    });
                }
            }
        }
        if let Some(running) = &mut client {
            match process(
                running,
                consumed,
                changes,
                notes,
                left.clone(),
                right.clone(),
            ) {
                Ok(out) => (left, right) = out,
                Err(e) => {
                    record(failures, format!("{name}: {e}"));
                    client = None;
                }
            }
        }
        for (&l, &r) in left.iter().zip(&right) {
            // Full only while the audio thread is not running; what is lost then is not missed.
            io.output.push(frame(l, r));
        }
        consumed = end;
    }
}

/// The plug-ins found on this computer, and those running.
#[derive(Debug)]
pub struct Rack {
    host: PathBuf,
    plugins: HashMap<String, Plugin>,
    live: bool,
    voices: HashMap<(Id, usize), Arc<Voice>>,
    failures: Failures,
}

impl std::fmt::Debug for Voice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Voice")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Rack {
    /// A rack for rendering: the engine waits for the plug-ins, so the same project gives the same
    /// samples as far as the plug-ins do.
    pub fn offline(host: PathBuf, scan: &Scan) -> Self {
        Self::new(host, scan, false)
    }

    /// A rack for playing: the audio thread never waits.
    pub fn live(host: PathBuf, scan: &Scan) -> Self {
        Self::new(host, scan, true)
    }

    fn new(host: PathBuf, scan: &Scan, live: bool) -> Self {
        let mut plugins = HashMap::new();
        // Of two files with the same plug-in, the first in the search order is the one used.
        for report in &scan.plugins {
            plugins
                .entry(format!("{CLAP_PREFIX}{}", report.id))
                .or_insert_with(|| Plugin::new(report));
        }
        Self {
            host,
            plugins,
            live,
            voices: HashMap::new(),
            failures: Failures::default(),
        }
    }
}

fn start(host: &std::path::Path, plugin: &Plugin, device: &Device, rate: u32) -> Start {
    Start {
        host: host.to_path_buf(),
        name: plugin.name.clone(),
        request: Request::Load {
            file: plugin.file.to_string_lossy().into_owned(),
            id: plugin.id.clone(),
            sample_rate: f64::from(rate),
            max_frames: BLOCK as u32,
            values: plugin.values(device),
        },
    }
}

fn live(
    voices: &mut HashMap<(Id, usize), Arc<Voice>>,
    failures: &Failures,
    host: &std::path::Path,
    plugin: &Plugin,
    device: &Device,
    rate: u32,
    group: usize,
) -> Live {
    let start = start(host, plugin, device, rate);
    Live {
        voice: voice(voices, failures, plugin, start, device, rate, group),
        latency: LEAD + plugin.latency_at(rate),
    }
}

fn offline(
    failures: &Failures,
    host: &std::path::Path,
    plugin: &Plugin,
    device: &Device,
    rate: u32,
) -> Result<Offline, String> {
    Ok(Offline {
        client: Some(start(host, plugin, device, rate).run()?),
        name: plugin.name.clone(),
        numbers: plugin.numbers.clone(),
        failures: failures.clone(),
        input: (vec![0.0; BLOCK], vec![0.0; BLOCK]),
        output: (vec![0.0; BLOCK], vec![0.0; BLOCK]),
        at: 0,
        changes: Vec::new(),
        notes: Vec::new(),
        steady_time: 0,
        latency: BLOCK + plugin.latency_at(rate),
        tail: rate as usize * TAIL_SECONDS,
    })
}

/// The running instance for one group of a device, started if it is not already.
fn voice(
    voices: &mut HashMap<(Id, usize), Arc<Voice>>,
    failures: &Failures,
    plugin: &Plugin,
    start: Start,
    device: &Device,
    rate: u32,
    group: usize,
) -> Arc<Voice> {
    let values = plugin.values(device);
    if let Some(voice) = voices.get(&(device.id, group))
        && voice.kind == device.kind
        && voice.rate == rate
    {
        for (last, change) in voice.io.last.iter().zip(&values) {
            last.store((change.value as f32).to_bits(), Ordering::Relaxed);
        }
        *voice
            .io
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = values;
        voice.io.wake();
        return voice.clone();
    }
    let io = Arc::new(Io {
        input: Queue::new(QUEUE),
        output: Queue::new(QUEUE),
        changes: Queue::new(QUEUE),
        asked: Mutex::new(Vec::new()),
        last: values
            .iter()
            .map(|c| AtomicU32::new((c.value as f32).to_bits()))
            .collect(),
        pushed: AtomicU64::new(0),
        late: AtomicUsize::new(0),
        stop: AtomicBool::new(false),
        reset: AtomicBool::new(false),
        worker: OnceLock::new(),
    });
    for _ in 0..LEAD {
        io.output.push(frame(0.0, 0.0));
    }
    let numbers = plugin.numbers.clone();
    let failures = failures.clone();
    let worker_io = io.clone();
    let worker = std::thread::spawn(move || work(&worker_io, start, &numbers, &failures));
    let _ = io.worker.set(worker.thread().clone());
    let voice = Arc::new(Voice {
        io,
        kind: device.kind.clone(),
        rate,
    });
    voices.insert((device.id, group), voice.clone());
    voice
}

impl Externals for Rack {
    fn describe(&self, kind: &str) -> Option<Description<'_>> {
        self.plugins.get(kind).map(|p| Description {
            name: &p.name,
            params: &p.params,
            instrument: p.instrument,
        })
    }

    fn kinds(&self) -> Vec<String> {
        let mut kinds: Vec<_> = self.plugins.iter().collect();
        kinds.sort_by_key(|(kind, p)| (p.name.to_lowercase(), kind.as_str()));
        kinds.into_iter().map(|(kind, _)| kind.clone()).collect()
    }

    fn open(
        &mut self,
        device: &Device,
        sample_rate: u32,
        groups: usize,
    ) -> Result<Vec<Box<dyn Effect>>, String> {
        let plugin = self
            .plugins
            .get(&device.kind)
            .ok_or_else(|| format!("the plug-in {:?} is not installed", device.kind))?;
        if plugin.instrument {
            return Err(format!(
                "{} is an instrument: it goes on an instrument track, not among the effects",
                plugin.name
            ));
        }
        let mut effects: Vec<Box<dyn Effect>> = Vec::with_capacity(groups);
        for group in 0..groups {
            effects.push(if self.live {
                Box::new(live(
                    &mut self.voices,
                    &self.failures,
                    &self.host,
                    plugin,
                    device,
                    sample_rate,
                    group,
                ))
            } else {
                Box::new(offline(
                    &self.failures,
                    &self.host,
                    plugin,
                    device,
                    sample_rate,
                )?)
            });
        }
        Ok(effects)
    }

    fn play(&mut self, device: &Device, sample_rate: u32) -> Result<Box<dyn Player>, String> {
        let plugin = self
            .plugins
            .get(&device.kind)
            .ok_or_else(|| format!("the plug-in {:?} is not installed", device.kind))?;
        if !plugin.instrument {
            return Err(format!("{} is not an instrument", plugin.name));
        }
        Ok(if self.live {
            Box::new(live(
                &mut self.voices,
                &self.failures,
                &self.host,
                plugin,
                device,
                sample_rate,
                0,
            ))
        } else {
            Box::new(offline(
                &self.failures,
                &self.host,
                plugin,
                device,
                sample_rate,
            )?)
        })
    }

    fn keep(&mut self, devices: &[Id]) {
        self.voices.retain(|(id, _), _| devices.contains(id));
    }

    fn failures(&mut self) -> Vec<String> {
        std::mem::take(&mut *self.failures.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// An offline rack that looks for plug-ins only when one is first asked about, so a program that
/// uses none never scans.
#[derive(Debug)]
pub struct Scanned {
    host: PathBuf,
    dirs: Vec<PathBuf>,
    cache: Option<PathBuf>,
    rack: OnceLock<Rack>,
}

impl Scanned {
    pub fn new(host: PathBuf, dirs: Vec<PathBuf>) -> Self {
        Self {
            host,
            dirs,
            cache: None,
            rack: OnceLock::new(),
        }
    }

    /// Remember what each plug-in file says, in the file at `path`.
    #[must_use]
    pub fn with_cache(mut self, path: Option<PathBuf>) -> Self {
        self.cache = path;
        self
    }

    fn rack(&self) -> &Rack {
        self.rack.get_or_init(|| {
            let scan = match &self.cache {
                Some(path) => crate::scan_cached(&self.host, &self.dirs, path, false),
                None => crate::scan(&self.host, &self.dirs),
            };
            Rack::offline(self.host.clone(), &scan)
        })
    }
}

impl Externals for Scanned {
    fn describe(&self, kind: &str) -> Option<Description<'_>> {
        self.rack().describe(kind)
    }

    fn kinds(&self) -> Vec<String> {
        self.rack().kinds()
    }

    fn open(
        &mut self,
        device: &Device,
        sample_rate: u32,
        groups: usize,
    ) -> Result<Vec<Box<dyn Effect>>, String> {
        self.rack();
        match self.rack.get_mut() {
            Some(rack) => rack.open(device, sample_rate, groups),
            None => Err("plug-ins could not be listed".to_owned()),
        }
    }

    fn play(&mut self, device: &Device, sample_rate: u32) -> Result<Box<dyn Player>, String> {
        self.rack();
        match self.rack.get_mut() {
            Some(rack) => rack.play(device, sample_rate),
            None => Err("plug-ins could not be listed".to_owned()),
        }
    }

    fn keep(&mut self, devices: &[Id]) {
        if let Some(rack) = self.rack.get_mut() {
            rack.keep(devices);
        }
    }

    fn failures(&mut self) -> Vec<String> {
        self.rack
            .get_mut()
            .map_or_else(Vec::new, Externals::failures)
    }
}
