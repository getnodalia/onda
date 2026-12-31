// SPDX-License-Identifier: MIT OR Apache-2.0
//! Two tiny CLAP plug-ins for Onda's tests: a stereo gain and a tone that sounds at a note's
//! velocity while the note is held. The gain crashes on a signal over 1000.

#![allow(unsafe_code, non_upper_case_globals)]

use std::cell::Cell;
use std::ffi::{CStr, c_char, c_void};

use onda_clap::ffi::*;

struct Sync_<T>(T);
// SAFETY: the statics hold pointers to other statics and are never written.
unsafe impl<T> Sync for Sync_<T> {}

const fn list<const N: usize>(items: [&'static CStr; N]) -> [*const c_char; 3] {
    let mut out = [std::ptr::null(); 3];
    let mut i = 0;
    while i < N && i < 2 {
        out[i] = items[i].as_ptr();
        i += 1;
    }
    out
}

static GAIN_FEATURES: Sync_<[*const c_char; 3]> = Sync_(list([c"audio-effect", c"stereo"]));
static TONE_FEATURES: Sync_<[*const c_char; 3]> = Sync_(list([c"instrument", c"stereo"]));

const fn descriptor(
    id: &'static CStr,
    name: &'static CStr,
    features: *const *const c_char,
) -> clap_plugin_descriptor {
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: id.as_ptr(),
        name: name.as_ptr(),
        vendor: c"Nodalia".as_ptr(),
        url: std::ptr::null(),
        manual_url: std::ptr::null(),
        support_url: std::ptr::null(),
        version: c"1.0".as_ptr(),
        description: c"A test plug-in".as_ptr(),
        features,
    }
}

static GAIN: Sync_<clap_plugin_descriptor> = Sync_(descriptor(
    c"dev.getnodalia.test.gain",
    c"Test Gain",
    GAIN_FEATURES.0.as_ptr(),
));
static TONE: Sync_<clap_plugin_descriptor> = Sync_(descriptor(
    c"dev.getnodalia.test.tone",
    c"Test Tone",
    TONE_FEATURES.0.as_ptr(),
));

struct Plug {
    raw: clap_plugin,
    tone: bool,
    gain: Cell<f64>,
    level: Cell<f64>,
}

/// # Safety
/// `plugin` was made by `create`.
unsafe fn plug<'a>(plugin: *const clap_plugin) -> &'a Plug {
    // SAFETY: `plugin_data` points at the boxed `Plug`.
    unsafe { &*(*plugin).plugin_data.cast::<Plug>() }
}

unsafe extern "C" fn yes(_plugin: *const clap_plugin) -> bool {
    true
}

unsafe extern "C" fn nothing(_plugin: *const clap_plugin) {}

unsafe extern "C" fn activate(
    _plugin: *const clap_plugin,
    _rate: f64,
    _min: u32,
    _max: u32,
) -> bool {
    true
}

unsafe extern "C" fn destroy(plugin: *const clap_plugin) {
    // SAFETY: the host destroys a plug-in once.
    unsafe {
        drop(Box::from_raw((*plugin).plugin_data.cast::<Plug>()));
    }
}

unsafe extern "C" fn process(plugin: *const clap_plugin, process: *const clap_process) -> i32 {
    // SAFETY: the host passes buffers that match the ports, for the block's length.
    unsafe {
        let state = plug(plugin);
        let p = &*process;
        let events = &*p.in_events;
        let (Some(size), Some(get)) = (events.size, events.get) else {
            return CLAP_PROCESS_ERROR;
        };
        let count = size(p.in_events);
        let mut next = 0;
        let output = &*p.audio_outputs;
        for i in 0..p.frames_count {
            while next < count {
                let header = get(p.in_events, next);
                if (*header).time > i {
                    break;
                }
                match (*header).event_type {
                    CLAP_EVENT_PARAM_VALUE => {
                        state
                            .gain
                            .set((*header.cast::<clap_event_param_value>()).value);
                    }
                    CLAP_EVENT_NOTE_ON => {
                        state
                            .level
                            .set((*header.cast::<clap_event_note>()).velocity);
                    }
                    CLAP_EVENT_NOTE_OFF => state.level.set(0.0),
                    _ => {}
                }
                next += 1;
            }
            for channel in 0..output.channel_count as usize {
                let to = (*output.data32.add(channel)).add(i as usize);
                *to = if state.tone {
                    state.level.get() as f32
                } else {
                    let from = (*(*p.audio_inputs).data32.add(channel)).add(i as usize);
                    // A signal no music has makes the gain crash, for tests of what happens then.
                    if (*from).abs() > 1_000.0 {
                        std::process::abort();
                    }
                    *from * state.gain.get() as f32
                };
            }
        }
    }
    1
}

