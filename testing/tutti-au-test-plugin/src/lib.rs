//! Audio Units for `tutti-au`'s tests: version 3 units and a version 2 unit, registered in the test's own process
//! with Apple's call for that, so nothing is installed or signed.
//!
//! It is independent of `tutti-au`: it is written on Apple's interface alone.
#![cfg(target_os = "macos")]

mod music;
mod seen;
mod v2;
mod v3;
mod view;

pub use music::{CUTOFF, GAIN, Gesture, LastUnit, MIDI_PROCESSOR, MODE, MUSIC_EFFECT};
pub use seen::{Seen, set_asks_transport, take_seen};
pub use v2::{Extension, V2_EFFECT, register_extended};
pub use v3::{MANUFACTURER, NAME, VERSION, Variant, register};
pub use view::VIEW_SIZE;
