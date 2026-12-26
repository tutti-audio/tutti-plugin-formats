use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;

use tutti_param::ParamId;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IParameterFunctionName, IParameterFunctionNameTrait, IRemapParamID, IRemapParamIDTrait,
};
use tutti_vst3_sys::Steinberg::tresult;

use crate::error::{Call, Error, ErrorKind};
use crate::id::{ClassId, UnitId, param_id};
use crate::plugin::{Main, Parts};
use crate::tresult::{Reading, read, refusal};

/// The `kNoParamId` the header uses for "none".
const NO_PARAM_ID: u32 = u32::MAX;

/// The answer of a call that finds a parameter: `kResultOk` with the id, `kResultFalse` with none.
/// The id of an `kResultOk` answer is a parameter's, so `kNoParamId` there contradicts the answer
/// (the header's example answers `kResultOk` only for `paramID != kNoParamId`), as does any id
/// above `0x7FFFFFFF`.
fn answered(op: Call, r: tresult, id: u32, reason: &'static str) -> Result<Option<ParamId>, Error> {
    match read(r) {
        Reading::False => Ok(None),
        Reading::Ok => param_id(id).map(Some).ok_or_else(|| {
            Error::malformed(
                op,
                "the plugin answered kResultOk with a parameter id above 0x7FFFFFFF (or kNoParamId)",
            )
        }),
        _ => Err(refusal(op, r, reason)),
    }
}

/// Finds a plugin's knob by what it does, such as its dry/wet mix or its gain reduction meter.
///
/// A host can then put that knob on its own mixer strip. Ask with
/// [`Plugin::param_function`](crate::Plugin::param_function), which returns `None` for a plugin
/// that names no functions.
///
/// # Examples
///
/// ```
/// use tutti_vst3::{function_name, UnitId};
/// use tutti_vst3::tutti_param::ParamId;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::FUNCTION_NAME);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let function = plugin.param_function().ok_or("no functions")?;
/// let meter = function.param_for_function(UnitId::ROOT, function_name::COMP_GAIN_REDUCTION)?;
/// assert_eq!(meter, Some(ParamId::new(9)));
/// assert_eq!(function.param_for_function(UnitId::ROOT, "Nonsense")?, None);
/// # Ok(())
/// # }
/// ```
///
/// The names of the functions the SDK knows are in [`function_name`](crate::function_name).
///
/// # Errors
///
/// A failed call says "find a parameter by its function".
///
/// # Specification
///
/// `IParameterFunctionName` (`ivstparameterfunctionname.h`). The call is
/// `[UI-thread & (Initialized | Connected)]`, and the view is `!Send`. Every state of the plugin
/// offers it.
pub struct PluginParamFunction<'a, C> {
    controller: ComPtr<IParameterFunctionName>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginParamFunction<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginParamFunction")
            .field("interface", &self.controller.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginParamFunction<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?.cast::<IParameterFunctionName>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Returns the parameter of the unit `unit` that does `function`
    /// (`getParameterIDFromFunctionName`).
    ///
    /// `None` means the plugin has no such knob (`kResultFalse`).
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`], with the plugin not called: `function` has a NUL.
    /// - The kind the plugin's `tresult` names, for another answer ([`ErrorKind::Refused`] for
    ///   `kInvalidArgument` and `kInternalError`).
    /// - [`ErrorKind::Malformed`]: `kResultOk` with a parameter id above `0x7FFFFFFF`, or
    ///   `kNoParamId`.
    ///
    /// See [`PluginParamFunction`] for an example.
    pub fn param_for_function(
        &self,
        unit: UnitId,
        function: &str,
    ) -> Result<Option<ParamId>, Error> {
        let op = Call::ParamFunction;
        let name = CString::new(function).map_err(|_| {
            Error::new(op, ErrorKind::InvalidInput, "the function name holds a NUL")
        })?;
        let mut id = NO_PARAM_ID;
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; `name` is NUL-terminated and `id` is the plugin's
        // in-out parameter.
        let r = unsafe {
            self.controller
                .getParameterIDFromFunctionName(unit.get(), name.as_ptr(), &mut id)
        };
        answered(
            op,
            r,
            id,
            "the plugin refused to name the function's parameter",
        )
    }
}

/// Which knob of this plugin takes the place of a knob of another plugin it replaces.
///
/// With it, a host can move a project from an older plugin to a newer one and keep the automation.
/// Ask with [`Plugin::remap_param`](crate::Plugin::remap_param), which returns `None` for a plugin
/// that does not say.
///
/// # Examples
///
/// ```
/// use tutti_vst3::tutti_param::ParamId;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_extra_exts")? };
/// # set(tutti_vst3_test_plugin::extras::extra_ext::REMAP);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let remap = plugin.remap_param().ok_or("no remapping")?;
/// // Parameter 3 of an earlier version of this class is now parameter 7.
/// let new = remap.compatible_param(&class.id, ParamId::new(3))?;
/// assert_eq!(new, Some(ParamId::new(7)));
/// # Ok(())
/// # }
/// ```
///
/// # Errors
///
/// A failed call says "find the compatible parameter".
///
/// # Specification
///
/// `IRemapParamID` (`ivstremapparamid.h`). The call is `[UI-thread & Initialized]`, and the view is
/// `!Send`. Every state of the plugin offers it.
pub struct PluginRemapParam<'a, C> {
    controller: ComPtr<IRemapParamID>,
    _parts: PhantomData<Parts<'a>>,
    _context: PhantomData<(C, *const ())>,
}

impl<C> fmt::Debug for PluginRemapParam<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginRemapParam")
            .field("interface", &self.controller.as_ptr())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> PluginRemapParam<'a, C> {
    pub(crate) fn new(parts: Parts<'a>) -> Option<Self> {
        Some(Self {
            controller: parts.controller?.cast::<IRemapParamID>()?,
            _parts: PhantomData,
            _context: PhantomData,
        })
    }

    /// Returns the parameter that replaces parameter `old` of the plugin `replaced`
    /// (`getCompatibleParamID`).
    ///
    /// `None` means the plugin has no such knob (`kResultFalse`). For a VST 2 plugin, `old` is a
    /// parameter's index.
    ///
    /// # Errors
    ///
    /// - The kind the plugin's `tresult` names, for another answer ([`ErrorKind::Refused`] for
    ///   `kInvalidArgument` and `kInternalError`).
    /// - [`ErrorKind::Malformed`]: `kResultOk` with a parameter id above `0x7FFFFFFF`, or
    ///   `kNoParamId`.
    ///
    /// See [`PluginRemapParam`] for an example.
    pub fn compatible_param(
        &self,
        replaced: &ClassId,
        old: ParamId,
    ) -> Result<Option<ParamId>, Error> {
        let op = Call::RemapParam;
        let tuid = replaced.to_tuid();
        let mut id = NO_PARAM_ID;
        // SAFETY: `[UI-thread & Initialized]`; `tuid` is a 16-byte id and `id` is the plugin's out-parameter.
        let r = unsafe {
            self.controller
                .getCompatibleParamID(&tuid, old.get(), &mut id)
        };
        answered(
            op,
            r,
            id,
            "the plugin refused to name the compatible parameter",
        )
    }
}
