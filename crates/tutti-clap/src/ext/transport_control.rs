//! `transport-control.h` (draft, `clap.transport-control/2`): a plugin's requests of the host's transport.
//!
//! A plugin with a play button, a tempo field or a loop control (a sequencer, a looper) asks the host to
//! start, stop, jump, loop, record or change the tempo. The extension is the host's only: the plugin calls
//! and the host decides. The host has no obligation to act on a request. This is a draft: it may change in
//! any CLAP release.
//!
//! # The host's duty
//!
//! 1. Offer the extension with
//!    [`HostExtensions::TRANSPORT_CONTROL`](crate::host::HostExtensions::TRANSPORT_CONTROL) in
//!    [`Host::offer`](crate::host::Host::offer).
//! 2. Read the requests, in order, from
//!    [`Plugin::next_host_event`](crate::plugin::Plugin::next_host_event) as
//!    [`HostEvent::Transport`](crate::host::HostEvent::Transport) holding a [`TransportRequest`], on the main
//!    thread. The app applies the ones it honours to its own transport; the plugin learns the result from
//!    the transport it is given in `process`, not from an answer to the request.
//!
//! The requests share the bounded host-event queue
//! ([`Host::with_command_capacity`](crate::host::Host::with_command_capacity)): a request that finds it
//! full, a tempo that is not finite or not above 0, and a time signature with a 0 numerator or denominator
//! are dropped and counted in [`Plugin::host_events_lost`](crate::plugin::Plugin::host_events_lost).
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::ext::transport_control::TransportRequest as Request;
//! use tutti_clap::host::HostEvent;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! // Honour the plugin's play and stop buttons and ignore the rest.
//! fn transport(plugin: &mut Plugin<Inactive>, playing: &mut bool) {
//!     while let Some(event) = plugin.next_host_event() {
//!         match event {
//!             HostEvent::Transport(Request::Start | Request::Continue) => *playing = true,
//!             HostEvent::Transport(Request::Stop | Request::Pause) => *playing = false,
//!             HostEvent::Transport(Request::TogglePlay) => *playing = !*playing,
//!             _ => {}
//!         }
//!     }
//! }
//! # let _ = transport;
//! ```

use crate::fixedpoint::BeatTime;

/// A transport request (`clap_host_transport_control`), as [`HostEvent::Transport`] carries it.
///
/// [`HostEvent::Transport`]: crate::host::HostEvent::Transport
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
