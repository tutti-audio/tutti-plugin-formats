//! A small CLAP plugin that records what its host sent, as an independent witness for `tutti-clap`'s tests.
//!
//! It depends on `clap-sys` and std only. The plugin exports `clap_entry` with three descriptors (an
//! instrument with one stereo output, an effect with stereo in and out, and one whose name is not UTF-8), and
//! a handful of C functions the test calls on the same image the host loaded:
//!
//! - [`tutti_test_take_record`] pops the oldest [`Record`] of what the host did;
//! - [`tutti_test_counts`] reads how often the entry's `init` and `deinit` ran;
//! - [`tutti_test_set_mode`], [`tutti_test_set_status`] and [`tutti_test_set_fail_activate`] script the plugin;
//! - [`tutti_test_host_call`] makes an instance call the host from the calling thread.
//!
//! Each test copies the library to a path of its own and loads the copy, so every test has an image, and so
//! the globals below, to itself.
#![allow(
    missing_docs,
    reason = "a test witness: the records and kinds are named for what they hold"
)]
#![allow(
    clippy::undocumented_unsafe_blocks,
    clippy::missing_safety_doc,
    clippy::missing_panics_doc,
    reason = "the plugin stands in for a third party's: every function is the C ABI of CLAP, which is its contract"
)]

use std::collections::VecDeque;
use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Condvar, Mutex};

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::{
    CLAP_CORE_EVENT_SPACE_ID, CLAP_EVENT_MIDI, CLAP_EVENT_MIDI_SYSEX, CLAP_EVENT_MIDI2,
    CLAP_EVENT_NOTE_EXPRESSION, CLAP_EVENT_NOTE_ON, CLAP_EVENT_PARAM_GESTURE_BEGIN,
    CLAP_EVENT_PARAM_GESTURE_END, CLAP_EVENT_PARAM_MOD, CLAP_EVENT_PARAM_VALUE,
    CLAP_EVENT_TRANSPORT, clap_event_header, clap_event_midi, clap_event_midi_sysex,
    clap_event_midi2, clap_event_note, clap_event_note_expression, clap_event_param_gesture,
    clap_event_param_mod, clap_event_param_value, clap_event_transport, clap_output_events,
};
use clap_sys::ext::audio_ports::{
    CLAP_AUDIO_PORT_IS_MAIN, CLAP_AUDIO_PORT_SUPPORTS_64BITS, CLAP_EXT_AUDIO_PORTS,
    CLAP_PORT_STEREO, clap_audio_port_info, clap_plugin_audio_ports,
};
use clap_sys::ext::log::{CLAP_EXT_LOG, CLAP_LOG_WARNING, clap_host_log};
use clap_sys::ext::thread_check::{CLAP_EXT_THREAD_CHECK, clap_host_thread_check};
use clap_sys::factory::plugin_factory::{CLAP_PLUGIN_FACTORY_ID, clap_plugin_factory};
use clap_sys::host::clap_host;
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::{clap_plugin, clap_plugin_descriptor};
use clap_sys::process::{CLAP_PROCESS_CONTINUE, clap_process, clap_process_status};
use clap_sys::version::CLAP_VERSION;

/// One thing the host did, or the plugin saw. Fixed-size so a test reads it across the C ABI.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Record {
    /// What happened: one of the `kind` constants.
    pub kind: u32,
    /// The serial of the instance it happened to (1-based), or 0 for the entry.
    pub instance: u32,
    /// Integers, by kind.
    pub i: [i64; 10],
    /// Floats, by kind.
    pub f: [f64; 2],
}

