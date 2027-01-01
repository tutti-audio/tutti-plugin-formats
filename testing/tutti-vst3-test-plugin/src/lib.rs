//! A small VST 3 plugin that records what its host sent, as an independent witness for `tutti-vst3`'s tests.
//!
//! It depends on `tutti-vst3-sys` and std only, and implements the plugin side of the interfaces directly
//! (no SDK, no helper framework). The library exports the module's entry points (`ModuleEntry` and
//! `ModuleExit` on Linux, `bundleEntry` and `bundleExit` on macOS, `InitDll` and `ExitDll` on Windows; each
//! counted), `GetPluginFactory`, and a handful of C functions the test calls on the same image the host
//! loaded:
//!
//! - [`tutti_test_take_record`] pops the oldest [`Record`] of what the host did; [`tutti_test_take_text`]
//!   pops the oldest text a [`kind::TEXT`] record announced;
//! - [`tutti_test_counts`] reads the [`Counts`] (module entry and exit, factories and objects created and
//!   alive, `addRef` and `release` calls, dropped records); [`tutti_test_current_thread`] the id the
//!   records' `thread` uses;
//! - [`tutti_test_set_exts`] and [`tutti_test_set_fault`] choose which optional interfaces answer
//!   ([`ext`]) and which answers are malformed ([`fault`](mod@fault)); [`tutti_test_set_result`] overrides the
//!   `tresult` of a named call ([`call`]); [`tutti_test_set_latency`] and [`tutti_test_set_tail`] set what
//!   `getLatencySamples` and `getTailSamples` answer; [`tutti_test_reset`] undoes all of these;
//! - [`tutti_test_host_call`] makes the plugin call the host ([`host_call`](mod@host_call)) from the calling thread;
//! - [`tutti_test_retained_call`] and [`tutti_test_over_release`] call the process-time objects the
//!   plugin kept under [`ext::RETAIN`], after `process` returned ([`retained`]);
//! - [`tutti_test_set_view_exts`] and [`tutti_test_set_view_fault`] script the editor view ([`view_ext`],
//!   [`view_fault`]); [`tutti_test_view_call`] makes the plugin call the host's frame, run loop or context
//!   menu from the calling thread ([`view_call`]);
//! - [`tutti_test_set_extra_exts`] and [`tutti_test_set_extra_fault`] script the units, programs, note
//!   expression, MIDI mapping and the other optional interfaces of [`extras`] ([`extra_ext`], [`extra_fault`],
//!   [`extra_call`]); [`tutti_test_extra_received`] reads what their data calls were given;
//! - [`tutti_test_set_dx`], [`tutti_test_dx_config`] and [`tutti_test_dx_call`] script the data exchange
//!   ([`exchange`]): which receiver answers ([`dx_ext`]), which calls break the header ([`dx_fault`]), the queue it
//!   opens, what `process` locks and frees, and the calls it makes to the host ([`dx_call`]);
//! - [`tutti_test_class_tuid`] writes a class id;
//! - a library loaded from a path that holds `bad-class` (a copy of it in a directory of that name: a patched
//!   copy would break a macOS code signature) gives its third class (index 2) a negative cardinality in
//!   every class-info call, which a host reads as a malformed record; the other classes are valid.
//!
//! # The classes
//!
//! The factory (`IPluginFactory3`, so `IPluginFactory2` and `IPluginFactory`) lists four classes, in this
//! order ([`class`]): 0 "Tutti Test Gain" (`kVstAudioEffectClass`, sub categories "Fx"; a two-component
//! plugin: its controller is class 1), 1 "Tutti Test Gain Controller" (`kVstComponentControllerClass`), 2
//! "Tutti Test Instrument" (`kVstAudioEffectClass`, "Instrument|Synth"; a single-component plugin: the
//! component object is its own `IEditController`) and 3 "Tutti Test Compatibility"
//! (`kPluginCompatibilityClass`; its `IPluginCompatibility::getCompatibilityJSON` writes
//! [`factory::COMPAT_JSON`]). The class ids are [`GAIN_CLASS`], [`GAIN_CONTROLLER_CLASS`],
//! [`INSTRUMENT_CLASS`] and [`COMPAT_CLASS`] (bytes of a `TUID` in the running OS's order; the functions
//! [`gain_class_tuid`] and its siblings return the same). The factory's vendor, url and email are fixed and
//! its flags are `kUnicode`; `setHostContext` records the context ([`kind::SET_HOST_CONTEXT`]).
//!
//! # The components
//!
//! The gain effect has audio input 0 "Main In" (stereo, main, default active), audio input 1 "Aux In" (mono,
//! aux, not default active) and audio output 0 "Main Out" (stereo, main, default active). The instrument has
//! no audio input, audio output 0 (stereo), event input 0 "Notes" (16 channels, default active) and event
//! output 0 "Notes Out" (16 channels). Both implement `IComponent`, `IAudioProcessor`,
//! `IProcessContextRequirements` ([`ext::PROCESS_CONTEXT_REQUIREMENTS`]; it asks for the system time, the
//! tempo and the transport state; [`ext::NO_SYSTEM_TIME`] leaves the system time out), `IAudioPresentationLatency` ([`ext::PRESENTATION_LATENCY`]) and
//! `IConnectionPoint` ([`ext::CONNECTION_POINT`], on by default). `setBusArrangements` accepts mono and
//! stereo for each bus (and `kEmpty` under [`ext::EMPTY_ARRANGEMENTS`]) and answers `kResultFalse` and keeps its
//! own arrangement for anything else.
//! `process` records everything it was given before it does anything ([`kind::PROCESS`] and its
//! siblings); the gain effect writes `input * gain` (plus the aux input when its bus is active) where the
//! gain follows parameter 7 sample-accurately, and the block's peak to parameter 9 at offset 0; the instrument
//! plays a sine at the pitch of the held note (A3 = 440 Hz is note 69) and copies each input event to its
//! output list. Both render 32 and 64-bit samples.
//!
//! The plugin tracks the lifecycle of each object (Created, Initialized, SetupDone, Active, Processing,
//! Terminated: [`lifecycle`]) and records [`kind::ILLEGAL`] when the host calls out of the order the header
//! states. The legal states of each call are in `component.rs`.
//!
//! # The controllers
//!
//! The gain controller and the instrument's own controller face implement `IEditController`,
//! `IEditController2` ([`ext::EDIT_CONTROLLER2`]) and `IConnectionPoint`. They have three parameters: id 7
//! "Gain" (can automate; plain = normalized * 2; default 0.5), id 9 "Meter" (read-only) and id 11 "Hidden"
//! (hidden). The parameters' values do not follow what the host sets: `getParamNormalized` answers a
//! constant per parameter (Gain 0.25, Meter 0.5, Hidden 0.75), whatever `setParamNormalized` or a state load
//! said. A test that checks a value arrived reads what the plugin recorded or the state it saved. The
//! component's state is the four bytes of its gain as an `f32` (little-endian; the default is 1.0); the
//! controller's state is the four bytes of [`CONTROLLER_STATE`]. `createView` answers null unless
//! [`view_ext::VIEW`] is set (see [`view`]).
//!
//! # The script
//!
//! Everything the plugin does beyond the above is chosen through its exported functions: the optional
//! interfaces ([`ext`]), the faults ([`fault`](mod@fault)), the `tresult` of each call ([`call`]) and the calls it makes
//! to the host ([`host_call`](mod@host_call)). It calls the host on its own only where VST 3 requires it (to keep the host
//! context and the component handler, and to ask the host context for the interfaces it implements: those
//! are recorded as [`kind::HOST_QUERY`]).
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
    clippy::not_unsafe_ptr_arg_deref,
    reason = "the plugin stands in for a third party's: every function is the C ABI of VST 3, which is its contract"
)]
#![allow(
    clippy::unnecessary_cast,
    reason = "the SDK's enum constants are `c_uint` on unix and `c_int` on Windows: the casts are no-ops on one of them"
)]
#![allow(
    unsafe_op_in_unsafe_fn,
    non_snake_case,
    reason = "the interface methods keep the SDK's names; their bodies are one big unsafe context"
)]

