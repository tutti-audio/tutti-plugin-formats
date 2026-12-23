//! The `clap_host_background_progress` the binding gives a plugin (`ext/draft`).

use std::ffi::c_char;

use clap_sys::ext::draft::background_progress::clap_host_background_progress;
use clap_sys::host::clap_host;

use super::{block, bounded_text};

pub(super) static BACKGROUND_PROGRESS: clap_host_background_progress =
    clap_host_background_progress {
        is_canceled: Some(is_canceled),
        progress: Some(progress),
    };

/// `[background-thread]`: false when no job of the instance is running.
unsafe extern "C" fn is_canceled(host: *const clap_host) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        // A background call is never on a realtime path: refused there, with no lock and no `Arc` clone.
        if block.host_state.threads.is_realtime() || block.host_state.threads.is_audio_thread() {
            return block.host_state.refused.refuse_thread();
        }
        block
            .host_state
            .drafts
            .jobs
            .current()
            .is_some_and(|job| job.is_canceled())
    })
}

unsafe extern "C" fn progress(host: *const clap_host, progress: f64, msg: *const c_char) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    block.host_state.guarded((), || {
        if block.host_state.threads.is_realtime() || block.host_state.threads.is_audio_thread() {
            block.host_state.refused.refuse_thread();
            return;
        }
        let Some(job) = block.host_state.drafts.jobs.current() else {
            return;
        };
        let cap = block.facts.max_command_bytes;
        let message = if msg.is_null() {
            None
        } else {
            // SAFETY: the plugin passes a NUL-terminated message; the scan is bounded by the cap.
            let bytes = unsafe { bounded_text(msg, cap.saturating_add(1)) };
            // A message past the cap is dropped, not copied.
            (bytes.len() <= cap)
                .then(|| std::str::from_utf8(bytes).ok().map(str::to_owned))
                .flatten()
        };
        job.report(progress, message);
    });
}
