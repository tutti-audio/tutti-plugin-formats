//! `IDataExchangeHandler` and `IDataExchangeReceiver` (`ivstdataexchange.h`): blocks of data the plugin's
//! audio processor sends to its edit controller without the main thread in between.
//!
//! The header makes the host the carrier: the processor *opens a queue* of fixed-size blocks, *locks* a block
//! in its `process` call, fills it, and *frees* it to send (or discard) it; the host later hands the sent
//! blocks to the controller's `IDataExchangeReceiver`. The binding is the host of that exchange. The app does
//! not read the blocks (they are the plugin's own, between its two halves). What the app does is:
//!
//! 1. **offer it**: [`HostExtensions::DATA_EXCHANGE`](crate::host::HostExtensions::DATA_EXCHANGE) (and,
//!    optionally, [`Host::with_data_exchange_limit`]). Without it the host context does not answer
//!    `queryInterface` for `IDataExchangeHandler`, which is the signal the SDK's own helper
//!    (`DataExchangeHandler`) takes to send its blocks as `IMessage`s instead (see below);
//! 2. **drive the delivery**: the binding starts no thread. When a plugin sent a block,
//!    [`Changed::DATA_BLOCKS`] is raised and the [`with_notify`](crate::host::Host::with_notify) wake runs: on
//!    the audio thread that sent the block, so the closure must not allocate, lock or wait, and once per drain
//!    of [`Plugin::take_notices`] however many blocks were sent. The app then calls [`Plugin::dispatch_data`]
//!    on the main thread, which hands the waiting blocks of every queue whose receiver asked for the main
//!    thread to that receiver, and, for a queue whose receiver asked for a background thread,
//!    [`Plugin::data_job`], whose [`DataJob`] the app runs on a thread of its choice.
//!
//! # Threads
//!
//! | Call | Thread | What the binding does |
//! |---|---|---|
//! | `openQueue`, `closeQueue` | main thread, plugin not active | anywhere else: `kResultFalse`, counted in [`Plugin::misthreaded`] (a thread) or [`Plugin::data_refused`] (an active plugin) |
//! | `lockBlock`, `freeBlock` | the thread that holds the plugin's audio-thread role | wait-free, no allocation, no lock (a sending `freeBlock` also runs the app's wake); from another thread: `kResultFalse`, counted in [`Plugin::misthreaded`] |
//! | `queueOpened`, `queueClosed` | main thread | called inside `openQueue` and `closeQueue` |
//! | `onDataExchangeBlocksReceived` | main thread, or the thread that runs a [`DataJob`] when `queueOpened` asked for it | under the queue's delivery lock |
//!
//! "Not active" is from the plugin's point of view: the plugin may open a queue anywhere before `setActive(true)`
//! answered (including inside it, as the SDK's helper does), and close it anywhere after `setActive(false)` was
//! called (including inside it).
//!
//! # Queues
//!
//! `openQueue(processor, blockSize, numBlocks, alignment, userContextID, &id)` is answered `kResultOk` with the
//! queue's id (never `InvalidDataExchangeQueueID`) when:
//!
//! - the call is on the main thread and the plugin is not active;
//! - the plugin's edit controller (the component itself in a single-component plugin) answers
//!   `IDataExchangeReceiver`; `processor` is not null and is otherwise not compared with anything (this host has
//!   one plugin per context, and any face of the plugin's processor object is as good as another);
//! - `blockSize` and `numBlocks` are at least 1, `numBlocks` is at most [`MAX_BLOCKS`], `alignment` is 0 (the
//!   platform default, [`DEFAULT_ALIGNMENT`]) or a power of two of at most [`MAX_ALIGNMENT`], and `id` is
//!   not null: otherwise the call is *malformed* (`kInvalidArgument`);
//! - the app's limit holds: the memory of the queue (each block padded to the alignment, times `numBlocks`)
//!   at most [`DataExchangeLimit::bytes`] and fewer than [`DataExchangeLimit::queues`] queues open: otherwise
//!   the call is *refused* (`kOutOfMemory`).
//!
//! Every block is allocated and zeroed when the queue opens, `alignment`-aligned, and never moves or grows. The
//! receiver's `queueOpened` is called before the call answers; its answer decides whether the blocks are
//! delivered on the main thread (the default) or a background thread.
//!
//! `lockBlock` answers `kResultOk` with a free block or `kOutOfMemory` when every block is locked or waiting
//! for its delivery (counted in [`Plugin::data_blocks_lost`]); `freeBlock(.., true)` queues the block for the
//! receiver, and `freeBlock(.., false)` discards it. A block id that is not locked (freed twice, never locked,
//! out of range) is *malformed* (`kResultFalse`); an unknown queue is `kInvalidArgument`. After a block is
//! delivered it is free again: the receiver's pointer is valid only inside the call.
//!
//! A queue's id is valid from `openQueue` to `closeQueue`: the first free id is given out, so a queue opened
//! after another closed may get the same id (as in the SDK's reference host), and a `closeQueue` of an id
//! the plugin has already closed closes whatever queue has it now.
//!
//! `closeQueue` calls `queueClosed`, then frees the queue: a block the plugin still holds locked is made
//! invalid, as the header says. A queue the plugin leaves open when the [`Plugin`] ends is closed by the
//! binding **without** calling `queueClosed` (the plugin's objects are being terminated).
//!
//! # Delivery and `deactivate`
//!
//! The header promises that "all blocks are sent before the plug-in is deactivated". [`Plugin::deactivate`]
//! therefore delivers every block that is still waiting, of every queue, on the calling thread, **before**
//! `setActive(false)` and with `onBackgroundThread` false even for a background queue (a job the app has not
//! run cannot be awaited without a thread; the plugin sees the blocks on the main thread then). A [`DataJob`]
//! made before the deactivation and run after it finds nothing: the blocks were delivered already.
//!
//! A job holds the [`Module`] (the library cannot unload under it) and the queues, and
//! no reference into the plugin: the receiver pointers are released on the main thread, when a queue closes or
//! the plugin ends, never by a job. A job that runs after its queue closed delivers nothing. A job may hold the
//! last reference to a queue, and then frees its blocks when it drops, on the thread that drops it: never
//! drop one on the audio thread.
//!
//! A receiver called on a background thread must not wait for the main thread: `closeQueue`, `deactivate`
//! and the end of the plugin wait for the delivery in flight, so a main thread that waits for the receiver
//! while the receiver waits for it deadlocks.
//!
//! # When the host does not offer it
//!
//! A plugin whose host context has no `IDataExchangeHandler` (the SDK's `DataExchangeHandler` helper checks
//! with `queryInterface`) falls back to `IMessage`: the processor makes `DataExchange` messages with a
//! `UserContextID` and a `Data` binary attribute, and sends them to its controller through `IConnectionPoint`
//! from a timer on the main thread, announced by `DataExchangeQueueOpened` and `DataExchangeQueueClosed`
//! messages. The binding carries those messages between the two halves like any other
//! ([`messaging`](crate::ext::messaging)): the app **does not see them**, no [`Changed::DATA_BLOCKS`] is
//! raised, [`Plugin::dispatch_data`] returns nothing and no counter moves. What the app must provide is
//! what the plugin's timer needs: on Linux, [`RunLoop`](crate::ext::run_loop::RunLoop) with
//! [`HostExtensions::RUN_LOOP`](crate::host::HostExtensions::RUN_LOOP). A message is made on the main thread
//! only (`createInstance` from another thread is refused and counted in [`Plugin::misthreaded`]), which is why
//! the SDK's helper sends from a timer.
//!
//! | Host | The plugin sends | The app sees |
//! |---|---|---|
//! | offers `DATA_EXCHANGE` | blocks through `lockBlock`/`freeBlock` | [`Changed::DATA_BLOCKS`], then [`Plugin::dispatch_data`] / [`Plugin::data_job`]; the counters; [`Plugin::data_queues`] |
//! | does not | `IMessage`s through its connection | nothing; the run loop's timers |
//!
//! # Counters
//!
//! All cumulative and never reset: [`Plugin::data_refused`] (a well-formed call the binding declined: an
//! active plugin, the limit, no receiver, or a `closeQueue` from inside its own queue's delivery),
//! [`Plugin::data_malformed`] (a call that broke the header: an unknown queue, a block freed twice, a size of
//! 0, a null out-parameter), [`Plugin::data_blocks_lost`] (a `lockBlock` that found no free block) and, for a
//! call from the wrong thread, [`Plugin::misthreaded`].
//!
//! # Examples
//!
//! ```no_run
//! use tutti_vst3::ext::data_exchange::DataExchangeLimit;
//! use tutti_vst3::host::{Changed, Host, HostExtensions};
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
//! // Offer the exchange, with room for 4 queues of 1 MiB each.
//! let host = Host::new(main, "my host")?
//!     .offer(HostExtensions::DATA_EXCHANGE)
//!     .with_data_exchange_limit(DataExchangeLimit::new(1 << 20, 4));
//! # let _ = host;
//! # Ok(()) }
//!
//! // On the main thread, when the wake says a plugin raised something:
//! fn on_wake(plugin: &mut Plugin<Inactive>) {
//!     if plugin.take_notices().changed.contains(Changed::DATA_BLOCKS) {
//!         let delivered = plugin.dispatch_data();
//!         println!("{} blocks in {} queues", delivered.blocks, delivered.queues);
//!         if let Some(job) = plugin.data_job() {
//!             // Any thread of the app's choice:
//!             std::thread::spawn(move || job.run());
//!         }
//!     }
//! }
//! # let _ = on_wake;
//! ```
//!
//! [`Changed::DATA_BLOCKS`]: crate::host::Changed::DATA_BLOCKS
//! [`Plugin`]: crate::plugin::Plugin
//! [`Plugin::deactivate`]: crate::plugin::Plugin::deactivate
//! [`Plugin::dispatch_data`]: crate::plugin::Plugin::dispatch_data
//! [`Plugin::data_job`]: crate::plugin::Plugin::data_job
//! [`Plugin::data_queues`]: crate::plugin::Plugin::data_queues
//! [`Plugin::data_refused`]: crate::plugin::Plugin::data_refused
//! [`Plugin::data_malformed`]: crate::plugin::Plugin::data_malformed
//! [`Plugin::data_blocks_lost`]: crate::plugin::Plugin::data_blocks_lost
//! [`Plugin::misthreaded`]: crate::plugin::Plugin::misthreaded
//! [`Plugin::take_notices`]: crate::plugin::Plugin::take_notices

