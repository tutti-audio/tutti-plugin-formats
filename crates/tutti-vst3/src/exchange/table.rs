//! Private: the table of open queues, read wait-free by the audio thread and changed by the main thread.
//!
//! A slot holds a pointer to a boxed value (the queue's handle) and a count of the readers inside it. The
//! audio thread's [`get`](Table::get) announces itself in the count, fences, and only then reads the pointer;
//! the main thread's [`remove`](Table::remove) unpublishes the pointer, fences, and frees the value only when
//! the count reads zero. Each side's store comes before its load of the other's word, so one of them sees the
//! other: either the reader sees the null pointer and leaves, or the remover sees the reader and waits for
//! it. The `loom_` test here runs that on the shipped code.
//!
//! Nothing here depends on the plugin being inactive when a queue closes: a reader inside a value always
//! outlives its use of it.

use std::marker::PhantomData;
use std::ops::Deref;
use std::ptr;

use sync::{AtomicPtr, AtomicUsize, Ordering, fence, yield_now};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicPtr, AtomicUsize, Ordering, fence};
    #[cfg(loom)]
    pub(super) use loom::thread::yield_now;
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering, fence};
    #[cfg(not(loom))]
    pub(super) use std::thread::yield_now;
}

struct Slot<T> {
    ptr: AtomicPtr<T>,
    readers: AtomicUsize,
}

/// A fixed number of slots, each empty or holding one boxed `T`.
pub(crate) struct Table<T> {
    slots: Box<[Slot<T>]>,
    /// The table owns boxed values: `Send` and `Sync` follow `T`'s.
    _owns: PhantomData<Box<T>>,
}

/// A reader's hold on a slot's value: the value is not freed while it lives.
pub(crate) struct Held<'a, T> {
    slot: &'a Slot<T>,
    value: &'a T,
}

impl<T> Deref for Held<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

impl<T> Drop for Held<'_, T> {
    fn drop(&mut self) {
        // The value is not read after this: `Release` orders this reader's uses before the remover's
        // `Acquire` read of zero.
        self.slot.readers.fetch_sub(1, Ordering::Release);
    }
}

impl<T> Table<T> {
    /// A table of `slots` empty slots.
    pub(crate) fn new(slots: usize) -> Self {
        Self {
            slots: (0..slots)
                .map(|_| Slot {
                    ptr: AtomicPtr::new(ptr::null_mut()),
                    readers: AtomicUsize::new(0),
                })
                .collect(),
            _owns: PhantomData,
        }
    }

    /// How many slots there are.
    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    /// The value in slot `id`, held until the guard drops. Wait-free: no allocation, no lock, no loop.
    pub(crate) fn get(&self, id: u32) -> Option<Held<'_, T>> {
        let slot = self.slots.get(id as usize)?;
        slot.readers.fetch_add(1, Ordering::Relaxed);
        // The announcement comes before the read of the pointer: the pair `remove` mirrors.
        // fence removed for the loom check
        let p = slot.ptr.load(Ordering::Acquire);
        if p.is_null() {
            slot.readers.fetch_sub(1, Ordering::Release);
            return None;
        }
        // SAFETY: `p` came from `Box::into_raw` in `install`, and `remove` frees it only after it has
        // unpublished it and then read this slot's reader count as zero. This reader's increment is before
        // its load of `ptr`, with a `SeqCst` fence between, and `remove`'s null swap is before its fence and
        // its read of the count: either this load saw the null (and returned above), or `remove` reads this
        // increment and waits until the guard drops.
        let value = unsafe { &*p };
        Some(Held { slot, value })
    }

    /// Puts `value` in the first empty slot: the slot's index, or the value back when none is empty. Main
    /// thread: one caller at a time.
    pub(crate) fn install(&self, value: T) -> Result<u32, T> {
        let raw = Box::into_raw(Box::new(value));
        for (id, slot) in self.slots.iter().enumerate() {
            if slot
                .ptr
                .compare_exchange(ptr::null_mut(), raw, Ordering::Release, Ordering::Relaxed)
                .is_ok()
            {
                return Ok(id as u32);
            }
        }
        // SAFETY: `raw` came from `Box::into_raw` above and no slot took it.
        Err(*unsafe { Box::from_raw(raw) })
    }

    /// Empties slot `id` and returns its value, once no reader is inside it. Waits (yielding) for a reader
    /// that is: main thread only, never the audio thread.
    pub(crate) fn remove(&self, id: u32) -> Option<T> {
        let slot = self.slots.get(id as usize)?;
        let raw = slot.ptr.swap(ptr::null_mut(), Ordering::AcqRel);
        if raw.is_null() {
            return None;
        }
        // The null is published before the reader count is read: the pair `get` mirrors.
        fence(Ordering::SeqCst);
        while slot.readers.load(Ordering::Acquire) != 0 {
            yield_now();
        }
        // SAFETY: `raw` came from `Box::into_raw` in `install`, the swap took it out of the slot (so no new
        // reader can reach it) and no reader is inside it.
        Some(*unsafe { Box::from_raw(raw) })
    }

    /// Whether slot `id` holds a value. Main thread: nothing else installs or removes.
    pub(crate) fn is_open(&self, id: u32) -> bool {
        self.slots
            .get(id as usize)
            .is_some_and(|slot| !slot.ptr.load(Ordering::Acquire).is_null())
    }
}

