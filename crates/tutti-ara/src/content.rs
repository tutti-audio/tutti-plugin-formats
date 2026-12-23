use std::ffi::{c_char, c_void};
use std::marker::PhantomData;
use std::sync::atomic::Ordering;

use tutti_ara_sys as sys;
use tutti_music::TimeSignature;
use tutti_units::{Beat, Cents, Hz, Normalized, Seconds};

use crate::controller::{DocumentController, callback};
use crate::controller_state::{ControllerState, Tables, from_raw};
use crate::error::{Error, ErrorKind, UnknownValue};
use crate::model::{range_ptr, range_raw};
use crate::value::{
    AudioModificationId, AudioSourceId, ContentTypeId, ModificationTime, PlaybackRegionId,
    PlaybackTime, TimeRange,
};

/// How reliable the information is (`ARAContentGrade`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ContentGrade {
    /// A placeholder, such as the default tempo of 120 bpm: nothing was analysed yet.
    Initial,
    /// Automatic detection, not reviewed.
    Detected,
    /// Reviewed or edited by the user.
    Adjusted,
    /// Approved by the user as fully correct.
    Approved,
}

impl ContentGrade {
    /// The value the header gives the grade.
    ///
    /// ```
    /// use tutti_ara::ContentGrade;
    ///
    /// assert_eq!(ContentGrade::try_from(ContentGrade::Adjusted.to_raw()), Ok(ContentGrade::Adjusted));
    /// ```
    #[must_use]
    pub const fn to_raw(self) -> i32 {
        match self {
            Self::Initial => 0,
            Self::Detected => 1,
            Self::Adjusted => 2,
            Self::Approved => 3,
        }
    }
}

impl TryFrom<i32> for ContentGrade {
    type Error = UnknownValue;

    /// The grade with this value.
    fn try_from(raw: i32) -> Result<Self, UnknownValue> {
        Ok(match raw {
            0 => Self::Initial,
            1 => Self::Detected,
            2 => Self::Adjusted,
            3 => Self::Approved,
            other => return Err(UnknownValue::new("content grade", other)),
        })
    }
}

/// That content of type `E` is available for `target`, and how reliable it is. It is the proof
/// [`content_reader`](DocumentController::content_reader) asks for, and it names the object it was
/// confirmed for: the reader is made for that object and no other.
pub struct Availability<T, E> {
    target: T,
    grade: ContentGrade,
    _event: PhantomData<fn() -> E>,
}

impl<T: Copy, E> Availability<T, E> {
    /// How reliable the information is.
    #[must_use]
    pub fn grade(&self) -> ContentGrade {
        self.grade
    }

    /// The object the content is available for.
    #[must_use]
    pub fn target(&self) -> T {
        self.target
    }
}

impl<T: Copy, E> Clone for Availability<T, E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: Copy, E> Copy for Availability<T, E> {}

impl<T: Copy + std::fmt::Debug, E> std::fmt::Debug for Availability<T, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Availability")
            .field("target", &self.target)
            .field("grade", &self.grade)
            .finish()
    }
}

/// A note (`ARAContentNote`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Note {
    /// The average frequency; `None` for a note with no defined pitch (percussive).
    pub frequency: Option<Hz>,
    /// The pitch (the header's MIDI note number: A4 is 69), which may lie outside `0..=127`; `None` when
    /// undefined.
    pub pitch: Option<tutti_music::Note>,
    /// The level, `0.0` (weak) to `1.0` (strong), on a perceptual scale.
    pub volume: Normalized,
    /// Where the note starts.
    pub start: Seconds,
    /// The quantization anchor, from the start of the note.
    pub attack: Seconds,
    /// The release point, from the start of the note.
    pub duration: Seconds,
    /// The end of the whole sound, from the start of the note.
    pub signal_duration: Seconds,
}

/// A point of the tempo map (`ARAContentTempoEntry`): where a position in seconds lies in quarter notes.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct TempoEntry {
    /// The position in seconds.
    pub time: Seconds,
    /// The position in quarter notes.
    pub quarter: Beat,
}

