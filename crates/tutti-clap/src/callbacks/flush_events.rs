//! The `clap_host_flush_events` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::flush_events::clap_host_flush_events;
use clap_sys::host::clap_host;

use super::{block, raise};
use crate::host_state::FLUSH_EVENTS;

pub(super) static FLUSH_EVENTS_HOST: clap_host_flush_events = clap_host_flush_events {
    request_flush: Some(flush_events_request_flush),
};

unsafe extern "C" fn flush_events_request_flush(host: *const clap_host) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        raise(block, FLUSH_EVENTS);
    }
}
