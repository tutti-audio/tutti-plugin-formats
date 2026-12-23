//! CLAP's draft extensions and factories, on the test plugin: each plugin-side vtable records what the host
//! sent, and `host_call` makes the plugin call each draft host extension.
//!
//! The draft extensions are chosen with [`tutti_test_set_draft_exts`] (bits of [`ext`]), the plugin's
//! behaviour with [`tutti_test_set_draft_mode`] (bits of [`mode`](mod@mode), with an argument), and the answers that
//! break a rule with [`tutti_test_set_draft_fault`] (bits of [`fault`]).

use std::ffi::{CStr, c_char, c_void};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};

use clap_sys::events::{clap_event_header, clap_input_events, clap_output_events};
use clap_sys::ext::draft::background_activation::{
    CLAP_EXT_BACKGROUND_ACTIVATION, clap_plugin_background_activation,
};
use clap_sys::ext::draft::background_progress::{
    CLAP_EXT_BACKGROUND_PROGRESS, clap_host_background_progress,
};
use clap_sys::ext::draft::background_state_context::{
    CLAP_EXT_BACKGROUND_STATE_CONTEXT, clap_plugin_background_state_context,
};
use clap_sys::ext::draft::extensible_audio_ports::{
    CLAP_EXT_EXTENSIBLE_AUDIO_PORTS, clap_plugin_extensible_audio_ports,
};
use clap_sys::ext::draft::flush_events::{
    CLAP_EXT_FLUSH_EVENTS, clap_host_flush_events, clap_plugin_flush_events,
};
use clap_sys::ext::draft::gain_adjustment_metering::{
    CLAP_EXT_GAIN_ADJUSTMENT_METERING, clap_plugin_gain_adjustment_metering,
};
use clap_sys::ext::draft::mini_curve_display::{
    CLAP_EXT_MINI_CURVE_DISPLAY, clap_host_mini_curve_display, clap_mini_curve_display_curve_data,
    clap_mini_curve_display_curve_hints, clap_plugin_mini_curve_display,
};
use clap_sys::ext::draft::octave_number::{CLAP_EXT_OCTAVE_NUMBER, clap_plugin_octave_number};
use clap_sys::ext::draft::param_hovered::{CLAP_EXT_PARAM_HOVERED, clap_host_param_hovered};
use clap_sys::ext::draft::params_origin::{
    CLAP_EXT_PARAMS_ORIGIN, clap_host_params_origin, clap_plugin_params_origin,
};
use clap_sys::ext::draft::project_location::{
    CLAP_EXT_PROJECT_LOCATION, clap_plugin_project_location, clap_project_location_element,
};
use clap_sys::ext::draft::resource_directory::{
    CLAP_EXT_RESOURCE_DIRECTORY, clap_host_resource_directory, clap_plugin_resource_directory,
};
use clap_sys::ext::draft::scratch_memory::{CLAP_EXT_SCRATCH_MEMORY, clap_host_scratch_memory};
use clap_sys::ext::draft::transport_control::{
    CLAP_EXT_TRANSPORT_CONTROL, clap_host_transport_control,
};
use clap_sys::ext::draft::triggers::{
    CLAP_EVENT_TRIGGER, CLAP_EXT_TRIGGERS, clap_event_trigger, clap_host_triggers,
    clap_plugin_triggers, clap_trigger_info,
};
use clap_sys::ext::draft::tuning::{
    CLAP_EXT_TUNING, clap_event_tuning, clap_host_tuning, clap_plugin_tuning, clap_tuning_info,
};
use clap_sys::ext::draft::undo::{
    CLAP_EXT_UNDO, CLAP_EXT_UNDO_CONTEXT, CLAP_EXT_UNDO_DELTA, clap_host_undo,
    clap_plugin_undo_context, clap_plugin_undo_delta, clap_undo_delta_properties,
};
use clap_sys::ext::draft::webview::{CLAP_EXT_WEBVIEW, clap_host_webview, clap_plugin_webview};
use clap_sys::factory::draft::plugin_invalidation::{
    CLAP_PLUGIN_INVALIDATION_FACTORY_ID, clap_plugin_invalidation_factory,
    clap_plugin_invalidation_source,
};
use clap_sys::factory::draft::plugin_state_converter::{
    CLAP_PLUGIN_STATE_CONVERTER_FACTORY_ID, clap_plugin_state_converter,
    clap_plugin_state_converter_descriptor, clap_plugin_state_converter_factory,
};
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::universal_plugin_id::clap_universal_plugin_id;
use clap_sys::version::CLAP_VERSION;

use super::{Record, host_ext, instance, pack, rec, record};

/// Bits of [`tutti_test_set_draft_exts`]: the draft extensions the plugin exposes.
pub mod ext {
    pub const EXTENSIBLE_AUDIO_PORTS: u32 = 1;
    pub const FLUSH_EVENTS: u32 = 1 << 1;
    pub const GAIN_ADJUSTMENT_METERING: u32 = 1 << 2;
    pub const MINI_CURVE_DISPLAY: u32 = 1 << 3;
    pub const OCTAVE_NUMBER: u32 = 1 << 4;
    pub const PARAMS_ORIGIN: u32 = 1 << 5;
    pub const PROJECT_LOCATION: u32 = 1 << 6;
    pub const RESOURCE_DIRECTORY: u32 = 1 << 7;
    pub const TRIGGERS: u32 = 1 << 8;
    pub const TUNING: u32 = 1 << 9;
    pub const UNDO_DELTA: u32 = 1 << 10;
    pub const UNDO_CONTEXT: u32 = 1 << 11;
    pub const WEBVIEW: u32 = 1 << 12;
    pub const BACKGROUND_ACTIVATION: u32 = 1 << 13;
    pub const BACKGROUND_STATE_CONTEXT: u32 = 1 << 14;
    pub const ALL: u32 = (1 << 15) - 1;
}

/// Bits of [`tutti_test_set_draft_mode`].
pub mod mode {
    /// `activate` and the background activation reserve [`super::tutti_test_set_draft_arg`]`(0, ..)` bytes of
    /// scratch.
    pub const RESERVE_ON_ACTIVATE: u32 = 1;
    /// `process` asks the host for its scratch memory twice, writes to it and records the answers.
    pub const ACCESS_IN_PROCESS: u32 = 2;
    /// After the access, the instance whose serial is the draft argument 1 blocks on the gate.
    pub const BLOCK_AFTER_ACCESS: u32 = 4;
    /// `process` asks the host's tuning for its relative value and `should_play` of tuning 3.
    pub const TUNING_IN_PROCESS: u32 = 8;
    /// `process` pushes a trigger event and a tuning event to the host.
    pub const PUSH_DRAFT_OUT: u32 = 16;
    /// A background call signals the gate and blocks until it is released.
    pub const BG_BLOCK: u32 = 32;
    /// A background call reports progress 0.5 "half".
    pub const BG_REPORT: u32 = 64;
    /// A background activation or save spins until the host says the job is canceled.
    pub const BG_UNTIL_CANCELED: u32 = 128;
    /// A background activation refuses.
    pub const BG_REFUSE: u32 = 256;
    /// After it saw the cancelation, a background call signals the gate and blocks until it is released.
    pub const BG_TAIL_GATE: u32 = 512;
    /// `process` asks the host's tuning with the global channel `-1`, a channel past 15 and a key past 127,
    /// recording each answer.
    pub const TUNING_EDGES: u32 = 1024;
    /// `process` fills its whole scratch slot (the draft argument 0's bytes) with its serial as a byte, runs
    /// the `BLOCK_AFTER_ACCESS` gate, then records the slot's address and how many bytes no longer hold the
    /// fill.
    pub const FILL_SCRATCH: u32 = 2048;
    /// `activate` reserves the draft argument 0's bytes and then, as a second call, the draft argument 2's.
    pub const RESERVE_TWICE_ON_ACTIVATE: u32 = 4096;
    /// A thread-pool task, and the `process` that asked for it (before and after the request), record the
    /// scratch slot they are given in a `D_SCRATCH_TASK`.
    pub const ACCESS_IN_TASK: u32 = 8192;
    /// A background call reports the progress whose bits are the draft argument 2 (`f64::to_bits`), "arg".
    pub const BG_REPORT_ARG: u32 = 16384;
}

