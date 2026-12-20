//! Private: the wait-free block flow of one data-exchange queue.
//!
//! A queue owns `n` blocks. Each is in one of three states: *free*, *locked* (the plugin holds it and fills
//! it), *ready* (the plugin sent it; the control side has not given it back yet). One thread, the audio
//! thread, [locks](Flow::lock) and [releases](Flow::release) blocks; one control thread at a time (the
//! queue's delivery lock serializes them) takes the sent ids in the order they were sent
//! ([`take_ready`](Flow::take_ready)) and [gives each block back](Flow::give_back) once the receiver has
//! read it.
//!
//! The audio side never waits, allocates or frees: `lock` is a scan of the `n` states (`n` is fixed when
//! the queue is built), `release` is a few stores. The sent ids go through a ring of `n` places: an id is in
//! the ring only while its block is ready, so at most `n` ids are there and the ring cannot overflow.
//!
//! The ordering is the whole proof, and the `loom_` tests here run it on the shipped code:
//!
//! - the audio side writes a block's bytes between its `lock` and its `release`; `release(send)` publishes
//!   the ring entry with a `Release` store of `tail`, and `take_ready` reads `tail` with `Acquire`, so the
//!   bytes are visible to the control side that takes the id;
//! - the control side reads the bytes, then `give_back` stores *free* with `Release`; `lock`'s
//!   compare-exchange reads it with `Acquire`, so the audio side never writes a block the control side is
//!   still reading.

use sync::{AtomicU8, AtomicU32, AtomicUsize, Ordering};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicU8, AtomicU32, AtomicUsize, Ordering};
}

const FREE: u8 = 0;
const LOCKED: u8 = 1;
const READY: u8 = 2;

/// Why [`Flow::release`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Misuse {
    /// The id is not one of the queue's blocks.
    UnknownBlock,
    /// The block is not locked: it was freed already, or never locked.
    NotLocked,
}

/// The states of `n` blocks and the ring of the ids sent.
pub(crate) struct Flow {
    states: Box<[AtomicU8]>,
    ring: Box<[AtomicU32]>,
    /// Ids pushed, by the audio thread. The two counters wrap (a 32-bit `usize` wraps after 2^32 sends):
    /// only their difference and their value modulo the ring's length are read, and both sides read the
    /// same counter value for the same id.
    tail: AtomicUsize,
    /// Ids taken, by the control side.
    head: AtomicUsize,
}

impl Flow {
    /// A flow of `blocks` free blocks.
    ///
    /// # Panics
    ///
    /// When `blocks` is 0.
    pub(crate) fn new(blocks: u32) -> Self {
        Self::starting_at(blocks, 0)
    }

    /// A flow whose counters start at `count`: the same as `new` but for where the counters wrap.
    fn starting_at(blocks: u32, count: usize) -> Self {
        assert!(blocks > 0, "a queue has at least one block");
        Self {
            states: (0..blocks).map(|_| AtomicU8::new(FREE)).collect(),
            ring: (0..blocks).map(|_| AtomicU32::new(0)).collect(),
            tail: AtomicUsize::new(count),
            head: AtomicUsize::new(count),
        }
    }

    /// How many blocks there are.
    pub(crate) fn blocks(&self) -> u32 {
        self.states.len() as u32
    }

