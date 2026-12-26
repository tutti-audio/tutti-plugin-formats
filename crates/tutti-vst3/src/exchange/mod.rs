//! Private: the host side of `IDataExchangeHandler`, and the delivery of what the plugin sent to its
//! `IDataExchangeReceiver`.
//!
//! One [`Exchange`] belongs to one plugin instance: the host context answers the plugin's four calls through
//! it. What is where:
//!
//! - **the audio thread** (`lockBlock`, `freeBlock`): [`Table::get`] finds the queue by id, [`Flow`] locks or
//!   releases a block. Nothing allocates, frees, locks or waits, and the caller must hold the instance's
//!   audio-thread role (its thread id is the role holder's);
//! - **the main thread** (`openQueue`, `closeQueue`, the delivery of `dispatch_data`, `deactivate`): queues
//!   are installed in and removed from the table; the receiver is called under the queue's delivery lock.
//! - **a background thread** (a [`DataJob`](crate::DataJob)): the delivery of a queue
//!   whose receiver asked for it, under the same lock.
//!
//! A queue is open from `openQueue` to `closeQueue`. The plugin may open and close only while it is not
//! active: [`Exchange::set_active`] is set after `setActive(true)` answered and cleared before
//! `setActive(false)` is called, so a plugin that opens inside its own `setActive(true)` (as the SDK's
//! helper does) or closes inside `setActive(false)` is let through.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_units::Losses;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    DataExchangeBlock, IAudioProcessor, IDataExchangeReceiver, IDataExchangeReceiverTrait,
};
use tutti_vst3_sys::Steinberg::{
    TBool, kInvalidArgument, kOutOfMemory, kResultFalse, kResultOk, tresult,
};

use crate::ext::data_exchange::{
    DEFAULT_ALIGNMENT, DataDispatch, DataExchangeLimit, DataQueueId, DataQueueInfo, MAX_ALIGNMENT,
    MAX_BLOCKS, MAX_QUEUES,
};
use crate::host::Changed;
use crate::host_state::{HostState, Word};
use crate::main_cell::MainCell;

mod flow;
mod table;

use flow::Flow;
use table::Table;

/// The plugin's `IDataExchangeReceiver`.
///
/// It is called under a queue's delivery lock, from the main thread or (when the plugin's `queueOpened` asked
/// for it) from the thread that runs a job, and released on the main thread only: when the queue closes, or the
/// plugin ends.
struct Receiver(ComPtr<IDataExchangeReceiver>);

// SAFETY: the plugin's receiver may be called from the thread of a background queue (that is what its
// `queueOpened` answered), only ever under the delivery lock, so one call at a time; it is released only on
// the main thread, through `Queue::close`, which takes it out of the lock first.
unsafe impl Send for Receiver {}
// SAFETY: as above: every use is under the delivery lock.
unsafe impl Sync for Receiver {}

/// The aligned memory of a queue's blocks: `blocks` blocks of `stride` bytes each, zeroed.
struct Memory {
    base: NonNull<u8>,
    layout: Layout,
    stride: usize,
    blocks: u32,
}

// SAFETY: the bytes are read by the host only while a block is ready (the audio thread does not touch it
// then) and written by the plugin only while it is locked; `Flow`'s orderings carry the hand-over.
unsafe impl Send for Memory {}
// SAFETY: as above.
unsafe impl Sync for Memory {}

impl Memory {
    /// `None` when the size does not fit or the allocator has none.
    fn new(block_size: u32, blocks: u32, alignment: u32) -> Option<Self> {
        let (stride, total) = Self::sizes(block_size, blocks, alignment)?;
        let layout = Layout::from_size_align(total, alignment as usize).ok()?;
        // SAFETY: the size is not 0 (the block size and the count are validated to be at least 1).
        let base = NonNull::new(unsafe { alloc_zeroed(layout) })?;
        Some(Self {
            base,
            layout,
            stride,
            blocks,
        })
    }

