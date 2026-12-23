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

/// What a request says about a port beyond its type (`port_details`): the channel map of a surround port or the
/// format of an ambisonic one.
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
/// [`PortDetails::None`]. A [`PortType`] made from a name CLAP defines (`"surround"`, ...) is that type. A mono
/// port has one channel and a stereo port two; a surround map holds one distinct [`SurroundChannel`] id per
/// channel. The calls refuse a request that does not hold, with [`ErrorKind::InvalidInput`], before the plugin
/// is called.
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
    /// A request for `channel_count` channels on port `port_index` of `direction`, with no port type and no
    /// details.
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
    #[must_use]
    pub fn with_port_type(mut self, port_type: PortType) -> Self {
        self.port_type = Some(port_type);
        self
    }

    /// The request with the port `details` the port type needs.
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

/// Pushing a port configuration to a plugin (`clap_plugin_configurable_audio_ports`).
///
/// Taken with [`Plugin::configurable_audio_ports`](crate::Plugin::configurable_audio_ports). Both
/// calls are `[main-thread & !active]`: the methods exist on the view of an [`Inactive`] plugin. The same ABI
/// answers to the stable id and to its `_COMPAT` id. See the module for the flow.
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
    /// Whether the plugin can apply the requests together (`[main-thread & !active]`), without applying them.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before the plugin is called when a request is invalid (its details do not
    /// match its port type, a surround map has the wrong length, a port type holds a NUL) or there are more
    /// requests than a `u32` counts; [`ErrorKind::Malformed`] when the plugin has no
    /// `can_apply_configuration`.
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
    /// [`ErrorKind::InvalidInput`] before the plugin is called when a request's details do not match its
    /// port type, a mono or stereo port has the wrong channel count, a surround map's length is not the
    /// channel count, holds an id CLAP does not define or repeats a channel, a port type holds a NUL, or
    /// there are more requests than a `u32` counts;
    /// [`ErrorKind::Refused`] when the plugin does not apply them (its `apply_configuration` returned false);
    /// [`ErrorKind::Malformed`] when it has no `apply_configuration`.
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