/// Copy a name into a fixed field.
fn set(field: &mut [c_char], text: &str) {
    for (to, from) in field.iter_mut().zip(text.bytes().chain(std::iter::once(0))) {
        *to = from as c_char;
    }
}

unsafe extern "C" fn port_count(plugin: *const clap_plugin, is_input: bool) -> u32 {
    // SAFETY: the host calls this on our plug-in.
    let tone = unsafe { plug(plugin) }.tone;
    u32::from(!(is_input && tone))
}

unsafe extern "C" fn port_get(
    _plugin: *const clap_plugin,
    index: u32,
    _is_input: bool,
    info: *mut clap_audio_port_info,
) -> bool {
    // SAFETY: the host passes a writable struct.
    let info = unsafe { &mut *info };
    info.id = 0;
    set(&mut info.name, "Main");
    info.channel_count = 2;
    info.flags = 1;
    info.in_place_pair = CLAP_INVALID_ID;
    index == 0
}

unsafe extern "C" fn note_count(plugin: *const clap_plugin, is_input: bool) -> u32 {
    // SAFETY: the host calls this on our plug-in.
    let tone = unsafe { plug(plugin) }.tone;
    u32::from(is_input && tone)
}

unsafe extern "C" fn note_get(
    _plugin: *const clap_plugin,
    _index: u32,
    _is_input: bool,
    _info: *mut clap_note_port_info,
) -> bool {
    false
}

unsafe extern "C" fn param_count(plugin: *const clap_plugin) -> u32 {
    // SAFETY: the host calls this on our plug-in.
    let tone = unsafe { plug(plugin) }.tone;
    u32::from(!tone)
}

unsafe extern "C" fn param_info(
    _plugin: *const clap_plugin,
    index: u32,
    info: *mut clap_param_info,
) -> bool {
    // SAFETY: the host passes a writable struct.
    let info = unsafe { &mut *info };
    info.id = 7;
    info.flags = CLAP_PARAM_IS_AUTOMATABLE;
    set(&mut info.name, "Gain");
    info.min_value = 0.0;
    info.max_value = 2.0;
    info.default_value = 1.0;
    index == 0
}

unsafe extern "C" fn param_value(plugin: *const clap_plugin, id: u32, out: *mut f64) -> bool {
    // SAFETY: the host calls this on our plug-in with a writable value.
    unsafe {
        *out = plug(plugin).gain.get();
    }
    id == 7
}

unsafe extern "C" fn value_to_text(
    _plugin: *const clap_plugin,
    _id: u32,
    value: f64,
    out: *mut c_char,
    capacity: u32,
) -> bool {
    // SAFETY: the host says `out` holds `capacity` bytes.
    let out = unsafe { std::slice::from_raw_parts_mut(out, capacity as usize) };
    set(out, &format!("x{value:.2}"));
    true
}

unsafe extern "C" fn save(plugin: *const clap_plugin, stream: *const clap_ostream) -> bool {
    // SAFETY: the host passes a working stream.
    unsafe {
        let bytes = plug(plugin).gain.get().to_le_bytes();
        (*stream)
            .write
            .is_some_and(|w| w(stream, bytes.as_ptr().cast(), 8) == 8)
    }
}

