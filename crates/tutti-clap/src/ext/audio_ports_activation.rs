use std::marker::PhantomData;

use clap_sys::ext::audio_ports_activation::{
    CLAP_EXT_AUDIO_PORTS_ACTIVATION, CLAP_EXT_AUDIO_PORTS_ACTIVATION_COMPAT,
    clap_plugin_audio_ports_activation,
};

use crate::error::{Error, ErrorKind, UnknownValue, static_error};
use crate::ext::View;
use crate::ext::audio_ports::Direction;
use crate::host_state::HostState;
use crate::plugin::layout::PortLayout;
use crate::plugin::{Audio, Inactive, PluginPtr};
use crate::port_activation::ActiveFlags;

/// The sample size the host will give a port (`sample_size`: CLAP's 0, 32 and 64).
///
/// # Examples
///
/// ```
/// use tutti_clap::SampleSize;
///
/// assert_eq!(u32::from(SampleSize::F64), 64);
/// assert_eq!(SampleSize::try_from(32), Ok(SampleSize::F32));
/// assert_eq!(SampleSize::try_from(16).map_err(|e| e.value()), Err(16));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum SampleSize {
    /// The host does not say (0).
    Unspecified,
    /// 32-bit float buffers.
    F32,
    /// 64-bit float buffers.
    F64,
}

impl From<SampleSize> for u32 {
    fn from(size: SampleSize) -> u32 {
        match size {
            SampleSize::Unspecified => 0,
            SampleSize::F32 => 32,
            SampleSize::F64 => 64,
        }
    }
}

impl TryFrom<u32> for SampleSize {
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            0 => Ok(SampleSize::Unspecified),
            32 => Ok(SampleSize::F32),
            64 => Ok(SampleSize::F64),
            other => Err(UnknownValue::new("sample size", other)),
        }
    }
}

/// Switches a plugin's ports off and on, so that an unused one, such as a sidechain, costs nothing.
///
/// A *port* is one bundle of audio channels going into or out of a plugin. Every port is on after a
/// plugin is created. Ask for this with
/// [`Plugin::audio_ports_activation`](crate::Plugin::audio_ports_activation), which answers `None`
/// when the plugin cannot switch ports. This is `clap_plugin_audio_ports_activation`.
///
/// # Examples
///
/// Switching the input off before the plugin runs:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{Direction, SampleSize};
///
/// let mut ports = plugin.audio_ports_activation().ok_or("cannot switch ports")?;
/// assert!(!ports.can_activate_while_processing());
/// ports.set_active(Direction::Input, 0, false, SampleSize::F32)?;
/// # Ok(())
/// # }
/// ```
///
/// Switching an output off before activation:
///
/// ```no_run
/// use tutti_clap::Direction;
/// use tutti_clap::SampleSize;
/// use tutti_clap::{Inactive, Plugin};
///
/// /// Turns off the second output before activation, and asks for 32-bit buffers on the first.
/// fn use_one_output(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
///     if let Some(activation) = plugin.audio_ports_activation() {
///         activation.set_active(Direction::Output, 1, false, SampleSize::Unspecified)?;
///         activation.set_active(Direction::Output, 0, true, SampleSize::F32)?;
///     }
///     Ok(())
/// }
/// # let _ = use_one_output;
/// ```
///
/// # Using it
///
/// An inactive port costs the plugin nothing: the host does not supply it, or ignores it. This
/// keeps the port layout of [`PluginAudioPorts`](crate::PluginAudioPorts) as it is, unlike
/// [`PluginAudioPortsConfig`](crate::PluginAudioPortsConfig) and
/// [`PluginConfigurableAudioPorts`](crate::PluginConfigurableAudioPorts), which change the layout.
/// On an [`Inactive`] plugin, [`set_active`](Self::set_active) runs on the main thread: do it
/// before [`activate`](crate::Plugin::activate). On the audio thread,
/// [`AudioThread::audio_ports_activation`](crate::AudioThread::audio_ports_activation) gives the
/// [`Audio`] view. The extension has no host side.
///
/// # Blocks and inactive ports
///
/// The binding records each switch the plugin accepts. A block carries buffers for the active ports
/// only, in port order: the `i`-th slot is the `i`-th active port. An inactive port is given zeros
/// the binding owns, with its `constant_mask` set, as audio-ports-activation.h asks ("they shall be
/// filled with 0 ... and the constant_mask shall be set"); its output is discarded. Every port is
/// active until switched off, and again after
/// [`PluginAudioPortsConfig::select`](crate::PluginAudioPortsConfig::select) or the plugin's
/// `audio_ports.rescan(LIST)`. A switch outlives the activation it was made in.
///
/// [`activate::<f64>`](crate::Plugin::activate) is
/// [`ErrorKind::Unsupported`] when an *active* port lacks
/// `CLAP_AUDIO_PORT_SUPPORTS_64BITS`. Every port takes 32-bit ("32 bits support is required for
/// both host and plugins. 64 bits audio is optional.", audio-ports.h). In such an activation an
/// inactive port without the flag gets 32-bit zeros, also when it has
/// `CLAP_AUDIO_PORT_REQUIRES_COMMON_SAMPLE_SIZE`: that flag binds ports that are used with each
/// other, and a deactivated port carries no audio.
///
/// # When the ports can be switched
///
/// `set_active` is `[active ? audio-thread : main-thread]`. It exists on the view of an
/// [`Inactive`] plugin, and on the [`Audio`] view only when the plugin said
/// [`can_activate_while_processing`](Self::can_activate_while_processing) at activation. The view
/// of an [`Active`](crate::Active) plugin has `can_activate_while_processing` and no `set_active`.
#[derive(Debug)]
pub struct PluginAudioPortsActivation<'a, C> {
    view: View<'a, clap_plugin_audio_ports_activation>,
    /// What `can_activate_while_processing` answered when the plugin was activated.
    while_processing: bool,
    record: Record<'a>,
    _context: PhantomData<C>,
}