use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::sync::Arc;

use crate::exchange::{Exchange, Queue};
use crate::host::Host;
use crate::module::Module;

/// The most blocks one queue may have: the bound of the audio thread's scan for a free block.
pub const MAX_BLOCKS: u32 = 1024;
/// The largest alignment of a queue's blocks the binding allocates.
pub const MAX_ALIGNMENT: u32 = 4096;
/// The most queues one plugin may have open, whatever [`DataExchangeLimit::queues`] says.
pub const MAX_QUEUES: usize = 1024;
/// The alignment of a queue's blocks when the plugin asks for 0, "the platform default alignment if any".
pub const DEFAULT_ALIGNMENT: u32 = 16;

/// What a plugin may open: set with [`Host::with_data_exchange_limit`].
///
/// # Examples
///
/// ```
/// use tutti_vst3::ext::data_exchange::DataExchangeLimit;
///
/// let limit = DataExchangeLimit::new(1 << 16, 2).with_queues(3);
/// assert_eq!((limit.bytes, limit.queues), (1 << 16, 3));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DataExchangeLimit {
    /// The most bytes one queue may hold, counted as the memory the queue takes: each block padded to the
    /// alignment, times the number of blocks. A queue over it is answered `kOutOfMemory`.
    pub bytes: usize,
    /// How many queues one plugin may have open at once. A value over [`MAX_QUEUES`] counts as
    /// [`MAX_QUEUES`]; 0 offers the exchange and refuses every queue (`kOutOfMemory`).
    pub queues: usize,
}