/// Bits of [`tutti_test_set_draft_fault`].
pub mod fault {
    /// `triggers.get_info` refuses index 1, which `count` counted.
    pub const TRIGGER_REFUSES_SECOND: u32 = 1;
    /// `triggers.get_info` answers id `CLAP_INVALID_ID` for index 0.
    pub const TRIGGER_INVALID_ID: u32 = 2;
    /// `extensible_audio_ports` answers false.
    pub const PORTS_REFUSE: u32 = 4;
    /// `undo_delta.undo` and `redo` answer false.
    pub const UNDO_REFUSES: u32 = 8;
    /// `webview.receive` answers false.
    pub const WEBVIEW_REFUSES: u32 = 16;
    /// `get_uri` answers its length minus the NUL, for a second call that disagrees with the first.
    pub const URI_LENGTH_CHANGES: u32 = 32;
    /// `plugin_invalidation.get` answers null for index 1, which `count` counted.
    pub const SOURCE_NULL_SECOND: u32 = 64;
    /// `plugin_invalidation.get` answers the relative directory `plugins/clap` for index 1.
    pub const SOURCE_RELATIVE_SECOND: u32 = 1 << 20;
    /// `resource_directory.get_file_path` answers `a/../../x` for index 1.
    pub const FILE_TRAVERSAL: u32 = 128;
    /// It answers the absolute `/etc/passwd` for index 1.
    pub const FILE_ABSOLUTE: u32 = 256;
    /// It answers a path of 600 bytes for index 1, longer than the host's first buffer.
    pub const FILE_LONG: u32 = 512;
    /// It answers bytes that are not UTF-8 for index 1.
    pub const FILE_NOT_UTF8: u32 = 1024;
    /// `mini_curve_display.get_axis_name` answers false for curve 1, which `get_curve_count` counted.
    pub const AXIS_REFUSES_SECOND: u32 = 2048;
}

/// Operations of [`tutti_test_host_call`](super::tutti_test_host_call) for the draft host extensions.
pub mod op {
    pub const PARAM_HOVERED: u32 = 100;
    pub const PARAMS_ORIGIN_CHANGED: u32 = 101;
    pub const FLUSH_REQUEST: u32 = 102;
    pub const TRANSPORT_START: u32 = 103;
    pub const TRANSPORT_STOP: u32 = 104;
    pub const TRANSPORT_CONTINUE: u32 = 105;
    pub const TRANSPORT_PAUSE: u32 = 106;
    pub const TRANSPORT_TOGGLE_PLAY: u32 = 107;
    /// `arg` is the raw beat time.
    pub const TRANSPORT_JUMP: u32 = 108;
    /// `arg` is the start; the duration is twice it.
    pub const TRANSPORT_LOOP_REGION: u32 = 109;
    pub const TRANSPORT_TOGGLE_LOOP: u32 = 110;
    pub const TRANSPORT_ENABLE_LOOP: u32 = 111;
    pub const TRANSPORT_RECORD: u32 = 112;
    pub const TRANSPORT_TOGGLE_RECORD: u32 = 113;
    /// `arg` is the tempo times 100.
    pub const TRANSPORT_TEMPO: u32 = 114;
    /// `arg` is `numerator << 16 | denominator`.
    pub const TRANSPORT_TIME_SIGNATURE: u32 = 115;
    pub const UNDO_BEGIN: u32 = 120;
    pub const UNDO_CANCEL: u32 = 121;
    /// `arg`: 0 with a delta that can undo, 1 with no delta, 2 with a name that is not UTF-8, 3 with a
    /// delta that cannot undo.
    pub const UNDO_CHANGE_MADE: u32 = 122;
    pub const UNDO_REQUEST_UNDO: u32 = 123;
    pub const UNDO_REQUEST_REDO: u32 = 124;
    pub const UNDO_WANTS_CONTEXT: u32 = 125;
    /// `arg` is the flags.
    pub const TRIGGERS_RESCAN: u32 = 130;
    /// `arg` is `id << 32 | flags`.
    pub const TRIGGERS_CLEAR: u32 = 131;
    /// `arg` is the kind; records `kind::D_HINTS`.
    pub const MINI_GET_HINTS: u32 = 140;
    pub const MINI_SET_DYNAMIC: u32 = 141;
    pub const MINI_CHANGED: u32 = 142;
    pub const RESOURCE_REQUEST: u32 = 150;
    pub const RESOURCE_RELEASE: u32 = 151;
    /// `arg` is the bytes; returns the answer.
    pub const SCRATCH_RESERVE: u32 = 160;
    /// Returns 1 for a non-null pointer.
    pub const SCRATCH_ACCESS: u32 = 161;
    /// Sends a message of `arg` bytes (0xAB); returns the answer.
    pub const WEBVIEW_SEND: u32 = 170;
    pub const TUNING_COUNT: u32 = 180;
    /// `arg` is the index; records `kind::D_TUNING_INFO`.
    pub const TUNING_INFO: u32 = 181;
    /// `arg` is `channel << 8 | key`; returns the relative tuning times 1000.
    pub const TUNING_RELATIVE: u32 = 182;
    /// `arg` is `channel << 8 | key`.
    pub const TUNING_SHOULD_PLAY: u32 = 183;
    /// Returns `is_canceled`.
    pub const BG_IS_CANCELED: u32 = 190;
    /// Reports progress `arg / 100` with the message "step".
    pub const BG_PROGRESS: u32 = 191;
    /// Returns a hash of the calling thread, as the background calls record theirs.
    pub const THREAD_HASH: u32 = 192;
    /// `get_extension(DRAFT_HOST_EXTS[arg])` is non-null.
    pub const HAS_DRAFT_EXT: u32 = 199;
}

/// The host extensions `op::HAS_DRAFT_EXT` asks for.
pub const DRAFT_HOST_EXTS: [&CStr; 11] = [
    CLAP_EXT_PARAM_HOVERED,
    CLAP_EXT_PARAMS_ORIGIN,
    CLAP_EXT_FLUSH_EVENTS,
    CLAP_EXT_TRANSPORT_CONTROL,
    CLAP_EXT_UNDO,
    CLAP_EXT_TRIGGERS,
    CLAP_EXT_MINI_CURVE_DISPLAY,
    CLAP_EXT_RESOURCE_DIRECTORY,
    CLAP_EXT_SCRATCH_MEMORY,
    CLAP_EXT_WEBVIEW,
    CLAP_EXT_TUNING,
];

