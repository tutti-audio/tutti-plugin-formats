//! The `ara_shell_*` functions a test calls through a second handle on the loaded library: the C plug-in's
//! configuration and log, and the shells' own modes. Each is `unsafe` to call: the plug-in's state is global
//! and single-threaded, as `tutti-ara-test-plugin` says.
#![allow(
    unsafe_code,
    unreachable_pub,
    reason = "the exported doors of a test plug-in"
)]

use core::ffi::{c_char, c_long};
use std::sync::atomic::{AtomicI32, Ordering};

use tutti_ara_test_plugin as c;

/// How the CLAP shell answers the ARA ids: 0 the final and the `_COMPAT` ids, 1 the final ids only, 2 the
/// `_COMPAT` ids only, 3 no ARA at all, 4 both, with a factory list that names another plug-in only.
pub(crate) static CLAP_IDS: AtomicI32 = AtomicI32::new(0);
/// How the Audio Unit shell answers: 0 normal, 1 it has only the bind without roles, 2 it has no ARA property, 3 its
/// factory property is another maker's (the magic number is not ARA's), 4 its factory is null, 5 it refuses the bind,
/// 6 its bind answers without the magic number.
#[cfg(target_os = "macos")]
pub(crate) static AU_MODE: AtomicI32 = AtomicI32::new(0);
/// 1: the plug-in's `get_factory` answers a factory whose `factoryID` is not the ARA factory list's.
pub(crate) static FACTORY_MISMATCH: AtomicI32 = AtomicI32::new(0);
/// The count the CLAP shell's ARA factory list claims; 0 for its own.
pub(crate) static FACTORY_COUNT: AtomicI32 = AtomicI32::new(0);
/// How the VST 3 shell answers: 0 normal, 1 the component has `IPlugInEntryPoint` only (no `IPlugInEntryPoint2`),
/// 2 the audio class's name is not the factory's `plugInName`, 3 the component has no ARA entry point,
/// 4 the module has a second audio class, which has no main factory class.
pub(crate) static VST3_MODE: AtomicI32 = AtomicI32::new(0);

pub(crate) fn clap_ids() -> i32 {
    CLAP_IDS.load(Ordering::SeqCst)
}

pub(crate) fn factory_mismatch() -> bool {
    FACTORY_MISMATCH.load(Ordering::SeqCst) != 0
}

pub(crate) fn factory_count() -> i32 {
    FACTORY_COUNT.load(Ordering::SeqCst)
}

pub(crate) fn vst3_mode() -> i32 {
    VST3_MODE.load(Ordering::SeqCst)
}

/// Returns the plug-in and the shells to their pristine state.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_reset() {
    CLAP_IDS.store(0, Ordering::SeqCst);
    FACTORY_MISMATCH.store(0, Ordering::SeqCst);
    FACTORY_COUNT.store(0, Ordering::SeqCst);
    VST3_MODE.store(0, Ordering::SeqCst);
    #[cfg(target_os = "macos")]
    AU_MODE.store(0, Ordering::SeqCst);
    PROCESS_NOTIFIES.store(0, Ordering::SeqCst);
    PROCESS_READS.store(0, Ordering::SeqCst);
    // SAFETY: the test calls the doors one at a time.
    unsafe { c::ara_test_reset() };
}

/// 1: the shells' `process` makes a host callback (the document's data-changed notification) that the host
/// refuses on a render thread, so the test reads from the controller's counts whether `process` ran in a
/// `RealtimeScope`.
pub(crate) static PROCESS_NOTIFIES: AtomicI32 = AtomicI32::new(0);

/// 1: the shells' `process` reads one 32-bit frame of the first reader the plug-in made with `hold_readers` on, from a
/// source of one channel, as an ARA plug-in that renders offline may.
static PROCESS_READS: AtomicI32 = AtomicI32::new(0);

/// What both shells' `process` does: the plug-in notifies the host, or reads, when armed.
pub(crate) fn process_hook() {
    if PROCESS_NOTIFIES.load(Ordering::SeqCst) != 0 {
        // SAFETY: the plug-in's door; cref 0 is the controller host ref the plug-in was given.
        unsafe { c::ara_test_notify_document_data(0) };
    }
    if PROCESS_READS.load(Ordering::SeqCst) != 0 {
        let mut frame = 0_f32;
        // SAFETY: the plug-in's doors; `frame` has room for the one frame of the source's one channel.
        unsafe {
            let reader = c::ara_test_held_reader(0);
            c::ara_test_audio_read(0, reader, 0, 1, 1, 0, (&raw mut frame).cast());
        }
    }
}