    /// The distance between two blocks and the bytes of all of them: what the allocation holds, padding
    /// to the alignment included. `None` when it does not fit.
    fn sizes(block_size: u32, blocks: u32, alignment: u32) -> Option<(usize, usize)> {
        let stride = (block_size as usize).checked_next_multiple_of(alignment as usize)?;
        Some((stride, stride.checked_mul(blocks as usize)?))
    }

    /// The first byte of block `id`; a pointer past the memory for an id the queue does not have (never
    /// dereferenced by the binding).
    fn block(&self, id: u32) -> *mut u8 {
        debug_assert!(id < self.blocks);
        self.base
            .as_ptr()
            .wrapping_add((id as usize).wrapping_mul(self.stride))
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        // SAFETY: `base` was allocated with `layout` in `new` and is freed once, here.
        unsafe { dealloc(self.base.as_ptr(), self.layout) };
    }
}

/// What a queue's delivery lock guards.
struct Delivery {
    /// The plugin's receiver; `None` once the queue is closed.
    receiver: Option<Receiver>,
    closed: bool,
    /// The ids of the batch being delivered, and the blocks the receiver is given: both reserved to the
    /// queue's block count, so a delivery pushes within capacity.
    ids: Vec<u32>,
    blocks: Vec<DataExchangeBlock>,
}

// SAFETY: the raw pointers in `blocks` point into the queue's `Memory`, which the `Queue` owns; the vector
// is touched only under the lock.
unsafe impl Send for Delivery {}

/// One open queue: its blocks, and the way they reach the receiver.
pub(crate) struct Queue {
    user_context: u32,
    block_size: u32,
    alignment: u32,
    background: bool,
    flow: Flow,
    memory: Memory,
    delivery: Mutex<Delivery>,
    /// A main-thread delivery of this queue is running (the receiver is on the stack).
    in_main_delivery: AtomicBool,
}

/// Clears a queue's main-delivery flag when the delivery ends.
struct MainDelivery<'a>(&'a AtomicBool);

impl Drop for MainDelivery<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Queue {
    /// Whether this queue's blocks go to the receiver on a background thread.
    pub(crate) fn is_background(&self) -> bool {
        self.background
    }

    /// How many blocks were sent and wait for a delivery.
    pub(crate) fn pending(&self) -> usize {
        self.flow.pending()
    }

    /// Hands the blocks sent so far to the receiver in one call, oldest first, and makes them free again
    /// afterwards: how many. Nothing is delivered after the queue is closed. The receiver runs under the
    /// delivery lock, so a close waits for it.
    pub(crate) fn deliver(&self, on_background_thread: bool) -> usize {
        let mut guard = self.delivery.lock();
        let Delivery {
            receiver,
            closed,
            ids,
            blocks,
        } = &mut *guard;
        if *closed {
            return 0;
        }
        let Some(receiver) = receiver.as_ref() else {
            return 0;
        };
        ids.clear();
        blocks.clear();
        self.flow.take_ready(|id| {
            ids.push(id);
            blocks.push(DataExchangeBlock {
                data: self.memory.block(id).cast(),
                size: self.block_size,
                blockID: id,
            });
        });
        if ids.is_empty() {
            return 0;
        }
        let _in_delivery = (!on_background_thread).then(|| {
            self.in_main_delivery.store(true, Ordering::Release);
            MainDelivery(&self.in_main_delivery)
        });
        // SAFETY: the receiver is the plugin's, called with the blocks' memory, valid for the call: `blocks`
        // is the queue's own, the memory is owned by the queue, and no block is given back before the call
        // returns. The count is at most the queue's block count.
        unsafe {
            receiver.0.onDataExchangeBlocksReceived(
                self.user_context,
                ids.len() as u32,
                blocks.as_mut_ptr(),
                TBool::from(on_background_thread),
            );
        }
        for &id in ids.iter() {
            self.flow.give_back(id);
        }
        ids.len()
    }

