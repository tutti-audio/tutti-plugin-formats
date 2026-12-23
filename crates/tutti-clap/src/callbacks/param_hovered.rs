//! The `clap_host_param_hovered` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::param_hovered::clap_host_param_hovered;
use clap_sys::host::clap_host;
use clap_sys::id::{CLAP_INVALID_ID, clap_id};

use super::{block, wake};

pub(super) static PARAM_HOVERED: clap_host_param_hovered = clap_host_param_hovered {
    update: Some(param_hovered_update),
};

/// A latest value; `CLAP_INVALID_ID` is "nothing hovered".
unsafe extern "C" fn param_hovered_update(host: *const clap_host, hovered: clap_id) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    let hovered = (hovered != CLAP_INVALID_ID).then_some(hovered);
    block.host_state.guarded((), || {
        wake(block, block.host_state.notices.store_hovered(hovered));
    });
}