/// Arms (or disarms) the read `process` makes (see `PROCESS_READS`).
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_process_reads(on: i32) {
    PROCESS_READS.store(on, Ordering::SeqCst);
}

/// Arms (or disarms) the callback `process` makes (see `PROCESS_NOTIFIES`).
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_process_notifies(on: i32) {
    PROCESS_NOTIFIES.store(on, Ordering::SeqCst);
}

/// The plug-in notifies the host's controller from the calling thread, as `process` does when armed.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_notify_document_data() {
    // SAFETY: as in `process_hook`.
    unsafe { c::ara_test_notify_document_data(0) };
}

/// The CLAP shell's ARA ids (see `CLAP_IDS`).
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_clap_ids(mode: i32) {
    CLAP_IDS.store(mode, Ordering::SeqCst);
}

/// Whether the CLAP plug-in's `get_factory` answers a mismatching factory.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_factory_mismatch(on: i32) {
    FACTORY_MISMATCH.store(on, Ordering::SeqCst);
}

/// The VST 3 shell's mode (see `VST3_MODE`).
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_vst3_mode(mode: i32) {
    VST3_MODE.store(mode, Ordering::SeqCst);
}

/// The Audio Unit shell's mode (see `AU_MODE`).
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_au_mode(mode: i32) {
    AU_MODE.store(mode, Ordering::SeqCst);
}

/// Registers the Audio Unit shell in the process: type `aumf`, subtype `araT`, manufacturer `tuTT`.
#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_register_au() {
    crate::au_shell::register();
}

/// How the next binds answer (the C plug-in's `ara_test_set_bind_mode`).
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_bind_mode(mode: i32) {
    // SAFETY: as above.
    unsafe { c::ara_test_set_bind_mode(mode) };
}

/// What `getPlaybackRegionHeadAndTailTime` answers.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_head_tail(head: f64, tail: f64) {
    // SAFETY: as above.
    unsafe { c::ara_test_set_head_tail(head, tail) };
}

/// How many times the plug-in answered `getPlaybackRegionHeadAndTailTime`.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_head_tail_calls() -> c_long {
    // SAFETY: a read of a counter.
    unsafe { c::ara_test_head_tail_calls() }
}

/// How many binds made an instance.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_instance_count() -> u32 {
    // SAFETY: as above.
    unsafe { c::ara_test_instance_count() }
}

/// The number of lines the plug-in logged.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_log_len() -> usize {
    // SAFETY: as above.
    unsafe { c::ara_test_log_len() }
}

/// Line `i` of the plug-in's log, NUL-terminated, or NULL past the end.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_log_line(i: usize) -> *const c_char {
    // SAFETY: as above.
    unsafe { c::ara_test_log_line(i) }
}

/// Empties the plug-in's log.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_log_clear() {
    // SAFETY: as above.
    unsafe { c::ara_test_log_clear() };
}

/// Logs `note <text>`.
///
/// # Safety
///
/// `text` is NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ara_shell_note(text: *const c_char) {
    // SAFETY: the caller's contract.
    unsafe { c::ara_test_note(text) };
}

/// The `index`-th reader the plug-in made with `hold_readers` on, or 0.
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_reader(index: i32) -> usize {
    // SAFETY: a read of the plug-in's table.
    unsafe { c::ara_test_held_reader(index) }
}

/// The plug-in reads `count` frames of `channels` channels from `position` into `out`, one channel after another;
/// what `readAudioSamples` answered.
///
/// # Safety
///
/// `out` has room for `channels * count` samples of the width.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ara_shell_audio_read(
    reader: usize,
    position: i64,
    count: i64,
    channels: u32,
    use64: i32,
    out: *mut core::ffi::c_void,
) -> i32 {
    // SAFETY: the caller's contract.
    unsafe { c::ara_test_audio_read(0, reader, position, count, channels, use64, out) }
}

/// The plug-in asks the host for playback (see the C plug-in's `ara_test_playback`).
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_playback(which: i32, a: f64, b: f64) {
    // SAFETY: as above.
    unsafe { c::ara_test_playback(0, which, a, b) };
}

/// Makes the ARA factory list claim `count` factories, read as CLAP's `uint32_t` (see `FACTORY_COUNT`).
#[unsafe(no_mangle)]
pub extern "C" fn ara_shell_set_factory_count(count: i32) {
    FACTORY_COUNT.store(count, Ordering::SeqCst);
}