pub mod component;
pub mod controller;
pub mod exchange;
pub mod extras;
pub mod factory;
pub mod host_calls;
pub mod ids;
pub mod record;
pub mod retain;
pub mod state;
pub mod view;

mod blob;
mod com;
mod conn;
mod object;
mod process;
mod text;
#[cfg(target_os = "linux")]
mod view_loop;
mod view_menu;
mod where_loaded;

#[cfg(not(windows))]
use std::ffi::c_void;
use std::sync::atomic::Ordering;

use tutti_vst3_sys::Steinberg::IPluginFactory;

pub use blob::which;
pub use controller::{CONTROLLER_STATE, param};
pub use exchange::{dx_call, dx_ext, dx_fault};
pub use extras::{extra_call, extra_ext, extra_fault};
pub use host_calls::host_call;
pub use ids::{
    COMPAT_CLASS, GAIN_CLASS, GAIN_CONTROLLER_CLASS, INSTRUMENT_CLASS, UNKNOWN_CLASS, class,
    compat_class_tuid, gain_class_tuid, gain_controller_class_tuid, instrument_class_tuid,
};
pub use record::{Record, kind, lifecycle, role};
pub use retain::retained;
pub use state::{BAD_TRESULT, Counts, NO_OVERRIDE, call, ext, fault};
pub use view::{view_call, view_ext, view_fault};

