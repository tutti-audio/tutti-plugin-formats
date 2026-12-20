//! `ivstcomponent.h`: the buses a component has, and how their channels are arranged.
//!
//! A component has audio and event buses, input and output. [`Plugin::buses`](crate::plugin::Plugin::buses)
//! lists them (one iterator, the count taken once), [`bus_info`](crate::plugin::Plugin::bus_info) looks one
//! up by its index, which is its identity (`activateBus` and the order of the buffers of a block name it).
//! A bus is inactive until [`activate_bus`](crate::plugin::Plugin::activate_bus) says so; a block still
//! carries a real, silent buffer for an inactive audio bus.
//!
//! # Arrangements
//!
//! [`propose_arrangements`](crate::plugin::Plugin::propose_arrangements) offers the plugin a
//! [`SpeakerMask`] per audio bus. The answer is [`Arrangement::Accepted`] (the plugin now has the proposal)
//! or [`Arrangement::Adapted`] (the plugin kept or chose other arrangements: read them back with
//! [`bus_arrangement`](crate::plugin::Plugin::bus_arrangement), and propose again or accept them).
//!
//! ```no_run
//! # use tutti_vst3::plugin::{Inactive, Plugin};
//! # use tutti_vst3::bus::{Arrangement, Direction};
//! # use tutti_vst3::id::SpeakerMask;
//! # fn demo(mut plugin: Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
//! let stereo = [SpeakerMask::STEREO];
//! match plugin.propose_arrangements(&stereo, &stereo)? {
//!     Arrangement::Accepted => {}
//!     Arrangement::Adapted => {
//!         // The plugin kept its own: read it back.
//!         let _ = plugin.bus_arrangement(Direction::Output, 0)?;
//!     }
//!     _ => {}
//! }
//! # Ok(()) }
//! ```

use bitflags::bitflags;

use crate::id::SpeakerMask;

/// The kind of data a bus carries (`MediaTypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum MediaType {
    /// Audio (`kAudio`).
    Audio,
    /// Events (`kEvent`).
    Event,
}

/// Whether a bus takes data in or gives it out (`BusDirections`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Direction {
    /// Into the plugin (`kInput`).
    Input,
    /// Out of the plugin (`kOutput`).
    Output,
}

/// The role of a bus (`BusTypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BusType {
    /// The main bus (`kMain`).
    Main,
    /// An auxiliary bus, a side chain for example (`kAux`).
    Aux,
}

/// How a component is used (`IoModes`), given to `setIoMode` before `initialize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum IoMode {
    /// One input and one output, simple routing (`kSimple`).
    Simple,
    /// Several buses, routing as the plugin's `getRoutingInfo` says (`kAdvanced`).
    Advanced,
    /// The plugin is used for offline processing (`kOfflineProcessing`).
    OfflineProcessing,
}

bitflags! {
    /// What a bus is for (`BusInfo::BusFlags`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct BusFlags: u32 {
        /// The bus should be active by default (`kDefaultActive`).
        const DEFAULT_ACTIVE = 1;
        /// The bus carries control voltage (`kIsControlVoltage`, 3.7.0).
        const IS_CONTROL_VOLTAGE = 2;
    }
}

/// A bus a component declares (`BusInfo`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BusInfo {
    /// Audio or events.
    pub media: MediaType,
    /// In or out.
    pub direction: Direction,
    /// The channel count: audio channels, or the event channels (up to 16 for MIDI-like events).
    pub channels: u32,
    /// The bus's name.
    pub name: String,
    /// Main or auxiliary.
    pub kind: BusType,
    /// What the bus is for.
    pub flags: BusFlags,
}

impl BusInfo {
    /// A bus of `channels` channels, main, with no flags.
    #[must_use]
    pub fn new(
        media: MediaType,
        direction: Direction,
        channels: u32,
        name: impl Into<String>,
    ) -> Self {
        Self {
            media,
            direction,
            channels,
            name: name.into(),
            kind: BusType::Main,
            flags: BusFlags::empty(),
        }
    }

    /// The bus's role.
    #[must_use]
    pub fn with_kind(mut self, kind: BusType) -> Self {
        self.kind = kind;
        self
    }

    /// The bus's flags.
    #[must_use]
    pub fn with_flags(mut self, flags: BusFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// A route from an input bus channel to an output bus (`RoutingInfo`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RoutingInfo {
    /// The media type of the bus.
    pub media: MediaType,
    /// The index of the bus.
    pub bus: u32,
    /// The channel of the bus, or `None` for all of them (`-1`).
    pub channel: Option<u32>,
}

impl RoutingInfo {
    /// A route to `bus`, every channel of it.
    #[must_use]
    pub const fn new(media: MediaType, bus: u32) -> Self {
        Self {
            media,
            bus,
            channel: None,
        }
    }

    /// The route is to one channel of the bus.
    #[must_use]
    pub const fn with_channel(mut self, channel: u32) -> Self {
        self.channel = Some(channel);
        self
    }
}

/// The plugin's answer to [`propose_arrangements`](crate::plugin::Plugin::propose_arrangements).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Arrangement {
    /// The plugin accepted the proposal (`kResultTrue`): its buses have the proposed arrangements.
    Accepted,
    /// The plugin did not accept the proposal and adapted its own buses (`kResultFalse`, header
    /// `ivstaudioprocessor.h`): read them back.
    Adapted,
}

/// The buses of an activated plugin, read once when it was activated.
///
/// A block carries one audio buffer for each *active* audio bus, in the order of `getBusInfo`: the
/// `active_*` flags say which. The binding gives an inactive bus a silent buffer of its own.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct BusLayout {
    /// The speaker arrangement of each audio input bus.
    pub audio_inputs: Vec<SpeakerMask>,
    /// The speaker arrangement of each audio output bus.
    pub audio_outputs: Vec<SpeakerMask>,
    /// Whether each audio input bus was active when the plugin was activated.
    pub active_inputs: Vec<bool>,
    /// Whether each audio output bus was active when the plugin was activated.
    pub active_outputs: Vec<bool>,
    /// The channel count of each event input bus.
    pub event_inputs: Vec<u32>,
    /// The channel count of each event output bus.
    pub event_outputs: Vec<u32>,
}

impl BusLayout {
    /// The arrangements of the audio buses of `direction`.
    #[must_use]
    pub fn audio(&self, direction: Direction) -> &[SpeakerMask] {
        match direction {
            Direction::Input => &self.audio_inputs,
            Direction::Output => &self.audio_outputs,
        }
    }

    /// The channel counts of the event buses of `direction`.
    #[must_use]
    pub fn events(&self, direction: Direction) -> &[u32] {
        match direction {
            Direction::Input => &self.event_inputs,
            Direction::Output => &self.event_outputs,
        }
    }
}
