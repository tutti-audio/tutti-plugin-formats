//! Private: what one plugin logged through `clap.log` and the app has not taken.
//!
//! `clap.log` is `[thread-safe]`, and a plugin logs from the audio thread too, so every thread writes into one
//! ring of fixed-size slots, allocated whole when the plugin is made: writing into it never allocates, locks or
//! waits for room. A message that does not fit is counted and not written.

use arrayvec::ArrayString;
use crossbeam_queue::ArrayQueue;
use tutti_rt_metrics::SharedCounter;
use tutti_units::Losses;

use crate::host::{LOG_MESSAGE_CAPACITY, LogSeverity, PluginLog};

struct Slot {
    severity: i32,
    text: ArrayString<LOG_MESSAGE_CAPACITY>,
}

pub(crate) struct Logs {
    /// `None` for a capacity of no messages.
    ring: Option<ArrayQueue<Slot>>,
    lost: SharedCounter<Losses>,
}

impl Logs {
    /// A ring of `capacity` messages.
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            ring: (capacity > 0).then(|| ArrayQueue::new(capacity)),
            lost: SharedCounter::new(),
        }
    }

    /// Writes `text` behind the messages held, or counts it lost: it is longer than a slot, or no slot is free.
    pub(crate) fn push(&self, severity: i32, text: &str) {
        let written = self.ring.as_ref().is_some_and(|ring| {
            ArrayString::from(text).is_ok_and(|text| ring.push(Slot { severity, text }).is_ok())
        });
        if !written {
            self.lose();
        }
    }

    pub(crate) fn lose(&self) {
        self.lost.add(Losses::lost(1));
    }

    /// Counts a message that could not be read: null, or not UTF-8.
    pub(crate) fn refuse(&self) {
        self.lost.add(Losses::refused(1));
    }

    /// The oldest message held. It allocates the message's text: for the control side.
    pub(crate) fn pop(&self) -> Option<PluginLog> {
        let slot = self.ring.as_ref()?.pop()?;
        Some(PluginLog {
            severity: LogSeverity::from_clap(slot.severity),
            text: slot.text.as_str().to_owned(),
        })
    }

    pub(crate) fn drain(&self) -> Vec<PluginLog> {
        std::iter::from_fn(|| self.pop()).collect()
    }

    pub(crate) fn lost(&self) -> Losses {
        self.lost.get()
    }
}
