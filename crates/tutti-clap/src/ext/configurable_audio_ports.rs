use std::ffi::{CString, c_void};
use std::marker::PhantomData;
use std::ptr;
use tutti_buffers::ChannelCount;

use clap_sys::ext::ambisonic::clap_ambisonic_config;
use clap_sys::ext::configurable_audio_ports::{
    CLAP_EXT_CONFIGURABLE_AUDIO_PORTS, CLAP_EXT_CONFIGURABLE_AUDIO_PORTS_COMPAT,
    clap_audio_port_configuration_request, clap_plugin_configurable_audio_ports,
};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::ext::ambisonic::AmbisonicConfig;
use crate::ext::audio_ports::{Direction, PortType};
use crate::ext::surround::SurroundChannel;
use crate::plugin::{Inactive, Main, PluginPtr};

/// What a request says about a port beyond its type (`port_details`): the channel map of a surround
/// port or the format of an ambisonic one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PortDetails<'a> {
    /// No details: a mono, stereo or other port.
    None,
    /// A surround port's channel map: one [`SurroundChannel`] id per
    /// channel.
    Surround(&'a [u8]),
    /// An ambisonic port's format.
    Ambisonic(AmbisonicConfig),
}

/// A request to configure one port (`clap_audio_port_configuration_request`).
///
/// `details` must match `port_type`, as the header casts `port_details` by it: a
/// [`Surround`](PortType::Surround) port has [`PortDetails::Surround`] with one id per channel, an
/// [`Ambisonic`](PortType::Ambisonic) port has [`PortDetails::Ambisonic`], any other port has
/// [`PortDetails::None`]. A [`PortType`] made from a name CLAP defines (`"surround"`, ...) is that
/// type. A mono port has one channel and a stereo port two; a surround map holds one distinct
/// [`SurroundChannel`] id per channel. The calls refuse a request that does not hold, with
/// [`ErrorKind::InvalidInput`], before the plugin is called.
///
/// Build one with [`new`](Self::new) and the `with_*` methods; the type is `#[non_exhaustive]`.
///
/// # Examples
///
/// ```
/// use tutti_clap::{Direction, PortType};
/// use tutti_clap::{ConfigurationRequest, PortDetails};
/// use tutti_clap::tutti_buffers::ChannelCount;
///
/// let map = [0, 1, 2, 3, 4, 5]; // FL FR FC LFE BL BR
/// let request = ConfigurationRequest::new(Direction::Output, 0, ChannelCount::from(6u16))
///     .with_port_type(PortType::Surround)
///     .with_details(PortDetails::Surround(&map));
/// assert_eq!(request.channel_count, ChannelCount::from(6u16));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConfigurationRequest<'a> {
    /// The port's direction.
    pub direction: Direction,
    /// The port's index.
    pub port_index: u32,
    /// The requested number of channels.
    pub channel_count: ChannelCount,
    /// The requested port type; `None` is unspecified.
    pub port_type: Option<PortType>,
    /// What `port_type` needs besides the channel count.
    pub details: PortDetails<'a>,
}

impl<'a> ConfigurationRequest<'a> {
    /// A request for `channel_count` channels on port `port_index` of `direction`, with no port
    /// type and no details.
    ///
    /// # Examples
    ///
    /// See [`ConfigurationRequest`] for an example.
    #[must_use]
    pub const fn new(direction: Direction, port_index: u32, channel_count: ChannelCount) -> Self {
        Self {
            direction,
            port_index,
            channel_count,
            port_type: None,
            details: PortDetails::None,
        }
    }

    /// The request with the port type `port_type`.
    ///
    /// # Examples
    ///
    /// See [`ConfigurationRequest`] for an example.
    #[must_use]
    pub fn with_port_type(mut self, port_type: PortType) -> Self {
        self.port_type = Some(port_type);
        self
    }

    /// The request with the port `details` the port type needs.
    ///
    /// # Examples
    ///
    /// See [`ConfigurationRequest`] for an example.
    #[must_use]
    pub fn with_details(mut self, details: PortDetails<'a>) -> Self {
        self.details = details;
        self
    }
}

/// The C requests of a slice, and the storage their pointers point into.
pub(crate) struct Built {
    pub(crate) requests: Vec<clap_audio_port_configuration_request>,
    _port_types: Vec<Option<CString>>,
    _ambisonic: Vec<clap_ambisonic_config>,
}

