//! The wake protocol of the notice words: levels raised from any thread, taken by the app, and one
//! wake per take.
//!
//! The protocol is two store-then-load pairs, so each side fences between them:
//!
//! - a raiser ORs its bits in, fences, then claims the wake (`wake_pending`);
//! - the taker clears `wake_pending`, fences, then reads the words.
//!
//! Either the raiser's claim finds the flag still set (the taker has not cleared it yet, and reads
//! the bits after), or the taker's reads find the bits: a bit is never lost with no wake coming for
//! it.
//!
//! What is queued apart from the words (the commands and edits, under their own lock) is flagged in
//! `queued`, which the queue's writers set under that lock. A drain with no wake pending and
//! nothing flagged has nothing to clear and nothing to read, so it takes no lock and writes
//! nothing. It fences before it reads the two flags: a raise it does not see gets a wake after it,
//! and what was queued before the drain it does see.
//!
//! The `loom_` tests here check every interleaving of the shipped code (one raiser, two raisers, a
//! latest-value word, a queue); the role's holder token (`role_token.rs`) has its own, under the
//! same cfg flag.

use sync::{AtomicBool, AtomicU32, Ordering, fence};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, AtomicU32, Ordering, fence};
}

/// `N` notice words and the pending-wake flag.
pub(crate) struct Notifier<const N: usize> {
    words: [AtomicU32; N],
    wake_pending: AtomicBool,
    /// Whether the queue beside the words holds anything.
    queued: AtomicBool,
}

impl<const N: usize> Notifier<N> {
    pub(crate) fn new() -> Self {
        Self {
            words: std::array::from_fn(|_| AtomicU32::new(0)),
            wake_pending: AtomicBool::new(false),
            queued: AtomicBool::new(false),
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

    /// Whether the app is to be woken for a notice raised just before: no wake is pending (one wake
    /// per take).
    pub(crate) fn wake_due(&self) -> bool {
        // Orders the raiser's write before its claim, against the taker's clear before its reads.
        fence(Ordering::SeqCst);
        !self.wake_pending.swap(true, Ordering::SeqCst)
    }

    /// Starts a take: the next raise wakes again. Everything raised before this call's fence is
    /// read by the reads after it, or its raiser sees the flag clear.
    pub(crate) fn begin_take(&self) {
        self.wake_pending.store(false, Ordering::SeqCst);
        fence(Ordering::SeqCst);
    }

    /// Records whether the queue holds anything: the caller has the queue's lock.
    pub(crate) fn set_queued(&self, queued: bool) {
        // Relaxed: the queue's lock orders the writers, and a reader that needs this value is ordered after it, by
        // that lock, by program order, or by the fences of a raise and a drain.
        self.queued.store(queued, Ordering::Relaxed);
    }

    /// Whether the queue holds anything. A raise that is not seen here wakes the app, or already
    /// has.
    pub(crate) fn queued(&self) -> bool {
        self.queued.load(Ordering::Relaxed)
    }

    /// Starts a drain of the queue: [`begin_take`](Self::begin_take) when a wake is pending, and
    /// whether there is anything queued to read.
    pub(crate) fn begin_queue_take(&self) -> bool {
        // Pairs with `wake_due`'s fence: a raiser whose claim this load misses claims after it and wakes. With no
        // claim seen there is no flag to clear.
        fence(Ordering::SeqCst);
        if self.wake_pending.load(Ordering::Relaxed) {
            self.begin_take();
        }
        self.queued()
    }

    /// Takes word `index`, cleared.
    pub(crate) fn take_word(&self, index: usize) -> u32 {
        self.words[index].swap(0, Ordering::Acquire)
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::sync::{Arc, Mutex};
    use loom::thread;

    use super::*;

    /// A wake is pending (the app was told and has not taken yet), a raiser raises while the app
    /// takes: a raise that is not due a wake is seen by the take.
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

    /// Two raisers on a fresh notifier and no take: exactly one is told to wake the app, and both
    /// bits are there for the take.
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

    /// Two raisers while the app takes: no bit is lost, a take is followed by at most one more
    /// wake, and a raiser that is not woken has its bit in the take or the next.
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

    /// Two raisers of a queued item while the app drains, then drains again when it is woken: no
    /// item is lost, and whatever the first drain leaves was given a wake.
    #[test]
    fn loom_queue_drain() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            let queue = Arc::new(Mutex::new(0u32));
            let raiser = |bit: u32| {
                let (notifier, queue) = (Arc::clone(&notifier), Arc::clone(&queue));
                thread::spawn(move || {
                    {
                        let mut queue = queue.lock().unwrap();
                        *queue |= bit;
                        notifier.set_queued(true);
                    }
                    notifier.wake_due()
                })
            };
            let drain = |notifier: &Notifier<1>, queue: &Mutex<u32>| {
                if !notifier.begin_queue_take() {
                    return 0;
                }
                let mut queue = queue.lock().unwrap();
                notifier.set_queued(false);
                std::mem::take(&mut *queue)
            };
            let first = raiser(1);
            let second = raiser(2);
            let taken = drain(&notifier, &queue);
            let wakes = usize::from(first.join().unwrap()) + usize::from(second.join().unwrap());
            if taken != 3 {
                assert!(wakes >= 1, "what is left has a wake coming");
            }
            assert_eq!(taken | drain(&notifier, &queue), 3, "no item is lost");
        });
    }

    /// A raise that happens before a drain is read by it, with the wake claimed or not.
    #[test]
    fn loom_queue_drain_after_a_raise() {
        loom::model(|| {
            let notifier = Arc::new(Notifier::<1>::new());
            let queue = Arc::new(Mutex::new(0u32));
            assert!(!notifier.begin_queue_take(), "nothing yet");
            let raiser = {
                let (notifier, queue) = (Arc::clone(&notifier), Arc::clone(&queue));
                thread::spawn(move || {
                    let mut queue = queue.lock().unwrap();
                    *queue = 1;
                    notifier.set_queued(true);
                })
            };
            raiser.join().unwrap();
            assert!(notifier.begin_queue_take(), "the raise is seen");
            assert_eq!(*queue.lock().unwrap(), 1);
        });
    }

    /// A latest-value word written twice while the app takes: what the take and the next one read
    /// ends with the last value, and a store that gets no wake is in the take.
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
}
