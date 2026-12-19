//! `params-origin.h` (draft, `clap.params-origin/1`): the value a parameter's visual indication starts from.

use std::marker::PhantomData;

use clap_sys::ext::draft::params_origin::{CLAP_EXT_PARAMS_ORIGIN, clap_plugin_params_origin};
use tutti_units::ParamId;

use crate::ext::View;
use crate::plugin::{Main, PluginPtr};

/// The plugin's parameter origins (`clap_plugin_params_origin`).
///
/// The binding keeps no parameter table, so the caller keeps CLAP's rule on the answer: the host must not ask
/// for a parameter with the `IS_ENUM` flag, and the answer is in the parameter's `[min, max]` range, an
/// integer if the parameter is `IS_STEPPED`. After a [`ParamRescan::ALL`](crate::ext::params::ParamRescan::ALL)
/// every origin read before is invalid. The plugin tells the host an origin changed with
/// [`Changed::PARAMS_ORIGIN`](crate::host::Changed::PARAMS_ORIGIN).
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

    /// The origin of parameter `id` (`[main-thread]`); `None` when the parameter has none, or the plugin
    /// answers a value that is not finite (a plain value is never NaN or infinite).
    #[must_use]
    pub fn get(&mut self, id: ParamId) -> Option<f64> {
        let get = self.view.ext().get?;
        let mut value = 0.0;
        // SAFETY: the plugin's own function; `value` is a writable `f64`.
        let known = unsafe { get(self.view.plugin(), id.get(), &raw mut value) };
        (known && value.is_finite()).then_some(value)
    }
}
