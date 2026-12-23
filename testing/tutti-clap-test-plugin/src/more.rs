//! The plugin's state, latency, tail, render, note-name, voice-info, remote-controls, preset-load and
//! param-indication extensions, and the host calls that go with them.
//!
//! Every answer is fixed data (see each function) except what the test sets through the `tutti_test_set_*`
//! functions of this module and the [`fault`] bits.

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use clap_sys::color::clap_color;
use clap_sys::ext::latency::{clap_host_latency, clap_plugin_latency};
use clap_sys::ext::note_name::{
    CLAP_EXT_NOTE_NAME, clap_host_note_name, clap_note_name, clap_plugin_note_name,
};
use clap_sys::ext::param_indication::clap_plugin_param_indication;
use clap_sys::ext::preset_load::{clap_host_preset_load, clap_plugin_preset_load};
use clap_sys::ext::remote_controls::{
    clap_host_remote_controls, clap_plugin_remote_controls, clap_remote_controls_page,
};
use clap_sys::ext::render::{clap_plugin_render, clap_plugin_render_mode};
use clap_sys::ext::state::{clap_host_state, clap_plugin_state};
use clap_sys::ext::state_context::{clap_plugin_state_context, clap_plugin_state_context_type};
use clap_sys::ext::tail::{clap_host_tail, clap_plugin_tail};
use clap_sys::ext::voice_info::{clap_host_voice_info, clap_plugin_voice_info, clap_voice_info};
use clap_sys::host::clap_host;
use clap_sys::id::CLAP_INVALID_ID;
use clap_sys::plugin::clap_plugin;
use clap_sys::stream::{clap_istream, clap_ostream};

use super::{fault, faulty, host_ext, instance, kind, pack, rec, record, set_text};

/// The bytes the plugin saves unless a test sets others: 0, 1, .. 200.
fn default_state() -> Vec<u8> {
    (0..=200u8).collect()
}

static STATE: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static LOADED: Mutex<Vec<u8>> = Mutex::new(Vec::new());
static SAVE_CHUNK: AtomicUsize = AtomicUsize::new(7);
static LOAD_CHUNK: AtomicUsize = AtomicUsize::new(5);
static LATENCY: AtomicU32 = AtomicU32::new(128);
static TAIL: AtomicU32 = AtomicU32::new(4800);

/// Sets the bytes `save` writes (the default is 0, 1, .. 200).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_set_state(bytes: *const u8, len: usize) {
    let bytes = unsafe { std::slice::from_raw_parts(bytes, len) };
    *STATE.lock().unwrap() = Some(bytes.to_vec());
}

/// Copies what the last `load` read into `out` (up to `capacity` bytes) and returns how many bytes it read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_loaded_state(out: *mut u8, capacity: usize) -> usize {
    let loaded = LOADED.lock().unwrap();
    let n = loaded.len().min(capacity);
    unsafe { ptr::copy_nonoverlapping(loaded.as_ptr(), out, n) };
    loaded.len()
}

/// Sets how many bytes `save` offers per `write` and how many `load` asks per `read`.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_state_chunks(save: usize, load: usize) {
    SAVE_CHUNK.store(save, Ordering::SeqCst);
    LOAD_CHUNK.store(load, Ordering::SeqCst);
}

/// Sets what `latency.get` and `tail.get` answer.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_latency_tail(latency: u32, tail: u32) {
    LATENCY.store(latency, Ordering::SeqCst);
    TAIL.store(tail, Ordering::SeqCst);
}

// ---- state --------------------------------------------------------------------------------------

pub(super) static STATE_EXT: clap_plugin_state = clap_plugin_state {
    save: Some(state_save),
    load: Some(state_load),
};

pub(super) static STATE_CONTEXT_EXT: clap_plugin_state_context = clap_plugin_state_context {
    save: Some(state_context_save),
    load: Some(state_context_load),
};

