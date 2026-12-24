use std::fmt;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::Message;
use objc2::rc::Retained;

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
        if let Some(object) = self.0.take() {
            release_later(object);
        }
    }
}

/// How long the main queue waits before it releases an object, for the last events of a version 2 unit.
///
/// The system passes the unit's parameter events to its bridge from a thread of its own, a few milliseconds after
/// they were sent, and crashes when the bridge is being freed then: at every second release or so when an event was
/// sent just before, and never in some 1700 when 10 ms or more had passed (macOS 26.6). A unit may send one at any
/// time, and nothing says when the last one has arrived. This leaves room for a busy machine.
const LAST_EVENTS: Duration = Duration::from_millis(250);

/// Leaves an object to the main queue, which releases it once the unit's last events have arrived.
pub(crate) fn release_later<T: Message + 'static>(object: Retained<T>) {
    let object = OnMainQueue(object);
    let at = DispatchTime::try_from(LAST_EVENTS).unwrap_or(DispatchTime::NOW);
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
