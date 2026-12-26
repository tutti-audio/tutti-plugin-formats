//! The words a preset can use for how it sounds, such as "Dark" or "Clean".
//!
//! These are the values of [`preset_attribute::CHARACTER`](crate::preset_attribute::CHARACTER). A
//! plugin may give other strings, and the binding does not check them.
//!
//! # Examples
//!
//! Offer a user's search words as the header spells them:
//!
//! ```
//! use tutti_vst3::musical_character;
//!
//! let filters = [musical_character::DARK, musical_character::ANALOG];
//! assert_eq!(filters, ["Dark", "Analog"]);
//! ```
//!
//! # Specification
//!
//! `MusicalCharacter` (`vstpresetkeys.h`).

/// `"Mono"` (`kMono`).
pub const MONO: &str = "Mono";
/// `"Poly"` (`kPoly`).
pub const POLY: &str = "Poly";
/// `"Split"` (`kSplit`).
pub const SPLIT: &str = "Split";
/// `"Layer"` (`kLayer`).
pub const LAYER: &str = "Layer";
/// `"Glide"` (`kGlide`).
pub const GLIDE: &str = "Glide";
/// `"Glissando"` (`kGlissando`).
pub const GLISSANDO: &str = "Glissando";
/// `"Major"` (`kMajor`).
pub const MAJOR: &str = "Major";
/// `"Minor"` (`kMinor`).
pub const MINOR: &str = "Minor";
/// `"Single"` (`kSingle`).
pub const SINGLE: &str = "Single";
/// `"Ensemble"` (`kEnsemble`).
pub const ENSEMBLE: &str = "Ensemble";
/// `"Acoustic"` (`kAcoustic`).
pub const ACOUSTIC: &str = "Acoustic";
/// `"Electric"` (`kElectric`).
pub const ELECTRIC: &str = "Electric";
/// `"Analog"` (`kAnalog`).
pub const ANALOG: &str = "Analog";
/// `"Digital"` (`kDigital`).
pub const DIGITAL: &str = "Digital";
/// `"Vintage"` (`kVintage`).
pub const VINTAGE: &str = "Vintage";
/// `"Modern"` (`kModern`).
pub const MODERN: &str = "Modern";
/// `"Old"` (`kOld`).
pub const OLD: &str = "Old";
/// `"New"` (`kNew`).
pub const NEW: &str = "New";
/// `"Clean"` (`kClean`).
pub const CLEAN: &str = "Clean";
/// `"Distorted"` (`kDistorted`).
pub const DISTORTED: &str = "Distorted";
/// `"Dry"` (`kDry`).
pub const DRY: &str = "Dry";
/// `"Processed"` (`kProcessed`).
pub const PROCESSED: &str = "Processed";
/// `"Harmonic"` (`kHarmonic`).
pub const HARMONIC: &str = "Harmonic";
/// `"Dissonant"` (`kDissonant`).
pub const DISSONANT: &str = "Dissonant";
/// `"Clear"` (`kClear`).
pub const CLEAR: &str = "Clear";
/// `"Noisy"` (`kNoisy`).
pub const NOISY: &str = "Noisy";
/// `"Thin"` (`kThin`).
pub const THIN: &str = "Thin";
/// `"Rich"` (`kRich`).
pub const RICH: &str = "Rich";
/// `"Dark"` (`kDark`).
pub const DARK: &str = "Dark";
/// `"Bright"` (`kBright`).
pub const BRIGHT: &str = "Bright";
/// `"Cold"` (`kCold`).
pub const COLD: &str = "Cold";
/// `"Warm"` (`kWarm`).
pub const WARM: &str = "Warm";
/// `"Metallic"` (`kMetallic`).
pub const METALLIC: &str = "Metallic";
/// `"Wooden"` (`kWooden`).
pub const WOODEN: &str = "Wooden";
/// `"Glass"` (`kGlass`).
pub const GLASS: &str = "Glass";
/// `"Plastic"` (`kPlastic`).
pub const PLASTIC: &str = "Plastic";
/// `"Percussive"` (`kPercussive`).
pub const PERCUSSIVE: &str = "Percussive";
/// `"Soft"` (`kSoft`).
pub const SOFT: &str = "Soft";
/// `"Fast"` (`kFast`).
pub const FAST: &str = "Fast";
/// `"Slow"` (`kSlow`).
pub const SLOW: &str = "Slow";
/// `"Short"` (`kShort`).
pub const SHORT: &str = "Short";
/// `"Long"` (`kLong`).
pub const LONG: &str = "Long";
/// `"Attack"` (`kAttack`).
pub const ATTACK: &str = "Attack";
/// `"Release"` (`kRelease`).
pub const RELEASE: &str = "Release";
/// `"Decay"` (`kDecay`).
pub const DECAY: &str = "Decay";
/// `"Sustain"` (`kSustain`).
pub const SUSTAIN: &str = "Sustain";
/// `"Fast Attack"` (`kFastAttack`).
pub const FAST_ATTACK: &str = "Fast Attack";
/// `"Slow Attack"` (`kSlowAttack`).
pub const SLOW_ATTACK: &str = "Slow Attack";
/// `"Short Release"` (`kShortRelease`).
pub const SHORT_RELEASE: &str = "Short Release";
/// `"Long Release"` (`kLongRelease`).
pub const LONG_RELEASE: &str = "Long Release";
/// `"Static"` (`kStatic`).
pub const STATIC: &str = "Static";
/// `"Moving"` (`kMoving`).
pub const MOVING: &str = "Moving";
/// `"Loop"` (`kLoop`).
pub const LOOP: &str = "Loop";
/// `"One Shot"` (`kOneShot`).
pub const ONE_SHOT: &str = "One Shot";
