use std::fmt;
use std::marker::PhantomData;

use tutti_units::Seconds;

use crate::error::UnknownValue;

/// Defines one id newtype per object kind: `Copy + Eq + Hash`, made by the app, never reused within
/// a controller. A source id cannot be passed where a region id is wanted.
macro_rules! object_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
        pub struct $name(u64);

        impl $name {
            /// Creates the id with this number.
            ///
            /// See [`MusicalContextId`] for an example.
            #[must_use]
            pub const fn new(id: u64) -> Self {
                Self(id)
            }

            /// Returns the number.
            ///
            /// See [`MusicalContextId`] for an example.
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
    /// The number your application gives a musical context: the song's tempo and bars.
    ///
    /// The plug-in's model has six kinds of object, and each kind has its own id type, so that one
    /// cannot be passed where another is wanted. You pick the numbers. The controller refuses a
    /// number it already holds for that kind. See the [crate page](crate#the-model) for how the
    /// objects fit together.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::{AudioSourceId, PlaybackRegionId};
    ///
    /// // The same number names one source and, separately, one region.
    /// let take = AudioSourceId::new(1);
    /// let chorus = PlaybackRegionId::new(1);
    /// assert_eq!(take.get(), chorus.get());
    /// assert_eq!(take.to_string(), "1");
    /// assert_eq!(u64::from(take), 1);
    /// ```
    MusicalContextId
}
object_id! {
    /// The number your application gives a region sequence: a track, which holds playback regions.
    ///
    /// See [`MusicalContextId`] for how ids work.
    RegionSequenceId
}
object_id! {
    /// The number your application gives an audio source: a recording the plug-in may read.
    ///
    /// See [`MusicalContextId`] for how ids work.
    AudioSourceId
}
object_id! {
    /// The number your application gives an audio modification: the plug-in's edits of one audio
    /// source.
    ///
    /// See [`MusicalContextId`] for how ids work.
    AudioModificationId
}
object_id! {
    /// The number your application gives a playback region: a part of a modification placed on a
    /// track.
    ///
    /// See [`MusicalContextId`] for how ids work.
    PlaybackRegionId
}

/// The error for a string that cannot be a [`PersistentId`].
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

/// A name for a recording or an edit that stays the same when the song is saved and reopened.
///
/// The plug-in saves its work under this name, so that it can find the right object after a reload,
/// when ids and addresses may differ. It is non-empty seven-bit US-ASCII with no NUL, and is
/// compared by value.
///
/// "This ID must be unique for all audio sources within the document" (`ARAPersistentID`), and
/// likewise for all audio modifications: the controller refuses a second one of the same kind.
///
/// # Examples
///
/// ```
/// use tutti_ara::PersistentId;
///
/// let take = PersistentId::new("vocal-take-1").unwrap();
/// assert_eq!(take.as_str(), "vocal-take-1");
/// // Empty text and text outside ASCII are refused.
/// assert_eq!(PersistentId::new(""), None);
/// assert_eq!(PersistentId::new("café"), None);
/// // To keep it, take an owned copy.
/// let stored = take.to_owned_id();
/// assert_eq!(stored.as_id(), take);
/// ```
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
    /// Returns the id, or `None` for an empty string, a non-ASCII byte or a NUL.
    ///
    /// See [`PersistentId`] for an example.
    #[must_use]
    pub fn new(text: &'a str) -> Option<Self> {
        valid_persistent_id(text).then_some(Self(text))
    }

    /// Returns the text.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::PersistentId;
    ///
    /// assert_eq!(PersistentId::new("vocal-take-1").unwrap().as_str(), "vocal-take-1");
    /// assert_eq!(PersistentId::new(""), None);
    /// ```
    #[must_use]
    pub fn as_str(self) -> &'a str {
        self.0
    }

    /// Returns an owned copy, which does not borrow the text.
    ///
    /// See [`PersistentId`] for an example.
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

/// An owned [`PersistentId`], for keeping one with your project.
///
/// # Examples
///
/// ```
/// use tutti_ara::{PersistentId, PersistentIdBuf};
///
/// let kept = PersistentIdBuf::new("vocal-take-1")?;
/// let lent = PersistentId::from(&kept);
/// assert_eq!(lent.to_owned_id(), kept);
/// # Ok::<(), tutti_ara::PersistentIdError>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct PersistentIdBuf(String);