    /// Closes the queue: nothing is delivered from here on, and the receiver comes back to the caller to be
    /// told and released on the main thread. Waits for a delivery in flight.
    fn close(&self) -> Option<Receiver> {
        let mut guard = self.delivery.lock();
        guard.closed = true;
        guard.receiver.take()
    }

    fn info(&self) -> DataQueueInfo {
        DataQueueInfo {
            user_context: self.user_context,
            block_size: self.block_size,
            blocks: self.flow.blocks(),
            alignment: self.alignment,
            background: self.background,
            pending: self.flow.pending(),
        }
    }
}

/// One plugin instance's data-exchange host: the table of its open queues and the rules of its four calls.
pub(crate) struct Exchange {
    host_state: Arc<HostState>,
    limit: DataExchangeLimit,
    table: Table<Arc<Queue>>,
    /// The plugin is activated: it may not open or close a queue.
    active: AtomicBool,
    /// Whether the app offered the exchange: the context answers `IDataExchangeHandler`.
    offered: bool,
    /// The plugin's receiver (its controller's), known once the controller is.
    target: MainCell<Option<Receiver>>,
}

impl Exchange {
    /// An exchange with room for `limit.queues` queues, or none (`None`: the app did not offer it).
    pub(crate) fn new(
        host_state: Arc<HostState>,
        main: MainThreadId,
        offered: Option<DataExchangeLimit>,
    ) -> Self {
        let limit = offered.unwrap_or_default();
        let slots = if offered.is_some() {
            limit.queues.min(MAX_QUEUES)
        } else {
            0
        };
        Self {
            host_state,
            limit,
            table: Table::new(slots),
            offered: offered.is_some(),
            active: AtomicBool::new(false),
            target: MainCell::new(main, None),
        }
    }

    /// Whether the app offered the exchange.
    pub(crate) fn is_offered(&self) -> bool {
        self.offered
    }

    /// Records the plugin's receiver, once the controller is known: `openQueue` is answered from here on.
    pub(crate) fn arm(&self, receiver: ComPtr<IDataExchangeReceiver>) {
        let target = Receiver(receiver);
        let _ = self
            .target
            .with(&self.host_state, |slot| *slot = Some(target));
    }

