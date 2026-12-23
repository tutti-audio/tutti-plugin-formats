//! The `clap_host_triggers` the binding gives a plugin (`ext/draft`).

use clap_sys::ext::draft::triggers::{CLAP_TRIGGER_RESCAN_ALL, clap_host_triggers};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;

use super::{block, queue_command, wake};
use crate::ext::triggers::TriggerClear;
use crate::host::HostEvent;
use crate::host_state::Word;
use crate::id::Id;

pub(super) static TRIGGERS: clap_host_triggers = clap_host_triggers {
    rescan: Some(triggers_rescan),
    clear: Some(triggers_clear),
};

unsafe extern "C" fn triggers_rescan(host: *const clap_host, flags: u32) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return;
    };
    // The epoch moves first, so whoever reads the notice finds the cookies already invalid.
    block.host_state.guarded((), || {
        wake(
            block,
            block.host_state.notices.rescan(
                &block.host_state.epochs.triggers,
                flags & CLAP_TRIGGER_RESCAN_ALL != 0,
                Word::Triggers,
                flags,
            ),
        );
    });
}

unsafe extern "C" fn triggers_clear(host: *const clap_host, trigger_id: clap_id, flags: u32) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        queue_command(block, || {
            Some(HostEvent::TriggersClear {
                trigger_id: Id::new(trigger_id)?,
                flags: TriggerClear::from_bits_retain(flags),
            })
        });
    }
}
