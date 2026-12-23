//! The sub-category strings of a class (`PlugType`, `ivstaudioprocessor.h`), which
//! [`ClassInfo::sub_categories`](crate::ClassInfo::sub_categories) splits.

/// `kFx`.
pub const FX: &str = "Fx";
/// `kInstrument`.
pub const INSTRUMENT: &str = "Instrument";
/// `kInstrumentSynth`.
pub const INSTRUMENT_SYNTH: &str = "Instrument|Synth";
/// `kSpatial`.
pub const SPATIAL: &str = "Spatial";
/// `kAnalyzer`.
pub const ANALYZER: &str = "Analyzer";
/// `kOnlyRT`.
pub const ONLY_REALTIME: &str = "OnlyRT";
/// `kOnlyOfflineProcess`.
pub const ONLY_OFFLINE_PROCESS: &str = "OnlyOfflineProcess";
/// `kNoOfflineProcess`.
pub const NO_OFFLINE_PROCESS: &str = "NoOfflineProcess";
/// `kUpDownMix`.
pub const UP_DOWN_MIX: &str = "Up-Downmix";
/// `kSurround`.
pub const SURROUND: &str = "Surround";
/// `kStereo`.
pub const STEREO: &str = "Stereo";
/// `kMono`.
pub const MONO: &str = "Mono";