impl DataExchangeLimit {
    /// The default of [`bytes`](Self::bytes): 16 MiB.
    pub const DEFAULT_BYTES: usize = 16 << 20;
    /// The default of [`queues`](Self::queues): 16.
    pub const DEFAULT_QUEUES: usize = 16;

    /// A limit of `bytes` per queue and `queues` queues.
    #[must_use]
    pub const fn new(bytes: usize, queues: usize) -> Self {
        Self { bytes, queues }
    }

    /// Sets the bytes a queue may hold.
    #[must_use]
    pub const fn with_bytes(mut self, bytes: usize) -> Self {
        self.bytes = bytes;
        self
    }

    /// Sets how many queues may be open.
    #[must_use]
    pub const fn with_queues(mut self, queues: usize) -> Self {
        self.queues = queues;
        self
    }
}

impl Default for DataExchangeLimit {
    fn default() -> Self {
        Self::new(Self::DEFAULT_BYTES, Self::DEFAULT_QUEUES)
    }
}

impl Host {
    /// Sets what a plugin may open through the data exchange (the default is
    /// [`DataExchangeLimit::default`]). It has an effect only when
    /// [`HostExtensions::DATA_EXCHANGE`](crate::host::HostExtensions::DATA_EXCHANGE) is offered.
    #[must_use]
    pub fn with_data_exchange_limit(mut self, limit: DataExchangeLimit) -> Host {
        self.data_exchange_limit = limit;
        self
    }

