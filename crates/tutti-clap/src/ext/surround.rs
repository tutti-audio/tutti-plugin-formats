use std::fmt;
use std::marker::PhantomData;

use bitflags::bitflags;
use clap_sys::ext::audio_ports::CLAP_EXT_AUDIO_PORTS;
use clap_sys::ext::audio_ports::clap_plugin_audio_ports;
use clap_sys::ext::surround::{
    CLAP_EXT_SURROUND, CLAP_EXT_SURROUND_COMPAT, CLAP_SURROUND_BC, CLAP_SURROUND_BL,
    CLAP_SURROUND_BR, CLAP_SURROUND_FC, CLAP_SURROUND_FL, CLAP_SURROUND_FLC, CLAP_SURROUND_FR,
    CLAP_SURROUND_FRC, CLAP_SURROUND_LFE, CLAP_SURROUND_SL, CLAP_SURROUND_SR, CLAP_SURROUND_TBC,
    CLAP_SURROUND_TBL, CLAP_SURROUND_TBR, CLAP_SURROUND_TC, CLAP_SURROUND_TFC, CLAP_SURROUND_TFL,
    CLAP_SURROUND_TFR, CLAP_SURROUND_TSL, CLAP_SURROUND_TSR, clap_plugin_surround,
};
use tutti_buffers::{Speaker, SpeakerArrangement};

use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::View;
use crate::ext::audio_ports::{Direction, EMPTY_INFO};
use crate::plugin::{Main, PluginPtr};

/// A surround channel's identifier (`CLAP_SURROUND_*`), one byte in a channel map.
///
/// The ids are CLAP's, 0 to 19; [`TryFrom<u8>`] refuses any other byte.
///
/// # Examples
///
/// ```
/// use tutti_clap::{ChannelMask, SurroundChannel};
///
/// assert_eq!(SurroundChannel::try_from(2), Ok(SurroundChannel::FC));
/// assert_eq!(SurroundChannel::try_from(20).map_err(|e| e.value()), Err(20));
/// assert_eq!(u8::from(SurroundChannel::TSR), 19);
/// assert_eq!(SurroundChannel::LFE.mask(), ChannelMask::LFE);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SurroundChannel {
    /// Front left.
    FL,
    /// Front right.
    FR,
    /// Front centre.
    FC,
    /// Low frequency.
    LFE,
    /// Back (rear) left.
    BL,
    /// Back (rear) right.
    BR,
    /// Front left of centre.
    FLC,
    /// Front right of centre.
    FRC,
    /// Back (rear) centre.
    BC,
    /// Side left.
    SL,
    /// Side right.
    SR,
    /// Top (height) centre.
    TC,
    /// Top front left.
    TFL,
    /// Top front centre.
    TFC,
    /// Top front right.
    TFR,
    /// Top back left.
    TBL,
    /// Top back centre.
    TBC,
    /// Top back right.
    TBR,
    /// Top side left.
    TSL,
    /// Top side right.
    TSR,
}

impl fmt::Display for SurroundChannel {
    /// The channel's CLAP name without the `CLAP_SURROUND_` prefix: `FL`, `LFE`, `TSR`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

const CHANNELS: [(SurroundChannel, u32, Speaker); 20] = [
    (SurroundChannel::FL, CLAP_SURROUND_FL, Speaker::FrontLeft),
    (SurroundChannel::FR, CLAP_SURROUND_FR, Speaker::FrontRight),
    (SurroundChannel::FC, CLAP_SURROUND_FC, Speaker::FrontCenter),
    (
        SurroundChannel::LFE,
        CLAP_SURROUND_LFE,
        Speaker::LowFrequency,
    ),
    (SurroundChannel::BL, CLAP_SURROUND_BL, Speaker::BackLeft),
    (SurroundChannel::BR, CLAP_SURROUND_BR, Speaker::BackRight),
    (
        SurroundChannel::FLC,
        CLAP_SURROUND_FLC,
        Speaker::FrontLeftOfCenter,
    ),
    (
        SurroundChannel::FRC,
        CLAP_SURROUND_FRC,
        Speaker::FrontRightOfCenter,
    ),
    (SurroundChannel::BC, CLAP_SURROUND_BC, Speaker::BackCenter),
    (SurroundChannel::SL, CLAP_SURROUND_SL, Speaker::SideLeft),
    (SurroundChannel::SR, CLAP_SURROUND_SR, Speaker::SideRight),
    (SurroundChannel::TC, CLAP_SURROUND_TC, Speaker::TopCenter),
    (
        SurroundChannel::TFL,
        CLAP_SURROUND_TFL,
        Speaker::TopFrontLeft,
    ),
    (
        SurroundChannel::TFC,
        CLAP_SURROUND_TFC,
        Speaker::TopFrontCenter,
    ),
    (
        SurroundChannel::TFR,
        CLAP_SURROUND_TFR,
        Speaker::TopFrontRight,
    ),
    (
        SurroundChannel::TBL,
        CLAP_SURROUND_TBL,
        Speaker::TopBackLeft,
    ),
    (
        SurroundChannel::TBC,
        CLAP_SURROUND_TBC,
        Speaker::TopBackCenter,
    ),
    (
        SurroundChannel::TBR,
        CLAP_SURROUND_TBR,
        Speaker::TopBackRight,
    ),
    (
        SurroundChannel::TSL,
        CLAP_SURROUND_TSL,
        Speaker::TopSideLeft,
    ),
    (
        SurroundChannel::TSR,
        CLAP_SURROUND_TSR,
        Speaker::TopSideRight,
    ),
];

impl From<SurroundChannel> for u8 {
    fn from(channel: SurroundChannel) -> u8 {
        CHANNELS
            .iter()
            .find(|(c, ..)| *c == channel)
            .map_or(0, |&(_, id, _)| id as u8)
    }
}

impl TryFrom<u8> for SurroundChannel {
    type Error = UnknownValue;