/// Where a view records the switches the plugin accepted.
#[derive(Debug)]
pub(crate) enum Record<'a> {
    /// The view only asks: it switches nothing.
    None,
    /// The instance's record, between activations.
    Instance(&'a HostState),
    /// An activation's flags, on the audio thread.
    Activation {
        host_state: &'a HostState,
        layout: &'a PortLayout,
        flags: &'a ActiveFlags,
        /// Whether the activation processes 64-bit blocks.
        f64: bool,
    },
}

impl Record<'_> {
    /// Whether the record has the port on.
    fn is_on(&self, direction: Direction, port_index: u32) -> bool {
        match self {
            Record::None => false,
            Record::Instance(host_state) => {
                !host_state.ports_off.lock().is_off(direction, port_index)
            }
            Record::Activation { flags, .. } => flags.is_active(direction, port_index as usize),
        }
    }
}

impl<'a, C> PluginAudioPortsActivation<'a, C> {
    pub(crate) fn new(
        plugin: PluginPtr,
        while_processing: bool,
        record: Record<'a>,
    ) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[
                    CLAP_EXT_AUDIO_PORTS_ACTIVATION,
                    CLAP_EXT_AUDIO_PORTS_ACTIVATION_COMPAT,
                ],
            )?,
            while_processing,
            record,
            _context: PhantomData,
        })
    }

    fn call(
        &self,
        direction: Direction,
        port_index: u32,
        is_active: bool,
        sample_size: SampleSize,
    ) -> Result<(), Error> {
        let set = self.view.ext().set_active.ok_or_else(|| {
            static_error!(
                ErrorKind::Malformed,
                "set an audio port active",
                "the plugin has no set_active"
            )
        })?;
        // SAFETY: the plugin's own function: the caller is the main thread of a deactivated plugin, or
        // the audio thread of an active one that allows it (checked by the callers).
        let done = unsafe {
            set(
                self.view.plugin(),
                direction.is_input(),
                port_index,
                is_active,
                sample_size.into(),
            )
        };
        if done {
            match &self.record {
                Record::None => {}
                Record::Instance(host_state) => {
                    host_state
                        .ports_off
                        .lock()
                        .set(direction, port_index, is_active);
                }
                Record::Activation { flags, .. } => flags.switch(direction, port_index, is_active),
            }
            Ok(())
        } else if is_active && self.record.is_on(direction, port_index) {
            Ok(())
        } else {
            Err(static_error!(
                ErrorKind::Refused,
                "set an audio port active",
                "the plugin refused to change the port"
            ))
        }
    }
}

impl<C: crate::plugin::Main> PluginAudioPortsActivation<'_, C> {
    /// Whether the plugin supports switching ports while it processes (`[main-thread]`); `false`
    /// when the plugin has no `can_activate_while_processing`.
    ///
    /// The answer is read when the plugin is activated and decides whether the [`Audio`] view's
    /// `set_active` calls the plugin.
    ///
    /// # Examples
    ///
    /// See [`PluginAudioPortsActivation`] for an example.
    #[must_use]
    pub fn can_activate_while_processing(&self) -> bool {
        self.view
            .ext()
            .can_activate_while_processing
            .is_some_and(|can| {
                // SAFETY: the plugin's own function, with its pointer, on the main thread.
                unsafe { can(self.view.plugin()) }
            })
    }
}

