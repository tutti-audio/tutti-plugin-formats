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
    pub channels: ChannelCount,
    /// An audio bus's speaker arrangement, as `getBusArrangement` answered it. `None` for an event bus, and for
    /// an audio bus whose plugin declined to give one. A plugin's arrangement may count other than
    /// [`channels`](Self::channels), which is what the bus's buffer carries.
    pub arrangement: Option<SpeakerMask>,
    /// The bus's name.
    pub name: String,
    /// Main or auxiliary.
    pub kind: BusType,
    /// What the bus is for.
    pub flags: BusFlags,
}

impl BusInfo {
    /// A bus of `channels` channels, main, with no flags and no arrangement.
    #[must_use]
    pub fn new(
        media: MediaType,
        direction: Direction,
        channels: ChannelCount,
        name: impl Into<String>,
    ) -> Self {
        Self {
            media,
            direction,
            channels,
            arrangement: None,
            name: name.into(),
            kind: BusType::Main,
            flags: BusFlags::empty(),
        }
    }

    /// The bus's speaker arrangement.
    #[must_use]
    pub fn with_arrangement(mut self, arrangement: SpeakerMask) -> Self {
        self.arrangement = Some(arrangement);
        self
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
/// [`routing_info`](crate::Plugin::routing_info) names where an input goes.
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
            self.name,
            self.direction,
            self.media,
            self.kind,
            self.channels.count()
        )
    }
}

/// The plugin's answer to [`set_bus_arrangements`](crate::Plugin::set_bus_arrangements).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[must_use = "an adapted plugin has other arrangements than the proposed ones"]
pub enum ProposalReply {
    /// The plugin accepted the proposal (`kResultTrue`): its buses have the proposed arrangements.
    Accepted,
    /// The plugin did not accept the proposal and adapted its own buses (`kResultFalse`, header
    /// `ivstaudioprocessor.h`): read them back.
    Adapted,
}

/// The buses of an activated plugin, read once when it was activated
/// ([`bus_layout`](crate::Plugin::bus_layout)).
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

/// One audio bus of a [`BusLayout`]: its channels, its arrangement and whether it was active at activation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct AudioBusLayout {
    channels: ChannelCount,
    arrangement: Option<SpeakerMask>,
    active: bool,
}

impl AudioBusLayout {
    pub(crate) const fn new(
        channels: ChannelCount,
        arrangement: Option<SpeakerMask>,
        active: bool,
    ) -> Self {
        Self {
            channels,
            arrangement,
            active,
        }
    }

    /// The bus's speaker arrangement, `None` when the plugin declined to give one
    /// ([`BusInfo::arrangement`]).
    #[must_use]
    pub const fn arrangement(&self) -> Option<SpeakerMask> {
        self.arrangement
    }

    /// Whether the bus was active when the plugin was activated: only an active bus carries a buffer in a block.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// The channels of the bus's buffer: `BusInfo::channelCount`, as the SDK's host sizes it
    /// (hosting/processdata.cpp).
    #[must_use]
    pub const fn channels(&self) -> ChannelCount {
        self.channels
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