    /// The data exchange's limit.
    #[must_use]
    pub fn data_exchange_limit(&self) -> DataExchangeLimit {
        self.data_exchange_limit
    }
}

/// The id of an open queue, as `openQueue` answered it. It is never `InvalidDataExchangeQueueID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DataQueueId(u32);

impl DataQueueId {
    pub(crate) fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The id the plugin knows the queue by.
    #[must_use]
    pub fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for DataQueueId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "queue {}", self.0)
    }
}

/// An open queue: what the plugin asked for and what waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataQueueInfo {
    /// The plugin's own identifier of the queue (`userContextID`).
    pub user_context: u32,
    /// The size of one block, in bytes.
    pub block_size: u32,
    /// How many blocks the queue has.
    pub blocks: u32,
    /// The alignment of each block, in bytes.
    pub alignment: u32,
    /// Whether the receiver asked for its blocks on a background thread: the app runs a [`DataJob`] for
    /// them ([`Plugin::data_job`](crate::plugin::Plugin::data_job)); the others are delivered by
    /// [`Plugin::dispatch_data`](crate::plugin::Plugin::dispatch_data).
    pub background: bool,
    /// How many blocks were sent and wait for their delivery.
    pub pending: usize,
}

/// The open queues of a plugin, by id: [`Plugin::data_queues`](crate::plugin::Plugin::data_queues).
pub struct DataQueues<'a> {
    exchange: &'a Exchange,
    next: u32,
}

impl fmt::Debug for DataQueues<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataQueues")
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl<'a> DataQueues<'a> {
    pub(crate) fn new(exchange: &'a Exchange) -> Self {
        Self { exchange, next: 0 }
    }
}

impl Iterator for DataQueues<'_> {
    type Item = (DataQueueId, DataQueueInfo);

    fn next(&mut self) -> Option<Self::Item> {
        let exchange = self.exchange;
        while self.next < exchange.slots() {
            let id = self.next;
            self.next += 1;
            if let Some(found) = exchange.info(id) {
                return Some(found);
            }
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.exchange.slots().saturating_sub(self.next) as usize;
        (0, Some(left))
    }
}

impl FusedIterator for DataQueues<'_> {}

/// What a delivery handed to the receivers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataDispatch {
    /// How many blocks were delivered.
    pub blocks: usize,
    /// How many queues had blocks to deliver.
    pub queues: usize,
}

impl DataDispatch {
    /// Whether nothing was delivered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks == 0
    }
}

/// The delivery of the blocks a background queue's receiver asked to get off the main thread: an inert value
/// the app runs ([`run`](Self::run)) on a thread of its choice.
/// [`Plugin::data_job`](crate::plugin::Plugin::data_job) makes it.
///
/// It is `Send`. It holds the library (it cannot unload under a job that has not run) and the queues it
/// delivers, and no reference into the plugin: a job that runs after its queue closed, after the plugin was
/// deactivated (which delivered what was waiting) or after the plugin ended delivers nothing. Running a job
/// while another delivery of the same queue runs waits for it: the receiver is never called twice at once.
pub struct DataJob {
    queues: Vec<Arc<Queue>>,
    _module: Module,
    _not_sync: PhantomData<*const ()>,
}

// SAFETY: the queues are `Send + Sync` (their receivers are called under the delivery lock, and the plugin
// said, in `queueOpened`, that it accepts the calls on a background thread), and `Module` is `Send`. The
// marker only keeps the job `!Sync`: running is by value, so nothing is shared.
unsafe impl Send for DataJob {}

impl fmt::Debug for DataJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataJob")
            .field("queues", &self.queues.len())
            .finish_non_exhaustive()
    }
}

impl DataJob {
    pub(crate) fn new(queues: Vec<Arc<Queue>>, module: Module) -> Self {
        Self {
            queues,
            _module: module,
            _not_sync: PhantomData,
        }
    }

    /// Hands the waiting blocks of the job's queues to their receivers, with `onBackgroundThread` true, on
    /// the calling thread: blocks it for the length of the plugin's calls.
    pub fn run(self) -> DataDispatch {
        let mut report = DataDispatch::default();
        for queue in &self.queues {
            let delivered = queue.deliver(true);
            if delivered > 0 {
                report.blocks += delivered;
                report.queues += 1;
            }
        }
        report
    }
}
