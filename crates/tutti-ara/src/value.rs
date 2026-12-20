//! Value types: ids, ranges the spec states as types, time ranges, flags and the channel arrangement.

use std::fmt;
use std::marker::PhantomData;

use tutti_units::Seconds;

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

/// A value outside the range its type allows, from a `TryFrom` or a deserialization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OutOfRange(&'static str);

impl fmt::Display for OutOfRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "out of range: {}", self.0)
    }
}

impl std::error::Error for OutOfRange {}

/// A color: three `f32` in `0..=1` (`ARAColor`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "[f32; 3]", into = "[f32; 3]"))]
pub struct Color {
    r: f32,
    g: f32,
    b: f32,
}

impl Color {
    /// The color, or `None` when a component is not in `0..=1` (NaN included).
    #[must_use]
    pub fn new(r: f32, g: f32, b: f32) -> Option<Self> {
        let ok = |c: f32| (0.0..=1.0).contains(&c);
        (ok(r) && ok(g) && ok(b)).then_some(Self { r, g, b })
    }

    /// The red, green and blue components.
    #[must_use]
    pub fn get(self) -> [f32; 3] {
        [self.r, self.g, self.b]
    }
}

impl From<Color> for [f32; 3] {
    fn from(color: Color) -> Self {
        color.get()
    }
}

impl TryFrom<[f32; 3]> for Color {
    type Error = OutOfRange;

    fn try_from([r, g, b]: [f32; 3]) -> Result<Self, OutOfRange> {
        Self::new(r, g, b).ok_or(OutOfRange("a color component is in 0..=1"))
    }
}

/// A count of sample frames: the signed `ARASampleCount`, which the header never lets be negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "u64", into = "u64"))]
pub struct SampleCount(u64);

impl From<SampleCount> for u64 {
    fn from(count: SampleCount) -> Self {
        count.0
    }
}

impl TryFrom<u64> for SampleCount {
    type Error = OutOfRange;

    fn try_from(frames: u64) -> Result<Self, OutOfRange> {
        Self::new(frames).ok_or(OutOfRange("a sample count is at most i64::MAX"))
    }
}

impl SampleCount {
    /// The count, or `None` above `i64::MAX`.
    #[must_use]
    pub const fn new(frames: u64) -> Option<Self> {
        if frames > i64::MAX as u64 {
            None
        } else {
            Some(Self(frames))
        }
    }

    /// The count.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A progress, `0..=1` (the value of the archive and analysis progress notices).
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "f32", into = "f32"))]
pub struct Progress(f32);

impl From<Progress> for f32 {
    fn from(progress: Progress) -> Self {
        progress.0
    }
}

impl TryFrom<f32> for Progress {
    type Error = OutOfRange;

    fn try_from(value: f32) -> Result<Self, OutOfRange> {
        Self::new(value).ok_or(OutOfRange("a progress is in 0..=1"))
    }
}

impl Progress {
    /// The progress, or `None` outside `0..=1` (NaN included).
    #[must_use]
    pub fn new(value: f32) -> Option<Self> {
        (0.0..=1.0).contains(&value).then_some(Self(value))
    }

    /// The fraction done.
    #[must_use]
    pub fn get(self) -> f32 {
        self.0
    }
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
pub struct TimeRange<D> {
    start: Seconds,
    duration: Seconds,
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
    type Error = i32;

    /// The type with this value, or the value back when the header lists none.
    fn try_from(raw: i32) -> Result<Self, i32> {
        Ok(match raw {
            10 => Self::Notes,
            20 => Self::TempoEntries,
            21 => Self::BarSignatures,
            31 => Self::StaticTuning,
            42 => Self::KeySignatures,
            45 => Self::SheetChords,
            other => return Err(other),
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
pub enum ChannelArrangement {
    /// No arrangement is given (mono or stereo).
    Undefined,
    /// A VST 3 `SpeakerArrangement`.
    Vst3(u64),
    /// A CLAP surround channel map: one byte per channel, `channel_count` of them.
    ClapMap(Vec<u8>),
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

    /// The value the header gives the generation.
    #[must_use]
    pub const fn to_raw(self) -> i32 {
        match self {
            Self::V2_0Final => 4,
            Self::V2_3Final => 6,
        }
    }

    /// The generation with this value, or `None` for one the binding does not speak.
    #[must_use]
    pub const fn from_raw(raw: i32) -> Option<Self> {
        match raw {
            4 => Some(Self::V2_0Final),
            6 => Some(Self::V2_3Final),
            _ => None,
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