/// Writes `data` in chunks of the configured size, handling a short count as CLAP says (the loop goes on
/// from what was accepted). With [`fault::STATE_IGNORE_ERRORS`] a `-1` is ignored and the next chunk is
/// written anyway, and the plugin says it succeeded.
unsafe fn write_all(
    plugin: *const clap_plugin,
    stream: *const clap_ostream,
    data: &[u8],
    context: u32,
    is_context: bool,
) -> bool {
    unsafe {
        let me = instance(plugin);
        let stream = &*stream;
        let chunk = SAVE_CHUNK.load(Ordering::SeqCst).max(1);
        let ignore = faulty(fault::STATE_IGNORE_ERRORS);
        if faulty(fault::STATE_NULL_BUFFER) {
            // A write from a null buffer: the answer is ignored.
            (stream.write.unwrap())(stream, ptr::null(), 5);
        }
        if faulty(fault::STATE_FROM_THREAD) && !data.is_empty() {
            // A write from another thread, inside `save`: the answer is ignored.
            let (stream_at, data_at) = (
                stream as *const clap_ostream as usize,
                data.as_ptr() as usize,
            );
            std::thread::spawn(move || {
                let stream = &*(stream_at as *const clap_ostream);
                (stream.write.unwrap())(stream, data_at as *const c_void, 1);
            })
            .join()
            .unwrap();
        }
        let (mut at, mut calls, mut ok) = (0, 0, true);
        while at < data.len() {
            let want = chunk.min(data.len() - at);
            let n = (stream.write.unwrap())(stream, data[at..].as_ptr().cast(), want as u64);
            calls += 1;
            if n < 0 {
                if !ignore {
                    ok = false;
                    break;
                }
                at += want;
            } else if n == 0 {
                ok = false;
                break;
            } else {
                at += n as usize;
            }
        }
        let mut r = rec(kind::STATE_SAVED, me.serial);
        r.i[0] = calls;
        r.i[1] = i64::from(context);
        r.i[2] = i64::from(is_context);
        record(r);
        ok && !faulty(fault::STATE_REFUSES)
    }
}

fn state_bytes() -> Vec<u8> {
    STATE.lock().unwrap().clone().unwrap_or_else(default_state)
}

unsafe extern "C" fn state_save(plugin: *const clap_plugin, stream: *const clap_ostream) -> bool {
    unsafe { write_all(plugin, stream, &state_bytes(), 0, false) }
}

unsafe extern "C" fn state_context_save(
    plugin: *const clap_plugin,
    stream: *const clap_ostream,
    context: clap_plugin_state_context_type,
) -> bool {
    // The context is the first byte, so the written state shows what it was saved for.
    let mut data = vec![context as u8];
    data.extend(state_bytes());
    unsafe { write_all(plugin, stream, &data, context, true) }
}

/// Reads until end of file in chunks of the configured size, then reads once more: end of file stays.
unsafe fn read_all(
    plugin: *const clap_plugin,
    stream: *const clap_istream,
    context: u32,
    is_context: bool,
) -> bool {
    unsafe {
        let me = instance(plugin);
        let stream = &*stream;
        let chunk = LOAD_CHUNK.load(Ordering::SeqCst).max(1);
        // Not zero: the host must not hand its `Read` what the plugin left in the buffer.
        let mut buffer = vec![0xAAu8; chunk];
        let mut got = Vec::new();
        if faulty(fault::STATE_NULL_BUFFER) {
            (stream.read.unwrap())(stream, ptr::null_mut(), 5);
        }
        if faulty(fault::STATE_FROM_THREAD) {
            let (stream_at, buffer_at) = (
                stream as *const clap_istream as usize,
                buffer.as_mut_ptr() as usize,
            );
            std::thread::spawn(move || {
                let stream = &*(stream_at as *const clap_istream);
                (stream.read.unwrap())(stream, buffer_at as *mut c_void, 1);
            })
            .join()
            .unwrap();
        }
        let ignore = faulty(fault::STATE_IGNORE_ERRORS);
        let (mut calls, mut ok) = (0, true);
        loop {
            buffer.fill(0xAA);
            let n = (stream.read.unwrap())(stream, buffer.as_mut_ptr().cast(), chunk as u64);
            calls += 1;
            if n < 0 {
                // A plugin that ignores the failure takes what it has as the state and says it loaded.
                ok = ignore;
                break;
            }
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buffer[..n as usize]);
        }
        let after_eof = if ok {
            (stream.read.unwrap())(stream, buffer.as_mut_ptr().cast(), chunk as u64)
        } else {
            -2
        };
        let mut r = rec(kind::STATE_LOADED, me.serial);
        r.i[0] = calls;
        r.i[1] = got.len() as i64;
        r.i[2] = i64::from(context);
        r.i[3] = after_eof;
        r.i[4] = i64::from(is_context);
        record(r);
        *LOADED.lock().unwrap() = got;
        ok
    }
}