/// The values of [`Record::kind`] of the draft extensions.
pub mod kind {
    /// `extensible_audio_ports.add_port`: `i[0]` is-input, `i[1]` channels, `i[2]` the port type's first
    /// eight bytes (0: null), `i[3]` the details are non-null.
    pub const D_ADD_PORT: u32 = 100;
    /// `extensible_audio_ports.remove_port`: `i[0]` is-input, `i[1]` the index.
    pub const D_REMOVE_PORT: u32 = 101;
    /// `flush_events.flush`: `i[0]` the input events, `i[1]` the output list is non-null.
    pub const D_FLUSH: u32 = 102;
    /// `octave_number.set_note60_octave`: `i[0]` the octave.
    pub const D_OCTAVE: u32 = 103;
    /// `project_location.set`: `i[0]` the element count.
    pub const D_LOCATION: u32 = 104;
    /// One element of it: `i[0]` flags, `i[1]` kind, `i[2]` track kind, `i[3]` index, `i[4]` the id's and
    /// `i[5]` the name's first eight bytes, `i[6]` the colour as `argb`.
    pub const D_LOCATION_ELEMENT: u32 = 105;
    /// `resource_directory.set_directory`: `i[0]` the path's first eight bytes (-1: null), `i[1]` is-shared.
    pub const D_RESOURCE_SET: u32 = 106;
    /// `resource_directory.collect`: `i[0]` all.
    pub const D_RESOURCE_COLLECT: u32 = 107;
    /// `tuning.changed`.
    pub const D_TUNING_CHANGED: u32 = 108;
    /// `undo_delta.undo` or `redo`: `i[0]` 0 or 1, `i[1]` the version, `i[2]` the size, `i[3]` the first
    /// eight bytes.
    pub const D_UNDO_DELTA: u32 = 109;
    /// An undo context call: `i[0]` 0 can_undo, 1 can_redo, 2 undo name, 3 redo name; `i[1]` the value;
    /// `i[2]` the name's first eight bytes (-1: null).
    pub const D_UNDO_CONTEXT: u32 = 110;
    /// `webview.receive`: `i[0]` the size, `i[1]` the first eight bytes.
    pub const D_WEBVIEW_RECEIVE: u32 = 111;
    /// `webview.get_resource`: `i[0]` the path's first eight bytes, `i[1]` the mime capacity.
    pub const D_WEBVIEW_RESOURCE: u32 = 112;
    /// `mini_curve_display.set_observed`: `i[0]` the flag.
    pub const D_MINI_OBSERVED: u32 = 113;
    /// `mini_curve_display.render`: `i[0]` the curves, `i[1]` the first curve's value count, `i[2]` its kind
    /// as given.
    pub const D_MINI_RENDER: u32 = 114;
    /// `mini_curve_display.get_axis_name`: `i[0]` the curve, `i[1]` the capacity.
    pub const D_MINI_AXIS: u32 = 115;
    /// `get_uri`: `i[0]` the capacity, `i[1]` the buffer is null.
    pub const D_WEBVIEW_URI: u32 = 116;
    /// `background_activation.activate_from_background_thread`: `i[0]` min, `i[1]` max, `i[2]` a hash of the
    /// calling thread, `i[3]` the host's `is_canceled` at the start, `i[4]` the reserve answer (-1: not
    /// asked), `i[5]` `is_canceled` at the end, `f[0]` the rate.
    pub const D_BG_ACTIVATE: u32 = 120;
    /// `deactivate_from_background_thread`: `i[0]` a hash of the calling thread, `i[1]` the host's
    /// `is_audio_thread`.
    pub const D_BG_DEACTIVATE: u32 = 121;
    /// `save_from_background_thread`: `i[0]` the context, `i[1]` the bytes written, `i[2]` a hash of the
    /// calling thread.
    pub const D_BG_SAVE: u32 = 122;
    /// `load_from_background_thread`: `i[0]` the context, `i[1]` the bytes read, `i[2]` a hash of the
    /// calling thread, `i[3]` the first four bytes.
    pub const D_BG_LOAD: u32 = 123;
    /// What the plugin got from the host's scratch memory in `process`: `i[0]` the first answer is non-null,
    /// `i[1]` the second answer equals the first, `i[2]` the pointer is 16-byte aligned, `i[3]` the byte read
    /// back after writing 0xAB.
    pub const D_SCRATCH: u32 = 130;
    /// What the host's tuning answered in `process`: `i[0]` should_play, `f[0]` the relative value.
    pub const D_TUNING_PROCESS: u32 = 131;
    /// A draft event the plugin saw: `i[0]` space, `i[1]` type, `i[2]` the trigger or tuning id, `i[3]` the
    /// cookie, `i[4]` note id, `i[5]` port, `i[6]` channel, `i[7]` key.
    pub const D_EVENT: u32 = 132;
    /// `mini_curve_display.get_hints` answered: `i[0]` the answer, `f[0..2]` the x range (the y range is in
    /// `D_HINTS_Y`).
    pub const D_HINTS: u32 = 133;
    /// The y range of `D_HINTS`: `f[0..2]`.
    pub const D_HINTS_Y: u32 = 134;
    /// `tuning.get_info` answered: `i[0]` the answer, `i[1]` the id, `i[2]` the name's first eight bytes,
    /// `i[3]` is-dynamic.
    pub const D_TUNING_INFO: u32 = 135;
    /// A draft host call's answer: `i[0]` the operation, `i[1]` the answer.
    pub const D_ANSWER: u32 = 136;
    /// Recorded by `destroy`: `i[0]` is 1 when a background activation call was still inside the plugin.
    pub const D_DESTROY_IN_CALL: u32 = 137;
    /// A `FILL_SCRATCH` call: `i[0]` the slot's address (0 for null), `i[1]` the bytes that lost the fill,
    /// `i[2]` the bytes filled.
    pub const D_SCRATCH_FILL: u32 = 138;
    /// A scratch access under `ACCESS_IN_TASK`: `i[0]` the slot's address (0 for null), `i[1]` who asked
    /// (-1 `process` before it requested the tasks, -2 `process` after, else the task's index), `i[2]` a
    /// number that names the calling thread.
    pub const D_SCRATCH_TASK: u32 = 139;
}

static IN_CALL: AtomicBool = AtomicBool::new(false);
static EXTS: AtomicU32 = AtomicU32::new(0);
static MODE: AtomicU32 = AtomicU32::new(0);
static FAULTS: AtomicU32 = AtomicU32::new(0);
static ARGS: [AtomicI64; 3] = [AtomicI64::new(0), AtomicI64::new(0), AtomicI64::new(0)];

/// Chooses the draft extensions the plugin exposes (bits of [`ext`]).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_draft_exts(present: u32) {
    EXTS.store(present, Ordering::SeqCst);
}

/// Sets the [`mode`](mod@mode) bits.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_draft_mode(bits: u32) {
    MODE.store(bits, Ordering::SeqCst);
}

/// Sets the [`fault`] bits.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_draft_fault(bits: u32) {
    FAULTS.store(bits, Ordering::SeqCst);
}

/// Sets draft argument `which` (0, 1 or 2).
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_draft_arg(which: u32, value: i64) {
    if let Some(slot) = ARGS.get(which as usize) {
        slot.store(value, Ordering::SeqCst);
    }
}

fn exts() -> u32 {
    EXTS.load(Ordering::SeqCst)
}

fn mode() -> u32 {
    MODE.load(Ordering::SeqCst)
}

fn faulty(bit: u32) -> bool {
    FAULTS.load(Ordering::SeqCst) & bit != 0
}

fn arg(which: usize) -> i64 {
    ARGS[which].load(Ordering::SeqCst)
}

/// A number that names the calling thread: the address of a const-initialised thread-local, which has no
/// destructor to outlive the library (a `std::thread::current()` has one, which runs after the host unloaded
/// the plugin).
fn thread_hash() -> i64 {
    thread_local! {
        static MARK: u8 = const { 0 };
    }
    MARK.with(|mark| ptr::from_ref(mark) as usize as i64)
}

fn with_i(kind: u32, serial: u32, i: &[i64]) -> Record {
    let mut r = rec(kind, serial);
    for (slot, value) in r.i.iter_mut().zip(i) {
        *slot = *value;
    }
    r
}

unsafe fn text(p: *const c_char) -> i64 {
    if p.is_null() {
        -1
    } else {
        pack(unsafe { CStr::from_ptr(p) }.to_bytes())
    }
}

fn fill(out: &mut [c_char], s: &str) {
    out.fill(0);
    for (slot, b) in out.iter_mut().zip(s.bytes()) {
        *slot = b as c_char;
    }
}

/// The extension a draft id names, if the plugin exposes it.
pub(super) fn extension(id: &CStr) -> *const c_void {
    let present = exts();
    let table: [(u32, &CStr, *const c_void); 14] = [
        (
            ext::EXTENSIBLE_AUDIO_PORTS,
            CLAP_EXT_EXTENSIBLE_AUDIO_PORTS,
            (&raw const PORTS).cast(),
        ),
        (
            ext::FLUSH_EVENTS,
            CLAP_EXT_FLUSH_EVENTS,
            (&raw const FLUSH).cast(),
        ),
        (
            ext::GAIN_ADJUSTMENT_METERING,
            CLAP_EXT_GAIN_ADJUSTMENT_METERING,
            (&raw const GAIN).cast(),
        ),
        (
            ext::MINI_CURVE_DISPLAY,
            CLAP_EXT_MINI_CURVE_DISPLAY,
            (&raw const MINI).cast(),
        ),
        (
            ext::OCTAVE_NUMBER,
            CLAP_EXT_OCTAVE_NUMBER,
            (&raw const OCTAVE).cast(),
        ),
        (
            ext::PARAMS_ORIGIN,
            CLAP_EXT_PARAMS_ORIGIN,
            (&raw const ORIGIN).cast(),
        ),
        (
            ext::PROJECT_LOCATION,
            CLAP_EXT_PROJECT_LOCATION,
            (&raw const LOCATION).cast(),
        ),
        (
            ext::RESOURCE_DIRECTORY,
            CLAP_EXT_RESOURCE_DIRECTORY,
            (&raw const RESOURCE).cast(),
        ),
        (
            ext::TRIGGERS,
            CLAP_EXT_TRIGGERS,
            (&raw const TRIGGERS).cast(),
        ),
        (ext::TUNING, CLAP_EXT_TUNING, (&raw const TUNING).cast()),
        (
            ext::UNDO_DELTA,
            CLAP_EXT_UNDO_DELTA,
            (&raw const UNDO_DELTA).cast(),
        ),
        (
            ext::UNDO_CONTEXT,
            CLAP_EXT_UNDO_CONTEXT,
            (&raw const UNDO_CONTEXT).cast(),
        ),
        (ext::WEBVIEW, CLAP_EXT_WEBVIEW, (&raw const WEBVIEW).cast()),
        (
            ext::BACKGROUND_ACTIVATION,
            CLAP_EXT_BACKGROUND_ACTIVATION,
            (&raw const BG_ACTIVATION).cast(),
        ),
    ];
    for (bit, name, vtable) in table {
        if present & bit != 0 && id == name {
            return vtable;
        }
    }
    if present & ext::BACKGROUND_STATE_CONTEXT != 0 && id == CLAP_EXT_BACKGROUND_STATE_CONTEXT {
        return (&raw const BG_STATE).cast();
    }
    ptr::null()
}

