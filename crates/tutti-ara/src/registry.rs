//! The process-wide table of controller states, which a plug-in's callback finds its controller in.
//!
//! The five controller-level host refs a plug-in is given are **keys into this table**, never
//! pointers: a late call after `destroyDocumentController` finds a dead generation and answers the
//! C fallback instead of dereferencing freed memory. A lookup clones the `Arc` under the lock and
//! releases the lock before anything else happens, so no lock stays taken across a call into the
//! plug-in or the app.

use std::sync::{Arc, LazyLock};

use tutti_rt_lock::Mutex;

use crate::controller_state::ControllerState;
use crate::table::{Handle, Kind, Slab};

/// Built initialized: the plug-in's threads take it (never a realtime thread, which is refused
/// first).
static REGISTRY: LazyLock<Mutex<Slab<Option<Arc<ControllerState>>>>> =
    LazyLock::new(|| Mutex::new_initialized(Slab::new()));

/// Takes a slot for a controller whose state is not built yet (its host refs name the slot).
pub(crate) fn reserve() -> Handle {
    REGISTRY.lock().insert(None)
}

/// Makes the state findable.
pub(crate) fn publish(handle: Handle, state: Arc<ControllerState>) {
    if let Some(slot) = REGISTRY.lock().get_mut(handle) {
        *slot = Some(state);
    }
}

/// Frees the slot: every host ref of the controller is dead afterwards.
pub(crate) fn remove(handle: Handle) {
    let removed = REGISTRY.lock().remove(handle);
    drop(removed);
}

/// The state a controller-level host ref of `kind` names.
pub(crate) fn lookup(raw: usize, kind: Kind) -> Option<Arc<ControllerState>> {
    let handle = Handle::decode_kind(raw, kind)?;
    REGISTRY.lock().get(handle)?.clone()
}
