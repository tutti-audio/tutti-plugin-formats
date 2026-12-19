//! The wake protocol of the notice words: levels raised from any thread, taken by the app, and one wake per
//! take.
//!
//! The protocol is two store-then-load pairs, so each side fences between them:
//!
//! - a raiser ORs its bits in, fences, then claims the wake (`wake_pending`);
//! - the taker clears `wake_pending`, fences, then reads the words.
//!
//! Either the raiser's claim finds the flag still set (the taker has not cleared it yet, and reads the bits
//! after), or the taker's reads find the bits: a bit is never lost with no wake coming for it. The `loom_`
//! tests (`loom_notices`, `loom_wide_word`) check every interleaving of the shipped code; the scratch pool's
//! slot claim has its own (`ext/scratch_memory.rs`), under the same cfg flag.

use sync::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
}

/// `N` notice words, two wide latest-value words, and the pending-wake flag.
pub(crate) struct Notifier<const N: usize> {
    words: [AtomicU32; N],
    /// Latest values of several fields packed in one word each, so a take never reads one field of two
    /// requests.
    wide: [AtomicU64; 2],
    wake_pending: AtomicBool,
}

impl<const N: usize> Notifier<N> {
    pub(crate) fn new() -> Self {
        Self {
            words: std::array::from_fn(|_| AtomicU32::new(0)),
            wide: [AtomicU64::new(0), AtomicU64::new(0)],
            wake_pending: AtomicBool::new(false),
        }
    }

    /// ORs `bits` into word `index`.
    pub(crate) fn or_bits(&self, index: usize, bits: u32) {
        self.words[index].fetch_or(bits, Ordering::Release);
    }

    /// Replaces word `index` with `value`: a latest value, read by the same take as the ORed bits.
    pub(crate) fn store_word(&self, index: usize, value: u32) {
        // A swap, not a store: every write to the word is then a read-modify-write, so all of them, the
        // take's included, sit in one modification order that a model checker orders as the hardware does.
        self.words[index].swap(value, Ordering::Release);
    }

    /// Replaces wide word `index` with `value`: a latest value, read by the same take as the words.
    pub(crate) fn store_wide(&self, index: usize, value: u64) {
        // A swap, not a store, as in `store_word`.
        self.wide[index].swap(value, Ordering::Release);
    }

    /// Takes wide word `index`, cleared.
    pub(crate) fn take_wide(&self, index: usize) -> u64 {
        self.wide[index].swap(0, Ordering::Acquire)
    }

    /// Whether the app is to be woken for a notice raised just before: `off_main` (a thread other than the
    /// main thread raised it) and no wake is pending (one wake per take).
    pub(crate) fn wake_due(&self, off_main: bool) -> bool {
        // Orders the raiser's write before its claim, against the taker's clear before its reads.
        fence(Ordering::SeqCst);
        off_main && !self.wake_pending.swap(true, Ordering::SeqCst)
    }

    /// Starts a take: the next raise wakes again. Everything raised before this call's fence is read by the
    /// reads after it, or its raiser sees the flag clear.
    pub(crate) fn begin_take(&self) {
        self.wake_pending.store(false, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }

    /// Takes word `index`, cleared.
    pub(crate) fn take_word(&self, index: usize) -> u32 {
        self.words[index].swap(0, Ordering::Acquire)
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::sync::Arc;
    use loom::thread;

    use super::*;

    /// A wake is pending (the app was told and has not taken yet), a raiser raises while the app takes: a
    /// raise that is not due a wake is seen by the take.
    #[test]
    fn loom_notices() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            assert!(notifier.wake_due(true));
            let raiser = {
                let notifier = Arc::clone(&notifier);
                thread::spawn(move || {
                    notifier.or_bits(0, 1);
                    notifier.wake_due(true)
                })
            };
            notifier.begin_take();
            let taken = notifier.take_word(0);
            let woken = raiser.join().unwrap();
            let rest = notifier.take_word(0);
            assert_eq!(taken | rest, 1, "the bit is never lost");
            assert!(
                woken || taken == 1,
                "a raise that gets no wake is in the take"
            );
        });
    }

    /// The wide word is a latest value: a store racing a take is in the take or in the next one, and a store
    /// that is not due a wake is seen by the take.
    #[test]
    fn loom_wide_word() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            assert!(notifier.wake_due(true));
            let raiser = {
                let notifier = Arc::clone(&notifier);
                thread::spawn(move || {
                    notifier.store_wide(0, 7);
                    notifier.wake_due(true)
                })
            };
            notifier.begin_take();
            let taken = notifier.take_wide(0);
            let woken = raiser.join().unwrap();
            let rest = notifier.take_wide(0);
            assert_eq!(taken | rest, 7, "the value is never lost");
            assert!(
                woken || taken == 7,
                "a store that gets no wake is in the take"
            );
        });
    }
}