/// A bar signature (`ARAContentBarSignature`): valid until the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct BarSignature {
    /// The numerator (beats per bar) and the denominator (the note value of a beat).
    pub signature: TimeSignature,
    /// Where it starts, in quarter notes.
    pub position: Beat,
}

/// The tuning of the octave (`ARAContentTuning`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Tuning {
    /// The frequency of the concert pitch A.
    pub concert_pitch: Hz,
    /// The root of `offsets`, as an index in the circle of fifths from C (the header's
    /// `ARACircleOfFifthsIndex`; neither `tutti-units` nor `tutti-music` has a type for it yet).
    pub root: i32,
    /// The offset of each pitch class from equal temperament, the first being the root.
    pub offsets: [Cents; 12],
    /// The name as the provider displays it.
    pub name: Option<String>,
}

/// A key signature (`ARAContentKeySignature`): valid until the next one.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct KeySignature {
    /// The root, as an index in the circle of fifths from C (see [`Tuning::root`]).
    pub root: i32,
    /// Whether each chromatic interval above the root is in the scale.
    pub used: [bool; 12],
    /// The name as the provider displays it.
    pub name: Option<String>,
    /// Where it starts, in quarter notes.
    pub position: Beat,
}

/// A chord of a lead sheet (`ARAContentChord`): valid until the next one.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Chord {
    /// The root, as an index in the circle of fifths from C.
    pub root: i32,
    /// The bass note, as an index in the circle of fifths from C.
    pub bass: i32,
    /// For each chromatic interval above the root: `0` unused, the diatonic degree it has in the chord (`1` to
    /// `7`, `9`, `11` and `13`, the header's `kARAChordDiatonicDegree*`), `255` used with no known degree (any
    /// other byte is not valid and is refused where it is read or given). All unused is the "undefined chord"
    /// that marks a gap.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "chord_intervals"))]
    pub intervals: [u8; 12],
    /// The name as the provider displays it.
    pub name: Option<String>,
    /// Where it starts, in quarter notes.
    pub position: Beat,
}

#[cfg(feature = "serde")]
fn chord_intervals<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<[u8; 12], D::Error> {
    let intervals = <[u8; 12] as serde::Deserialize>::deserialize(deserializer)?;
    if intervals.iter().all(|byte| is_chord_interval(*byte)) {
        Ok(intervals)
    } else {
        Err(serde::de::Error::custom(format_args!(
            "the chord intervals {intervals:?} hold a byte the header does not list"
        )))
    }
}

impl Note {
    /// A note with no pitch, at full level, from `start` lasting `duration`.
    #[must_use]
    pub fn new(start: Seconds, duration: Seconds) -> Self {
        Self {
            frequency: None,
            pitch: None,
            volume: Normalized::clamped(1.0),
            start,
            attack: Seconds::new(0.0),
            duration,
            signal_duration: duration,
        }
    }

    /// The note's pitch: its average frequency and the note it is.
    #[must_use]
    pub fn with_pitch(mut self, frequency: Hz, pitch: tutti_music::Note) -> Self {
        self.frequency = Some(frequency);
        self.pitch = Some(pitch);
        self
    }

    /// The note's level.
    #[must_use]
    pub fn with_volume(mut self, volume: Normalized) -> Self {
        self.volume = volume;
        self
    }
}

impl TempoEntry {
    /// The point where `time` is `quarter` quarter notes.
    #[must_use]
    pub fn new(time: Seconds, quarter: Beat) -> Self {
        Self { time, quarter }
    }
}

impl BarSignature {
    /// The signature from `position` quarter notes.
    #[must_use]
    pub fn new(signature: TimeSignature, position: Beat) -> Self {
        Self {
            signature,
            position,
        }
    }
}

impl Tuning {
    /// A tuning of concert pitch `concert_pitch` with `offsets` from `root` on.
    #[must_use]
    pub fn new(concert_pitch: Hz, root: i32, offsets: [Cents; 12]) -> Self {
        Self {
            concert_pitch,
            root,
            offsets,
            name: None,
        }
    }

