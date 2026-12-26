use std::fmt;

use bitflags::bitflags;
use tutti_buffers::ChannelCount;

use crate::id::SpeakerMask;

/// What a bus carries: audio or events (`MediaTypes`).
///
/// A *bus* is one of a plugin's inputs or outputs.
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

/// The role of a bus: main or auxiliary (`BusTypes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum BusType {
    /// The main bus (`kMain`).
    Main,
    /// An auxiliary bus, a side chain for example (`kAux`).
    Aux,
}

/// How a plugin is going to be used (`IoModes`).
///
/// It is given to the plugin's `setIoMode` before `initialize`.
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

/// What a plugin says about one of its buses (`BusInfo`).
///
/// Read a plugin's buses with [`Plugin::buses`](crate::Plugin::buses).
///
/// # Examples
///
/// Describing a mono side chain, an extra input that steers an effect:
///
/// ```
/// use tutti_buffers::ChannelCount;
/// use tutti_vst3::{BusFlags, BusInfo, BusType, Direction, MediaType, SpeakerMask};
///
/// let mono = ChannelCount::from_count(1);
/// let bus = BusInfo::new(MediaType::Audio, Direction::Input, mono, "Side chain")
///     .with_kind(BusType::Aux)
///     .with_arrangement(SpeakerMask::from_bits(1 << 19)) // kSpeakerM
///     .with_flags(BusFlags::DEFAULT_ACTIVE);
///
/// assert_eq!(bus.kind, BusType::Aux);
/// assert_eq!(bus.to_string(), "Side chain (input audio, aux, 1 channels)");
/// ```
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
    /// An audio bus's speaker arrangement, as `getBusArrangement` answered it. `None` for an event
    /// bus, and for an audio bus whose plugin declined to give one. A plugin's arrangement may
    /// count other than [`channels`](Self::channels), which is what the bus's buffer carries.
    pub arrangement: Option<SpeakerMask>,
    /// The bus's name.
    pub name: String,
    /// Main or auxiliary.
    pub kind: BusType,
    /// What the bus is for.
    pub flags: BusFlags,
}

impl BusInfo {
    /// Creates a main bus with no flags and no arrangement.
    ///
    /// See [`BusInfo`] for an example.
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

    /// Sets the bus's speaker arrangement (which speaker each channel feeds).
    ///
    /// See [`BusInfo`] for an example.
    #[must_use]
    pub fn with_arrangement(mut self, arrangement: SpeakerMask) -> Self {
        self.arrangement = Some(arrangement);
        self
    }

    /// Sets the bus's role.
    ///
    /// See [`BusInfo`] for an example.
    #[must_use]
    pub fn with_kind(mut self, kind: BusType) -> Self {
        self.kind = kind;
        self
    }

    /// Sets what the bus is for.
    ///
    /// See [`BusInfo`] for an example.
    #[must_use]
    pub fn with_flags(mut self, flags: BusFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// One bus of a plugin, or one channel of it (`RoutingInfo`).
///
/// [`Plugin::routing_info`](crate::Plugin::routing_info) takes an input and answers the output it
/// goes to.
///
/// # Examples
///
/// The second channel of the first event input:
///
/// ```
/// use tutti_vst3::{MediaType, RoutingInfo};
///
/// let whole_bus = RoutingInfo::new(MediaType::Event, 0);
/// assert_eq!(whole_bus.channel, None);
/// assert_eq!(whole_bus.with_channel(1).channel, Some(1));
/// ```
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
    /// Creates a route to every channel of bus `bus`.
    ///
    /// See [`RoutingInfo`] for an example.
    #[must_use]
    pub const fn new(media: MediaType, bus: u32) -> Self {
        Self {
            media,
            bus,
            channel: None,
        }
    }

    /// Narrows the route to one channel of the bus.
    ///
    /// See [`RoutingInfo`] for an example.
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

/// Whether a plugin took the speaker arrangements the host proposed.
///
/// [`Plugin::set_bus_arrangements`](crate::Plugin::set_bus_arrangements) returns it.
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

/// The buses a plugin had when it was activated.
///
/// [`Plugin::bus_layout`](crate::Plugin::bus_layout) returns it. It is read once, at activation.
///
/// A block of audio carries one buffer for each *active* audio bus, in the plugin's own order
/// (`getBusInfo`). An inactive bus has none: the plugin is given a silent buffer for it behind the
/// scenes.
///
/// The silent buffer of an inactive input is flagged silent.
///
/// # Examples
///
/// The test plugin has a stereo input, a mono side input that starts inactive, and a stereo output:
///
/// ```
/// use tutti_vst3::tutti_buffers::{ChannelCount, MaxBlock};
/// use tutti_vst3::tutti_units::{SampleRate, Samples};
/// use tutti_vst3::{Direction, ProcessSetup};
/// # use tutti_vst3::{Host, Module};
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.filter_map(Result::ok).find(|c| c.is_effect()).ok_or("none")?;
/// # let plugin = factory.create_plugin(&Host::new(main, "docs")?, &class.id)?;
///
/// let setup = ProcessSetup::new(
///     MaxBlock::new(Samples::new(64)).ok_or("block")?,
///     SampleRate::new(48_000.0).ok_or("rate")?,
/// );
/// let mut plugin = plugin.setup_processing::<f32>(setup)?;
/// plugin.activate_default_buses()?;
/// let (plugin, _processor) = plugin.activate(Default::default(), Default::default())?;
///
/// let layout = plugin.bus_layout();
/// // Two audio inputs exist, and only the first is active.
/// assert_eq!(layout.audio(Direction::Input).len(), 2);
/// assert!(!layout.audio(Direction::Input)[1].is_active());
/// let buffers: Vec<_> = layout.active_audio(Direction::Input).collect();
/// assert_eq!(buffers, [ChannelCount::STEREO]);
/// // The event buses are given as channel counts.
/// assert_eq!(layout.events(Direction::Input).len(), 0);
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct BusLayout {
    audio_inputs: Vec<AudioBusLayout>,
    audio_outputs: Vec<AudioBusLayout>,
    event_inputs: Vec<u32>,
    event_outputs: Vec<u32>,
}

/// One audio bus of a [`BusLayout`]: its channels, its arrangement and whether it was active at
/// activation.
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

    /// Whether the bus was active when the plugin was activated: only an active bus carries a
    /// buffer in a block.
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

    /// Returns the audio buses of `direction`, in the plugin's own order (`getBusInfo`).
    ///
    /// See [`BusLayout`] for an example.
    #[must_use]
    pub fn audio(&self, direction: Direction) -> &[AudioBusLayout] {
        match direction {
            Direction::Input => &self.audio_inputs,
            Direction::Output => &self.audio_outputs,
        }
    }

    /// Returns the channel count of each buffer a block carries for `direction`, in order.
    ///
    /// Only active audio buses are counted. See [`BusLayout`] for an example.
    pub fn active_audio(
        &self,
        direction: Direction,
    ) -> impl Iterator<Item = ChannelCount> + Clone + '_ {
        self.audio(direction)
            .iter()
            .filter(|bus| bus.active)
            .map(AudioBusLayout::channels)
    }

    /// Returns the channel count of each event bus of `direction`.
    ///
    /// See [`BusLayout`] for an example.
    #[must_use]
    pub fn events(&self, direction: Direction) -> &[u32] {
        match direction {
            Direction::Input => &self.event_inputs,
            Direction::Output => &self.event_outputs,
        }
    }
}