/// The values of [`Record::kind`].
pub mod kind {
    /// The entry's `init`: `i[0]` is 1 if it returned true.
    pub const ENTRY_INIT: u32 = 1;
    /// The entry's `deinit`.
    pub const ENTRY_DEINIT: u32 = 2;
    /// The entry's `get_factory`.
    pub const GET_FACTORY: u32 = 3;
    /// The factory's `create_plugin`: `i[0]` the descriptor index (-1: no such id).
    pub const CREATE: u32 = 4;
    /// A plugin's `init`: `i[0]` thread-check present, `i[1]` its `is_main_thread`, `i[2]` log present.
    pub const PLUGIN_INIT: u32 = 5;
    /// A plugin's `destroy`.
    pub const DESTROY: u32 = 6;
    /// `activate`: `f[0]` the rate, `i[0]` min and `i[1]` max frames.
    pub const ACTIVATE: u32 = 7;
    /// `deactivate`.
    pub const DEACTIVATE: u32 = 8;
    /// `start_processing`.
    pub const START: u32 = 9;
    /// `stop_processing`.
    pub const STOP: u32 = 10;
    /// `reset`.
    pub const RESET: u32 = 11;
    /// `process`: `i[0]` frames, `i[1]` steady time, `i[2]` input buffers, `i[3]` output buffers, `i[4]`
    /// transport non-null, `i[5]` the host's `is_audio_thread`, `i[6]` its `is_main_thread`, `i[7]` the
    /// input event count, `i[8]` out events non-null.
    pub const PROCESS: u32 = 12;
    /// An audio buffer: `i[0]` is-input, `i[1]` port, `i[2]` channels, `i[3]` latency, `i[4]` constant mask,
    /// `i[5]` `data32`, `i[6]` `data64`.
    pub const BUFFER: u32 = 13;
    /// One channel of a buffer: `i[0]` is-input, `i[1]` port, `i[2]` channel, `i[3]` its pointer, `i[4]` 1 if
    /// 64-bit; `f[0]` its first sample, `f[1]` its last, as on entry.
    pub const CHANNEL: u32 = 14;
    /// An input event: `i[0]` type, `i[1]` time, `i[2]` flags, `i[3]` space, `i[4]` size, then by type.
    pub const EVENT: u32 = 15;
    /// The `process.transport` struct: `i[0]` flags, `i[1]` song pos beats, `i[2]` song pos seconds, `i[3]`
    /// loop start beats, `i[4]` bar start, `i[5]` bar number, `i[6]` `num << 16 | denom`; `f[0]` tempo.
    pub const TRANSPORT: u32 = 16;
    /// `on_main_thread`.
    pub const ON_MAIN_THREAD: u32 = 17;
    /// The result of one `try_push` the plugin made: `i[0]` accepted, `i[1]` its ordinal.
    pub const PUSH_RESULT: u32 = 18;
    /// `process` returned (after any blocking): the last record of a block.
    pub const PROCESS_DONE: u32 = 19;
}

/// Event fields in [`kind::EVENT`] records, by type.
pub mod slot {
    /// `note_id` (or `param_id` for a param event).
    pub const ID: usize = 5;
    /// `port_index`.
    pub const PORT: usize = 6;
    /// `channel`.
    pub const CHANNEL: usize = 7;
    /// `key`.
    pub const KEY: usize = 8;
    /// A param event's cookie, or a note expression's id.
    pub const EXTRA: usize = 9;
}

/// Modes of [`tutti_test_set_mode`].
pub mod mode {
    /// The plugin pushes valid output events in `process`.
    pub const PUSH_OUT: u32 = 1;
    /// The plugin pushes events the host must refuse (a velocity of 2, an event before the last).
    pub const PUSH_BAD: u32 = 2;
    /// The plugin calls the host's `log` in `process`.
    pub const LOG_IN_PROCESS: u32 = 4;
    /// The plugin sets the constant mask of its output in its first block only, and leaves it alone after.
    pub const MASK_ONCE: u32 = 8;
    /// The plugin records nothing and allocates nothing in `process`.
    pub const QUIET: u32 = 16;
    /// The plugin calls the host's `request_callback` in `process`.
    pub const CALLBACK_IN_PROCESS: u32 = 32;
    /// `process` signals the gate and blocks until it is released (see [`super::tutti_test_gate`]).
    pub const BLOCK: u32 = 64;
}

/// Operations of [`tutti_test_host_call`].
pub mod op {
    pub const REQUEST_RESTART: u32 = 1;
    pub const REQUEST_PROCESS: u32 = 2;
    pub const REQUEST_CALLBACK: u32 = 3;
    pub const IS_MAIN_THREAD: u32 = 4;
    pub const IS_AUDIO_THREAD: u32 = 5;
    pub const LOG: u32 = 6;
    /// `get_extension("clap.params")` is non-null.
    pub const HAS_PARAMS_EXT: u32 = 7;
    /// `get_extension("clap.thread-check")` is non-null.
    pub const HAS_THREAD_CHECK_EXT: u32 = 8;
}

/// The cookie the plugin puts on the param events it pushes.
pub const PLUGIN_COOKIE: usize = 0xC00C_1E00;
/// The text of the plugin's own log call.
pub const LOG_TEXT: &CStr = c"hello from the plugin";

static LOG: Mutex<VecDeque<Record>> = Mutex::new(VecDeque::new());
static HOSTS: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());
static INITS: AtomicU32 = AtomicU32::new(0);
static DEINITS: AtomicU32 = AtomicU32::new(0);
static SERIAL: AtomicU32 = AtomicU32::new(0);
static MODE: AtomicU32 = AtomicU32::new(0);
static STATUS: AtomicI32 = AtomicI32::new(CLAP_PROCESS_CONTINUE);
static FAIL_ACTIVATE: AtomicBool = AtomicBool::new(false);
static FAIL_START: AtomicBool = AtomicBool::new(false);
static MASK_USED: AtomicBool = AtomicBool::new(false);
/// Whether `process` has entered, and whether it may go on.
static GATE: Mutex<(bool, bool)> = Mutex::new((false, false));
static GATE_CHANGED: Condvar = Condvar::new();