/// The path of the built test plugin library, for a program that does not sit beside it in the target
/// directory (a doctest, which cargo runs from a temporary directory).
///
/// It looks above the running executable first (a test or an example is built under the library's profile
/// directory), then above the directory this crate was built in, which is the profile directory too. Build
/// the library first (`cargo build -p tutti-vst3-test-plugin`).
///
/// # Panics
///
/// When the library is in neither place.
pub fn library_path() -> std::path::PathBuf {
    let name = format!(
        "{}tutti_vst3_test_plugin{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let exe = std::env::current_exe().expect("the running executable's path");
    let built_in = std::path::Path::new(env!("OUT_DIR"));
    exe.ancestors()
        .skip(1)
        .chain(built_in.ancestors())
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!("{name} was not found: build the workspace (`cargo build -p tutti-vst3-test-plugin`) first")
        })
}

fn module_entry() -> bool {
    state::MODULE_ENTRY.fetch_add(1, Ordering::SeqCst);
    let ok = !state::fault(fault::ENTRY_FAILS);
    record::push(
        kind::MODULE_ENTRY,
        i64::from(ok),
        0,
        0,
        state::next_seq(),
        0.0,
    );
    ok
}

fn module_exit() -> bool {
    state::MODULE_EXIT.fetch_add(1, Ordering::SeqCst);
    let ok = !state::fault(fault::EXIT_FAILS);
    record::push(
        kind::MODULE_EXIT,
        i64::from(ok),
        0,
        0,
        state::next_seq(),
        0.0,
    );
    ok
}

/// The module entry on Linux (and the other unix systems that are not macOS): `bool ModuleEntry(void*)`.
#[cfg(all(unix, not(target_os = "macos")))]
#[unsafe(no_mangle)]
pub extern "C" fn ModuleEntry(_library_handle: *mut c_void) -> bool {
    module_entry()
}

/// The module exit on Linux: `bool ModuleExit()`.
#[cfg(all(unix, not(target_os = "macos")))]
#[unsafe(no_mangle)]
pub extern "C" fn ModuleExit() -> bool {
    module_exit()
}

/// The bundle entry on macOS: `bool bundleEntry(CFBundleRef)`.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn bundleEntry(_bundle: *mut c_void) -> bool {
    module_entry()
}

