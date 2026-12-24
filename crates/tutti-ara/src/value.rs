use std::fmt;
use std::marker::PhantomData;

use tutti_units::Seconds;

use crate::error::UnknownValue;

/// Defines one id newtype per object kind: `Copy + Eq + Hash`, made by the app, never reused within a
/// controller. A source id cannot be passed where a region id is wanted.
macro_rules! object_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        pub struct $name(u64);

        impl $name {
            /// The id with this number. The app picks the numbers; the controller refuses one it already holds.
            #[must_use]
            pub const fn new(id: u64) -> Self {
                Self(id)
            }

            /// The number.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        /// The number alone.
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl From<$name> for u64 {
            fn from(id: $name) -> u64 {
                id.0
            }
        }
    };
}

object_id! {
    /// The app's id of a musical context: a tempo map and its bar and key structure (`ARAMusicalContextRef`).
    MusicalContextId
}
object_id! {
    /// The app's id of a region sequence: a track, a lane of playback regions (`ARARegionSequenceRef`).
    RegionSequenceId
}
object_id! {
    /// The app's id of an audio source: audio the plug-in may read (`ARAAudioSourceRef`).
    AudioSourceId
}
object_id! {
    /// The app's id of an audio modification: the plug-in's edits of one audio source (`ARAAudioModificationRef`).
    AudioModificationId
}
object_id! {
    /// The app's id of a playback region: a part of a modification placed on a sequence (`ARAPlaybackRegionRef`).
    PlaybackRegionId
}

/// Why a string is not a [`PersistentId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PersistentIdError(());

impl fmt::Display for PersistentIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a persistent id is a non-empty seven-bit US-ASCII string without a NUL")
    }
}

impl std::error::Error for PersistentIdError {}

fn valid_persistent_id(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b != 0 && b < 0x80)
}

/// An `ARAPersistentID`: a non-empty seven-bit US-ASCII string, compared by value (never by address).
///
/// "This ID must be unique for all audio sources within the document" and for all audio modifications:
/// the controller refuses a duplicate within the kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PersistentId<'a>(&'a str);

#[cfg(feature = "serde")]
impl serde::Serialize for PersistentId<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct("PersistentId", self.0)
    }
}

/// Borrows the text from the input, so the format must be able to lend it.
#[cfg(feature = "serde")]
impl<'de: 'a, 'a> serde::Deserialize<'de> for PersistentId<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Lent;

        impl<'de> serde::de::Visitor<'de> for Lent {
            type Value = &'de str;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a persistent id lent by the input")
            }

            fn visit_newtype_struct<D: serde::Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<&'de str, D::Error> {
                <&'de str as serde::Deserialize>::deserialize(deserializer)
            }
        }

        let text = deserializer.deserialize_newtype_struct("PersistentId", Lent)?;
        Self::new(text).ok_or_else(|| serde::de::Error::custom(PersistentIdError(())))
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for PersistentIdBuf {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "PersistentIdBuf")]
        struct Text(String);

        let Text(text) = Text::deserialize(deserializer)?;
        Self::new(text).map_err(serde::de::Error::custom)
    }
}

impl<'a> PersistentId<'a> {
    /// The id, or `None` for an empty string, a non-ASCII byte or a NUL.
    #[must_use]
    pub fn new(text: &'a str) -> Option<Self> {
        valid_persistent_id(text).then_some(Self(text))
    }

    /// The text.
    #[must_use]
    pub fn as_str(self) -> &'a str {
        self.0
    }

    /// An owned copy.
    #[must_use]
    pub fn to_owned_id(self) -> PersistentIdBuf {
        PersistentIdBuf(self.0.to_owned())
    }
}

/// The id `text`, as [`PersistentId::new`] checks it.
///
/// ```
/// use tutti_ara::PersistentId;
///
/// let id = PersistentId::try_from("song/take 2")?;
/// assert_eq!(id.as_str(), "song/take 2");
/// assert!(PersistentId::try_from("").is_err());
/// # Ok::<(), tutti_ara::PersistentIdError>(())
/// ```
impl<'a> TryFrom<&'a str> for PersistentId<'a> {
    type Error = PersistentIdError;

    fn try_from(text: &'a str) -> Result<Self, PersistentIdError> {
        Self::new(text).ok_or(PersistentIdError(()))
    }
}

