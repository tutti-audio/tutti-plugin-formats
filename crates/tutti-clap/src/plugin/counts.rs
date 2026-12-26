//! What a plugin and its processor counted.

use super::Plugin;
use super::activation::Activation;
use super::states::State;
use std::sync::OnceLock;
use tutti_rt_metrics::Counter;
use tutti_units::Losses;

/// What has gone wrong or been dropped for one [`Plugin`], as counts.
///
/// [`Plugin::counts`] returns it. The counts are cumulative since the plugin was created, and never
/// reset on read.
///
/// # Examples
///
/// ```
/// use tutti_clap::{Inactive, Plugin};
///
/// fn check(plugin: &Plugin<Inactive>) {
///     if plugin.counts().wrong_thread_calls > 0 {
///         eprintln!("this plugin calls its host from the wrong thread");
///     }
/// }
///
/// # let _ = check;
/// ```
///
/// An event is counted once, where it happens: the main-thread readings are here and the
/// audio-thread ones are in [`ProcessorCounts`], so a sum of the two does not count anything twice.
/// A call is counted in one field only: a plugin that makes a call from the wrong thread has a bug,
/// and a call refused for a borrowed state is the app's own guard at work.
///
/// # What is counted
///
/// Nothing the plugin calls ever blocks. What cannot be recorded is counted:
/// [`host_events_lost`](Counts::host_events_lost) (a full queue, an oversize or unreadable
/// command), [`wrong_thread_calls`](Counts::wrong_thread_calls) (a call from the wrong thread),
/// [`busy_calls`](Counts::busy_calls) (a call refused because the app holds the state it needs, a
/// [`Timers`](crate::Timers) or [`Fds`](crate::Fds) guard, or the call is re-entrant) and
/// [`panics`](Counts::panics). A call is counted in one of them only. A level is never lost.
///
/// # When a plugin breaks the rules
///
/// A plugin may call back into the host on any thread. A notice is recorded from any thread without
/// waiting. A `[main-thread]` callback runs only on the plugin's main thread, outside a block.
///
/// Any other such call is refused with CLAP's C answer (`false`, or nothing) and counted in
/// [`Counts::wrong_thread_calls`]. That includes a call from inside `process` while one thread is
/// both main and audio thread. A panic in a host callback is caught and counted in
/// [`Counts::panics`]. A plugin that makes such a call has a bug, and the count is how you see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Counts {
    /// `[main-thread]` host callbacks of this plugin refused for the thread they were made on: from
    /// another thread, or from inside `process`. (An `[audio-thread]` callback made off the audio
    /// thread is in [`ProcessorCounts::wrong_thread_calls`].)
    pub wrong_thread_calls: u64,
    /// Panics on the main side that were caught and stopped: in a `[main-thread]` host callback,
    /// and in the app's `Write` or `Read` that a state stream ran. (A panic on the audio side is in
    /// [`ProcessorCounts::panics`].)
    pub panics: u64,
    /// `[main-thread]` host callbacks refused because the state they need was borrowed: the app
    /// had a [`Timers`](crate::Timers) or [`Fds`](crate::Fds) guard (a timer or descriptor
    /// registration, a `track_info.get`, a mini-curve hints `get` and any command a callback queues
    /// all need that state), or the call was re-entrant (made from inside an app trait object that
    /// was running). The plugin did nothing wrong, and the call answered its refusal (false, or a
    /// registration that was not made).
    pub busy_calls: u64,
    /// Commands the plugin made that were lost: the queue was full, or it copied more than
    /// [`Host::with_max_command_bytes`](crate::Host::with_max_command_bytes), or the binding could
    /// not read it (a location kind CLAP does not define, a string that is not UTF-8).
    pub host_events_lost: Losses,
    /// `clap.log` messages that [`plugin_logs`](Plugin::plugin_logs) does not hold: `lost` to a
    /// full queue or the host's message limit, `refused` for a null or non-UTF-8 message.
    pub plugin_logs_lost: Losses,
    /// Events the plugin pushed that a [`flush`](crate::PluginParams::flush) on the inactive
    /// plugin refused. (The events a `process` or an audio flush refused are in
    /// [`ProcessorCounts::events_lost`].)
    pub flush_events_lost: Losses,
}

/// What has gone wrong or been dropped on the audio side of one activation, as counts.
///
/// [`Processor::counts`](crate::Processor::counts) returns it. The counts are cumulative from
/// [`activate`](Plugin::activate) to the deactivation, never reset on read, and final from then on.
///
/// The audio-thread readings are here and only here; [`Counts`] has the main-thread ones. A call
/// made while no activation lives is in neither.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProcessorCounts {
    /// `[audio-thread]` host callbacks of this plugin refused for the thread they were made on:
    /// outside a `process` or task call, or from a thread that does not hold the role. Not counted
    /// in [`Counts::wrong_thread_calls`].
    pub wrong_thread_calls: u64,
    /// Panics on the audio side that were caught and stopped: in a host callback made inside
    /// `process` or on a thread-pool task. Not counted in [`Counts::panics`].
    pub panics: u64,
    /// Events the plugin pushed that [`OutEvents`](crate::OutEvents) refused: a full list, or an
    /// event out of order, at or past the block, or outside CLAP's ranges. Those of a block without
    /// [`out_events`](crate::Process::out_events) are not counted.
    pub events_lost: Losses,
}

/// One activation's part of the instance's audio-side totals: from the totals at activation to
/// those at deactivation.
#[derive(Debug)]
pub(crate) struct Span {
    from: [u64; 2],
    to: OnceLock<[u64; 2]>,
}

impl Span {
    pub(crate) fn open(totals: [u64; 2]) -> Self {
        Self {
            from: totals,
            to: OnceLock::new(),
        }
    }

    /// Ends the span at `totals`; only the first end counts.
    pub(crate) fn close(&self, totals: [u64; 2]) {
        let _ = self.to.set(totals);
    }

    /// What was counted inside the span, when the totals are `now`.
    fn within(&self, now: [u64; 2]) -> [u64; 2] {
        let to = self.to.get().copied().unwrap_or(now);
        [0, 1].map(|i| to[i].saturating_sub(self.from[i]))
    }
}

impl Activation {
    pub(super) fn counts(&self, refused: &Counter<Losses>) -> ProcessorCounts {
        let [wrong_thread_calls, panics] = self.span.within(self.host_state.audio_totals());
        ProcessorCounts {
            wrong_thread_calls,
            panics,
            events_lost: refused.get(),
        }
    }
}

impl<S: State> Plugin<S> {
    /// Returns the plugin's counters: cumulative since it was created, never reset on read.
    #[must_use]
    pub fn counts(&self) -> Counts {
        Counts {
            wrong_thread_calls: self.inner.host_state.refused.off_main_thread.reader().get(),
            panics: self.inner.host_state.panics.on_main(),
            busy_calls: self.inner.host_state.refused.busy.reader().get(),
            host_events_lost: self.inner.host_state.commands_lost.reader().get(),
            plugin_logs_lost: self.inner.logs.losses(),
            flush_events_lost: self.inner.flush_refused.get(),
        }
    }
}
