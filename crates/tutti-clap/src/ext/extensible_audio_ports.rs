use std::marker::PhantomData;

use clap_sys::ext::draft::extensible_audio_ports::{
    CLAP_EXT_EXTENSIBLE_AUDIO_PORTS, clap_plugin_extensible_audio_ports,
};
use tutti_buffers::ChannelCount;

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::ext::audio_ports::{Direction, PortType};
use crate::ext::configurable_audio_ports::{ConfigurationRequest, PortDetails, build};
use crate::host_state::HostState;
use crate::plugin::{Inactive, Main, PluginPtr};

/// The plugin's extensible audio ports (`clap_plugin_extensible_audio_ports`); the module page has the
/// how-to.
///
/// Both calls are `[main-thread & !active]`: they exist on the view of an [`Inactive`] plugin only, and
/// the view is `!Send` and `!Sync` like every view.
///
/// ```compile_fail,E0599
/// # use tutti_clap::{Active, Plugin};
/// # use tutti_clap::Direction;
/// # use tutti_clap::PortDetails;
/// # use tutti_clap::tutti_buffers::ChannelCount;
/// fn add(plugin: &mut Plugin<Active>) {
///     let mut ports = plugin.extensible_audio_ports().unwrap();
///     let _ = ports.add_port(Direction::Input, ChannelCount::STEREO, None, PortDetails::None);
/// }
/// ```
#[derive(Debug)]
pub struct PluginExtensibleAudioPorts<'a, C> {
    view: View<'a, clap_plugin_extensible_audio_ports>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<'a, C: Main> PluginExtensibleAudioPorts<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_EXTENSIBLE_AUDIO_PORTS])?,
            host_state,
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
    /// # use tutti_clap::Direction;
    /// # use tutti_clap::PortDetails;
    /// use tutti_clap::tutti_buffers::ChannelCount;
    /// # use tutti_clap::{Inactive, Plugin};
    /// fn add_mono_output(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    ///     let Some(mut ports) = plugin.extensible_audio_ports() else { return Ok(()) };
    ///     ports.add_port(Direction::Output, ChannelCount::MONO, None, PortDetails::None)
    /// }
    /// # let _ = add_mono_output;
    /// ```
    pub fn add_port(
        &mut self,
        direction: Direction,
        channel_count: ChannelCount,
        port_type: Option<PortType>,
        details: PortDetails<'_>,
    ) -> Result<(), Error> {
        let request = ConfigurationRequest {
            direction,
            port_index: 0,
            channel_count,
            port_type,
            details,
        };
        const CALL: &str = "add an audio port";
        let built = build(CALL, std::slice::from_ref(&request))?;
        let refused = || {
            Error::new(
                ErrorKind::Refused,
                CALL,
                "the plugin refused to add the port",
            )
        };
        let add =
            self.view.ext().add_port.ok_or_else(|| {
                Error::new(ErrorKind::Malformed, CALL, "the plugin has no add_port")
            })?;
        let c = built.requests.first().ok_or_else(refused)?;
        // SAFETY: the plugin's own function; the type and details pointers live in `built` until it returns.
        let done = unsafe {
            add(
                self.view.plugin(),
                direction.is_input(),
                u32::from(channel_count),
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
                ErrorKind::Refused,
                "remove an audio port",
                "the plugin refused to remove the port",
            )
        };
        let remove = self.view.ext().remove_port.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "remove an audio port",
                "the plugin has no remove_port",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread of an inactive plugin.
        if unsafe { remove(self.view.plugin(), direction.is_input(), index) } {
            self.host_state.ports_off.lock().remove(direction, index);
            Ok(())
        } else {
            Err(refused())
        }
    }
}
