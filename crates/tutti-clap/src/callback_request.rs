//! The plugin's `request_callback`: owed from the call until `on_main_thread` is next called.
//!
//! Unlike the words of the [`Notifier`], the app's take leaves it as it is, and only the call of `on_main_thread` ends
//! it. What the plugin wrote before it asked is visible to that call: the request releases and
//! [`take`](CallbackRequest::take) acquires. The `loom_` tests check that, and that a request from another thread or
//! from inside `on_main_thread` has a wake coming, against the shipped [`CallbackRequest`] and [`Notifier`].

use sync::{AtomicBool, Ordering};

use crate::notifier::Notifier;

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, Ordering};
}

/// Whether the plugin asked for `on_main_thread` and has not had it since.
pub(crate) struct CallbackRequest(AtomicBool);

impl CallbackRequest {
    pub(crate) fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// Records a request, then answers whether the app is to be woken for it ([`Notifier::wake_due`]).
    pub(crate) fn raise<const N: usize>(&self, notifier: &Notifier<N>, off_main: bool) -> bool {
        // A swap, not a store: a take of two requests then sees what was written before both, and not the last alone.
        self.0.swap(true, Ordering::Release);
        notifier.wake_due(off_main)
    }

    pub(crate) fn is_raised(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Ends the request, just before `on_main_thread` is called: one made from now on is another. Answers whether
    /// there was one.
    pub(crate) fn take(&self) -> bool {
        self.0.swap(false, Ordering::Acquire)
    }

    /// Whether the app is to be woken for a request made while `on_main_thread` ran, when it returns: the plugin may
    /// make one on the main thread, which wakes nobody.
    pub(crate) fn wake_due<const N: usize>(&self, notifier: &Notifier<N>) -> bool {
        self.is_raised() && notifier.wake_due(true)
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::cell::UnsafeCell;
    use loom::sync::Arc;
    use loom::sync::atomic::AtomicUsize;
    use loom::thread;

    use super::*;

    /// A callback request and the notifier of its instance, with what two threads of the plugin wrote before they asked.
    struct Instance {
        request: CallbackRequest,
        notifier: Notifier<1>,
        written: [UnsafeCell<u32>; 2],
    }

    // SAFETY: `written` is written before the request and read after the request is taken, which is what the model
    // checks: loom's cell reports an unordered access.
    unsafe impl Sync for Instance {}

    impl Instance {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                request: CallbackRequest::new(),
                notifier: Notifier::new(),
                written: [UnsafeCell::new(0), UnsafeCell::new(0)],
            })
        }

        /// Writes cell `index` and asks, as a thread of the plugin does; whether the app is woken.
        fn write_and_ask(&self, index: usize) -> bool {
            // SAFETY: no one else touches the cell before the request.
            self.written[index].with_mut(|cell| unsafe { *cell = 7 });
            self.request.raise(&self.notifier, true)
        }

        fn read(&self, index: usize) -> u32 {
            // SAFETY: the request that was taken follows the write; loom reports it if it does not.
            self.written[index].with(|cell| unsafe { *cell })
        }
    }

    /// The app was woken and takes while the plugin asks: a request that is due no wake is in the take.
    #[test]
    fn loom_a_callback_request_has_a_wake_or_is_in_the_take() {
        loom::model(|| {
            let instance = Instance::new();
            assert!(instance.notifier.wake_due(true));
            let plugin = {
                let instance = Arc::clone(&instance);
                thread::spawn(move || instance.request.raise(&instance.notifier, true))
            };
            instance.notifier.begin_take();
            let taken = instance.request.is_raised();
            let woken = plugin.join().unwrap();
            assert!(woken || taken, "a request with no wake is in the take");
        });
    }

    /// `on_main_thread` reads what the plugin's other thread wrote before it asked for the call.
    #[test]
    fn loom_on_main_thread_sees_what_was_written_before_the_request() {
        loom::model(|| {
            let instance = Instance::new();
            let plugin = {
                let instance = Arc::clone(&instance);
                thread::spawn(move || instance.write_and_ask(0))
            };
            if instance.request.take() {
                assert_eq!(instance.read(0), 7);
            }
            assert!(plugin.join().unwrap(), "the first request wakes");
        });
    }

    /// Two threads ask before one `on_main_thread`: it reads what each wrote.
    #[test]
    fn loom_on_main_thread_sees_the_writes_of_every_request_it_answers() {
        loom::model(|| {
            let instance = Instance::new();
            let asked = Arc::new(AtomicUsize::new(0));
            let threads = [0, 1].map(|index| {
                let (instance, asked) = (Arc::clone(&instance), Arc::clone(&asked));
                thread::spawn(move || {
                    instance.write_and_ask(index);
                    // Relaxed on purpose: it orders nothing, so the only edge is the request's.
                    asked.fetch_add(1, Ordering::Relaxed);
                })
            });
            if asked.load(Ordering::Relaxed) == 2 && instance.request.take() {
                assert_eq!([instance.read(0), instance.read(1)], [7, 7]);
            }
            for thread in threads {
                thread.join().unwrap();
            }
        });
    }

    /// The plugin asks again on the main thread, inside `on_main_thread`, while another of its threads asks too: the
    /// app is woken once.
    #[test]
    fn loom_a_request_inside_on_main_thread_wakes_once() {
        loom::model(|| {
            let instance = Instance::new();
            let plugin = {
                let instance = Arc::clone(&instance);
                thread::spawn(move || instance.request.raise(&instance.notifier, true))
            };
            instance.request.take();
            assert!(!instance.request.raise(&instance.notifier, false));
            let after = instance.request.wake_due(&instance.notifier);
            let other = plugin.join().unwrap();
            assert!(after ^ other, "one wake until the app takes");
        });
    }
}
