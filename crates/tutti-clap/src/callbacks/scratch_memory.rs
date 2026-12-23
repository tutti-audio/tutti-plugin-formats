//! The `clap_host_scratch_memory` the binding gives a plugin (`ext/draft`).

use std::ffi::c_void;
use std::ptr;

use clap_sys::ext::draft::scratch_memory::clap_host_scratch_memory;
use clap_sys::host::clap_host;

use super::block;
use crate::host_state::HostState;

pub(super) static SCRATCH_MEMORY: clap_host_scratch_memory = clap_host_scratch_memory {
    reserve: Some(scratch_reserve),
    access: Some(scratch_access),
};

/// `[main-thread & being-activated]`: true for a request within the pool's size. A refused call ends the
/// reservation, as the last call invalidates the ones before.
unsafe extern "C" fn scratch_reserve(host: *const clap_host, bytes: u32, _hint: u32) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        let host_state: &HostState = &block.host_state;
        let Some(scratch) = &host_state.scratch else {
            return false;
        };
        if !host_state.threads.is_activating_here() {
            return host_state.refused.refuse_thread();
        }
        scratch.reserve(bytes)
    })
}

/// `[audio-thread]`: no allocation, no lock; null without a reservation or past the pool's slots, and, counted in
/// `ProcessorCounts::wrong_thread_calls`, outside a `process` or task call.
unsafe extern "C" fn scratch_access(host: *const clap_host) -> *mut c_void {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return ptr::null_mut();
    };
    block.host_state.guarded(ptr::null_mut(), || {
        let host_state: &HostState = &block.host_state;
        let Some(scratch) = &host_state.scratch else {
            return ptr::null_mut();
        };
        if !crate::call_scope::inside(host_state.id) {
            host_state.refused.refuse_audio_thread();
            return ptr::null_mut();
        }
        if !scratch.is_reserved() {
            return ptr::null_mut();
        }
        crate::call_scope::slot(host_state.id, scratch.pool()).cast()
    })
}
