//! Which draft host extension an id names, and the draft event spaces.

use std::ffi::{CStr, c_void};
use std::ptr;

use clap_sys::ext::draft::background_progress::CLAP_EXT_BACKGROUND_PROGRESS;
use clap_sys::ext::draft::flush_events::CLAP_EXT_FLUSH_EVENTS;
use clap_sys::ext::draft::mini_curve_display::CLAP_EXT_MINI_CURVE_DISPLAY;
use clap_sys::ext::draft::param_hovered::CLAP_EXT_PARAM_HOVERED;
use clap_sys::ext::draft::params_origin::CLAP_EXT_PARAMS_ORIGIN;
use clap_sys::ext::draft::resource_directory::CLAP_EXT_RESOURCE_DIRECTORY;
use clap_sys::ext::draft::scratch_memory::CLAP_EXT_SCRATCH_MEMORY;
use clap_sys::ext::draft::transport_control::CLAP_EXT_TRANSPORT_CONTROL;
use clap_sys::ext::draft::triggers::CLAP_EXT_TRIGGERS;
use clap_sys::ext::draft::tuning::CLAP_EXT_TUNING;
use clap_sys::ext::draft::undo::CLAP_EXT_UNDO;
use clap_sys::ext::draft::webview::CLAP_EXT_WEBVIEW;

use super::{
    HostBlock, background_progress, flush_events, mini_curve_display, param_hovered, params_origin,
    resource_directory, scratch_memory, transport_control, triggers, tuning, undo, webview,
};
use crate::host::HostExtensions;

/// The extension a draft id names, or null: the binding offers each only when the app took its duty.
pub(super) fn extension(block: &HostBlock, id: &CStr) -> *const c_void {
    let offered = |flag: HostExtensions| block.facts.extensions.contains(flag);
    if id == CLAP_EXT_BACKGROUND_PROGRESS {
        ptr::from_ref(&background_progress::BACKGROUND_PROGRESS).cast()
    } else if id == CLAP_EXT_PARAM_HOVERED && offered(HostExtensions::PARAM_HOVERED) {
        ptr::from_ref(&param_hovered::PARAM_HOVERED).cast()
    } else if id == CLAP_EXT_PARAMS_ORIGIN && offered(HostExtensions::PARAMS_ORIGIN) {
        ptr::from_ref(&params_origin::PARAMS_ORIGIN).cast()
    } else if id == CLAP_EXT_FLUSH_EVENTS && offered(HostExtensions::FLUSH_EVENTS) {
        ptr::from_ref(&flush_events::FLUSH_EVENTS_HOST).cast()
    } else if id == CLAP_EXT_TRANSPORT_CONTROL && offered(HostExtensions::TRANSPORT_CONTROL) {
        ptr::from_ref(&transport_control::TRANSPORT_CONTROL).cast()
    } else if id == CLAP_EXT_UNDO && offered(HostExtensions::UNDO) {
        ptr::from_ref(&undo::UNDO).cast()
    } else if id == CLAP_EXT_TRIGGERS && offered(HostExtensions::TRIGGERS) {
        ptr::from_ref(&triggers::TRIGGERS).cast()
    } else if id == CLAP_EXT_MINI_CURVE_DISPLAY && offered(HostExtensions::MINI_CURVE_DISPLAY) {
        ptr::from_ref(&mini_curve_display::MINI_CURVE_DISPLAY).cast()
    } else if id == CLAP_EXT_RESOURCE_DIRECTORY && !block.facts.resource_directories.is_empty() {
        ptr::from_ref(&resource_directory::RESOURCE_DIRECTORY).cast()
    } else if id == CLAP_EXT_SCRATCH_MEMORY && block.host_state.drafts.scratch.is_some() {
        ptr::from_ref(&scratch_memory::SCRATCH_MEMORY).cast()
    } else if id == CLAP_EXT_WEBVIEW && offered(HostExtensions::WEBVIEW) {
        ptr::from_ref(&webview::WEBVIEW).cast()
    } else if id == CLAP_EXT_TUNING && block.tuning.is_some() {
        ptr::from_ref(&tuning::TUNING).cast()
    } else {
        ptr::null()
    }
}

/// The names of the draft event spaces the host's `event_registry` answers.
pub(super) const EVENT_SPACES: [(&CStr, u16); 2] = [
    (c"clap.triggers/1", crate::events::EVENT_SPACE_TRIGGERS),
    (c"clap.tuning/2", crate::events::EVENT_SPACE_TUNING),
];
