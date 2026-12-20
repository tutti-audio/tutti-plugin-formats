//! `IParameterFunctionName` (`ivstparameterfunctionname.h`) and `IRemapParamID` (`ivstremapparamid.h`): two ways
//! to find a parameter without knowing its id.
//!
//! [`PluginParamFunction::param_for_function`] asks "which parameter is the compressor's gain reduction?" by the
//! names of [`function_name`]; [`PluginRemapParam::compatible_param`] asks "which parameter of yours replaces
//! parameter 5 of the plugin I am replacing you for?", so that automation of the old plugin plays on the new.
//!
//! # Errors
//!
//! Calls fail with [`Operation::ParamFunction`] or [`Operation::RemapParam`]. `kResultFalse` is `Ok(None)`.
//!
//! - [`ErrorKind::InvalidInput`], without calling the plugin, for a function name with a NUL
//!   (`param_for_function` only);
//! - the kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`)
//!   for an answer other than `kResultOk` and `kResultFalse`;
//! - [`ErrorKind::Malformed`] for a `kResultOk` answer whose parameter id is above `0x7FFFFFFF` or
//!   `kNoParamId`: `kResultOk` means a parameter was found.
//!
//! # Examples
//!
//! The parameter that is a compressor's gain reduction, in the plugin's first unit:
//!
//! ```no_run
//! use tutti_vst3::ext::param_names::function_name;
//! use tutti_vst3::id::UnitId;
//! use tutti_vst3::plugin::{Inactive, Plugin};
//! use tutti_vst3::tutti_units::ParamId;
//!
//! fn gain_reduction(plugin: &mut Plugin<Inactive>) -> Result<Option<ParamId>, tutti_vst3::Error> {
//!     let Some(view) = plugin.param_function() else { return Ok(None) };
//!     view.param_for_function(UnitId::new(0).unwrap(), function_name::COMP_GAIN_REDUCTION)
//! }
//! # let _ = gain_reduction;
//! ```
//!
//! [`Operation::ParamFunction`]: crate::Operation::ParamFunction
//! [`Operation::RemapParam`]: crate::Operation::RemapParam
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed

use std::ffi::CString;
use std::fmt;
use std::marker::PhantomData;

use tutti_units::ParamId;
use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::Steinberg::Vst::{
    IParameterFunctionName, IParameterFunctionNameTrait, IRemapParamID, IRemapParamIDTrait,
};
use tutti_vst3_sys::Steinberg::tresult;

use crate::error::{Error, ErrorKind, Operation};
use crate::id::{ClassId, UnitId, param_id};
use crate::plugin::{Main, Parts};
use crate::tresult::{Reading, read, refusal};

/// The function names of `ivstparameterfunctionname.h` (`FunctionNameType`).
pub mod function_name {
    /// The compressor's gain reduction (`kCompGainReduction`).
    pub const COMP_GAIN_REDUCTION: &str = "Comp:GainReduction";
    /// The compressor's greatest gain reduction (`kCompGainReductionMax`).
    pub const COMP_GAIN_REDUCTION_MAX: &str = "Comp:GainReductionMax";
    /// The compressor's held peak of gain reduction (`kCompGainReductionPeakHold`).
    pub const COMP_GAIN_REDUCTION_PEAK_HOLD: &str = "Comp:GainReductionPeakHold";
    /// The compressor's reset of its greatest gain reduction (`kCompResetGainReductionMax`).
    pub const COMP_RESET_GAIN_REDUCTION_MAX: &str = "Comp:ResetGainReductionMax";
    /// Low latency mode, 0 off and 1 on (`kLowLatencyMode`).
    pub const LOW_LATENCY_MODE: &str = "LowLatencyMode";
    /// The mix of dry and wet signal, 0 dry to 1 wet (`kDryWetMix`).
    pub const DRY_WET_MIX: &str = "DryWetMix";
    /// Randomization of some parameters (`kRandomize`).
    pub const RANDOMIZE: &str = "Randomize";
    /// A panner's center on the left to right axis (`kPanPosCenterX`).
    pub const PAN_POS_CENTER_X: &str = "PanPosCenterX";
    /// A panner's center on the front to rear axis (`kPanPosCenterY`).
    pub const PAN_POS_CENTER_Y: &str = "PanPosCenterY";
    /// A panner's center on the bottom to top axis (`kPanPosCenterZ`).
    pub const PAN_POS_CENTER_Z: &str = "PanPosCenterZ";
}

/// The `kNoParamId` the header uses for "none".
const NO_PARAM_ID: u32 = u32::MAX;

/// The answer of a call that finds a parameter: `kResultOk` with the id, `kResultFalse` with none. The id of an
/// `kResultOk` answer is a parameter's, so `kNoParamId` there contradicts the answer (the header's example
/// answers `kResultOk` only for `paramID != kNoParamId`), as does any id above `0x7FFFFFFF`.
fn answered(
    op: Operation,
    r: tresult,
    id: u32,
    reason: &'static str,
) -> Result<Option<ParamId>, Error> {
    match read(r) {
        Reading::Ok => param_id(id).map(Some).ok_or_else(|| {
            Error::malformed(
                op,
                "the plugin answered kResultOk with a parameter id above 0x7FFFFFFF (or kNoParamId)",
            )
        }),
        Reading::False => Ok(None),
        _ => Err(refusal(op, r, reason)),
    }
}

/// The parameters by function (`IParameterFunctionName`): the view
/// [`Plugin::param_function`](crate::plugin::Plugin::param_function) gives.
///
/// The call is `[UI-thread & (Initialized | Connected)]`, and the view is `!Send`.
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

    /// The parameter of the unit `unit` that has the function `function` (`getParameterIDFromFunctionName`);
    /// `None` when the plugin answers `kResultFalse`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for a `function` with a NUL (the plugin is not called); the kind the plugin's
    /// `tresult` names ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`) for an answer other
    /// than `kResultOk` and `kResultFalse`;
    /// [`ErrorKind::Malformed`] for a `kResultOk` answer with a parameter id above `0x7FFFFFFF` or `kNoParamId`.
    pub fn param_for_function(
        &self,
        unit: UnitId,
        function: &str,
    ) -> Result<Option<ParamId>, Error> {
        let op = Operation::ParamFunction;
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

/// The parameters that replace another plugin's (`IRemapParamID`): the view
/// [`Plugin::remap_param`](crate::plugin::Plugin::remap_param) gives.
///
/// The call is `[UI-thread & Initialized]`, and the view is `!Send`.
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

    /// The parameter of this plugin that replaces the parameter `old` of the plugin `replaced`
    /// (`getCompatibleParamID`); `None` when the plugin answers `kResultFalse`. For a VST 2 plugin `old` is a
    /// parameter's index.
    ///
    /// # Errors
    ///
    /// The kind the plugin's `tresult` names ([`ErrorKind::Refused`] for `kInvalidArgument` and
    /// `kInternalError`) for an answer other than `kResultOk` and `kResultFalse`;
    /// [`ErrorKind::Malformed`] for a `kResultOk` answer with a parameter id above `0x7FFFFFFF` or `kNoParamId`.
    pub fn compatible_param(
        &self,
        replaced: &ClassId,
        old: ParamId,
    ) -> Result<Option<ParamId>, Error> {
        let op = Operation::RemapParam;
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
