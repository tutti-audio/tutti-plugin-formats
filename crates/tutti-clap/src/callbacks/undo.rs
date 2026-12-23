//! The `clap_host_undo` the binding gives a plugin (`ext/draft`).

use std::ffi::{CStr, c_char, c_void};
use std::sync::atomic::Ordering;

use clap_sys::ext::draft::undo::clap_host_undo;
use clap_sys::host::clap_host;

use super::{block, queue_command_sized, text_bytes};
use crate::ext::undo::{Delta, UndoEvent};
use crate::host::HostEvent;

pub(super) static UNDO: clap_host_undo = clap_host_undo {
    begin_change: Some(begin_change),
    cancel_change: Some(cancel_change),
    change_made: Some(change_made),
    request_undo: Some(request_undo),
    request_redo: Some(request_redo),
    set_wants_context_updates: Some(set_wants_context_updates),
};

fn undo(host: *const clap_host, bytes: usize, make: impl FnOnce() -> Option<UndoEvent>) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        queue_command_sized(block, bytes, || make().map(HostEvent::Undo));
    }
}

unsafe extern "C" fn begin_change(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::BeginChange));
}

unsafe extern "C" fn cancel_change(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::CancelChange));
}

unsafe extern "C" fn request_undo(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::RequestUndo));
}

unsafe extern "C" fn request_redo(host: *const clap_host) {
    undo(host, 0, || Some(UndoEvent::RequestRedo));
}

unsafe extern "C" fn change_made(
    host: *const clap_host,
    name: *const c_char,
    delta: *const c_void,
    delta_size: usize,
    delta_can_undo: bool,
) {
    // The name and the delta are copied: past the host's cap the call is refused and counted.
    let bytes = if name.is_null() || host.is_null() {
        0
    } else {
        // SAFETY: the plugin passes the `clap_host` it was given, and a NUL-terminated name.
        let cap = unsafe { block(host) }.map_or(0, |block| block.facts.max_command_bytes);
        // SAFETY: as above.
        unsafe { text_bytes(&[name], cap) }.saturating_add(delta_size)
    };
    undo(host, bytes, || {
        if name.is_null() {
            return None;
        }
        // SAFETY: the plugin passes a NUL-terminated name.
        let name = unsafe { CStr::from_ptr(name) }.to_str().ok()?.to_owned();
        let delta = if delta.is_null() || delta_size == 0 {
            None
        } else {
            Some(Delta {
                // SAFETY: the plugin passes `delta_size` readable bytes at `delta`.
                bytes: unsafe { std::slice::from_raw_parts(delta.cast::<u8>(), delta_size) }
                    .to_vec(),
                can_undo: delta_can_undo,
            })
        };
        Some(UndoEvent::ChangeMade { name, delta })
    });
}

/// The subscription is a level the binding keeps itself (the plugin's context calls need it at once); the
/// change is also queued, in order with the other undo events.
unsafe extern "C" fn set_wants_context_updates(host: *const clap_host, subscribed: bool) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        block
            .host_state
            .drafts
            .undo_subscribed
            .store(subscribed, Ordering::Release);
    }
    undo(host, 0, || Some(UndoEvent::WantsContextUpdates(subscribed)));
}
