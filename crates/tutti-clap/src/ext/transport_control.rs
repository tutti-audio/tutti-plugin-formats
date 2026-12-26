use tutti_units::{Beat, BeatDuration, Bpm};

use crate::events::TimeSignature;

/// A transport request (`clap_host_transport_control`), as [`HostEvent::Transport`] carries it.
///
/// [`HostEvent::Transport`]: crate::HostEvent::Transport
///
/// # Using it
///
/// A plugin with a play button, a tempo field or a loop control (a sequencer, a looper) asks the
/// host to start, stop, jump, loop, record or change the tempo, through `clap.transport-control/2`
/// (a draft). The plugin calls and the host decides: it has no obligation to act on a request.
///
/// # What the host must do
///
/// 1. Offer the extension with
///    [`HostExtensions::TRANSPORT_CONTROL`](crate::HostExtensions::TRANSPORT_CONTROL) in
///    [`Host::with_extensions`](crate::Host::with_extensions).
/// 2. Read the requests, in order, from [`Plugin::host_events`](crate::Plugin::host_events) as
///    [`HostEvent::Transport`](crate::HostEvent::Transport), on the main thread. The app applies
///    the ones it honours to its own transport; the plugin learns the result from the transport it
///    is given in `process`, not from an answer to the request.
///
/// The requests share the bounded host-event queue
/// ([`Host::with_command_capacity`](crate::Host::with_command_capacity)). A request that finds it
/// full, a tempo that is not finite or not above 0, a time signature with a 0 numerator or
/// denominator, a position or a loop length whose fixed-point count is past 2^53 (an `f64` would
/// round it) and a negative loop length are dropped and counted in
/// [`Counts::host_events_lost`](crate::Counts::host_events_lost).
///
/// A position is a [`Beat`] and a loop length a
/// [`BeatDuration`]: `clap_beattime` is read as `count / 2^31` beats,
/// exactly for a count of at most 2^53, like the transport event's.
///
/// ```no_run
/// use tutti_clap::TransportRequest as Request;
/// use tutti_clap::HostEvent;
/// use tutti_clap::{Inactive, Plugin};
///
/// // Honour the plugin's play and stop buttons and ignore the rest.
/// fn transport(plugin: &mut Plugin<Inactive>, playing: &mut bool) {
///     for event in plugin.host_events() {
///         match event {
///             HostEvent::Transport(Request::Start | Request::Continue) => *playing = true,
///             HostEvent::Transport(Request::Stop | Request::Pause) => *playing = false,
///             HostEvent::Transport(Request::TogglePlay) => *playing = !*playing,
///             _ => {}
///         }
///     }
/// }
/// # let _ = transport;
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum TransportRequest {
    /// Jump back to the start point and start.
    Start,
    /// Stop, and jump to the start point.
    Stop,
    /// If not playing, start from the current position.
    Continue,
    /// If playing, stop at the current position.
    Pause,
    /// What most hosts' space bar does.
    TogglePlay,
    /// Jump to a position, without starting.
    Jump(Beat),
    /// Set the loop region.
    LoopRegion {
        /// Where the loop starts.
        start: Beat,
        /// How long the loop is: not negative.
        duration: BeatDuration,
    },
    /// Toggle looping.
    ToggleLoop,
    /// Enable or disable looping.
    EnableLoop(bool),
    /// Enable or disable recording.
    Record(bool),
    /// Toggle recording.
    ToggleRecord,
    /// Set the tempo. The binding's own rule, which transport-control.h does not state: only a
    /// tempo that is finite and above 0 (a [`Bpm`]) is queued; any other is dropped and counted in
    /// [`Counts::host_events_lost`](crate::Counts::host_events_lost).
    Tempo(Bpm),
    /// Set the time signature, as in the transport event. The binding's own rule, which
    /// transport-control.h does not state: a request with a 0 numerator or denominator is dropped
    /// and counted like a bad tempo.
    TimeSignature(TimeSignature),
}
