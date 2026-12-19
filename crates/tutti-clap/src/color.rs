//! `color.h`: CLAP's colour is an [`rgb::RGBA8`], converted field by field.

use clap_sys::color::clap_color;
use rgb::RGBA8;

/// `CLAP_COLOR_TRANSPARENT`: every channel zero.
pub const TRANSPARENT: RGBA8 = RGBA8 {
    r: 0,
    g: 0,
    b: 0,
    a: 0,
};

/// A colour as the C struct: alpha, red, green and blue to `a`, `r`, `g` and `b` of the `RGBA8`.
pub(crate) fn to_c(color: RGBA8) -> clap_color {
    clap_color {
        alpha: color.a,
        red: color.r,
        green: color.g,
        blue: color.b,
    }
}
