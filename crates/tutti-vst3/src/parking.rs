//! Private: the objects a plugin may still hold, parked instead of freed.
//!
//! A COM object lent for a call or a view (a state stream, its attribute list, a message, the process-time
//! lists, the editor's frame, a context menu) may be kept by a plugin that `addRef`s it or queries it. The count
//! is evidence about who holds a reference, never proof, so it only chooses among three ends ([`Fate`]):
//! untouched, freed; touched and back at the owner's own count, parked and reusable; above it, parked for good.
//! A parked object is inert between uses and is never freed before the plugin's code is gone: a [`Lot`]
//! belongs to the plugin's [`Module`](crate::module::Module), and when the module's last holder drops, after the
//! exit hook has run and the library is unloaded, no plugin code is left to reach the objects and the module
//! frees them.
//!
//! A reusable object is armed again by the next request of its kind. A stray `release` that cancelled a real
//! `addRef` makes a held object look balanced: the object is never freed, only armed again, so that case stays
//! memory-safe (the holder reaches a live object that answers for the request it was armed for). That is the
//! accepted cost. What is kept grows only with what the plugin itself keeps.

use std::any::{Any, TypeId};

use tutti_rt_lock::Mutex;
use tutti_vst3_sys::{Class, PinnedWrapper};

/// What a plugin keeps parked: one entry per object, keyed by its type, and whether the next request of its
/// kind may take it back.
#[derive(Default)]
pub(crate) struct Lot {
    items: Mutex<Vec<Parked>>,
}

struct Parked {
    id: TypeId,
    reusable: bool,
    object: Box<dyn Any + Send>,
}

/// What becomes of a lent object at the end of its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    /// No plugin can hold it: freed.
    Free,
    /// The plugin touched its count and the count is back at the owner's own: parked, inert, and taken back by
    /// the next request of its kind. The count is evidence, not proof (a stray `release` that cancelled a real
    /// `addRef` makes a held object look balanced); the object is never freed, only armed again, so the
    /// plugin's stale reference reaches an object that is alive and answers for whoever holds it now.
    Reusable,
    /// The count is above the owner's own, the plugin still holds the object: parked, inert, never reused, freed
    /// when the module unloads. What this keeps is bounded by what the plugin itself keeps.
    Kept,
}

impl Fate {
    /// The fate of a set of objects: the worse of the two.
    pub(crate) fn and(self, other: Fate) -> Fate {
        match (self, other) {
            (Fate::Kept, _) | (_, Fate::Kept) => Fate::Kept,
            (Fate::Reusable, _) | (_, Fate::Reusable) => Fate::Reusable,
            _ => Fate::Free,
        }
    }
}

/// The count the owner itself holds of a [`PinnedWrapper`]: with no plugin reference outstanding, `ref_count`
/// is this.
const OWNER: usize = 1;

/// The fate of one pinned object by its count: untouched, freed; touched and back at the owner's count,
/// reusable; above it, kept.
pub(crate) fn standing<C: Class>(object: &PinnedWrapper<C>) -> Fate {
    if !object.count_touched() {
        Fate::Free
    } else if object.ref_count() <= OWNER {
        Fate::Reusable
    } else {
        Fate::Kept
    }
}

impl Lot {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Takes a reusable parked `T` for which `fits` holds, to arm it again. A kept one is never taken.
    pub(crate) fn take_if<T: Any + Send>(&self, fits: impl Fn(&T) -> bool) -> Option<T> {
        let mut items = self.items.lock();
        let at = items.iter().position(|p| {
            p.reusable
                && p.id == TypeId::of::<T>()
                && p.object.downcast_ref::<T>().is_some_and(&fits)
        })?;
        let parked = items.swap_remove(at);
        parked.object.downcast::<T>().ok().map(|b| *b)
    }

    /// Takes a reusable parked `T`.
    pub(crate) fn take<T: Any + Send>(&self) -> Option<T> {
        self.take_if(|_: &T| true)
    }

    fn park<T: Any + Send>(&self, object: T, reusable: bool) {
        self.items.lock().push(Parked {
            id: TypeId::of::<T>(),
            reusable,
            object: Box::new(object),
        });
    }

    /// How many objects are parked now, reusable or kept.
    pub(crate) fn len(&self) -> usize {
        self.items.lock().len()
    }

    /// Frees everything parked. The module calls this once no plugin code can run.
    pub(crate) fn free(&self) {
        let items = std::mem::take(&mut *self.items.lock());
        drop(items);
    }
}

/// Ends the life of a lent object by its `fate`. With no lot to park in (an object lent outside a plugin) a
/// touched object is never freed.
pub(crate) fn retire<T: Any + Send>(lot: Option<&Lot>, object: T, fate: Fate) {
    match (fate, lot) {
        (Fate::Free, _) => drop(object),
        (Fate::Reusable, Some(lot)) => lot.park(object, true),
        (Fate::Kept, Some(lot)) => lot.park(object, false),
        (_, None) => std::mem::forget(object),
    }
}
