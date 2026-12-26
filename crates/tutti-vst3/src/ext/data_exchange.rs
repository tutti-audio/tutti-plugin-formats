use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use tutti_units::Unit;

use crate::exchange::{Exchange, Queue};
use crate::host::Host;
use crate::module::Module;

/// The most blocks one queue may have: 1024.
///
/// It bounds the search for a free block on the audio thread.
pub const MAX_BLOCKS: u32 = 1024;
/// The largest alignment of a queue's blocks that the binding allocates: 4096 bytes.
pub const MAX_ALIGNMENT: u32 = 4096;
/// The most queues one plugin may have open, whatever [`DataExchangeLimit::queues`] says: 1024.
pub const MAX_QUEUES: usize = 1024;
/// The alignment of a queue's blocks when the plugin asks for 0 ("the platform default alignment if
/// any"): 16 bytes.
pub const DEFAULT_ALIGNMENT: u32 = 16;

/// How much memory a plugin may take for the data it sends from its audio half to its window.
///
/// A plugin draws meters and spectra from blocks of data that its audio half sends. This limits
/// them. Set it with [`Host::with_data_exchange_limit`](crate::Host::with_data_exchange_limit).
///
/// # Examples
///
/// ```
/// use tutti_vst3::DataExchangeLimit;
///
/// // 64 KiB for each queue, at most 3 queues.
/// let limit = DataExchangeLimit::new(1 << 16, 2).with_queues(3);
/// assert_eq!((limit.bytes, limit.queues), (1 << 16, 3));
/// assert_eq!(DataExchangeLimit::default().queues, DataExchangeLimit::DEFAULT_QUEUES);
/// ```
///
/// # The data exchange
///
/// A plugin's audio processor can send blocks of data to its edit controller without the main
/// thread in between (`IDataExchangeHandler` and `IDataExchangeReceiver`, `ivstdataexchange.h`).
/// The processor opens a queue of blocks of one size, locks a block in `process`, fills it and
/// frees it to send it. The host later hands the sent blocks to the controller.
///
/// The app never reads the blocks. It does two things:
///
/// 1. **Offer it**: [`HostExtensions::DATA_EXCHANGE`](crate::HostExtensions::DATA_EXCHANGE).
/// 2. **Drive the delivery**: the binding starts no thread.
///
/// When a plugin has sent a block, [`Changed::DATA_BLOCKS`](crate::Changed::DATA_BLOCKS) is raised
/// and the [`with_notify`](crate::Host::with_notify) closure runs. It runs on the audio thread that
/// sent the block, so it must not allocate, lock or wait. It runs once until your next
/// [`Plugin::take_notices`](crate::Plugin::take_notices), however many blocks were sent.
///
/// Then call [`Plugin::dispatch_data`](crate::Plugin::dispatch_data) on the main thread. For the
/// queues that asked for a background thread, run the [`DataJob`] of
/// [`Plugin::data_job`](crate::Plugin::data_job) on a thread of your choice:
///
/// ```no_run
/// use tutti_vst3::{Changed, DataExchangeLimit, Host, HostExtensions, Inactive, Plugin};
///
/// # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
/// // Offer the exchange, with room for 4 queues of 1 MiB each.
/// let host = Host::new(main, "my host")?
///     .with_extensions(HostExtensions::DATA_EXCHANGE)
///     .with_data_exchange_limit(DataExchangeLimit::new(1 << 20, 4));
/// # let _ = host;
/// # Ok(()) }
///
/// // On the main thread, when the wake says a plugin raised something:
/// fn on_wake(plugin: &mut Plugin<Inactive>) {
///     if plugin.take_notices().changed.contains(Changed::DATA_BLOCKS) {
///         let delivered = plugin.dispatch_data();
///         println!("{} blocks in {} queues", delivered.blocks, delivered.queues);
///         if let Some(job) = plugin.data_job() {
///             std::thread::spawn(move || job.run());
///         }
///     }
/// }
/// # let _ = on_wake;
/// ```
///
/// # Threads
///
/// | Call | Thread | What the binding does |
/// |---|---|---|
/// | `openQueue`, `closeQueue` | main thread, plugin not active | anywhere else: `kResultFalse`, counted in `wrong_thread_calls` (a thread) or `data_requests_lost` (an active plugin) |
/// | `lockBlock`, `freeBlock` | the thread with the plugin's audio-thread role | wait-free, no allocation, no lock (a sending `freeBlock` also runs your wake); from another thread: `kResultFalse`, counted in `wrong_thread_calls` |
/// | `queueOpened`, `queueClosed` | main thread | called inside `openQueue` and `closeQueue` |
/// | `onDataExchangeBlocksReceived` | main thread, or the thread that runs a [`DataJob`] when `queueOpened` asked for it | under the queue's delivery lock |
///
/// "Not active" is from the plugin's point of view. It may open a queue anywhere before
/// `setActive(true)` answered (inside it too, as the SDK's helper does), and close it anywhere
/// after `setActive(false)` was called (inside it too).
///
/// # Queues
///
/// `openQueue(processor, blockSize, numBlocks, alignment, userContextID, &id)` is answered
/// `kResultOk` with the queue's id (never `InvalidDataExchangeQueueID`) when:
///
/// - the call is on the main thread and the plugin is not active;
/// - the edit controller (the component itself in a single-component plugin) answers
///   `IDataExchangeReceiver`;
/// - `processor` is not null. It is not compared with anything else: this host has one plugin a
///   context, and any face of the processor object is as good as another;
/// - `blockSize` and `numBlocks` are at least 1, `numBlocks` is at most [`MAX_BLOCKS`], `alignment`
///   is 0 (the platform default, [`DEFAULT_ALIGNMENT`]) or a power of two of at most
///   [`MAX_ALIGNMENT`], and `id` is not null. Otherwise the call is *malformed*
///   (`kInvalidArgument`);
/// - your limit allows it: the queue's memory at most [`bytes`](Self::bytes), and fewer than
///   [`queues`](Self::queues) queues open. Otherwise the call is *refused* (`kOutOfMemory`).
///
/// Every block is allocated and zeroed when the queue opens, aligned, and never moves or grows. The
/// receiver's `queueOpened` is called before the call answers; its answer says whether the blocks
/// are delivered on the main thread (the default) or a background one.
///
/// `lockBlock` answers `kResultOk` with a free block, or `kOutOfMemory` when every block is locked
/// or waiting for delivery. `freeBlock(.., true)` queues the block for the receiver, and
/// `freeBlock(.., false)` discards it.
///
/// A block id that is not locked (freed twice, never locked, out of range) is *malformed*
/// (`kResultFalse`), and an unknown queue is `kInvalidArgument`. After delivery a block is free
/// again, so the receiver's pointer is valid only inside the call.
///
/// A queue's id is valid from `openQueue` to `closeQueue`. The first free id is given out, so a new
/// queue may get a closed one's id (as in the SDK's reference host). A second `closeQueue` of an id
/// closes whatever queue has it now.
///
/// `closeQueue` calls `queueClosed`, then frees the queue; a block the plugin still has locked is
/// made invalid, as the header says. A queue the plugin leaves open when the plugin ends is closed
/// **without** `queueClosed`, since the plugin's objects are being terminated.
///
/// # Delivery and `deactivate`
///
/// The header promises that "all blocks are sent before the plug-in is deactivated".
/// [`Plugin::deactivate`](crate::Plugin::deactivate) therefore delivers every waiting block, of
/// every queue, on the calling thread, **before** `setActive(false)`. It does so with
/// `onBackgroundThread` false even for a background queue: a job you have not run cannot be waited
/// for without a thread. A [`DataJob`] made before and run after finds nothing.
///
/// # A plugin that is not offered it
///
/// Without the flag, the host context does not answer `queryInterface` for `IDataExchangeHandler`.
/// The SDK's own helper (`DataExchangeHandler`) then sends its blocks as `IMessage`s: the processor
/// makes `DataExchange` messages with a `UserContextID` and a `Data` binary attribute, and sends
/// them to its controller from a timer on the main thread, announced by `DataExchangeQueueOpened`
/// and `DataExchangeQueueClosed` messages.
///
/// The binding passes those between the two halves like any other message. You **do not see them**:
/// no `DATA_BLOCKS` is raised, `dispatch_data` returns nothing and no counter moves. What you must
/// give is what the plugin's timer needs: on Linux, [`Plugin::run_loop`](crate::Plugin) with
/// [`HostExtensions::RUN_LOOP`](crate::HostExtensions::RUN_LOOP). A message is made on the main
/// thread only, which is why the helper sends from a timer.
///
/// | Host | The plugin sends | The app sees |
/// |---|---|---|
/// | offers `DATA_EXCHANGE` | blocks through `lockBlock`/`freeBlock` | `DATA_BLOCKS`, then `dispatch_data` / `data_job`; the counters; `data_queues` |
/// | does not | `IMessage`s through its connection | nothing; the run loop's timers |
///
/// # Counters
///
/// All are cumulative and never reset, in [`Counts`](crate::Counts):
///
/// - [`data_requests_lost`](crate::Counts::data_requests_lost): a well-formed call the binding
///   declined (an active plugin, the limit, no receiver, or a `closeQueue` from inside its own
///   queue's delivery);
/// - [`malformed_data_calls`](crate::Counts::malformed_data_calls): a call that broke the header
///   (an unknown queue, a block freed twice, a size of 0, a null out-parameter);
/// - [`data_blocks_lost`](crate::Counts::data_blocks_lost): a `lockBlock` that found no free block;
/// - [`wrong_thread_calls`](crate::Counts::wrong_thread_calls): a call from the wrong thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct DataExchangeLimit {
    /// The most bytes one queue may hold, counted as the memory the queue takes: each block padded
    /// to the alignment, times the number of blocks. A queue over it is answered `kOutOfMemory`.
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

    /// Creates a limit of `bytes` for each queue and `queues` queues.
    ///
    /// See [`DataExchangeLimit`] for an example.
    #[must_use]
    pub const fn new(bytes: usize, queues: usize) -> Self {
        Self { bytes, queues }
    }

    /// Sets the most bytes one queue may take.
    ///
    /// See [`DataExchangeLimit`] for an example.
    #[must_use]
    pub const fn with_bytes(mut self, bytes: usize) -> Self {
        self.bytes = bytes;
        self
    }

    /// Sets how many queues may be open.
    ///
    /// See [`DataExchangeLimit`] for an example.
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
    /// Sets what a plugin may open through the data exchange.
    ///
    /// The default is [`DataExchangeLimit::default`]. It has an effect only when
    /// [`HostExtensions::DATA_EXCHANGE`](crate::HostExtensions::DATA_EXCHANGE) is offered.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{DataExchangeLimit, Host, HostExtensions};
    /// use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// let host = Host::new(main, "my host")?
    ///     .with_extensions(HostExtensions::DATA_EXCHANGE)
    ///     .with_data_exchange_limit(DataExchangeLimit::default().with_bytes(1 << 20));
    /// assert_eq!(host.data_exchange_limit().bytes, 1 << 20);
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn with_data_exchange_limit(mut self, limit: DataExchangeLimit) -> Host {
        self.data_exchange_limit = limit;
        self
    }

    /// Returns the data exchange's limit.
    #[must_use]
    pub fn data_exchange_limit(&self) -> DataExchangeLimit {
        self.data_exchange_limit
    }
}