    fn try_from(raw: u8) -> Result<Self, UnknownValue> {
        CHANNELS
            .iter()
            .find(|&&(_, id, _)| id == u32::from(raw))
            .map(|&(c, ..)| c)
            .ok_or_else(|| UnknownValue::new("surround channel", raw))
    }
}

impl From<SurroundChannel> for Speaker {
    fn from(channel: SurroundChannel) -> Speaker {
        CHANNELS
            .iter()
            .find(|(c, ..)| *c == channel)
            .map_or(Speaker::Unassigned, |&(.., s)| s)
    }
}

impl TryFrom<Speaker> for SurroundChannel {
    type Error = Speaker;

    /// The channel of a speaker, or the speaker back when CLAP has no channel for it.
    fn try_from(speaker: Speaker) -> Result<Self, Speaker> {
        CHANNELS
            .iter()
            .find(|&&(.., s)| s == speaker)
            .map(|&(c, ..)| c)
            .ok_or(speaker)
    }
}

impl SurroundChannel {
    /// The channel's bit in a [`ChannelMask`].
    ///
    /// # Examples
    ///
    /// See [`SurroundChannel`] for an example.
    #[must_use]
    pub fn mask(self) -> ChannelMask {
        ChannelMask::from_bits_retain(1u64 << u8::from(self))
    }
}

bitflags! {
    /// A set of surround channels (`1 << CLAP_SURROUND_*`). A mask has no order: the order of a
    /// port's channels is its [`channel map`](PluginSurround::channel_map).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ChannelMask: u64 {
        /// Front left.
        const FL = 1 << CLAP_SURROUND_FL;
        /// Front right.
        const FR = 1 << CLAP_SURROUND_FR;
        /// Front centre.
        const FC = 1 << CLAP_SURROUND_FC;
        /// Low frequency.
        const LFE = 1 << CLAP_SURROUND_LFE;
        /// Back (rear) left.
        const BL = 1 << CLAP_SURROUND_BL;
        /// Back (rear) right.
        const BR = 1 << CLAP_SURROUND_BR;
        /// Front left of centre.
        const FLC = 1 << CLAP_SURROUND_FLC;
        /// Front right of centre.
        const FRC = 1 << CLAP_SURROUND_FRC;
        /// Back (rear) centre.
        const BC = 1 << CLAP_SURROUND_BC;
        /// Side left.
        const SL = 1 << CLAP_SURROUND_SL;
        /// Side right.
        const SR = 1 << CLAP_SURROUND_SR;
        /// Top (height) centre.
        const TC = 1 << CLAP_SURROUND_TC;
        /// Top front left.
        const TFL = 1 << CLAP_SURROUND_TFL;
        /// Top front centre.
        const TFC = 1 << CLAP_SURROUND_TFC;
        /// Top front right.
        const TFR = 1 << CLAP_SURROUND_TFR;
        /// Top back left.
        const TBL = 1 << CLAP_SURROUND_TBL;
        /// Top back centre.
        const TBC = 1 << CLAP_SURROUND_TBC;
        /// Top back right.
        const TBR = 1 << CLAP_SURROUND_TBR;
        /// Top side left.
        const TSL = 1 << CLAP_SURROUND_TSL;
        /// Top side right.
        const TSR = 1 << CLAP_SURROUND_TSR;
    }
}