    /// Sets whether the plugin is activated.
    pub(crate) fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::SeqCst);
    }

    fn malformed(&self, answer: tresult) -> tresult {
        self.host_state.data_exchange.malformed.add(1);
        answer
    }

    fn refused(&self, answer: tresult) -> tresult {
        self.host_state.data_exchange.refused.add(1);
        answer
    }

    /// `openQueue`.
    ///
    /// # Safety
    ///
    /// `out_id` is null or writable.
    pub(crate) unsafe fn open(
        &self,
        processor: *mut IAudioProcessor,
        block_size: u32,
        blocks: u32,
        alignment: u32,
        user_context: u32,
        out_id: *mut u32,
    ) -> tresult {
        if !self.host_state.threads.is_main_context() {
            self.host_state.refuse_thread();
            return kResultFalse;
        }
        if out_id.is_null() {
            return self.malformed(kInvalidArgument);
        }
        if self.active.load(Ordering::SeqCst) {
            return self.refused(kResultFalse);
        }
        let Some(Some(receiver)) = self.target.with(&self.host_state, |target| {
            target.as_ref().map(|t| Receiver(t.0.clone()))
        }) else {
            return self.refused(kInvalidArgument);
        };
        // The processor is the plugin's way of saying who asks: this host has one plugin per context, so
        // the pointer is not compared with anything (a face other than the one `queryInterface` gave out is
        // as good); a null one is the one mistake the header lets the host see.
        if processor.is_null()
            || block_size == 0
            || blocks == 0
            || blocks > MAX_BLOCKS
            || alignment > MAX_ALIGNMENT
            || (alignment != 0 && !alignment.is_power_of_two())
        {
            return self.malformed(kInvalidArgument);
        }
        let alignment = if alignment == 0 {
            DEFAULT_ALIGNMENT
        } else {
            alignment
        };
        let open = (0..self.table.len() as u32)
            .filter(|&id| self.table.is_open(id))
            .count();
        // The limit is on what is allocated: blocks of a stride, padded to the alignment.
        let fits = Memory::sizes(block_size, blocks, alignment)
            .is_some_and(|(_, total)| total <= self.limit.bytes);
        if !fits || open >= self.table.len() {
            return self.refused(kOutOfMemory);
        }
        let Some(memory) = Memory::new(block_size, blocks, alignment) else {
            return self.refused(kOutOfMemory);
        };
        let mut background: TBool = 0;
        // SAFETY: the plugin's receiver, called on the main thread (checked above) with no binding state
        // borrowed; `background` is a writable `TBool`.
        unsafe {
            receiver
                .0
                .queueOpened(user_context, block_size, &raw mut background);
        }
        let queue = Queue {
            user_context,
            block_size,
            alignment,
            background: background != 0,
            flow: Flow::new(blocks),
            memory,
            delivery: Mutex::new_initialized(Delivery {
                receiver: Some(receiver),
                closed: false,
                ids: Vec::with_capacity(blocks as usize),
                blocks: Vec::with_capacity(blocks as usize),
            }),
            in_main_delivery: AtomicBool::new(false),
        };
        match self.table.install(Arc::new(queue)) {
            Ok(id) => {
                // SAFETY: `out_id` is non-null (checked) and the plugin's to write.
                unsafe { out_id.write(id) };
                kResultOk
            }
            Err(queue) => {
                // The table filled between the count and here (nothing else opens: this is the main
                // thread): tell the receiver the queue it was told about is gone.
                if let Some(receiver) = queue.close() {
                    // SAFETY: the plugin's receiver, on the main thread.
                    unsafe { receiver.0.queueClosed(user_context) };
                }
                self.refused(kOutOfMemory)
            }
        }
    }

    /// `closeQueue`.
    pub(crate) fn close(&self, queue_id: u32) -> tresult {
        if !self.host_state.threads.is_main_context() {
            self.host_state.refuse_thread();
            return kResultFalse;
        }
        if self.active.load(Ordering::SeqCst) {
            return self.refused(kResultFalse);
        }
        let in_delivery = self
            .table
            .get(queue_id)
            .map(|held| held.in_main_delivery.load(Ordering::Acquire));
        match in_delivery {
            None => return self.malformed(kResultFalse),
            Some(true) => {
                // The receiver of this queue is on the stack: closing under it would wait for itself.
                return self.refused(kResultFalse);
            }
            Some(false) => {}
        }
        let Some(queue) = self.table.remove(queue_id) else {
            return self.malformed(kResultFalse);
        };
        if let Some(receiver) = queue.close() {
            // SAFETY: the plugin's receiver, on the main thread, under no lock; released here, on the main
            // thread.
            unsafe { receiver.0.queueClosed(queue.user_context) };
        }
        kResultOk
    }

    /// `lockBlock`: the audio thread's call.
    ///
    /// # Safety
    ///
    /// `block` is null or writable.
    pub(crate) unsafe fn lock(&self, queue_id: u32, block: *mut DataExchangeBlock) -> tresult {
        if !self.host_state.threads.is_audio_thread() {
            self.host_state.refuse_thread();
            return kResultFalse;
        }
        if block.is_null() {
            return self.malformed(kInvalidArgument);
        }
        let Some(queue) = self.table.get(queue_id) else {
            return self.malformed(kInvalidArgument);
        };
        let Some(id) = queue.flow.lock() else {
            self.host_state.data_exchange.full.add(Losses::lost(1));
            return kOutOfMemory;
        };
        // SAFETY: `block` is non-null (checked) and the plugin's to write.
        unsafe {
            block.write(DataExchangeBlock {
                data: queue.memory.block(id).cast(),
                size: queue.block_size,
                blockID: id,
            });
        }
        kResultOk
    }

    /// `freeBlock`: the audio thread's call.
    pub(crate) fn free(&self, queue_id: u32, block_id: u32, send: bool) -> tresult {
        if !self.host_state.threads.is_audio_thread() {
            self.host_state.refuse_thread();
            return kResultFalse;
        }
        let released = {
            let Some(queue) = self.table.get(queue_id) else {
                return self.malformed(kInvalidArgument);
            };
            queue.flow.release(block_id, send)
            // The guard drops here: the app's wake below runs with no reader inside the table.
        };
        if released.is_err() {
            return self.malformed(kResultFalse);
        }
        if send
            && self
                .host_state
                .notices
                .raise_bits(Word::Changed, Changed::DATA_BLOCKS.bits())
        {
            self.host_state.notify();
        }
        kResultOk
    }

    /// The queues now open, as handles. Main thread.
    fn open_queues(&self) -> impl Iterator<Item = (u32, Arc<Queue>)> + '_ {
        (0..self.table.len() as u32)
            .filter_map(|id| self.table.get(id).map(|held| (id, Arc::clone(&*held))))
    }

    /// Delivers the pending blocks of every queue whose receiver is on the main thread: the blocks and the
    /// queues that had any.
    pub(crate) fn dispatch(&self) -> DataDispatch {
        self.deliver_where(|queue| !queue.is_background())
    }

    /// Delivers the pending blocks of every queue, whatever thread its receiver asked for, on this thread:
    /// what `deactivate` owes the plugin.
    pub(crate) fn flush(&self) -> DataDispatch {
        self.deliver_where(|_| true)
    }

    fn deliver_where(&self, wanted: impl Fn(&Queue) -> bool) -> DataDispatch {
        let mut report = DataDispatch::default();
        for (_, queue) in self.open_queues() {
            if !wanted(&queue) {
                continue;
            }
            let delivered = queue.deliver(false);
            if delivered > 0 {
                report.blocks += delivered;
                report.queues += 1;
            }
        }
        report
    }

    /// The queues whose receiver is on a background thread and which have blocks waiting.
    pub(crate) fn background_pending(&self) -> Vec<Arc<Queue>> {
        self.open_queues()
            .map(|(_, queue)| queue)
            .filter(|queue| queue.is_background() && queue.pending() > 0)
            .collect()
    }

    /// The open queues' descriptions.
    pub(crate) fn info(&self, id: u32) -> Option<(DataQueueId, DataQueueInfo)> {
        self.table
            .get(id)
            .map(|held| (DataQueueId::from_raw(id), held.info()))
    }

    /// How many queue slots there are.
    pub(crate) fn slots(&self) -> u32 {
        self.table.len() as u32
    }

    /// Ends the exchange with the plugin: every queue left open is closed without a word to the receiver (the
    /// plugin forgot to, and its objects are about to be terminated), the receivers are released, and what
    /// is in flight on a background thread is waited for. The marker is the proof of the main thread.
    pub(crate) fn end(&self, main: MainThreadMarker) {
        self.set_active(false);
        for id in 0..self.table.len() as u32 {
            if let Some(queue) = self.table.remove(id) {
                drop(queue.close());
            }
        }
        drop(self.target.take(main));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_memory_of_a_queue_is_aligned_and_each_block_is_a_stride_apart() {
        let memory = Memory::new(100, 3, 64).unwrap();
        assert_eq!(memory.stride, 128);
        for id in 0..3 {
            assert_eq!(memory.block(id) as usize % 64, 0, "block {id}");
        }
        assert_eq!(memory.block(2) as usize - memory.block(0) as usize, 256);
        // SAFETY: the block is inside the allocation, zeroed.
        assert_eq!(unsafe { memory.block(2).read() }, 0);
    }

    #[test]
    fn a_memory_that_does_not_fit_is_none() {
        assert!(Memory::new(u32::MAX, u32::MAX, 4096).is_none());
    }
}
