// SPDX-License-Identifier: MIT OR Apache-2.0
//! One running plug-in: activation, parameters, state and processing.
//!
//! Everything here is used from one thread, the plug-in host's main thread, which plays both the
//! main and the audio role.

use std::ffi::{c_char, c_void};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::ffi::*;
use crate::library::{Loaded, c_string, name, same};
use crate::{Descriptor, Error, Library, err};

const MAX_PARAMS: u32 = 8192;
const MAX_PORTS: u32 = 256;
const MAX_CHANNELS: u32 = 64;
const MAX_FRAMES: u32 = 1 << 16;
const MAX_STATE: usize = 64 << 20;

/// What the plug-in asked of the host.
#[derive(Debug, Default)]
struct Requests {
    callback: AtomicBool,
    restart: AtomicBool,
}

struct Host {
    raw: clap_host,
    requests: Requests,
}

/// The requests of the host a plug-in callback was given.
///
/// # Safety
/// `host` is one that [`Instance::create`] built.
unsafe fn requests<'a>(host: *const clap_host) -> Option<&'a Requests> {
    if host.is_null() {
        return None;
    }
    // SAFETY: `host_data` points at the `Requests` boxed with this host, which outlives the plug-in.
    unsafe { (*host).host_data.cast::<Requests>().as_ref() }
}

unsafe extern "C" fn host_request_callback(host: *const clap_host) {
    // SAFETY: the plug-in passes back the host it was given.
    if let Some(r) = unsafe { requests(host) } {
        r.callback.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_request_restart(host: *const clap_host) {
    // SAFETY: as above.
    if let Some(r) = unsafe { requests(host) } {
        r.restart.store(true, Ordering::Release);
    }
}

unsafe extern "C" fn host_ignore(_host: *const clap_host) {}

unsafe extern "C" fn host_rescan(_host: *const clap_host, _flags: u32) {}

unsafe extern "C" fn host_clear(_host: *const clap_host, _param: u32, _flags: u32) {}

static HOST_STATE: clap_host_state = clap_host_state {
    mark_dirty: Some(host_ignore),
};
static HOST_LATENCY: clap_host_latency = clap_host_latency {
    changed: Some(host_ignore),
};
static HOST_PARAMS: clap_host_params = clap_host_params {
    rescan: Some(host_rescan),
    clear: Some(host_clear),
    request_flush: Some(host_ignore),
};

unsafe extern "C" fn host_extension(_host: *const clap_host, id: *const c_char) -> *const c_void {
    // SAFETY: the plug-in passes a NUL-terminated id or null.
    unsafe {
        if same(id, CLAP_EXT_STATE) {
            (&raw const HOST_STATE).cast()
        } else if same(id, CLAP_EXT_LATENCY) {
            (&raw const HOST_LATENCY).cast()
        } else if same(id, CLAP_EXT_PARAMS) {
            (&raw const HOST_PARAMS).cast()
        } else {
            std::ptr::null()
        }
    }
}

/// A parameter of a plug-in.
#[derive(Clone, Debug, PartialEq)]
pub struct Param {
    pub id: u32,
    pub name: String,
    /// The group it belongs to, as a path such as `filter/envelope`.
    pub module: String,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub stepped: bool,
    pub automatable: bool,
    pub hidden: bool,
    pub readonly: bool,
}

/// The audio and note ports of a plug-in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ports {
    /// Channels of each audio input port.
    pub inputs: Vec<u32>,
    /// Channels of each audio output port.
    pub outputs: Vec<u32>,
    pub note_inputs: u32,
    /// The first note port takes raw MIDI only, not CLAP's own note events.
    pub midi_only: bool,
}

impl Ports {
    pub fn input_channels(&self) -> usize {
        self.inputs.iter().map(|c| *c as usize).sum()
    }

    pub fn output_channels(&self) -> usize {
        self.outputs.iter().map(|c| *c as usize).sum()
    }
}

/// How a plug-in was activated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Activation {
    pub sample_rate: f64,
    pub max_frames: u32,
}

/// Something that happens during a block, at `time` samples from its start.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    NoteOn { time: u32, key: u8, velocity: f64 },
    NoteOff { time: u32, key: u8, velocity: f64 },
    Param { time: u32, id: u32, value: f64 },
}

