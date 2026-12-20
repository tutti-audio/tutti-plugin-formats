//! The process-wide table of controller records, which a plug-in's callback finds its controller in.
//!
//! The five controller-level host refs a plug-in is given are **keys into this table**, never pointers: a
//! late call after `destroyDocumentController` finds a dead generation and answers the C fallback instead of
//! dereferencing freed memory. A lookup clones the `Arc` under the lock and releases the lock before anything
//! else happens, so no lock is held across a call into the plug-in or the app.

use std::sync::{Arc, LazyLock};

use tutti_rt_lock::Mutex;

use crate::record::Record;
use crate::table::{Handle, Kind, Slab};

/// Built initialized: the plug-in's threads take it (never a realtime thread, which is refused first).
static REGISTRY: LazyLock<Mutex<Slab<Option<Arc<Record>>>>> =
    LazyLock::new(|| Mutex::new_initialized(Slab::new()));

/// Takes a slot for a controller whose record is not built yet (its host refs name the slot).
pub(crate) fn reserve() -> Handle {
    REGISTRY.lock().insert(None)
}

/// Makes the record findable.
pub(crate) fn publish(handle: Handle, record: Arc<Record>) {
    if let Some(slot) = REGISTRY.lock().get_mut(handle) {
        *slot = Some(record);
    }
}

/// Frees the slot: every host ref of the controller is dead afterwards.
pub(crate) fn remove(handle: Handle) {
    let removed = REGISTRY.lock().remove(handle);
    drop(removed);
}

/// The record a controller-level host ref of `kind` names.
pub(crate) fn lookup(raw: usize, kind: Kind) -> Option<Arc<Record>> {
    let handle = Handle::decode_kind(raw, kind)?;
    REGISTRY.lock().get(handle)?.clone()
}