fn record(r: Record) {
    if MODE.load(Ordering::SeqCst) & mode::QUIET != 0 {
        return;
    }
    LOG.lock().unwrap().push_back(r);
}

fn rec(kind: u32, instance: u32) -> Record {
    Record {
        kind,
        instance,
        ..Record::default()
    }
}

/// Pops the oldest record into `out`; false when there is none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_take_record(out: *mut Record) -> bool {
    match LOG.lock().unwrap().pop_front() {
        Some(r) => {
            unsafe { out.write(r) };
            true
        }
        None => false,
    }
}

/// Writes how often the entry's `init` and `deinit` ran.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_counts(inits: *mut u32, deinits: *mut u32) {
    unsafe {
        inits.write(INITS.load(Ordering::SeqCst));
        deinits.write(DEINITS.load(Ordering::SeqCst));
    }
}

/// Sets the [`mode`] bits the plugin acts on in `process`.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_mode(m: u32) {
    MODE.store(m, Ordering::SeqCst);
}

/// Sets the status `process` returns.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_status(s: i32) {
    STATUS.store(s, Ordering::SeqCst);
}

/// Makes `start_processing` return false (or true again).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_fail_start(fail: bool) {
    FAIL_START.store(fail, Ordering::SeqCst);
}

/// The gate of [`mode::BLOCK`]: 0 closes it and forgets that `process` entered, 1 waits until `process` has
/// entered, 2 lets it go on.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_gate(operation: u32) {
    let mut gate = GATE.lock().unwrap();
    match operation {
        0 => *gate = (false, false),
        1 => {
            while !gate.0 {
                gate = GATE_CHANGED.wait(gate).unwrap();
            }
        }
        _ => {
            gate.1 = true;
            GATE_CHANGED.notify_all();
        }
    }
}

/// Makes `activate` return false (or true again).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_fail_activate(fail: bool) {
    FAIL_ACTIVATE.store(fail, Ordering::SeqCst);
}

/// Calls the host as instance `serial`, on the calling thread. Returns the call's answer (0 or 1 for a
/// question), or -1 when there is no such instance or extension.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_host_call(serial: u32, operation: u32, arg: i64) -> i64 {
    let host = HOSTS
        .lock()
        .unwrap()
        .iter()
        .find(|(s, _)| *s == serial)
        .map(|(_, h)| *h as *const clap_host);
    let Some(host) = host else { return -1 };
    unsafe {
        let h = &*host;
        let thread_check = || {
            let ext = (h.get_extension.unwrap())(host, CLAP_EXT_THREAD_CHECK.as_ptr())
                as *const clap_host_thread_check;
            ext.as_ref()
        };
        match operation {
            op::REQUEST_RESTART => (h.request_restart.unwrap())(host),
            op::REQUEST_PROCESS => (h.request_process.unwrap())(host),
            op::REQUEST_CALLBACK => (h.request_callback.unwrap())(host),
            op::IS_MAIN_THREAD => {
                return thread_check().map_or(-1, |t| i64::from((t.is_main_thread.unwrap())(host)));
            }
            op::IS_AUDIO_THREAD => {
                return thread_check()
                    .map_or(-1, |t| i64::from((t.is_audio_thread.unwrap())(host)));
            }
            op::LOG => {
                let ext =
                    (h.get_extension.unwrap())(host, CLAP_EXT_LOG.as_ptr()) as *const clap_host_log;
                let Some(ext) = ext.as_ref() else { return -1 };
                (ext.log.unwrap())(host, arg as i32, LOG_TEXT.as_ptr());
            }
            op::HAS_PARAMS_EXT => {
                return i64::from(
                    !(h.get_extension.unwrap())(host, c"clap.params".as_ptr()).is_null(),
                );
            }
            op::HAS_THREAD_CHECK_EXT => return i64::from(thread_check().is_some()),
            _ => return -1,
        }
    }
    0
}

#[repr(C)]
struct Features([*const c_char; 3]);
// SAFETY: the pointers name `'static` C string literals.
unsafe impl Sync for Features {}

static INSTRUMENT_FEATURES: Features =
    Features([c"instrument".as_ptr(), c"stereo".as_ptr(), ptr::null()]);
static EFFECT_FEATURES: Features =
    Features([c"audio-effect".as_ptr(), c"stereo".as_ptr(), ptr::null()]);
