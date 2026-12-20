//! A slot that lends one borrowed value to callbacks on other threads for the length of one operation, and
//! takes it back without a lock.
//!
//! An archive callback may come from any thread of the plug-in while `store` or `restore` runs, and the
//! stream it reaches is borrowed from the app's stack. The slot's state is **one atomic word**,
//! `generation:24 | live:1 | in flight:31` (the generation sits above bit 32):
//!
//! * [`open`](Guarded::open) publishes the payload and sets `live` with a new generation.
//! * [`enter`](Guarded::enter) (a callback) adds one to the in-flight count with `Acquire`, then looks at the
//!   word it got back: a callback that finds the slot dead, or of another generation than the ref it was given,
//!   gives its count back and refuses without touching the payload. A callback that finds it live holds the
//!   payload until its [`Entry`] drops (a `Release` decrement).
//! * [`close`](Guarded::close) clears `live` and bumps the generation in one read-modify-write, so every
//!   callback that has not entered refuses from then on and a stashed ref is dead at once. It then **yields
//!   until the in-flight count is zero** (an `Acquire` load that pairs with each `Entry`'s `Release`
//!   decrement) and takes the payload pointer away. The wait is bounded by one callback's use of the payload
//!   on a thread that has already entered, takes no lock, and is the one thing that keeps the borrowed value
//!   alive for it.
//!
//! One word makes "entered before the close" and "refused after it" a total order: a callback's increment
//! lands before the closing read-modify-write (and the close waits for it) or after it (and the callback sees
//! `live` clear).
//!
//! # The loom model
//!
//! `loom_a_callback_never_outlives_the_close` starts two callbacks before `open` (naming generation 1), then
//! opens, closes, and writes the lent cell as the lender. It catches, each reported by loom as a race on the
//! lent cell or on the payload pointer:
//!
//! * `Entry`'s decrement weakened from `Release`, or the wait's load from `Acquire`: the lender takes the
//!   payload while a callback's last read of it is not ordered before that.
//! * `open`'s `Release` or `enter`'s `Acquire` weakened: a callback that finds the slot live reads the payload
//!   pointer unordered after `open` wrote it.
//! * A close that does not wait, or an `enter` that is not one read-modify-write on the word: a callback is
//!   inside while the lender writes.
//!
//! `loom_a_stashed_ref_is_dead_after_the_close` covers the generation only: a ref of a closed operation is
//! refused, also once the next operation is open. It does not exercise the publish.
//!
//! The first model failed in CI with "Concurrent write accesses to `UnsafeCell`": its two callbacks wrote the
//! lent cell, and two entered callbacks (A enters, B enters, A writes, B writes) share the payload by `&T`, which
//! the slot allows. The model was wrong, not the protocol; the callbacks read now. The unit test
//! `the_close_waits_for_a_callback_that_is_inside` failed for a like reason of its own: it released the callback
//! after the closing thread *began* (sent a message before calling `close`), so the callback could leave before
//! the close cleared `live` and `close` rightly answered that nobody was inside. It now releases the callback
//! once `live` is observed clear, which is after the closing read-modify-write and while the callback's count
//! is still held.

#[cfg(loom)]
use loom::sync::atomic::{AtomicU64, Ordering};
#[cfg(not(loom))]
use std::sync::atomic::{AtomicU64, Ordering};

const LIVE: u64 = 1 << 31;
const COUNT: u64 = LIVE - 1;
const GENERATION_SHIFT: u32 = 32;
/// The generation is 24 bits: the ref a plug-in is given holds it beside a kind.
pub(crate) const GENERATION_MASK: u32 = 0x00FF_FFFF;

fn next_generation(word: u64) -> u64 {
    let generation = (word >> GENERATION_SHIFT) as u32 & GENERATION_MASK;
    // 0 is never a generation: a null ref names nothing.
    u64::from(if generation >= GENERATION_MASK {
        1
    } else {
        generation + 1
    })
}

mod cell {
    //! The payload cell, loom's under `cfg(loom)` so the model sees every access to it.
    #[cfg(loom)]
    pub(super) struct Cell<T>(loom::cell::UnsafeCell<T>);
    #[cfg(not(loom))]
    pub(super) struct Cell<T>(std::cell::UnsafeCell<T>);

    impl<T> Cell<T> {
        pub(super) fn new(value: T) -> Self {
            #[cfg(loom)]
            return Self(loom::cell::UnsafeCell::new(value));
            #[cfg(not(loom))]
            return Self(std::cell::UnsafeCell::new(value));
        }

        pub(super) fn with<R>(&self, read: impl FnOnce(*const T) -> R) -> R {
            #[cfg(loom)]
            return self.0.with(read);
            #[cfg(not(loom))]
            return read(self.0.get());
        }

        pub(super) fn with_mut<R>(&self, write: impl FnOnce(*mut T) -> R) -> R {
            #[cfg(loom)]
            return self.0.with_mut(write);
            #[cfg(not(loom))]
            return write(self.0.get());
        }
    }
}

/// A borrowed value lent to callbacks for one operation.
pub(crate) struct Guarded<T: ?Sized> {
    state: AtomicU64,
    payload: cell::Cell<Option<*const T>>,
}