impl Event {
    fn time(&self) -> u32 {
        match self {
            Self::NoteOn { time, .. } | Self::NoteOff { time, .. } | Self::Param { time, .. } => {
                *time
            }
        }
    }
}

enum Raw {
    Note(clap_event_note),
    Midi(clap_event_midi),
    Param(clap_event_param_value),
}

impl Raw {
    fn new(event: &Event, midi: bool) -> Self {
        let header = |size: usize, time, event_type| clap_event_header {
            size: size as u32,
            time,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            event_type,
            flags: 0,
        };
        let note = |time, event_type, key: u8, velocity: f64| {
            if midi {
                let status = if event_type == CLAP_EVENT_NOTE_ON {
                    0x90
                } else {
                    0x80
                };
                let loud = (velocity.clamp(0.0, 1.0) * 127.0).round() as u8;
                return Self::Midi(clap_event_midi {
                    header: header(size_of::<clap_event_midi>(), time, CLAP_EVENT_MIDI),
                    port_index: 0,
                    // A note on of velocity zero would mean off.
                    data: [status, key.min(127), loud.max(u8::from(status == 0x90))],
                });
            }
            Self::Note(clap_event_note {
                header: header(size_of::<clap_event_note>(), time, event_type),
                note_id: -1,
                port_index: 0,
                channel: 0,
                key: i16::from(key.min(127)),
                velocity: velocity.clamp(0.0, 1.0),
            })
        };
        match *event {
            Event::NoteOn {
                time,
                key,
                velocity,
            } => note(time, CLAP_EVENT_NOTE_ON, key, velocity),
            Event::NoteOff {
                time,
                key,
                velocity,
            } => note(time, CLAP_EVENT_NOTE_OFF, key, velocity),
            Event::Param { time, id, value } => Self::Param(clap_event_param_value {
                header: header(
                    size_of::<clap_event_param_value>(),
                    time,
                    CLAP_EVENT_PARAM_VALUE,
                ),
                param_id: id,
                cookie: std::ptr::null_mut(),
                note_id: -1,
                port_index: -1,
                channel: -1,
                key: -1,
                value,
            }),
        }
    }

    fn header(&self) -> *const clap_event_header {
        match self {
            Self::Note(e) => std::ptr::from_ref(e).cast(),
            Self::Midi(e) => std::ptr::from_ref(e).cast(),
            Self::Param(e) => std::ptr::from_ref(e).cast(),
        }
    }
}

unsafe extern "C" fn events_size(list: *const clap_input_events) -> u32 {
    // SAFETY: `ctx` is the `Vec<Raw>` of the running `process` call.
    let events = unsafe { &*(*list).ctx.cast::<Vec<Raw>>() };
    events.len() as u32
}

unsafe extern "C" fn events_get(
    list: *const clap_input_events,
    index: u32,
) -> *const clap_event_header {
    // SAFETY: as in `events_size`.
    let events = unsafe { &*(*list).ctx.cast::<Vec<Raw>>() };
    events
        .get(index as usize)
        .map_or(std::ptr::null(), Raw::header)
}

/// Changes the plug-in makes on its own are accepted and, for now, not kept.
unsafe extern "C" fn events_push(
    _list: *const clap_output_events,
    _event: *const clap_event_header,
) -> bool {
    true
}

struct Writer {
    bytes: Vec<u8>,
}

unsafe extern "C" fn stream_write(
    stream: *const clap_ostream,
    buffer: *const c_void,
    size: u64,
) -> i64 {
    // SAFETY: `ctx` is the `Writer` of the running `save` call.
    let writer = unsafe { &mut *(*stream).ctx.cast::<Writer>() };
    let Ok(size) = usize::try_from(size) else {
        return -1;
    };
    if buffer.is_null() || size > MAX_STATE.saturating_sub(writer.bytes.len()) {
        return -1;
    }
    // SAFETY: the plug-in says `buffer` holds `size` bytes.
    let data = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), size) };
    writer.bytes.extend_from_slice(data);
    size as i64
}

struct Reader<'a> {
    rest: &'a [u8],
}