static NO_FEATURES: Features = Features([ptr::null(), ptr::null(), ptr::null()]);

/// The id of the instrument descriptor.
pub const INSTRUMENT_ID: &CStr = c"tutti.test.instrument";
/// The id of the effect descriptor.
pub const EFFECT_ID: &CStr = c"tutti.test.effect";

static DESCRIPTORS: [clap_plugin_descriptor; 3] = [
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: INSTRUMENT_ID.as_ptr(),
        name: c"Test Instrument".as_ptr(),
        vendor: c"tutti".as_ptr(),
        url: ptr::null(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        version: c"1.0".as_ptr(),
        description: c"records what the host does".as_ptr(),
        features: INSTRUMENT_FEATURES.0.as_ptr(),
    },
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: EFFECT_ID.as_ptr(),
        name: c"Test Effect".as_ptr(),
        vendor: ptr::null(),
        url: c"https://example.invalid/effect".as_ptr(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        version: ptr::null(),
        description: ptr::null(),
        features: EFFECT_FEATURES.0.as_ptr(),
    },
    clap_plugin_descriptor {
        clap_version: CLAP_VERSION,
        id: c"tutti.test.bad-name".as_ptr(),
        // 0xFF is never UTF-8.
        name: c"bad\xFFname".as_ptr(),
        vendor: ptr::null(),
        url: ptr::null(),
        manual_url: ptr::null(),
        support_url: ptr::null(),
        version: ptr::null(),
        description: ptr::null(),
        features: NO_FEATURES.0.as_ptr(),
    },
];

static FACTORY: clap_plugin_factory = clap_plugin_factory {
    get_plugin_count: Some(factory_count),
    get_plugin_descriptor: Some(factory_descriptor),
    create_plugin: Some(factory_create),
};

unsafe extern "C" fn factory_count(_: *const clap_plugin_factory) -> u32 {
    DESCRIPTORS.len() as u32
}

unsafe extern "C" fn factory_descriptor(
    _: *const clap_plugin_factory,
    index: u32,
) -> *const clap_plugin_descriptor {
    DESCRIPTORS
        .get(index as usize)
        .map_or(ptr::null(), |d| d as *const _)
}

/// `clap_entry`: the object a host loads.
#[unsafe(no_mangle)]
pub static clap_entry: clap_plugin_entry = clap_plugin_entry {
    clap_version: CLAP_VERSION,
    init: Some(entry_init),
    deinit: Some(entry_deinit),
    get_factory: Some(entry_get_factory),
};

unsafe extern "C" fn entry_init(path: *const c_char) -> bool {
    // A path that names "refuse-init" makes the entry refuse, so a test can ask for that.
    let refuse = unsafe { CStr::from_ptr(path) }
        .to_string_lossy()
        .contains("refuse-init");
    let mut r = rec(kind::ENTRY_INIT, 0);
    r.i[0] = i64::from(!refuse);
    record(r);
    if !refuse {
        INITS.fetch_add(1, Ordering::SeqCst);
    }
    !refuse
}

unsafe extern "C" fn entry_deinit() {
    DEINITS.fetch_add(1, Ordering::SeqCst);
    record(rec(kind::ENTRY_DEINIT, 0));
}

unsafe extern "C" fn entry_get_factory(id: *const c_char) -> *const c_void {
    record(rec(kind::GET_FACTORY, 0));
    if unsafe { CStr::from_ptr(id) } == CLAP_PLUGIN_FACTORY_ID {
        (&raw const FACTORY).cast()
    } else {
        ptr::null()
    }
}

#[repr(C)]
struct Instance {
    clap: clap_plugin,
    host: *const clap_host,
    serial: u32,
    is_effect: bool,
}

unsafe extern "C" fn factory_create(
    _: *const clap_plugin_factory,
    host: *const clap_host,
    id: *const c_char,
) -> *const clap_plugin {
    let id = unsafe { CStr::from_ptr(id) };
    let index = if id == INSTRUMENT_ID {
        0
    } else if id == EFFECT_ID {
        1
    } else {
        -1
    };
    let mut r = rec(kind::CREATE, 0);
    r.i[0] = index;
    record(r);
    if index < 0 {
        return ptr::null();
    }
    let serial = SERIAL.fetch_add(1, Ordering::SeqCst) + 1;
    HOSTS.lock().unwrap().push((serial, host as usize));
    let instance = Box::new(Instance {
        clap: clap_plugin {
            desc: &DESCRIPTORS[index as usize],
            plugin_data: ptr::null_mut(),
            init: Some(plugin_init),
            destroy: Some(plugin_destroy),
            activate: Some(plugin_activate),
            deactivate: Some(plugin_deactivate),
            start_processing: Some(plugin_start),
            stop_processing: Some(plugin_stop),
            reset: Some(plugin_reset),
            process: Some(plugin_process),
            get_extension: Some(plugin_extension),
            on_main_thread: Some(plugin_on_main_thread),
        },
        host,
        serial,
        is_effect: index == 1,
    });
    let raw = Box::into_raw(instance);
    unsafe { (*raw).clap.plugin_data = raw.cast() };
    raw.cast()
}