/// The bundle exit on macOS: `bool bundleExit()`.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn bundleExit() -> bool {
    module_exit()
}

/// The module entry on Windows: `bool InitDll()`.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "system" fn InitDll() -> bool {
    module_entry()
}

/// The module exit on Windows: `bool ExitDll()`.
#[cfg(windows)]
#[unsafe(no_mangle)]
pub extern "system" fn ExitDll() -> bool {
    module_exit()
}

/// The module's factory: one reference, the caller's. Null under [`fault::FACTORY_NULL`].
#[unsafe(no_mangle)]
pub extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    state::FACTORY_CREATED.fetch_add(1, Ordering::SeqCst);
    let null = state::fault(fault::FACTORY_NULL);
    record::push(
        kind::GET_FACTORY,
        i64::from(!null),
        0,
        0,
        state::next_seq(),
        0.0,
    );
    if null {
        return std::ptr::null_mut();
    }
    com::create(factory::Factory::new()) as *mut IPluginFactory
}

/// Pops the oldest record into `out`; false if there is none (or `out` is null).
///
/// A record the plugin made while `process` ran under [`ext::QUIET`] is taken after the queue's.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_take_record(out: *mut Record) -> bool {
    if out.is_null() {
        return false;
    }
    match record::take() {
        Some(r) => {
            out.write(r);
            true
        }
        None => false,
    }
}

/// Pops the oldest text a [`kind::TEXT`] record announced: copies at most `cap` UTF-16 units to `buf` and
/// answers its full length in units (an unpaired surrogate is kept as it was); -1 if there is none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_take_text(buf: *mut u16, cap: u32) -> i32 {
    match record::take_text() {
        Some(t) => {
            if !buf.is_null() {
                let n = t.len().min(cap as usize);
                std::ptr::copy_nonoverlapping(t.as_ptr(), buf, n);
            }
            t.len() as i32
        }
        None => -1,
    }
}

/// Writes the [`Counts`] to `out`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_counts(out: *mut Counts) {
    if !out.is_null() {
        out.write(state::counts());
    }
}

/// The id of the calling thread, the number the records' `thread` holds for records made on it.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_current_thread() -> u64 {
    record::current_thread()
}

/// Chooses the optional interfaces and modes ([`ext`]). The default is [`ext::CONNECTION_POINT`].
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_exts(bits: u32) {
    state::EXTS.store(bits, Ordering::SeqCst);
}

/// Chooses the malformed answers ([`fault`](mod@fault)). The default is none.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_fault(bits: u64) {
    state::FAULTS.store(bits, Ordering::SeqCst);
}

/// Overrides the `tresult` the call `call` ([`call`]) answers with `tresult`, which is the running OS's
/// value (`kResultOk`, `kNotImplemented`, ... of the bindings). [`NO_OVERRIDE`] (`i32::MIN`) undoes it.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_result(call: u32, tresult: i32) {
    state::set_result(call, tresult);
}

/// What `getLatencySamples` answers.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_latency(samples: u32) {
    state::LATENCY.store(samples, Ordering::SeqCst);
}

/// What `getTailSamples` answers.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_tail(samples: u32) {
    state::TAIL.store(samples, Ordering::SeqCst);
}

/// Restores the default script: the default exts, no fault, no override, latency and tail 0. Records and
/// counts are kept.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_reset() {
    state::EXTS.store(ext::CONNECTION_POINT, Ordering::SeqCst);
    state::FAULTS.store(0, Ordering::SeqCst);
    for c in 0..call::COUNT {
        state::set_result(c, NO_OVERRIDE);
    }
    state::LATENCY.store(0, Ordering::SeqCst);
    state::TAIL.store(0, Ordering::SeqCst);
    controller::reset_values();
    extras::reset();
    exchange::reset();
    blob::set_blob(0, None);
    blob::set_blob(1, None);
    blob::set_script(Vec::new());
    view::reset();
}