unsafe extern "C" fn stream_read(
    stream: *const clap_istream,
    buffer: *mut c_void,
    size: u64,
) -> i64 {
    // SAFETY: `ctx` is the `Reader` of the running `load` call.
    let reader = unsafe { &mut *(*stream).ctx.cast::<Reader<'_>>() };
    if buffer.is_null() {
        return -1;
    }
    let n = usize::try_from(size)
        .unwrap_or(usize::MAX)
        .min(reader.rest.len());
    let (head, tail) = reader.rest.split_at(n);
    // SAFETY: the plug-in says `buffer` has room for `size` bytes and `n` is no more.
    unsafe { std::ptr::copy_nonoverlapping(head.as_ptr(), buffer.cast::<u8>(), n) };
    reader.rest = tail;
    n as i64
}

/// A plug-in that has been created and initialised.
pub struct Instance {
    plugin: *const clap_plugin,
    descriptor: Descriptor,
    ports: Ports,
    activation: Option<Activation>,
    inputs: Vec<Vec<f32>>,
    outputs: Vec<Vec<f32>>,
    /// Dropped after the plug-in is destroyed, which may still call the host.
    host: Box<Host>,
    _loaded: Rc<Loaded>,
}

impl std::fmt::Debug for Instance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Instance")
            .field("id", &self.descriptor.id)
            .finish_non_exhaustive()
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        self.deactivate();
        // SAFETY: the plug-in is inactive and is not used again.
        unsafe {
            if let Some(destroy) = (*self.plugin).destroy {
                destroy(self.plugin);
            }
        }
    }
}

impl Instance {
    /// Create the plug-in `id` of a library.
    pub fn create(library: &Library, id: &str) -> Result<Self, Error> {
        let descriptor = library
            .descriptors()
            .into_iter()
            .find(|d| d.id == id)
            .ok_or_else(|| Error(format!("the file has no plug-in {id:?}")))?;
        let mut host = Box::new(Host {
            raw: clap_host {
                clap_version: CLAP_VERSION,
                host_data: std::ptr::null_mut(),
                name: c"Onda".as_ptr(),
                vendor: c"Nodalia".as_ptr(),
                url: c"https://getnodalia.com".as_ptr(),
                version: c"0.1".as_ptr(),
                get_extension: Some(host_extension),
                request_restart: Some(host_request_restart),
                request_process: Some(host_ignore),
                request_callback: Some(host_request_callback),
            },
            requests: Requests::default(),
        });
        host.raw.host_data = (&raw const host.requests).cast_mut().cast();
        let c_id = c_string(id)?;
        let factory = library.factory();
        // SAFETY: the factory is valid while the library is loaded.
        let create = unsafe { (*factory).create_plugin }
            .ok_or_else(|| Error("the factory cannot create plug-ins".to_owned()))?;
        // SAFETY: the host outlives the plug-in and the id is NUL-terminated.
        let plugin = unsafe { create(factory, &raw const host.raw, c_id.as_ptr()) };
        if plugin.is_null() {
            return err(format!("{id} could not be created"));
        }
        let mut instance = Self {
            plugin,
            descriptor,
            ports: Ports::default(),
            activation: None,
            inputs: Vec::new(),
            outputs: Vec::new(),
            host,
            _loaded: library.loaded(),
        };
        // SAFETY: a fresh plug-in is initialised once before any other call.
        let ok = unsafe { (*plugin).init.is_some_and(|init| init(plugin)) };
        if !ok {
            return err(format!("{id} failed to start"));
        }
        instance.ports = instance.read_ports()?;
        instance.main_thread();
        Ok(instance)
    }

    pub fn descriptor(&self) -> &Descriptor {
        &self.descriptor
    }

    pub fn ports(&self) -> &Ports {
        &self.ports
    }

    /// True once if the plug-in asked to be deactivated and activated again.
    pub fn take_restart(&self) -> bool {
        self.host.requests.restart.swap(false, Ordering::AcqRel)
    }

    /// The plug-in's table for an extension, if it has it.
    ///
    /// # Safety
    /// `T` is the struct the ABI defines for `id`.
    unsafe fn extension<T>(&self, id: &std::ffi::CStr) -> Option<&T> {
        // SAFETY: the plug-in is valid; the result lives as long as it does.
        unsafe {
            let get = (*self.plugin).get_extension?;
            get(self.plugin, id.as_ptr()).cast::<T>().as_ref()
        }
    }

    fn main_thread(&mut self) {
        if self.host.requests.callback.swap(false, Ordering::AcqRel) {
            // SAFETY: the plug-in asked for this call on the main thread.
            unsafe {
                if let Some(f) = (*self.plugin).on_main_thread {
                    f(self.plugin);
                }
            }
        }
    }

