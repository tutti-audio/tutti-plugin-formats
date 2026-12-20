//! `audio-ports-config.h`: the port configurations a plugin offers, and the host's rescan.
//!
//! A plugin whose port layout can change offers a list of named configurations ("Stereo", "5.1", ...), each
//! giving how many input and output ports it has and the main ports. The host picks one and the plugin switches
//! its ports to it. This is the plugin-driven way to change the layout: the plugin lists what it can be, and the
//! app selects. Its two siblings answer other questions:
//!
//! - [`configurable_audio_ports`](crate::ext::configurable_audio_ports): the app has a layout in mind (a track
//!   of six channels) and asks the plugin to take it, with no list.
//! - [`audio_ports_activation`](crate::ext::audio_ports_activation): the layout stays and a single port is
//!   switched on or off.
//!
//! # Selecting a configuration
//!
//! 1. [`Plugin::audio_ports_config`](crate::plugin::Plugin::audio_ports_config) answers `None` when the plugin
//!    has no configurations. The view of an [`Inactive`] plugin has [`configs`](PluginAudioPortsConfig::configs)
//!    and [`select`](PluginAudioPortsConfig::select); the scan and `select` are `[main-thread &
//!    plugin-deactivated]`, so the view of an active plugin has neither (the accessor still answers `Some`, and the
//!    view has no methods).
//! 2. [`select`](PluginAudioPortsConfig::select) one by its [`AudioPortsConfig::id`].
//! 3. Read the ports again with [`audio_ports`](crate::ext::audio_ports) before activating: the configuration
//!    gives the counts and the main ports, and the ports themselves are what the plugin now reports.
//!    [`PluginAudioPortsConfigInfo`] gives the exact ports of a configuration without selecting it, and the
//!    selected one ([`current_config`](PluginAudioPortsConfigInfo::current_config)).
//!
//! # What the plugin may ask of the host
//!
//! A plugin whose list changed calls `clap_host_audio_ports_config::rescan`. The host side exists only after
//! [`Host::with_extensions`](crate::host::Host::with_extensions) with [`HostExtensions::AUDIO_PORTS_CONFIG`]; the app's duty is
//! then to scan the list again once [`Notices::changed`](crate::host::Notices::changed) holds
//! [`Changed::AUDIO_PORTS_CONFIG`], while the plugin is inactive.
//!
//! [`HostExtensions::AUDIO_PORTS_CONFIG`]: crate::host::HostExtensions::AUDIO_PORTS_CONFIG
//! [`Changed::AUDIO_PORTS_CONFIG`]: crate::host::Changed::AUDIO_PORTS_CONFIG
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! /// Selects the first configuration with a stereo main output, if the plugin has one.
//! fn select_stereo(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_clap::Error> {
//!     let Some(configs) = plugin.audio_ports_config() else {
//!         return Ok(false);
//!     };
//!     for config in configs.configs() {
//!         let config = config?;
//!         if config.main_output.as_ref().is_some_and(|main| main.channel_count == 2) {
//!             configs.select(config.id)?;
//!             return Ok(true);
//!         }
//!     }
//!     Ok(false)
//! }
//! # let _ = select_stereo;
//! ```

use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::ptr;

use clap_sys::ext::audio_ports_config::{
    CLAP_EXT_AUDIO_PORTS_CONFIG, CLAP_EXT_AUDIO_PORTS_CONFIG_INFO,
    CLAP_EXT_AUDIO_PORTS_CONFIG_INFO_COMPAT, clap_audio_ports_config,
    clap_plugin_audio_ports_config, clap_plugin_audio_ports_config_info,
};

use crate::error::{Error, ErrorKind};
use crate::ext::audio_ports::{AudioPortInfo, Direction, EMPTY_INFO, PortType};
use crate::ext::{View, Walk, field};
use crate::id::Id;
use crate::plugin::{Inactive, Main, PluginPtr};

/// The main input or output of a configuration: its channel count and port type.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct MainPort {
    /// The main port's channel count.
    pub channel_count: u32,
    /// What it carries; `None` is unspecified.
    pub port_type: Option<PortType>,
}

