//! Audio Units for `tutti-au`'s tests: version 3 units and a version 2 unit, registered in the test's own process
//! with Apple's call for that, so nothing is installed or signed.
//!
//! It is independent of `tutti-au`: it is written on Apple's interface alone.
#![cfg(target_os = "macos")]

mod music;
mod seen;
mod v2;
mod v3;

pub use music::{CUTOFF, GAIN, MIDI_PROCESSOR, MODE, MUSIC_EFFECT};
pub use seen::{Seen, take_seen};
pub use v2::V2_EFFECT;
pub use v3::{MANUFACTURER, NAME, VERSION, Variant, register};
