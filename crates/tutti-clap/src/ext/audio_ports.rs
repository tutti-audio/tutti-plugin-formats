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
use tutti_buffers::ChannelCount;

use crate::error::{Error, ErrorKind};
use crate::ext::{View, Walk, field};
use crate::id::Id;
use crate::plugin::Main;

/// Whether a port takes audio in or gives it out (`is_input`).
///
/// A port id is unique within one direction only, so a port is named by its direction and id.
///
/// # Examples
///
/// ```
/// use tutti_clap::Direction;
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
    ///
    /// # Examples
    ///
    /// See [`Direction`] for an example.
    #[must_use]
    pub fn is_input(self) -> bool {
        self == Direction::Input
    }
}

/// What a port carries (`clap_audio_port_info::port_type`): a name CLAP defines, or another
/// extension's own.
///
/// # Examples
///
/// ```
/// use tutti_clap::PortType;
///
/// assert_eq!(PortType::Stereo.as_str(), "stereo");
/// assert_eq!(PortType::Stereo.to_string(), "stereo");
/// assert_eq!(PortType::from("surround"), PortType::Surround);
/// assert_eq!(PortType::from("vendor.quad").as_str(), "vendor.quad");
/// assert!(matches!(PortType::from("vendor.quad"), PortType::Other(_)));
/// ```
///
/// One name is one value: [`From<&str>`] is the only way to make an [`Other`](Self::Other), so it
/// never holds a name CLAP defines, and `Eq` and `Hash` agree with the name. `Display` and
/// `AsRef<str>` give the name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PortType {
    /// `CLAP_PORT_MONO`.
    Mono,
    /// `CLAP_PORT_STEREO`.
    Stereo,
    /// `CLAP_PORT_SURROUND` (the [`surround`](crate::PluginSurround) extension reads its
    /// channels).
    Surround,
    /// `CLAP_PORT_AMBISONIC` (the [`ambisonic`](crate::PluginAmbisonic) extension reads its
    /// format).
    Ambisonic,
    /// Another extension's port type, a name CLAP does not define.
    Other(UnknownPortType),
}

/// A port type name CLAP does not define: made only by [`PortType::from`], so it never holds a name
/// the other variants spell.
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

/// Read through [`From<&str>`], so a name CLAP defines is its own variant and one name is one
/// value.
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
        /// The main audio input or output: there is at most one of each.
        /// [`ports`](PluginAudioPorts::ports) refuses a second main port of a direction as
        /// malformed; [`port`](PluginAudioPorts::port) reads one port and cannot see the others.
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
    /// [offers](Host::with_audio_ports) the ones it performs, and the ones a plugin asked for
    /// arrive in [`Notices::audio_ports`](Notices::audio_ports).
    ///
    /// Every flag but [`NAMES`](Self::NAMES) needs the plugin deactivated: the app deactivates it,
    /// reads the ports again and activates it again.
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

/// One audio port (`clap_audio_port_info`), an owned copy of what the plugin wrote.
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
    pub channel_count: ChannelCount,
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
    /// Whether a port is active before the host has said anything: "Audio ports are initially in
    /// the active state after creating the plugin instance" (audio-ports-activation.h).
    pub const DEFAULT_ACTIVE: bool = true;

    /// Reads what the plugin wrote; [`ErrorKind::Malformed`] when the id is `CLAP_INVALID_ID`, a
    /// string is not UTF-8 or the port has more channels than a [`ChannelCount`] holds.
    pub(crate) fn read(raw: &clap_audio_port_info) -> Result<AudioPortInfo, Error> {
        let malformed = |what| Error::malformed("read an audio port", what);
        // SAFETY: a plugin's `port_type` is null or a NUL-terminated string it keeps for the call.
        let port_type = unsafe { PortType::read(raw.port_type) }
            .map_err(|_| malformed("a port type is not UTF-8"))?;
        Ok(AudioPortInfo {
            id: Id::new(raw.id).ok_or_else(|| malformed("a port id is CLAP_INVALID_ID"))?,
            name: field(&raw.name).ok_or_else(|| malformed("a port name is not UTF-8"))?,
            flags: AudioPortFlags::from_bits_retain(raw.flags),
            channel_count: ChannelCount::try_from(raw.channel_count)
                .map_err(|_| malformed("a port has more channels than a host can hold"))?,
            port_type,
            in_place_pair: Id::new(raw.in_place_pair),
        })
    }
}

