//! The calls the binding refused.

use tutti_rt_metrics::{SharedCounterWriter, shared_counter};

pub(crate) struct RefusedCalls {
    /// `[main-thread]` host callbacks refused because they were not made in the main-thread context.
    pub(crate) off_main_thread: SharedCounterWriter<u64>,
    /// `[audio-thread]` host callbacks refused because they were not made by the audio thread.
    pub(crate) off_audio_thread: SharedCounterWriter<u64>,
    /// Main-thread callbacks refused because the app (or a re-entrant call) held the state they need.
    pub(crate) busy: SharedCounterWriter<u64>,
}

impl RefusedCalls {
    pub(crate) fn new() -> Self {
        Self {
            off_main_thread: shared_counter().0,
            off_audio_thread: shared_counter().0,
            busy: shared_counter().0,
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
        self.off_main_thread.add(1);
        false
    }

    /// Counts one `[audio-thread]` callback refused for its thread; answers `false`.
    pub(crate) fn refuse_audio_thread(&self) -> bool {
        self.off_audio_thread.add(1);
        false
    }
}
