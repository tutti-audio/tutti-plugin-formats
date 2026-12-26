use tutti_units::{Beat, RoundFrom, Seconds, TryRoundFrom};

/// How many fixed-point units make one beat (`CLAP_BEATTIME_FACTOR`).
pub const BEATTIME_FACTOR: i64 = clap_sys::fixedpoint::CLAP_BEATTIME_FACTOR;

/// How many fixed-point units make one second (`CLAP_SECTIME_FACTOR`).
pub const SECTIME_FACTOR: i64 = clap_sys::fixedpoint::CLAP_SECTIME_FACTOR;

/// A number too large for CLAP's fixed point, or not finite.
///
/// *Fixed point* stores a fraction as a whole number of small steps.
#[derive(Clone, Copy, Debug, PartialEq, thiserror::Error)]
#[error("{0} does not fit CLAP's 31-bit fixed point")]
pub struct OutOfFixedRange(f64);

impl OutOfFixedRange {
    /// Returns the number that did not fit.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::BeatTime;
    /// use tutti_units::{Beat, TryRoundFrom};
    ///
    /// let error = BeatTime::try_round_from(Beat::new(1.0e30)).unwrap_err();
    /// assert_eq!(error.value(), 1.0e30);
    /// ```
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
            /// Creates the value with this raw count of `1 / 2^31` units.
            ///
            /// See the [type's example](Self#examples).
            #[must_use]
            pub const fn from_raw(raw: i64) -> Self {
                Self(raw)
            }

            /// Returns the raw count of `1 / 2^31` units.
            ///
            /// See the [type's example](Self#examples).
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
    /// CLAP keeps a transport position in an `i64` that counts `1 / 2^31` of the unit, so the
    /// position is exact and compares without rounding.
    ///
    /// Converting to fixed point rounds to the nearest step and can fail with [`OutOfFixedRange`]
    /// (a float that is NaN, infinite or too large); converting back cannot, though it may round
    /// as `f64` does. The conversions are [`TryRoundFrom`] and [`RoundFrom`].
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::BeatTime;
    /// use tutti_units::{Beat, RoundFrom, TryRoundFrom};
    ///
    /// let time = BeatTime::try_round_from(Beat::new(1.5)).unwrap();
    /// assert_eq!(time.raw(), 3 << 30);
    /// assert_eq!(BeatTime::from_raw(3 << 30), time);
    /// assert_eq!(Beat::round_from(time), Beat::new(1.5));
    ///
    /// let half = BeatTime::try_round_from(Beat::new(0.5)).unwrap();
    /// assert_eq!(half.raw(), tutti_clap::BEATTIME_FACTOR / 2);
    /// assert_eq!(Beat::round_from(half), Beat::new(0.5));
    /// assert!(BeatTime::try_round_from(Beat::new(f64::MAX)).is_err());
    /// ```
    BeatTime, BEATTIME_FACTOR, Beat
}

fixed! {
    /// A position in seconds, as `clap_sectime`: a count of `1 / 2^31` second.
    ///
    /// CLAP keeps a transport position in an `i64` that counts `1 / 2^31` of the unit, so the
    /// position is exact and compares without rounding.
    ///
    /// Converting to fixed point rounds to the nearest step and can fail with [`OutOfFixedRange`]
    /// (a float that is NaN, infinite or too large); converting back cannot, though it may round
    /// as `f64` does. The conversions are [`TryRoundFrom`] and [`RoundFrom`].
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::SecTime;
    /// use tutti_units::{RoundFrom, Seconds, TryRoundFrom};
    ///
    /// let time = SecTime::try_round_from(Seconds::new(2.0)).unwrap();
    /// assert_eq!(time.raw(), 1 << 32);
    /// assert_eq!(SecTime::from_raw(1 << 32), time);
    /// assert_eq!(Seconds::round_from(time), Seconds::new(2.0));
    /// ```
    SecTime, SECTIME_FACTOR, Seconds
}