/// A port configuration preset (`clap_audio_ports_config`): a name to show and the main ports.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct AudioPortsConfig {
    /// The configuration's id, which [`select`](PluginAudioPortsConfig::select) takes.
    pub id: Id,
    /// The displayable name.
    pub name: String,
    /// How many input ports it has.
    pub input_port_count: u32,
    /// How many output ports it has.
    pub output_port_count: u32,
    /// The main input, if it has one.
    pub main_input: Option<MainPort>,
    /// The main output, if it has one.
    pub main_output: Option<MainPort>,
}

/// The port configurations of a plugin (`clap_plugin_audio_ports_config`).
///
/// Taken with [`Plugin::audio_ports_config`](crate::plugin::Plugin::audio_ports_config). "The audio ports config
/// scan has to be done while the plugin is deactivated", and `select` is `[main-thread &
/// plugin-deactivated]`: the methods exist on the view of an [`Inactive`] plugin. See the [module](self).
#[derive(Debug)]
pub struct PluginAudioPortsConfig<'a, C> {
    view: View<'a, clap_plugin_audio_ports_config>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginAudioPortsConfig<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_AUDIO_PORTS_CONFIG])?,
            _context: PhantomData,
        })
    }
}

fn main_port(
    has: bool,
    channels: u32,
    raw: *const std::ffi::c_char,
) -> Result<Option<MainPort>, Error> {
    if !has {
        return Ok(None);
    }
    // SAFETY: the plugin's `port_type` is null or a NUL-terminated string it keeps for the call.
    let port_type = unsafe { PortType::read(raw) }.map_err(|_| {
        Error::malformed(
            "read an audio ports configuration",
            "a main port's type is not UTF-8",
        )
    })?;
    Ok(Some(MainPort {
        channel_count: channels,
        port_type,
    }))
}

impl<'a> PluginAudioPortsConfig<'a, Inactive> {
    /// The configurations in index order (`[main-thread]`), as owned copies.
    ///
    /// The iterator knows its length (CLAP's `count`, read once; 0 when the plugin has no `count`), is
    /// fused and clones.
    ///
    /// # Errors
    ///
    /// An item is an [`ErrorKind::Malformed`] error when the plugin has no `get` or answers false for an
    /// index below its count, an id is `CLAP_INVALID_ID`, or a string is not UTF-8.
    ///
    /// The walk continues after an `Err` item: the next item is still read, so a caller that wants every
    /// readable item skips the errors (`filter_map(Result::ok)`) instead of stopping at the first with `?`.
    #[must_use]
    pub fn configs(&self) -> Configs<'_, 'a> {
        let len = self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin()) }
        });
        Configs(Walk::new(self, len))
    }

    fn read(&self, index: u32) -> Result<AudioPortsConfig, Error> {
        let malformed = |what| Error::malformed("read an audio ports config", what);
        let get = self
            .view
            .ext()
            .get
            .ok_or_else(|| malformed("the plugin has no get for an index below its count"))?;
        let mut raw = clap_audio_ports_config {
            id: 0,
            name: [0; 256],
            input_port_count: 0,
            output_port_count: 0,
            has_main_input: false,
            main_input_channel_count: 0,
            main_input_port_type: ptr::null(),
            has_main_output: false,
            main_output_channel_count: 0,
            main_output_port_type: ptr::null(),
        };
        // SAFETY: the plugin's own function; `raw` is a writable `clap_audio_ports_config`.
        if !unsafe { get(self.view.plugin(), index, &raw mut raw) } {
            return Err(malformed(
                "the plugin has no configuration for an index below its count",
            ));
        }
        Ok(AudioPortsConfig {
            id: Id::new(raw.id)
                .ok_or_else(|| malformed("a configuration id is CLAP_INVALID_ID"))?,
            name: field(&raw.name).ok_or_else(|| malformed("a configuration name is not UTF-8"))?,
            input_port_count: raw.input_port_count,
            output_port_count: raw.output_port_count,
            main_input: main_port(
                raw.has_main_input,
                raw.main_input_channel_count,
                raw.main_input_port_type,
            )?,
            main_output: main_port(
                raw.has_main_output,
                raw.main_output_channel_count,
                raw.main_output_port_type,
            )?,
        })
    }

    /// Selects the configuration `id` (`[main-thread & plugin-deactivated]`); the ports are then to be
    /// scanned again with [`audio_ports`](crate::plugin::Plugin::audio_ports).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin could not apply it: its `select` returned false (an id it does
    /// not know, say); [`ErrorKind::Malformed`] when it has no `select`.
    pub fn select(&self, id: Id) -> Result<(), Error> {
        let refused = || {
            Error::new(
                ErrorKind::Refused,
                "select an audio ports configuration",
                "the plugin refused to select the configuration",
            )
        };
        let select = self.view.ext().select.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "select an audio ports configuration",
                "the plugin has no select",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread with the plugin deactivated (the view
        // exists only for an `Inactive` plugin).
        if unsafe { select(self.view.plugin(), id.get()) } {
            Ok(())
        } else {
            Err(refused())
        }
    }
}

