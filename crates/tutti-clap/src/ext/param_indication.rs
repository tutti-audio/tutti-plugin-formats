//! `param-indication.h`: a small colour-based indication the host asks a plugin to show on a parameter.
//!
//! A host that maps a hardware controller to a parameter, or automates one, tells the plugin so that the
//! plugin's gui can mark the control: a colour highlight, a small label naming the controller, a tooltip,
//! and an automation state ([`AutomationState`]). The plugin only shows them; indications are not saved in
//! its state and are off by default (param-indication.h). The extension flows from the host to the plugin,
//! so it has no [`HostExtensions`](crate::host::HostExtensions) flag and no notice to act on.
//!
//! # Using it
//!
//! 1. [`Plugin::param_indication`](crate::plugin::Plugin::param_indication) gives the view on an
//!    [`Inactive`](crate::plugin::Inactive) or an [`Active`](crate::plugin::Active) plugin (`[main-thread]`),
//!    `None` when the plugin has no such hook. The stable id and its `_COMPAT` id answer to the same view.
//! 2. [`set_mapping`](PluginParamIndication::set_mapping) when the user maps or unmaps a controller to a
//!    parameter of the plugin ([`ParamId`]).
//! 3. [`set_automation`](PluginParamIndication::set_automation) when the automation state of a parameter
//!    changes.
//!
//! Both calls are fire-and-forget: the plugin does not answer. A plugin that has the extension but not the
//! function a call needs is an [`ErrorKind::Malformed`] error.
//!
//! # Examples
//!
//! Show that a parameter is mapped to a controller and is being recorded:
//!
//! ```no_run
//! use tutti_clap::ext::param_indication::AutomationState;
//! use tutti_clap::plugin::{Inactive, Plugin};
//! use tutti_clap::rgb::RGBA8;
//! use tutti_clap::tutti_units::ParamId;
//!
//! fn indicate(plugin: &mut Plugin<Inactive>, id: ParamId) -> Result<(), tutti_clap::Error> {
//!     let Some(indication) = plugin.param_indication() else { return Ok(()) };
//!     let red = RGBA8::new(255, 0, 0, 255);
//!     indication.set_mapping(id, true, Some(red), Some("CC 7"), Some("Mapped to the volume knob"))?;
//!     indication.set_automation(id, AutomationState::Recording, Some(red))
//! }
//! ```

use std::ffi::CString;
use std::marker::PhantomData;
use std::ptr;

use clap_sys::ext::param_indication::{
    CLAP_EXT_PARAM_INDICATION, CLAP_EXT_PARAM_INDICATION_COMPAT,
    CLAP_PARAM_INDICATION_AUTOMATION_NONE, CLAP_PARAM_INDICATION_AUTOMATION_OVERRIDING,
    CLAP_PARAM_INDICATION_AUTOMATION_PLAYING, CLAP_PARAM_INDICATION_AUTOMATION_PRESENT,
    CLAP_PARAM_INDICATION_AUTOMATION_RECORDING, clap_plugin_param_indication,
};
use tutti_units::ParamId;

use rgb::RGBA8;

use crate::color;
use crate::error::{Error, ErrorKind, Operation};
use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// What the host does with the automation of a parameter (`CLAP_PARAM_INDICATION_AUTOMATION_*`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::param_indication::AutomationState;
///
/// assert_eq!(u32::from(AutomationState::Recording), 3);
/// assert_eq!(AutomationState::try_from(4), Ok(AutomationState::Overriding));
/// assert_eq!(AutomationState::try_from(5), Err(5));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AutomationState {
    /// The host has no automation for the parameter.
    None,
    /// The host has an automation for the parameter, but is not playing it.
    Present,
    /// The host is playing an automation for the parameter.
    Playing,
    /// The host is recording an automation on the parameter.
    Recording,
    /// The host should play an automation, but the user is adjusting the parameter and overrides it.
    Overriding,
}

impl From<AutomationState> for u32 {
    fn from(state: AutomationState) -> u32 {
        match state {
            AutomationState::None => CLAP_PARAM_INDICATION_AUTOMATION_NONE,
            AutomationState::Present => CLAP_PARAM_INDICATION_AUTOMATION_PRESENT,
            AutomationState::Playing => CLAP_PARAM_INDICATION_AUTOMATION_PLAYING,
            AutomationState::Recording => CLAP_PARAM_INDICATION_AUTOMATION_RECORDING,
            AutomationState::Overriding => CLAP_PARAM_INDICATION_AUTOMATION_OVERRIDING,
        }
    }
}

