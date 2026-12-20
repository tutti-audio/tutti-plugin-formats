//! `color.h`: CLAP's colour is an [`color::Rgba8`], converted field by field.
//!
//! `clap_color` holds `alpha`, `red`, `green` and `blue` bytes. The binding uses [`color::Rgba8`] wherever CLAP
//! has a colour (a track's colour), so an app handles one colour type. Alpha `0` is fully
//! transparent. [`TRANSPARENT`] is `CLAP_COLOR_TRANSPARENT`, the colour CLAP uses for "no colour".
//!
//! # Examples
//!
//! ```
//! use tutti_clap::clap_color::TRANSPARENT;
//! use tutti_clap::color::Rgba8;
//!
//! let orange = Rgba8 { r: 255, g: 128, b: 0, a: 255 };
//! assert_ne!(orange, TRANSPARENT);
//! assert_eq!(TRANSPARENT.a, 0);
//! ```

use clap_sys::color::clap_color;
use color::Rgba8;

/// `CLAP_COLOR_TRANSPARENT`: every channel zero, which CLAP reads as "no colour".
pub const TRANSPARENT: Rgba8 = Rgba8 {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

/// A colour as the C struct: alpha, red, green and blue to `a`, `r`, `g` and `b` of the `Rgba8`.
pub(crate) fn to_c(color: Rgba8) -> clap_color {
    clap_color {
        alpha: color.a,
        red: color.r,
        green: color.g,
        blue: color.b,
    }
}
