//! What every object of the plugin keeps: its id, its lifecycle state, and the host objects it holds.

use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::FUnknown;
use tutti_vst3_sys::Steinberg::Vst::{IComponentHandler, IConnectionPoint};

use crate::com::Held;
use crate::record::{kind, lifecycle, push};
use crate::state::{INSTANCES_ALIVE, INSTANCES_CREATED, next_seq};

/// The id, the state and the counters of one object.
#[derive(Debug)]
pub(crate) struct Info {
    pub(crate) id: u32,
    pub(crate) role: u32,
    state: AtomicU8,
}

static SERIAL: AtomicU32 = AtomicU32::new(0);

impl Info {
    /// A new object's info; counts it created and alive.
    pub(crate) fn new(role: u32) -> Info {
        let serial = SERIAL.fetch_add(1, Ordering::SeqCst) + 1;
        INSTANCES_CREATED.fetch_add(1, Ordering::SeqCst);
        INSTANCES_ALIVE.fetch_add(1, Ordering::SeqCst);
        Info {
            id: serial << 8 | role,
            role,
            state: AtomicU8::new(lifecycle::CREATED),
        }
    }

    pub(crate) fn state(&self) -> u8 {
        self.state.load(Ordering::SeqCst)
    }

    pub(crate) fn set_state(&self, s: u8) {
        self.state.store(s, Ordering::SeqCst);
    }

    /// Records an `ILLEGAL` if the state is not one of `legal`; returns whether it was legal.
    pub(crate) fn check(&self, call: u32, legal: &[u8]) -> bool {
        let s = self.state();
        if legal.contains(&s) {
            return true;
        }
        push(
            kind::ILLEGAL,
            i64::from(call),
            i64::from(s),
            i64::from(self.id),
            next_seq(),
            0.0,
        );
        false
    }

    /// Records a call record: `c` this object, `x` the next sequence number.
    pub(crate) fn rec(&self, k: u32, a: i64, b: i64, y: f64) {
        push(k, a, b, i64::from(self.id), next_seq(), y);
    }

    /// Runs when an object's last reference goes.
    pub(crate) fn destroyed(&self) {
        INSTANCES_ALIVE.fetch_sub(1, Ordering::SeqCst);
        push(kind::DESTROY, 0, 0, i64::from(self.id), next_seq(), 0.0);
        slots_clear(self.id);
    }

    /// The legal states for most component calls: initialized or later, not terminated.
    pub(crate) const LIVE: [u8; 4] = [
        lifecycle::INITIALIZED,
        lifecycle::SETUP_DONE,
        lifecycle::ACTIVE,
        lifecycle::PROCESSING,
    ];
}

/// A slot of a host object and the object that put it there.
struct Slot<I: tutti_vst3_sys::Interface>(Option<(u32, Held<I>)>);

impl<I: tutti_vst3_sys::Interface> Slot<I> {
    const fn none() -> Self {
        Slot(None)
    }
    /// Fills the slot; the old content is returned to be dropped outside the lock.
    fn set(&mut self, id: u32, p: ComPtr<I>) -> Option<(u32, Held<I>)> {
        self.0.replace((id, Held(p)))
    }
    fn get(&self) -> Option<ComPtr<I>> {
        self.0.as_ref().map(|(_, h)| h.0.clone())
    }
    /// Empties the slot if object `id` filled it; the content is returned to be dropped outside the lock.
    fn clear_of(&mut self, id: u32) -> Option<(u32, Held<I>)> {
        if self.0.as_ref().is_some_and(|(o, _)| *o == id) {
            self.0.take()
        } else {
            None
        }
    }
}

struct Slots {
    host: Slot<FUnknown>,
    handler: Slot<IComponentHandler>,
    /// A reference to a handler that is never given back.
    held_handler: Slot<IComponentHandler>,
    peer: Slot<IConnectionPoint>,
    peer_component: Slot<IConnectionPoint>,
    peer_controller: Slot<IConnectionPoint>,
    factory_host: Slot<FUnknown>,
}

static SLOTS: Mutex<Slots> = Mutex::new(Slots {
    host: Slot::none(),
    handler: Slot::none(),
    held_handler: Slot::none(),
    peer: Slot::none(),
    peer_component: Slot::none(),
    peer_controller: Slot::none(),
    factory_host: Slot::none(),
});

fn slots() -> std::sync::MutexGuard<'static, Slots> {
    SLOTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps the host context an object got in `initialize`.
pub(crate) fn host_set(id: u32, p: ComPtr<FUnknown>) {
    let old = slots().host.set(id, p);
    drop(old);
}

/// The most recent host context an object kept (else the factory's).
pub(crate) fn host_get() -> Option<ComPtr<FUnknown>> {
    let g = slots();
    g.host.get().or_else(|| g.factory_host.get())
}

/// Keeps the host context of `setHostContext` (`None` drops it).
pub(crate) fn factory_host_set(p: Option<ComPtr<FUnknown>>) {
    let old = {
        let mut g = slots();
        match p {
            Some(p) => g.factory_host.set(0, p),
            None => g.factory_host.0.take(),
        }
    };
    drop(old);
}

/// Keeps (or with `None` releases) the component handler of an object.
pub(crate) fn handler_set(id: u32, p: Option<ComPtr<IComponentHandler>>) {
    let old = {
        let mut g = slots();
        match p {
            Some(p) => g.handler.set(id, p),
            None => g.handler.clear_of(id),
        }
    };
    drop(old);
}

/// The most recent component handler, else the one [`handler_hold`] kept.
pub(crate) fn handler_get() -> Option<ComPtr<IComponentHandler>> {
    let g = slots();
    g.handler.get().or_else(|| g.held_handler.get())
}

/// Takes a reference to the most recent component handler that is never given back, not when the
/// host clears the handler and not with the object; whether there was one.
pub(crate) fn handler_hold() -> bool {
    let mut g = slots();
    let Some(handler) = g.handler.get() else {
        return false;
    };
    // The reference replaced, if any, is forgotten too: it was never to be given back.
    std::mem::forget(g.held_handler.set(0, handler));
    true
}

/// Keeps the peer of an object's connection; `role` says whose.
pub(crate) fn peer_set(id: u32, role: u32, p: ComPtr<IConnectionPoint>) {
    let old = {
        let mut g = slots();
        let o1 = if role == crate::record::role::CONTROLLER {
            g.peer_controller.set(id, p.clone())
        } else {
            g.peer_component.set(id, p.clone())
        };
        (o1, g.peer.set(id, p))
    };
    drop(old);
}

/// Drops the peer an object holds.
pub(crate) fn peer_clear(id: u32) {
    let old = {
        let mut g = slots();
        (
            g.peer.clear_of(id),
            g.peer_component.clear_of(id),
            g.peer_controller.clear_of(id),
        )
    };
    drop(old);
}

/// A peer: 0 the most recent, 1 the component's, 2 the controller's.
pub(crate) fn peer_get(which: i64) -> Option<ComPtr<IConnectionPoint>> {
    let g = slots();
    match which {
        1 => g.peer_component.get(),
        2 => g.peer_controller.get(),
        _ => g.peer.get(),
    }
}

/// Releases everything object `id` holds.
pub(crate) fn slots_clear(id: u32) {
    let old = {
        let mut g = slots();
        (
            g.host.clear_of(id),
            g.handler.clear_of(id),
            g.peer.clear_of(id),
            g.peer_component.clear_of(id),
            g.peer_controller.clear_of(id),
        )
    };
    drop(old);
}
