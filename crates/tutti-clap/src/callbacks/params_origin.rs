//! The `clap_host_params_origin` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::params_origin::clap_host_params_origin;
use clap_sys::host::clap_host;

use super::{block, raise_bits};
use crate::host::Changed;
use crate::host_state::Word;

pub(super) static PARAMS_ORIGIN: clap_host_params_origin = clap_host_params_origin {
    changed: Some(params_origin_changed),
};

unsafe extern "C" fn params_origin_changed(host: *const clap_host) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::Changed, Changed::PARAMS_ORIGIN.bits());
    }
}
