//! `IPrefetchableSupport` (`ivstprefetchablesupport.h`): whether the plugin can be rendered ahead of time.
//!
//! [`PluginPrefetchable::get`] asks whether the plugin can be rendered ahead of time (the `kPrefetch` process
//! mode) now; the plugin tells the host it changed with
//! [`RestartFlags::PREFETCHABLE_SUPPORT_CHANGED`](crate::host::RestartFlags::PREFETCHABLE_SUPPORT_CHANGED).
//!
//! # Errors
//!
//! The kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) for an answer other than
//! `kResultOk`; [`ErrorKind::Malformed`] for a prefetch support the header does not define. Every error is
//! [`Operation::Prefetchable`].
//!
//! # Examples
//!
//! ```no_run
//! use tutti_vst3::ext::prefetch::Prefetchable;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//!
//! fn can_render_ahead(plugin: &mut Plugin<Inactive>) -> Result<bool, tutti_vst3::Error> {
//!     Ok(match plugin.prefetchable() {
//!         Some(support) => support.get()? == Prefetchable::Yes,
//!         None => false,
//!     })
//! }
//! # let _ = can_render_ahead;
//! ```
//!
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`Operation::Prefetchable`]: crate::Operation::Prefetchable

use std::fmt;
use std::marker::PhantomData;

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{IPrefetchableSupport, IPrefetchableSupportTrait};

use crate::error::{Error, ErrorKind, Operation};
use crate::plugin::{Main, Parts};
use crate::tresult::only_ok;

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
        f.debug_struct("PluginPrefetchable")
            .field("interface", &self.component.as_ptr())
            .finish_non_exhaustive()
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
    /// The kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kResultFalse`) when it answers other
    /// than `kResultOk`; [`ErrorKind::Malformed`] for a value above `kIsNotYetPrefetchable`. Every error is
    /// [`Operation::Prefetchable`].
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
            _ => Err(Error::new(
                Operation::Prefetchable,
                ErrorKind::Malformed,
                "the plugin gave a prefetch support the header does not define",
            )),
        }
    }
}
