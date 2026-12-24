use std::fmt;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::Message;
use objc2::rc::Retained;
use tutti_rt_main_thread::MainThreadMarker;

/// An object on its way from the thread that made it to the main thread, which alone may use it and release it.
/// When it never gets there, because nobody waits for it any more, the main queue releases it.
pub(crate) struct MainObject<T: Message + 'static>(Option<Retained<T>>);

// SAFETY: another thread can only pass the object on: `into_inner` is for the main thread, and `drop` releases it
// there.
unsafe impl<T: Message + 'static> Send for MainObject<T> {}

impl<T: Message + 'static> MainObject<T> {
    pub(crate) fn new(object: Retained<T>) -> Self {
        Self(Some(object))
    }

    /// The object, for the main thread.
    pub(crate) fn into_inner(mut self) -> Retained<T> {
        self.0.take().expect("only this and `drop` take the object")
    }
}

impl<T: Message + 'static> Drop for MainObject<T> {
    fn drop(&mut self) {
        // Released by the closure, on the main thread, or right here when this is that thread.
        if let Some(object) = self.0.take()
            && MainThreadMarker::new().is_none()
        {
            let object = OnMainQueue(object);
            DispatchQueue::main().exec_async(move || drop(object));
        }
    }
}

/// Leaves an object of the main thread's to the main queue, which releases it after `delay`.
pub(crate) fn release_after<T: Message + 'static>(delay: Duration, object: Retained<T>) {
    let object = OnMainQueue(object);
    let at = DispatchTime::try_from(delay).unwrap_or(DispatchTime::NOW);
    // It fails only for a time that cannot be stated, which `at` is not.
    let _ = DispatchQueue::main().after(at, move || drop(object));
}

/// What the main queue releases.
struct OnMainQueue<T: Message>(#[expect(dead_code, reason = "it is only released")] Retained<T>);

// SAFETY: it is made by the two above, and only the main queue has it afterwards.
unsafe impl<T: Message> Send for OnMainQueue<T> {}

impl<T: Message + 'static> fmt::Debug for MainObject<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MainObject").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use objc2::rc::Weak;
    use objc2_foundation::NSObject;

    use super::*;

    #[test]
    fn an_object_nobody_took_is_left_to_the_main_queue() {
        let object = NSObject::new();
        let weak = Weak::from_retained(&object);
        // A test's thread is not the main one, and nothing turns the main queue here.
        drop(MainObject::new(object));
        assert!(weak.load().is_some());

        let object = NSObject::new();
        let weak = Weak::from_retained(&object);
        drop(MainObject::new(object).into_inner());
        assert!(weak.load().is_none());
    }
}
