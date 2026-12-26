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

/// Adds and removes a plugin's ports, such as one more sidechain input the user asks for.
///
/// A *port* is one bundle of audio channels going into or out of a plugin. Ask for this with
/// [`Plugin::extensible_audio_ports`](crate::Plugin::extensible_audio_ports), which answers `None`
/// when the plugin's ports are fixed. This is `clap_plugin_extensible_audio_ports`, a draft.
///
/// # Examples
///
/// Adding a mono output and removing it again:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{Direction, PortDetails};
/// use tutti_clap::tutti_buffers::ChannelCount;
///
/// let mut ports = plugin.extensible_audio_ports().ok_or("fixed ports")?;
/// ports.add_port(Direction::Output, ChannelCount::MONO, None, PortDetails::None)?;
/// // The port list changed: read it again before processing.
/// ports.remove_port(Direction::Output, 1)?;
/// # Ok(())
/// # }
/// ```
///
/// Adding an input to a mixer plugin, then dropping its first:
///
/// ```no_run
/// use tutti_clap::{Direction, PortType};
/// use tutti_clap::PortDetails;
/// use tutti_clap::tutti_buffers::ChannelCount;
/// use tutti_clap::{Inactive, Plugin};
///
/// // Give a mixer plugin one more stereo input, then drop its first input.
/// fn grow(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
///     if let Some(mut ports) = plugin.extensible_audio_ports() {
///         ports.add_port(Direction::Input, ChannelCount::STEREO, Some(PortType::Stereo), PortDetails::None)?;
///         ports.remove_port(Direction::Input, 0)?;
///     }
///     Ok(())
/// }
/// # let _ = grow;
/// ```
///
/// # Using it
///
/// It is for a plugin whose port list is not fixed, such as a mixer or a modular rack that grows an
/// input per source.
///
/// 1. [`add_port`](Self::add_port) appends a port, or [`remove_port`](Self::remove_port) removes
///    the one at an index. The port a call describes has the fields of a
///    [`ConfigurationRequest`] bar the index.
/// 2. Read the plugin's ports again with [`Plugin::audio_ports`](crate::Plugin::audio_ports) before
///    the next activation; [`Plugin::activate`](crate::Plugin::activate) reads them too.
///
/// # When ports can change
///
/// Both calls are `[main-thread & !active]`: they exist on the view of an [`Inactive`] plugin only,
/// and the view is `!Send` and `!Sync` like every view.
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
///
/// # Specification
///
/// `extensible-audio-ports.h` (draft, `clap.extensible-audio-ports/1`).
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
    /// `port_type` and `details` follow [`ConfigurationRequest`]: a surround port has a map of one
    /// distinct id per channel, an ambisonic port a config, any other port no details. A `None`
    /// type passes no type to the plugin. After `Ok` the plugin's port list has changed: read it
    /// again.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when `details` does not match
    /// `port_type`, a surround map is not one distinct CLAP channel id per channel, a mono or
    /// stereo port has the wrong channel count, or the type holds a NUL; [`ErrorKind::Refused`]
    /// when the plugin returns false; [`ErrorKind::Malformed`] when it has no `add_port`.
    ///
    /// # Examples
    ///
    /// See [`PluginExtensibleAudioPorts`] for an example.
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

    /// Asks the plugin to remove the port at `index` of `direction` (`[main-thread & !active]`).
    /// After `Ok` the plugin's port list has changed: read it again.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false (an index it does not have, or a port
    /// it keeps); [`ErrorKind::Malformed`] when it has no `remove_port`.
    ///
    /// # Examples
    ///
    /// See [`PluginExtensibleAudioPorts`] for an example.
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
