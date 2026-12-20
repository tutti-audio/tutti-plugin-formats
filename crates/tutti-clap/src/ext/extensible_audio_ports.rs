//! `extensible-audio-ports.h` (draft, `clap.extensible-audio-ports/1`): the host adds and removes audio ports.
//!
//! A plugin whose port list is not fixed, such as a mixer or a modular rack that grows an input per
//! source, offers this extension. The host asks it to append a port or to drop one, and the plugin
//! answers with whether it did. This is a draft: it may change in any CLAP release.
//!
//! # Using it
//!
//! 1. Take the view from an inactive plugin with
//!    [`Plugin::extensible_audio_ports`](crate::plugin::Plugin::extensible_audio_ports): `None` when the
//!    plugin does not have the extension. The view exists for a [`Plugin<Inactive>`](crate::plugin::Plugin)
//!    only; both calls are `[main-thread & !active]`, so the activation is the app's to end first.
//! 2. [`add_port`](PluginExtensibleAudioPorts::add_port) appends a port, or
//!    [`remove_port`](PluginExtensibleAudioPorts::remove_port) removes the one at an index.
//! 3. Read the plugin's ports again with [`Plugin::audio_ports`](crate::plugin::Plugin::audio_ports)
//!    before the next activation; [`Plugin::activate`](crate::plugin::Plugin::activate) reads them too.
//!
//! The port a call describes has the fields of a [`ConfigurationRequest`] bar the index: a direction, a
//! channel count, an optional [`PortType`] and the [`PortDetails`] that type needs (a surround port's
//! channel map, an ambisonic port's format, nothing for the rest).
//!
//! # Errors
//!
//! A plugin that declines a call is [`ErrorKind::Refused`]; one that lacks the function the extension
//! promises is [`ErrorKind::Malformed`]; an argument that breaks a rule is [`ErrorKind::InvalidInput`]
//! and the plugin is not called. The methods list their own kinds.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::ext::audio_ports::{Direction, PortType};
//! use tutti_clap::ext::configurable_audio_ports::PortDetails;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! // Give a mixer plugin one more stereo input, then drop its first input.
//! fn grow(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
//!     if let Some(mut ports) = plugin.extensible_audio_ports() {
//!         ports.add_port(Direction::Input, 2, Some(PortType::Stereo), PortDetails::None)?;
//!         ports.remove_port(Direction::Input, 0)?;
//!     }
//!     Ok(())
//! }
//! # let _ = grow;
//! ```

use std::marker::PhantomData;

use clap_sys::ext::draft::extensible_audio_ports::{
    CLAP_EXT_EXTENSIBLE_AUDIO_PORTS, clap_plugin_extensible_audio_ports,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::ext::audio_ports::{Direction, PortType};
use crate::ext::configurable_audio_ports::{ConfigurationRequest, PortDetails, build};
use crate::plugin::{Inactive, Main, PluginPtr};

/// The plugin's extensible audio ports (`clap_plugin_extensible_audio_ports`); the module page has the
/// how-to.
///
/// Both calls are `[main-thread & !active]`: they exist on the view of an [`Inactive`] plugin only, and
/// the view is `!Send` and `!Sync` like every view.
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
    /// `port_type` and `details` follow [`ConfigurationRequest`]: a surround port has a map of one distinct
    /// id per channel, an ambisonic port a config, any other port no details. A `None` type passes no type
    /// to the plugin. After `Ok` the plugin's port list has changed: read it again.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when `details` does not match `port_type`,
    /// a surround map is not one distinct CLAP channel id per channel, a mono or stereo port has the wrong
    /// channel count, or the type holds a NUL; [`ErrorKind::Refused`] when the plugin returns false;
    /// [`ErrorKind::Malformed`] when it has no `add_port`.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_clap::ext::audio_ports::Direction;
    /// # use tutti_clap::ext::configurable_audio_ports::PortDetails;
    /// # use tutti_clap::plugin::{Inactive, Plugin};
    /// fn add_mono_output(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    ///     let Some(mut ports) = plugin.extensible_audio_ports() else { return Ok(()) };
    ///     ports.add_port(Direction::Output, 1, None, PortDetails::None)
    /// }
    /// # let _ = add_mono_output;
    /// ```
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

    /// Asks the plugin to remove the port at `index` of `direction` (`[main-thread & !active]`). After
    /// `Ok` the plugin's port list has changed: read it again.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false (an index it does not have, or a port it keeps);
    /// [`ErrorKind::Malformed`] when it has no `remove_port`.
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
