//! `params-origin.h` (draft, `clap.params-origin/1`): the value a parameter's visual indication starts from.
//!
//! A knob that sweeps a bipolar range is drawn as an arc that grows from a resting point, not from its
//! minimum (a pan knob grows from the centre). The origin is that point. The plugin gives it per parameter
//! and the host draws its own control from it. This is a draft: it may change in any CLAP release.
//!
//! # Using it
//!
//! 1. Offer the extension with
//!    [`HostExtensions::PARAMS_ORIGIN`](crate::host::HostExtensions::PARAMS_ORIGIN) in
//!    [`Host::with_extensions`](crate::host::Host::with_extensions).
//! 2. Take the view with [`Plugin::params_origin`](crate::plugin::Plugin::params_origin) on an inactive or
//!    an active plugin (`[main-thread]`; `None` when the plugin has no such extension).
//! 3. For each parameter ([`PluginParams::iter`](crate::ext::params::PluginParams::iter)), call
//!    [`get`](PluginParamsOrigin::get) with its [`ParamInfo`].
//!
//! # The host's duty
//!
//! A plugin tells the host an origin changed with `clap_host_params_origin::changed`, which arrives as
//! [`Changed::PARAMS_ORIGIN`](crate::host::Changed::PARAMS_ORIGIN) in
//! [`Notices::changed`](crate::host::Notices::changed). After it the app reads every origin again and
//! redraws; it does the same after a [`ParamRescan::ALL`](crate::ext::params::ParamRescan::ALL), which
//! invalidates the origins read before.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::ErrorKind;
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! // The origin of every parameter that has one, by parameter name.
//! fn origins(plugin: &mut Plugin<Inactive>) -> Result<Vec<(String, f64)>, tutti_clap::Error> {
//!     let Some(list) = plugin.params().map(|mut params| params.iter().collect::<Result<Vec<_>, _>>())
//!     else {
//!         return Ok(Vec::new());
//!     };
//!     let Some(mut origin) = plugin.params_origin() else { return Ok(Vec::new()) };
//!     let mut found = Vec::new();
//!     for info in list? {
//!         match origin.get(&info) {
//!             Ok(value) => found.push((info.name.clone(), value)),
//!             Err(error) if error.kind() == ErrorKind::Refused => {} // no origin
//!             Err(error) => return Err(error),
//!         }
//!     }
//!     Ok(found)
//! }
//! # let _ = origins;
//! ```
use std::marker::PhantomData;

use clap_sys::ext::draft::params_origin::{CLAP_EXT_PARAMS_ORIGIN, clap_plugin_params_origin};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::ext::params::{ParamInfo, ParamInfoFlags};
use crate::plugin::{Main, PluginPtr};

/// The plugin's parameter origins (`clap_plugin_params_origin`); `[main-thread]`, in an inactive or an
/// active plugin.
///
/// [`get`](Self::get) keeps CLAP's rules from the parameter's [`ParamInfo`]: it does not ask for a parameter
/// with the `IS_ENUM` flag, and it refuses an answer outside the parameter's `[min, max]` range, or one that
/// is not an integer for an `IS_STEPPED` parameter. After a
/// [`ParamRescan::ALL`](crate::ext::params::ParamRescan::ALL) every origin read before is invalid. The plugin
/// tells the host an origin changed with [`Changed::PARAMS_ORIGIN`](crate::host::Changed::PARAMS_ORIGIN).
#[derive(Debug)]
pub struct PluginParamsOrigin<'a, C> {
    view: View<'a, clap_plugin_params_origin>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginParamsOrigin<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_PARAMS_ORIGIN])?,
            _context: PhantomData,
        })
    }

    /// The origin of the parameter `param` describes (`[main-thread]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`], without calling the plugin, for an `IS_ENUM` parameter (params-origin.h:
    /// the host must not ask for one); [`ErrorKind::Refused`] when the parameter has no origin (the plugin
    /// returns false); [`ErrorKind::Unsupported`] when the plugin has no `get`;
    /// [`ErrorKind::Malformed`] when the plugin answers a value that is not finite, outside
    /// `[min_value, max_value]`, or not an integer for an `IS_STEPPED` parameter.
    pub fn get(&mut self, param: &ParamInfo) -> Result<f64, Error> {
        let error = |kind, reason| Error::new(kind, reason);
        if param.flags.contains(ParamInfoFlags::IS_ENUM) {
            return Err(error(
                ErrorKind::InvalidInput,
                "an enum parameter has no origin to ask for",
            ));
        }
        let Some(get) = self.view.ext().get else {
            return Err(error(
                ErrorKind::Unsupported,
                "read a parameter origin: the plugin has no get",
            ));
        };
        let mut value = 0.0;
        // SAFETY: the plugin's own function; `value` is a writable `f64`.
        if !unsafe { get(self.view.plugin(), param.id.get(), &raw mut value) } {
            return Err(error(
                ErrorKind::Refused,
                "read a parameter origin: the parameter has no origin",
            ));
        }
        let stepped = param.flags.contains(ParamInfoFlags::IS_STEPPED);
        if !value.is_finite()
            || !(param.min_value..=param.max_value).contains(&value)
            || (stepped && value.fract() != 0.0)
        {
            return Err(error(
                ErrorKind::Malformed,
                "the plugin's origin is outside the parameter's range, or not an integer for a stepped one",
            ));
        }
        Ok(value)
    }
}