    /// Locks the first free block, or `None` when every block is locked or ready. Audio thread; wait-free:
    /// one pass over the states.
    pub(crate) fn lock(&self) -> Option<u32> {
        self.states.iter().enumerate().find_map(|(id, state)| {
            // A plain load first: a state that is not free is passed without asking for the cache line
            // exclusively. Only this thread takes a block out of *free*, so a free state read here stays
            // free until the compare-exchange (which carries the `Acquire` of the hand-over).
            (state.load(Ordering::Relaxed) == FREE
                && state
                    .compare_exchange(FREE, LOCKED, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok())
            .then_some(id as u32)
        })
    }

    /// Gives a locked block up: sent (it joins the ring) or discarded (it is free at once). Audio thread;
    /// wait-free.
    ///
    /// # Errors
    ///
    /// [`Misuse::UnknownBlock`] for an id past the blocks, [`Misuse::NotLocked`] for a block the caller does
    /// not hold (freed twice, or never locked).
    pub(crate) fn release(&self, id: u32, send: bool) -> Result<(), Misuse> {
        let state = self.states.get(id as usize).ok_or(Misuse::UnknownBlock)?;
        // Only the audio thread moves a block out of *locked*, so this read cannot go stale.
        if state.load(Ordering::Relaxed) != LOCKED {
            return Err(Misuse::NotLocked);
        }
        if send {
            // The sole producer: no one else moves `tail`.
            let tail = self.tail.load(Ordering::Relaxed);
            self.ring[tail % self.ring.len()].store(id, Ordering::Relaxed);
            state.store(READY, Ordering::Relaxed);
            self.tail.store(tail.wrapping_add(1), Ordering::Release);
        } else {
            state.store(FREE, Ordering::Release);
        }
        Ok(())
    }

    /// Calls `f` with each id sent since the last call, oldest first; how many there were. The blocks stay
    /// ready until [`give_back`](Self::give_back). One caller at a time.
    pub(crate) fn take_ready(&self, mut f: impl FnMut(u32)) -> usize {
        let tail = self.tail.load(Ordering::Acquire);
        let mut head = self.head.load(Ordering::Relaxed);
        let taken = tail.wrapping_sub(head);
        while head != tail {
            f(self.ring[head % self.ring.len()].load(Ordering::Relaxed));
            head = head.wrapping_add(1);
        }
        self.head.store(head, Ordering::Relaxed);
        taken
    }

    /// Makes a block the receiver has read free again.
    pub(crate) fn give_back(&self, id: u32) {
        if let Some(state) = self.states.get(id as usize) {
            state.store(FREE, Ordering::Release);
        }
    }

    /// How many sent blocks the control side has not taken yet.
    pub(crate) fn pending(&self) -> usize {
        let tail = self.tail.load(Ordering::Acquire);
        tail.wrapping_sub(self.head.load(Ordering::Relaxed))
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_locked_in_order_until_none_is_free() {
        let flow = Flow::new(3);
        assert_eq!(flow.blocks(), 3);
        assert_eq!(
            [flow.lock(), flow.lock(), flow.lock(), flow.lock()],
            [Some(0), Some(1), Some(2), None]
        );
    }

    #[test]
    fn a_discarded_block_is_free_again_and_a_sent_one_is_not_until_given_back() {
        let flow = Flow::new(2);
        let a = flow.lock().unwrap();
        flow.release(a, false).unwrap();
        assert_eq!(flow.lock(), Some(a), "the discarded block is first again");
        flow.release(a, true).unwrap();
        let b = flow.lock().unwrap();
        assert_ne!(a, b);
        assert_eq!(flow.lock(), None, "the sent block is not free");
        let mut taken = Vec::new();
        assert_eq!(flow.take_ready(|id| taken.push(id)), 1);
        assert_eq!(taken, [a]);
        assert_eq!(flow.lock(), None, "taken is not given back");
        flow.give_back(a);
        assert_eq!(flow.lock(), Some(a));
    }

    #[test]
    fn sent_blocks_come_out_in_the_order_they_went_in() {
        let flow = Flow::new(4);
        let ids: Vec<u32> = (0..4).map(|_| flow.lock().unwrap()).collect();
        for &id in [2, 0, 3, 1].iter() {
            flow.release(ids[id], true).unwrap();
        }
        assert_eq!(flow.pending(), 4);
        let mut taken = Vec::new();
        flow.take_ready(|id| taken.push(id));
        assert_eq!(taken, [2, 0, 3, 1]);
        assert_eq!(flow.pending(), 0);
        assert_eq!(flow.take_ready(|_| panic!("nothing is left")), 0);
    }

    #[test]
    fn the_counters_wrap_past_the_largest_usize_with_the_ring_in_step() {
        // A ring of 3 does not divide 2^N: the slot of a counter value is the same on both sides.
        let flow = Flow::starting_at(3, usize::MAX - 2);
        for round in 0..8u32 {
            let ids: Vec<u32> = (0..3).map(|_| flow.lock().unwrap()).collect();
            for &id in &ids {
                flow.release(id, true).unwrap();
            }
            assert_eq!(flow.pending(), 3, "round {round}");
            let mut taken = Vec::new();
            assert_eq!(flow.take_ready(|id| taken.push(id)), 3);
            assert_eq!(taken, ids, "round {round}");
            assert_eq!(flow.pending(), 0);
            for id in ids {
                flow.give_back(id);
            }
        }
    }

    #[test]
    fn the_ring_wraps_over_many_rounds() {
        let flow = Flow::new(2);
        for round in 0..50u32 {
            let id = flow.lock().unwrap();
            flow.release(id, true).unwrap();
            let mut taken = Vec::new();
            flow.take_ready(|id| taken.push(id));
            assert_eq!(taken, [id], "round {round}");
            flow.give_back(id);
        }
    }

    #[test]
    fn a_block_freed_twice_or_never_locked_or_unknown_is_misuse() {
        let flow = Flow::new(2);
        assert_eq!(flow.release(0, true), Err(Misuse::NotLocked));
        assert_eq!(flow.release(9, true), Err(Misuse::UnknownBlock));
        let id = flow.lock().unwrap();
        flow.release(id, true).unwrap();
        assert_eq!(flow.release(id, true), Err(Misuse::NotLocked), "twice");
        assert_eq!(
            flow.release(id, false),
            Err(Misuse::NotLocked),
            "twice, discarded"
        );
        assert_eq!(flow.pending(), 1, "the refused calls sent nothing");
    }

    #[test]
    #[should_panic(expected = "at least one block")]
    fn a_flow_of_no_blocks_is_refused() {
        let _ = Flow::new(0);
    }
}

#[cfg(all(test, loom))]
mod loom_tests {
    use loom::cell::UnsafeCell;
    use loom::sync::Arc;
    use loom::thread;

    use super::*;

    /// The audio thread locks, fills and sends blocks; the control side takes them, reads and gives them back.
    /// A block's bytes are written only while it is locked and read only while it is ready, in the order they
    /// were sent; loom's `UnsafeCell` fails the model on any unordered access.
    #[test]
    fn loom_a_block_is_written_only_while_locked_and_read_only_after_it_was_sent() {
        loom::model(|| {
            let flow = Arc::new(Flow::new(2));
            let bytes = Arc::new([UnsafeCell::new(0u32), UnsafeCell::new(0u32)]);
            let audio = {
                let flow = Arc::clone(&flow);
                let bytes = Arc::clone(&bytes);
                thread::spawn(move || {
                    for round in 1..=3u32 {
                        if let Some(id) = flow.lock() {
                            bytes[id as usize].with_mut(|p| {
                                // SAFETY: the block is locked: this thread alone writes it.
                                unsafe { *p = round }
                            });
                            flow.release(id, true).unwrap();
                        }
                    }
                })
            };
            let mut seen = Vec::new();
            let take = |seen: &mut Vec<u32>| {
                flow.take_ready(|id| {
                    bytes[id as usize].with(|p| {
                        // SAFETY: the block is ready: the audio thread does not touch it until it is
                        // given back.
                        seen.push(unsafe { *p })
                    });
                    flow.give_back(id);
                });
            };
            take(&mut seen);
            take(&mut seen);
            audio.join().unwrap();
            take(&mut seen);
            assert!(
                seen.windows(2).all(|w| w[0] < w[1]),
                "blocks arrive in the order they were sent: {seen:?}"
            );
            assert!(seen.iter().all(|&v| (1..=3).contains(&v)));
        });
    }

    /// A discarded block goes free at once and is locked again; a sent one only after it was given back.
    #[test]
    fn loom_a_discarded_block_is_reused_and_a_sent_one_waits_for_give_back() {
        loom::model(|| {
            let flow = Arc::new(Flow::new(1));
            let audio = {
                let flow = Arc::clone(&flow);
                thread::spawn(move || {
                    let mut sent = 0u32;
                    for round in 0..3u32 {
                        if let Some(id) = flow.lock() {
                            let send = round % 2 == 0;
                            flow.release(id, send).unwrap();
                            sent += u32::from(send);
                        }
                    }
                    sent
                })
            };
            let mut taken = 0u32;
            flow.take_ready(|id| {
                taken += 1;
                flow.give_back(id);
            });
            let sent = audio.join().unwrap();
            flow.take_ready(|id| {
                taken += 1;
                flow.give_back(id);
            });
            assert_eq!(taken, sent, "every sent block is taken once");
        });
    }
}