/// The inputs and outputs of a plugin, such as a main stereo pair or a sidechain.
///
/// A *port* is one bundle of audio channels going into or out of a plugin. An app's mixer routes to
/// ports, and shows their names. Ask for them with
/// [`Plugin::audio_ports`](crate::Plugin::audio_ports), which answers `None` when the plugin has no
/// audio ports.
///
/// # Examples
///
/// Reading what a stereo effect takes in and gives out:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{Direction, PortType};
///
/// let ports = plugin.audio_ports().ok_or("no audio ports")?;
/// let input = ports.port(0, Direction::Input)?;
/// let output = ports.port(0, Direction::Output)?;
/// assert_eq!(input.channel_count.count(), 2);
/// assert_eq!(output.port_type, Some(PortType::Stereo));
/// // The two may share one buffer, for in-place processing.
/// assert_eq!(input.in_place_pair, Some(output.id));
/// # Ok(())
/// # }
/// ```
///
/// `process` takes one buffer per active port, in port order (every port is active unless switched
/// off), planar, with the port's channel count. The scan feeds the buffers like this:
///
/// ```no_run
/// use tutti_clap::Direction;
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::tutti_buffers::ChannelCount;
///
/// /// One planar buffer of silence per output port, sized for `frames` frames per channel.
/// fn output_buffers(
///     plugin: &mut Plugin<Inactive>,
///     frames: usize,
/// ) -> Result<Vec<(ChannelCount, Vec<f32>)>, Box<dyn std::error::Error>> {
///     let Some(ports) = plugin.audio_ports() else {
///         return Ok(Vec::new());
///     };
///     ports
///         .ports(Direction::Output)
///         .map(|port| {
///             let channels = port?.channel_count;
///             Ok((channels, vec![0.0; channels.count() * frames]))
///         })
///         .collect()
/// }
/// // Each buffer is then `PlanesMut::new(&mut data, channels)` in an `AudioBufferMut::from`.
/// # let _ = output_buffers;
/// ```
///
/// [`examples/clap_offline_render.rs`](https://github.com/tutti-audio/tutti-plugin-formats/blob/main/crates/tutti-clap/examples/clap_offline_render.rs)
/// does this for inputs and outputs.
///
/// Printing every port:
///
/// ```no_run
/// use tutti_clap::Direction;
/// use tutti_clap::{Inactive, Plugin};
///
/// fn print_ports(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
///     let Some(ports) = plugin.audio_ports() else {
///         println!("no audio ports");
///         return Ok(());
///     };
///     for direction in [Direction::Input, Direction::Output] {
///         for port in ports.ports(direction) {
///             let port = port?;
///             println!(
///                 "{direction} {}: {} ({} ch, {:?}, in place with {:?})",
///                 port.id, port.name, port.channel_count.count(), port.port_type, port.in_place_pair,
///             );
///         }
///     }
///     Ok(())
/// }
/// # let _ = print_ports;
/// ```
///
/// # Using it
///
/// A port has an id, a name, a channel count, a [type](PortType) and [flags](AudioPortFlags), and
/// may name a port of the other direction whose buffer it can share. [`ports`](Self::ports) and
/// [`port`](Self::port) both copy: nothing borrows the plugin afterwards.
/// [Activation](crate::Plugin::activate) reads the ports itself and checks every `process` call's
/// buffers against them. So the layout the app activates with is the layout the plugin described at
/// that moment.
///
/// # Port types and in-place pairs
///
/// [`AudioPortInfo::port_type`] is [`PortType::Mono`] or [`PortType::Stereo`] for one or two
/// channels. It is [`PortType::Surround`] or [`PortType::Ambisonic`] for the ports whose channel
/// layout comes from the [`PluginSurround`](crate::PluginSurround) and
/// [`PluginAmbisonic`](crate::PluginAmbisonic) extensions. `None` is "unspecified": arbitrary
/// audio. A name CLAP does not define reads as [`PortType::Other`].
///
/// [`Plugin::port_channel_map`](crate::Plugin::port_channel_map) puts the port type and what the
/// extensions say together as a [`ChannelMap`](tutti_buffers::ChannelMap), and
/// [`ConfigurationRequest::from_channel_map`](crate::ConfigurationRequest::from_channel_map) asks
/// for one. [`AudioPortInfo::channel_map`] and
/// [`MainPort::channel_map`](crate::MainPort::channel_map) say it from the port type alone, which
/// also works for a port of a configuration the plugin does not have selected.
///
/// [`AudioPortInfo::in_place_pair`] names the port of the other direction whose buffer this port
/// may share (`None` is `CLAP_INVALID_ID`: no sharing), so a plugin that can process in place says
/// so there. A port's id may overlap between the two directions, so a port is named by its
/// [`Direction`] and its id.
///
/// # What the host must do
///
/// A plugin tells the host its ports changed with `clap_host_audio_ports::rescan`. The host side
/// exists only when the app offers it: [`Host::with_audio_ports`](crate::Host::with_audio_ports)
/// takes the [`AudioPortsRescan`] flags the app performs, and `is_rescan_flag_supported` answers
/// for exactly those. Without the offer the plugin finds no `clap.audio-ports` host extension.
///
/// The app's duty after an offer: when [`Notices::audio_ports`](crate::Notices::audio_ports) is not
/// empty after [`Plugin::take_notices`](crate::Plugin::take_notices), read the ports again. For
/// [`NAMES`](AudioPortsRescan::NAMES) alone that is a read on the live plugin. For any other flag
/// the app [deactivates](crate::Plugin::deactivate) the plugin, reads the ports, and activates it
/// again. The flags come exactly as the plugin sent them, so a flag the app did not offer can still
/// appear.
///
/// # When the ports can be read
///
/// The methods exist for an [`Inactive`](crate::Inactive) or an [`Active`](crate::Active) plugin,
/// and every one is `[main-thread]`. The view is `!Send` and `!Sync`. "The audio ports scan has to
/// be done while the plugin is deactivated" (audio-ports.h). The plugin may still rename its ports
/// while it is active ([`AudioPortsRescan::NAMES`]), and the app reads the names right away. Only
/// the app's use of what it reads (a new activation, a new port layout) waits for the plugin to be
/// inactive.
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
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`),
    /// is fused and clones. [`port`](Self::port) reads one port by its index, the index `process`
    /// names it by.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error when the plugin has no `get` or answers false
    /// for an index below its count, a port's id is `CLAP_INVALID_ID`, a string is not UTF-8, a
    /// port has more than `u16::MAX` channels, or the port is a second one flagged
    /// [`IS_MAIN`](AudioPortFlags::IS_MAIN) in this direction (audio-ports.h: at most one main port
    /// per direction). The walk continues after an error.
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
    /// use tutti_clap::Direction;
    ///
    /// let ports = plugin.audio_ports().ok_or("no audio ports")?;
    /// assert_eq!(ports.ports(Direction::Input).len(), 1);
    /// for port in ports.ports(Direction::Output) {
    ///     assert_eq!(port?.name, "p");
    /// }
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    pub fn ports(&self, direction: Direction) -> AudioPortInfos<'_, 'a, C> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin(), direction.is_input()) }
        });
        AudioPortInfos {
            walk: Walk::new(self, len, "read an audio port"),
            direction,
            main_seen: false,
        }
    }

    /// Returns the port `index` in one direction (`[main-thread]`).
    ///
    /// `index` is the position `process` names the port by, not [`AudioPortInfo::id`].
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotFound`] when the plugin has no such port. Returns
    /// [`ErrorKind::Malformed`] when the plugin has no `get`, the port's id is `CLAP_INVALID_ID`, a
    /// string is not UTF-8 or the port has more than `u16::MAX` channels.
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
    /// use tutti_clap::{Direction, ErrorKind};
    ///
    /// let ports = plugin.audio_ports().ok_or("no audio ports")?;
    /// assert_eq!(ports.port(0, Direction::Input)?.id.get(), 10);
    /// let none = ports.port(1, Direction::Input);
    /// assert_eq!(none.unwrap_err().kind(), ErrorKind::NotFound);
    /// # Ok(())
    /// # }
    /// ```
    pub fn port(&self, index: u32, direction: Direction) -> Result<AudioPortInfo, Error> {
        let not_found = || {
            Error::new(
                ErrorKind::NotFound,
                "read an audio port",
                "the plugin has no such port",
            )
        };
        let get = self
            .view
            .ext()
            .get
            .ok_or_else(|| Error::malformed("read an audio port", "the plugin has no get"))?;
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
        if !found {
            return Err(not_found());
        }
        AudioPortInfo::read(&info)
    }
}