/// Copies the blob the last state call of `which` ([`which`]) read into `buf` (at most `cap` bytes) and
/// answers its length; -1 if there was none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_received_state(which: u32, buf: *mut u8, cap: u32) -> i64 {
    match blob::received_blob(which) {
        Some(bytes) => {
            if !buf.is_null() {
                let n = bytes.len().min(cap as usize);
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n);
            }
            bytes.len() as i64
        }
        None => -1,
    }
}

/// Chooses what `getState` writes: `which` 0 the component's, 1 the controller's; `len` bytes at `bytes`
/// (`len` 0 is an empty blob). [`tutti_test_reset`] restores the defaults.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_set_state(which: u32, bytes: *const u8, len: u32) {
    let blob = if len == 0 || bytes.is_null() {
        Vec::new()
    } else {
        std::slice::from_raw_parts(bytes, len as usize).to_vec()
    };
    blob::set_blob(which, Some(blob));
}

/// Writes four more bytes to the stream [`fault::STATE_KEEP_STREAM`] kept, after its call: the `tresult`
/// the host gave, or -1 if none is kept.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_state_late_write() -> i32 {
    blob::late_write()
}

/// Releases the stream [`fault::STATE_KEEP_STREAM`] kept.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_state_release() {
    blob::release_kept();
}

/// Sets the state script: `count` steps of four `i64`s `[phase, op, a, b]` each, run on the stream of every
/// state call (phase 0 before the blob is read or written, 1 after). Ops: 0 `seek(a, mode b)`, 1 `tell`, 2
/// `getStreamSize`, 3 `setStreamSize(a)`, 4 write `a` bytes of the value `b`, 5 read `a` bytes, 6
/// `tell(nullptr)`. Each answer is a [`kind::STATE_OP`] record. [`tutti_test_reset`] clears it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_state_script(steps: *const i64, count: u32) {
    let steps = if steps.is_null() || count == 0 {
        Vec::new()
    } else {
        std::slice::from_raw_parts(steps as *const [i64; 4], count as usize).to_vec()
    };
    blob::set_script(steps);
}

/// Reads the message [`fault::MESSAGE_KEEP`] kept and records a [`kind::KEPT_MESSAGE`]; false if none is kept.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_kept_message_read() -> bool {
    conn::read_kept()
}

/// Lets the kept message go.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_kept_message_release() {
    conn::release_kept();
}

/// Writes the 16 bytes of the class id of [`class`] `index` to `out`; false for another index.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_class_tuid(index: u32, out: *mut u8) -> bool {
    let id = match i64::from(index) {
        class::GAIN => GAIN_CLASS,
        class::GAIN_CONTROLLER => GAIN_CONTROLLER_CLASS,
        class::INSTRUMENT => INSTRUMENT_CLASS,
        class::COMPAT => COMPAT_CLASS,
        _ => return false,
    };
    if out.is_null() {
        return false;
    }
    std::ptr::copy_nonoverlapping(id.as_ptr(), out, 16);
    true
}

/// Makes the plugin call the host from the calling thread ([`host_call`](mod@host_call)): `kind` which call, `a` and `b`
/// its arguments, `out` (may be null) receives the [`kind::HOST_CALL`] record, which is also queued.
/// Answers the `tresult` the host gave, or one of the codes of [`host_call`](mod@host_call).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_host_call(kind: u32, a: i64, b: f64, out: *mut Record) -> i32 {
    host_calls::host_call(kind, a, b, out)
}

/// Calls the process-time object the plugin kept under [`ext::RETAIN`] ([`retained`]): `kind` which call, `a`
/// its argument, `out` (may be null) receives the [`kind::RETAINED_CALL`] record. Answers the count, the
/// `tresult`, or 1 or 0 for a pointer that is or is not non-null; [`retained::NO_RETAINED`] if the object was
/// not kept.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_retained_call(kind: u32, a: i64, out: *mut Record) -> i32 {
    retain::call(kind, a, out)
}

