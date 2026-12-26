use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::AtomicU32;

use sync::{AtomicBool, Ordering};

use crate::error::{Error, ErrorKind};

mod sync {
    #[cfg(loom)]
    pub(super) use loom::sync::atomic::{AtomicBool, Ordering};
    #[cfg(not(loom))]
    pub(super) use std::sync::atomic::{AtomicBool, Ordering};
}

/// The alignment of a slot: a `u128`'s.
#[repr(align(16))]
struct Chunk(#[allow(dead_code, reason = "the bytes are reached through raw pointers")] [u8; 16]);

struct PoolInner {
    bytes: usize,
    /// How many chunks one slot spans.
    stride: usize,
    memory: Box<[UnsafeCell<Chunk>]>,
    claimed: Box<[AtomicBool]>,
}

// SAFETY: a slot's memory is reached only through the pointer `slot_ptr` hands out, to the one thread that
// claimed the slot (`claimed` is set with `compare_exchange` and cleared on release), so two threads never
// touch one slot at once; the rest of the fields are immutable.
unsafe impl Sync for PoolInner {}
// SAFETY: as above; nothing in the pool is tied to a thread.
unsafe impl Send for PoolInner {}

/// The scratch memory a [`Host`](crate::Host) lends its plugins: a fixed number of slots of a fixed
/// size, never reallocated, so no pointer a plugin holds for a call dangles. Cloning shares the
/// pool.
///
/// It is `Send + Sync`: clones share one pool that any thread may take a slot from.
///
/// # Examples
///
/// ```
/// use tutti_clap::ScratchPool;
///
/// let pool = ScratchPool::new(64 * 1024, 4)?;
/// assert_eq!((pool.bytes(), pool.slots()), (64 * 1024, 4));
/// assert!(ScratchPool::new(0, 4).is_err());
/// # Ok::<(), tutti_clap::Error>(())
/// ```
///
/// # Using it
///
/// A plugin that needs a large work buffer inside `process` (an FFT, a convolution block) would
/// otherwise keep one per instance. With `clap.scratch-memory/1` (a draft) it asks the host once,
/// when it is activated, for the size it may need, and in each call it borrows that much memory
/// that every plugin of the host shares.
///
/// Offer the pool with [`Host::with_scratch`](crate::Host::with_scratch); the extension is then
/// offered to every plugin made with that host. There is no
/// [`HostExtensions`](crate::HostExtensions) flag and no event to read: the binding answers the
/// plugin's `reserve` and `access` itself. Size the pool for the largest request a plugin may make
/// (`bytes`, which a larger `reserve` is refused for) and the most threads that are inside a plugin
/// call at once (`slots`: the audio thread, plus a thread-pool task for each worker). A `reserve`
/// above the pool's size is answered false, and the plugin decides what it does without the memory.
///
/// ```no_run
/// use tutti_clap::ScratchPool;
/// use tutti_clap::Host;
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
///
/// // One mebibyte of scratch for the audio thread and three thread-pool workers.
/// fn host(main: MainThreadMarker) -> Result<Host, tutti_clap::Error> {
///     let pool = ScratchPool::new(1 << 20, 4)?;
///     Ok(Host::new(main, "demo", "1")?.with_scratch(pool))
/// }
/// # let _ = host;
/// ```
///
/// # What a plugin gets
///
/// There is no plugin-side view: the reservation belongs to the plugin's `activate`.
///
/// - `reserve` (`[main-thread & being-activated]`, so inside `activate`, or a background
///   activation's run) answers true for a request within the pool's size and false above it. The
///   last call invalidates the ones before, a refused one included, and deactivating releases the
///   request. The `max_concurrency_hint` is not used: the pool's slot count is the app's.
/// - `access` (`[audio-thread]`) gives the calling thread a slot for the length of the plugin's
///   call (one `process`, or one thread-pool task): a slot is claimed with an atomic and released
///   when the call returns, with no allocation and no lock. A thread past the slot count, one
///   outside such a call, and a plugin that reserved nothing get null, which CLAP allows
///   (scratch-memory.h).
///
/// The memory is zeroed once when the pool is made; whatever a call leaves in it, the next may
/// find.
#[derive(Clone)]
pub struct ScratchPool {
    inner: Arc<PoolInner>,
}

impl std::fmt::Debug for ScratchPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScratchPool")
            .field("bytes", &self.inner.bytes)
            .field("slots", &self.inner.claimed.len())
            .finish()
    }
}

impl ScratchPool {
    /// A pool of `slots` slots of `bytes` bytes each; `bytes` is also the most `reserve` answers
    /// true for.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `bytes` is 0 or above `u32::MAX` (CLAP's `reserve` takes a
    /// `u32`), `slots` is 0, or the memory cannot be allocated.
    ///
    /// # Examples
    ///
    /// See [`ScratchPool`] for an example.
    pub fn new(bytes: usize, slots: usize) -> Result<ScratchPool, Error> {
        let invalid =
            |what: &str| Error::new(ErrorKind::InvalidInput, "create a scratch pool", what);
        if bytes == 0 || u32::try_from(bytes).is_err() {
            return Err(invalid("the size is outside 1..=u32::MAX"));
        }
        if slots == 0 {
            return Err(invalid("the pool needs a slot"));
        }
        let stride = bytes.div_ceil(16);
        let total = stride
            .checked_mul(slots)
            .ok_or_else(|| invalid("the pool is too large"))?;
        let mut memory = Vec::new();
        memory.try_reserve_exact(total).map_err(|e| {
            Error::with_source(
                ErrorKind::InvalidInput,
                "create a scratch pool",
                "the pool needs more memory than there is",
                e,
            )
        })?;
        memory.resize_with(total, || UnsafeCell::new(Chunk([0; 16])));
        let claimed = (0..slots).map(|_| AtomicBool::new(false)).collect();
        Ok(ScratchPool {
            inner: Arc::new(PoolInner {
                bytes,
                stride,
                memory: memory.into_boxed_slice(),
                claimed,
            }),
        })
    }