unsafe extern "C" fn load(plugin: *const clap_plugin, stream: *const clap_istream) -> bool {
    let mut bytes = [0u8; 8];
    // SAFETY: the host passes a working stream; eight bytes fit.
    unsafe {
        let read = (*stream)
            .read
            .map(|r| r(stream, bytes.as_mut_ptr().cast(), 8));
        if read != Some(8) {
            return false;
        }
        plug(plugin).gain.set(f64::from_le_bytes(bytes));
    }
    true
}

static AUDIO_PORTS: clap_plugin_audio_ports = clap_plugin_audio_ports {
    count: Some(port_count),
    get: Some(port_get),
};
static NOTE_PORTS: clap_plugin_note_ports = clap_plugin_note_ports {
    count: Some(note_count),
    get: Some(note_get),
};
static PARAMS: clap_plugin_params = clap_plugin_params {
    count: Some(param_count),
    get_info: Some(param_info),
    get_value: Some(param_value),
    value_to_text: Some(value_to_text),
    text_to_value: None,
    flush: None,
};
static STATE: clap_plugin_state = clap_plugin_state {
    save: Some(save),
    load: Some(load),
};

unsafe extern "C" fn extension(_plugin: *const clap_plugin, id: *const c_char) -> *const c_void {
    // SAFETY: the host passes a NUL-terminated id.
    let id = unsafe { CStr::from_ptr(id) };
    if id == CLAP_EXT_AUDIO_PORTS {
        (&raw const AUDIO_PORTS).cast()
    } else if id == CLAP_EXT_NOTE_PORTS {
        (&raw const NOTE_PORTS).cast()
    } else if id == CLAP_EXT_PARAMS {
        (&raw const PARAMS).cast()
    } else if id == CLAP_EXT_STATE {
        (&raw const STATE).cast()
    } else {
        std::ptr::null()
    }
}

unsafe extern "C" fn count(_factory: *const clap_plugin_factory) -> u32 {
    2
}

unsafe extern "C" fn describe(
    _factory: *const clap_plugin_factory,
    index: u32,
) -> *const clap_plugin_descriptor {
    match index {
        0 => &raw const GAIN.0,
        1 => &raw const TONE.0,
        _ => std::ptr::null(),
    }
}

unsafe extern "C" fn create(
    _factory: *const clap_plugin_factory,
    _host: *const clap_host,
    id: *const c_char,
) -> *const clap_plugin {
    // SAFETY: the host passes a NUL-terminated id.
    let id = unsafe { CStr::from_ptr(id) };
    let (desc, tone) = if id.to_bytes().ends_with(b".gain") {
        (&raw const GAIN.0, false)
    } else {
        (&raw const TONE.0, true)
    };
    let mut boxed = Box::new(Plug {
        raw: clap_plugin {
            desc,
            plugin_data: std::ptr::null_mut(),
            init: Some(yes),
            destroy: Some(destroy),
            activate: Some(activate),
            deactivate: Some(nothing),
            start_processing: Some(yes),
            stop_processing: Some(nothing),
            reset: Some(nothing),
            process: Some(process),
            get_extension: Some(extension),
            on_main_thread: Some(nothing),
        },
        tone,
        gain: Cell::new(1.0),
        level: Cell::new(0.0),
    });
    boxed.raw.plugin_data = (&raw mut *boxed).cast();
    let plug = Box::into_raw(boxed);
    // SAFETY: just made from a box.
    unsafe { &raw const (*plug).raw }
}

static FACTORY: clap_plugin_factory = clap_plugin_factory {
    get_plugin_count: Some(count),
    get_plugin_descriptor: Some(describe),
    create_plugin: Some(create),
};

unsafe extern "C" fn init(_path: *const c_char) -> bool {
    // Plug-ins print things; the scanner must not be confused by it.
    println!("test plug-in starting");
    true
}

unsafe extern "C" fn factory(id: *const c_char) -> *const c_void {
    // SAFETY: the host passes a NUL-terminated id.
    if unsafe { CStr::from_ptr(id) } == CLAP_PLUGIN_FACTORY_ID {
        (&raw const FACTORY).cast()
    } else {
        std::ptr::null()
    }
}

#[unsafe(no_mangle)]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry {
    clap_version: CLAP_VERSION,
    init: Some(init),
    deinit: None,
    get_factory: Some(factory),
};
