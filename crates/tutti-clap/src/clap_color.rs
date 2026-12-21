use clap_sys::color::clap_color;
use color::Rgba8;

/// `CLAP_COLOR_TRANSPARENT`: every channel zero, which CLAP reads as "no colour".
pub const COLOR_TRANSPARENT: Rgba8 = Rgba8 {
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
