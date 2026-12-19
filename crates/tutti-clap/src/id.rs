//! `clap_id` (id.h): an identifier, where `CLAP_INVALID_ID` is "none".

use tutti_units::Unit;

/// A CLAP identifier: any `u32` except `CLAP_INVALID_ID` (`u32::MAX`), which CLAP uses for "none".
///
/// A field that may be `CLAP_INVALID_ID` is an `Option<Id>`.
///
/// # Examples
///
/// ```
/// use tutti_clap::id::Id;
///
/// assert_eq!(Id::new(7).map(Id::get), Some(7));
/// assert_eq!(Id::new(u32::MAX), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Unit)]
#[unit(range(min = 0, max = 4294967294))]
#[unit(Serde(feature = "serde"))]
pub struct Id(u32);

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}