    fn read_ports(&self) -> Result<Ports, Error> {
        let mut ports = Ports::default();
        // SAFETY: the id and the struct belong together.
        let audio = unsafe { self.extension::<clap_plugin_audio_ports>(CLAP_EXT_AUDIO_PORTS) };
        if let Some(audio) = audio
            && let (Some(count), Some(get)) = (audio.count, audio.get)
        {
            for is_input in [true, false] {
                // SAFETY: a main-thread call on a live plug-in.
                let n = unsafe { count(self.plugin, is_input) };
                if n > MAX_PORTS {
                    return err("the plug-in has too many audio ports");
                }
                for i in 0..n {
                    // SAFETY: the struct is plain data, valid when zeroed.
                    let mut info: clap_audio_port_info = unsafe { std::mem::zeroed() };
                    // SAFETY: `i` is below the count and `info` is writable.
                    if !unsafe { get(self.plugin, i, is_input, &raw mut info) } {
                        return err("the plug-in could not describe an audio port");
                    }
                    if info.channel_count > MAX_CHANNELS {
                        return err("an audio port has too many channels");
                    }
                    let list = if is_input {
                        &mut ports.inputs
                    } else {
                        &mut ports.outputs
                    };
                    list.push(info.channel_count);
                }
            }
        }
        // SAFETY: the id and the struct belong together.
        let notes = unsafe { self.extension::<clap_plugin_note_ports>(CLAP_EXT_NOTE_PORTS) };
        if let Some(notes) = notes
            && let Some(count) = notes.count
        {
            // SAFETY: a main-thread call on a live plug-in.
            ports.note_inputs = unsafe { count(self.plugin, true) }.min(MAX_PORTS);
            if ports.note_inputs > 0
                && let Some(get) = notes.get
            {
                // SAFETY: the struct is plain data, valid when zeroed.
                let mut info: clap_note_port_info = unsafe { std::mem::zeroed() };
                // SAFETY: port 0 exists and `info` is writable.
                if unsafe { get(self.plugin, 0, true, &raw mut info) } {
                    let dialects = info.supported_dialects;
                    ports.midi_only = dialects & CLAP_NOTE_DIALECT_CLAP == 0
                        && dialects & CLAP_NOTE_DIALECT_MIDI != 0;
                }
            }
        }
        Ok(ports)
    }

    fn params_extension(&self) -> Option<&clap_plugin_params> {
        // SAFETY: the id and the struct belong together.
        unsafe { self.extension(CLAP_EXT_PARAMS) }
    }

    /// The parameters, skipping any with a range that makes no sense.
    pub fn params(&self) -> Vec<Param> {
        let Some(ext) = self.params_extension() else {
            return Vec::new();
        };
        let (Some(count), Some(get_info)) = (ext.count, ext.get_info) else {
            return Vec::new();
        };
        // SAFETY: a main-thread call on a live plug-in.
        let n = unsafe { count(self.plugin) }.min(MAX_PARAMS);
        (0..n)
            .filter_map(|i| {
                // SAFETY: the struct is plain data, valid when zeroed.
                let mut info: clap_param_info = unsafe { std::mem::zeroed() };
                // SAFETY: `i` is below the count and `info` is writable.
                if !unsafe { get_info(self.plugin, i, &raw mut info) } {
                    return None;
                }
                let (min, max, default) = (info.min_value, info.max_value, info.default_value);
                if !(min.is_finite() && max.is_finite() && default.is_finite() && min <= max) {
                    return None;
                }
                Some(Param {
                    id: info.id,
                    name: name(&info.name),
                    module: name(&info.module),
                    min,
                    max,
                    default: default.clamp(min, max),
                    stepped: info.flags & CLAP_PARAM_IS_STEPPED != 0,
                    automatable: info.flags & CLAP_PARAM_IS_AUTOMATABLE != 0,
                    hidden: info.flags & CLAP_PARAM_IS_HIDDEN != 0,
                    readonly: info.flags & CLAP_PARAM_IS_READONLY != 0,
                })
            })
            .filter(|p| p.id != CLAP_INVALID_ID)
            .collect()
    }

