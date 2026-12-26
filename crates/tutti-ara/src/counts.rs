//! What the binding counts: refusals, losses and panics, which are counts an app can act on.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use tutti_rt_metrics::{SharedCounterWriter, shared_counter};
use tutti_units::Losses;

/// What has gone wrong so far: refused calls, lost requests and caught panics, as counts.
///
/// Read them with [`DocumentController::counts`](crate::DocumentController::counts). They only
/// grow. A healthy session has all of them at zero.
///
/// Some counts are of calls refused before their controller could be looked up, so they are shared
/// by every controller of the process: `realtime_reads`, `realtime_requests`, `wrong_thread_calls`,
/// `late_calls` and `leaked_controllers`. The first three count only threads marked with a
/// [`RealtimeScope`](tutti_rt_scope::RealtimeScope).
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// # let main = main_thread();
/// let controller = song(main)?;
/// let counts = controller.counts();
/// assert_eq!(counts.panics, 0);
/// assert_eq!(counts.read_failures, 0);
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Counts {
    /// Callbacks that named an object of this controller by a ref that is stale or of the wrong
    /// kind; they were answered with the C fallback.
    pub stale_refs: u64,
    /// Panics caught in a plug-in call or an app callback.
    pub panics: u64,
    /// Audio reads answered `kARAFalse` (with silence): the app's read failed or panicked, the
    /// reader was stale, busy or broken, or the length was bad.
    pub read_failures: u64,
    /// Audio reads refused because another thread was inside the same reader (the header allows one
    /// thread per reader).
    pub concurrent_reads: u64,
    /// Audio readers and content reads the plug-in asked for on another thread than the model
    /// thread, which the header does not allow; refused (null, or no content).
    pub off_model_thread: u64,
    /// Model-update notifications that arrived outside `notifyModelUpdates`. They are recorded all
    /// the same: a dirty mark is never lost.
    pub model_updates_outside: u64,
    /// Callback arguments the header does not allow: an analysis state it does not list, a progress
    /// outside `0..=1`.
    pub bad_arguments: u64,
    /// Audio reads whose sample count is negative or too large for a buffer (the read still answers
    /// `kARAFalse`).
    pub bad_read_lengths: u64,
    /// Archive callbacks that came while no `store` or `restore` was running, or with the ref of
    /// one that has ended; they were answered `kARAFalse` without reaching the app's stream, and so
    /// is a call that found the slot closed while it was draining.
    pub late_archive_calls: u64,
    /// Archive callbacks that arrived while another callback was using the app's stream (answered
    /// `kARAFalse`).
    pub concurrent_archive_calls: u64,
    /// Events of the host's content the binding did not give the plug-in because they are not valid
    /// (see [`host_content`](crate::ContentAccess)), and a tempo map with fewer than two points.
    pub bad_content: u64,
    /// Audio reads that arrived on a thread inside a realtime scope: answered silence before any
    /// lookup (process-wide: finding the controller takes a lock; [`thread_realtime_reads`] tells
    /// one plug-in's).
    pub realtime_reads: u64,
    /// Playback requests that arrived on a thread inside a realtime scope: dropped before any
    /// lookup (process-wide).
    pub realtime_requests: u64,
    /// Playback requests dropped because the app's queue of them was full.
    pub playback_requests_lost: Losses,
    /// Head and tail times the plug-in answered that the header does not allow (not finite, or
    /// negative): the handle answers `None` for them.
    pub bad_head_tail_times: u64,
    /// Callbacks other than reads and playback requests that arrived on a thread inside a realtime
    /// scope, or on a thread the header does not allow: refused before any lookup (process-wide).
    pub wrong_thread_calls: u64,
    /// Calls the plug-in made with a controller ref that no controller holds any more
    /// (process-wide).
    pub late_calls: u64,
    /// Controllers whose last holder was dropped off the thread they were made on: they are leaked
    /// (process-wide).
    pub leaked_controllers: u64,
}

pub(crate) static LATE_CALLS: AtomicU64 = AtomicU64::new(0);
pub(crate) static LEAKED_CONTROLLERS: AtomicU64 = AtomicU64::new(0);

