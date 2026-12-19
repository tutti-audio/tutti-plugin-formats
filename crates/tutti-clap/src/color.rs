//! `clap_color` (color.h): an ARGB colour.

use clap_sys::color::clap_color;

/// A colour: one byte per channel (`clap_color`).
///
/// # Examples
///
/// ```
/// use tutti_clap::color::Color;
///
/// assert_eq!(Color::TRANSPARENT.alpha, 0);
/// let red = Color { alpha: 255, red: 255, green: 0, blue: 0 };
/// assert_ne!(red, Color::TRANSPARENT);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    /// Opacity: 0 is fully transparent.
    pub alpha: u8,
    /// Red.
    pub red: u8,
    /// Green.
    pub green: u8,
    /// Blue.
    pub blue: u8,
}

impl Color {
    /// `CLAP_COLOR_TRANSPARENT`: every channel zero.
    pub const TRANSPARENT: Color = Color {
        alpha: 0,
        red: 0,
        green: 0,
        blue: 0,
    };
}

impl From<Color> for clap_color {
    fn from(c: Color) -> Self {
        clap_color {
            alpha: c.alpha,
            red: c.red,
            green: c.green,
            blue: c.blue,
        }
    }
}

impl From<clap_color> for Color {
    fn from(c: clap_color) -> Self {
        Color {
            alpha: c.alpha,
            red: c.red,
            green: c.green,
            blue: c.blue,
        }
    }
}