    /// The size of a slot, and the most a plugin can reserve.
    #[must_use]
    pub fn bytes(&self) -> usize {
        self.inner.bytes
    }

    /// How many threads can hold a slot at once.
    #[must_use]
    pub fn slots(&self) -> usize {
        self.inner.claimed.len()
    }

    /// Claims a free slot: a bounded scan of the slots, no allocation.
    pub(crate) fn claim(&self) -> Option<usize> {
        self.inner.claimed.iter().position(|slot| {
            slot.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
        })
    }

    pub(crate) fn release(&self, slot: usize) {
        self.inner.claimed[slot].store(false, Ordering::Release);
    }

    /// The memory of a slot claimed with [`claim`](Self::claim).
    pub(crate) fn slot_ptr(&self, slot: usize) -> *mut u8 {
        let first = slot * self.inner.stride;
        assert!(first < self.inner.memory.len(), "a slot of this pool");
        // SAFETY: `first` is inside `memory` (asserted); the pointer is derived from the whole slice, so it
        // is valid for the slot's `stride` chunks, and `UnsafeCell` makes writing through it sound.
        unsafe {
            self.inner
                .memory
                .as_ptr()
                .add(first)
                .cast::<u8>()
                .cast_mut()
        }
    }

    pub(crate) fn same(&self, other: &ScratchPool) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

/// The app's pool as one instance uses it: what the instance's plugin has reserved of a slot.
pub(crate) struct ScratchReservation {
    pool: ScratchPool,
    /// The bytes the plugin's last `scratch_memory.reserve` got; 0 for none.
    reserved: AtomicU32,
}

impl ScratchReservation {
    pub(crate) fn new(pool: ScratchPool) -> Self {
        Self {
            pool,
            reserved: AtomicU32::new(0),
        }
    }

    pub(crate) fn pool(&self) -> &ScratchPool {
        &self.pool
    }

    /// Reserves `bytes`, in place of what was reserved before; `false`, with nothing reserved, when
    /// they are none or past a slot's size.
    pub(crate) fn reserve(&self, bytes: u32) -> bool {
        let fits = bytes != 0 && bytes as usize <= self.pool.bytes();
        self.reserved
            .store(if fits { bytes } else { 0 }, Ordering::Release);
        fits
    }

    pub(crate) fn is_reserved(&self) -> bool {
        self.reserved.load(Ordering::Acquire) != 0
    }

    /// Ends the reservation (deactivating releases it).
    pub(crate) fn release(&self) {
        self.reserved.store(0, Ordering::Release);
    }
}

#[cfg(all(test, loom))]
mod tests {
    use loom::cell::UnsafeCell;
    use loom::sync::Arc;
    use loom::sync::atomic::AtomicUsize;
    use loom::thread;

    use super::*;

    /// One byte of slot memory per slot, in loom's cell.
    struct Memory(Vec<UnsafeCell<u8>>);

    // SAFETY: each byte is touched only by the holder of its slot's claim, which is what the model checks:
    // loom's cell reports an unordered access.
    unsafe impl Sync for Memory {}

    /// `callers` threads claim, use and release a pool of `slots` slots: no slot has two holders at
    /// once, a claim finds a slot when one is free, and what the last holder wrote under its claim
    /// is visible to the next claim of that slot (the release/acquire pair), which loom's cell
    /// reports as a data race if it is not.
    fn model(slots: usize, callers: usize) {
        loom::model(move || {
            let pool = ScratchPool::new(16, slots).unwrap();
            let memory = Arc::new(Memory((0..slots).map(|_| UnsafeCell::new(0)).collect()));
            let holders: Arc<Vec<AtomicUsize>> =
                Arc::new((0..slots).map(|_| AtomicUsize::new(0)).collect());
            let call =
                move |pool: ScratchPool, memory: Arc<Memory>, holders: Arc<Vec<AtomicUsize>>| {
                    move || {
                        let Some(slot) = pool.claim() else {
                            return false;
                        };
                        assert_eq!(
                            holders[slot].fetch_add(1, Ordering::SeqCst),
                            0,
                            "two holders of one slot"
                        );
                        memory.0[slot].with_mut(|byte| {
                            // SAFETY: the claim is exclusive; loom reports any unordered access.
                            unsafe { *byte += 1 };
                        });
                        holders[slot].fetch_sub(1, Ordering::SeqCst);
                        pool.release(slot);
                        true
                    }
                };
            let others: Vec<_> = (1..callers)
                .map(|_| {
                    thread::spawn(call(
                        pool.clone(),
                        Arc::clone(&memory),
                        Arc::clone(&holders),
                    ))
                })
                .collect();
            let mut served = usize::from(call(pool, memory, holders)());
            for other in others {
                served += usize::from(other.join().unwrap());
            }
            assert!(served >= 1, "a free slot is claimed by one of the callers");
            if callers <= slots {
                // A slot is free for every caller: the ones before it hold at most `callers - 1` of them.
                assert_eq!(served, callers, "a claim finds a slot when one is free");
            }
        });
    }

    #[test]
    fn loom_slot_claim_two_callers_two_slots() {
        model(2, 2);
    }

    #[test]
    fn loom_slot_claim() {
        model(1, 2);
    }

    #[test]
    fn loom_slot_claim_three_callers_two_slots() {
        model(2, 3);
    }
}
