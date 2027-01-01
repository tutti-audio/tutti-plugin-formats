//! Private: the objects a plugin may still hold, parked instead of freed.
//!
//! A COM object lent to a plugin (a state stream, its attribute list, a message, the process-time
//! lists, the editor's frame, a context menu) is never freed while its module lives. A plugin may
//! call it from any thread (a refused off-thread call still runs inside the object's memory), keep
//! its pointer without a count, or `addRef` it and keep it, and the count says none of that for
//! certain. So at the end of its life the object is *parked* in its plugin's [`Lot`], inert, and
//! the count only chooses between two ends ([`Fate`]): at the owner's own count (the plugin never
//! touched it, or its references look balanced), the next request of its kind arms it again, so a
//! plugin has at most a small fixed number per kind; above it (the plugin still holds it), it is
//! kept, never reused. A [`Lot`] belongs to the plugin's [`Module`](crate::Module): when the
//! module's last holder drops, after the exit hook has run and the library is unloaded, no plugin
//! code is left to reach the objects and the module closes the lot, which frees them. An owner that
//! comes after that, such as a `Processor` dropped after its plugin, finds the lot closed: a closed
//! lot takes nothing more, and the object is dropped there, whatever its [`Fate`]: as for those the
//! close frees, no plugin code is left to reach it. A parked object may hold its plugin's state, and
//! so the lot itself, so one parked after the close, or forgotten then, would never be freed.
//!
//! So an object is freed by whoever comes last, the module or its owner, on that caller's
//! thread. Neither is the audio thread: an owner that a `Processor` holds goes when the `Processor`
//! is dropped, which is for a control thread (see [`Processor`](crate::Processor)).
//!
//! The count is evidence, not proof: a stray `release` that cancelled a real `addRef` makes a kept
//! object look balanced. The object is never freed, only armed again, so that case stays
//! memory-safe (the holder reaches a live object that answers for the request it was armed for).
//! That is the accepted cost. What is kept grows only with what the plugin itself keeps.

use std::any::{Any, TypeId};

use tutti_rt_lock::Mutex;
use tutti_vst3_sys::{Class, PinnedWrapper};

/// What a plugin keeps parked: one entry per object, keyed by its type, and whether the next
/// request of its kind may take it back.
pub(crate) struct Lot {
    /// `None` once the lot is closed.
    items: Mutex<Option<Vec<Parked>>>,
}

struct Parked {
    id: TypeId,
    reusable: bool,
    object: Box<dyn Any + Send>,
}

/// What becomes of a lent object at the end of its life. Nothing is freed: the object is parked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    /// The count is at the owner's own (never touched, or the plugin's references look balanced):
    /// parked, inert, and taken back by the next request of its kind.
    Reusable,
    /// The count is above the owner's own, the plugin still holds the object: parked, inert, never
    /// reused, freed when the module unloads.
    Kept,
}

impl Fate {
    /// The fate of a set of objects: the worse of the two.
    pub(crate) fn and(self, other: Fate) -> Fate {
        match (self, other) {
            (Fate::Reusable, Fate::Reusable) => Fate::Reusable,
            _ => Fate::Kept,
        }
    }
}

/// The count the owner itself holds of a [`PinnedWrapper`]: with no plugin reference outstanding,
/// `ref_count` is this.
const OWNER: usize = 1;

/// The fate of one pinned object by its count: at the owner's, reusable; above it, kept.
pub(crate) fn standing<C: Class>(object: &PinnedWrapper<C>) -> Fate {
    if object.ref_count() <= OWNER {
        Fate::Reusable
    } else {
        Fate::Kept
    }
}

impl Lot {
    pub(crate) fn new() -> Self {
        Self {
            items: Mutex::new(Some(Vec::new())),
        }
    }

    /// Takes a reusable parked `T` for which `fits` holds, to arm it again. A kept one is never
    /// taken.
    pub(crate) fn take_if<T: Any + Send>(&self, fits: impl Fn(&T) -> bool) -> Option<T> {
        let mut guard = self.items.lock();
        let items = guard.as_mut()?;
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

    /// Parks `object`, or gives it back if the lot is closed.
    fn park<T: Any + Send>(&self, object: T, reusable: bool) -> Result<(), T> {
        match self.items.lock().as_mut() {
            Some(items) => {
                items.push(Parked {
                    id: TypeId::of::<T>(),
                    reusable,
                    object: Box::new(object),
                });
                Ok(())
            }
            None => Err(object),
        }
    }

    /// How many objects are parked now, reusable or kept.
    pub(crate) fn len(&self) -> usize {
        self.items.lock().as_ref().map_or(0, Vec::len)
    }

    /// Frees everything parked, and takes nothing from here on. The module calls this once no
    /// plugin code can run.
    pub(crate) fn close(&self) {
        let items = self.items.lock().take();
        drop(items);
    }
}

/// Ends the life of a lent object by its `fate`: parked in `lot`. If the lot is closed the object
/// is dropped, kept or not: the module is gone, and no plugin code can reach it. With no lot (an
/// object lent outside a plugin) a reusable object is dropped, as no plugin can reach it, and a
/// kept one is never freed.
pub(crate) fn retire<T: Any + Send>(lot: Option<&Lot>, object: T, fate: Fate) {
    if let Some(lot) = lot {
        if let Err(object) = lot.park(object, fate == Fate::Reusable) {
            // Outside the lot's lock: what the object holds may reach the lot as it goes.
            drop(object);
        }
        return;
    }
    match fate {
        Fate::Reusable => drop(object),
        Fate::Kept => std::mem::forget(object),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{Fate, Lot, retire};

    #[test]
    fn a_closed_lot_takes_nothing_more() {
        let lot = Lot::new();
        let object = Arc::new(());
        retire(Some(&lot), Arc::clone(&object), Fate::Reusable);
        retire(Some(&lot), Arc::clone(&object), Fate::Kept);
        assert_eq!((lot.len(), Arc::strong_count(&object)), (2, 3));
        lot.close();
        assert_eq!((lot.len(), Arc::strong_count(&object)), (0, 1));
        retire(Some(&lot), Arc::clone(&object), Fate::Reusable);
        assert_eq!((lot.len(), Arc::strong_count(&object)), (0, 1), "dropped");
        retire(Some(&lot), Arc::clone(&object), Fate::Kept);
        assert_eq!(
            (lot.len(), Arc::strong_count(&object)),
            (0, 1),
            "dropped too"
        );
        assert!(lot.take::<Arc<()>>().is_none());
    }
}
