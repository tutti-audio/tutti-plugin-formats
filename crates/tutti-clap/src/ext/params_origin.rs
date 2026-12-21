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
/// [`ParamRescan::ALL`](crate::ParamRescan::ALL) every origin read before is invalid. The plugin
/// tells the host an origin changed with [`Changed::PARAMS_ORIGIN`](crate::Changed::PARAMS_ORIGIN).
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
    /// the host must not ask for one); [`ErrorKind::Refused`] when the plugin gives no origin for the
    /// parameter (it returns false: a normal answer, not a fault);
    /// [`ErrorKind::Malformed`] when the plugin has no `get`, or answers a value that is not finite, outside
    /// `[min_value, max_value]`, or not an integer for an `IS_STEPPED` parameter.
    pub fn get(&mut self, param: &ParamInfo) -> Result<f64, Error> {
        let error = |kind, what| Error::new(kind, "read a parameter origin", what);
        if param.flags.contains(ParamInfoFlags::IS_ENUM) {
            return Err(error(
                ErrorKind::InvalidInput,
                "an enum parameter has no origin to ask for",
            ));
        }
        let Some(get) = self.view.ext().get else {
            return Err(error(ErrorKind::Malformed, "the plugin has no get"));
        };
        let mut value = 0.0;
        // SAFETY: the plugin's own function; `value` is a writable `f64`.
        if !unsafe { get(self.view.plugin(), param.id.get(), &raw mut value) } {
            return Err(error(ErrorKind::Refused, "the plugin gives no origin"));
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