unsafe extern "C" fn state_load(plugin: *const clap_plugin, stream: *const clap_istream) -> bool {
    unsafe { read_all(plugin, stream, 0, false) }
}

unsafe extern "C" fn state_context_load(
    plugin: *const clap_plugin,
    stream: *const clap_istream,
    context: clap_plugin_state_context_type,
) -> bool {
    unsafe { read_all(plugin, stream, context, true) }
}

// ---- latency, tail, render ----------------------------------------------------------------------

pub(super) static LATENCY_EXT: clap_plugin_latency = clap_plugin_latency {
    get: Some(latency_get),
};

unsafe extern "C" fn latency_get(_: *const clap_plugin) -> u32 {
    LATENCY.load(Ordering::SeqCst)
}

pub(super) static TAIL_EXT: clap_plugin_tail = clap_plugin_tail {
    get: Some(tail_get),
};

unsafe extern "C" fn tail_get(plugin: *const clap_plugin) -> u32 {
    unsafe { super::clear_in_audio_call(plugin) };
    TAIL.load(Ordering::SeqCst)
}

pub(super) static RENDER_EXT: clap_plugin_render = clap_plugin_render {
    has_hard_realtime_requirement: Some(render_hard),
    set: Some(render_set),
};

unsafe extern "C" fn render_hard(_: *const clap_plugin) -> bool {
    faulty(fault::RENDER_HARD_REALTIME)
}

unsafe extern "C" fn render_set(plugin: *const clap_plugin, mode: clap_plugin_render_mode) -> bool {
    let me = unsafe { instance(plugin) };
    let mut r = rec(kind::RENDER_SET, me.serial);
    r.i[0] = i64::from(mode);
    record(r);
    !faulty(fault::RENDER_REFUSES)
}

// ---- note-name ----------------------------------------------------------------------------------

pub(super) static NOTE_NAME_EXT: clap_plugin_note_name = clap_plugin_note_name {
    count: Some(note_name_count),
    get: Some(note_name_get),
};

unsafe extern "C" fn note_name_count(_: *const clap_plugin) -> u32 {
    crate::counted(3)
}

/// "Kick" for key 36 on every port and channel, "Snare" for key 38 on port 0 channel 9, and "All" for every
/// port, key and channel.
unsafe extern "C" fn note_name_get(
    _: *const clap_plugin,
    index: u32,
    out: *mut clap_note_name,
) -> bool {
    let out = unsafe { &mut *out };
    out.name = [0; 256];
    match index {
        0 => {
            set_text(&mut out.name, b"Kick");
            (out.port, out.key, out.channel) = (-1, 36, -1);
        }
        1 => {
            set_text(&mut out.name, b"Snare");
            let key = if faulty(fault::NOTE_NAME_BAD_KEY) {
                200
            } else {
                38
            };
            (out.port, out.key, out.channel) = (0, key, 9);
        }
        2 => {
            set_text(&mut out.name, b"All");
            (out.port, out.key, out.channel) = (-1, -1, -1);
        }
        _ => return false,
    }
    true
}

// ---- voice-info ---------------------------------------------------------------------------------

pub(super) static VOICE_INFO_EXT: clap_plugin_voice_info = clap_plugin_voice_info {
    get: Some(voice_info_get),
};

/// 4 voices of 8, overlapping notes supported; a fault makes the count 0 or above the capacity.
unsafe extern "C" fn voice_info_get(_: *const clap_plugin, out: *mut clap_voice_info) -> bool {
    let out = unsafe { &mut *out };
    out.voice_count = 4;
    out.voice_capacity = 8;
    out.flags = 1;
    if faulty(fault::VOICE_COUNT_ZERO) {
        out.voice_count = 0;
    } else if faulty(fault::VOICE_COUNT_ABOVE_CAPACITY) {
        out.voice_count = 9;
    }
    true
}

