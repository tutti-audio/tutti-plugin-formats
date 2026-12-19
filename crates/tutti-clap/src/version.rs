//! `clap_version` (version.h): the CLAP version a library or a host implements.

use std::fmt;

/// A CLAP version, `major.minor.revision`: a closed record, as `clap_version` is fixed by CLAP's ABI.
///
/// Versions order by major, then minor, then revision.
///
/// # Examples
///
/// ```
/// use tutti_clap::version::Version;
///
/// assert_eq!(Version::CURRENT.to_string(), "1.2.10");
/// assert!(Version::CURRENT.is_compatible());
/// assert!(!Version { major: 0, minor: 9, revision: 0 }.is_compatible());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Version {
    /// The major version.
    pub major: u32,
    /// The minor version.
    pub minor: u32,
    /// The revision.
    pub revision: u32,
}

impl Version {
    /// The version `major.minor.revision`.
    #[must_use]
    pub const fn new(major: u32, minor: u32, revision: u32) -> Self {
        Self {
            major,
            minor,
            revision,
        }
    }

    /// The CLAP version this crate implements (1.2.10).
    pub const CURRENT: Version = Version::from_raw(clap_sys::version::CLAP_VERSION);

    pub(crate) const fn from_raw(raw: clap_sys::version::clap_version) -> Self {
        Self {
            major: raw.major,
            minor: raw.minor,
            revision: raw.revision,
        }
    }

    /// Whether a host may use a library of this version: version.h's `clap_version_is_compatible`, which
    /// returns `major >= 1` (versions before 1.0.0 were drafts) and so accepts every later major version.
    /// An [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) error carries the version that failed it.
    #[must_use]
    pub const fn is_compatible(self) -> bool {
        self.major >= 1
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.revision)
    }
}