/// The ports of a [`PluginAudioPorts`] view in one direction, in index order: see
/// [`PluginAudioPorts::ports`].
pub struct AudioPortInfos<'v, 'a, C> {
    walk: Walk<'v, PluginAudioPorts<'a, C>>,
    direction: Direction,
    /// Whether a port flagged main was read: a second one is malformed.
    main_seen: bool,
}

impl<C> Clone for AudioPortInfos<'_, '_, C> {
    fn clone(&self) -> Self {
        Self {
            walk: self.walk.clone(),
            direction: self.direction,
            main_seen: self.main_seen,
        }
    }
}

impl<C> fmt::Debug for AudioPortInfos<'_, '_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("AudioPortInfos")
            .field(&self.walk)
            .field(&self.direction)
            .finish()
    }
}

/// A port missing below the plugin's own count is the plugin's fault, not an absent index.
fn below_count(error: Error) -> Error {
    if error.kind() == ErrorKind::NotFound {
        Error::malformed(
            "read an audio port",
            "the plugin has no port for an index below its count",
        )
    } else {
        error
    }
}

impl<C: Main> Iterator for AudioPortInfos<'_, '_, C> {
    type Item = Result<AudioPortInfo, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.walk.step()?;
        let main_seen = &mut self.main_seen;
        Some(index.and_then(|index| {
            view.port(index, self.direction)
                .map_err(below_count)
                .and_then(|port| {
                    if port.flags.contains(AudioPortFlags::IS_MAIN) {
                        if *main_seen {
                            return Err(Error::malformed(
                                "read an audio port",
                                "the plugin flags a second main port in one direction",
                            ));
                        }
                        *main_seen = true;
                    }
                    Ok(port)
                })
        }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.walk.hint()
    }
}

impl<C: Main> ExactSizeIterator for AudioPortInfos<'_, '_, C> {}

impl<C: Main> FusedIterator for AudioPortInfos<'_, '_, C> {}
