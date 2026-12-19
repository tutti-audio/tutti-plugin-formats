//! `scratch-memory.h` (draft, `clap.scratch-memory/1`): memory the host lends a plugin for the length of one
//! call, shared across plugins.
//!
//! CLAP's point is one buffer shared across instances, so the memory is a [`ScratchPool`] the app makes and
//! gives to [`Host::scratch`](crate::host::Host::scratch); every plugin made with that host shares it.
//!
//! - `reserve` (`[main-thread & being-activated]`, so inside `activate`, or a background activation's
//!   [`ActivateJob::run`](crate::ext::background_activation::ActivateJob::run)) answers true for a request
//!   within the pool's size and false above it; the last call invalidates the ones before, a refused one
//!   included, and deactivating releases the request. The `max_concurrency_hint` is not used: the pool's slot
//!   count is the app's.
//! - `access` (`[audio-thread]`) gives the calling thread a slot for the length of the plugin's call (one
//!   `process`, or one thread-pool task): a slot is claimed with an atomic and released when the call
//!   returns, with no allocation and no lock. A thread past the slot count, one outside such a call, and a
//!   plugin that reserved nothing get null, which CLAP allows (scratch-memory.h).
//!
//! The memory is zeroed once when the pool is made; whatever a call leaves in it, the next may find.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{Error, ErrorKind, Operation};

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

/// The scratch memory a [`Host`](crate::host::Host) lends its plugins: a fixed number of slots of a fixed
/// size, never reallocated, so no pointer a plugin holds for a call dangles. Cloning shares the pool.
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::scratch_memory::ScratchPool;
///
/// let pool = ScratchPool::new(64 * 1024, 4)?;
/// assert_eq!((pool.bytes(), pool.slots()), (64 * 1024, 4));
/// assert!(ScratchPool::new(0, 4).is_err());
/// # Ok::<(), tutti_clap::Error>(())
/// ```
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
    /// A pool of `slots` slots of `bytes` bytes each; `bytes` is also the most `reserve` answers true for.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `bytes` is 0 or above `u32::MAX` (CLAP's `reserve` takes a `u32`),
    /// `slots` is 0, or the memory cannot be allocated.
    pub fn new(bytes: usize, slots: usize) -> Result<ScratchPool, Error> {
        let invalid = |reason| Error::new(Operation::ScratchPool, ErrorKind::InvalidInput, reason);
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
                Operation::ScratchPool,
                ErrorKind::InvalidInput,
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
