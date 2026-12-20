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
/// kind bit, and a thread number below `usize::MAX / 2` cannot reach it.
pub(crate) struct HolderToken(AtomicUsize);

impl HolderToken {
    pub(crate) fn new() -> Self {
        Self(AtomicUsize::new(0))
    }

    /// Records that `thread` holds the role.
    pub(crate) fn hold(&self, thread: usize, via_enter: bool) {
        debug_assert!(
            thread < usize::MAX / 2,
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
    use loom::sync::Arc;
    use loom::thread;

    use super::*;

    #[test]
    fn loom_holder_token_is_never_read_as_anothers() {
        loom::model(|| {
            let token = Arc::new(HolderToken::new());
            let holder = {
                let token = Arc::clone(&token);
                thread::spawn(move || {
                    // Thread number 1 holds through `enter`: the word is 0b11.
                    token.hold(1, true);
                    assert_eq!(token.held_by(1), Some(VIA_ENTER));
                    token.release();
                    assert_eq!(token.held_by(1), None);
                    token.hold(1, false);
                    assert_eq!(token.held_by(1), Some(0));
                    token.release();
                })
            };
            for other in [2, 3] {
                assert_eq!(token.held_by(other), None, "thread {other}");
            }
            holder.join().unwrap();
            assert_eq!(token.held_by(1), None, "the role is released");
        });
    }
}