// ---- plugin-side vtables --------------------------------------------------------------------------

static PORTS: clap_plugin_extensible_audio_ports = clap_plugin_extensible_audio_ports {
    add_port: Some(add_port),
    remove_port: Some(remove_port),
};

unsafe extern "C" fn add_port(
    plugin: *const clap_plugin,
    is_input: bool,
    channels: u32,
    port_type: *const c_char,
    details: *const c_void,
) -> bool {
    let me = unsafe { instance(plugin) };
    let mut r = with_i(
        kind::D_ADD_PORT,
        me.serial,
        &[
            i64::from(is_input),
            i64::from(channels),
            0,
            i64::from(!details.is_null()),
        ],
    );
    r.i[2] = if port_type.is_null() {
        0
    } else {
        unsafe { text(port_type) }
    };
    record(r);
    !faulty(fault::PORTS_REFUSE)
}

unsafe extern "C" fn remove_port(plugin: *const clap_plugin, is_input: bool, index: u32) -> bool {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_REMOVE_PORT,
        me.serial,
        &[i64::from(is_input), i64::from(index)],
    ));
    !faulty(fault::PORTS_REFUSE)
}

static FLUSH: clap_plugin_flush_events = clap_plugin_flush_events { flush: Some(flush) };

unsafe extern "C" fn flush(
    plugin: *const clap_plugin,
    input: *const clap_input_events,
    out: *const clap_output_events,
) {
    let me = unsafe { instance(plugin) };
    unsafe { super::clear_in_audio_call(plugin) };
    let count = unsafe { ((*input).size.unwrap())(input) };
    for index in 0..count {
        unsafe { record_event(((*input).get.unwrap())(input, index), me.serial) };
    }
    record(with_i(
        kind::D_FLUSH,
        me.serial,
        &[i64::from(count), i64::from(!out.is_null())],
    ));
}

static GAIN: clap_plugin_gain_adjustment_metering = clap_plugin_gain_adjustment_metering {
    get: Some(gain_get),
};

unsafe extern "C" fn gain_get(plugin: *const clap_plugin) -> f64 {
    unsafe { super::clear_in_audio_call(plugin) };
    -3.5
}

static OCTAVE: clap_plugin_octave_number = clap_plugin_octave_number {
    set_note60_octave: Some(set_octave),
};

unsafe extern "C" fn set_octave(plugin: *const clap_plugin, octave: i8) {
    let me = unsafe { instance(plugin) };
    record(with_i(kind::D_OCTAVE, me.serial, &[i64::from(octave)]));
}

static ORIGIN: clap_plugin_params_origin = clap_plugin_params_origin {
    get: Some(origin_get),
};

/// Parameter 5 has the origin 0.25, 8 has 7.5, 9 has 0.5, 10 has 3.0 and 11 has NaN; the others have none.
/// Every id is answered, whatever the host knows of the parameter, so the host's rules are its own.
unsafe extern "C" fn origin_get(_: *const clap_plugin, id: u32, out: *mut f64) -> bool {
    let value = match id {
        5 => 0.25,
        8 => 7.5,
        9 => 0.5,
        10 => 3.0,
        11 => f64::NAN,
        12 => 0.75,
        _ => return false,
    };
    unsafe { *out = value };
    true
}

static LOCATION: clap_plugin_project_location = clap_plugin_project_location {
    set: Some(set_location),
};

unsafe extern "C" fn set_location(
    plugin: *const clap_plugin,
    path: *const clap_project_location_element,
    count: u32,
) {
    let me = unsafe { instance(plugin) };
    record(with_i(kind::D_LOCATION, me.serial, &[i64::from(count)]));
    for index in 0..count as usize {
        let e = unsafe { &*path.add(index) };
        let c = e.color;
        record(with_i(
            kind::D_LOCATION_ELEMENT,
            me.serial,
            &[
                e.flags as i64,
                i64::from(e.kind),
                i64::from(e.track_kind),
                i64::from(e.index),
                unsafe { text(e.id.as_ptr()) },
                unsafe { text(e.name.as_ptr()) },
                i64::from(
                    u32::from(c.alpha) << 24
                        | u32::from(c.red) << 16
                        | u32::from(c.green) << 8
                        | u32::from(c.blue),
                ),
            ],
        ));
    }
}

static RESOURCE: clap_plugin_resource_directory = clap_plugin_resource_directory {
    set_directory: Some(set_directory),
    collect: Some(collect),
    get_files_count: Some(files_count),
    get_file_path: Some(file_path),
};

unsafe extern "C" fn set_directory(plugin: *const clap_plugin, path: *const c_char, shared: bool) {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_RESOURCE_SET,
        me.serial,
        &[unsafe { text(path) }, i64::from(shared)],
    ));
}

unsafe extern "C" fn collect(plugin: *const clap_plugin, all: bool) {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_RESOURCE_COLLECT,
        me.serial,
        &[i64::from(all)],
    ));
}

unsafe extern "C" fn files_count(_: *const clap_plugin) -> u32 {
    crate::counted(2)
}

/// File 0 is "a/one.wav", file 1 is "b.wav" (or what a fault says); a longer index is -1. A capacity too
/// small gets the length it needs, as the header allows.
unsafe extern "C" fn file_path(
    _: *const clap_plugin,
    index: u32,
    out: *mut c_char,
    size: u32,
) -> i32 {
    let long = "x".repeat(600);
    let name: &[u8] = match index {
        0 => b"a/one.wav",
        1 if faulty(fault::FILE_TRAVERSAL) => b"a/../../x",
        1 if faulty(fault::FILE_ABSOLUTE) => b"/etc/passwd",
        1 if faulty(fault::FILE_LONG) => long.as_bytes(),
        1 if faulty(fault::FILE_NOT_UTF8) => b"\xFF\xFE",
        1 => b"b.wav",
        _ => return -1,
    };
    if name.len() + 1 > size as usize {
        return name.len() as i32 + 1;
    }
    let buffer = unsafe { std::slice::from_raw_parts_mut(out.cast::<u8>(), size as usize) };
    buffer.fill(0);
    buffer[..name.len()].copy_from_slice(name);
    name.len() as i32
}

static TRIGGERS: clap_plugin_triggers = clap_plugin_triggers {
    count: Some(trigger_count),
    get_info: Some(trigger_info),
};

unsafe extern "C" fn trigger_count(_: *const clap_plugin) -> u32 {
    crate::counted(2)
}

pub const TRIGGER_COOKIE: usize = 0xC0DE0;

unsafe extern "C" fn trigger_info(
    _: *const clap_plugin,
    index: u32,
    info: *mut clap_trigger_info,
) -> bool {
    let info = unsafe { &mut *info };
    match index {
        0 => {
            info.id = if faulty(fault::TRIGGER_INVALID_ID) {
                u32::MAX
            } else {
                10
            };
            info.flags = 0b0110;
            info.cookie = TRIGGER_COOKIE as *mut c_void;
            fill(&mut info.name, "Hit");
            fill(&mut info.module, "voice/hit");
            true
        }
        1 if !faulty(fault::TRIGGER_REFUSES_SECOND) => {
            info.id = 11;
            info.flags = 0;
            info.cookie = ptr::null_mut();
            fill(&mut info.name, "Roll");
            fill(&mut info.module, "voice");
            true
        }
        _ => false,
    }
}

static TUNING: clap_plugin_tuning = clap_plugin_tuning {
    changed: Some(tuning_changed),
};

unsafe extern "C" fn tuning_changed(plugin: *const clap_plugin) {
    let me = unsafe { instance(plugin) };
    record(rec(kind::D_TUNING_CHANGED, me.serial));
}

static UNDO_DELTA: clap_plugin_undo_delta = clap_plugin_undo_delta {
    get_delta_properties: Some(delta_properties),
    can_use_delta_format_version: Some(can_use_version),
    undo: Some(delta_undo),
    redo: Some(delta_redo),
};

unsafe extern "C" fn delta_properties(_: *const clap_plugin, p: *mut clap_undo_delta_properties) {
    unsafe {
        *p = clap_undo_delta_properties {
            has_delta: true,
            are_deltas_persistent: true,
            format_version: 7,
        };
    }
}