impl PluginAudioPortsActivation<'_, Inactive> {
    /// Activates or deactivates a port while the plugin is deactivated (`[main-thread]`).
    ///
    /// The binding records what the plugin accepts. A block of the next activation carries buffers
    /// for the active ports only, and the binding gives an inactive one zeroed buffers of its own,
    /// constant-masked, as audio-ports-activation.h asks ("they shall be filled with 0 ... and the
    /// constant_mask shall be set"). Every port is active until switched off, and again after
    /// [`select`](crate::PluginAudioPortsConfig::select) or the plugin's
    /// `audio_ports.rescan(LIST)`.
    ///
    /// `port_index` is the port's index in `direction`, as
    /// [`PluginAudioPorts::port`](crate::PluginAudioPorts::port) takes it, and `sample_size` is
    /// what the host will give it (a port that is off ignores it).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false: it failed, or the arguments are
    /// invalid. A false for a port switched on that is on already is no error, since the port is as
    /// asked: some plugins answer false to every call. [`ErrorKind::Malformed`] when the plugin has
    /// no `set_active`.
    ///
    /// # Examples
    ///
    /// A port the plugin does not switch off is refused:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::{Direction, ErrorKind, SampleSize};
    ///
    /// let mut ports = plugin.audio_ports_activation().ok_or("cannot switch ports")?;
    /// let refused = ports.set_active(Direction::Input, 3, false, SampleSize::F32);
    /// assert_eq!(refused.unwrap_err().kind(), ErrorKind::Refused);
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_active(
        &self,
        direction: Direction,
        port_index: u32,
        is_active: bool,
        sample_size: SampleSize,
    ) -> Result<(), Error> {
        self.call(direction, port_index, is_active, sample_size)
    }
}

impl PluginAudioPortsActivation<'_, Audio> {
    /// Activates or deactivates a port on the audio thread (`[audio-thread]`).
    ///
    /// The binding adds no allocation or wait of its own to the call.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin said it cannot change ports while processing (the
    /// plugin is not called), or when the plugin returns false; [`ErrorKind::Unsupported`] (the
    /// plugin is not called) for switching on a port without `SUPPORTS_64BITS` in an activation for
    /// 64-bit audio; [`ErrorKind::Malformed`] when the plugin has no `set_active`.
    ///
    /// # Examples
    ///
    /// A plugin that said it cannot switch ports while processing is not asked:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// # let (mut plugin, mut processor) = plugin.activate::<f32>(
    /// #     tutti_clap::tutti_units::SampleRate::new(48_000.0).ok_or("rate")?,
    /// #     tutti_clap::tutti_units::Samples::new(1),
    /// #     tutti_clap::tutti_buffers::MaxBlock::new(tutti_clap::tutti_units::Samples::new(256))
    /// #         .ok_or("block")?,
    /// #     tutti_clap::EventCapacity::new(16, 256),
    /// # )?;
    /// use tutti_clap::{Direction, ErrorKind, SampleSize};
    ///
    /// let (mut audio, _main) = plugin.enter_on_main_thread(&mut processor)?;
    /// let mut ports = audio.audio_ports_activation().ok_or("cannot switch ports")?;
    /// let refused = ports.set_active(Direction::Input, 0, false, SampleSize::F32);
    /// assert_eq!(refused.unwrap_err().kind(), ErrorKind::Refused);
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_active(
        &self,
        direction: Direction,
        port_index: u32,
        is_active: bool,
        sample_size: SampleSize,
    ) -> Result<(), Error> {
        if !self.while_processing {
            return Err(static_error!(
                ErrorKind::Refused,
                "set an audio port active",
                "the plugin cannot activate ports while it is active"
            ));
        }
        if let Record::Activation {
            layout, f64: true, ..
        } = &self.record
            && is_active
            && layout
                .ports(direction)
                .get(port_index as usize)
                .is_some_and(|port| !port.supports_64)
        {
            return Err(static_error!(
                ErrorKind::Unsupported,
                "set an audio port active",
                "the activation is for 64-bit audio and the port has 32-bit only"
            ));
        }
        let _call = match &self.record {
            Record::Activation { host_state, .. } => Some(host_state.threads.audio_call()),
            Record::None | Record::Instance(_) => None,
        };
        self.call(direction, port_index, is_active, sample_size)
    }
}
