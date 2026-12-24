//! Audio Units for `tutti-au`'s tests: a version 3 unit in several variants, registered in the test's own process
//! with Apple's call for that, so nothing is installed or signed.
//!
//! It is independent of `tutti-au`: it is written on Apple's interface alone.
#![cfg(target_os = "macos")]

mod v3;

pub use v3::{MANUFACTURER, NAME, VERSION, Variant, register};
