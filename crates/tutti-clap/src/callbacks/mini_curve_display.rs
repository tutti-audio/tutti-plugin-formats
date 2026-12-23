//! The `clap_host_mini_curve_display` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::mini_curve_display::{
    clap_host_mini_curve_display, clap_mini_curve_display_curve_hints,
};
use clap_sys::host::clap_host;

use super::{block, main_state, raise_bits, wake};
use crate::ext::mini_curve_display::CurveHints;
use crate::host_state::Word;

pub(super) static MINI_CURVE_DISPLAY: clap_host_mini_curve_display = clap_host_mini_curve_display {
    get_hints: Some(mini_curve_get_hints),
    set_dynamic: Some(mini_curve_set_dynamic),
    changed: Some(mini_curve_changed),
};

unsafe extern "C" fn mini_curve_get_hints(
    host: *const clap_host,
    kind: u32,
    hints: *mut clap_mini_curve_display_curve_hints,
) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    main_state(block, false, |state| {
        let Some(CurveHints {
            x_min,
            x_max,
            y_min,
            y_max,
        }) = state.curve_hints.get(kind as usize).copied().flatten()
        else {
            return false;
        };
        // SAFETY: the plugin passes a writable struct; null is refused.
        match unsafe { hints.as_mut() } {
            Some(out) => {
                *out = clap_mini_curve_display_curve_hints {
                    x_min,
                    x_max,
                    y_min,
                    y_max,
                };
                true
            }
            None => false,
        }
    })
}

unsafe extern "C" fn mini_curve_set_dynamic(host: *const clap_host, is_dynamic: bool) {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    let value = 1 + u32::from(is_dynamic);
    block.host_state.guarded((), || {
        wake(
            block,
            block
                .host_state
                .notices
                .store_latest(Word::MiniCurveDynamic, value),
        );
    });
}

unsafe extern "C" fn mini_curve_changed(host: *const clap_host, flags: u32) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::MiniCurve, flags);
    }
}
