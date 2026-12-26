//! The words a plugin uses to say what kind it is, such as an effect or a synth.
//!
//! A host groups plugins in its menus by them.
//! [`ClassInfo::sub_categories`](crate::ClassInfo::sub_categories) gives a plugin's words one by
//! one.
//!
//! # Examples
//!
//! Is this plugin an instrument?
//!
//! ```
//! use tutti_vst3::plug_type;
//! # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
//! # use tutti_vst3::{Host, Module};
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let path = tutti_vst3_test_plugin::library_path();
//! # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
//! # let module = Module::open(main, path)?;
//! # let factory = module.factory(main);
//! # let class = factory.class_infos()?.nth(2).ok_or("no class")??;
//! # let _ = Host::new(main, "my host")?;
//! // `class` is one of `Factory::class_infos`.
//! assert!(class.sub_categories().any(|word| word == plug_type::INSTRUMENT));
//! # Ok(())
//! # }
//! ```
//!
//! # Specification
//!
//! `PlugType` (`ivstaudioprocessor.h`). A class says several words as one string, joined by `|`.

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
