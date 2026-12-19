//! `audio-ports-config.h`: the port configurations a plugin offers, and the host's rescan.

use std::marker::PhantomData;
use std::ptr;

use clap_sys::ext::audio_ports_config::{
    CLAP_EXT_AUDIO_PORTS_CONFIG, CLAP_EXT_AUDIO_PORTS_CONFIG_INFO,
    CLAP_EXT_AUDIO_PORTS_CONFIG_INFO_COMPAT, clap_audio_ports_config,
    clap_plugin_audio_ports_config, clap_plugin_audio_ports_config_info,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::audio_ports::{AudioPortInfo, Direction, EMPTY_INFO, PortType};
use crate::ext::{View, field};
use crate::id::Id;
use crate::plugin::{Inactive, Main, PluginPtr};

/// The main input or output of a configuration.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MainPort {
    /// The main port's channel count.
    pub channel_count: u32,
    /// What it carries; `None` is unspecified.
    pub port_type: Option<PortType>,
}

/// A port configuration preset (`clap_audio_ports_config`): a name to show and the main ports.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
/// "The audio ports config scan has to be done while the plugin is deactivated", and `select` is
/// `[main-thread & plugin-deactivated]`: the methods exist on the view of an [`Inactive`] plugin.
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

fn main_port(has: bool, channels: u32, raw: *const std::ffi::c_char) -> Option<Option<MainPort>> {
    if !has {
        return Some(None);
    }
    // SAFETY: the plugin's `port_type` is null or a NUL-terminated string it keeps for the call.
    let port_type = unsafe { PortType::read(raw) }.ok()?;
    Some(Some(MainPort {
        channel_count: channels,
        port_type,
    }))
}

impl PluginAudioPortsConfig<'_, Inactive> {
    /// The number of configurations (`[main-thread]`); 0 when the plugin has no `count`.
    #[must_use]
    pub fn count(&self) -> u32 {
        self.view.ext().count.map_or(0, |count| {
            // SAFETY: the plugin's own function, with its pointer, on the main thread.
            unsafe { count(self.view.plugin()) }
        })
    }

    /// The configuration `index`; `None` when there is none or the answer breaks a rule (an id of
    /// `CLAP_INVALID_ID`, a string that is not UTF-8).
    #[must_use]
    pub fn get(&self, index: u32) -> Option<AudioPortsConfig> {
        let get = self.view.ext().get?;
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
            return None;
        }
        Some(AudioPortsConfig {
            id: Id::new(raw.id)?,
            name: field(&raw.name)?,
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
    /// scanned again.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin could not apply it.
    pub fn select(&self, id: Id) -> Result<(), Error> {
        let refused = || {
            Error::new(
                Operation::AudioPortsConfigSelect,
                ErrorKind::Refused,
                "the plugin refused to select the configuration",
            )
        };
        let select = self.view.ext().select.ok_or_else(refused)?;
        // SAFETY: the plugin's own function, on the main thread with the plugin deactivated (the view
        // exists only for an `Inactive` plugin).
        if unsafe { select(self.view.plugin(), id.get()) } {
            Ok(())
        } else {
            Err(refused())
        }
    }
}

/// The exact port layout of each configuration (`clap_plugin_audio_ports_config_info`).
///
/// The same ABI answers to the stable id and to its `_COMPAT` id.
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
    /// [`PluginAudioPorts::get`](crate::ext::audio_ports::PluginAudioPorts::get) answers; `None` when there
    /// is none or the answer breaks a rule.
    #[must_use]
    pub fn get(
        &self,
        config_id: Id,
        port_index: u32,
        direction: Direction,
    ) -> Option<AudioPortInfo> {
        let get = self.view.ext().get?;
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
        found.then(|| AudioPortInfo::read(&info)).flatten()
    }
}