impl PersistentIdBuf {
    /// Creates an id from owned or borrowed text.
    ///
    /// # Errors
    ///
    /// Returns [`PersistentIdError`] for an empty string, a non-ASCII byte or a NUL.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::PersistentIdBuf;
    ///
    /// let id = PersistentIdBuf::new(String::from("vocal-take-1"))?;
    /// assert_eq!(id.to_string(), "vocal-take-1");
    /// assert!(PersistentIdBuf::new("").is_err());
    /// # Ok::<(), tutti_ara::PersistentIdError>(())
    /// ```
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

/// Marks a time measured in seconds from the start of a recording.
///
/// Audio sources and their modifications use it. It is the parameter of [`TimeRange`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModificationTime {}

/// Marks a time measured in seconds on the song's own timeline.
///
/// Playback regions, musical contexts and region sequences use it. It is the parameter of
/// [`TimeRange`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackTime {}

/// A stretch of time: where it starts and how long it lasts.
///
/// The type parameter says which clock the seconds are on: [`ModificationTime`] (from the start of
/// a recording) or [`PlaybackTime`] (in the song). A range on one cannot be passed where the other
/// is wanted. The end is not part of the range (`ARAContentTimeRange`).
///
/// # Examples
///
/// A playback region uses one of each:
///
/// ```
/// use tutti_ara::tutti_units::Seconds;
/// use tutti_ara::{ModificationTime, PlaybackTime, TimeRange};
///
/// // The first two seconds of the recording...
/// let in_recording: TimeRange<ModificationTime> = TimeRange::new(Seconds::new(0.0), Seconds::new(2.0));
/// // ...heard from 8 s into the song.
/// let in_song: TimeRange<PlaybackTime> = TimeRange::new(Seconds::new(8.0), Seconds::new(2.0));
/// assert_eq!(in_song.start(), Seconds::new(8.0));
/// assert_eq!(in_recording.duration(), in_song.duration());
/// ```
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(bound = ""))]
pub struct TimeRange<D> {
    start: Seconds,
    duration: Seconds,
    #[cfg_attr(feature = "serde", serde(skip))]
    _domain: PhantomData<fn() -> D>,
}