/// The speaker arrangement a channel map names: one speaker per byte, in the map's order.
///
/// `None` when a byte is not a [`SurroundChannel`] or a channel repeats.
///
/// # Examples
///
/// ```
/// use tutti_buffers::SpeakerArrangement;
/// use tutti_clap::speaker_arrangement;
///
/// assert_eq!(speaker_arrangement(&[0, 1]), Some(SpeakerArrangement::STEREO));
/// assert_eq!(speaker_arrangement(&[0, 0]), None);
/// assert_eq!(speaker_arrangement(&[0, 99]), None);
/// ```
#[must_use]
pub fn speaker_arrangement(map: &[u8]) -> Option<SpeakerArrangement> {
    let speakers = map
        .iter()
        .map(|&b| SurroundChannel::try_from(b).map(Speaker::from))
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    SpeakerArrangement::new(speakers).ok()
}

/// Which speaker each channel of a surround port feeds, so that a mixer can label and route them.
///
/// A *channel map* lists one speaker per channel, in the order the port stores them. Ask for this
/// with [`Plugin::surround`](crate::Plugin::surround), which answers `None` when the plugin has no
/// surround ports. This is `clap_plugin_surround`; the same ABI answers to the stable id and to its
/// `_COMPAT` id. Both methods are `[main-thread]` and exist for an inactive and an active plugin.
///
/// # Examples
///
/// Reading which speakers a port's channels feed:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{ChannelMask, Direction, speaker_arrangement};
/// use tutti_clap::tutti_buffers::SpeakerArrangement;
///
/// let surround = plugin.surround().ok_or("no surround")?;
/// let front = ChannelMask::FL | ChannelMask::FR;
/// assert!(surround.is_channel_mask_supported(front)?);
///
/// let mut map = [0u8; 32];
/// let stored = surround.channel_map(Direction::Output, 0, &mut map)?;
/// assert_eq!(speaker_arrangement(&map[..stored]), Some(SpeakerArrangement::STEREO));
/// # Ok(())
/// # }
/// ```
///
/// A channel is a [`SurroundChannel`] (`CLAP_SURROUND_FL`, `..._LFE`, ...), a set of them is a
/// [`ChannelMask`], and a port's channel map is one id per channel, in the order the buffer holds
/// them.
///
/// The speaker arrangement of an output:
///
/// ```no_run
/// use tutti_clap::Direction;
/// use tutti_clap::speaker_arrangement;
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_buffers::SpeakerArrangement;
///
/// /// The speaker arrangement of the first output port, when the plugin says one.
/// fn output_arrangement(
///     plugin: &mut Plugin<Inactive>,
/// ) -> Result<Option<SpeakerArrangement>, tutti_clap::Error> {
///     let Some(surround) = plugin.surround() else {
///         return Ok(None);
///     };
///     let mut map = [0u8; 32];
///     let stored = surround.channel_map(Direction::Output, 0, &mut map)?;
///     Ok(speaker_arrangement(&map[..stored]))
/// }
/// # let _ = output_arrangement;
/// ```
///
/// # Using it
///
/// 1. [`Plugin::audio_ports`](crate::Plugin::audio_ports) finds the ports whose type is
///    [`PortType::Surround`](crate::PortType::Surround); the channel count is there.
/// 2. [`is_channel_mask_supported`](Self::is_channel_mask_supported) asks whether the plugin takes
///    a set of channels, which an app does before it builds a track for the plugin.
/// 3. [`channel_map`](Self::channel_map) fills a buffer with the ids of one port's channels.
///
/// surround.h states no `!active` rule for these calls. To change a port's channels, use
/// [`Plugin::configurable_audio_ports`](crate::Plugin::configurable_audio_ports) with
/// [`PortDetails::Surround`](crate::PortDetails::Surround), which takes a channel map.
///
/// # What the host must do
///
/// A plugin tells the host its channel map changed with `clap_host_surround::changed`. The app
/// offers it with [`Host::with_extensions`](crate::Host::with_extensions) and
/// [`HostExtensions::SURROUND`](crate::HostExtensions::SURROUND); the plugin is deactivated when it
/// calls. The app's duty is to read the channel maps again when
/// [`Notices::changed`](crate::Notices::changed) holds
/// [`Changed::SURROUND`](crate::Changed::SURROUND), and [deactivate](crate::Plugin::deactivate) and
/// activate the plugin if it uses the new layout.
#[derive(Debug)]
pub struct PluginSurround<'a, C> {
    view: View<'a, clap_plugin_surround>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginSurround<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_SURROUND, CLAP_EXT_SURROUND_COMPAT])?,
            _context: PhantomData,
        })
    }

    /// Whether the plugin supports a set of surround channels (`[main-thread]`).
    ///
    /// A mask has no order: it says which channels, and [`channel_map`](Self::channel_map) says in
    /// which order a port stores them.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the plugin has no `is_channel_mask_supported`.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::ChannelMask;
    ///
    /// let surround = plugin.surround().ok_or("no surround")?;
    /// assert!(!surround.is_channel_mask_supported(ChannelMask::LFE)?);
    /// # Ok(())
    /// # }
    /// ```
    pub fn is_channel_mask_supported(&self, mask: ChannelMask) -> Result<bool, Error> {
        let f = self.view.ext().is_channel_mask_supported.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "ask whether a surround channel mask is supported",
                "the plugin has no is_channel_mask_supported",
            )
        })?;
        // SAFETY: the plugin's own function, with its pointer, on the main thread.
        Ok(unsafe { f(self.view.plugin(), mask.bits()) })
    }

    /// Stores the speaker of each channel of a port into `out`, and returns how many it stored.
    ///
    /// The bytes are [`SurroundChannel`] ids, in the port's channel order, and
    /// [`speaker_arrangement`] reads them. The port's channel count
    /// comes from the plugin's own `audio-ports` extension. This is `[main-thread]`, in any state:
    /// surround.h states no `!active` rule.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`], without calling the plugin's `get_channel_map`, when `out` is
    ///   smaller than the port's channel count (surround.h: "channel_map_capacity must be greater
    ///   or equal to the channel count of the given port").
    /// - [`ErrorKind::Unsupported`] when the plugin has no `audio-ports` to say how many channels
    ///   the port has.
    /// - [`ErrorKind::Refused`] when the plugin's `audio-ports` has no such port.
    /// - [`ErrorKind::Malformed`] when it has no `get_channel_map`, says it stored more than `out`
    ///   holds, or stores a count that is not the port's channel count (storing nothing for a port
    ///   with channels is one).
    ///
    /// # Examples
    ///
    /// See [`PluginSurround`] for an example.
    pub fn channel_map(
        &self,
        direction: Direction,
        port_index: u32,
        out: &mut [u8],
    ) -> Result<usize, Error> {
        let error = |kind, what| Error::new(kind, "read a channel map", what);
        let ports = View::<clap_plugin_audio_ports>::lookup(
            self.view.plugin_ptr(),
            &[CLAP_EXT_AUDIO_PORTS],
        )
        .ok_or_else(|| {
            error(
                ErrorKind::Unsupported,
                "the plugin has no audio ports to give the channel count",
            )
        })?;
        let mut info = EMPTY_INFO;
        let described = ports.ext().get.is_some_and(|get| {
            // SAFETY: the plugin's own function; `info` is a writable `clap_audio_port_info`.
            unsafe {
                get(
                    ports.plugin(),
                    port_index,
                    direction.is_input(),
                    &raw mut info,
                )
            }
        });
        if !described {
            return Err(error(
                ErrorKind::Refused,
                "the plugin has no such audio port",
            ));
        }
        let channels = info.channel_count as usize;
        if out.len() < channels {
            return Err(error(
                ErrorKind::InvalidInput,
                "the buffer is smaller than the port's channel count",
            ));
        }
        let capacity = u32::try_from(out.len()).unwrap_or(u32::MAX);
        let get = self
            .view
            .ext()
            .get_channel_map
            .ok_or_else(|| error(ErrorKind::Malformed, "the plugin has no get_channel_map"))?;
        // SAFETY: the plugin's own function; `out` is writable for `capacity` bytes, which is at most its
        // length.
        let stored = unsafe {
            get(
                self.view.plugin(),
                direction.is_input(),
                port_index,
                out.as_mut_ptr(),
                capacity,
            )
        } as usize;
        if stored > out.len() {
            return Err(error(
                ErrorKind::Malformed,
                "the plugin stored more channels than the buffer holds",
            ));
        }
        if stored != channels {
            return Err(error(
                ErrorKind::Malformed,
                "the plugin stored a map that is not one id per channel of the port",
            ));
        }
        Ok(stored)
    }
}
