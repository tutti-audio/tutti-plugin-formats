use std::fmt;

use tutti_units::Unit;

/// How much a unit spends on quality: 0 is the least work, 127 the best sound.
///
/// Set it with [`Plugin::set_render_quality`](crate::Plugin::set_render_quality). What a unit does
/// with it is its own choice, and many ignore it.
///
/// # Examples
///
/// ```
/// use tutti_au::RenderQuality;
///
/// assert_eq!(RenderQuality::new(64).map(RenderQuality::get), Some(64));
/// assert_eq!(RenderQuality::new(128), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Unit)]
#[unit(range(min = 0, max = 127))]
#[unit(Serde(feature = "serde"))]
pub struct RenderQuality(u8);

impl fmt::Display for RenderQuality {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