impl<'a> From<&'a PersistentIdBuf> for PersistentId<'a> {
    fn from(id: &'a PersistentIdBuf) -> Self {
        id.as_id()
    }
}

/// An owned [`PersistentId`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PersistentIdBuf(String);

impl PersistentIdBuf {
    /// The id, or the error that says why the text is not one.
    ///
    /// # Errors
    ///
    /// Returns an error for an empty string, a non-ASCII byte or a NUL.
    pub fn new(text: impl Into<String>) -> Result<Self, PersistentIdError> {
        let text = text.into();
        if valid_persistent_id(&text) {
            Ok(Self(text))
        } else {
            Err(PersistentIdError(()))
        }
    }

    /// The text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The borrowed form, as the calls take an id.
    ///
    /// ```
    /// use tutti_ara::{PersistentId, PersistentIdBuf};
    ///
    /// let stored = PersistentIdBuf::new("com.example.archive.v1")?;
    /// assert_eq!(stored.as_id(), PersistentId::try_from("com.example.archive.v1")?);
    /// assert_eq!(PersistentId::from(&stored), stored.as_id());
    /// # Ok::<(), tutti_ara::PersistentIdError>(())
    /// ```
    #[must_use]
    pub fn as_id(&self) -> PersistentId<'_> {
        PersistentId(&self.0)
    }
}

impl fmt::Display for PersistentIdBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The time domain of an audio source and its modifications: seconds from the start of the audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModificationTime {}

/// The time domain of the song: playback regions, musical contexts and region sequences, in seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackTime {}

/// A span of time in one domain: where it starts and how long it lasts (`ARAContentTimeRange`; the end is
/// not part of it). The domain marker `D` is [`ModificationTime`] or [`PlaybackTime`], so a range of one
/// domain cannot be passed as the other.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(bound = ""))]
pub struct TimeRange<D> {
    start: Seconds,
    duration: Seconds,
    #[cfg_attr(feature = "serde", serde(skip))]
    _domain: PhantomData<fn() -> D>,
}

impl<D> TimeRange<D> {
    /// The range from `start` lasting `duration`. The values are checked where a call takes them: it must
    /// be finite, with a non-negative duration.
    #[must_use]
    pub const fn new(start: Seconds, duration: Seconds) -> Self {
        Self {
            start,
            duration,
            _domain: PhantomData,
        }
    }

    /// Where the range starts.
    #[must_use]
    pub const fn start(&self) -> Seconds {
        self.start
    }

    /// How long it lasts.
    #[must_use]
    pub const fn duration(&self) -> Seconds {
        self.duration
    }

    /// Whether the start is finite and the duration is finite and not negative.
    pub(crate) fn is_valid(&self) -> bool {
        let (start, duration) = (self.start.get(), self.duration.get());
        start.is_finite() && duration.is_finite() && duration >= 0.0
    }
}

impl<D> Clone for TimeRange<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D> Copy for TimeRange<D> {}

impl<D> PartialEq for TimeRange<D> {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start && self.duration == other.duration
    }
}

impl<D> fmt::Debug for TimeRange<D> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TimeRange")
            .field("start", &self.start)
            .field("duration", &self.duration)
            .finish()
    }
}

bitflags::bitflags! {
    /// How a playback region's audio is transformed (`ARAPlaybackTransformationFlags`).
    ///
    /// Without [`TIMESTRETCH`](Self::TIMESTRETCH) a region's duration in modification time and in playback
    /// time are equal. The factory lists what the plug-in supports; a region may use a subset.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct TransformationFlags: i32 {
        /// No transformation: the region plays the audio as it is.
        const NO_CHANGES = 0;
        /// The region's playback duration may differ from its modification duration.
        const TIMESTRETCH = 1 << 0;
        /// The stretch follows the musical context's tempo (needs `TIMESTRETCH`).
        const TIMESTRETCH_REFLECTING_TEMPO = 1 << 1;
        /// A content-based fade at the end of the region.
        const CONTENT_BASED_FADE_AT_TAIL = 1 << 2;
        /// A content-based fade at the start of the region.
        const CONTENT_BASED_FADE_AT_HEAD = 1 << 3;
        /// Content-based fades at both borders.
        const CONTENT_BASED_FADES = Self::CONTENT_BASED_FADE_AT_TAIL.bits() | Self::CONTENT_BASED_FADE_AT_HEAD.bits();
    }
}

