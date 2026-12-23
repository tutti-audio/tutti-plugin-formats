//! The `clap_host_webview` the binding gives a plugin (`ext/draft`).

use std::ffi::c_void;

use clap_sys::ext::draft::webview::clap_host_webview;
use clap_sys::host::clap_host;

use super::{block, queue_command_sized};
use crate::host::HostEvent;
use crate::host_state::GuiKind;

pub(super) static WEBVIEW: clap_host_webview = clap_host_webview {
    send: Some(webview_send),
};

/// Queues a message from the page; false when the plugin's gui is not a webview or the queue is full.
unsafe extern "C" fn webview_send(
    host: *const clap_host,
    buffer: *const c_void,
    size: u32,
) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    if block.host_state.gui.kind() != GuiKind::Webview || (buffer.is_null() && size != 0) {
        return false;
    }
    queue_command_sized(block, size as usize, || {
        let bytes = if size == 0 {
            Vec::new()
        } else {
            // SAFETY: the plugin passes `size` readable bytes at `buffer`.
            unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), size as usize) }.to_vec()
        };
        Some(HostEvent::WebviewMessage(bytes))
    })
}
