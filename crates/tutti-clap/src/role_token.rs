//! Private: the lock-free words of an instance's audio-thread role that more than one thread reads or
//! writes: who holds the role, whose `process` the holder is inside, and whether a `request_exec` is running. Their
//! atomics become loom's under the loom cfg flag, so the `loom_` tests model the shipped code.

use clap_sys::plugin::clap_plugin;
use sync::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
}

/// The kind of hold a thread has on the audio-thread role, the low bit of the holder word.
pub(crate) const VIA_ENTER: usize = 1;

/// Who holds the audio-thread role: `thread << 1 | VIA_ENTER` for `Processor::enter`, `thread << 1` for the
/// main side (`deactivate`); 0 for nobody. A thread reads the word to ask whether it is the holder, so a
/// thread other than the holder never reads the token as its own: the token's thread is shifted past the
/// kind bit, and a thread number with its top bit clear loses nothing to the shift.
///
/// Its accesses are `Relaxed`, because the one question asked is "is it me?" and a thread's number is stored by
/// that thread only. A thread reads its own latest store to the word or a later one: while it holds the role no
/// other thread stores (the next holder takes the role's lock first), so it reads its token; once it has released,
/// every later value is 0 or another thread's. Nothing is published through the word: what a holder reads of an
/// earlier one is ordered by the role's lock.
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

/// The plugin whose `process` the role's holder is inside, null outside one.
///
/// Its accesses are `Relaxed`: only the holder writes it, and a reader trusts what it read only when
/// [`HolderToken`] names the reader. That thread sees its own latest write, and what an earlier holder wrote is
/// ordered before it by the role's lock. Another thread may read any value, and discards it.
pub(crate) struct ProcessingMark(AtomicPtr<clap_plugin>);

impl ProcessingMark {
    pub(crate) fn new() -> Self {
        Self(AtomicPtr::new(std::ptr::null_mut()))
    }

    #[inline]
    pub(crate) fn enter(&self, plugin: *const clap_plugin) {
        self.0.store(plugin.cast_mut(), Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn leave(&self) {
        self.0.store(std::ptr::null_mut(), Ordering::Relaxed);
    }

    /// The plugin, which means something to the role's holder only.
    pub(crate) fn get(&self) -> *const clap_plugin {
        self.0.load(Ordering::Relaxed)
    }
}

/// Whether a `thread_pool.request_exec` is running: CLAP forbids a second, concurrent or from a task.
pub(crate) struct ExecGate(AtomicBool);

impl ExecGate {
    pub(crate) fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// Claims the one `request_exec` there may be at a time; `false` when one is running.
    pub(crate) fn begin(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn end(&self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::cell::UnsafeCell;
    use loom::sync::{Arc, Mutex};
    use loom::thread;

    use super::*;

    /// A cell only the holder of a claim touches, in loom's cell: an unordered access is reported.
    struct Guarded(UnsafeCell<u32>);

    // SAFETY: the cell is touched only by the thread whose `begin` succeeded, until its `end`; loom's cell
    // reports an access that is not ordered by that claim.
    unsafe impl Sync for Guarded {}

    /// Two threads ask for the one `request_exec`: never both at once, and when one has ended the other may
    /// have it, with what the first wrote visible to the second.
    #[test]
    fn loom_exec_gate_begin_and_end() {
        loom::model(|| {
            let gate = Arc::new(ExecGate::new());
            let cell = Arc::new(Guarded(UnsafeCell::new(0)));
            let running = Arc::new(AtomicUsize::new(0));
            let run = |gate: Arc<ExecGate>, cell: Arc<Guarded>, running: Arc<AtomicUsize>| {
                move || {
                    if !gate.begin() {
                        return false;
                    }
                    assert_eq!(
                        running.fetch_add(1, Ordering::SeqCst),
                        0,
                        "two request_exec at once"
                    );
                    cell.0.with_mut(|value| {
                        // SAFETY: the claim is exclusive; loom reports any unordered access.
                        unsafe { *value += 1 };
                    });
                    running.fetch_sub(1, Ordering::SeqCst);
                    gate.end();
                    true
                }
            };
            let other = thread::spawn(run(
                Arc::clone(&gate),
                Arc::clone(&cell),
                Arc::clone(&running),
            ));
            let mine = run(gate, cell, running)();
            let theirs = other.join().unwrap();
            assert!(
                mine || theirs,
                "a request_exec is refused only while one runs"
            );
        });
    }

    /// A thread that is not the holder never reads the holder's token as its own, whatever the holder is
    /// doing: thread numbers 2 and 3 are the shifted token (`1 << 1`) and the token itself (`1 << 1 | 1`),
    /// and neither is the holder.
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

    /// The role passes between two threads under its lock: each holder reads the token and the processing mark as
    /// it left them, never as the other did, and a thread that has released never reads itself as the holder.
    #[test]
    fn loom_the_role_passes_between_threads() {
        loom::model(|| {
            let token = Arc::new(HolderToken::new());
            let mark = Arc::new(ProcessingMark::new());
            let role = Arc::new(Mutex::new(()));
            let take = |me: usize| {
                let (token, mark, role) =
                    (Arc::clone(&token), Arc::clone(&mark), Arc::clone(&role));
                thread::spawn(move || {
                    let plugin = std::ptr::without_provenance::<clap_plugin>(me * 8);
                    let guard = role.lock().unwrap();
                    assert_eq!(token.held_by(me), None, "nobody holds it before");
                    token.hold(me, true);
                    assert!(mark.get().is_null(), "the last holder left its process");
                    mark.enter(plugin);
                    assert_eq!(token.held_by(me), Some(VIA_ENTER));
                    assert_eq!(mark.get(), plugin, "this holder's own write");
                    mark.leave();
                    token.release();
                    drop(guard);
                    // Without the lock, while the other thread may hold the role.
                    assert_eq!(token.held_by(me), None, "released");
                })
            };
            let first = take(1);
            let second = take(2);
            first.join().unwrap();
            second.join().unwrap();
            assert!(mark.get().is_null());
        });
    }
}
