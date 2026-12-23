//! The calls the binding refused or lost.

use tutti_rt_metrics::SharedCounter;
use tutti_units::Losses;

pub(crate) struct Refusals {
    /// Main-thread commands lost: queue full, oversize or unreadable. A call refused for its thread or for a
    /// borrowed state is counted in the two readings below, never here.
    pub(crate) commands_lost: SharedCounter<Losses>,
    /// Host callbacks refused for the thread they were made on.
    misthreaded: SharedCounter<u64>,
    /// `[audio-thread]` host callbacks refused for the thread they were made on.
    audio_misthreaded: SharedCounter<u64>,
    /// Main-thread callbacks refused because the app (or a re-entrant call) held the state they need.
    borrowed: SharedCounter<u64>,
}

impl Refusals {
    pub(crate) fn new() -> Self {
        Self {
            commands_lost: SharedCounter::new(),
            misthreaded: SharedCounter::new(),
            audio_misthreaded: SharedCounter::new(),
            borrowed: SharedCounter::new(),
        }
    }

    /// How many `[audio-thread]` callbacks were refused for the thread they came from.
    pub(crate) fn audio_misthreaded(&self) -> u64 {
        self.audio_misthreaded.get()
    }

    /// How many `[main-thread]` callbacks were refused for the thread they came from.
    pub(crate) fn misthreaded(&self) -> u64 {
        self.misthreaded.get()
    }

    /// How many callbacks were refused for a borrowed main-thread state.
    pub(crate) fn refused_while_borrowed(&self) -> u64 {
        self.borrowed.get()
    }

    /// Counts one callback refused for a borrowed state; answers `false`.
    pub(crate) fn refuse_borrowed(&self) -> bool {
        self.borrowed.add(1);
        false
    }

    /// Counts one `[main-thread]` callback refused for its thread; answers `false` so a check reads
    /// `ok || refuse`.
    pub(crate) fn refuse_thread(&self) -> bool {
        self.misthreaded.add(1);
        false
    }

    /// Counts one `[audio-thread]` callback refused for its thread; answers `false`.
    pub(crate) fn refuse_audio_thread(&self) -> bool {
        self.audio_misthreaded.add(1);
        false
    }
}
