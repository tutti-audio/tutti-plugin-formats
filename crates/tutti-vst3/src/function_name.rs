//! Names by which a host finds a parameter that has a well-known job.
//!
//! A plugin can say which of its parameters is, for instance, the dry/wet mix. Ask with
//! [`param_for_function`](crate::PluginParamFunction::param_for_function) and one of these names
//! (`FunctionNameType`, `ivstparameterfunctionname.h`).

/// The compressor's gain reduction (`kCompGainReduction`).
pub const COMP_GAIN_REDUCTION: &str = "Comp:GainReduction";
/// The compressor's greatest gain reduction (`kCompGainReductionMax`).
pub const COMP_GAIN_REDUCTION_MAX: &str = "Comp:GainReductionMax";
/// The compressor's peak-hold value of gain reduction (`kCompGainReductionPeakHold`).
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
