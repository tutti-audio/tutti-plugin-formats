//! Private: the plugin call a thread is inside (`process`, or one thread-pool task), and the scratch slot the
//! call has claimed.
//!
//! The scope is thread-local and const-initialised, so entering and leaving it allocate nothing. Nested
//! scopes of the one instance on one thread (a pool task run on the thread that is in `process`) share the
//! outer scope's slot.

use std::cell::Cell;

use crate::ext::scratch_memory::ScratchPool;
use crate::plugin::InstanceId;

#[derive(Clone, Copy)]
struct Scope {
    /// The instance whose call this is; 0 outside any.
    instance: u64,
    depth: u32,
    /// The slot the call claimed, with the pool it came from.
    claim: Option<(*const ScratchPool, usize)>,
}

thread_local! {
    static SCOPE: Cell<Scope> = const { Cell::new(Scope { instance: 0, depth: 0, claim: None }) };
}

/// A plugin call in progress on this thread; the slot, if one was claimed, is released when it ends.
#[derive(Debug)]
pub(crate) struct CallScope {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl CallScope {
    pub(crate) fn enter(instance: InstanceId) -> CallScope {
        SCOPE.with(|cell| {
            let mut scope = cell.get();
            if scope.depth == 0 {
                scope.instance = instance.get();
            }
            scope.depth += 1;
            cell.set(scope);
        });
        CallScope {
            _not_send: std::marker::PhantomData,
        }
    }
}

impl Drop for CallScope {
    fn drop(&mut self) {
        SCOPE.with(|cell| {
            let mut scope = cell.get();
            scope.depth -= 1;
            if scope.depth == 0 {
                if let Some((pool, slot)) = scope.claim.take() {
                    // SAFETY: the pool outlives the call: the claim was made from the pool of the
                    // instance's `Shared`, which the plugin's `Role` holds for as long as it can call.
                    unsafe { &*pool }.release(slot);
                }
                scope.instance = 0;
            }
            cell.set(scope);
        });
    }
}

/// Whether this thread is inside a call of `instance`.
pub(crate) fn inside(instance: InstanceId) -> bool {
    SCOPE.with(|cell| {
        let scope = cell.get();
        scope.depth > 0 && scope.instance == instance.get()
    })
}

/// The memory of the slot this call holds, claiming one on the first use; null past the pool's slots, outside
/// a call of `instance`, or when the call holds a slot of another pool.
pub(crate) fn slot(instance: InstanceId, pool: &ScratchPool) -> *mut u8 {
    SCOPE.with(|cell| {
        let mut scope = cell.get();
        if scope.depth == 0 || scope.instance != instance.get() {
            return std::ptr::null_mut();
        }
        let slot = match scope.claim {
            Some((held, slot)) => {
                // SAFETY: the held pool is alive for the call, as in `drop`.
                if !unsafe { &*held }.same(pool) {
                    return std::ptr::null_mut();
                }
                slot
            }
            None => {
                let Some(slot) = pool.claim() else {
                    return std::ptr::null_mut();
                };
                scope.claim = Some((std::ptr::from_ref(pool), slot));
                cell.set(scope);
                slot
            }
        };
        pool.slot_ptr(slot)
    })
}