/// Callbacks that arrived on a thread the header does not allow and were refused before any lookup.
pub(crate) static WRONG_THREAD_CALLS: AtomicU64 = AtomicU64::new(0);
/// Playback requests on a thread inside a realtime scope.
pub(crate) static REALTIME_REQUESTS: AtomicU64 = AtomicU64::new(0);
/// Audio reads on a thread inside a realtime scope.
pub(crate) static REALTIME_READS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn wrong_thread_call() {
    WRONG_THREAD_CALLS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn realtime_request() {
    REALTIME_REQUESTS.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn realtime_read() {
    REALTIME_READS.fetch_add(1, Ordering::Relaxed);
    let _ = THREAD_REALTIME_READS.try_with(|reads| reads.set(reads.get() + 1));
}

thread_local! {
    static THREAD_REALTIME_READS: Cell<u64> = const { Cell::new(0) };
}

/// Returns how many audio reads the calling thread has made while marked as an audio thread.
///
/// A plug-in's processing runs on the thread that calls it, so what this grows by over one call is
/// that plug-in's own reads, where [`Counts::realtime_reads`] counts every plug-in's. A read a
/// plug-in makes on another marked thread (such as a CLAP thread pool task) is that thread's. It
/// takes no lock and allocates nothing.
///
/// # Examples
///
/// ```
/// let before = tutti_ara::thread_realtime_reads();
/// // ...run one plug-in's process call here...
/// assert_eq!(tutti_ara::thread_realtime_reads(), before);
/// ```
#[must_use]
pub fn thread_realtime_reads() -> u64 {
    THREAD_REALTIME_READS.try_with(Cell::get).unwrap_or(0)
}

pub(crate) fn late_call() {
    LATE_CALLS.fetch_add(1, Ordering::Relaxed);
}

/// The counters of one controller.
#[derive(Debug)]
pub(crate) struct Counters {
    pub(crate) stale_refs: SharedCounterWriter<u64>,
    pub(crate) panics: SharedCounterWriter<u64>,
    pub(crate) read_failures: SharedCounterWriter<u64>,
    pub(crate) concurrent_reads: SharedCounterWriter<u64>,
    pub(crate) bad_content: SharedCounterWriter<u64>,
    pub(crate) playback_requests_lost: SharedCounterWriter<u64>,
    pub(crate) off_model_thread: SharedCounterWriter<u64>,
    pub(crate) model_updates_outside: SharedCounterWriter<u64>,
    pub(crate) bad_arguments: SharedCounterWriter<u64>,
    pub(crate) bad_read_lengths: SharedCounterWriter<u64>,
    pub(crate) late_archive_calls: SharedCounterWriter<u64>,
    pub(crate) concurrent_archive_calls: SharedCounterWriter<u64>,
    pub(crate) bad_head_tail_times: SharedCounterWriter<u64>,
}

impl Counters {
    pub(crate) fn new() -> Self {
        Self {
            stale_refs: shared_counter().0,
            panics: shared_counter().0,
            read_failures: shared_counter().0,
            concurrent_reads: shared_counter().0,
            bad_content: shared_counter().0,
            playback_requests_lost: shared_counter().0,
            off_model_thread: shared_counter().0,
            model_updates_outside: shared_counter().0,
            bad_arguments: shared_counter().0,
            bad_read_lengths: shared_counter().0,
            late_archive_calls: shared_counter().0,
            concurrent_archive_calls: shared_counter().0,
            bad_head_tail_times: shared_counter().0,
        }
    }

    pub(crate) fn snapshot(&self) -> Counts {
        Counts {
            stale_refs: self.stale_refs.reader().get(),
            panics: self.panics.reader().get(),
            read_failures: self.read_failures.reader().get(),
            concurrent_reads: self.concurrent_reads.reader().get(),
            bad_content: self.bad_content.reader().get(),
            playback_requests_lost: Losses::lost(self.playback_requests_lost.reader().get()),
            realtime_requests: REALTIME_REQUESTS.load(Ordering::Relaxed),
            off_model_thread: self.off_model_thread.reader().get(),
            model_updates_outside: self.model_updates_outside.reader().get(),
            bad_arguments: self.bad_arguments.reader().get(),
            bad_read_lengths: self.bad_read_lengths.reader().get(),
            late_archive_calls: self.late_archive_calls.reader().get(),
            concurrent_archive_calls: self.concurrent_archive_calls.reader().get(),
            bad_head_tail_times: self.bad_head_tail_times.reader().get(),
            realtime_reads: REALTIME_READS.load(Ordering::Relaxed),
            wrong_thread_calls: WRONG_THREAD_CALLS.load(Ordering::Relaxed),
            late_calls: LATE_CALLS.load(Ordering::Relaxed),
            leaked_controllers: LEAKED_CONTROLLERS.load(Ordering::Relaxed),
        }
    }
}