// ---- remote-controls ----------------------------------------------------------------------------

pub(super) static REMOTE_CONTROLS_EXT: clap_plugin_remote_controls = clap_plugin_remote_controls {
    count: Some(remote_count),
    get: Some(remote_get),
};

unsafe extern "C" fn remote_count(_: *const clap_plugin) -> u32 {
    crate::counted(2)
}

/// Page 0, section "Main" (id 1, "Perf"): params 7, 9, none, 11, then four unused. Page 1, section "Preset"
/// (id 2, "Macro", for the preset): param 11 and seven unused.
unsafe extern "C" fn remote_get(
    _: *const clap_plugin,
    index: u32,
    out: *mut clap_remote_controls_page,
) -> bool {
    let out = unsafe { &mut *out };
    out.section_name = [0; 256];
    out.page_name = [0; 256];
    out.param_ids = [CLAP_INVALID_ID; 8];
    match index {
        0 => {
            set_text(&mut out.section_name, b"Main");
            set_text(&mut out.page_name, b"Perf");
            out.page_id = 1;
            out.param_ids[..4].copy_from_slice(&[7, 9, CLAP_INVALID_ID, 11]);
            out.is_for_preset = false;
        }
        1 => {
            set_text(&mut out.section_name, b"Preset");
            set_text(&mut out.page_name, b"Macro");
            out.page_id = if faulty(fault::REMOTE_BAD_PAGE_ID) {
                CLAP_INVALID_ID
            } else {
                2
            };
            out.param_ids[0] = 11;
            out.is_for_preset = true;
        }
        _ => return false,
    }
    true
}

// ---- preset-load --------------------------------------------------------------------------------

pub(super) static PRESET_LOAD_EXT: clap_plugin_preset_load = clap_plugin_preset_load {
    from_location: Some(preset_from_location),
};

unsafe fn text_of(text: *const c_char) -> Option<&'static [u8]> {
    unsafe { text.as_ref().map(|_| CStr::from_ptr(text).to_bytes()) }
}

unsafe extern "C" fn preset_from_location(
    plugin: *const clap_plugin,
    location_kind: u32,
    location: *const c_char,
    load_key: *const c_char,
) -> bool {
    unsafe {
        let me = instance(plugin);
        let mut r = rec(kind::PRESET_LOAD, me.serial);
        r.i[0] = i64::from(location_kind);
        r.i[1] = i64::from(!location.is_null());
        r.i[2] = text_of(location).map_or(0, pack);
        r.i[3] = i64::from(!load_key.is_null());
        r.i[4] = text_of(load_key).map_or(0, pack);
        record(r);
        !faulty(fault::PRESET_REFUSES)
    }
}

// ---- param-indication ---------------------------------------------------------------------------

/// A param-indication vtable with neither function.
pub(super) static PARAM_INDICATION_EMPTY: clap_plugin_param_indication =
    clap_plugin_param_indication {
        set_mapping: None,
        set_automation: None,
    };

pub(super) static PARAM_INDICATION_EXT: clap_plugin_param_indication =
    clap_plugin_param_indication {
        set_mapping: Some(indication_set_mapping),
        set_automation: Some(indication_set_automation),
    };

fn argb(color: *const clap_color) -> i64 {
    match unsafe { color.as_ref() } {
        None => -1,
        Some(c) => {
            i64::from(c.alpha) << 24
                | i64::from(c.red) << 16
                | i64::from(c.green) << 8
                | i64::from(c.blue)
        }
    }
}

unsafe extern "C" fn indication_set_mapping(
    plugin: *const clap_plugin,
    param_id: u32,
    has_mapping: bool,
    color: *const clap_color,
    label: *const c_char,
    description: *const c_char,
) {
    unsafe {
        let me = instance(plugin);
        let mut r = rec(kind::PARAM_MAPPING, me.serial);
        r.i[0] = i64::from(param_id);
        r.i[1] = i64::from(has_mapping);
        r.i[2] = argb(color);
        // A text is its first eight bytes, or -1 for null.
        r.i[3] = text_of(label).map_or(-1, pack);
        r.i[4] = text_of(description).map_or(-1, pack);
        record(r);
    }
}

