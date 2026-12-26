use std::fmt;

/// A CLAP version, `major.minor.revision`: a closed record, as `clap_version` is fixed by CLAP's
/// ABI.
///
/// Versions order by major, then minor, then revision.
///
/// # Examples
///
/// ```
/// use tutti_clap::Version;
///
/// assert_eq!(Version::CURRENT.to_string(), "1.2.10");
/// let library = Version::new(1, 1, 0);
/// assert!(library.is_compatible());
/// assert!(library < Version::CURRENT);
/// assert!(Version::CURRENT.is_compatible());
/// assert!(!Version { major: 0, minor: 9, revision: 0 }.is_compatible());
/// ```
///
/// A library, a plugin descriptor and a host each carry the CLAP version they were built against.
/// [`Version::CURRENT`] is the one this crate implements;
/// [`Entry::clap_version`](crate::Entry::clap_version) and
/// [`Descriptor::clap_version`](crate::Descriptor::clap_version) give a library's and a plugin's.
/// [`is_compatible`](Version::is_compatible) is the rule CLAP gives a host for using them, and it
/// is applied when a library is opened and a descriptor read: a failure is an
/// [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) error, whose
/// [`clap_version`](crate::Error::clap_version) is the version that failed.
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
    /// Creates the version `major.minor.revision`.
    ///
    /// See the [type's example](Self#examples).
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

    /// Returns `true` if a host may use a library of this version.
    ///
    /// This is version.h's `clap_version_is_compatible`, which returns `major >= 1` (versions
    /// before 1.0.0 were drafts) and so accepts every later major version. An
    /// [`ErrorKind::Incompatible`](crate::ErrorKind::Incompatible) error carries the version that
    /// failed it.
    ///
    /// # Examples
    ///
    /// See the [type's example](Self#examples).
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