unsafe fn instance<'a>(plugin: *const clap_plugin) -> &'a Instance {
    unsafe { &*(*plugin).plugin_data.cast::<Instance>() }
}

unsafe extern "C" fn plugin_init(plugin: *const clap_plugin) -> bool {
    let me = unsafe { instance(plugin) };
    let host = unsafe { &*me.host };
    let mut r = rec(kind::PLUGIN_INIT, me.serial);
    unsafe {
        let tc = (host.get_extension.unwrap())(me.host, CLAP_EXT_THREAD_CHECK.as_ptr())
            as *const clap_host_thread_check;
        if let Some(tc) = tc.as_ref() {
            r.i[0] = 1;
            r.i[1] = i64::from((tc.is_main_thread.unwrap())(me.host));
        }
        r.i[2] =
            i64::from(!(host.get_extension.unwrap())(me.host, CLAP_EXT_LOG.as_ptr()).is_null());
    }
    record(r);
    true
}

unsafe extern "C" fn plugin_destroy(plugin: *const clap_plugin) {
    let serial = unsafe { instance(plugin) }.serial;
    record(rec(kind::DESTROY, serial));
    HOSTS.lock().unwrap().retain(|(s, _)| *s != serial);
    drop(unsafe { Box::from_raw(plugin.cast_mut().cast::<Instance>()) });
}

unsafe extern "C" fn plugin_activate(
    plugin: *const clap_plugin,
    rate: f64,
    min: u32,
    max: u32,
) -> bool {
    let me = unsafe { instance(plugin) };
    let mut r = rec(kind::ACTIVATE, me.serial);
    r.f[0] = rate;
    r.i[0] = i64::from(min);
    r.i[1] = i64::from(max);
    record(r);
    !FAIL_ACTIVATE.load(Ordering::SeqCst)
}

unsafe extern "C" fn plugin_deactivate(plugin: *const clap_plugin) {
    let me = unsafe { instance(plugin) };
    let mut r = rec(kind::DEACTIVATE, me.serial);
    // What the host's thread-check says about this call: CLAP makes `deactivate` `[main-thread]`.
    let host = unsafe { &*me.host };
    let tc = unsafe { (host.get_extension.unwrap())(me.host, CLAP_EXT_THREAD_CHECK.as_ptr()) }
        as *const clap_host_thread_check;
    r.i[0] = unsafe { tc.as_ref() }.map_or(-1, |t| {
        i64::from(unsafe { (t.is_audio_thread.unwrap())(me.host) })
    });
    record(r);
}

unsafe extern "C" fn plugin_start(plugin: *const clap_plugin) -> bool {
    record(rec(kind::START, unsafe { instance(plugin) }.serial));
    !FAIL_START.load(Ordering::SeqCst)
}

unsafe extern "C" fn plugin_stop(plugin: *const clap_plugin) {
    record(rec(kind::STOP, unsafe { instance(plugin) }.serial));
}

unsafe extern "C" fn plugin_reset(plugin: *const clap_plugin) {
    record(rec(kind::RESET, unsafe { instance(plugin) }.serial));
}

unsafe extern "C" fn plugin_on_main_thread(plugin: *const clap_plugin) {
    record(rec(
        kind::ON_MAIN_THREAD,
        unsafe { instance(plugin) }.serial,
    ));
}

fn port_info(id: u32, flags: u32, pair: u32, info: &mut clap_audio_port_info) {
    info.id = id;
    info.name = [0; 256];
    info.name[0] = b'p' as c_char;
    info.flags = flags;
    info.channel_count = 2;
    info.port_type = CLAP_PORT_STEREO.as_ptr();
    info.in_place_pair = pair;
}

static AUDIO_PORTS: clap_plugin_audio_ports = clap_plugin_audio_ports {
    count: Some(ports_count),
    get: Some(ports_get),
};

unsafe extern "C" fn ports_count(plugin: *const clap_plugin, is_input: bool) -> u32 {
    let me = unsafe { instance(plugin) };
    u32::from(me.is_effect || !is_input)
}

