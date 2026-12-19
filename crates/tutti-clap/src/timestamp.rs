//! `clap_timestamp` (timestamp.h): seconds since the Unix epoch, where 0 is "unknown".

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A point in time as CLAP gives it: the number of seconds since the Unix epoch, `0` when unknown.
///
/// # Examples
///
/// ```
/// use std::time::{Duration, SystemTime, UNIX_EPOCH};
/// use tutti_clap::timestamp::Timestamp;
///
/// assert!(!Timestamp::UNKNOWN.is_known());
/// assert_eq!(Option::<SystemTime>::from(Timestamp::UNKNOWN), None);
///
/// let t = Timestamp::new(86_400);
/// assert_eq!(t.get(), 86_400);
/// assert_eq!(Option::<SystemTime>::from(t), Some(UNIX_EPOCH + Duration::from_secs(86_400)));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(u64);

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
}

impl From<Timestamp> for Option<SystemTime> {
    /// `None` when the timestamp is unknown or past what `SystemTime` holds.
    fn from(timestamp: Timestamp) -> Self {
        if !timestamp.is_known() {
            return None;
        }
        UNIX_EPOCH.checked_add(Duration::from_secs(timestamp.0))
    }
}