bitflags::bitflags! {
    /// What a content change leaves unchanged (`ARAContentUpdateFlags`): an empty set means everything may
    /// have changed.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ContentUpdateFlags: i32 {
        /// The audio signal itself is unchanged.
        const SIGNAL_REMAINS_UNCHANGED = 1 << 0;
        /// The notes are unchanged.
        const NOTE_REMAINS_UNCHANGED = 1 << 1;
        /// The timing is unchanged.
        const TIMING_REMAINS_UNCHANGED = 1 << 2;
        /// The tuning is unchanged.
        const TUNING_REMAINS_UNCHANGED = 1 << 3;
        /// The harmonic content is unchanged.
        const HARMONIC_REMAINS_UNCHANGED = 1 << 4;
    }
}

/// A type of musical content (`ARAContentType`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ContentTypeId {
    /// Notes (`kARAContentTypeNotes`).
    Notes,
    /// Tempo entries.
    TempoEntries,
    /// Bar signatures.
    BarSignatures,
    /// Static tuning.
    StaticTuning,
    /// Key signatures.
    KeySignatures,
    /// Sheet chords.
    SheetChords,
}

impl ContentTypeId {
    /// The value the header gives the type.
    #[must_use]
    pub const fn to_raw(self) -> i32 {
        match self {
            Self::Notes => 10,
            Self::TempoEntries => 20,
            Self::BarSignatures => 21,
            Self::StaticTuning => 31,
            Self::KeySignatures => 42,
            Self::SheetChords => 45,
        }
    }
}

impl TryFrom<i32> for ContentTypeId {
    type Error = UnknownValue;

    /// The type with this value.
    fn try_from(raw: i32) -> Result<Self, UnknownValue> {
        Ok(match raw {
            10 => Self::Notes,
            20 => Self::TempoEntries,
            21 => Self::BarSignatures,
            31 => Self::StaticTuning,
            42 => Self::KeySignatures,
            45 => Self::SheetChords,
            other => return Err(UnknownValue::new("content type", other)),
        })
    }
}

/// How an analysis of an audio source stands (`ARAAnalysisProgressState`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AnalysisState {
    /// The analysis started (the first state; a plug-in that finished before it was polled may skip it).
    Started,
    /// The analysis is running.
    Updated,
    /// The analysis is complete (the last state).
    Completed,
}

impl AnalysisState {
    pub(crate) fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            0 => Some(Self::Started),
            1 => Some(Self::Updated),
            2 => Some(Self::Completed),
            _ => None,
        }
    }
}

/// The spatial arrangement of an audio source's channels, in the data type of the companion API the
/// controller was created for ([`Companion`](crate::Companion)): "Host shall use the data type associated
/// with the companion API that was used to create the respective document controller". A source of two
/// channels or fewer may use [`Undefined`](Self::Undefined).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ChannelArrangement {
    /// No arrangement is given (mono or stereo).
    Undefined,
    /// A VST 3 `SpeakerArrangement`.
    Vst3(u64),
    /// A Core Audio channel layout, for an Audio Unit: its `AudioChannelLayoutTag`, whose low 16 bits are the source's
    /// number of channels. The two tags that say the layout is in other fields (`UseChannelDescriptions` and
    /// `UseChannelBitmap`) are refused, as ARA advises against them.
    CoreAudio(u32),
    /// A CLAP surround channel map: one byte per channel, `channel_count` of them.
    ClapMap(Vec<u8>),
    /// A CLAP ambisonic arrangement (`kARAChannelArrangementCLAPAmbisonicInfo`).
    ClapAmbisonic(ClapAmbisonic),
}

