//! `audio-ports-activation.h`: switching a port on or off without changing the plugin's ports.
//!
//! A plugin with several ports (a multi-output sampler, a side-chain input) may not need all of them. An
//! inactive port costs the plugin nothing: the host does not supply it, or ignores it. This extension lets the
//! app say which ports it will use, and tell the plugin the sample size it will give. It keeps the port layout
//! of [`audio_ports`](crate::ext::audio_ports) as it is, unlike
//! [`audio_ports_config`](crate::ext::audio_ports_config) and
//! [`configurable_audio_ports`](crate::ext::configurable_audio_ports), which change the layout. All ports are
//! active when a plugin is created.
//!
//! # Switching a port
//!
//! `set_active` is `[active ? audio-thread : main-thread]`, so there are two calls, one per context:
//!
//! - On an [`Inactive`] plugin, [`Plugin::audio_ports_activation`](crate::plugin::Plugin::audio_ports_activation)
//!   gives a view whose [`set_active`](PluginAudioPortsActivation::set_active) runs on the main thread. Do it
//!   before [`activate`](crate::plugin::Plugin::activate).
//! - On the audio thread, [`AudioThread::audio_ports_activation`](crate::plugin::AudioThread::audio_ports_activation)
//!   gives an [`Audio`] view. Its `set_active` is refused, without calling the plugin, unless the plugin said
//!   [`can_activate_while_processing`](PluginAudioPortsActivation::can_activate_while_processing) when it was
//!   activated.
//!
//! The view of an [`Active`](crate::plugin::Active) plugin on the main thread has
//! [`can_activate_while_processing`](PluginAudioPortsActivation::can_activate_while_processing) and no
//! `set_active`: CLAP gives an active plugin's call to the audio thread.
//!
//! The extension has no host side.
//!
//! # Errors
//!
//! [`ErrorKind::Refused`] is the plugin's `false`: it failed, or an argument was invalid (a port index it does
//! not have, say). [`ErrorKind::Malformed`] is a plugin that offers the extension without a `set_active`.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::ext::audio_ports::Direction;
//! use tutti_clap::ext::audio_ports_activation::SampleSize;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! /// Turns off the second output before activation, and asks for 32-bit buffers on the first.
//! fn use_one_output(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
//!     if let Some(activation) = plugin.audio_ports_activation() {
//!         activation.set_active(Direction::Output, 1, false, SampleSize::Unspecified)?;
//!         activation.set_active(Direction::Output, 0, true, SampleSize::F32)?;
//!     }
//!     Ok(())
//! }
//! # let _ = use_one_output;
//! ```

use std::marker::PhantomData;

use clap_sys::ext::audio_ports_activation::{
    CLAP_EXT_AUDIO_PORTS_ACTIVATION, CLAP_EXT_AUDIO_PORTS_ACTIVATION_COMPAT,
    clap_plugin_audio_ports_activation,
};

use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::ext::audio_ports::Direction;
use crate::plugin::{Audio, Context, Inactive, PluginPtr};

/// The sample size the host will give a port (`sample_size`: CLAP's 0, 32 and 64).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::audio_ports_activation::SampleSize;
///
/// assert_eq!(u32::from(SampleSize::F64), 64);
/// assert_eq!(SampleSize::try_from(32), Ok(SampleSize::F32));
/// assert_eq!(SampleSize::try_from(16), Err(16));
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
    type Error = u32;

    fn try_from(raw: u32) -> Result<Self, u32> {
        match raw {
            0 => Ok(SampleSize::Unspecified),
            32 => Ok(SampleSize::F32),
            64 => Ok(SampleSize::F64),
            other => Err(other),
        }
    }
}

/// Activating and deactivating audio ports (`clap_plugin_audio_ports_activation`).
///
/// Ports are active after a plugin is created. `set_active` is `[active ? audio-thread : main-thread]`: it
/// exists on the view of an [`Inactive`] plugin, and on the [`Audio`] view only when the plugin said
/// [`can_activate_while_processing`](Self::can_activate_while_processing) at activation. The view of an
/// [`Active`](crate::plugin::Active) plugin has `can_activate_while_processing` and no `set_active`. See the
/// [module](self).
#[derive(Debug)]
pub struct PluginAudioPortsActivation<'a, C> {
    view: View<'a, clap_plugin_audio_ports_activation>,
    /// What `can_activate_while_processing` answered when the plugin was activated.
    while_processing: bool,
    _context: PhantomData<C>,
}

impl<C: Context> PluginAudioPortsActivation<'_, C> {
    pub(crate) fn new(plugin: PluginPtr, while_processing: bool) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[
                    CLAP_EXT_AUDIO_PORTS_ACTIVATION,
                    CLAP_EXT_AUDIO_PORTS_ACTIVATION_COMPAT,
                ],
            )?,
            while_processing,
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
            Error::new(
                Operation::AudioPortsActivationSetActive,
                ErrorKind::Malformed,
                "the plugin has no set_active",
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
            Ok(())
        } else {
            Err(Error::new(
                Operation::AudioPortsActivationSetActive,
                ErrorKind::Refused,
                "the plugin refused to change the port",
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
    /// `port_index` is the port's index in `direction`, as [`PluginAudioPorts::get`](crate::ext::audio_ports::PluginAudioPorts::get) takes it, and
    /// `sample_size` is what the host will give it (a port that is off ignores it).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false: it failed, or the arguments are invalid;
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
    /// not called), or when the plugin returns false; [`ErrorKind::Malformed`] when the plugin has no
    /// `set_active`.
    pub fn set_active(
        &self,
        direction: Direction,
        port_index: u32,
        is_active: bool,
        sample_size: SampleSize,
    ) -> Result<(), Error> {
        if !self.while_processing {
            return Err(Error::new(
                Operation::AudioPortsActivationSetActive,
                ErrorKind::Refused,
                "the plugin cannot activate ports while it is active",
            ));
        }
        self.call(direction, port_index, is_active, sample_size)
    }
}
