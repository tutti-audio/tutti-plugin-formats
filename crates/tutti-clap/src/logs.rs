//! Private: what one plugin logged through `clap.log` and the app has not taken.
//!
//! `clap.log` is `[thread-safe]`, and a plugin logs from the audio thread too, so every thread sends into one
//! `tutti_rt_log` ring of fixed-size records, allocated whole when the plugin is made: sending never allocates,
//! locks or waits for room. A message the ring does not take is counted, and so is one the callback refuses.

use std::sync::Arc;

use tutti_rt_log::{Receiver, Sender};
use tutti_rt_metrics::{SharedCounterWriter, shared_counter};
use tutti_units::Losses;

use crate::host::{LogSeverity, MAX_LOG_MESSAGE_BYTES, PluginLog};
use crate::host_state::HostState;

/// The end of a plugin's log ring its callbacks send into.
pub(crate) type LogSender = Sender<LogSeverity, MAX_LOG_MESSAGE_BYTES>;

/// What the `clap.log` callback writes, from any thread.
pub(crate) struct HostLog {
    pub(crate) sender: LogSender,
    /// The messages the callback could not read: null, or not UTF-8. The ring counts the ones it did not take.
    pub(crate) unreadable: SharedCounterWriter<Losses>,
}

impl HostLog {
    pub(crate) fn new(sender: LogSender) -> Self {
        Self {
            sender,
            unreadable: shared_counter().0,
        }
    }
}

/// The control side of a plugin's log: the other end of the ring, and the instance whose callback counts what
/// it refused.
pub(crate) struct Logs {
    receiver: Receiver<LogSeverity, MAX_LOG_MESSAGE_BYTES>,
    host_state: Arc<HostState>,
}

impl Logs {
    /// Reads `receiver`, whose [`LogSender`] is in `host_state.log`.
    pub(crate) fn new(
        receiver: Receiver<LogSeverity, MAX_LOG_MESSAGE_BYTES>,
        host_state: Arc<HostState>,
    ) -> Self {
        Self {
            receiver,
            host_state,
        }
    }

    /// The oldest message held. It allocates the message's text: for the control side.
    pub(crate) fn pop(&self) -> Option<PluginLog> {
        let record = self.receiver.try_recv().ok()?;
        Some(PluginLog {
            severity: record.severity(),
            // Every record of this ring is sent with its text.
            text: record.text().unwrap_or_default().to_owned(),
        })
    }

    pub(crate) fn drain(&self) -> Vec<PluginLog> {
        std::iter::from_fn(|| self.pop()).collect()
    }

    /// The messages the ring had no room or no slot long enough for, lost, and those the callback could not
    /// read, refused. The ring's `batch_full` is of the logging macros, which this ring is not sent to by.
    pub(crate) fn losses(&self) -> Losses {
        let ring = self.receiver.lost();
        let mut lost = self.host_state.log.unreadable.reader().get();
        lost += Losses::lost(ring.ring_full.saturating_add(ring.too_long));
        lost
    }
}