// SAFETY: the payload pointer is written only while no callback is entered (by `open`, before it publishes, and
// by `close`, after the drain), and read only by a callback that entered; the in-flight count orders the two.
// Callbacks share the payload by `&T`, so `T: Sync`.
unsafe impl<T: ?Sized + Sync> Sync for Guarded<T> {}
// SAFETY: as for `Sync`; the slot owns no `T`.
unsafe impl<T: ?Sized + Sync> Send for Guarded<T> {}

impl<T: ?Sized> Guarded<T> {
    /// A closed slot.
    pub(crate) fn new() -> Self {
        Self {
            state: AtomicU64::new(0),
            payload: cell::Cell::new(None),
        }
    }

    /// Lends `payload` to callbacks and returns the generation they must name.
    ///
    /// # Safety
    ///
    /// The slot is closed (no operation is open), and `payload` stays valid until [`close`](Self::close)
    /// returns.
    pub(crate) unsafe fn open(&self, payload: *const T) -> u32 {
        // No callback is entered (the slot is closed), so the write is not shared.
        self.payload.with_mut(|cell| {
            // SAFETY: the cell is valid, and no callback reads it while the slot is closed.
            unsafe { cell.write(Some(payload)) }
        });
        // A refused callback of an earlier generation may hold a transient count: keep it.
        let mut word = self.state.load(Ordering::Relaxed);
        loop {
            let opened = (next_generation(word) << GENERATION_SHIFT) | LIVE | (word & COUNT);
            match self.state.compare_exchange_weak(
                word,
                opened,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => return ((opened >> GENERATION_SHIFT) as u32) & GENERATION_MASK,
                Err(now) => word = now,
            }
        }
    }

    /// A callback's entry: `Some` while the slot is live and of `generation`.
    pub(crate) fn enter(&self, generation: u32) -> Option<Entry<'_, T>> {
        let word = self.state.fetch_add(1, Ordering::Acquire);
        let live =
            word & LIVE != 0 && ((word >> GENERATION_SHIFT) as u32) & GENERATION_MASK == generation;
        if live {
            Some(Entry { slot: self })
        } else {
            self.state.fetch_sub(1, Ordering::Release);
            None
        }
    }

    /// Ends the operation: every callback that has not entered refuses from now on; waits (by yielding) for the
    /// ones that have. Returns whether any was inside when the slot closed (a refused stale callback's count,
    /// held for the length of one failed `enter`, can make it `true` once more than the callbacks that really
    /// were inside: it is a count the app reads, not a proof).
    pub(crate) fn close(&self) -> bool {
        let mut word = self.state.load(Ordering::Relaxed);
        let closed = loop {
            let closing = (next_generation(word) << GENERATION_SHIFT) | (word & COUNT);
            match self.state.compare_exchange_weak(
                word,
                closing,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => break word,
                Err(now) => word = now,
            }
        };
        while self.state.load(Ordering::Acquire) & COUNT != 0 {
            #[cfg(loom)]
            loom::thread::yield_now();
            #[cfg(not(loom))]
            std::thread::yield_now();
        }
        // Every entered callback has left: the lender may now end the payload's life. The pointer is left where it
        // is (it is read only by a callback that enters a live slot, and `open` replaces it first).
        closed & COUNT != 0
    }
}

/// A callback inside the slot: it reads the payload until it drops.
pub(crate) struct Entry<'a, T: ?Sized> {
    slot: &'a Guarded<T>,
}

impl<T: ?Sized> Entry<'_, T> {
    /// The payload, valid until the entry drops.
    pub(crate) fn payload(&self) -> &T {
        // SAFETY: the entry holds the in-flight count, which keeps `close` from returning, so the lender's
        // value is alive; the `Acquire` of `enter` ordered `open`'s write before this read, and a live slot
        // has a payload.
        self.slot
            .payload
            .with(|cell| unsafe { &*(*cell).expect("a live slot has a payload") })
    }
}

