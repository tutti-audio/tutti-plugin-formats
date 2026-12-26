//! Tags a plugin gives itself, such as `instrument` or `reverb`.
//!
//! A [`Descriptor`](crate::Descriptor) lists them in `features`. These constants are CLAP's
//! standard ones (`plugin-features.h`).
//!
//! # Examples
//!
//! Pick a stereo reverb:
//!
//! ```
//! use tutti_clap::{Descriptor, plugin_feature};
//!
//! fn is_stereo_reverb(plugin: &Descriptor) -> bool {
//!     plugin.has_feature(plugin_feature::REVERB) && plugin.has_feature(plugin_feature::STEREO)
//! }
//! # let _ = is_stereo_reverb;
//! ```
//!
//! There are 39 of them. A stereo instrument:
//!
//! ```no_run
//! use tutti_clap::{Descriptor, plugin_feature};
//!
//! fn is_stereo_instrument(descriptor: &Descriptor) -> bool {
//!     descriptor.has_feature(plugin_feature::INSTRUMENT) && descriptor.has_feature(plugin_feature::STEREO)
//! }
//! # let _ = is_stereo_instrument;
//! ```
//!
//! A plugin lists feature strings in its descriptor so a host can file it, filter it and decide how
//! to use it. The constants are CLAP's own spellings, in three groups of the header:
//!
//! - the plugin's type: [`INSTRUMENT`], [`AUDIO_EFFECT`], [`NOTE_EFFECT`], [`NOTE_DETECTOR`] and
//!   [`ANALYZER`];
//! - sub-categories, from [`SYNTHESIZER`] to [`MASTERING`]: what kind of instrument or effect it
//!   is;
//! - audio capabilities: [`MONO`], [`STEREO`], [`SURROUND`] and [`AMBISONIC`].
//!
//! A descriptor holds the strings as the plugin wrote them, in its order. A plugin may list any of
//! them and may list strings of its own, so a host matches the ones it knows and ignores the rest;
//! the strings compare exactly, in lowercase. The strings are also what a preset's
//! [`add_feature`](crate::MetadataReceiver::add_feature) takes.

/// The `instrument` feature.
pub const INSTRUMENT: &str = "instrument";

/// The `audio-effect` feature.
pub const AUDIO_EFFECT: &str = "audio-effect";

/// The `note-effect` feature.
pub const NOTE_EFFECT: &str = "note-effect";

/// The `note-detector` feature.
pub const NOTE_DETECTOR: &str = "note-detector";

/// The `analyzer` feature.
pub const ANALYZER: &str = "analyzer";

/// The `synthesizer` feature.
pub const SYNTHESIZER: &str = "synthesizer";

/// The `sampler` feature.
pub const SAMPLER: &str = "sampler";

/// The `drum` feature.
pub const DRUM: &str = "drum";

/// The `drum-machine` feature.
pub const DRUM_MACHINE: &str = "drum-machine";

/// The `filter` feature.
pub const FILTER: &str = "filter";

/// The `phaser` feature.
pub const PHASER: &str = "phaser";

/// The `equalizer` feature.
pub const EQUALIZER: &str = "equalizer";

/// The `de-esser` feature.
pub const DEESSER: &str = "de-esser";

/// The `phase-vocoder` feature.
pub const PHASE_VOCODER: &str = "phase-vocoder";

/// The `granular` feature.
pub const GRANULAR: &str = "granular";

/// The `frequency-shifter` feature.
pub const FREQUENCY_SHIFTER: &str = "frequency-shifter";

/// The `pitch-shifter` feature.
pub const PITCH_SHIFTER: &str = "pitch-shifter";

/// The `distortion` feature.
pub const DISTORTION: &str = "distortion";

/// The `transient-shaper` feature.
pub const TRANSIENT_SHAPER: &str = "transient-shaper";

/// The `compressor` feature.
pub const COMPRESSOR: &str = "compressor";

/// The `expander` feature.
pub const EXPANDER: &str = "expander";

/// The `gate` feature.
pub const GATE: &str = "gate";

/// The `limiter` feature.
pub const LIMITER: &str = "limiter";

/// The `flanger` feature.
pub const FLANGER: &str = "flanger";

/// The `chorus` feature.
pub const CHORUS: &str = "chorus";

/// The `delay` feature.
pub const DELAY: &str = "delay";

/// The `reverb` feature.
pub const REVERB: &str = "reverb";

/// The `tremolo` feature.
pub const TREMOLO: &str = "tremolo";

/// The `glitch` feature.
pub const GLITCH: &str = "glitch";

/// The `utility` feature.
pub const UTILITY: &str = "utility";

/// The `pitch-correction` feature.
pub const PITCH_CORRECTION: &str = "pitch-correction";

/// The `restoration` feature.
pub const RESTORATION: &str = "restoration";

/// The `multi-effects` feature.
pub const MULTI_EFFECTS: &str = "multi-effects";

/// The `mixing` feature.
pub const MIXING: &str = "mixing";

/// The `mastering` feature.
pub const MASTERING: &str = "mastering";

/// The `mono` feature.
pub const MONO: &str = "mono";

/// The `stereo` feature.
pub const STEREO: &str = "stereo";

/// The `surround` feature.
pub const SURROUND: &str = "surround";

/// The `ambisonic` feature.
pub const AMBISONIC: &str = "ambisonic";
