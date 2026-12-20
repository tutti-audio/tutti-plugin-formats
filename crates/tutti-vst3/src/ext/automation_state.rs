//! `IAutomationState` (`ivstautomationstate.h`): what the host tells the plugin about the automation it is
//! playing back or recording.
//!
//! [`PluginAutomationState::set`] tells the plugin whether the host is reading, writing or both (the plugin
//! may show it).
//!
//! # Errors
//!
//! The kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) for an answer other than
//! `kResultOk`; the error is [`Operation::AutomationState`].
//!
//! # Examples
//!
//! ```no_run
//! use tutti_vst3::ext::automation_state::AutomationState;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn recording(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_vst3::Error> {
//!     if let Some(mut state) = plugin.automation_state() {
//!         state.set(AutomationState::READ | AutomationState::WRITE)?;
//!     }
//!     Ok(())
//! }
//! # let _ = recording;
//! ```
//!
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`Operation::AutomationState`]: crate::Operation::AutomationState

use std::fmt;
use std::marker::PhantomData;

use bitflags::bitflags;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{IAutomationState, IAutomationStateTrait};

use crate::error::{Error, Operation};
use crate::plugin::{Main, Parts};
use crate::tresult::only_ok;

bitflags! {
    /// What the host does with the plugin's automation (`IAutomationState::AutomationStates`); empty is
    /// `kNoAutomation`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct AutomationState: u8 {
        /// The host plays automation back (`kReadState`).
        const READ = 1;
        /// The host records automation (`kWriteState`).
        const WRITE = 1 << 1;
    }
}

/// The automation state of the plugin (`IAutomationState`): the view
/// [`Plugin::automation_state`](crate::plugin::Plugin::automation_state) gives.
///
/// The call is `[UI-thread & Connected]`, and the view is `!Send`.
pub struct PluginAutomationState<'a, C> {
    controller: ComPtr<IAutomationState>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginAutomationState<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginAutomationState")
            .field("interface", &self.controller.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginAutomationState<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?.cast::<IAutomationState>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Tells the plugin the automation state `state` (`setAutomationState`).
    ///
    /// # Errors
    ///
    /// The kind the plugin's `tresult` names ([`ErrorKind::Refused`](crate::ErrorKind::Refused) for
    /// `kResultFalse`) when it answers other than `kResultOk`. The error is [`Operation::AutomationState`].
    pub fn set(&mut self, state: AutomationState) -> Result<(), Error> {
        // SAFETY: `[UI-thread & Connected]`, on the main thread.
        let r = unsafe { self.controller.setAutomationState(i32::from(state.bits())) };
        only_ok(
            Operation::AutomationState,
            r,
            "the plugin refused the automation state",
        )
    }
}