    /// The name the provider displays.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl KeySignature {
    /// A key of `root` using the intervals marked in `used`, from `position` quarter notes.
    #[must_use]
    pub fn new(root: i32, used: [bool; 12], position: Beat) -> Self {
        Self {
            root,
            used,
            name: None,
            position,
        }
    }

    /// The name the provider displays.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl Chord {
    /// A chord of `root` over `bass` with `intervals` (see [`intervals`](Self::intervals)), from `position`
    /// quarter notes.
    #[must_use]
    pub fn new(root: i32, bass: i32, intervals: [u8; 12], position: Beat) -> Self {
        Self {
            root,
            bass,
            intervals,
            name: None,
            position,
        }
    }

    /// The name the provider displays.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

mod sealed {
    use super::Which;
    use crate::controller_state::Tables;

    pub trait Event: Sized {
        /// Copies the event the plug-in's pointer names; `None` for one whose values the types refuse.
        ///
        /// # Safety
        ///
        /// `event` is what `getContentReaderDataForEvent` returned for this type: a pointer to the event
        /// struct, valid until the next call, not necessarily aligned.
        unsafe fn read(event: *const super::c_void) -> Option<Self>;
    }

    pub trait Target: Copy {
        fn which() -> Which;
        fn plugin_ref(self, tables: &Tables) -> Option<usize>;
        fn deactivated(self, tables: &Tables) -> bool;
        fn describe(self) -> (&'static str, u64);
    }
}

/// An event type of a content reader: [`Note`], [`TempoEntry`], [`BarSignature`], [`Tuning`],
/// [`KeySignature`] or [`Chord`]. Sealed: the header lists these.
pub trait ContentEvent: sealed::Event {
    /// The content type that has events of this type.
    const TYPE: ContentTypeId;
}

/// What a content reader reads: an audio source, an audio modification or a playback region. Sealed.
pub trait ContentTarget: sealed::Target {
    /// The time domain of the ranges: [`ModificationTime`] for an audio source or an audio modification,
    /// [`PlaybackTime`] for a playback region.
    type Domain;
}

/// Which kind of object a [`ContentTarget`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Source,
    Modification,
    Region,
}

macro_rules! target {
    ($id:ty, $domain:ty, $which:ident, $table:ident, $name:literal, $deactivated:expr) => {
        impl ContentTarget for $id {
            type Domain = $domain;
        }
        impl sealed::Target for $id {
            fn which() -> Which {
                Which::$which
            }
            fn plugin_ref(self, tables: &Tables) -> Option<usize> {
                tables.$table.live(self).map(|(_, entry)| entry.plugin_ref)
            }
            fn deactivated(self, tables: &Tables) -> bool {
                tables.$table.live(self).is_some_and($deactivated)
            }
            fn describe(self) -> (&'static str, u64) {
                ($name, self.get())
            }
        }
    };
}

target!(
    AudioSourceId,
    ModificationTime,
    Source,
    sources,
    "audio source",
    |(_, source)| source.meta.deactivated
);
target!(
    AudioModificationId,
    ModificationTime,
    Modification,
    modifications,
    "audio modification",
    |(_, modification)| modification.meta.deactivated
);
target!(
    PlaybackRegionId,
    PlaybackTime,
    Region,
    regions,
    "playback region",
    // A region has no deactivation; its modification has none while the region exists.
    |_| false
);

/// A UTF-8 name out of a foreign struct, bounded: the plug-in's pointer is valid as long as the struct.
fn read_name(name: *const c_char) -> Option<String> {
    const MAX: usize = 1024;
    if name.is_null() {
        return None;
    }
    let mut bytes = Vec::new();
    for offset in 0..MAX {
        // SAFETY: the pointer is a C string valid as long as the event; the scan stops at its NUL, or after
        // `MAX` bytes (a name longer than that is cut).
        let byte = unsafe { name.add(offset).cast::<u8>().read() };
        if byte == 0 {
            break;
        }
        bytes.push(byte);
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

macro_rules! event {
    ($ty:ty, $raw:ty, $type:ident, |$e:ident| $build:expr) => {
        impl sealed::Event for $ty {
            unsafe fn read(event: *const c_void) -> Option<Self> {
                // SAFETY: the contract of `read`: the struct, maybe unaligned.
                let $e = unsafe { event.cast::<$raw>().read_unaligned() };
                $build
            }
        }
        impl ContentEvent for $ty {
            const TYPE: ContentTypeId = ContentTypeId::$type;
        }
    };
}

fn seconds(value: f64) -> Option<Seconds> {
    value.is_finite().then(|| Seconds::new(value))
}

/// The MIDI note number the header's `pitchNumber` says, as a note; `None` outside the octaves a note holds.
fn pitch_of(number: i32) -> Option<tutti_music::Note> {
    // `Note` counts from C0, which is MIDI note 12; its octave is an `i8`.
    tutti_music::Note::from_semitones_above_c0(number.checked_sub(12)?)
}

pub(crate) fn midi_number(note: tutti_music::Note) -> i32 {
    note.semitones_above_c0() + 12
}

event!(Note, sys::ARAContentNote, Notes, |e| Some(Note {
    frequency: {
        let f = f64::from({ e.frequency });
        if f == 0.0 { None } else { Some(Hz::finite(f)?) }
    },
    pitch: {
        let p = { e.pitchNumber };
        if p == i32::MIN {
            None
        } else {
            Some(pitch_of(p)?)
        }
    },
    volume: Normalized::new(f64::from({ e.volume }))?,
    start: seconds({ e.startPosition })?,
    attack: seconds({ e.attackDuration })?,
    duration: seconds({ e.noteDuration })?,
    signal_duration: seconds({ e.signalDuration })?,
}));
event!(TempoEntry, sys::ARAContentTempoEntry, TempoEntries, |e| {
    Some(TempoEntry {
        time: seconds({ e.timePosition })?,
        quarter: Beat::finite({ e.quarterPosition })?,
    })
});
event!(
    BarSignature,
    sys::ARAContentBarSignature,
    BarSignatures,
    |e| Some(BarSignature {
        signature: TimeSignature::from_numbers(
            u32::try_from({ e.numerator }).ok()?,
            u32::try_from({ e.denominator }).ok()?,
        )?,
        position: Beat::finite({ e.position })?,
    })
);
event!(Tuning, sys::ARAContentTuning, StaticTuning, |e| {
    let concert_pitch = f64::from({ e.concertPitchFrequency });
    if !(concert_pitch.is_finite() && concert_pitch > 0.0) {
        return None;
    }
    let mut offsets = [Cents::new(0.0); 12];
    for (out, cents) in offsets.iter_mut().zip({ e.tunings }) {
        *out = Cents::new(f64::from(cents));
        if !out.get().is_finite() {
            return None;
        }
    }
    Some(Tuning {
        concert_pitch: Hz::new(concert_pitch),
        root: { e.root },
        offsets,
        name: read_name({ e.name }),
    })
});
event!(
    KeySignature,
    sys::ARAContentKeySignature,
    KeySignatures,
    |e| Some(KeySignature {
        root: { e.root },
        used: { e.intervals }.map(|byte| byte != 0),
        name: read_name({ e.name }),
        position: Beat::finite({ e.position })?,
    })
);
event!(Chord, sys::ARAContentChord, SheetChords, |e| {
    let intervals = { e.intervals };
    if !intervals.iter().all(|byte| is_chord_interval(*byte)) {
        return None;
    }
    Some(Chord {
        root: { e.root },
        bass: { e.bass },
        intervals,
        name: read_name({ e.name }),
        position: Beat::finite({ e.position })?,
    })
});

/// A byte of a chord's interval array, as the header lists them (`ARAChordIntervalUsage`): `0x00` unused, the
/// diatonic degrees `1` to `7`, `9`, `11` (`0x0B`) and `13` (`0x0D`), and `0xFF` used with no known degree.
pub(crate) fn is_chord_interval(byte: u8) -> bool {
    matches!(byte, 0x00..=0x07 | 0x09 | 0x0B | 0x0D | 0xFF)
}

impl ControllerState {
    pub(crate) fn content_ref<T: ContentTarget>(
        &self,
        call: &'static str,
        target: T,
    ) -> Result<usize, Error> {
        target.plugin_ref(&self.tables.lock()).ok_or_else(|| {
            let (what, id) = target.describe();
            Error::in_call(
                ErrorKind::NotFound,
                call,
                format_args!("the controller holds no {what} {id}"),
            )
        })
    }

    /// [`content_ref`](Self::content_ref) of an object whose content may be read: not one deactivated for the
    /// undo history (`ARAInterface.h`, `deactivateAudioSourceForUndoHistory` and
    /// `deactivateAudioModificationForUndoHistory`).
    pub(crate) fn readable_ref<T: ContentTarget>(
        &self,
        call: &'static str,
        target: T,
    ) -> Result<usize, Error> {
        let plugin_ref = self.content_ref(call, target)?;
        if target.deactivated(&self.tables.lock()) {
            let (what, _) = target.describe();
            return Err(Error::invalid(
                call,
                format_args!("the {what} is deactivated for the undo history"),
            ));
        }
        Ok(plugin_ref)
    }

    fn is_content_available(
        &self,
        call: &'static str,
        which: Which,
        plugin_ref: usize,
        content: i32,
    ) -> Result<bool, Error> {
        let answer = match which {
            Which::Source => {
                let (c, f) = callback!(self, call, isAudioSourceContentAvailable)?;
                // SAFETY: the plug-in's function with its own controller ref and the ref it gave.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Modification => {
                let (c, f) = callback!(self, call, isAudioModificationContentAvailable)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Region => {
                let (c, f) = callback!(self, call, isPlaybackRegionContentAvailable)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
        };
        Ok(answer != 0)
    }

    fn content_grade(
        &self,
        call: &'static str,
        which: Which,
        plugin_ref: usize,
        content: i32,
    ) -> Result<i32, Error> {
        Ok(match which {
            Which::Source => {
                let (c, f) = callback!(self, call, getAudioSourceContentGrade)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Modification => {
                let (c, f) = callback!(self, call, getAudioModificationContentGrade)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
            Which::Region => {
                let (c, f) = callback!(self, call, getPlaybackRegionContentGrade)?;
                // SAFETY: as above.
                self.call(call, || unsafe { f(c, from_raw(plugin_ref), content) })?
            }
        })
    }

    fn create_content_reader(
        &self,
        call: &'static str,
        which: Which,
        plugin_ref: usize,
        content: i32,
        range: &Option<sys::ARAContentTimeRange>,
    ) -> Result<usize, Error> {
        let range = range_ptr(range);
        Ok(match which {
            Which::Source => {
                let (c, f) = callback!(self, call, createAudioSourceContentReader)?;
                // SAFETY: the plug-in's function, its refs, and a range valid for the call.
                self.call(call, || unsafe {
                    f(c, from_raw(plugin_ref), content, range)
                })?
                .addr()
            }
            Which::Modification => {
                let (c, f) = callback!(self, call, createAudioModificationContentReader)?;
                // SAFETY: as above.
                self.call(call, || unsafe {
                    f(c, from_raw(plugin_ref), content, range)
                })?
                .addr()
            }
            Which::Region => {
                let (c, f) = callback!(self, call, createPlaybackRegionContentReader)?;
                // SAFETY: as above.
                self.call(call, || unsafe {
                    f(c, from_raw(plugin_ref), content, range)
                })?
                .addr()
            }
        })
    }

    fn destroy_content_reader(&self, reader: usize) {
        const CALL: &str = "destroy a content reader";
        if let Ok((c, f)) = callback!(self, CALL, destroyContentReader) {
            // SAFETY: the plug-in's function with the reader it gave, destroyed once.
            let _ = self.call(CALL, || unsafe { f(c, from_raw(reader)) });
        }
    }
}

impl DocumentController {
    /// Whether content of type `E` is available for `target`, and its grade: `isXContentAvailable`, then
    /// `getXContentGrade` when it is. `None` is "not available (yet)".
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an object the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a deactivated source or modification,
    /// [`Malformed`](ErrorKind::Malformed) for a grade the header does not list or a plug-in with no such
    /// function, [`Panicked`](ErrorKind::Panicked) for a plug-in that panicked.
    pub fn content<E: ContentEvent, T: ContentTarget>(
        &self,
        target: T,
    ) -> Result<Option<Availability<T, E>>, Error> {
        const CALL: &str = "query the content";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.readable_ref(CALL, target)?;
        let content = E::TYPE.to_raw();
        if !state.is_content_available(CALL, T::which(), plugin_ref, content)? {
            return Ok(None);
        }
        let raw = state.content_grade(CALL, T::which(), plugin_ref, content)?;
        let grade = ContentGrade::try_from(raw).map_err(|_| {
            Error::malformed(CALL, format_args!("the plug-in answered the grade {raw}"))
        })?;
        Ok(Some(Availability {
            target,
            grade,
            _event: PhantomData,
        }))
    }

    /// A reader of the `E` events of the object `availability` was confirmed for, over `range` (all of it for
    /// `None`; "all events that at least partially intersect with the range", which the plug-in may exceed).
    /// The reader borrows the controller mutably: no other call is made while it lives, as the header
    /// requires ("no other call to this document controller may be made in-between").
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an object the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a range that is not finite or has a negative duration and
    /// for a deactivated source or modification,
    /// [`Refused`](ErrorKind::Refused) when the plug-in gave no reader, [`Malformed`](ErrorKind::Malformed)
    /// for an event count that is negative or above 1,048,576 (2^20), [`Busy`](ErrorKind::Busy) while a reader
    /// that was forgotten is open.
    pub fn content_reader<E: ContentEvent, T: ContentTarget>(
        &mut self,
        availability: Availability<T, E>,
        range: Option<TimeRange<T::Domain>>,
    ) -> Result<ContentReader<'_, E>, Error> {
        const CALL: &str = "create a content reader";
        let target = availability.target;
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.readable_ref(CALL, target)?;
        let range = range_raw(CALL, range)?;
        let reader =
            state.create_content_reader(CALL, T::which(), plugin_ref, E::TYPE.to_raw(), &range)?;
        if reader == 0 || reader == usize::MAX {
            return Err(Error::in_call(
                ErrorKind::Refused,
                CALL,
                "the plug-in gave no content reader",
            ));
        }
        state.open_readers.fetch_add(1, Ordering::AcqRel);
        // From here the guard destroys the reader, whatever happens.
        let mut guard = ContentReader {
            state,
            reader,
            count: 0,
            next: 0,
            _event: PhantomData,
        };
        const COUNT: &str = "count the events of a content reader";
        let (c, f) = callback!(state, COUNT, getContentReaderEventCount)?;
        // SAFETY: the plug-in's function with the reader it gave.
        let count = state.call(COUNT, || unsafe { f(c, from_raw(reader)) })?;
        guard.count = usize::try_from(count)
            .ok()
            .filter(|&count| count <= MAX_ITEMS)
            .ok_or_else(|| {
                Error::malformed(
                    COUNT,
                    format_args!("the plug-in answered the event count {count}"),
                )
            })?;
        Ok(guard)
    }

    /// `isAudioSourceContentAnalysisIncomplete`: whether the analysis of `E` that was requested has not
    /// finished. Read it from a change notification of the source, as the header describes.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a deactivated one.
    pub fn analysis_incomplete<E: ContentEvent>(
        &self,
        source: AudioSourceId,
    ) -> Result<bool, Error> {
        const CALL: &str = "query whether the analysis is incomplete";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.readable_ref(CALL, source)?;
        let (c, f) = callback!(state, CALL, isAudioSourceContentAnalysisIncomplete)?;
        // SAFETY: the plug-in's function with its own controller ref and the ref it gave.
        let answer = state.call(CALL, || unsafe {
            f(c, from_raw(plugin_ref), E::TYPE.to_raw())
        })?;
        Ok(answer != 0)
    }

    /// `isAudioModificationPreservingAudioSourceSignal`: whether the plug-in's current settings leave the audio
    /// source's signal as it is, so that bypassing or removing the plug-in would not change what is heard (a
    /// playback region may still stretch or shift the unaltered output). Hosts such as Pro Tools show it as an
    /// indicator.
    ///
    /// A change of the answer arrives as a content change of the modification whose `remains_unchanged` lacks
    /// [`SIGNAL_REMAINS_UNCHANGED`](crate::ContentUpdateFlags::SIGNAL_REMAINS_UNCHANGED), so read it from there. `false` may be a false negative ("it is valid
    /// for plug-in implementations to deliver false negatives" to limit the cost of keeping the state): it
    /// does not prove the signal is altered. The header names no rule for the call beyond the model thread
    /// every controller call is made on (the handle is `!Send`); an [`Edit`](crate::Edit) borrows the controller,
    /// so the call is made between edit cycles.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an unknown modification, [`Busy`](ErrorKind::Busy) while a
    /// content reader is open, [`Gone`](ErrorKind::Gone) while the controller closes,
    /// [`Malformed`](ErrorKind::Malformed) when the plug-in's interface lacks the call.
    pub fn preserves_source_signal(
        &self,
        modification: AudioModificationId,
    ) -> Result<bool, Error> {
        const CALL: &str = "query whether the modification preserves the source signal";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let plugin_ref = state.content_ref(CALL, modification)?;
        let (c, f) = callback!(state, CALL, isAudioModificationPreservingAudioSourceSignal)?;
        // SAFETY: the plug-in's function with its own controller ref and the ref it gave.
        let answer = state.call(CALL, || unsafe { f(c, from_raw(plugin_ref)) })?;
        Ok(answer != 0)
    }

    /// `requestAudioSourceContentAnalysis`: asks the plug-in to analyse the source for `types`, all in one
    /// call as the header prefers. Progress arrives in [`Notices`](crate::Notices) and the result as a content
    /// change of the source.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an empty list or a type the factory does not list in
    /// [`analyzeable_content_types`](crate::FactoryInfo::analyzeable_content_types) (the header: "a non-empty
    /// subset") and for a deactivated source, [`NotFound`](ErrorKind::NotFound) for an unknown source.
    pub fn request_analysis(
        &mut self,
        source: AudioSourceId,
        types: &[ContentTypeId],
    ) -> Result<(), Error> {
        const CALL: &str = "request an analysis";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        if types.is_empty() {
            return Err(Error::invalid(CALL, "the content types are not empty"));
        }
        let offered = state.factory.info().analyzeable_content_types();
        if let Some(missing) = types.iter().find(|ty| !offered.contains(ty)) {
            return Err(Error::invalid(
                CALL,
                format_args!("the plug-in does not analyse {missing:?}"),
            ));
        }
        let plugin_ref = state.readable_ref(CALL, source)?;
        let raw: Vec<sys::ARAContentType> = types.iter().map(|ty| ty.to_raw() as _).collect();
        let (c, f) = callback!(state, CALL, requestAudioSourceContentAnalysis)?;
        // SAFETY: the plug-in's function and the ref it gave; the types are valid for the call only, which
        // is all the header asks.
        state.call(CALL, || unsafe {
            f(c, from_raw(plugin_ref), raw.len(), raw.as_ptr());
        })
    }
}

/// The most items of one list a host reads, whatever count a plug-in gives: a count above it is
/// [`Malformed`](ErrorKind::Malformed).
pub(crate) const MAX_ITEMS: usize = 1 << 20;

/// The events of one content reader, in the order the plug-in gives them. Each item is the event or why it
/// could not be read; the reader is destroyed when it is dropped.
///
/// It borrows the [`DocumentController`]: no model call can be made while it lives.
pub struct ContentReader<'c, E> {
    state: &'c ControllerState,
    reader: usize,
    count: usize,
    next: usize,
    _event: PhantomData<fn() -> E>,
}

impl<E: ContentEvent> Iterator for ContentReader<'_, E> {
    type Item = Result<E, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        const CALL: &str = "read a content event";
        if self.next >= self.count {
            return None;
        }
        let index = self.next;
        self.next += 1;
        let state = self.state;
        let event = callback!(state, CALL, getContentReaderDataForEvent).and_then(|(c, f)| {
            let index = i32::try_from(index).expect("an event count is an i32");
            // SAFETY: the plug-in's function with the reader it gave and an index below its count.
            state.call(CALL, || unsafe { f(c, from_raw(self.reader), index) })
        });
        Some(event.and_then(|pointer| {
            if pointer.is_null() {
                Err(Error::malformed(
                    CALL,
                    format_args!("the plug-in gave no event {index}"),
                ))
            } else {
                // SAFETY: the pointer is the event the plug-in returned for this reader's type, valid until
                // the next call, which is made after this copy.
                unsafe { sealed::Event::read(pointer.cast()) }.ok_or_else(|| {
                    Error::malformed(
                        CALL,
                        format_args!("the plug-in's event {index} holds a value the types refuse"),
                    )
                })
            }
        }))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.count - self.next;
        (left, Some(left))
    }
}

impl<E: ContentEvent> ExactSizeIterator for ContentReader<'_, E> {}
impl<E: ContentEvent> std::iter::FusedIterator for ContentReader<'_, E> {}

impl<E> Drop for ContentReader<'_, E> {
    fn drop(&mut self) {
        self.state.destroy_content_reader(self.reader);
        self.state.open_readers.fetch_sub(1, Ordering::AcqRel);
    }
}

impl<E> std::fmt::Debug for ContentReader<'_, E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContentReader")
            .field("events", &self.count)
            .field("next", &self.next)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pitch_number_is_a_midi_note_and_back() {
        for number in [0, 12, 60, 69, 127, -5, 200] {
            let note = pitch_of(number).unwrap();
            assert_eq!(midi_number(note), number);
        }
        assert_eq!(pitch_of(69), Some(tutti_music::Note::A4));
        assert_eq!(pitch_of(60), Some(tutti_music::Note::C4));
        assert_eq!(pitch_of(i32::MAX), None);
        assert_eq!(pitch_of(-1600), None);
    }

    #[test]
    fn a_note_of_a_frequency_that_is_not_finite_is_refused() {
        let read = |frequency: f32| {
            let raw = sys::ARAContentNote {
                frequency,
                pitchNumber: 69,
                volume: 1.0,
                startPosition: 0.0,
                attackDuration: 0.0,
                noteDuration: 1.0,
                signalDuration: 1.0,
            };
            // SAFETY: a pointer to the note's own struct.
            unsafe { <Note as sealed::Event>::read(std::ptr::from_ref(&raw).cast()) }
        };
        assert_eq!(read(440.0).unwrap().frequency, Some(Hz::new(440.0)));
        assert_eq!(read(0.0).unwrap().frequency, None);
        assert_eq!(read(f32::NAN), None);
        assert_eq!(read(f32::INFINITY), None);
    }

    #[test]
    fn a_chord_interval_is_one_of_the_bytes_the_header_lists() {
        // `kARAChordIntervalUnused`, degrees 1 to 7, 9, 11 and 13, and `kARAChordIntervalUsed`.
        let listed = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x09, 0x0B, 0x0D, 0xFF,
        ];
        for byte in 0..=u8::MAX {
            assert_eq!(
                is_chord_interval(byte),
                listed.contains(&byte),
                "{byte:#04x}"
            );
        }
    }
}
