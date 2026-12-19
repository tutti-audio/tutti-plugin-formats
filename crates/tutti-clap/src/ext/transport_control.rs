//! `transport-control.h` (draft, `clap.transport-control/2`): a plugin's requests of the host's transport.
//!
//! The host has no obligation to act on them. They arrive as
//! [`HostEvent::Transport`](crate::host::HostEvent::Transport), in order.

use crate::fixedpoint::BeatTime;

/// A transport request (`clap_host_transport_control`).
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
    Jump(BeatTime),
    /// Set the loop region.
    LoopRegion {
        /// Where the loop starts.
        start: BeatTime,
        /// How long the loop is.
        duration: BeatTime,
    },
    /// Toggle looping.
    ToggleLoop,
    /// Enable or disable looping.
    EnableLoop(bool),
    /// Enable or disable recording.
    Record(bool),
    /// Toggle recording.
    ToggleRecord,
    /// Set the tempo in beats per minute, as the plugin gave it. The binding's own rule, which
    /// transport-control.h does not state: only a finite tempo above 0 is queued; any other is dropped and
    /// counted in [`Plugin::host_events_lost`](crate::plugin::Plugin::host_events_lost).
    Tempo(f64),
    /// Set the time signature, numerator and denominator, as in the transport event. The binding's own rule,
    /// which transport-control.h does not state: a request with a 0 numerator or denominator is dropped and
    /// counted like a bad tempo.
    TimeSignature(u16, u16),
}