unsafe extern "C" fn can_use_version(_: *const clap_plugin, version: u32) -> bool {
    version == 7
}

unsafe fn delta(
    plugin: *const clap_plugin,
    which: i64,
    version: u32,
    d: *const c_void,
    size: usize,
) -> bool {
    let me = unsafe { instance(plugin) };
    let head = if size == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(d.cast::<u8>(), size.min(8)) }
    };
    record(with_i(
        kind::D_UNDO_DELTA,
        me.serial,
        &[which, i64::from(version), size as i64, pack(head)],
    ));
    !faulty(fault::UNDO_REFUSES)
}

unsafe extern "C" fn delta_undo(p: *const clap_plugin, v: u32, d: *const c_void, n: usize) -> bool {
    unsafe { delta(p, 0, v, d, n) }
}

unsafe extern "C" fn delta_redo(p: *const clap_plugin, v: u32, d: *const c_void, n: usize) -> bool {
    unsafe { delta(p, 1, v, d, n) }
}

static UNDO_CONTEXT: clap_plugin_undo_context = clap_plugin_undo_context {
    set_can_undo: Some(ctx_can_undo),
    set_can_redo: Some(ctx_can_redo),
    set_undo_name: Some(ctx_undo_name),
    set_redo_name: Some(ctx_redo_name),
};

fn context(plugin: *const clap_plugin, which: i64, value: i64, name: i64) {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_UNDO_CONTEXT,
        me.serial,
        &[which, value, name],
    ));
}

unsafe extern "C" fn ctx_can_undo(p: *const clap_plugin, v: bool) {
    context(p, 0, i64::from(v), -1);
}

unsafe extern "C" fn ctx_can_redo(p: *const clap_plugin, v: bool) {
    context(p, 1, i64::from(v), -1);
}

unsafe extern "C" fn ctx_undo_name(p: *const clap_plugin, n: *const c_char) {
    context(p, 2, 0, unsafe { text(n) });
}

unsafe extern "C" fn ctx_redo_name(p: *const clap_plugin, n: *const c_char) {
    context(p, 3, 0, unsafe { text(n) });
}

static WEBVIEW: clap_plugin_webview = clap_plugin_webview {
    get_uri: Some(get_uri),
    get_resource: Some(get_resource),
    receive: Some(receive),
};

const URI: &str = "http://app.local/ui";

unsafe extern "C" fn get_uri(plugin: *const clap_plugin, out: *mut c_char, capacity: u32) -> i32 {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_WEBVIEW_URI,
        me.serial,
        &[i64::from(capacity), i64::from(out.is_null())],
    ));
    let full = URI.len() as i32 + 1;
    if capacity == 0 {
        return full;
    }
    let buffer = unsafe { std::slice::from_raw_parts_mut(out, capacity as usize) };
    let shown = &URI[..URI.len().min(capacity as usize - 1)];
    fill(buffer, shown);
    if faulty(fault::URI_LENGTH_CHANGES) {
        full + 4
    } else {
        full
    }
}

unsafe extern "C" fn get_resource(
    plugin: *const clap_plugin,
    path: *const c_char,
    mime: *mut c_char,
    capacity: u32,
    stream: *const clap_ostream,
) -> bool {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_WEBVIEW_RESOURCE,
        me.serial,
        &[unsafe { text(path) }, i64::from(capacity)],
    ));
    if unsafe { CStr::from_ptr(path) } != c"/index.html" {
        return false;
    }
    const MIME: &str = "text/html";
    if MIME.len() + 1 > capacity as usize {
        return false;
    }
    fill(
        unsafe { std::slice::from_raw_parts_mut(mime, capacity as usize) },
        MIME,
    );
    let body = b"<b>hi</b>";
    let written =
        unsafe { ((*stream).write.unwrap())(stream, body.as_ptr().cast(), body.len() as u64) };
    written == body.len() as i64
}

unsafe extern "C" fn receive(plugin: *const clap_plugin, buffer: *const c_void, size: u32) -> bool {
    let me = unsafe { instance(plugin) };
    let head = if size == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), (size as usize).min(8)) }
    };
    record(with_i(
        kind::D_WEBVIEW_RECEIVE,
        me.serial,
        &[i64::from(size), pack(head)],
    ));
    !faulty(fault::WEBVIEW_REFUSES)
}

static MINI: clap_plugin_mini_curve_display = clap_plugin_mini_curve_display {
    get_curve_count: Some(curve_count),
    render: Some(render),
    set_observed: Some(set_observed),
    get_axis_name: Some(axis_name),
};

unsafe extern "C" fn curve_count(_: *const clap_plugin) -> u32 {
    crate::counted(2)
}

unsafe extern "C" fn render(
    plugin: *const clap_plugin,
    curves: *mut clap_mini_curve_display_curve_data,
    size: u32,
) -> u32 {
    let me = unsafe { instance(plugin) };
    let first = unsafe { &*curves };
    record(with_i(
        kind::D_MINI_RENDER,
        me.serial,
        &[
            i64::from(size),
            i64::from(first.values_count),
            i64::from(first.curve_kind),
        ],
    ));
    let n = size.min(2);
    for index in 0..n as usize {
        let c = unsafe { &mut *curves.add(index) };
        c.curve_kind = [1, 5][index];
        for j in 0..c.values_count as usize {
            unsafe { *c.values.add(j) = (j + 1 + index * 100) as u16 };
        }
    }
    n
}

unsafe extern "C" fn set_observed(plugin: *const clap_plugin, observed: bool) {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_MINI_OBSERVED,
        me.serial,
        &[i64::from(observed)],
    ));
}

unsafe extern "C" fn axis_name(
    plugin: *const clap_plugin,
    curve: u32,
    x: *mut c_char,
    y: *mut c_char,
    capacity: u32,
) -> bool {
    let me = unsafe { instance(plugin) };
    record(with_i(
        kind::D_MINI_AXIS,
        me.serial,
        &[i64::from(curve), i64::from(capacity)],
    ));
    let (xn, yn) = match curve {
        0 => ("Hz", "dB"),
        1 if !faulty(fault::AXIS_REFUSES_SECOND) => ("s", "amp"),
        _ => return false,
    };
    if xn.len().max(yn.len()) + 1 > capacity as usize {
        return false;
    }
    fill(
        unsafe { std::slice::from_raw_parts_mut(x, capacity as usize) },
        xn,
    );
    fill(
        unsafe { std::slice::from_raw_parts_mut(y, capacity as usize) },
        yn,
    );
    true
}

// ---- background work -------------------------------------------------------------------------------

static BG_ACTIVATION: clap_plugin_background_activation = clap_plugin_background_activation {
    activate_from_background_thread: Some(bg_activate),
    deactivate_from_background_thread: Some(bg_deactivate),
};

unsafe fn progress_ext(host: *const clap_host) -> Option<&'static clap_host_background_progress> {
    unsafe { host_ext::<clap_host_background_progress>(host, CLAP_EXT_BACKGROUND_PROGRESS) }
}

unsafe fn canceled(host: *const clap_host) -> i64 {
    unsafe { progress_ext(host).map_or(-1, |e| i64::from((e.is_canceled.unwrap())(host))) }
}

/// What a background call does by the draft mode: blocks on the gate, reports progress, spins until canceled.
unsafe fn background_behaviour(host: *const clap_host) {
    let mode = mode();
    unsafe {
        if mode & mode::BG_REPORT != 0
            && let Some(e) = progress_ext(host)
        {
            (e.progress.unwrap())(host, 0.5, c"half".as_ptr());
        }
        if mode & mode::BG_REPORT_ARG != 0
            && let Some(e) = progress_ext(host)
        {
            (e.progress.unwrap())(host, f64::from_bits(arg(2) as u64), c"arg".as_ptr());
        }
        if mode & mode::BG_BLOCK != 0 {
            super::block_on_gate();
        }
        if mode & mode::BG_UNTIL_CANCELED != 0 {
            while canceled(host) == 0 {
                std::thread::yield_now();
            }
        }
        if mode & mode::BG_TAIL_GATE != 0 {
            super::block_on_gate();
        }
    }
}

unsafe extern "C" fn bg_activate(plugin: *mut clap_plugin, rate: f64, min: u32, max: u32) -> bool {
    let me = unsafe { instance(plugin) };
    IN_CALL.store(true, Ordering::SeqCst);
    let mut r = with_i(
        kind::D_BG_ACTIVATE,
        me.serial,
        &[
            i64::from(min),
            i64::from(max),
            thread_hash(),
            unsafe { canceled(me.host) },
            -1,
        ],
    );
    r.f[0] = rate;
    if mode() & mode::RESERVE_ON_ACTIVATE != 0 {
        r.i[4] = unsafe { reserve(me.host, arg(0)) };
    }
    unsafe { background_behaviour(me.host) };
    r.i[5] = unsafe { canceled(me.host) };
    record(r);
    IN_CALL.store(false, Ordering::SeqCst);
    mode() & mode::BG_REFUSE == 0
}

