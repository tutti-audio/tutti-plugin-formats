//! `audio-ports.h`: the audio ports a plugin describes, and the rescans it may ask the host for.

use std::ffi::{CStr, c_char};
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr;
use std::str::Utf8Error;

use bitflags::bitflags;
use clap_sys::ext::ambisonic::CLAP_PORT_AMBISONIC;
use clap_sys::ext::audio_ports::{
    CLAP_AUDIO_PORT_IS_MAIN, CLAP_AUDIO_PORT_PREFERS_64BITS,
    CLAP_AUDIO_PORT_REQUIRES_COMMON_SAMPLE_SIZE, CLAP_AUDIO_PORT_SUPPORTS_64BITS,
    CLAP_AUDIO_PORTS_RESCAN_CHANNEL_COUNT, CLAP_AUDIO_PORTS_RESCAN_FLAGS,
    CLAP_AUDIO_PORTS_RESCAN_IN_PLACE_PAIR, CLAP_AUDIO_PORTS_RESCAN_LIST,
    CLAP_AUDIO_PORTS_RESCAN_NAMES, CLAP_AUDIO_PORTS_RESCAN_PORT_TYPE, CLAP_EXT_AUDIO_PORTS,
    CLAP_PORT_MONO, CLAP_PORT_STEREO, clap_audio_port_info, clap_plugin_audio_ports,
};
use clap_sys::ext::surround::CLAP_PORT_SURROUND;
use clap_sys::id::CLAP_INVALID_ID;

use crate::error::{Error, Operation};
use crate::ext::{View, Walk, field};
use crate::id::Id;
use crate::plugin::Main;

/// Whether a port takes audio in or gives it out (`is_input`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::audio_ports::Direction;
///
/// assert!(Direction::Input.is_input());
/// assert!(!Direction::Output.is_input());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Direction {
    /// An input port.
    Input,
    /// An output port.
    Output,
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Direction::Input => "input",
            Direction::Output => "output",
        })
    }
}

impl Direction {
    /// CLAP's `is_input`.
    #[must_use]
    pub fn is_input(self) -> bool {
        self == Direction::Input
    }
}

/// What a port carries (`clap_audio_port_info::port_type`): a name CLAP defines, or another extension's own.
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::audio_ports::PortType;
///
/// assert_eq!(PortType::Stereo.as_str(), "stereo");
/// assert_eq!(PortType::Stereo.to_string(), "stereo");
/// assert_eq!(PortType::from("surround"), PortType::Surround);
/// assert_eq!(PortType::from("vendor.quad").as_str(), "vendor.quad");
/// assert!(matches!(PortType::from("vendor.quad"), PortType::Other(_)));
/// ```
///
/// One name is one value: [`From<&str>`] is the only way to make an [`Other`](Self::Other), so it never
/// holds a name CLAP defines, and `Eq` and `Hash` agree with the name. `Display` and `AsRef<str>` give the
/// name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PortType {
    /// `CLAP_PORT_MONO`.
    Mono,
    /// `CLAP_PORT_STEREO`.
    Stereo,
    /// `CLAP_PORT_SURROUND` (the [`surround`](crate::ext::surround) extension reads its channels).
    Surround,
    /// `CLAP_PORT_AMBISONIC` (the [`ambisonic`](crate::ext::ambisonic) extension reads its format).
    Ambisonic,
    /// Another extension's port type, a name CLAP does not define.
    Other(UnknownPortType),
}

/// A port type name CLAP does not define: made only by [`PortType::from`], so it never holds a name the
/// other variants spell.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnknownPortType(String);

impl UnknownPortType {
    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UnknownPortType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for UnknownPortType {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl PortType {
    /// The type's name, as CLAP spells it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            PortType::Mono => "mono",
            PortType::Stereo => "stereo",
            PortType::Surround => "surround",
            PortType::Ambisonic => "ambisonic",
            PortType::Other(name) => name.as_str(),
        }
    }

    /// Reads a port type the plugin gave; null or empty is "unspecified" (`None`).
    ///
    /// # Safety
    ///
    /// `raw` is null or a NUL-terminated string valid for the call.
    pub(crate) unsafe fn read(raw: *const c_char) -> Result<Option<PortType>, Utf8Error> {
        if raw.is_null() {
            return Ok(None);
        }
        // SAFETY: the caller's contract.
        let text = unsafe { CStr::from_ptr(raw) }.to_str()?;
        Ok((!text.is_empty()).then(|| PortType::from(text)))
    }