/// The configurations of a [`PluginAudioPortsConfig`] view, in index order: see [`PluginAudioPortsConfig::configs`].
pub struct Configs<'v, 'a>(Walk<'v, PluginAudioPortsConfig<'a, Inactive>>);

impl Clone for Configs<'_, '_> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl fmt::Debug for Configs<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Configs").field(&self.0).finish()
    }
}

impl Iterator for Configs<'_, '_> {
    type Item = Result<AudioPortsConfig, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let (view, index) = self.0.step()?;
        Some(view.read(index))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.hint()
    }
}

impl ExactSizeIterator for Configs<'_, '_> {}

impl FusedIterator for Configs<'_, '_> {}

/// The exact port layout of each configuration (`clap_plugin_audio_ports_config_info`).
///
/// Taken with [`Plugin::audio_ports_config_info`](crate::plugin::Plugin::audio_ports_config_info); both calls
/// are `[main-thread]` and exist on the view of an [`Inactive`] or an [`Active`](crate::plugin::Active)
/// plugin. The same ABI answers to the stable id and to its `_COMPAT` id.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// use tutti_clap::ext::audio_ports::Direction;
///
/// fn selected_main_output(plugin: &mut Plugin<Inactive>) -> Result<Option<u32>, tutti_clap::Error> {
///     let Some(info) = plugin.audio_ports_config_info() else {
///         return Ok(None);
///     };
///     let Some(config) = info.current_config() else {
///         return Ok(None);
///     };
///     Ok(info.port(config, 0, Direction::Output).ok().map(|port| port.channel_count))
/// }
/// # let _ = selected_main_output;
/// ```
#[derive(Debug)]
pub struct PluginAudioPortsConfigInfo<'a, C> {
    view: View<'a, clap_plugin_audio_ports_config_info>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginAudioPortsConfigInfo<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[
                    CLAP_EXT_AUDIO_PORTS_CONFIG_INFO,
                    CLAP_EXT_AUDIO_PORTS_CONFIG_INFO_COMPAT,
                ],
            )?,
            _context: PhantomData,
        })
    }

    /// The id of the selected configuration (`[main-thread]`); `None` when the current layout is not one of
    /// the listed configurations (`CLAP_INVALID_ID`) or the plugin cannot say.
    #[must_use]
    pub fn current_config(&self) -> Option<Id> {
        let current = self.view.ext().current_config?;
        // SAFETY: the plugin's own function, with its pointer, on the main thread.
        Id::new(unsafe { current(self.view.plugin()) })
    }

    /// The port `port_index` of configuration `config_id` (`[main-thread]`), as
    /// [`PluginAudioPorts::port`](crate::ext::audio_ports::PluginAudioPorts::port) answers.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when the plugin has no such port; [`ErrorKind::Malformed`] when the plugin has no `get`, the port's id is `CLAP_INVALID_ID` or a string is
    /// not UTF-8.
    pub fn port(
        &self,
        config_id: Id,
        port_index: u32,
        direction: Direction,
    ) -> Result<AudioPortInfo, Error> {
        let Some(get) = self.view.ext().get else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "read an audio port of a configuration",
                "the plugin has no get",
            ));
        };
        let mut info = EMPTY_INFO;
        // SAFETY: the plugin's own function; `info` is a writable `clap_audio_port_info`.
        let found = unsafe {
            get(
                self.view.plugin(),
                config_id.get(),
                port_index,
                direction.is_input(),
                &raw mut info,
            )
        };
        if !found {
            return Err(Error::new(
                ErrorKind::NotFound,
                "read an audio port of a configuration",
                "the plugin has no such port",
            ));
        }
        AudioPortInfo::read(&info)
    }
}