/// The number that says which queue is which, as `openQueue` answered it.
///
/// It is never `InvalidDataExchangeQueueID`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Unit)]
#[unit(range(min = 0, max = 4294967294))]
#[unit(Serde(feature = "serde"))]
pub struct DataQueueId(u32);

impl DataQueueId {
    pub(crate) fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

impl fmt::Display for DataQueueId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "queue {}", self.0)
    }
}

/// What a plugin asked for when it opened a queue, and how many blocks wait.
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
    /// Whether the receiver asked for its blocks on a background thread: the app runs a [`DataJob`]
    /// for them ([`Plugin::data_job`](crate::Plugin::data_job)); the others are delivered by
    /// [`Plugin::dispatch_data`](crate::Plugin::dispatch_data).
    pub background: bool,
    /// How many blocks were sent and wait for their delivery.
    pub pending: usize,
}

/// An iterator over the open queues of a plugin, by id, from
/// [`Plugin::data_queues`](crate::Plugin::data_queues).
///
/// It is not fused: a queue the plugin opens after the end has a later id, so `next` can answer
/// `Some` after a `None`. Its length is unknown (the lower bound is 0).
///
/// # Examples
///
/// ```
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// assert_eq!(plugin.data_queues().count(), 0); // this plugin sends none
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct DataQueues<'a> {
    exchange: &'a Exchange,
    next: u32,
}