    /// The C string CLAP defines for the type, if it defines one.
    pub(crate) fn known(&self) -> Option<&'static CStr> {
        Some(match self {
            PortType::Mono => CLAP_PORT_MONO,
            PortType::Stereo => CLAP_PORT_STEREO,
            PortType::Surround => CLAP_PORT_SURROUND,
            PortType::Ambisonic => CLAP_PORT_AMBISONIC,
            PortType::Other(_) => return None,
        })
    }
}

impl From<&str> for PortType {
    fn from(name: &str) -> Self {
        match name {
            "mono" => PortType::Mono,
            "stereo" => PortType::Stereo,
            "surround" => PortType::Surround,
            "ambisonic" => PortType::Ambisonic,
            other => PortType::Other(UnknownPortType(other.to_owned())),
        }
    }
}

impl fmt::Display for PortType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The name, as CLAP spells it.
#[cfg(feature = "serde")]
impl serde::Serialize for PortType {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Read through [`From<&str>`], so a name CLAP defines is its own variant and one name is one value.
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for PortType {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = <String as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self::from(name.as_str()))
    }
}

impl AsRef<str> for PortType {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

bitflags! {
    /// `clap_audio_port_info::flags`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct AudioPortFlags: u32 {
        /// The main audio input or output: there is at most one of each, at index 0. The binding passes the
        /// plugin's flags through without checking that rule.
        const IS_MAIN = CLAP_AUDIO_PORT_IS_MAIN;
        /// The port can be used with 64-bit audio.
        const SUPPORTS_64BITS = CLAP_AUDIO_PORT_SUPPORTS_64BITS;
        /// 64-bit audio is preferred with this port.
        const PREFERS_64BITS = CLAP_AUDIO_PORT_PREFERS_64BITS;
        /// The port must use the same sample size as every other port with this flag.
        const REQUIRES_COMMON_SAMPLE_SIZE = CLAP_AUDIO_PORT_REQUIRES_COMMON_SAMPLE_SIZE;
    }
}

bitflags! {
    /// What a plugin asks the host to rescan (`clap_host_audio_ports::rescan`): the host
    /// [offers](crate::host::Host::offer_audio_ports) the ones it performs.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct AudioPortsRescan: u32 {
        /// The ports' names changed.
        const NAMES = CLAP_AUDIO_PORTS_RESCAN_NAMES;
        /// The flags changed (the plugin is not active).
        const FLAGS = CLAP_AUDIO_PORTS_RESCAN_FLAGS;
        /// The channel counts changed (the plugin is not active).
        const CHANNEL_COUNT = CLAP_AUDIO_PORTS_RESCAN_CHANNEL_COUNT;
        /// The port types changed (the plugin is not active).
        const PORT_TYPE = CLAP_AUDIO_PORTS_RESCAN_PORT_TYPE;
        /// The in-place pairs changed (the plugin is not active).
        const IN_PLACE_PAIR = CLAP_AUDIO_PORTS_RESCAN_IN_PLACE_PAIR;
        /// Ports were added or removed (the plugin is not active).
        const LIST = CLAP_AUDIO_PORTS_RESCAN_LIST;
    }
}

/// One audio port (`clap_audio_port_info`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AudioPortInfo {
    /// The port's stable id; it may overlap between input and output ports.
    pub id: Id,
    /// The displayable name.
    pub name: String,
    /// The port's flags.
    pub flags: AudioPortFlags,
    /// The number of channels.
    pub channel_count: u32,
    /// What the port carries; `None` is unspecified (arbitrary audio).
    pub port_type: Option<PortType>,
    /// The port whose buffer this one may share, for in-place processing.
    pub in_place_pair: Option<Id>,
}

pub(crate) const EMPTY_INFO: clap_audio_port_info = clap_audio_port_info {
    id: 0,
    name: [0; 256],
    flags: 0,
    channel_count: 0,
    port_type: ptr::null(),
    in_place_pair: CLAP_INVALID_ID,
};