/// `destroy`: records whether a background activation call was still inside the plugin.
pub(super) fn in_destroy(serial: u32) {
    if exts() == 0 {
        return;
    }
    record(with_i(
        kind::D_DESTROY_IN_CALL,
        serial,
        &[i64::from(IN_CALL.load(Ordering::SeqCst))],
    ));
}

unsafe extern "C" fn bg_deactivate(plugin: *const clap_plugin) {
    let me = unsafe { instance(plugin) };
    let is_audio = unsafe {
        host_ext::<clap_sys::ext::thread_check::clap_host_thread_check>(
            me.host,
            clap_sys::ext::thread_check::CLAP_EXT_THREAD_CHECK,
        )
    }
    .map_or(-1, |t| {
        i64::from(unsafe { (t.is_audio_thread.unwrap())(me.host) })
    });
    unsafe { background_behaviour(me.host) };
    record(with_i(
        kind::D_BG_DEACTIVATE,
        me.serial,
        &[thread_hash(), is_audio],
    ));
}

static BG_STATE: clap_plugin_background_state_context = clap_plugin_background_state_context {
    save_from_background_thread: Some(bg_save),
    load_from_background_thread: Some(bg_load),
};

unsafe extern "C" fn bg_save(
    plugin: *const clap_plugin,
    stream: *const clap_ostream,
    context: u32,
) -> bool {
    let me = unsafe { instance(plugin) };
    unsafe { background_behaviour(me.host) };
    let body = b"bgst";
    let written = unsafe { ((*stream).write.unwrap())(stream, body.as_ptr().cast(), 4) };
    record(with_i(
        kind::D_BG_SAVE,
        me.serial,
        &[i64::from(context), written, thread_hash()],
    ));
    written == 4
}

unsafe extern "C" fn bg_load(
    plugin: *const clap_plugin,
    stream: *const clap_istream,
    context: u32,
) -> bool {
    let me = unsafe { instance(plugin) };
    unsafe { background_behaviour(me.host) };
    let mut buffer = [0u8; 64];
    let mut total = 0usize;
    loop {
        let n = unsafe {
            ((*stream).read.unwrap())(
                stream,
                buffer[total..].as_mut_ptr().cast(),
                (64 - total) as u64,
            )
        };
        if n <= 0 {
            break;
        }
        total += n as usize;
    }
    record(with_i(
        kind::D_BG_LOAD,
        me.serial,
        &[
            i64::from(context),
            total as i64,
            thread_hash(),
            pack(&buffer[..total.min(4)]),
        ],
    ));
    total > 0
}

// ---- hooks in the plugin's own calls ---------------------------------------------------------------

/// `activate`: reserves scratch when the mode says so.
pub(super) unsafe fn in_activate(host: *const clap_host, serial: u32) {
    if mode() & mode::RESERVE_ON_ACTIVATE != 0 {
        let answer = unsafe { reserve(host, arg(0)) };
        record(with_i(
            kind::D_ANSWER,
            serial,
            &[i64::from(op::SCRATCH_RESERVE), answer],
        ));
        if mode() & mode::RESERVE_TWICE_ON_ACTIVATE != 0 {
            let answer = unsafe { reserve(host, arg(2)) };
            record(with_i(
                kind::D_ANSWER,
                serial,
                &[i64::from(op::SCRATCH_RESERVE), answer],
            ));
        }
    }
}

/// A thread-pool task or the `process` that asked for it: records the slot its scratch access gives, under
/// `ACCESS_IN_TASK`. `who` is -1 and -2 for `process` (before and after the request), else the task's index.
pub(super) unsafe fn access_for_task(host: *const clap_host, serial: u32, who: i64) {
    if mode() & mode::ACCESS_IN_TASK == 0 {
        return;
    }
    unsafe {
        if let Some(e) = host_ext::<clap_host_scratch_memory>(host, CLAP_EXT_SCRATCH_MEMORY) {
            let slot = (e.access.unwrap())(host);
            record(with_i(
                kind::D_SCRATCH_TASK,
                serial,
                &[slot as usize as i64, who, thread_hash()],
            ));
        }
    }
}

unsafe fn reserve(host: *const clap_host, bytes: i64) -> i64 {
    unsafe {
        host_ext::<clap_host_scratch_memory>(host, CLAP_EXT_SCRATCH_MEMORY).map_or(-1, |e| {
            i64::from((e.reserve.unwrap())(host, bytes as u32, 2))
        })
    }
}

/// `process`: the scratch, the tuning and the draft events, by the mode.
pub(super) unsafe fn in_process(
    host: *const clap_host,
    serial: u32,
    out: *const clap_output_events,
) {
    let mode = mode();
    unsafe {
        if mode & mode::ACCESS_IN_PROCESS != 0
            && let Some(e) = host_ext::<clap_host_scratch_memory>(host, CLAP_EXT_SCRATCH_MEMORY)
        {
            let first = (e.access.unwrap())(host).cast::<u8>();
            let second = (e.access.unwrap())(host).cast::<u8>();
            let mut back = -1;
            if !first.is_null() {
                *first = 0xAB;
                back = i64::from(*first);
            }
            record(with_i(
                kind::D_SCRATCH,
                serial,
                &[
                    i64::from(!first.is_null()),
                    i64::from(first == second),
                    i64::from((first as usize).is_multiple_of(16)),
                    back,
                ],
            ));
            if mode & mode::BLOCK_AFTER_ACCESS != 0 && i64::from(serial) == arg(1) {
                super::block_on_gate();
            }
        }
        if mode & mode::FILL_SCRATCH != 0
            && let Some(e) = host_ext::<clap_host_scratch_memory>(host, CLAP_EXT_SCRATCH_MEMORY)
        {
            let slot = (e.access.unwrap())(host).cast::<u8>();
            let bytes = usize::try_from(arg(0)).unwrap_or(0);
            let fill = serial as u8;
            let mut lost = 0;
            if !slot.is_null() {
                std::ptr::write_bytes(slot, fill, bytes);
                if mode & mode::BLOCK_AFTER_ACCESS != 0 && i64::from(serial) == arg(1) {
                    super::block_on_gate();
                }
                lost = std::slice::from_raw_parts(slot, bytes)
                    .iter()
                    .filter(|b| **b != fill)
                    .count() as i64;
            }
            record(with_i(
                kind::D_SCRATCH_FILL,
                serial,
                &[slot as usize as i64, lost, bytes as i64],
            ));
        }
        if mode & mode::TUNING_IN_PROCESS != 0
            && let Some(e) = host_ext::<clap_host_tuning>(host, CLAP_EXT_TUNING)
        {
            let play = (e.should_play.unwrap())(host, 3, 2, 60);
            let relative = (e.get_relative.unwrap())(host, 3, 2, 60, 7);
            let mut r = with_i(kind::D_TUNING_PROCESS, serial, &[i64::from(play)]);
            r.f[0] = relative;
            record(r);
        }
        if mode & mode::TUNING_EDGES != 0
            && let Some(e) = host_ext::<clap_host_tuning>(host, CLAP_EXT_TUNING)
        {
            for (channel, key) in [(-1, 60), (16, 60), (2, 128)] {
                let play = (e.should_play.unwrap())(host, 3, channel, key);
                let relative = (e.get_relative.unwrap())(host, 3, channel, key, 0);
                let mut r = with_i(kind::D_TUNING_PROCESS, serial, &[i64::from(play)]);
                r.f[0] = relative;
                record(r);
            }
        }
        if mode & mode::PUSH_DRAFT_OUT != 0
            && let Some(out) = out.as_ref()
        {
            let t = clap_event_trigger {
                header: draft_header(size_of::<clap_event_trigger>(), 2, 1, CLAP_EVENT_TRIGGER),
                trigger_id: 10,
                cookie: TRIGGER_COOKIE as *mut c_void,
                note_id: 4,
                port_index: 0,
                channel: 2,
                key: 61,
            };
            let ok = (out.try_push.unwrap())(out, &t.header);
            record(with_i(
                super::kind::PUSH_RESULT,
                serial,
                &[i64::from(ok), 0],
            ));
            let u = clap_event_tuning {
                header: draft_header(size_of::<clap_event_tuning>(), 3, 2, 0),
                port_index: -1,
                channel: 5,
                tunning_id: 3,
            };
            let ok = (out.try_push.unwrap())(out, &u.header);
            record(with_i(
                super::kind::PUSH_RESULT,
                serial,
                &[i64::from(ok), 1],
            ));
        }
    }
}