/// Takes one more reference to each kept process-time object and never gives it back; the objects answer
/// [`tutti_test_retained_call`] after the plugin is gone. Answers how many it held.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_hold_kept() -> u32 {
    retain::hold_kept()
}

/// Takes a reference to the component handler and never gives it back, so that
/// [`tutti_test_host_call`] still reaches it after the plugin is gone. Answers whether there was a
/// handler.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_hold_handler() -> bool {
    object::handler_hold()
}

/// Releases each kept process-time object `n + 1` times in all: the reference the plugin owns and `n` it does
/// not. The plugin forgets them. The host must survive another block.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_over_release(n: u32) {
    retain::over_release(n);
}

/// Chooses which interfaces of [`extras`] answer ([`extra_ext`]). The default is none.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_extra_exts(bits: u32) {
    extras::EXTRA_EXTS.store(bits, Ordering::SeqCst);
}

/// Chooses the malformed answers of [`extras`] ([`extra_fault`]). The default is none.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_extra_fault(bits: u64) {
    extras::EXTRA_FAULTS.store(bits, Ordering::SeqCst);
}

/// Copies at most `cap` bytes of what the last data call of [`extras`] read to `buf` and answers their
/// full count; -1 if none was read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_extra_received(buf: *mut u8, cap: u32) -> i64 {
    match extras::received() {
        Some(bytes) => {
            if !buf.is_null() {
                let n = bytes.len().min(cap as usize);
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n);
            }
            bytes.len() as i64
        }
        None => -1,
    }
}

/// Reads from, or lets go of, the attribute list [`extra_fault::CHANNEL_KEEP`] kept: `op` 0 reads
/// "channel index" and answers the `tresult`, `op` 2 answers the value read (`i32::MIN` if it cannot be read),
/// `op` 1 lets the list go (0); -1000 if none is kept.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_extra_kept(op: u32) -> i32 {
    extras::context::kept(op)
}

/// Chooses the view's optional interfaces and modes ([`view_ext`]). The default is none.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_view_exts(bits: u32) {
    view::set_exts(bits);
}

/// Chooses the view's malformed answers and callbacks ([`view_fault`]). The default is none.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_view_fault(bits: u64) {
    view::set_faults(bits);
}

/// Makes the plugin call the host's frame, run loop or context menu from the calling thread
/// ([`view_call`]): `kind` which call, `a`, `b`, `c` its arguments, `out` (may be null) receives the
/// [`kind::VIEW_CALL`] record, which is also queued. Answers the `tresult` the host gave, or one of the codes
/// of [`view_call`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_view_call(
    kind: u32,
    a: i64,
    b: i64,
    c: i64,
    out: *mut Record,
) -> i32 {
    view::call_view(kind, a, b, c, out)
}

/// Chooses what the plugin does with the data exchange ([`dx_ext`]) and which of its calls break the header
/// ([`dx_fault`]). The default is nothing. [`tutti_test_reset`] restores it.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_set_dx(ext: u32, fault: u64) {
    exchange::set_script(ext, fault);
}

/// Chooses the queue the plugin opens: the size of a block, the number of blocks, the alignment (0 for the
/// default), the user context, and how many blocks each `process` locks.
#[unsafe(no_mangle)]
pub extern "C" fn tutti_test_dx_config(
    block_size: u32,
    blocks: u32,
    alignment: u32,
    user_context: u32,
    per_process: u32,
) {
    exchange::set_config(block_size, blocks, alignment, user_context, per_process);
}

/// Makes the plugin call the host's `IDataExchangeHandler` from the calling thread ([`dx_call`]): `kind`
/// which call, `a` its argument, `out` (may be null) receives the [`kind::DX_CALL`] record, which is also
/// queued. Answers the `tresult` the host gave, or one of the codes of [`dx_call`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn tutti_test_dx_call(kind: u32, a: i64, out: *mut Record) -> i32 {
    exchange::call(kind, a, out)
}