pub(crate) fn build(
    call: &'static str,
    requests: &[ConfigurationRequest<'_>],
) -> Result<Built, Error> {
    let invalid = |what| Error::new(ErrorKind::InvalidInput, call, what);
    let mut port_types = Vec::with_capacity(requests.len());
    let mut ambisonic = Vec::with_capacity(requests.len());
    let mut kinds = Vec::with_capacity(requests.len());
    for request in requests {
        let port_type = request.port_type.clone();
        match (&port_type, request.details) {
            (Some(PortType::Surround), PortDetails::Surround(map)) => {
                if map.len() != request.channel_count.count() {
                    return Err(invalid(
                        "a surround request needs one channel id per channel",
                    ));
                }
                let mut seen = 0u32;
                for &id in map {
                    if SurroundChannel::try_from(id).is_err() {
                        return Err(invalid("a surround map holds an id CLAP does not define"));
                    }
                    if seen & (1 << id) != 0 {
                        return Err(invalid("a surround map repeats a channel"));
                    }
                    seen |= 1 << id;
                }
            }
            (Some(PortType::Ambisonic), PortDetails::Ambisonic(config)) => {
                // The config's fields are enums: every value is in its CLAP range.
                ambisonic.push(config.to_c());
            }
            (Some(PortType::Surround | PortType::Ambisonic), _) => {
                return Err(invalid("the request's details do not match its port type"));
            }
            (_, PortDetails::None) => {
                if (port_type == Some(PortType::Mono)
                    && request.channel_count != ChannelCount::MONO)
                    || (port_type == Some(PortType::Stereo)
                        && request.channel_count != ChannelCount::STEREO)
                {
                    return Err(invalid("the channel count does not match the port type"));
                }
            }
            _ => return Err(invalid("the request's details do not match its port type")),
        }
        port_types.push(match &port_type {
            Some(PortType::Other(name)) => {
                Some(CString::new(name.as_str()).map_err(|_| invalid("a port type holds a NUL"))?)
            }
            _ => None,
        });
        kinds.push(port_type);
    }
    // `ambisonic` and `port_types` are complete: no push after this moves what a request points at (a
    // `CString`'s text is on the heap, so moving the vector does not move it either).
    let mut next_ambisonic = 0usize;
    let mut built = Vec::with_capacity(requests.len());
    for ((request, owned), kind) in requests.iter().zip(&port_types).zip(&kinds) {
        let port_type = match (kind, owned) {
            (_, Some(text)) => text.as_ptr(),
            (Some(known), None) => known.known().map_or(ptr::null(), |c| c.as_ptr()),
            (None, None) => ptr::null(),
        };
        let port_details: *const c_void = match request.details {
            PortDetails::None => ptr::null(),
            PortDetails::Surround(map) => map.as_ptr().cast(),
            PortDetails::Ambisonic(_) => {
                let at: *const clap_ambisonic_config = &ambisonic[next_ambisonic];
                next_ambisonic += 1;
                at.cast()
            }
        };
        built.push(clap_audio_port_configuration_request {
            is_input: request.direction.is_input(),
            port_index: request.port_index,
            channel_count: u32::from(request.channel_count),
            port_type,
            port_details,
        });
    }
    Ok(Built {
        requests: built,
        _port_types: port_types,
        _ambisonic: ambisonic,
    })
}

/// Asks a plugin for a channel layout of the app's choosing, such as a surround output.
///
/// Where [`PluginAudioPortsConfig`](crate::PluginAudioPortsConfig) picks from the plugin's list,
/// this names the channels wanted for each port. Ask for it with
/// [`Plugin::configurable_audio_ports`](crate::Plugin::configurable_audio_ports), which answers
/// `None` when the plugin takes no requests. This is `clap_plugin_configurable_audio_ports`; the
/// same ABI answers to the stable id and to its `_COMPAT` id.
///
/// # Examples
///
/// Asking whether a mono output would do, then applying it:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{ConfigurationRequest, Direction, PortType};
/// use tutti_clap::tutti_buffers::ChannelCount;
///
/// let ports = plugin.configurable_audio_ports().ok_or("no requests taken")?;
/// let mono = [ConfigurationRequest::new(Direction::Output, 0, ChannelCount::from(1u16))
///     .with_port_type(PortType::Mono)];
/// assert!(ports.can_apply_configuration(&mono)?);
/// ports.apply_configuration(&mono)?;
/// # Ok(())
/// # }
/// ```
///
/// Asking for stereo in and out:
///
/// ```no_run
/// use tutti_clap::{Direction, PortType};
/// use tutti_clap::ConfigurationRequest;
/// use tutti_clap::tutti_buffers::ChannelCount;
/// use tutti_clap::{Inactive, Plugin};
///
/// /// Asks the plugin to take a stereo main input and a stereo main output.
/// fn make_stereo(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_clap::Error> {
///     let Some(ports) = plugin.configurable_audio_ports() else {
///         return Ok(false);
///     };
///     let requests = [Direction::Input, Direction::Output]
///         .map(|direction| {
///             ConfigurationRequest::new(direction, 0, ChannelCount::STEREO)
///                 .with_port_type(PortType::Stereo)
///         });
///     if !ports.can_apply_configuration(&requests)? {
///         return Ok(false);
///     }
///     ports.apply_configuration(&requests)?;
///     Ok(true)
/// }
/// # let _ = make_stereo;
/// ```
///
/// # Using it
///
/// Here the app starts from the layout it needs (a track of six channels, an ambisonic bus) and
/// asks the plugin to adopt it: it is for a plugin that adapts to whatever surrounds it. A plugin
/// may offer both this and a list.
/// [`PluginAudioPortsActivation`](crate::PluginAudioPortsActivation) keeps the layout and switches
/// one port on or off.
///
/// 1. Describe each port to change as a [`ConfigurationRequest`].
/// 2. [`can_apply_configuration`](Self::can_apply_configuration) tests the requests together
///    without changing anything, and [`apply_configuration`](Self::apply_configuration) applies all
///    of them or none.
/// 3. Read the ports again with [`Plugin::audio_ports`](crate::Plugin::audio_ports) and activate.
///
/// The extension has no host side: the plugin never asks the host to apply anything.
///
/// # When a layout can be asked for
///
/// Both calls are `[main-thread & !active]`: the methods exist on the view of an [`Inactive`]
/// plugin.
///
/// # Specification
///
/// `configurable-audio-ports.h`.
#[derive(Debug)]
pub struct PluginConfigurableAudioPorts<'a, C> {
    view: View<'a, clap_plugin_configurable_audio_ports>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginConfigurableAudioPorts<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[
                    CLAP_EXT_CONFIGURABLE_AUDIO_PORTS,
                    CLAP_EXT_CONFIGURABLE_AUDIO_PORTS_COMPAT,
                ],
            )?,
            _context: PhantomData,
        })
    }
}