fn draft_header(size: usize, time: u32, space_id: u16, type_: u16) -> clap_event_header {
    clap_event_header {
        size: size as u32,
        time,
        space_id,
        type_,
        flags: 0,
    }
}

/// Records a draft event (space 1 or 2) the host sent; `false` for any other.
pub(super) unsafe fn record_event(h: *const clap_event_header, serial: u32) -> bool {
    unsafe {
        let space = (*h).space_id;
        let mut r = rec(kind::D_EVENT, serial);
        r.i[0] = i64::from(space);
        r.i[1] = i64::from((*h).type_);
        match space {
            1 => {
                let e = &*h.cast::<clap_event_trigger>();
                r.i[2] = i64::from(e.trigger_id);
                r.i[3] = e.cookie as i64;
                r.i[4] = i64::from(e.note_id);
                r.i[5] = i64::from(e.port_index);
                r.i[6] = i64::from(e.channel);
                r.i[7] = i64::from(e.key);
            }
            2 => {
                let e = &*h.cast::<clap_event_tuning>();
                r.i[2] = i64::from(e.tunning_id);
                r.i[5] = i64::from(e.port_index);
                r.i[6] = i64::from(e.channel);
            }
            _ => return false,
        }
        record(r);
        true
    }
}

// ---- host calls --------------------------------------------------------------------------------------

/// The draft host calls [`tutti_test_host_call`](super::tutti_test_host_call) makes; `None` when
/// `operation` is none of them. The answer is 0, or -1 when the host lacks the extension.
pub(super) unsafe fn host_call(host: *const clap_host, operation: u32, arg: i64) -> Option<i64> {
    unsafe {
        let missing = Some(-1);
        let serial = super::ui::serial_of(host);
        macro_rules! ext {
            ($t:ty, $id:expr) => {
                match host_ext::<$t>(host, $id) {
                    Some(e) => e,
                    None => return missing,
                }
            };
        }
        let answer = |value: i64| {
            record(with_i(
                kind::D_ANSWER,
                serial,
                &[i64::from(operation), value],
            ));
            Some(value)
        };
        match operation {
            op::PARAM_HOVERED => {
                (ext!(clap_host_param_hovered, CLAP_EXT_PARAM_HOVERED)
                    .update
                    .unwrap())(host, arg as u32);
            }
            op::PARAMS_ORIGIN_CHANGED => {
                (ext!(clap_host_params_origin, CLAP_EXT_PARAMS_ORIGIN)
                    .changed
                    .unwrap())(host);
            }
            op::FLUSH_REQUEST => {
                (ext!(clap_host_flush_events, CLAP_EXT_FLUSH_EVENTS)
                    .request_flush
                    .unwrap())(host);
            }
            op::TRANSPORT_START..=op::TRANSPORT_TIME_SIGNATURE => {
                let t = ext!(clap_host_transport_control, CLAP_EXT_TRANSPORT_CONTROL);
                match operation {
                    op::TRANSPORT_START => (t.request_start.unwrap())(host),
                    op::TRANSPORT_STOP => (t.request_stop.unwrap())(host),
                    op::TRANSPORT_CONTINUE => (t.request_continue.unwrap())(host),
                    op::TRANSPORT_PAUSE => (t.request_pause.unwrap())(host),
                    op::TRANSPORT_TOGGLE_PLAY => (t.request_toggle_play.unwrap())(host),
                    op::TRANSPORT_JUMP => (t.request_jump.unwrap())(host, arg),
                    op::TRANSPORT_LOOP_REGION => {
                        (t.request_loop_region.unwrap())(host, arg, arg * 2)
                    }
                    op::TRANSPORT_TOGGLE_LOOP => (t.request_toggle_loop.unwrap())(host),
                    op::TRANSPORT_ENABLE_LOOP => (t.request_enable_loop.unwrap())(host, arg != 0),
                    op::TRANSPORT_RECORD => (t.request_record.unwrap())(host, arg != 0),
                    op::TRANSPORT_TOGGLE_RECORD => (t.request_toggle_record.unwrap())(host),
                    op::TRANSPORT_TEMPO => (t.request_tempo.unwrap())(host, arg as f64 / 100.0),
                    _ => (t.request_time_signature.unwrap())(host, (arg >> 16) as u16, arg as u16),
                }
            }
            op::UNDO_BEGIN..=op::UNDO_WANTS_CONTEXT => {
                let u = ext!(clap_host_undo, CLAP_EXT_UNDO);
                match operation {
                    op::UNDO_BEGIN => (u.begin_change.unwrap())(host),
                    op::UNDO_CANCEL => (u.cancel_change.unwrap())(host),
                    op::UNDO_CHANGE_MADE => {
                        let delta = b"delta!";
                        match arg {
                            0 => (u.change_made.unwrap())(
                                host,
                                c"Edit".as_ptr(),
                                delta.as_ptr().cast(),
                                delta.len(),
                                true,
                            ),
                            1 => (u.change_made.unwrap())(
                                host,
                                c"Snapshot".as_ptr(),
                                ptr::null(),
                                0,
                                true,
                            ),
                            2 => (u.change_made.unwrap())(
                                host,
                                c"bad\xFF".as_ptr(),
                                ptr::null(),
                                0,
                                false,
                            ),
                            _ => (u.change_made.unwrap())(
                                host,
                                c"Redo only".as_ptr(),
                                delta.as_ptr().cast(),
                                delta.len(),
                                false,
                            ),
                        }
                    }
                    op::UNDO_REQUEST_UNDO => (u.request_undo.unwrap())(host),
                    op::UNDO_REQUEST_REDO => (u.request_redo.unwrap())(host),
                    _ => (u.set_wants_context_updates.unwrap())(host, arg != 0),
                }
            }
            op::TRIGGERS_RESCAN => {
                (ext!(clap_host_triggers, CLAP_EXT_TRIGGERS).rescan.unwrap())(host, arg as u32);
            }
            op::TRIGGERS_CLEAR => {
                (ext!(clap_host_triggers, CLAP_EXT_TRIGGERS).clear.unwrap())(
                    host,
                    (arg >> 32) as u32,
                    arg as u32,
                );
            }
            op::MINI_GET_HINTS => {
                let m = ext!(clap_host_mini_curve_display, CLAP_EXT_MINI_CURVE_DISPLAY);
                let mut hints = clap_mini_curve_display_curve_hints {
                    x_min: 0.0,
                    x_max: 0.0,
                    y_min: 0.0,
                    y_max: 0.0,
                };
                let ok = (m.get_hints.unwrap())(host, arg as u32, &raw mut hints);
                let mut r = with_i(kind::D_HINTS, serial, &[i64::from(ok)]);
                r.f = [hints.x_min, hints.x_max];
                record(r);
                let mut r = rec(kind::D_HINTS_Y, serial);
                r.f = [hints.y_min, hints.y_max];
                record(r);
            }
            op::MINI_SET_DYNAMIC => {
                (ext!(clap_host_mini_curve_display, CLAP_EXT_MINI_CURVE_DISPLAY)
                    .set_dynamic
                    .unwrap())(host, arg != 0);
            }
            op::MINI_CHANGED => {
                (ext!(clap_host_mini_curve_display, CLAP_EXT_MINI_CURVE_DISPLAY)
                    .changed
                    .unwrap())(host, arg as u32);
            }
            op::RESOURCE_REQUEST => {
                let e = ext!(clap_host_resource_directory, CLAP_EXT_RESOURCE_DIRECTORY);
                return answer(i64::from((e.request_directory.unwrap())(host, arg != 0)));
            }
            op::RESOURCE_RELEASE => {
                (ext!(clap_host_resource_directory, CLAP_EXT_RESOURCE_DIRECTORY)
                    .release_directory
                    .unwrap())(host, arg != 0);
            }
            op::SCRATCH_RESERVE => {
                let e = ext!(clap_host_scratch_memory, CLAP_EXT_SCRATCH_MEMORY);
                return answer(i64::from((e.reserve.unwrap())(host, arg as u32, 1)));
            }
            op::SCRATCH_ACCESS => {
                let e = ext!(clap_host_scratch_memory, CLAP_EXT_SCRATCH_MEMORY);
                return answer(i64::from(!(e.access.unwrap())(host).is_null()));
            }
            op::WEBVIEW_SEND => {
                let e = ext!(clap_host_webview, CLAP_EXT_WEBVIEW);
                let body = vec![0xABu8; arg as usize];
                return answer(i64::from((e.send.unwrap())(
                    host,
                    body.as_ptr().cast(),
                    body.len() as u32,
                )));
            }
            op::TUNING_COUNT => {
                return answer(i64::from((ext!(clap_host_tuning, CLAP_EXT_TUNING)
                    .get_tuning_count
                    .unwrap())(host)));
            }
            op::TUNING_INFO => {
                let e = ext!(clap_host_tuning, CLAP_EXT_TUNING);
                let mut info = clap_tuning_info {
                    tuning_id: 0,
                    name: [0; 256],
                    is_dynamic: false,
                };
                let ok = (e.get_info.unwrap())(host, arg as u32, &raw mut info);
                record(with_i(
                    kind::D_TUNING_INFO,
                    serial,
                    &[
                        i64::from(ok),
                        i64::from(info.tuning_id),
                        text(info.name.as_ptr()),
                        i64::from(info.is_dynamic),
                    ],
                ));
            }
            op::TUNING_RELATIVE => {
                let e = ext!(clap_host_tuning, CLAP_EXT_TUNING);
                let v =
                    (e.get_relative.unwrap())(host, 3, (arg >> 8) as i32, (arg & 0xff) as i32, 0);
                return answer((v * 1000.0).round() as i64);
            }
            op::TUNING_SHOULD_PLAY => {
                let e = ext!(clap_host_tuning, CLAP_EXT_TUNING);
                return answer(i64::from((e.should_play.unwrap())(
                    host,
                    3,
                    (arg >> 8) as i32,
                    (arg & 0xff) as i32,
                )));
            }
            op::BG_IS_CANCELED => return answer(canceled(host)),
            op::BG_PROGRESS => {
                let Some(e) = progress_ext(host) else {
                    return missing;
                };
                (e.progress.unwrap())(host, arg as f64 / 100.0, c"step".as_ptr());
            }
            op::THREAD_HASH => return Some(thread_hash()),
            op::HAS_DRAFT_EXT => {
                let Some(id) = DRAFT_HOST_EXTS.get(arg as usize) else {
                    return missing;
                };
                return Some(i64::from(
                    !((*host).get_extension.unwrap())(host, id.as_ptr()).is_null(),
                ));
            }
            _ => return None,
        }
        Some(0)
    }
}