impl<T> Drop for Table<T> {
    fn drop(&mut self) {
        for id in 0..self.slots.len() {
            drop(self.remove(id as u32));
        }
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct Probe(Arc<AtomicBool>);

    impl Drop for Probe {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_value_goes_to_the_first_empty_slot_and_comes_out_once() {
        let table = Table::new(2);
        assert_eq!(table.install("a"), Ok(0));
        assert_eq!(table.install("b"), Ok(1));
        assert_eq!(table.install("c"), Err("c"), "the table is full");
        assert_eq!(*table.get(1).unwrap(), "b");
        assert_eq!(table.remove(0), Some("a"));
        assert_eq!(table.remove(0), None);
        assert!(table.get(0).is_none());
        assert!(!table.is_open(0) && table.is_open(1));
        assert_eq!(table.install("d"), Ok(0), "a freed slot is reused");
        assert!(table.get(7).is_none(), "no such slot");
        assert_eq!(table.len(), 2);
    }

    #[test]
    fn a_value_the_table_still_holds_is_dropped_with_it() {
        let dropped = Arc::new(AtomicBool::new(false));
        let table = Table::new(1);
        assert!(table.install(Probe(Arc::clone(&dropped))).is_ok());
        assert!(!dropped.load(Ordering::SeqCst));
        drop(table);
        assert!(dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn a_remove_waits_for_the_reader_inside_the_slot() {
        let dropped = Arc::new(AtomicBool::new(false));
        let table = Arc::new(Table::new(1));
        assert!(table.install(Probe(Arc::clone(&dropped))).is_ok());
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
        let reader = {
            let table = Arc::clone(&table);
            let dropped = Arc::clone(&dropped);
            std::thread::spawn(move || {
                let held = table.get(0).expect("the value is there");
                held_tx.send(()).unwrap();
                go_rx.recv().unwrap();
                assert!(!dropped.load(Ordering::SeqCst), "not freed under a reader");
                drop(held);
            })
        };
        held_rx.recv().unwrap();
        let remover = {
            let table = Arc::clone(&table);
            std::thread::spawn(move || drop(table.remove(0)))
        };
        // The slot is unpublished at once: no new reader gets in while the old one is still inside.
        while table.is_open(0) {
            std::thread::yield_now();
        }
        assert!(table.get(0).is_none());
        go_tx.send(()).unwrap();
        reader.join().unwrap();
        remover.join().unwrap();
        assert!(dropped.load(Ordering::SeqCst));
    }
}

#[cfg(all(test, loom))]
mod loom_tests {
    use loom::sync::Arc;
    use loom::sync::atomic::{AtomicBool, Ordering};
    use loom::thread;

    use super::*;

    struct Probe {
        dropped: Arc<AtomicBool>,
        value: u32,
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    /// The audio thread reads the slot while the main thread removes it: the reader sees either no value or
    /// the whole value, and the value is never dropped while a reader holds it.
    ///
    /// This model rests on the two `fence(SeqCst)` calls of `get` and `remove` (the store-load pair: the
    /// reader's increment before its pointer load, the remover's null swap before its count load). It is meant
    /// to FAIL when the fence in `get` or in `remove` is deleted. A loom release that models `fence(SeqCst)`
    /// as less than a full fence would let it pass without them; CI's mutation run (delete the fence, expect a
    /// failure here) is the check that it does not, and a pass with a fence removed means this model proves
    /// nothing about the pair.
    #[test]
    fn loom_a_removed_value_is_never_freed_under_a_reader() {
        loom::model(|| {
            let dropped = Arc::new(AtomicBool::new(false));
            let table = Arc::new(Table::new(1));
            assert!(
                table
                    .install(Probe {
                        dropped: Arc::clone(&dropped),
                        value: 7,
                    })
                    .is_ok()
            );
            let reader = {
                let table = Arc::clone(&table);
                let dropped = Arc::clone(&dropped);
                thread::spawn(move || {
                    if let Some(held) = table.get(0) {
                        assert!(
                            !dropped.load(Ordering::SeqCst),
                            "the value was freed under its reader"
                        );
                        let probe: &Probe = &held;
                        assert_eq!(probe.value, 7);
                        assert!(!dropped.load(Ordering::SeqCst));
                    }
                })
            };
            let removed = table.remove(0);
            assert!(removed.is_some());
            drop(removed);
            reader.join().unwrap();
            assert!(dropped.load(Ordering::SeqCst));
            assert!(table.get(0).is_none());
        });
    }

    /// A value installed while a reader looks is seen whole or not at all.
    #[test]
    fn loom_an_installed_value_is_seen_whole_or_not_at_all() {
        loom::model(|| {
            let table = Arc::new(Table::new(1));
            let reader = {
                let table = Arc::clone(&table);
                thread::spawn(move || {
                    if let Some(held) = table.get(0) {
                        assert_eq!(*held, 41);
                    }
                })
            };
            assert!(table.install(41u32).is_ok());
            reader.join().unwrap();
        });
    }

    /// A slot is emptied and filled again while a reader straddles both: the reader sees no value, the first
    /// value or the second, whole, and neither is dropped while it holds it.
    #[test]
    fn loom_a_reused_slot_is_seen_whole_and_never_freed_under_a_straddling_reader() {
        loom::model(|| {
            let first = Arc::new(AtomicBool::new(false));
            let second = Arc::new(AtomicBool::new(false));
            let table = Arc::new(Table::new(1));
            assert!(
                table
                    .install(Probe {
                        dropped: Arc::clone(&first),
                        value: 1,
                    })
                    .is_ok()
            );
            let reader = {
                let table = Arc::clone(&table);
                let first = Arc::clone(&first);
                let second = Arc::clone(&second);
                thread::spawn(move || {
                    if let Some(held) = table.get(0) {
                        let probe: &Probe = &held;
                        let own = match probe.value {
                            1 => &first,
                            2 => &second,
                            other => panic!("a value that was never installed: {other}"),
                        };
                        assert!(!own.load(Ordering::SeqCst), "freed under its reader");
                        thread::yield_now();
                        assert!(!own.load(Ordering::SeqCst), "freed under its reader");
                    }
                })
            };
            drop(table.remove(0));
            assert!(first.load(Ordering::SeqCst));
            assert!(
                table
                    .install(Probe {
                        dropped: Arc::clone(&second),
                        value: 2,
                    })
                    .is_ok()
            );
            drop(table.remove(0));
            reader.join().unwrap();
            assert!(second.load(Ordering::SeqCst));
        });
    }
}
