use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;
use tutti_units::Unit;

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
/// use tutti_vst3::DataExchangeLimit;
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
    /// [`HostExtensions::DATA_EXCHANGE`](crate::HostExtensions::DATA_EXCHANGE) is offered.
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
    /// them ([`Plugin::data_job`](crate::Plugin::data_job)); the others are delivered by
    /// [`Plugin::dispatch_data`](crate::Plugin::dispatch_data).
    pub background: bool,
    /// How many blocks were sent and wait for their delivery.
    pub pending: usize,
}

/// The open queues of a plugin, by id: [`Plugin::data_queues`](crate::Plugin::data_queues).
///
/// Not fused: a queue the plugin opens after the iterator ended has an id past the ones it walked, so `next`
/// can answer `Some` after a `None`. Its length is unknown (the lower bound is 0).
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
/// [`Plugin::data_job`](crate::Plugin::data_job) makes it.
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
