//! Private: the objects a plugin may still hold, parked instead of freed.
//!
//! A COM object lent for one call (a state stream, its attribute list, a message, the process-time lists) may
//! be kept by a plugin that `addRef`s it or queries it, and the count cannot say who holds a reference. So an
//! object whose count was touched is neither freed nor abandoned: it is *parked* in its plugin's [`Lot`],
//! inert between calls, and the next call of its kind takes it back and re-arms it, so a plugin keeps at most
//! one parked object per kind. A [`Lot`] belongs to the plugin's [`Module`](crate::module::Module): when the
//! module's last holder drops, after the exit hook has run and the library is unloaded, no plugin code is left
//! to reach the objects and the module frees them.

use std::any::{Any, TypeId};

use tutti_rt_lock::Mutex;

/// What a plugin keeps parked: one entry per object, keyed by its type.
#[derive(Default)]
pub(crate) struct Lot {
    items: Mutex<Vec<(TypeId, Box<dyn Any + Send>)>>,
}

impl Lot {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Takes a parked `T` for which `fits` holds, to re-arm it.
    pub(crate) fn take_if<T: Any + Send>(&self, fits: impl Fn(&T) -> bool) -> Option<T> {
        let mut items = self.items.lock();
        let at = items.iter().position(|(id, o)| {
            *id == TypeId::of::<T>() && o.downcast_ref::<T>().is_some_and(&fits)
        })?;
        let (_, object) = items.swap_remove(at);
        object.downcast::<T>().ok().map(|b| *b)
    }

    /// Takes a parked `T`.
    pub(crate) fn take<T: Any + Send>(&self) -> Option<T> {
        self.take_if(|_: &T| true)
    }

    pub(crate) fn park<T: Any + Send>(&self, object: T) {
        self.items
            .lock()
            .push((TypeId::of::<T>(), Box::new(object)));
    }

    /// How many objects are parked now.
    pub(crate) fn len(&self) -> usize {
        self.items.lock().len()
    }

    /// Frees everything parked. The module calls this once no plugin code can run.
    pub(crate) fn free(&self) {
        let items = std::mem::take(&mut *self.items.lock());
        drop(items);
    }
}

/// Ends the life of a lent object: freed if no plugin can hold it, else parked in `lot`. With no lot to park
/// in (an object lent outside a plugin) a touched object is never freed.
pub(crate) fn retire<T: Any + Send>(lot: Option<&Lot>, object: T, touched: bool) {
    if !touched {
        drop(object);
    } else if let Some(lot) = lot {
        lot.park(object);
    } else {
        std::mem::forget(object);
    }
}
