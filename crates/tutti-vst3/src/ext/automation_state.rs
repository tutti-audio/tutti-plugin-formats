//! `IAutomationState` (`ivstautomationstate.h`) and `IPrefetchableSupport` (`ivstprefetchablesupport.h`): two
//! facts the plugin and the host exchange about how the plugin is being used.
//!
//! [`PluginAutomationState::set`] tells the plugin whether the host is reading, writing or both (the plugin
//! may show it). [`PluginPrefetchable::get`] asks whether the plugin can be rendered ahead of time (the
//! `kPrefetch` process mode) now; the plugin tells the host it changed with
//! [`RestartFlags::PREFETCHABLE_SUPPORT_CHANGED`](crate::host::RestartFlags::PREFETCHABLE_SUPPORT_CHANGED).
//!
//! # Errors
//!
//! [`ErrorKind::Refused`](crate::ErrorKind::Refused) for an answer other than `kResultOk`;
//! [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) for a prefetch support the header does not define.

use std::fmt;
use std::marker::PhantomData;

use bitflags::bitflags;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IAutomationState, IAutomationStateTrait, IPrefetchableSupport, IPrefetchableSupportTrait,
};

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

/// Whether the plugin can be prefetched now (`PrefetchableSupport`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Prefetchable {
    /// No instance of the plugin can be prefetched (`kIsNeverPrefetchable`).
    Never,
    /// This instance can be prefetched now (`kIsYetPrefetchable`).
    Yes,
    /// This instance cannot be prefetched in its current state (`kIsNotYetPrefetchable`).
    NotYet,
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
    /// [`ErrorKind::Refused`](crate::ErrorKind::Refused) when the plugin answers other than `kResultOk`.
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

/// The prefetch support of the plugin (`IPrefetchableSupport`): the view
/// [`Plugin::prefetchable`](crate::plugin::Plugin::prefetchable) gives.
///
/// The call is `[UI-thread & (Initialized | Connected | Setup Done | Activated | Processing)]`, and the view is
/// `!Send`.
pub struct PluginPrefetchable<'a, C> {
    component: ComPtr<IPrefetchableSupport>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginPrefetchable<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginPrefetchable").finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginPrefetchable<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            component: parts.component.cast::<IPrefetchableSupport>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Whether the plugin can be prefetched now (`getPrefetchableSupport`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`](crate::ErrorKind::Refused) when the plugin answers other than `kResultOk`;
    /// [`ErrorKind::Malformed`](crate::ErrorKind::Malformed) for a value above `kIsNotYetPrefetchable`.
    pub fn get(&self) -> Result<Prefetchable, Error> {
        let mut raw = 0;
        // SAFETY: `[UI-thread & ...]`; `raw` is the plugin's out-parameter.
        let r = unsafe { self.component.getPrefetchableSupport(&mut raw) };
        only_ok(
            Operation::Prefetchable,
            r,
            "the plugin refused to say whether it can be prefetched",
        )?;
        match raw {
            0 => Ok(Prefetchable::Never),
            1 => Ok(Prefetchable::Yes),
            2 => Ok(Prefetchable::NotYet),
            _ => Err(Error::malformed(
                Operation::Prefetchable,
                "the plugin gave a prefetch support the header does not define",
            )),
        }
    }
}
