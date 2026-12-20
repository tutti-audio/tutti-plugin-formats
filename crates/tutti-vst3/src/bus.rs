//! `ivstcomponent.h`: the buses a component has, and how their channels are arranged.
//!
//! A component has audio and event buses, input and output.
//!
//! # Using it
//!
//! 1. [`Plugin::buses`](crate::plugin::Plugin::buses) lists the buses of one media type and direction: one
//!    iterator, the count taken once. A bus the plugin cannot describe is that item's `Err` and the walk goes on
//!    with the next bus. [`bus_info`](crate::plugin::Plugin::bus_info) looks one up by its index, which is its
//!    identity: `activateBus` and the order of a block's buffers name it.
//! 2. Every bus starts inactive. [`activate_bus`](crate::plugin::Plugin::activate_bus) activates one;
//!    [`activate_default_buses`](crate::plugin::Plugin::activate_default_buses) activates those the plugin flags
//!    [`BusFlags::DEFAULT_ACTIVE`].
//! 3. [`activate`](crate::plugin::Plugin::activate) reads the buses once into a [`BusLayout`]. From then on a
//!    block carries one audio buffer for each *active* audio input and output bus, in bus order, and none for an
//!    inactive one: the binding hands the plugin a silent buffer of its own for it (an input flagged silent).
//!    A block whose buffers are not one per active bus is refused with
//!    [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput).
//!
//! # Arrangements
//!
//! [`set_bus_arrangements`](crate::plugin::Plugin::set_bus_arrangements) offers the plugin a
//! [`SpeakerMask`] per audio bus, one for each input and output bus the plugin has. The answer is
//! [`ProposalReply::Accepted`] (the plugin now has the proposal) or [`ProposalReply::Adapted`] (the plugin kept or
//! chose other arrangements: read them back with
//! [`bus_arrangement`](crate::plugin::Plugin::bus_arrangement), and propose again or accept them). An
//! arrangement whose channel count differs from its bus's channels cannot be activated.
//!
//! # Examples
//!
//! Activate the buses the plugin flags active by default, then list the audio inputs:
//!
//! ```no_run
//! # use tutti_vst3::plugin::{Plugin, SetUp};
//! use tutti_vst3::bus::{Direction, MediaType};
//! # fn demo(mut plugin: Plugin<SetUp>) -> Result<(), tutti_vst3::Error> {
//! plugin.activate_default_buses()?;
//! for (index, bus) in plugin.buses(MediaType::Audio, Direction::Input)?.enumerate() {
//!     // A bus the plugin could not describe is this item's `Err`; the next one is read.
//!     match bus {
//!         Ok(bus) => println!("input {index}: {} ({} channels)", bus.name, bus.channels),
//!         Err(error) => eprintln!("input {index}: {error}"),
//!     }
//! }
//! # Ok(()) }
//! ```
//!
//! Propose stereo and read back what the plugin kept:
//!
//! ```no_run
//! # use tutti_vst3::plugin::{Inactive, Plugin};
//! # use tutti_vst3::bus::{ProposalReply, Direction};
//! # use tutti_vst3::id::SpeakerMask;
//! # fn demo(mut plugin: Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
//! let stereo = [SpeakerMask::STEREO];
//! match plugin.set_bus_arrangements(&stereo, &stereo)? {
//!     ProposalReply::Accepted => {}
//!     ProposalReply::Adapted => {
//!         // The plugin kept its own: read it back.
//!         let _ = plugin.bus_arrangement(Direction::Output, 0)?;
//!     }
//!     _ => {}
//! }
//! # Ok(()) }
//! ```

use std::fmt;

use bitflags::bitflags;
use tutti_buffers::ChannelCount;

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
    /// The channel count: audio channels, or the channels of an event bus (16 for a MIDI-like one).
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

/// A bus and one of its channels, or all of them (`RoutingInfo`); the plugin's answer to
/// [`routing_info`](crate::plugin::Plugin::routing_info) names where an input goes.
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

macro_rules! display_words {
    ($($t:ty { $($v:ident => $text:literal),+ $(,)? })*) => {$(
        impl fmt::Display for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(match self { $(Self::$v => $text),+ })
            }
        }
    )*};
}

display_words! {
    MediaType { Audio => "audio", Event => "event" }
    Direction { Input => "input", Output => "output" }
    BusType { Main => "main", Aux => "aux" }
    ProposalReply { Accepted => "accepted", Adapted => "adapted" }
}

impl fmt::Display for BusInfo {
    /// `name (input audio, main, 2 channels)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} ({} {}, {}, {} channels)",
            self.name, self.direction, self.media, self.kind, self.channels
        )
    }
}

/// The plugin's answer to [`set_bus_arrangements`](crate::plugin::Plugin::set_bus_arrangements).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ProposalReply {
    /// The plugin accepted the proposal (`kResultTrue`): its buses have the proposed arrangements.
    Accepted,
    /// The plugin did not accept the proposal and adapted its own buses (`kResultFalse`, header
    /// `ivstaudioprocessor.h`): read them back.
    Adapted,
}

/// The buses of an activated plugin, read once when it was activated
/// ([`bus_layout`](crate::plugin::Plugin::bus_layout)).
///
/// A block carries one audio buffer for each *active* audio bus, in the order of `getBusInfo`: the
/// `active_*` flags say which. An inactive bus has none; the binding gives the plugin a silent buffer of its own
/// for it.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BusLayout {
    audio_inputs: Vec<AudioBusLayout>,
    audio_outputs: Vec<AudioBusLayout>,
    event_inputs: Vec<u32>,
    event_outputs: Vec<u32>,
}

/// One audio bus of a [`BusLayout`]: its arrangement and whether it was active at activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioBusLayout {
    arrangement: SpeakerMask,
    active: bool,
}

impl AudioBusLayout {
    pub(crate) const fn new(arrangement: SpeakerMask, active: bool) -> Self {
        Self {
            arrangement,
            active,
        }
    }

    /// The bus's speaker arrangement.
    #[must_use]
    pub const fn arrangement(&self) -> SpeakerMask {
        self.arrangement
    }

    /// Whether the bus was active when the plugin was activated: only an active bus carries a buffer in a block.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// The channels of the bus's buffer.
    #[must_use]
    pub const fn channels(&self) -> ChannelCount {
        self.arrangement.channels()
    }
}

impl BusLayout {
    pub(crate) fn new(
        audio_inputs: Vec<AudioBusLayout>,
        audio_outputs: Vec<AudioBusLayout>,
        event_inputs: Vec<u32>,
        event_outputs: Vec<u32>,
    ) -> Self {
        Self {
            audio_inputs,
            audio_outputs,
            event_inputs,
            event_outputs,
        }
    }

    /// The audio buses of `direction`, in the order of `getBusInfo`.
    #[must_use]
    pub fn audio(&self, direction: Direction) -> &[AudioBusLayout] {
        match direction {
            Direction::Input => &self.audio_inputs,
            Direction::Output => &self.audio_outputs,
        }
    }

    /// The channels of the buffer each *active* audio bus of `direction` carries in a block, in order.
    pub fn active_audio(
        &self,
        direction: Direction,
    ) -> impl Iterator<Item = ChannelCount> + Clone + '_ {
        self.audio(direction)
            .iter()
            .filter(|bus| bus.active)
            .map(AudioBusLayout::channels)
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
