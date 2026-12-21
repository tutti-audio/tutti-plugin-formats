use tutti_units::{Beat, BeatDuration, Bpm};

use crate::events::TimeSignature;

/// A transport request (`clap_host_transport_control`), as [`HostEvent::Transport`] carries it.
///
/// [`HostEvent::Transport`]: crate::HostEvent::Transport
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
    /// Set the tempo. The binding's own rule, which transport-control.h does not state: only a tempo that is
    /// finite and above 0 (a [`Bpm`]) is queued; any other is dropped and counted in
    /// [`Counts::host_events_lost`](crate::Counts::host_events_lost).
    Tempo(Bpm),
    /// Set the time signature, as in the transport event. The binding's own rule, which transport-control.h
    /// does not state: a request with a 0 numerator or denominator is dropped and counted like a bad tempo.
    TimeSignature(TimeSignature),
}