impl<D> TimeRange<D> {
    /// Creates the range that starts at `start` and lasts `duration`.
    ///
    /// Nothing is checked here. A call that takes the range refuses one that is not finite or has a
    /// negative duration.
    ///
    /// See [`TimeRange`] for an example.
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
    /// How a playback region may change the sound of its modification
    /// (`ARAPlaybackTransformationFlags`).
    ///
    /// The factory lists what the plug-in can do
    /// ([`supported_transformations`](crate::FactoryInfo::supported_transformations)), and a region
    /// asks for a subset. Without [`TIMESTRETCH`](Self::TIMESTRETCH) a region lasts as long in the
    /// song as in the recording.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::TransformationFlags as T;
    ///
    /// // Stretching that follows the song's tempo needs both flags.
    /// let follows_tempo = T::TIMESTRETCH | T::TIMESTRETCH_REFLECTING_TEMPO;
    /// assert!(follows_tempo.contains(T::TIMESTRETCH));
    /// assert_eq!(T::CONTENT_BASED_FADES, T::CONTENT_BASED_FADE_AT_HEAD | T::CONTENT_BASED_FADE_AT_TAIL);
    /// assert!(T::NO_CHANGES.is_empty());
    /// ```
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
    /// What a change left as it was (`ARAContentUpdateFlags`).
    ///
    /// The flags name what did *not* change, so an empty set means that everything may have.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::ContentUpdateFlags as F;
    ///
    /// // Only the tuning moved: the signal and the timing are as before.
    /// let unchanged = F::SIGNAL_REMAINS_UNCHANGED | F::TIMING_REMAINS_UNCHANGED;
    /// assert!(!unchanged.contains(F::TUNING_REMAINS_UNCHANGED));
    /// assert!(F::empty().is_empty()); // anything may have changed
    /// ```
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

/// A kind of musical information, such as notes or tempo (`ARAContentType`).
///
/// See [`to_raw`](Self::to_raw) for the numbers the header gives them.
///
/// # Examples
///
/// ```
/// use tutti_ara::ContentTypeId;
///
/// // The numbers of the header go both ways.
/// let notes = ContentTypeId::Notes;
/// assert_eq!(ContentTypeId::try_from(notes.to_raw()), Ok(notes));
/// assert!(ContentTypeId::try_from(-1).is_err());
/// ```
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
    /// Returns the number the header gives the kind.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::ContentTypeId;
    ///
    /// assert_eq!(ContentTypeId::Notes.to_raw(), 10);
    /// assert_eq!(ContentTypeId::try_from(20), Ok(ContentTypeId::TempoEntries));
    /// assert!(ContentTypeId::try_from(0).is_err());
    /// ```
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

/// How far the plug-in's analysis of a recording has got (`ARAAnalysisProgressState`).
///
/// # Examples
///
/// ```
/// use tutti_ara::AnalysisState;
///
/// fn show_spinner(state: AnalysisState) -> bool {
///     !matches!(state, AnalysisState::Completed)
/// }
/// assert!(show_spinner(AnalysisState::Started));
/// assert!(!show_spinner(AnalysisState::Completed));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum AnalysisState {
    /// The analysis started (the first state; a plug-in that finished before it was polled may skip
    /// it).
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

/// Which speaker each channel of a recording is for.
///
/// Mono and stereo sources can use [`Undefined`](Self::Undefined). For more channels, use the data
/// type of the plug-in format the controller was made for ([`Companion`](crate::Companion)): "Host
/// shall use the data type associated with the companion API that was used to create the respective
/// document controller". An arrangement of another format is refused.
///
/// See
/// [`AudioSourceProperties::with_channel_arrangement`](crate::AudioSourceProperties::with_channel_arrangement).
///
/// # Examples
///
/// ```
/// use tutti_ara::ChannelArrangement;
///
/// // Core Audio's tag for stereo, and a source whose layout the host does not say.
/// let stereo = ChannelArrangement::CoreAudio((101 << 16) | 2);
/// assert_ne!(stereo, ChannelArrangement::Undefined);
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ChannelArrangement {
    /// No arrangement is given (mono or stereo).
    Undefined,
    /// A VST 3 `SpeakerArrangement`.
    Vst3(u64),
    /// A Core Audio channel layout, for an Audio Unit: its `AudioChannelLayoutTag`, whose low 16
    /// bits are the source's number of channels. The two tags that say the layout is in other
    /// fields (`UseChannelDescriptions` and `UseChannelBitmap`) are refused, as ARA advises against
    /// them.
    CoreAudio(u32),
    /// A CLAP surround channel map: one byte per channel, `channel_count` of them.
    ClapMap(Vec<u8>),
    /// A CLAP ambisonic arrangement (`kARAChannelArrangementCLAPAmbisonicInfo`).
    ClapAmbisonic(ClapAmbisonic),
}

/// The channel order and scaling of a CLAP ambisonic (surround sphere) recording.
///
/// The numbers are CLAP's and cross to the plug-in as they are:
///
/// - ordering: `0` FuMa, `1` ACN;
/// - normalization: `0` MaxN, `1` SN3D, `2` N3D, `3` SN2D, `4` N2D.
///
/// # Specification
///
/// The ARA header says the data of `kARAChannelArrangementCLAPAmbisonicInfo` is
/// `clap_ambisonic_info`. CLAP's headers define no struct of that name, and `clap_ambisonic_config`
/// (two `u32`, the ordering then the normalization) is what this crate writes.
///
/// # Examples
///
/// ```
/// use tutti_ara::ClapAmbisonic;
///
/// let ambix = ClapAmbisonic::new(1, 1).unwrap(); // ACN order, SN3D scaling
/// assert_eq!(ambix.get(), (1, 1));
/// assert_eq!(ClapAmbisonic::new(2, 0), None);
/// assert!(ClapAmbisonic::try_from((0, 5)).is_err());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "(u32, u32)", into = "(u32, u32)"))]
pub struct ClapAmbisonic {
    ordering: u32,
    normalization: u32,
}

impl ClapAmbisonic {
    /// Returns the arrangement, or `None` for a number CLAP does not define.
    ///
    /// See [`ClapAmbisonic`] for an example.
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

    /// Returns the ordering and the normalization, as CLAP numbers them.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::ClapAmbisonic;
    ///
    /// // ACN ordering with SN3D normalization.
    /// let layout = ClapAmbisonic::new(1, 1).unwrap();
    /// assert_eq!(layout.get(), (1, 1));
    /// assert_eq!(ClapAmbisonic::new(2, 0), None);
    /// ```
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

/// The error for an ordering or a normalization CLAP does not define; it holds the pair given.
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

/// A version of the ARA interface (`ARAAPIGeneration`).
///
/// This crate speaks 2.0 Final and 2.3 Final. The drafts and 1.0 Final are not spoken.
/// [`Factory::initialize`](crate::Factory::initialize) picks the newest that both sides speak.
///
/// # Examples
///
/// ```
/// use tutti_ara::Generation;
///
/// assert!(Generation::V2_0Final < Generation::V2_3Final);
/// assert_eq!(Generation::LATEST.to_string(), "2.3 Final");
/// ```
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

    /// The newest generation the binding speaks: what to ask
    /// [`Factory::initialize`](crate::Factory::initialize) for, which takes it as "at most".
    ///
    /// ```
    /// use tutti_ara::Generation;
    ///
    /// assert_eq!(Generation::ALL.last(), Some(&Generation::LATEST));
    /// ```
    pub const LATEST: Generation = Self::V2_3Final;

    /// Returns the number the header gives the version.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::Generation;
    ///
    /// assert!(Generation::LATEST.to_raw() >= Generation::ALL[0].to_raw());
    /// ```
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