unsafe extern "C" fn ports_get(
    plugin: *const clap_plugin,
    index: u32,
    is_input: bool,
    info: *mut clap_audio_port_info,
) -> bool {
    let me = unsafe { instance(plugin) };
    if index != 0 || (is_input && !me.is_effect) {
        return false;
    }
    let info = unsafe { &mut *info };
    if me.is_effect {
        // The effect pairs its input 10 with its output 20 and takes 32-bit audio only.
        let (id, pair) = if is_input { (10, 20) } else { (20, 10) };
        port_info(id, CLAP_AUDIO_PORT_IS_MAIN, pair, info);
    } else {
        port_info(
            20,
            CLAP_AUDIO_PORT_IS_MAIN | CLAP_AUDIO_PORT_SUPPORTS_64BITS,
            CLAP_INVALID_ID,
            info,
        );
    }
    true
}

unsafe extern "C" fn plugin_extension(_: *const clap_plugin, id: *const c_char) -> *const c_void {
    if unsafe { CStr::from_ptr(id) } == CLAP_EXT_AUDIO_PORTS {
        (&raw const AUDIO_PORTS).cast()
    } else {
        ptr::null()
    }
}

/// A channel's address, width, first and last sample.
unsafe fn ends(buffer: &clap_audio_buffer, channel: usize, frames: usize) -> (i64, bool, f64, f64) {
    unsafe {
        if frames == 0 {
            return (0, false, 0.0, 0.0);
        }
        if buffer.data32.is_null() {
            let p = *buffer.data64.add(channel);
            (p as i64, true, *p, *p.add(frames - 1))
        } else {
            let p = *buffer.data32.add(channel);
            (
                p as i64,
                false,
                f64::from(*p),
                f64::from(*p.add(frames - 1)),
            )
        }
    }
}

fn header_record(h: &clap_event_header, serial: u32) -> Record {
    let mut r = rec(kind::EVENT, serial);
    r.i[0] = i64::from(h.type_);
    r.i[1] = i64::from(h.time);
    r.i[2] = i64::from(h.flags);
    r.i[3] = i64::from(h.space_id);
    r.i[4] = i64::from(h.size);
    r
}

fn pack(bytes: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    for (w, b) in word.iter_mut().zip(bytes) {
        *w = *b;
    }
    i64::from_le_bytes(word)
}

