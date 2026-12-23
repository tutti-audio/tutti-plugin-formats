//! The calls the binding refused.

use tutti_rt_metrics::SharedCounter;

/// A count kept once per side: the plugin's ([`Counts`](crate::Counts)) and the processor's
/// ([`ProcessorCounts`](crate::ProcessorCounts)).
pub(crate) struct PerSide<T> {
    pub(crate) off_realtime: T,
    pub(crate) realtime: T,
}

pub(crate) struct RefusedCalls {
    /// Host callbacks refused for the thread they were made on: `[main-thread]` callbacks count off the
    /// realtime side, `[audio-thread]` callbacks on it.
    pub(crate) wrong_thread: PerSide<SharedCounter<u64>>,
    /// Main-thread callbacks refused because the app (or a re-entrant call) held the state they need.
    pub(crate) busy: SharedCounter<u64>,
}

impl RefusedCalls {
    pub(crate) fn new() -> Self {
        Self {
            wrong_thread: PerSide {
                off_realtime: SharedCounter::new(),
                realtime: SharedCounter::new(),
            },
            busy: SharedCounter::new(),
        }
    }

    /// Counts one callback refused for a borrowed state; answers `false`.
    pub(crate) fn refuse_busy(&self) -> bool {
        self.busy.add(1);
        false
    }

    /// Counts one `[main-thread]` callback refused for its thread; answers `false` so a check reads
    /// `ok || refuse`.
    pub(crate) fn refuse_thread(&self) -> bool {
        self.wrong_thread.off_realtime.add(1);
        false
    }

    /// Counts one `[audio-thread]` callback refused for its thread; answers `false`.
    pub(crate) fn refuse_audio_thread(&self) -> bool {
        self.wrong_thread.realtime.add(1);
        false
    }
}
