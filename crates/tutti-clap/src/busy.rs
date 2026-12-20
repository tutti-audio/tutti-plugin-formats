//! A claim on one slot that a background job holds until it ends: the one flag that keeps two jobs out of the
//! state slot.
//!
//! The claim acquires and the release releases, so what the last holder wrote is visible to the next. The
//! `loom_` tests check that against the shipped [`Busy`], with loom's cell for the data it guards.

use sync::{AtomicBool, Ordering};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, Ordering};
}

/// Whether a holder has the slot.
pub(crate) struct Busy(AtomicBool);

impl Busy {
    pub(crate) fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    /// Claims the slot; `false` when a holder has it.
    pub(crate) fn claim(&self) -> bool {
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Whether a holder has the slot now.
    pub(crate) fn is_held(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Ends the claim.
    pub(crate) fn release(&self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::cell::UnsafeCell;
    use loom::sync::Arc;
    use loom::sync::atomic::AtomicUsize;
    use loom::thread;

    use super::*;

    struct Slot {
        busy: Busy,
        data: UnsafeCell<u32>,
        holders: AtomicUsize,
    }

    // SAFETY: `data` is touched only by the holder of the claim, which is what the model checks: loom's cell
    // reports an unordered access.
    unsafe impl Sync for Slot {}

    fn hold(slot: &Slot) -> bool {
        if !slot.busy.claim() {
            return false;
        }
        // Relaxed on purpose: the count catches two holders by atomicity alone and orders nothing, so the
        // only edge between one holder's write and the next is the claim and the release under test.
        assert_eq!(
            slot.holders
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            0,
            "two holders"
        );
        slot.data.with_mut(|data| {
            // SAFETY: the claim is exclusive; loom reports any unordered access.
            unsafe { *data += 1 };
        });
        slot.holders
            .fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        slot.busy.release();
        true
    }

    /// Three callers claim, write and release: never two holders, what a holder wrote is visible to the next
    /// (loom's cell reports the race otherwise), and the claim is free again after.
    #[test]
    fn loom_the_slot_has_one_holder_and_passes_its_writes_on() {
        loom::model(|| {
            let slot = Arc::new(Slot {
                busy: Busy::new(),
                data: UnsafeCell::new(0),
                holders: AtomicUsize::new(0),
            });
            let others: Vec<_> = (0..2)
                .map(|_| {
                    let slot = Arc::clone(&slot);
                    thread::spawn(move || hold(&slot))
                })
                .collect();
            let mut served = usize::from(hold(&slot));
            for other in others {
                served += usize::from(other.join().unwrap());
            }
            assert!(served >= 1, "a free slot is claimed by one caller");
            assert!(slot.busy.claim(), "every holder released");
            // SAFETY: every other thread is joined.
            let written = slot.data.with(|data| unsafe { *data });
            assert_eq!(written as usize, served);
        });
    }
}
