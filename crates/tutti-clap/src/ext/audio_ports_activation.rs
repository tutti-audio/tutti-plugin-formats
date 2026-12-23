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

/// Activating and deactivating audio ports (`clap_plugin_audio_ports_activation`).
///
/// Ports are active after a plugin is created. `set_active` is `[active ? audio-thread : main-thread]`: it
/// exists on the view of an [`Inactive`] plugin, and on the [`Audio`] view only when the plugin said
/// [`can_activate_while_processing`](Self::can_activate_while_processing) at activation. The view of an
/// [`Active`](crate::Active) plugin has `can_activate_while_processing` and no `set_active`. See the
/// module.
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
    /// Whether the plugin supports switching ports while it processes (`[main-thread]`); `false` when the
    /// plugin has no `can_activate_while_processing`.
    ///
    /// The answer is read when the plugin is activated and decides whether the [`Audio`] view's `set_active`
    /// calls the plugin.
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
    /// The binding records what the plugin accepts. A block of the next activation carries buffers for the
    /// active ports only, and the binding gives an inactive one zeroed buffers of its own, constant-masked,
    /// as audio-ports-activation.h asks ("they shall be filled with 0 ... and the constant_mask shall be
    /// set"). Every port is active until switched off, and again after
    /// [`select`](crate::PluginAudioPortsConfig::select) or the plugin's `audio_ports.rescan(LIST)`.
    ///
    /// `port_index` is the port's index in `direction`, as [`PluginAudioPorts::port`](crate::PluginAudioPorts::port) takes it, and
    /// `sample_size` is what the host will give it (a port that is off ignores it).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false: it failed, or the arguments are invalid. A false for a port
    /// switched on that is on already is no error, since the port is as asked: some plugins answer false to every call.
    /// [`ErrorKind::Malformed`] when the plugin has no `set_active`.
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
    /// [`ErrorKind::Refused`] when the plugin said it cannot change ports while processing (the plugin is
    /// not called), or when the plugin returns false; [`ErrorKind::Unsupported`] (the plugin is not called)
    /// for switching on a port without `SUPPORTS_64BITS` in an activation for 64-bit audio; [`ErrorKind::Malformed`] when the plugin has no
    /// `set_active`.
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
