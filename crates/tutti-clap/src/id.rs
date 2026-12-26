use tutti_units::Unit;

/// A number that names something in a plugin, such as a port or a page.
///
/// It is any `u32` except `CLAP_INVALID_ID` (`u32::MAX`), which CLAP uses for "none".
///
/// A field that may be `CLAP_INVALID_ID` is an `Option<Id>`.
///
/// # Examples
///
/// ```
/// use tutti_clap::Id;
///
/// assert_eq!(Id::new(7).map(Id::get), Some(7));
/// let port = Id::new(3).unwrap();
/// assert_eq!(port.get(), 3);
/// assert_eq!(port.to_string(), "3");
/// assert_eq!(Id::new(u32::MAX), None);
/// ```
///
/// CLAP names ports, parameters, configurations and pages by such a number, so a field that may be
/// "none" is an `Option<Id>` and a plain `Id` is always a real one. A parameter's id is its own
/// type, [`tutti_param::ParamId`], not an `Id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Unit)]
#[unit(range(min = 0, max = 4294967294))]
#[unit(Serde(feature = "serde"))]
pub struct Id(u32);

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, f)
    }
}