impl AudioPortInfo {
    /// Reads what the plugin wrote; [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) when the id is
    /// `CLAP_INVALID_ID` or a string is not UTF-8.
    pub(crate) fn read(
        raw: &clap_audio_port_info,
        operation: Operation,
    ) -> Result<AudioPortInfo, Error> {
        let malformed = |reason| Error::malformed(operation, reason);
        // SAFETY: a plugin's `port_type` is null or a NUL-terminated string it keeps for the call.
        let port_type = unsafe { PortType::read(raw.port_type) }
            .map_err(|_| malformed("a port type is not UTF-8"))?;
        Ok(AudioPortInfo {
            id: Id::new(raw.id).ok_or_else(|| malformed("a port id is CLAP_INVALID_ID"))?,
            name: field(&raw.name).ok_or_else(|| malformed("a port name is not UTF-8"))?,
            flags: AudioPortFlags::from_bits_retain(raw.flags),
            channel_count: raw.channel_count,
            port_type,
            in_place_pair: Id::new(raw.in_place_pair),
        })
    }
}

/// The audio ports a plugin describes (`clap_plugin_audio_ports`).
///
/// "The audio ports scan has to be done while the plugin is deactivated" (audio-ports.h), but the plugin may
/// rescan its port names while it is active (`CLAP_AUDIO_PORTS_RESCAN_NAMES`), and the host reads them right
/// away: the reads exist on the view of an [`Inactive`](crate::plugin::Inactive) or an [`Active`](crate::plugin::Active) plugin. Only
/// the app's use of what it reads (a new activation, a new port layout) waits for the plugin to be inactive.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// use tutti_clap::ext::audio_ports::Direction;
///
/// fn outputs(plugin: &mut Plugin<Inactive>) -> u32 {
///     plugin.audio_ports().map_or(0, |ports| ports.ports(Direction::Output).len() as u32)
/// }
/// # let _ = outputs;
/// ```
#[derive(Debug)]
pub struct PluginAudioPorts<'a, C> {
    view: View<'a, clap_plugin_audio_ports>,
    _context: PhantomData<C>,
}

impl<'a, C: Main> PluginAudioPorts<'a, C> {
    pub(crate) fn new(plugin: crate::plugin::PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_AUDIO_PORTS])?,
            _context: PhantomData,
        })
    }
}

impl<'a, C: Main> PluginAudioPorts<'a, C> {
    /// The ports of one direction in index order (`[main-thread]`), as owned copies.
    ///
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`), is
    /// fused and clones. [`get`](Self::get) reads one port by its index, the index `process` names it by.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) error when the plugin has no
    /// `get` or answers false for an index below its count, a port's id is `CLAP_INVALID_ID`, or a string
    /// is not UTF-8.
    #[must_use]
    pub fn ports(&self, direction: Direction) -> AudioPortInfos<'_, 'a, C> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin(), direction.is_input()) }
        });
        AudioPortInfos(Walk::new(self, len), direction)
    }

    /// The port `index` in one direction (`[main-thread]`); `Ok(None)` when the plugin has no such port.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) when the port's id is `CLAP_INVALID_ID` or a
    /// string is not UTF-8.
    pub fn get(&self, index: u32, direction: Direction) -> Result<Option<AudioPortInfo>, Error> {
        let Some(get) = self.view.ext().get else {
            return Ok(None);
        };
        let mut info = EMPTY_INFO;
        // SAFETY: the plugin's own function; `info` is a writable `clap_audio_port_info`.
        let found = unsafe {
            get(
                self.view.plugin(),
                index,
                direction.is_input(),
                &raw mut info,
            )
        };
        found
            .then(|| AudioPortInfo::read(&info, Operation::AudioPortsGet))
            .transpose()
    }
}

/// The ports of a [`PluginAudioPorts`] view in one direction: see [`PluginAudioPorts::ports`].
pub struct AudioPortInfos<'v, 'a, C>(Walk<'v, PluginAudioPorts<'a, C>>, Direction);

impl<C> Clone for AudioPortInfos<'_, '_, C> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1)
    }
}

impl<C> fmt::Debug for AudioPortInfos<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AudioPortInfos")
            .field(&self.0)
            .field(&self.1)
            .finish()
    }
}

impl<C: Main> Iterator for AudioPortInfos<'_, '_, C> {
    type Item = Result<AudioPortInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.0.step()?;
        Some(view.get(index, self.1).and_then(|port| {
            port.ok_or_else(|| {
                Error::malformed(
                    Operation::AudioPortsGet,
                    "the plugin has no port for an index below its count",
                )
            })
        }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.hint()
    }
}

impl<C: Main> ExactSizeIterator for AudioPortInfos<'_, '_, C> {}

impl<C: Main> FusedIterator for AudioPortInfos<'_, '_, C> {}