    /// A parameter's current value.
    pub fn value(&self, id: u32) -> Option<f64> {
        let get = self.params_extension()?.get_value?;
        let mut value = 0.0;
        // SAFETY: `value` is writable.
        let ok = unsafe { get(self.plugin, id, &raw mut value) };
        (ok && value.is_finite()).then_some(value)
    }

    /// How the plug-in writes a value, such as `-6.0 dB`.
    pub fn text(&self, id: u32, value: f64) -> Option<String> {
        let to_text = self.params_extension()?.value_to_text?;
        let mut buffer = [0 as c_char; CLAP_NAME_SIZE];
        // SAFETY: the buffer's size is passed with it.
        let ok = unsafe {
            to_text(
                self.plugin,
                id,
                value,
                buffer.as_mut_ptr(),
                CLAP_NAME_SIZE as u32,
            )
        };
        ok.then(|| name(&buffer))
    }

    /// The plug-in's settings, to keep in the project.
    pub fn save_state(&mut self) -> Result<Vec<u8>, Error> {
        // SAFETY: the id and the struct belong together.
        let state = unsafe { self.extension::<clap_plugin_state>(CLAP_EXT_STATE) };
        let Some(save) = state.and_then(|s| s.save) else {
            return Ok(Vec::new());
        };
        let mut writer = Writer { bytes: Vec::new() };
        let stream = clap_ostream {
            ctx: (&raw mut writer).cast(),
            write: Some(stream_write),
        };
        // SAFETY: the stream and its writer live through the call.
        if !unsafe { save(self.plugin, &raw const stream) } {
            return err("the plug-in could not save its settings");
        }
        self.main_thread();
        Ok(writer.bytes)
    }

    /// Restore settings saved by [`Instance::save_state`].
    pub fn load_state(&mut self, bytes: &[u8]) -> Result<(), Error> {
        // SAFETY: the id and the struct belong together.
        let state = unsafe { self.extension::<clap_plugin_state>(CLAP_EXT_STATE) };
        let Some(load) = state.and_then(|s| s.load) else {
            return err("the plug-in does not load settings");
        };
        let mut reader = Reader { rest: bytes };
        let stream = clap_istream {
            ctx: (&raw mut reader).cast(),
            read: Some(stream_read),
        };
        // SAFETY: the stream and its reader live through the call.
        if !unsafe { load(self.plugin, &raw const stream) } {
            return err("the plug-in could not load its settings");
        }
        self.main_thread();
        Ok(())
    }

    /// Make the plug-in ready to process blocks of up to `max_frames`.
    pub fn activate(&mut self, activation: Activation) -> Result<(), Error> {
        let Activation {
            sample_rate,
            max_frames,
        } = activation;
        if !(1_000.0..=768_000.0).contains(&sample_rate) {
            return err("the sample rate is out of range");
        }
        if max_frames == 0 || max_frames > MAX_FRAMES {
            return err("the block size is out of range");
        }
        self.deactivate();
        // SAFETY: an inactive plug-in is activated from the main thread.
        let ok = unsafe {
            (*self.plugin)
                .activate
                .is_some_and(|f| f(self.plugin, sample_rate, 1, max_frames))
        };
        if !ok {
            return err("the plug-in could not be activated");
        }
        // SAFETY: it is active; this thread now also plays the audio role.
        let ok = unsafe {
            (*self.plugin)
                .start_processing
                .is_some_and(|f| f(self.plugin))
        };
        if !ok {
            // SAFETY: active and not processing.
            unsafe {
                if let Some(f) = (*self.plugin).deactivate {
                    f(self.plugin);
                }
            }
            return err("the plug-in could not start processing");
        }
        let block = max_frames as usize;
        self.inputs = vec![vec![0.0; block]; self.ports.input_channels()];
        self.outputs = vec![vec![0.0; block]; self.ports.output_channels()];
        self.activation = Some(activation);
        self.main_thread();
        Ok(())
    }

    pub fn deactivate(&mut self) {
        if self.activation.take().is_none() {
            return;
        }
        // SAFETY: it is active and processing.
        unsafe {
            if let Some(f) = (*self.plugin).stop_processing {
                f(self.plugin);
            }
            if let Some(f) = (*self.plugin).deactivate {
                f(self.plugin);
            }
        }
    }

