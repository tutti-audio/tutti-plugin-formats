//! `extensible-audio-ports.h` (draft, `clap.extensible-audio-ports/1`): the host adds and removes audio ports.

use std::marker::PhantomData;

use clap_sys::ext::draft::extensible_audio_ports::{
    CLAP_EXT_EXTENSIBLE_AUDIO_PORTS, clap_plugin_extensible_audio_ports,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::ext::audio_ports::{Direction, PortType};
use crate::ext::configurable_audio_ports::{ConfigurationRequest, PortDetails, build};
use crate::plugin::{Inactive, Main, PluginPtr};

/// The plugin's extensible audio ports (`clap_plugin_extensible_audio_ports`).
///
/// Both calls are `[main-thread & !active]`: they exist on the view of an [`Inactive`] plugin only.
///
/// ```compile_fail,E0599
/// # use tutti_clap::plugin::{Active, Plugin};
/// # use tutti_clap::ext::audio_ports::Direction;
/// # use tutti_clap::ext::configurable_audio_ports::PortDetails;
/// fn add(plugin: &mut Plugin<Active>) {
///     let _ = plugin.extensible_audio_ports().unwrap().add_port(Direction::Input, 2, None, PortDetails::None);
/// }
/// ```
#[derive(Debug)]
pub struct PluginExtensibleAudioPorts<'a, C> {
    view: View<'a, clap_plugin_extensible_audio_ports>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginExtensibleAudioPorts<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_EXTENSIBLE_AUDIO_PORTS])?,
            _context: PhantomData,
        })
    }
}

impl PluginExtensibleAudioPorts<'_, Inactive> {
    /// Asks the plugin to add a port at the end of its list (`[main-thread & !active]`).
    ///
    /// `port_type` and `details` follow
    /// [`ConfigurationRequest`]: a surround port
    /// has a map of one id per channel, an ambisonic port a config, any other port no details.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when `details` does not match `port_type`,
    /// a surround map is not one distinct id per channel, or the type holds a NUL;
    /// [`ErrorKind::Refused`] when the plugin refuses.
    pub fn add_port(
        &mut self,
        direction: Direction,
        channel_count: u32,
        port_type: Option<PortType>,
        details: PortDetails<'_>,
    ) -> Result<(), Error> {
        let operation = Operation::ExtensibleAudioPortsAddPort;
        let request = ConfigurationRequest {
            direction,
            port_index: 0,
            channel_count,
            port_type,
            details,
        };
        let built = build(std::slice::from_ref(&request), operation)?;
        let refused = || {
            Error::new(
                operation,
                ErrorKind::Refused,
                "the plugin refused to add the port",
            )
        };
        let add = self.view.ext().add_port.ok_or_else(|| {
            Error::new(
                operation,
                ErrorKind::Malformed,
                "the plugin has no add_port",
            )
        })?;
        let c = built.requests.first().ok_or_else(refused)?;
        // SAFETY: the plugin's own function; the type and details pointers live in `built` until it returns.
        let done = unsafe {
            add(
                self.view.plugin(),
                direction.is_input(),
                channel_count,
                c.port_type,
                c.port_details,
            )
        };
        if done { Ok(()) } else { Err(refused()) }
    }

    /// Asks the plugin to remove the port at `index` of `direction` (`[main-thread & !active]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin refuses; [`ErrorKind::Malformed`] when it has no `remove_port`.
    pub fn remove_port(&mut self, direction: Direction, index: u32) -> Result<(), Error> {
        let refused = || {
            Error::new(
                Operation::ExtensibleAudioPortsRemovePort,
                ErrorKind::Refused,
                "the plugin refused to remove the port",
            )
        };
        let remove = self.view.ext().remove_port.ok_or_else(|| {
            Error::new(
                Operation::ExtensibleAudioPortsRemovePort,
                ErrorKind::Malformed,
                "the plugin has no remove_port",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread of an inactive plugin.
        if unsafe { remove(self.view.plugin(), direction.is_input(), index) } {
            Ok(())
        } else {
            Err(refused())
        }
    }
}