impl TryFrom<u32> for AutomationState {
    type Error = u32;

    fn try_from(raw: u32) -> Result<Self, u32> {
        match raw {
            CLAP_PARAM_INDICATION_AUTOMATION_NONE => Ok(Self::None),
            CLAP_PARAM_INDICATION_AUTOMATION_PRESENT => Ok(Self::Present),
            CLAP_PARAM_INDICATION_AUTOMATION_PLAYING => Ok(Self::Playing),
            CLAP_PARAM_INDICATION_AUTOMATION_RECORDING => Ok(Self::Recording),
            CLAP_PARAM_INDICATION_AUTOMATION_OVERRIDING => Ok(Self::Overriding),
            other => Err(other),
        }
    }
}

/// The plugin's parameter-indication hook (`clap_plugin_param_indication`): [`set_mapping`](Self::set_mapping)
/// and [`set_automation`](Self::set_automation), both `[main-thread]`.
///
/// The same ABI answers to the stable id and to its `_COMPAT` id. Indications are not saved in the plugin's
/// state and are off by default (param-indication.h).
#[derive(Debug)]
pub struct PluginParamIndication<'a, C> {
    view: View<'a, clap_plugin_param_indication>,
    _context: PhantomData<C>,
}

fn optional_text(text: Option<&str>, reason: &'static str) -> Result<Option<CString>, Error> {
    text.map(|t| {
        CString::new(t).map_err(|e| {
            Error::with_source(
                Operation::ParamIndicationSetMapping,
                ErrorKind::InvalidInput,
                reason,
                e,
            )
        })
    })
    .transpose()
}

impl<C: Main> PluginParamIndication<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[CLAP_EXT_PARAM_INDICATION, CLAP_EXT_PARAM_INDICATION_COMPAT],
            )?,
            _context: PhantomData,
        })
    }

    /// Sets or clears a mapping indication (`[main-thread]`): `has_mapping` says whether the parameter has
    /// a mapping; `color` highlights the control, `label` is a small text on the knob naming the hardware
    /// controller, and `description` is a tooltip text describing the mapping.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, when `label` or `description` holds a NUL;
    /// [`ErrorKind::Malformed`] when the plugin has no `set_mapping`.
    pub fn set_mapping(
        &self,
        id: ParamId,
        has_mapping: bool,
        color: Option<RGBA8>,
        label: Option<&str>,
        description: Option<&str>,
    ) -> Result<(), Error> {
        let label = optional_text(label, "the label holds a NUL")?;
        let description = optional_text(description, "the description holds a NUL")?;
        let Some(set) = self.view.ext().set_mapping else {
            return Err(Error::new(
                Operation::ParamIndicationSetMapping,
                ErrorKind::Malformed,
                "the plugin has no set_mapping",
            ));
        };
        let color = color.map(color::to_c);
        // SAFETY: the plugin's own function, on the main thread; the colour and the strings, when given,
        // outlive the call.
        unsafe {
            set(
                self.view.plugin(),
                id.get(),
                has_mapping,
                color.as_ref().map_or(ptr::null(), ptr::from_ref),
                label.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
                description.as_ref().map_or(ptr::null(), |s| s.as_ptr()),
            );
        }
        Ok(())
    }

    /// Sets or clears an automation indication (`[main-thread]`): `color` is the colour to show it in.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the plugin has no `set_automation`.
    pub fn set_automation(
        &self,
        id: ParamId,
        state: AutomationState,
        color: Option<RGBA8>,
    ) -> Result<(), Error> {
        let Some(set) = self.view.ext().set_automation else {
            return Err(Error::new(
                Operation::ParamIndicationSetAutomation,
                ErrorKind::Malformed,
                "the plugin has no set_automation",
            ));
        };
        let color = color.map(color::to_c);
        // SAFETY: the plugin's own function, on the main thread; the colour, when given, outlives the call.
        unsafe {
            set(
                self.view.plugin(),
                id.get(),
                state.into(),
                color.as_ref().map_or(ptr::null(), ptr::from_ref),
            );
        }
        Ok(())
    }
}