// ---- factories ---------------------------------------------------------------------------------------

/// The draft factory `id` names, or null.
pub(super) fn factory(id: &CStr) -> *const c_void {
    if id == CLAP_PLUGIN_INVALIDATION_FACTORY_ID {
        (&raw const INVALIDATION).cast()
    } else if id == CLAP_PLUGIN_STATE_CONVERTER_FACTORY_ID {
        (&raw const CONVERTERS).cast()
    } else {
        ptr::null()
    }
}

static INVALIDATION: clap_plugin_invalidation_factory = clap_plugin_invalidation_factory {
    count: Some(source_count),
    get: Some(source_get),
    refresh: Some(source_refresh),
};

/// Absolute on the target OS: a drive-less "/usr" is relative on Windows.
#[cfg(not(windows))]
const SOURCE_DIRS: [&CStr; 2] = [c"/usr/lib/clap", c"/opt/plugins"];
#[cfg(windows)]
const SOURCE_DIRS: [&CStr; 2] = [c"C:\\Program Files\\Common Files\\CLAP", c"D:\\plugins"];

static SOURCES: [clap_plugin_invalidation_source; 2] = [
    clap_plugin_invalidation_source {
        directory: SOURCE_DIRS[0].as_ptr(),
        filename_glob: c"*.clap".as_ptr(),
        recursive_scan: true,
    },
    clap_plugin_invalidation_source {
        directory: SOURCE_DIRS[1].as_ptr(),
        filename_glob: c"x?.so".as_ptr(),
        recursive_scan: false,
    },
];

static RELATIVE_SOURCE: clap_plugin_invalidation_source = clap_plugin_invalidation_source {
    directory: c"plugins/clap".as_ptr(),
    filename_glob: c"*.clap".as_ptr(),
    recursive_scan: false,
};

unsafe extern "C" fn source_count(_: *const clap_plugin_invalidation_factory) -> u32 {
    crate::counted(2)
}

unsafe extern "C" fn source_get(
    _: *const clap_plugin_invalidation_factory,
    index: u32,
) -> *const clap_plugin_invalidation_source {
    // Index 2 and up are not there; the header makes no promise about them.
    if index == 1 && faulty(fault::SOURCE_NULL_SECOND) {
        return ptr::null();
    }
    if index == 1 && faulty(fault::SOURCE_RELATIVE_SECOND) {
        return &RELATIVE_SOURCE;
    }
    SOURCES
        .get(index as usize)
        .map_or(ptr::null(), ptr::from_ref)
}

/// Answers false (the plugin needs to be reloaded) when the draft argument 0 is 0.
unsafe extern "C" fn source_refresh(_: *const clap_plugin_invalidation_factory) -> bool {
    arg(0) != 0
}

static CONVERTERS: clap_plugin_state_converter_factory = clap_plugin_state_converter_factory {
    count: Some(converter_count),
    get_descriptor: Some(converter_descriptor),
    create: Some(converter_create),
};

static CONVERTER_DESCRIPTOR: clap_plugin_state_converter_descriptor =
    clap_plugin_state_converter_descriptor {
        clap_version: CLAP_VERSION,
        src_plugin_id: clap_universal_plugin_id {
            abi: c"clap".as_ptr(),
            id: c"a.b".as_ptr(),
        },
        dst_plugin_id: clap_universal_plugin_id {
            abi: c"vst3".as_ptr(),
            id: c"C0FFEE".as_ptr(),
        },
        id: c"conv".as_ptr(),
        name: c"Converter".as_ptr(),
        vendor: c"Acme".as_ptr(),
        version: ptr::null(),
        description: ptr::null(),
    };

unsafe extern "C" fn converter_count(_: *const clap_plugin_state_converter_factory) -> u32 {
    crate::counted(1)
}

unsafe extern "C" fn converter_descriptor(
    _: *const clap_plugin_state_converter_factory,
    index: u32,
) -> *const clap_plugin_state_converter_descriptor {
    if index == 0 {
        &raw const CONVERTER_DESCRIPTOR
    } else {
        ptr::null()
    }
}

unsafe extern "C" fn converter_create(
    _: *const clap_plugin_state_converter_factory,
    id: *const c_char,
) -> *mut clap_plugin_state_converter {
    if unsafe { CStr::from_ptr(id) } != c"conv" {
        return ptr::null_mut();
    }
    record(rec(kind::D_ANSWER, 0));
    let converter = Box::new(clap_plugin_state_converter {
        desc: &raw const CONVERTER_DESCRIPTOR,
        converter_data: ptr::null_mut(),
        destroy: Some(converter_destroy),
        convert_state: Some(convert_state),
        convert_normalized_value: Some(convert_normalized),
        convert_plain_value: None,
    });
    Box::into_raw(converter)
}

unsafe extern "C" fn converter_destroy(c: *mut clap_plugin_state_converter) {
    drop(unsafe { Box::from_raw(c) });
}

/// Writes the source bytes reversed; an empty source is refused with the text "empty".
unsafe extern "C" fn convert_state(
    _: *mut clap_plugin_state_converter,
    src: *const clap_istream,
    dst: *const clap_ostream,
    error: *mut c_char,
    error_size: usize,
) -> bool {
    let mut all = Vec::new();
    let mut buffer = [0u8; 32];
    loop {
        let n = unsafe { ((*src).read.unwrap())(src, buffer.as_mut_ptr().cast(), 32) };
        if n <= 0 {
            break;
        }
        all.extend_from_slice(&buffer[..n as usize]);
    }
    if all.is_empty() {
        fill(
            unsafe { std::slice::from_raw_parts_mut(error, error_size) },
            "empty",
        );
        return false;
    }
    all.reverse();
    let written = unsafe { ((*dst).write.unwrap())(dst, all.as_ptr().cast(), all.len() as u64) };
    written == all.len() as i64
}

/// Source parameter 1 is destination parameter 2 at half the value; the others have no answer.
unsafe extern "C" fn convert_normalized(
    _: *mut clap_plugin_state_converter,
    id: u32,
    value: f64,
    out_id: *mut u32,
    out_value: *mut f64,
) -> bool {
    if id != 1 {
        return false;
    }
    unsafe {
        *out_id = 2;
        *out_value = value * 0.5;
    }
    true
}
