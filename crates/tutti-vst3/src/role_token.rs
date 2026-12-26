//! Private: the lock-free words of an instance's audio-thread role that more than one thread reads
//! or writes: who holds the role, and whether the holder is inside a block. Their atomics become
//! loom's under the loom cfg flag, so the `loom_` tests model the shipped code.

use sync::{AtomicBool, AtomicUsize, Ordering};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
}

/// The kind of hold a thread has on the audio-thread role, the low bit of the holder word.
pub(crate) const VIA_ENTER: usize = 1;

/// Who holds the audio-thread role: `thread << 1 | VIA_ENTER` for `Processor::enter`, `thread << 1`
/// for the main side (`deactivate`); 0 for nobody. A thread reads the word to ask whether it is the
/// holder, so a thread other than the holder never reads the token as its own: the token's thread
/// is shifted past the kind bit, and a thread number with its top bit clear loses nothing to the
/// shift.
///
/// Its accesses are `Relaxed`, because the one question asked is "is it me?" and a thread's number
/// is stored by that thread only. A thread reads its own latest store to the word or a later one:
/// while it holds the role no other thread stores (the next holder takes the role's lock first), so
/// it reads its token; once it has released, every later value is 0 or another thread's. Nothing is
/// published through the word: what a holder reads of an earlier one is ordered by the role's lock.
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
        self.0.store(token, Ordering::Relaxed);
    }

    pub(crate) fn release(&self) {
        self.0.store(0, Ordering::Relaxed);
    }

    /// How `thread` holds the role (`VIA_ENTER` or 0), or `None` when it does not hold it.
    pub(crate) fn held_by(&self, thread: usize) -> Option<usize> {
        let held = self.0.load(Ordering::Relaxed);
        (held != 0 && held >> 1 == thread).then_some(held & VIA_ENTER)
    }
}

/// Whether a block is running: the plugin's process-time objects answer only then, and only the
/// role's holder.
///
/// Only the holder of the role writes it, between taking the role's lock and letting it go, so a
/// plain store does: no write races another. It guards nothing by itself across threads, since what
/// a process-time object reaches is the holder's alone and [`HolderToken`] says who that is. The
/// `Release` store and `Acquire` load let a thread the plugin starts during a block read the block
/// as running, so that its call is counted.
pub(crate) struct BlockOpen(AtomicBool);

impl BlockOpen {
    pub(crate) fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    #[inline]
    pub(crate) fn set(&self, open: bool) {
        self.0.store(open, Ordering::Release);
    }

    pub(crate) fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::sync::{Arc, Mutex};
    use loom::thread;

    use super::*;

    /// Two threads take the role in turn under the role's lock, as `enter` and `deactivate` do:
    /// while one holds it, the token names it and no other thread, and it is clear again before the
    /// lock is let go.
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

    /// The role passes between two threads under its lock, each running a block: a holder is let in
    /// only inside its own block, finds the last holder's closed, and once it has released never
    /// reads itself as the holder.
    #[test]
    fn loom_blocks_and_the_role_passes_between_threads() {
        loom::model(|| {
            let token = Arc::new(HolderToken::new());
            let block = Arc::new(BlockOpen::new());
            let role = Arc::new(Mutex::new(()));
            let take = |me: usize| {
                let (token, block, role) =
                    (Arc::clone(&token), Arc::clone(&block), Arc::clone(&role));
                thread::spawn(move || {
                    let guard = role.lock().unwrap();
                    token.hold(me, true);
                    assert!(!block.get(), "the last holder closed its block");
                    block.set(true);
                    assert!(block.get() && token.held_by(me).is_some(), "let in");
                    block.set(false);
                    assert!(!block.get());
                    token.release();
                    drop(guard);
                    // Without the lock, while the other thread may be inside its block.
                    assert_eq!(token.held_by(me), None, "released");
                })
            };
            let first = take(1);
            let second = take(2);
            first.join().unwrap();
            second.join().unwrap();
            assert!(!block.get());
        });
    }

    /// A thread started inside a block reads the block as running and is not the holder.
    #[test]
    fn loom_a_thread_of_the_blocks_sees_it_running() {
        loom::model(|| {
            let token = Arc::new(HolderToken::new());
            let block = Arc::new(BlockOpen::new());
            token.hold(1, true);
            block.set(true);
            let worker = {
                let (token, block) = (Arc::clone(&token), Arc::clone(&block));
                thread::spawn(move || {
                    assert!(block.get(), "the block is running");
                    assert_eq!(token.held_by(2), None, "and the thread is not the holder");
                })
            };
            worker.join().unwrap();
            block.set(false);
            token.release();
        });
    }
}
