use clap_sys::color::clap_color;
use rgb::RGBA8;

/// The color that means "no colour": every channel zero (`CLAP_COLOR_TRANSPARENT`).
///
/// CLAP's `clap_color` has `alpha`, `red`, `green` and `blue` bytes. Wherever CLAP has a color (a
/// track's color), this crate uses [`rgb::RGBA8`], converted field by field. Alpha `0` is fully
/// transparent.
///
/// # Examples
///
/// ```
/// use tutti_clap::COLOR_TRANSPARENT;
/// use tutti_clap::rgb::RGBA8;
///
/// let orange = RGBA8 { r: 255, g: 128, b: 0, a: 255 };
/// assert_ne!(orange, COLOR_TRANSPARENT);
/// assert_eq!(COLOR_TRANSPARENT.a, 0);
/// ```
pub const COLOR_TRANSPARENT: RGBA8 = RGBA8 {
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