unsafe fn record_event(h: *const clap_event_header, serial: u32) {
    unsafe {
        let mut r = header_record(&*h, serial);
        if (*h).space_id == CLAP_CORE_EVENT_SPACE_ID {
            match (*h).type_ {
                0..=3 => {
                    let e = &*h.cast::<clap_event_note>();
                    r.i[slot::ID] = i64::from(e.note_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.f[0] = e.velocity;
                }
                CLAP_EVENT_NOTE_EXPRESSION => {
                    let e = &*h.cast::<clap_event_note_expression>();
                    r.i[slot::ID] = i64::from(e.note_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.i[slot::EXTRA] = i64::from(e.expression_id);
                    r.f[0] = e.value;
                }
                CLAP_EVENT_PARAM_VALUE => {
                    let e = &*h.cast::<clap_event_param_value>();
                    r.i[slot::ID] = i64::from(e.param_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.i[slot::EXTRA] = e.cookie as i64;
                    r.f[0] = e.value;
                }
                CLAP_EVENT_PARAM_MOD => {
                    let e = &*h.cast::<clap_event_param_mod>();
                    r.i[slot::ID] = i64::from(e.param_id);
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[slot::CHANNEL] = i64::from(e.channel);
                    r.i[slot::KEY] = i64::from(e.key);
                    r.i[slot::EXTRA] = e.cookie as i64;
                    r.f[0] = e.amount;
                }
                CLAP_EVENT_PARAM_GESTURE_BEGIN | CLAP_EVENT_PARAM_GESTURE_END => {
                    r.i[slot::ID] = i64::from((*h.cast::<clap_event_param_gesture>()).param_id);
                }
                CLAP_EVENT_TRANSPORT => {
                    let e = &*h.cast::<clap_event_transport>();
                    r.i[5] = i64::from(e.flags);
                    r.i[6] = e.song_pos_beats;
                    r.i[7] = i64::from(e.bar_number);
                    r.i[8] = i64::from(e.tsig_num) << 16 | i64::from(e.tsig_denom);
                    r.f[0] = e.tempo;
                }
                CLAP_EVENT_MIDI => {
                    let e = &*h.cast::<clap_event_midi>();
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[7] = pack(&e.data);
                }
                CLAP_EVENT_MIDI_SYSEX => {
                    let e = &*h.cast::<clap_event_midi_sysex>();
                    r.i[slot::PORT] = i64::from(e.port_index);
                    r.i[5] = i64::from(e.size);
                    let bytes = std::slice::from_raw_parts(e.buffer, e.size as usize);
                    r.i[7] = pack(bytes);
                    r.i[8] = e.buffer as i64;
                }
                CLAP_EVENT_MIDI2 => {
                    let e = &*h.cast::<clap_event_midi2>();
                    r.i[slot::PORT] = i64::from(e.port_index);
                    for (place, word) in r.i[5..9].iter_mut().zip(e.data) {
                        *place = i64::from(word);
                    }
                }
                _ => {}
            }
        } else {
            // Another space: the payload after the header, its first eight bytes.
            let size = (*h).size as usize;
            let payload =
                std::slice::from_raw_parts(h.cast::<u8>().add(16), size.saturating_sub(16));
            r.i[5] = payload.len() as i64;
            r.i[7] = pack(payload);
        }
        record(r);
    }
}

fn header(size: usize, time: u32, type_: u16, space_id: u16) -> clap_event_header {
    clap_event_header {
        size: size as u32,
        time,
        space_id,
        type_,
        flags: 0,
    }
}

unsafe fn push(
    out: &clap_output_events,
    event: *const clap_event_header,
    ordinal: i64,
    serial: u32,
) {
    let ok = unsafe { (out.try_push.unwrap())(out, event) };
    let mut r = rec(kind::PUSH_RESULT, serial);
    r.i[0] = i64::from(ok);
    r.i[1] = ordinal;
    record(r);
}

unsafe fn push_events(out: &clap_output_events, bad: bool, serial: u32) {
    unsafe {
        if bad {
            // A velocity above 1 (refused), a note at time 5, then one at time 3 (before the last: refused).
            let note = |time, velocity| clap_event_note {
                header: header(size_of::<clap_event_note>(), time, CLAP_EVENT_NOTE_ON, 0),
                note_id: 1,
                port_index: 0,
                channel: 0,
                key: 60,
                velocity,
            };
            let e = note(0, 2.0);
            push(out, &e.header, 0, serial);
            let e = note(5, 0.5);
            push(out, &e.header, 1, serial);
            let e = note(3, 0.5);
            push(out, &e.header, 2, serial);
            return;
        }
        let e = clap_event_param_value {
            header: header(
                size_of::<clap_event_param_value>(),
                1,
                CLAP_EVENT_PARAM_VALUE,
                0,
            ),
            param_id: 7,
            cookie: PLUGIN_COOKIE as *mut c_void,
            note_id: -1,
            port_index: -1,
            channel: -1,
            key: -1,
            value: 0.5,
        };
        push(out, &e.header, 0, serial);
        let e = clap_event_midi {
            header: header(size_of::<clap_event_midi>(), 2, CLAP_EVENT_MIDI, 0),
            port_index: 0,
            data: [0x90, 60, 100],
        };
        push(out, &e.header, 1, serial);
        let sysex = [0xF0u8, 0x7D, 0x01, 0xF7];
        let e = clap_event_midi_sysex {
            header: header(
                size_of::<clap_event_midi_sysex>(),
                3,
                CLAP_EVENT_MIDI_SYSEX,
                0,
            ),
            port_index: 1,
            buffer: sysex.as_ptr(),
            size: sysex.len() as u32,
        };
        push(out, &e.header, 2, serial);
        let e = clap_event_midi2 {
            header: header(size_of::<clap_event_midi2>(), 4, CLAP_EVENT_MIDI2, 0),
            port_index: 2,
            data: [0x4090_3C00, 0xC000_0000, 0, 0],
        };
        push(out, &e.header, 3, serial);
        // A raw event of space 1, type 99, whose payload is four bytes after the header.
        #[repr(C)]
        struct Raw {
            header: clap_event_header,
            payload: [u8; 4],
        }
        let e = Raw {
            header: header(size_of::<Raw>(), 5, 99, 1),
            payload: [1, 2, 3, 4],
        };
        push(out, &e.header, 4, serial);
    }
}

unsafe extern "C" fn plugin_process(
    plugin: *const clap_plugin,
    process: *const clap_process,
) -> clap_process_status {
    unsafe {
        let me = instance(plugin);
        let p = &*process;
        let host = &*me.host;
        let tc = (host.get_extension.unwrap())(me.host, CLAP_EXT_THREAD_CHECK.as_ptr())
            as *const clap_host_thread_check;
        let (is_audio, is_main) = tc.as_ref().map_or((-1, -1), |t| {
            (
                i64::from((t.is_audio_thread.unwrap())(me.host)),
                i64::from((t.is_main_thread.unwrap())(me.host)),
            )
        });
        let events = &*p.in_events;
        let count = (events.size.unwrap())(events);
        let mut r = rec(kind::PROCESS, me.serial);
        r.i[0] = i64::from(p.frames_count);
        r.i[1] = p.steady_time;
        r.i[2] = i64::from(p.audio_inputs_count);
        r.i[3] = i64::from(p.audio_outputs_count);
        r.i[4] = i64::from(!p.transport.is_null());
        r.i[5] = is_audio;
        r.i[6] = is_main;
        r.i[7] = i64::from(count);
        r.i[8] = i64::from(!p.out_events.is_null());
        record(r);
        let mode = MODE.load(Ordering::SeqCst);
        if mode & mode::BLOCK != 0 {
            let mut gate = GATE.lock().unwrap();
            gate.0 = true;
            GATE_CHANGED.notify_all();
            while !gate.1 {
                gate = GATE_CHANGED.wait(gate).unwrap();
            }
        }
        if let Some(t) = p.transport.as_ref() {
            let mut r = rec(kind::TRANSPORT, me.serial);
            r.i[0] = i64::from(t.flags);
            r.i[1] = t.song_pos_beats;
            r.i[2] = t.song_pos_seconds;
            r.i[3] = t.loop_start_beats;
            r.i[4] = t.bar_start;
            r.i[5] = i64::from(t.bar_number);
            r.i[6] = i64::from(t.tsig_num) << 16 | i64::from(t.tsig_denom);
            r.f[0] = t.tempo;
            record(r);
        }
        let frames = p.frames_count as usize;
        for (is_input, buffers, n) in [
            (1, p.audio_inputs, p.audio_inputs_count),
            (0, p.audio_outputs.cast_const(), p.audio_outputs_count),
        ] {
            for port in 0..n as usize {
                let b = &*buffers.add(port);
                let mut r = rec(kind::BUFFER, me.serial);
                r.i[0] = is_input;
                r.i[1] = port as i64;
                r.i[2] = i64::from(b.channel_count);
                r.i[3] = i64::from(b.latency);
                r.i[4] = b.constant_mask as i64;
                r.i[5] = b.data32 as i64;
                r.i[6] = b.data64 as i64;
                record(r);
                for channel in 0..b.channel_count as usize {
                    let (address, is64, first, last) = ends(b, channel, frames);
                    let mut r = rec(kind::CHANNEL, me.serial);
                    r.i[0] = is_input;
                    r.i[1] = port as i64;
                    r.i[2] = channel as i64;
                    r.i[3] = address;
                    r.i[4] = i64::from(is64);
                    r.f = [first, last];
                    record(r);
                }
            }
        }
        for index in 0..count {
            record_event((events.get.unwrap())(events, index), me.serial);
        }
        // The audio: the instrument writes 0.25 * (channel + 1); the effect doubles its input.
        if p.audio_outputs_count > 0 {
            let out = &mut *p.audio_outputs;
            for channel in 0..out.channel_count as usize {
                for frame in 0..frames {
                    let value = if me.is_effect && p.audio_inputs_count > 0 {
                        let input = &*p.audio_inputs;
                        let sample = if input.data32.is_null() {
                            *(*input.data64.add(channel)).add(frame)
                        } else {
                            f64::from(*(*input.data32.add(channel)).add(frame))
                        };
                        sample * 2.0
                    } else {
                        0.25 * (channel + 1) as f64
                    };
                    if out.data32.is_null() {
                        *(*out.data64.add(channel)).add(frame) = value;
                    } else {
                        *(*out.data32.add(channel)).add(frame) = value as f32;
                    }
                }
            }
            // The instrument's channels are constant, and says so.
            if me.is_effect {
                out.constant_mask = 0;
            } else if mode & mode::MASK_ONCE == 0 || !MASK_USED.swap(true, Ordering::SeqCst) {
                out.constant_mask = 0b11;
            }
        }
        if mode & mode::CALLBACK_IN_PROCESS != 0 {
            (host.request_callback.unwrap())(me.host);
        }
        if mode & mode::LOG_IN_PROCESS != 0 {
            let ext = (host.get_extension.unwrap())(me.host, CLAP_EXT_LOG.as_ptr())
                as *const clap_host_log;
            if let Some(log) = ext.as_ref() {
                (log.log.unwrap())(me.host, CLAP_LOG_WARNING, LOG_TEXT.as_ptr());
            }
        }
        if let Some(out) = p.out_events.as_ref() {
            if mode & mode::PUSH_OUT != 0 {
                push_events(out, false, me.serial);
            }
            if mode & mode::PUSH_BAD != 0 {
                push_events(out, true, me.serial);
            }
        }
        record(rec(kind::PROCESS_DONE, me.serial));
        STATUS.load(Ordering::SeqCst)
    }
}