impl<T: ?Sized> Drop for Entry<'_, T> {
    fn drop(&mut self) {
        self.slot.state.fetch_sub(1, Ordering::Release);
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_closed_slot_refuses_and_a_new_generation_refuses_the_old_one() {
        let slot = Guarded::<u32>::new();
        let lent = 7u32;
        assert!(slot.enter(1).is_none(), "nothing is open yet");
        // SAFETY: closed, and `lent` outlives the close.
        let first = unsafe { slot.open(&lent) };
        assert_eq!(*slot.enter(first).unwrap().payload(), 7);
        assert!(slot.enter(first + 1).is_none(), "another generation's ref");
        assert!(!slot.close(), "nobody was inside");
        assert!(slot.enter(first).is_none(), "the ref died with the close");
        // SAFETY: closed again.
        let second = unsafe { slot.open(&lent) };
        assert_ne!(first, second);
        assert!(slot.enter(first).is_none());
        assert!(slot.enter(second).is_some());
        slot.close();
    }

    #[test]
    fn the_generation_skips_zero_when_it_wraps() {
        assert_eq!(
            next_generation(u64::from(GENERATION_MASK) << GENERATION_SHIFT),
            1
        );
        assert_eq!(next_generation(0), 1);
    }

    /// The close waits for a callback that entered: it does not return before the callback left.
    #[test]
    fn the_close_waits_for_a_callback_that_is_inside() {
        let slot = Guarded::<u32>::new();
        let lent = 5u32;
        // SAFETY: closed, and `lent` outlives the close.
        let generation = unsafe { slot.open(&lent) };
        let (entered_tx, entered_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let left = AtomicBool::new(false);
        let (slot, left) = (&slot, &left);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let entry = slot.enter(generation).expect("the slot is live");
                entered_tx.send(()).unwrap();
                go_rx.recv().unwrap();
                assert_eq!(*entry.payload(), 5);
                left.store(true, Ordering::SeqCst);
            });
            entered_rx.recv().unwrap();
            scope.spawn(move || {
                let was_inside = slot.close();
                assert!(was_inside, "a callback was inside when the slot closed");
                assert!(
                    left.load(Ordering::SeqCst),
                    "close returned before the callback left"
                );
            });
            // Release the callback only once the close has cleared `live` (its read-modify-write is done, the
            // callback's count is still held): otherwise the callback could leave before the close began, and
            // `close` would rightly report that nobody was inside.
            while slot.state.load(Ordering::Acquire) & LIVE != 0 {
                std::thread::yield_now();
            }
            go_tx.send(()).unwrap();
        });
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::cell::UnsafeCell;
    use loom::sync::Arc;
    use loom::thread;

    use super::*;

    /// What the model lends: a cell the entered callbacks only read (they share the payload by `&T`, so they may
    /// run together) and the lender writes only after the close, never both at once.
    struct Lent {
        data: UnsafeCell<u32>,
    }

    // SAFETY: `data` is touched only by an entered callback or, after the close, by the lender: what the
    // model checks (loom's cell reports an unordered access).
    unsafe impl Sync for Lent {}

    fn callback(slot: &Guarded<Lent>, generation: u32) -> bool {
        match slot.enter(generation) {
            Some(entry) => {
                entry.payload().data.with(|data| {
                    // SAFETY: entered, so the lender does not write it until this entry drops.
                    let _ = unsafe { *data };
                });
                true
            }
            None => false,
        }
    }

    /// Two callbacks race the open and the close: each is either inside (and the close waits, so its read is ordered before
    /// the lender's write) or refused. Loom reports a race if a read is not ordered before the write, i.e. if
    /// the close returned while a callback was inside, or a callback entered after the close saw zero.
    ///
    /// The first version of this model had the two callbacks *write* the cell, and loom reported "Concurrent
    /// write accesses to `UnsafeCell`" for two entered callbacks writing together: the interleaving (A enters,
    /// B enters, A writes, B writes) is allowed by the slot, which shares the payload by `&T`, so the model was
    /// wrong, not the protocol. The callbacks read now.
    #[test]
    fn loom_a_callback_never_outlives_the_close() {
        loom::model(|| {
            let slot = Arc::new(Guarded::<Lent>::new());
            let lent = Arc::new(Lent {
                data: UnsafeCell::new(0),
            });
            // The callbacks start before `open` and name the first generation (always 1): `thread::spawn` is
            // itself a synchronization edge, so a callback spawned after `open` would see the payload write
            // whatever the slot's orderings are. Started first, each one's only way to the payload is `open`'s
            // publish and its own `enter`.
            let callbacks: Vec<_> = (0..2)
                .map(|_| {
                    let slot = Arc::clone(&slot);
                    thread::spawn(move || callback(&slot, 1))
                })
                .collect();
            // SAFETY: closed; `lent` is kept alive by its `Arc` until after the close.
            let generation = unsafe { slot.open(&*lent as *const Lent) };
            assert_eq!(generation, 1);
            slot.close();
            // The lender takes the value back: an unordered callback access is a race here.
            // SAFETY: the close drained every callback.
            lent.data.with_mut(|data| unsafe { *data += 100 });
            for callback in callbacks {
                callback.join().unwrap();
            }
            // SAFETY: every thread is joined.
            let seen = lent.data.with(|data| unsafe { *data });
            assert_eq!(seen, 100);
        });
    }

    /// A ref of a closed slot is refused whatever the threads do, and the next operation's generation refuses it.
    #[test]
    fn loom_a_stashed_ref_is_dead_after_the_close() {
        loom::model(|| {
            let slot = Arc::new(Guarded::<Lent>::new());
            let lent = Arc::new(Lent {
                data: UnsafeCell::new(0),
            });
            // SAFETY: closed; `lent` outlives the close.
            let old = unsafe { slot.open(&*lent as *const Lent) };
            slot.close();
            let stale = {
                let slot = Arc::clone(&slot);
                thread::spawn(move || callback(&slot, old))
            };
            // SAFETY: closed; `lent` outlives the close.
            let new = unsafe { slot.open(&*lent as *const Lent) };
            assert_ne!(old, new);
            let fresh = callback(&slot, new);
            slot.close();
            assert!(!stale.join().unwrap(), "the old generation names nothing");
            assert!(fresh);
        });
    }
}