    /// The delay the plug-in adds, in samples. Valid once activated.
    pub fn latency(&self) -> u32 {
        let Some(activation) = self.activation else {
            return 0;
        };
        // SAFETY: the id and the struct belong together.
        let latency = unsafe { self.extension::<clap_plugin_latency>(CLAP_EXT_LATENCY) };
        let Some(get) = latency.and_then(|l| l.get) else {
            return 0;
        };
        // SAFETY: a main-thread call on an active plug-in. Ten seconds is beyond any look-ahead.
        unsafe { get(self.plugin) }.min((activation.sample_rate * 10.0) as u32)
    }

    /// Process one block. `inputs` and `outputs` hold every channel of every port, in port order.
    pub fn process(
        &mut self,
        frames: usize,
        inputs: &[Vec<f32>],
        outputs: &mut [Vec<f32>],
        events: &[Event],
        steady_time: u64,
    ) -> Result<(), Error> {
        let Some(activation) = self.activation else {
            return err("the plug-in is not active");
        };
        if frames == 0 || frames > activation.max_frames as usize {
            return err("the block is out of range");
        }
        if inputs.len() != self.inputs.len() || outputs.len() != self.outputs.len() {
            return err("the channel count does not match the plug-in's ports");
        }
        for (scratch, input) in self.inputs.iter_mut().zip(inputs) {
            let (Some(to), Some(from)) = (scratch.get_mut(..frames), input.get(..frames)) else {
                return err("an input channel is shorter than the block");
            };
            to.copy_from_slice(from);
        }
        for scratch in &mut self.outputs {
            scratch.fill(0.0);
        }
        let mut order: Vec<&Event> = events
            .iter()
            .filter(|e| (e.time() as usize) < frames)
            .collect();
        order.sort_by_key(|e| e.time());
        let midi = self.ports.midi_only;
        let mut raw: Vec<Raw> = order.into_iter().map(|e| Raw::new(e, midi)).collect();
        let in_events = clap_input_events {
            ctx: (&raw mut raw).cast(),
            size: Some(events_size),
            get: Some(events_get),
        };
        let out_events = clap_output_events {
            ctx: std::ptr::null_mut(),
            try_push: Some(events_push),
        };
        let mut in_pointers: Vec<*mut f32> =
            self.inputs.iter_mut().map(|c| c.as_mut_ptr()).collect();
        let mut out_pointers: Vec<*mut f32> =
            self.outputs.iter_mut().map(|c| c.as_mut_ptr()).collect();
        let in_buffers = buffers(&self.ports.inputs, &mut in_pointers);
        let mut out_buffers = buffers(&self.ports.outputs, &mut out_pointers);
        let process = clap_process {
            steady_time: i64::try_from(steady_time).unwrap_or(-1),
            frames_count: frames as u32,
            transport: std::ptr::null(),
            audio_inputs: in_buffers.as_ptr(),
            audio_outputs: out_buffers.as_mut_ptr(),
            audio_inputs_count: in_buffers.len() as u32,
            audio_outputs_count: out_buffers.len() as u32,
            in_events: &raw const in_events,
            out_events: &raw const out_events,
        };
        // SAFETY: the plug-in is processing; every pointer in `process` is live until it returns,
        // and each channel holds at least `frames` samples.
        let status = unsafe {
            (*self.plugin)
                .process
                .map(|f| f(self.plugin, &raw const process))
        };
        if status.is_none_or(|s| s == CLAP_PROCESS_ERROR) {
            return err("the plug-in failed while processing");
        }
        for (out, scratch) in outputs.iter_mut().zip(&self.outputs) {
            out.clear();
            out.extend(
                scratch
                    .iter()
                    .take(frames)
                    .map(|x| if x.is_finite() { *x } else { 0.0 }),
            );
        }
        self.main_thread();
        Ok(())
    }
}

/// One buffer per port over consecutive channel pointers.
fn buffers(ports: &[u32], pointers: &mut [*mut f32]) -> Vec<clap_audio_buffer> {
    let mut rest = pointers;
    ports
        .iter()
        .map(|&channels| {
            let take = (channels as usize).min(rest.len());
            let (head, tail) = std::mem::take(&mut rest).split_at_mut(take);
            rest = tail;
            clap_audio_buffer {
                data32: head.as_mut_ptr(),
                data64: std::ptr::null_mut(),
                channel_count: take as u32,
                latency: 0,
                constant_mask: 0,
            }
        })
        .collect()
}
