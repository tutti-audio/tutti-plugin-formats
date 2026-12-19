//! `clap_beattime` and `clap_sectime` (fixedpoint.h): positions as 31-bit fixed point.

use tutti_units::{Beat, RoundFrom, Seconds, TryRoundFrom};

/// How many fixed-point units make one beat (`CLAP_BEATTIME_FACTOR`).
pub const BEATTIME_FACTOR: i64 = clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;

/// How many fixed-point units make one second (`CLAP_SECTIME_FACTOR`).
pub const SECTIME_FACTOR: i64 = clap_sys::fixedpoint::CLAP_SECTIME_FACTOR;

/// A fixed-point value could not be made: the float is not finite or does not fit.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[error("{0} does not fit CLAP's 31-bit fixed point")]
pub struct OutOfFixedRange(f64);

impl OutOfFixedRange {
    /// The float that did not fit.
    #[must_use]
    pub fn value(self) -> f64 {
        self.0
    }
}

macro_rules! fixed {
    ($(#[$doc:meta])* $name:ident, $factor:ident, $float:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        #[cfg_attr(feature = "serde", serde(transparent))]
        pub struct $name(i64);

        impl $name {
            /// The fixed-point value with this raw count of `1 / 2^31` units.
            #[must_use]
            pub const fn from_raw(raw: i64) -> Self {
                Self(raw)
            }

            /// The raw count of `1 / 2^31` units.
            #[must_use]
            pub const fn raw(self) -> i64 {
                self.0
            }
        }

        impl RoundFrom<$name> for $float {
            fn round_from(value: $name) -> Self {
                $float::new(value.0 as f64 / $factor as f64)
            }
        }

        impl TryRoundFrom<$float> for $name {
            type Error = OutOfFixedRange;

            fn try_round_from(value: $float) -> Result<Self, OutOfFixedRange> {
                let scaled = (value.get() * $factor as f64).round();
                // `i64::MAX as f64` is 2^63, which is one past the range.
                if scaled.is_finite() && scaled >= i64::MIN as f64 && scaled < i64::MAX as f64 {
                    Ok(Self(scaled as i64))
                } else {
                    Err(OutOfFixedRange(value.get()))
                }
            }
        }
    };
}

fixed! {
    /// A position in beats, as `clap_beattime`: a count of `1 / 2^31` beat.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::fixedpoint::BeatTime;
    /// use tutti_units::{Beat, RoundFrom, TryRoundFrom};
    ///
    /// let time = BeatTime::try_round_from(Beat::new(1.5)).unwrap();
    /// assert_eq!(time.raw(), 3 << 30);
    /// assert_eq!(Beat::round_from(time), Beat::new(1.5));
    /// ```
    BeatTime, BEATTIME_FACTOR, Beat
}

fixed! {
    /// A position in seconds, as `clap_sectime`: a count of `1 / 2^31` second.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::fixedpoint::SecTime;
    /// use tutti_units::{RoundFrom, Seconds, TryRoundFrom};
    ///
    /// let time = SecTime::try_round_from(Seconds::new(2.0)).unwrap();
    /// assert_eq!(time.raw(), 1 << 32);
    /// assert_eq!(Seconds::round_from(time), Seconds::new(2.0));
    /// ```
    SecTime, SECTIME_FACTOR, Seconds
}