unsafe extern "C" fn indication_set_automation(
    plugin: *const clap_plugin,
    param_id: u32,
    state: u32,
    color: *const clap_color,
) {
    let me = unsafe { instance(plugin) };
    let mut r = rec(kind::PARAM_AUTOMATION, me.serial);
    r.i[0] = i64::from(param_id);
    r.i[1] = i64::from(state);
    r.i[2] = argb(color);
    record(r);
}

// ---- host calls ---------------------------------------------------------------------------------

/// The host calls [`tutti_test_host_call`](super::tutti_test_host_call) makes for these extensions; `None`
/// when `operation` is none of them. The answer is 0, or -1 when the host lacks the extension.
pub(super) unsafe fn host_call(host: *const clap_host, operation: u32, arg: i64) -> Option<i64> {
    use super::op;
    unsafe {
        let missing = Some(-1);
        match operation {
            op::LATENCY_CHANGED => {
                let Some(e) = host_ext::<clap_host_latency>(host, c"clap.latency") else {
                    return missing;
                };
                (e.changed.unwrap())(host);
            }
            op::TAIL_CHANGED => {
                let Some(e) = host_ext::<clap_host_tail>(host, c"clap.tail") else {
                    return missing;
                };
                (e.changed.unwrap())(host);
            }
            op::STATE_MARK_DIRTY => {
                let Some(e) = host_ext::<clap_host_state>(host, c"clap.state") else {
                    return missing;
                };
                (e.mark_dirty.unwrap())(host);
            }
            op::NOTE_NAME_CHANGED => {
                let Some(e) = host_ext::<clap_host_note_name>(host, CLAP_EXT_NOTE_NAME) else {
                    return missing;
                };
                (e.changed.unwrap())(host);
            }
            op::VOICE_INFO_CHANGED => {
                let Some(e) = host_ext::<clap_host_voice_info>(host, c"clap.voice-info") else {
                    return missing;
                };
                (e.changed.unwrap())(host);
            }
            op::REMOTE_CONTROLS_CHANGED | op::SUGGEST_PAGE => {
                let Some(e) =
                    host_ext::<clap_host_remote_controls>(host, c"clap.remote-controls/2")
                        .or_else(|| host_ext(host, c"clap.remote-controls.draft/2"))
                else {
                    return missing;
                };
                if operation == op::SUGGEST_PAGE {
                    (e.suggest_page.unwrap())(host, arg as u32);
                } else {
                    (e.changed.unwrap())(host);
                }
            }
            op::PRESET_ON_ERROR | op::PRESET_LOADED => {
                let Some(e) = host_ext::<clap_host_preset_load>(host, c"clap.preset-load/2")
                    .or_else(|| host_ext(host, c"clap.preset-load.draft/2"))
                else {
                    return missing;
                };
                // The scenario `arg` picks: 0 a file preset with a key, 1 a plugin preset, 2 a kind CLAP does
                // not define, 3 a file preset with no location, 4 a key and a message that are not UTF-8.
                let (kind, location, key): (u32, *const c_char, *const c_char) = match arg {
                    0 => (0, c"/presets/a.fxp".as_ptr(), c"bank/3".as_ptr()),
                    1 => (1, ptr::null(), ptr::null()),
                    2 => (7, c"x".as_ptr(), ptr::null()),
                    4 => (0, c"/presets/b.fxp".as_ptr(), c"k\xFF".as_ptr()),
                    _ => (0, ptr::null(), ptr::null()),
                };
                if operation == op::PRESET_ON_ERROR {
                    let message = if arg == 4 {
                        c"bad\xFF"
                    } else {
                        c"no such file"
                    };
                    (e.on_error.unwrap())(host, kind, location, key, 2, message.as_ptr());
                } else {
                    (e.loaded.unwrap())(host, kind, location, key);
                }
            }
            _ => return super::ui::host_call(host, operation, arg),
        }
        Some(0)
    }
}
