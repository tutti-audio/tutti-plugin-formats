use std::marker::PhantomData;

use clap_sys::ext::draft::params_origin::{CLAP_EXT_PARAMS_ORIGIN, clap_plugin_params_origin};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::ext::params::{ParamInfo, ParamInfoFlags};
use crate::plugin::{Main, PluginPtr};

/// The value a knob counts from, such as the middle of a pan, so a window can draw it from there.
///
/// Ask for this with [`Plugin::params_origin`](crate::Plugin::params_origin), which answers `None`
/// when the plugin names no origins. This is `clap_plugin_params_origin`, a draft, and it is
/// `[main-thread]`, in an inactive or an active plugin.
///
/// # Examples
///
/// A parameter without an origin is a normal answer, and one of named choices has none to ask for:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::ErrorKind;
/// use tutti_clap::tutti_param::ParamId;
///
/// let params = plugin.params().ok_or("no parameters")?;
/// let (gain, mode) = (params.info(ParamId::new(7))?, params.info(ParamId::new(9))?);
///
/// let mut origins = plugin.params_origin().ok_or("no origins")?;
/// assert_eq!(origins.get(&gain).unwrap_err().kind(), ErrorKind::Refused);
/// assert_eq!(origins.get(&mode).unwrap_err().kind(), ErrorKind::InvalidInput);
/// # Ok(())
/// # }
/// ```
///
/// The origin of every parameter that has one:
///
/// ```no_run
/// use tutti_clap::ErrorKind;
/// use tutti_clap::{Inactive, Plugin};
///
/// // The origin of every parameter that has one, by parameter name.
/// fn origins(plugin: &mut Plugin<Inactive>) -> Result<Vec<(String, f64)>, tutti_clap::Error> {
///     let Some(list) = plugin.params().map(|mut params| params.iter().collect::<Result<Vec<_>, _>>())
///     else {
///         return Ok(Vec::new());
///     };
///     let Some(mut origin) = plugin.params_origin() else { return Ok(Vec::new()) };
///     let mut found = Vec::new();
///     for info in list? {
///         match origin.get(&info) {
///             Ok(value) => found.push((info.name.clone(), value)),
///             Err(error) if error.kind() == ErrorKind::Refused => {} // no origin
///             Err(error) => return Err(error),
///         }
///     }
///     Ok(found)
/// }
/// # let _ = origins;
/// ```
///
/// # Using it
///
/// A knob that sweeps a bipolar range is drawn as an arc that grows from a resting point, not from
/// its minimum (a pan knob grows from the centre). The origin is that point.
///
/// 1. Offer the extension with
///    [`HostExtensions::PARAMS_ORIGIN`](crate::HostExtensions::PARAMS_ORIGIN) in
///    [`Host::with_extensions`](crate::Host::with_extensions).
/// 2. For each parameter ([`PluginParams::iter`](crate::PluginParams::iter)), call
///    [`get`](Self::get) with its [`ParamInfo`].
///
/// # What the host must do
///
/// A plugin tells the host an origin changed with `clap_host_params_origin::changed`, which arrives
/// as [`Changed::PARAMS_ORIGIN`](crate::Changed::PARAMS_ORIGIN) in
/// [`Notices::changed`](crate::Notices::changed). After it the app reads every origin again and
/// redraws.
///
/// # What is checked
///
/// [`get`](Self::get) keeps CLAP's rules from the parameter's [`ParamInfo`]: it does not ask for a
/// parameter with the `IS_ENUM` flag. It refuses an answer outside the parameter's `[min, max]`
/// range, or one that is not an integer for an `IS_STEPPED` parameter. After a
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
    /// [`ErrorKind::InvalidInput`], without calling the plugin, for an `IS_ENUM` parameter
    /// (params-origin.h: the host must not ask for one); [`ErrorKind::Refused`] when the plugin
    /// gives no origin for the parameter (it returns false: a normal answer, not a fault);
    /// [`ErrorKind::Malformed`] when the plugin has no `get`, or answers a value that is not
    /// finite, outside `[min_value, max_value]`, or not an integer for an `IS_STEPPED` parameter.
    ///
    /// # Examples
    ///
    /// See [`PluginParamsOrigin`] for an example.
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
