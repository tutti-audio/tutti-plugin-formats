//! Private: the lock-free word of an instance's audio-thread role that more than one thread reads or writes:
//! who holds the role. Its atomics become loom's under the loom cfg flag, so the `loom_` test models the
//! shipped code.

use sync::{AtomicUsize, Ordering};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicUsize, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicUsize, Ordering};
}

/// The kind of hold a thread has on the audio-thread role, the low bit of the holder word.
pub(crate) const VIA_ENTER: usize = 1;

/// Who holds the audio-thread role: `thread << 1 | VIA_ENTER` for `Processor::enter`, `thread << 1` for the
/// main side (`deactivate`); 0 for nobody. A thread reads the word to ask whether it is the holder, so a
/// thread other than the holder never reads the token as its own: the token's thread is shifted past the
/// kind bit, and a thread number with its top bit clear loses nothing to the shift.
pub(crate) struct HolderToken(AtomicUsize);

impl HolderToken {
    pub(crate) fn new() -> Self {
        Self(AtomicUsize::new(0))
    }

    /// Records that `thread` holds the role.
    pub(crate) fn hold(&self, thread: usize, via_enter: bool) {
        debug_assert!(
            thread <= usize::MAX >> 1,
            "a thread id with its top bit set cannot be a holder token"
        );
        let token = (thread << 1) | (usize::from(via_enter) * VIA_ENTER);
        self.0.store(token, Ordering::SeqCst);
    }

    pub(crate) fn release(&self) {
        self.0.store(0, Ordering::SeqCst);
    }

    /// How `thread` holds the role (`VIA_ENTER` or 0), or `None` when it does not hold it.
    pub(crate) fn held_by(&self, thread: usize) -> Option<usize> {
        let held = self.0.load(Ordering::SeqCst);
        (held != 0 && held >> 1 == thread).then_some(held & VIA_ENTER)
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::sync::{Arc, Mutex};
    use loom::thread;

    use super::*;

    /// Two threads take the role in turn under the role's lock, as `enter` and `deactivate` do: while one
    /// holds it, the token names it and no other thread, and it is clear again before the lock is let go.
    #[test]
    fn loom_the_token_names_the_holder_under_the_roles_lock() {
        loom::model(|| {
            let token = Arc::new(HolderToken::new());
            let role = Arc::new(Mutex::new(()));
            let take = |me: usize, other: usize, via_enter: bool| {
                let token = Arc::clone(&token);
                let role = Arc::clone(&role);
                thread::spawn(move || {
                    let guard = role.lock().unwrap();
                    assert_eq!(token.held_by(me), None, "nobody holds it before");
                    token.hold(me, via_enter);
                    assert_eq!(token.held_by(me), Some(usize::from(via_enter) * VIA_ENTER));
                    assert_eq!(
                        token.held_by(other),
                        None,
                        "another thread is not the holder"
                    );
                    token.release();
                    drop(guard);
                })
            };
            let first = take(1, 2, true);
            let second = take(2, 1, false);
            first.join().unwrap();
            second.join().unwrap();
            assert_eq!(token.held_by(1), None);
            assert_eq!(token.held_by(2), None);
        });
    }
}
