//! `clap_timestamp` (timestamp.h): seconds since the Unix epoch, where 0 is "unknown".
//!
//! A [`Timestamp`] is how the preset-discovery factory dates a preset or a sound pack. It is a count of
//! whole seconds, so it is exact and cheap to store, and [`to_system_time`](Timestamp::to_system_time) turns
//! it into a [`SystemTime`] for display. CLAP uses `0` for "unknown", so [`Timestamp::UNKNOWN`] and
//! [`is_known`](Timestamp::is_known) keep that out of the arithmetic.
//!
//! # Examples
//!
//! ```
//! use tutti_clap::timestamp::Timestamp;
//!
//! assert_eq!(Timestamp::UNKNOWN.to_string(), "unknown");
//! assert_eq!(Timestamp::new(1_700_000_000).to_string(), "1700000000");
//! ```

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A point in time as CLAP gives it: the number of seconds since the Unix epoch, `0` when unknown.
///
/// It is not ordered: `0` means "unknown", which must not sort as the oldest time.
///
/// # Examples
///
/// ```
/// use std::time::{Duration, UNIX_EPOCH};
/// use tutti_clap::timestamp::Timestamp;
///
/// assert!(!Timestamp::UNKNOWN.is_known());
/// assert_eq!(Timestamp::UNKNOWN.to_system_time(), None);
///
/// let t = Timestamp::new(86_400);
/// assert_eq!(t.get(), 86_400);
/// assert_eq!(t.to_system_time(), Some(UNIX_EPOCH + Duration::from_secs(86_400)));
/// assert_eq!(Timestamp::new(u64::MAX).to_system_time(), None);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct Timestamp(u64);

impl fmt::Display for Timestamp {
    /// The seconds since the Unix epoch, or `unknown`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_known() {
            fmt::Display::fmt(&self.0, f)
        } else {
            f.write_str("unknown")
        }
    }
}

impl Timestamp {
    /// `CLAP_TIMESTAMP_UNKNOWN`.
    pub const UNKNOWN: Timestamp = Timestamp(0);

    /// The timestamp `seconds` after the Unix epoch; `0` is [`UNKNOWN`](Self::UNKNOWN).
    #[must_use]
    pub const fn new(seconds: u64) -> Self {
        Self(seconds)
    }

    /// The seconds since the Unix epoch, `0` when unknown.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    /// Whether the time is known.
    #[must_use]
    pub const fn is_known(self) -> bool {
        self.0 != 0
    }

    /// The time as a [`SystemTime`]: `None` when it is unknown or past what `SystemTime` holds.
    #[must_use]
    pub fn to_system_time(self) -> Option<SystemTime> {
        if !self.is_known() {
            return None;
        }
        UNIX_EPOCH.checked_add(Duration::from_secs(self.0))
    }
}