impl PluginConfigurableAudioPorts<'_, Inactive> {
    /// Whether the plugin can apply the requests together (`[main-thread & !active]`), without
    /// applying them.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before the plugin is called when a request is invalid (its
    /// details do not match its port type, a surround map has the wrong length, a port type holds a
    /// NUL) or there are more requests than a `u32` counts; [`ErrorKind::Malformed`] when the
    /// plugin has no `can_apply_configuration`.
    ///
    /// # Examples
    ///
    /// A layout the plugin cannot do answers `false`, and a request that contradicts itself is an
    /// error:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::{ConfigurationRequest, Direction, ErrorKind, PortType};
    /// use tutti_clap::tutti_buffers::ChannelCount;
    ///
    /// let ports = plugin.configurable_audio_ports().ok_or("no requests taken")?;
    /// let six = ChannelCount::from(6u16);
    /// let wide = [ConfigurationRequest::new(Direction::Output, 0, six)];
    /// assert!(!ports.can_apply_configuration(&wide)?);
    ///
    /// let wrong = [wide[0].clone().with_port_type(PortType::Stereo)];
    /// let error = ports.can_apply_configuration(&wrong);
    /// assert_eq!(error.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok(())
    /// # }
    /// ```
    pub fn can_apply_configuration(
        &self,
        requests: &[ConfigurationRequest<'_>],
    ) -> Result<bool, Error> {
        const CALL: &str = "check a port configuration";
        let built = build(CALL, requests)?;
        let count = u32::try_from(built.requests.len())
            .map_err(|_| Error::new(ErrorKind::InvalidInput, CALL, "too many requests"))?;
        let can = self.view.ext().can_apply_configuration.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                CALL,
                "the plugin has no can_apply_configuration",
            )
        })?;
        // SAFETY: the plugin's own function; the requests and what they point at live until it returns.
        Ok(unsafe { can(self.view.plugin(), built.requests.as_ptr(), count) })
    }

    /// Applies the requests together, or none (`[main-thread & !active]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before the plugin is called when a request's details do not
    /// match its port type, a mono or stereo port has the wrong channel count, a surround map's
    /// length is not the channel count, holds an id CLAP does not define or repeats a channel, a
    /// port type holds a NUL, or there are more requests than a `u32` counts;
    /// [`ErrorKind::Refused`] when the plugin does not apply them (its `apply_configuration`
    /// returned false); [`ErrorKind::Malformed`] when it has no `apply_configuration`.
    ///
    /// # Examples
    ///
    /// See [`PluginConfigurableAudioPorts`] for an example.
    pub fn apply_configuration(&self, requests: &[ConfigurationRequest<'_>]) -> Result<(), Error> {
        const CALL: &str = "apply a port configuration";
        let built = build(CALL, requests)?;
        let count = u32::try_from(built.requests.len())
            .map_err(|_| Error::new(ErrorKind::InvalidInput, CALL, "too many requests"))?;
        let refused = || {
            Error::new(
                ErrorKind::Refused,
                CALL,
                "the plugin refused the configuration",
            )
        };
        let apply = self.view.ext().apply_configuration.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                CALL,
                "the plugin has no apply_configuration",
            )
        })?;
        // SAFETY: the plugin's own function; the requests and what they point at live until it returns.
        if unsafe { apply(self.view.plugin(), built.requests.as_ptr(), count) } {
            Ok(())
        } else {
            Err(refused())
        }
    }
}
