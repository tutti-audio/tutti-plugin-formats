//! What the plugin asked of the app and the binding dropped.

use tutti_rt_metrics::SharedCounter;
use tutti_units::Losses;

pub(crate) struct LostRequests {
    /// Main-thread commands lost: queue full, oversize or unreadable. A call refused for its thread or for a
    /// borrowed state is counted in [`RefusedCalls`](super::RefusedCalls), never here.
    pub(crate) commands: SharedCounter<Losses>,
    /// `clap.log` messages the callback could not read: null, or not UTF-8.
    pub(crate) logs: SharedCounter<Losses>,
}

impl LostRequests {
    pub(crate) fn new() -> Self {
        Self {
            commands: SharedCounter::new(),
            logs: SharedCounter::new(),
        }
    }
}
