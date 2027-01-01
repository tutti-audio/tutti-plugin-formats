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
//! never reused.
//!
//! A counted reference means alive, COM's own rule: **an object on which the plugin still holds a
//! count is never freed**, in whatever order things end. The others are freed by whoever comes
//! last. A [`Lot`] belongs to the plugin's [`Module`](crate::Module): when the module's last holder
//! drops, after the exit hook has run and the library is unloaded, the module closes the lot, which
//! frees what the plugin holds no count on, reading the counts then. An owner that comes after
//! that, such as a `Processor` dropped after its plugin, finds the lot closed: a closed lot takes
//! nothing more, and the object is freed there unless it is held. The module's end is no licence to
//! free a held one: a library often stays loaded after it is unloaded (Objective-C classes, unique
//! symbols), and a static smart pointer of the plugin's then releases at the app's exit.
//!
//! A held object that reaches that end is leaked, and stays leaked if the plugin releases it later.
//! With it stays what it holds: its plugin's `HostState`, with the app's `notify` and `edit_stamp`
//! functions, which are no longer called. Nothing else does: the closed lot is empty, so the other
//! objects of the plugin and of the module are freed as ever.
//!
//! So an object is freed on the thread of the module's end or of its owner's. Neither is the audio
//! thread: an owner that a `Processor` holds goes when the `Processor` is dropped, which is for a
//! control thread (see [`Processor`](crate::Processor)).
//!
//! The count is evidence, not proof: a stray `release` that cancelled a real `addRef` makes a held
//! object look balanced. While the module lives such an object is only armed again, so that case
//! stays memory-safe (the holder reaches a live object that answers for the request it was armed
//! for); at the module's end it is freed. That is the accepted cost. What is kept grows only with
//! what the plugin itself keeps.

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
    object: Box<dyn Lent>,
}

/// What is lent to a plugin, an object or a set of them: it says by its counts whether the plugin
/// still holds it.
pub(crate) trait Lent: Any + Send {
    /// What the counts say now.
    fn fate(&self) -> Fate;
}

/// The class of a pinned object lent to a plugin.
pub(crate) trait LentClass: Class {
    /// The fate of the further objects this one lends, if it does.
    fn others(&self) -> Fate {
        Fate::Reusable
    }
}

impl<C: LentClass> Lent for PinnedWrapper<C>
where
    PinnedWrapper<C>: Any + Send,
{
    fn fate(&self) -> Fate {
        standing(self).and(C::others(self))
    }
}

/// Ends `object` for good: freed, or leaked if the plugin holds a count on it.
fn free_unless_held<T: Lent + ?Sized>(object: Box<T>) {
    match object.fate() {
        Fate::Reusable => drop(object),
        Fate::Kept => {
            std::mem::forget(object);
        }
    }
}

/// What the counts of a lent object say at the end of its life, and again when it would be freed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fate {
    /// The count is at the owner's own (never touched, or the plugin's references look balanced):
    /// parked, inert, taken back by the next request of its kind, and freed at the module's end.
    Reusable,
    /// The count is above the owner's own, the plugin still holds the object: parked, inert, never
    /// reused, and never freed while that count is held.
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
    pub(crate) fn take_if<T: Lent>(&self, fits: impl Fn(&T) -> bool) -> Option<T> {
        let mut guard = self.items.lock();
        let items = guard.as_mut()?;
        let at = items.iter().position(|p| {
            p.reusable
                && p.id == TypeId::of::<T>()
                && (p.object.as_ref() as &dyn Any)
                    .downcast_ref::<T>()
                    .is_some_and(&fits)
        })?;
        let parked = items.swap_remove(at);
        let object: Box<dyn Any> = parked.object;
        object.downcast::<T>().ok().map(|b| *b)
    }

    /// Takes a reusable parked `T`.
    pub(crate) fn take<T: Lent>(&self) -> Option<T> {
        self.take_if(|_: &T| true)
    }

    /// Parks `object`, or gives it back if the lot is closed.
    fn park<T: Lent>(&self, object: T) -> Result<(), T> {
        let reusable = object.fate() == Fate::Reusable;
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

    /// Frees what is parked and the plugin holds no count on, leaks the rest, and takes nothing
    /// from here on. The module calls this once its library is unloaded.
    pub(crate) fn close(&self) {
        let items = self.items.lock().take();
        // Outside the lot's lock: what an object holds may reach the lot as it goes.
        for parked in items.into_iter().flatten() {
            free_unless_held(parked.object);
        }
    }
}

/// Ends the life of a lent object: parked in `lot`. If the lot is closed, or with no lot (an object
/// lent outside a plugin), it is freed, unless the plugin holds a count on it: then it is leaked.
pub(crate) fn retire<T: Lent>(lot: Option<&Lot>, object: T) {
    let object = match lot {
        Some(lot) => match lot.park(object) {
            Ok(()) => return,
            Err(object) => object,
        },
        None => object,
    };
    free_unless_held(Box::new(object));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{Fate, Lent, Lot, retire};

    /// A lent object whose count the test moves, and which watches its own end.
    struct Counted {
        held: Arc<AtomicBool>,
        _alive: Arc<()>,
    }

    impl Lent for Counted {
        fn fate(&self) -> Fate {
            if self.held.load(Ordering::Relaxed) {
                Fate::Kept
            } else {
                Fate::Reusable
            }
        }
    }

    fn counted(alive: &Arc<()>, held: bool) -> (Counted, Arc<AtomicBool>) {
        let held = Arc::new(AtomicBool::new(held));
        let object = Counted {
            held: Arc::clone(&held),
            _alive: Arc::clone(alive),
        };
        (object, held)
    }

    #[test]
    fn closing_a_lot_frees_what_is_not_held_then_and_nothing_else() {
        let lot = Lot::new();
        let alive = Arc::new(());
        let (balanced, _) = counted(&alive, false);
        let (held, _) = counted(&alive, true);
        let (taken_after, count) = counted(&alive, false);
        let (given_back, released) = counted(&alive, true);
        for object in [balanced, held, taken_after, given_back] {
            retire(Some(&lot), object);
        }
        // The counts are read when the lot closes, not as the object was parked.
        count.store(true, Ordering::Relaxed);
        released.store(false, Ordering::Relaxed);
        assert_eq!((lot.len(), Arc::strong_count(&alive)), (4, 5));
        lot.close();
        assert_eq!(
            (lot.len(), Arc::strong_count(&alive)),
            (0, 3),
            "the two held stay"
        );
    }

    #[test]
    fn a_closed_lot_takes_nothing_more() {
        let lot = Lot::new();
        let alive = Arc::new(());
        lot.close();
        retire(Some(&lot), counted(&alive, false).0);
        assert_eq!((lot.len(), Arc::strong_count(&alive)), (0, 1), "freed");
        retire(Some(&lot), counted(&alive, true).0);
        assert_eq!((lot.len(), Arc::strong_count(&alive)), (0, 2), "leaked");
        assert!(lot.take::<Counted>().is_none());
    }

    #[test]
    fn with_no_lot_a_held_object_is_leaked_and_any_other_freed() {
        let alive = Arc::new(());
        retire(None, counted(&alive, false).0);
        retire(None, counted(&alive, true).0);
        assert_eq!(Arc::strong_count(&alive), 2);
    }
}
