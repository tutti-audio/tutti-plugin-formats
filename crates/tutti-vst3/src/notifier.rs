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
//! tests here check every interleaving of the shipped code (one raiser, two raisers, a latest-value word); the role's holder token (`role_token.rs`) has its own, under the same cfg flag.

use sync::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering, fence};
}

/// `N` notice words, one wide word and the pending-wake flag.
pub(crate) struct Notifier<const N: usize> {
    words: [AtomicU32; N],
    /// A latest value of 64 bits that must be read whole (a size is two 32-bit halves).
    wide: AtomicU64,
    wake_pending: AtomicBool,
}

impl<const N: usize> Notifier<N> {
    pub(crate) fn new() -> Self {
        Self {
            words: std::array::from_fn(|_| AtomicU32::new(0)),
            wide: AtomicU64::new(0),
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

    /// Replaces the wide word with `value`: a latest value, read whole by the same take as the other words.
    pub(crate) fn store_wide(&self, value: u64) {
        // A swap, as `store_word`'s.
        self.wide.swap(value, Ordering::Release);
    }

    /// Takes the wide word, cleared.
    pub(crate) fn take_wide(&self) -> u64 {
        self.wide.swap(0, Ordering::Acquire)
    }

    /// Whether the app is to be woken for a notice raised just before: no wake is pending (one wake per take).
    pub(crate) fn wake_due(&self) -> bool {
        // Orders the raiser's write before its claim, against the taker's clear before its reads.
        fence(Ordering::SeqCst);
        !self.wake_pending.swap(true, Ordering::SeqCst)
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
            assert!(notifier.wake_due());
            let raiser = {
                let notifier = Arc::clone(&notifier);
                thread::spawn(move || {
                    notifier.or_bits(0, 1);
                    notifier.wake_due()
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

    /// Two raisers on a fresh notifier and no take: exactly one is told to wake the app, and both bits are
    /// there for the take.
    #[test]
    fn loom_two_raisers_one_wake() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            let raiser = |bit: u32| {
                let notifier = Arc::clone(&notifier);
                thread::spawn(move || {
                    notifier.or_bits(0, bit);
                    notifier.wake_due()
                })
            };
            let first = raiser(1);
            let second = raiser(2);
            let wakes = usize::from(first.join().unwrap()) + usize::from(second.join().unwrap());
            assert_eq!(wakes, 1, "one wake until the app takes");
            assert_eq!(notifier.take_word(0), 3, "both bits are there");
        });
    }

    /// Two raisers while the app takes: no bit is lost, a take is followed by at most one more wake, and a
    /// raiser that is not woken has its bit in the take or the next.
    #[test]
    fn loom_two_raisers_and_a_take() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            let raiser = |bit: u32| {
                let notifier = Arc::clone(&notifier);
                thread::spawn(move || {
                    notifier.or_bits(0, bit);
                    notifier.wake_due()
                })
            };
            let first = raiser(1);
            let second = raiser(2);
            notifier.begin_take();
            let taken = notifier.take_word(0);
            let wakes = usize::from(first.join().unwrap()) + usize::from(second.join().unwrap());
            let rest = notifier.take_word(0);
            assert_eq!(taken | rest, 3, "no bit is lost");
            assert!(
                (1..=2).contains(&wakes),
                "a wake for the first raise, one more at most after a take"
            );
        });
    }

    /// A latest-value word written twice while the app takes: what the take and the next one read ends with
    /// the last value, and a store that gets no wake is in the take.
    #[test]
    fn loom_latest_word() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            assert!(notifier.wake_due());
            let writer = {
                let notifier = Arc::clone(&notifier);
                thread::spawn(move || {
                    notifier.store_word(0, 5);
                    notifier.store_word(0, 7);
                    notifier.wake_due()
                })
            };
            notifier.begin_take();
            let taken = notifier.take_word(0);
            let woken = writer.join().unwrap();
            let rest = notifier.take_word(0);
            assert!([0, 5, 7].contains(&taken), "a value that was stored");
            let last = if rest == 0 { taken } else { rest };
            assert_eq!(last, 7, "the latest value is never lost");
            assert!(
                woken || taken == 7,
                "a store that gets no wake is in the take"
            );
        });
    }

    /// A wide value written twice while the app takes: what the take and the next one read ends with the last
    /// value, whole (never the halves of two), and a store that gets no wake is in the take.
    #[test]
    fn loom_wide_word() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            assert!(notifier.wake_due());
            let writer = {
                let notifier = Arc::clone(&notifier);
                thread::spawn(move || {
                    notifier.store_wide(0x0000_0001_0000_0002);
                    notifier.store_wide(0x0000_0003_0000_0004);
                    notifier.wake_due()
                })
            };
            notifier.begin_take();
            let taken = notifier.take_wide();
            let woken = writer.join().unwrap();
            let rest = notifier.take_wide();
            assert!(
                [0, 0x1_0000_0002, 0x3_0000_0004].contains(&taken),
                "a whole value"
            );
            let last = if rest == 0 { taken } else { rest };
            assert_eq!(last, 0x3_0000_0004, "the latest value is never lost");
            assert!(
                woken || taken == 0x3_0000_0004,
                "a store that gets no wake is in the take"
            );
        });
    }
}