/// The ordering and normalization of a CLAP ambisonic source (the data of `kARAChannelArrangementCLAPAmbisonicInfo`).
///
/// The header says the data is `clap_ambisonic_info`; CLAP's headers define no struct of that name, and
/// `clap_ambisonic_config` (two `u32`, the ordering then the normalization) is what the binding writes. The
/// values are CLAP's, which the checked constructor holds: ordering `0` FuMa or `1` ACN, normalization `0` MaxN,
/// `1` SN3D, `2` N3D, `3` SN2D or `4` N2D. The numbers are CLAP's wire values and cross the ABI as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "(u32, u32)", into = "(u32, u32)"))]
pub struct ClapAmbisonic {
    ordering: u32,
    normalization: u32,
}

impl ClapAmbisonic {
    /// The arrangement, or `None` for an ordering or a normalization CLAP does not define.
    #[must_use]
    pub const fn new(ordering: u32, normalization: u32) -> Option<Self> {
        if ordering <= 1 && normalization <= 4 {
            Some(Self {
                ordering,
                normalization,
            })
        } else {
            None
        }
    }

    /// The ordering and the normalization, as CLAP numbers them.
    #[must_use]
    pub const fn get(self) -> (u32, u32) {
        (self.ordering, self.normalization)
    }
}

impl From<ClapAmbisonic> for (u32, u32) {
    fn from(arrangement: ClapAmbisonic) -> Self {
        arrangement.get()
    }
}

/// An ordering or a normalization CLAP does not define: the pair that was given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidAmbisonic((u32, u32));

impl fmt::Display for InvalidAmbisonic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the ambisonic (ordering, normalization) {:?} is not CLAP's: ordering 0..=1, normalization 0..=4",
            self.0
        )
    }
}

impl std::error::Error for InvalidAmbisonic {}

impl TryFrom<(u32, u32)> for ClapAmbisonic {
    type Error = InvalidAmbisonic;

    fn try_from((ordering, normalization): (u32, u32)) -> Result<Self, InvalidAmbisonic> {
        Self::new(ordering, normalization).ok_or(InvalidAmbisonic((ordering, normalization)))
    }
}

/// The ARA API generation a controller speaks (`ARAAPIGeneration`). The binding speaks `2_0_Final` and up;
/// the draft generations and `1_0_Final` are not spoken.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Generation {
    /// `kARAAPIGeneration_2_0_Final`.
    V2_0Final,
    /// `kARAAPIGeneration_2_3_Final`: adds `notifyDocumentDataChanged`.
    V2_3Final,
}

impl Generation {
    /// The generations the binding speaks, oldest first.
    pub const ALL: [Generation; 2] = [Self::V2_0Final, Self::V2_3Final];

    /// The newest generation the binding speaks: what to ask [`Factory::initialize`](crate::Factory::initialize)
    /// for, which takes it as "at most".
    ///
    /// ```
    /// use tutti_ara::Generation;
    ///
    /// assert_eq!(Generation::ALL.last(), Some(&Generation::LATEST));
    /// ```
    pub const LATEST: Generation = Self::V2_3Final;

    /// The value the header gives the generation.
    #[must_use]
    pub const fn to_raw(self) -> i32 {
        match self {
            Self::V2_0Final => tutti_ara_sys::kARAAPIGeneration_2_0_Final,
            Self::V2_3Final => tutti_ara_sys::kARAAPIGeneration_2_3_Final,
        }
    }
}

/// The generation with this value; an error for one the binding does not speak.
///
/// ```
/// use tutti_ara::Generation;
///
/// assert_eq!(Generation::try_from(Generation::V2_0Final.to_raw()), Ok(Generation::V2_0Final));
/// assert!(Generation::try_from(-1).is_err());
/// ```
impl TryFrom<i32> for Generation {
    type Error = UnknownValue;

    fn try_from(raw: i32) -> Result<Self, UnknownValue> {
        match raw {
            tutti_ara_sys::kARAAPIGeneration_2_0_Final => Ok(Self::V2_0Final),
            tutti_ara_sys::kARAAPIGeneration_2_3_Final => Ok(Self::V2_3Final),
            other => Err(UnknownValue::new("generation", other)),
        }
    }
}

impl fmt::Display for Generation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::V2_0Final => "2.0 Final",
            Self::V2_3Final => "2.3 Final",
        })
    }
}