impl fmt::Debug for DataQueues<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataQueues")
            .field("next", &self.next)
            .field("slots", &self.exchange.slots())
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

/// What a delivery handed to the receivers.
///
/// [`Plugin::dispatch_data`](crate::Plugin::dispatch_data) delivers on the calling thread, and
/// [`DataJob::run`] on a thread you choose.
///
/// # Examples
///
/// ```
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // With nothing waiting, a delivery does nothing.
/// assert!(plugin.dispatch_data().is_empty());
/// assert!(plugin.data_job().is_none());
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct DataDispatch {
    /// How many blocks were delivered.
    pub blocks: usize,
    /// How many queues had blocks to deliver.
    pub queues: usize,
}

impl DataDispatch {
    /// Returns whether nothing was delivered.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.blocks == 0
    }
}

/// The blocks to deliver on a background thread, as a value you run where you like.
///
/// Some receivers ask for their data off the main thread. The binding starts no thread:
/// [`Plugin::data_job`](crate::Plugin::data_job) makes this value, and you send it to a thread of
/// yours and [`run`](Self::run) it.
///
/// It is `Send`. It keeps the plugin's library loaded and has no reference into the plugin. A job
/// that runs after its queue closed, after the plugin was deactivated (which delivered what was
/// waiting) or after the plugin ended delivers nothing.
///
/// A job may have the last reference to a queue, and then frees its blocks when it drops, on the
/// thread that drops it: never drop one on the audio thread. The receiver pointers are released on
/// the main thread, when a queue closes or the plugin ends, never by a job.
///
/// # Examples
///
/// ```no_run
/// # fn f(mut plugin: tutti_vst3::Plugin<tutti_vst3::Active>) {
/// if let Some(job) = plugin.data_job() {
///     std::thread::spawn(move || job.run());
/// }
/// # }
/// ```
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

    /// Hands the waiting blocks to their receivers, on the calling thread.
    ///
    /// The receivers get `onBackgroundThread` true, and the thread is busy for the length of the
    /// plugin's calls. While another delivery of the same queue runs, this waits for it: a receiver
    /// is never called twice at once.
    ///
    /// See [`DataJob`] for an example.
    #[must_use]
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
