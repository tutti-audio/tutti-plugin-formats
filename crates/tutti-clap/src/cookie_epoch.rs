//! A cookie epoch: the count of `rescan(ALL)` calls that ended the cookies issued before them.
//!
//! A plugin's cookie is valid only in the epoch it was issued in. A rescan moves the epoch and then raises
//! its notice (a release), so an app that takes the notice (an acquire) and then reads the epoch finds the
//! cookies of the earlier epoch already invalid. The `loom_` tests check that against the shipped
//! [`Epoch::rescan`] and [`Notifier`], with the atomics under loom's.

use sync::{AtomicU64, Ordering};

use crate::codec::CookieKey;
use crate::notifier::Notifier;
use crate::plugin::InstanceId;

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicU64, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicU64, Ordering};
}

/// The cookie epochs of one instance, which every cookie key reads together.
pub(crate) struct CookieEpochs {
    /// The parameter cookie epoch: bumped by `params.rescan(ALL)`, so a cookie issued before it reaches the
    /// plugin as null.
    pub(crate) params: Epoch,
    /// The trigger cookie epoch: bumped by `triggers.rescan(ALL)`.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) triggers: Epoch,
}

impl CookieEpochs {
    pub(crate) fn new() -> Self {
        Self {
            params: Epoch::new(),
            #[cfg(feature = "unstable-drafts")]
            triggers: Epoch::new(),
        }
    }

    /// The cookie epochs now: what the cookies a block of `instance` gets must have been issued in.
    #[inline]
    pub(crate) fn cookie_key(&self, instance: InstanceId) -> CookieKey {
        CookieKey {
            instance,
            epoch: self.params.now(),
            #[cfg(feature = "unstable-drafts")]
            trigger_epoch: self.triggers.now(),
        }
    }
}

/// One cookie epoch, from 0 and only ever rising.
pub(crate) struct Epoch(AtomicU64);

impl Epoch {
    pub(crate) fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// The epoch now: what a cookie issued now is valid in.
    pub(crate) fn now(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }

    /// Ends the epoch (when `ends`), then ORs `bits` into word `index` of `notifier`: the epoch moves first,
    /// so whoever takes the word finds the cookies already invalid. Answers whether the app is to be woken
    /// (`Notifier::wake_due`); nothing is raised for no bits.
    pub(crate) fn rescan<const N: usize>(
        &self,
        ends: bool,
        notifier: &Notifier<N>,
        index: usize,
        bits: u32,
        off_main: bool,
    ) -> bool {
        if ends {
            self.0.fetch_add(1, Ordering::AcqRel);
        }
        if bits == 0 {
            return false;
        }
        notifier.or_bits(index, bits);
        notifier.wake_due(off_main)
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::sync::Arc;
    use loom::thread;

    use super::*;

    /// A rescan(ALL) racing a take: a take that reads the notice's bit reads the epoch after the rescan, so
    /// a cookie issued before it is refused.
    #[test]
    fn loom_a_taken_rescan_has_ended_the_epoch() {
        loom::model(|| {
            let epoch = Arc::new(Epoch::new());
            let notifier = Arc::new(Notifier::<1>::new());
            let rescan = {
                let (epoch, notifier) = (Arc::clone(&epoch), Arc::clone(&notifier));
                thread::spawn(move || epoch.rescan(true, &notifier, 0, 1, true))
            };
            notifier.begin_take();
            let bits = notifier.take_word(0);
            if bits != 0 {
                assert_eq!(epoch.now(), 1, "a notice is read with its epoch ended");
            }
            rescan.join().unwrap();
            assert_eq!(epoch.now(), 1);
        });
    }

    /// Two rescans each end an epoch: neither is lost, and a reader sees the epoch only rise.
    #[test]
    fn loom_two_rescans_are_two_epochs() {
        loom::model(|| {
            let epoch = Arc::new(Epoch::new());
            let notifier = Arc::new(Notifier::<1>::new());
            let raisers: Vec<_> = (0..2)
                .map(|_| {
                    let (epoch, notifier) = (Arc::clone(&epoch), Arc::clone(&notifier));
                    thread::spawn(move || epoch.rescan(true, &notifier, 0, 1, true))
                })
                .collect();
            let first = epoch.now();
            let second = epoch.now();
            assert!(first <= second && second <= 2, "the epoch only rises");
            for raiser in raisers {
                raiser.join().unwrap();
            }
            assert_eq!(epoch.now(), 2, "each rescan ends an epoch");
        });
    }
}
