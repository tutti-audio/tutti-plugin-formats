//! The content the plug-in reads and analyses: notes, the tempo map, bar signatures, tuning, key signatures and
//! chords of an audio source, an audio modification or a playback region.
//!
//! The calls of a series are the header's: "isAudioSourceContentAvailable(), getAudioSourceContentGrade(),
//! createAudioSourceContentReader(), getContentReaderEventCount(), n times getContentReaderDataForEvent(),
//! destroyContentReader()", and "no other call to this document controller may be made in-between". Here
//!
//! - [`content`](DocumentController::content) answers the first two at once with an [`Availability`], which
//!   the reader needs ("only be called after availability has been confirmed");
//! - a [`ContentReader`] borrows the controller, so no model call is possible while it lives (a forgotten one
//!   leaves every later model call `Busy`), and its event type is the content type, so the type of an event
//!   is never guessed;
//! - the **time domain** follows the target: an audio source and an audio modification take a range in
//!   [`ModificationTime`], a playback region one in [`PlaybackTime`] (the header's "relative to the start of
//!   the audio source/modification" and "of the song").

use std::ffi::{c_char, c_void};
use std::marker::PhantomData;
use std::sync::atomic::Ordering;

use tutti_ara_sys as sys;
use tutti_units::{Hz, Seconds};

use crate::controller::{DocumentController, callback};
use crate::error::{Error, ErrorKind};
use crate::model::{range_ptr, range_raw};
use crate::record::{Record, Tables, from_raw};
use crate::value::{
    AudioModificationId, AudioSourceId, ContentTypeId, ModificationTime, PlaybackRegionId,
    PlaybackTime, TimeRange,
};

/// How reliable the information is (`ARAContentGrade`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[non_exhaustive]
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

impl TryFrom<i32> for ContentGrade {
    type Error = i32;

    /// The grade with this value, or the value back when the header lists none.
    fn try_from(raw: i32) -> Result<Self, i32> {
        Ok(match raw {
            0 => Self::Initial,
            1 => Self::Detected,
            2 => Self::Adjusted,
            3 => Self::Approved,
            other => return Err(other),
        })
    }
}

/// That content of type `E` is available, and how reliable it is. It is the proof
/// [`content_reader`](DocumentController::content_reader) asks for; it is not tied to the object it was
/// asked of, and a reader of another object is the plug-in's to refuse.
pub struct Availability<E> {
    grade: ContentGrade,
    _event: PhantomData<fn() -> E>,
}

impl<E> Availability<E> {
    /// How reliable the information is.
    #[must_use]
    pub fn grade(&self) -> ContentGrade {
        self.grade
    }
}

impl<E> Clone for Availability<E> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<E> Copy for Availability<E> {}

impl<E> std::fmt::Debug for Availability<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Availability")
            .field("grade", &self.grade)
            .finish()
    }
}

/// A note (`ARAContentNote`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Note {
    /// The average frequency; `None` for a note with no defined pitch (percussive).
    pub frequency: Option<Hz>,
    /// The pitch as a MIDI note number (A4 is 69), which may exceed `0..=127`; `None` when undefined.
    pub pitch: Option<i32>,
    /// The level, `0.0` (weak) to `1.0` (strong), on a perceptual scale.
    pub volume: f32,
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
pub struct TempoEntry {
    /// The position in seconds.
    pub time: Seconds,
    /// The position in quarter notes.
    pub quarter: f64,
}

/// A bar signature (`ARAContentBarSignature`): valid until the next one.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct BarSignature {
    /// The numerator.
    pub numerator: i32,
    /// The denominator.
    pub denominator: i32,
    /// Where it starts, in quarter notes.
    pub position: f64,
}

/// The tuning of the octave (`ARAContentTuning`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Tuning {
    /// The frequency of the concert pitch A.
    pub concert_pitch: Hz,
    /// The root of `offsets`, as an index in the circle of fifths from C.
    pub root: i32,
    /// The offset of each pitch class from equal temperament in cents, the first being the root.
    pub offsets: [f32; 12],
    /// The name as the provider displays it.
    pub name: Option<String>,
}

/// A key signature (`ARAContentKeySignature`): valid until the next one.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct KeySignature {
    /// The root, as an index in the circle of fifths from C.
    pub root: i32,
    /// Whether each chromatic interval above the root is in the scale.
    pub used: [bool; 12],
    /// The name as the provider displays it.
    pub name: Option<String>,
    /// Where it starts, in quarter notes.
    pub position: f64,
}

/// A chord of a lead sheet (`ARAContentChord`): valid until the next one.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Chord {
    /// The root, as an index in the circle of fifths from C.
    pub root: i32,
    /// The bass note, as an index in the circle of fifths from C.
    pub bass: i32,
    /// For each chromatic interval above the root: `0` unused, `1` to `13` the diatonic degree it has in
    /// the chord, `255` used with no known degree. All unused is the "undefined chord" that marks a gap.
    pub intervals: [u8; 12],
    /// The name as the provider displays it.
    pub name: Option<String>,
    /// Where it starts, in quarter notes.
    pub position: f64,
}

impl Note {
    /// A note with no pitch, at full level, from `start` lasting `duration`.
    #[must_use]
    pub fn new(start: Seconds, duration: Seconds) -> Self {
        Self {
            frequency: None,
            pitch: None,
            volume: 1.0,
            start,
            attack: Seconds::new(0.0),
            duration,
            signal_duration: duration,
        }
    }

    /// The note's pitch: its average frequency and its MIDI note number.
    #[must_use]
    pub fn with_pitch(mut self, frequency: Hz, pitch: i32) -> Self {
        self.frequency = Some(frequency);
        self.pitch = Some(pitch);
        self
    }

    /// The note's level, `0.0` to `1.0` (checked where the plug-in is given it).
    #[must_use]
    pub fn with_volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }
}

impl TempoEntry {
    /// The point where `time` is `quarter` quarter notes.
    #[must_use]
    pub fn new(time: Seconds, quarter: f64) -> Self {
        Self { time, quarter }
    }
}

impl BarSignature {
    /// The signature `numerator/denominator` from `position` quarter notes.
    #[must_use]
    pub fn new(numerator: i32, denominator: i32, position: f64) -> Self {
        Self {
            numerator,
            denominator,
            position,
        }
    }
}

impl Tuning {
    /// A tuning of concert pitch `concert_pitch` with `offsets` cents from `root` on.
    #[must_use]
    pub fn new(concert_pitch: Hz, root: i32, offsets: [f32; 12]) -> Self {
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
    pub fn new(root: i32, used: [bool; 12], position: f64) -> Self {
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
    pub fn new(root: i32, bass: i32, intervals: [u8; 12], position: f64) -> Self {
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
    use crate::record::Tables;

    pub trait Event {}

    pub trait Target: Copy {
        fn which() -> Which;
        fn plugin_ref(self, tables: &Tables) -> Option<usize>;
        fn describe(self) -> (&'static str, u64);
    }
}

/// An event type of a content reader: [`Note`], [`TempoEntry`], [`BarSignature`], [`Tuning`],
/// [`KeySignature`] or [`Chord`]. Sealed: the header lists these.
pub trait ContentEvent: sealed::Event + Sized {
    /// The content type that has events of this type.
    const TYPE: ContentTypeId;

    /// Copies the event the plug-in's pointer names.
    ///
    /// # Safety
    ///
    /// `event` is what `getContentReaderDataForEvent` returned for this type: a pointer to the event struct,
    /// valid until the next call, not necessarily aligned.
    #[doc(hidden)]
    unsafe fn read(event: *const c_void) -> Self;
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
    ($id:ty, $domain:ty, $which:ident, $table:ident, $name:literal) => {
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
    "audio source"
);
target!(
    AudioModificationId,
    ModificationTime,
    Modification,
    modifications,
    "audio modification"
);
target!(
    PlaybackRegionId,
    PlaybackTime,
    Region,
    regions,
    "playback region"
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
        impl sealed::Event for $ty {}
        impl ContentEvent for $ty {
            const TYPE: ContentTypeId = ContentTypeId::$type;
            unsafe fn read(event: *const c_void) -> Self {
                // SAFETY: the contract of `read`: the struct, maybe unaligned.
                let $e = unsafe { event.cast::<$raw>().read_unaligned() };
                $build
            }
        }
    };
}

event!(Note, sys::ARAContentNote, Notes, |e| Note {
    frequency: {
        let f = { e.frequency };
        (f != 0.0).then(|| Hz::new(f64::from(f)))
    },
    pitch: {
        let p = { e.pitchNumber };
        (p != i32::MIN).then_some(p)
    },
    volume: { e.volume },
    start: Seconds::new({ e.startPosition }),
    attack: Seconds::new({ e.attackDuration }),
    duration: Seconds::new({ e.noteDuration }),
    signal_duration: Seconds::new({ e.signalDuration }),
});
event!(TempoEntry, sys::ARAContentTempoEntry, TempoEntries, |e| {
    TempoEntry {
        time: Seconds::new({ e.timePosition }),
        quarter: { e.quarterPosition },
    }
});
event!(
    BarSignature,
    sys::ARAContentBarSignature,
    BarSignatures,
    |e| BarSignature {
        numerator: { e.numerator },
        denominator: { e.denominator },
        position: { e.position },
    }
);
event!(Tuning, sys::ARAContentTuning, StaticTuning, |e| Tuning {
    concert_pitch: Hz::new(f64::from({ e.concertPitchFrequency })),
    root: { e.root },
    offsets: { e.tunings },
    name: read_name({ e.name }),
});
event!(
    KeySignature,
    sys::ARAContentKeySignature,
    KeySignatures,
    |e| KeySignature {
        root: { e.root },
        used: { e.intervals }.map(|byte| byte != 0),
        name: read_name({ e.name }),
        position: { e.position },
    }
);
event!(Chord, sys::ARAContentChord, SheetChords, |e| Chord {
    root: { e.root },
    bass: { e.bass },
    intervals: { e.intervals },
    name: read_name({ e.name }),
    position: { e.position },
});

impl Record {
    fn content_ref<T: ContentTarget>(&self, call: &'static str, target: T) -> Result<usize, Error> {
        target.plugin_ref(&self.tables.lock()).ok_or_else(|| {
            let (what, id) = target.describe();
            Error::new(
                ErrorKind::NotFound,
                call,
                format_args!("the controller holds no {what} {id}"),
            )
        })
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
    /// [`Malformed`](ErrorKind::Malformed) for a grade the header does not list or a plug-in with no such
    /// function, [`Panicked`](ErrorKind::Panicked) for a plug-in that panicked.
    pub fn content<E: ContentEvent, T: ContentTarget>(
        &self,
        target: T,
    ) -> Result<Option<Availability<E>>, Error> {
        const CALL: &str = "query the content";
        let record = &*self.record;
        record.ensure_open(CALL)?;
        let plugin_ref = record.content_ref(CALL, target)?;
        let content = E::TYPE.to_raw();
        if !record.is_content_available(CALL, T::which(), plugin_ref, content)? {
            return Ok(None);
        }
        let raw = record.content_grade(CALL, T::which(), plugin_ref, content)?;
        let grade = ContentGrade::try_from(raw).map_err(|raw| {
            Error::malformed(CALL, format_args!("the plug-in answered the grade {raw}"))
        })?;
        Ok(Some(Availability {
            grade,
            _event: PhantomData,
        }))
    }

    /// A reader of the `E` events of `target` over `range` (all of it for `None`; "all events that at least
    /// partially intersect with the range", which the plug-in may exceed). The reader borrows the controller:
    /// no other call is made while it lives, as the header requires.
    ///
    /// # Errors
    ///
    /// [`NotFound`](ErrorKind::NotFound) for an object the controller does not hold,
    /// [`InvalidInput`](ErrorKind::InvalidInput) for a range that is not finite or has a negative duration,
    /// [`Refused`](ErrorKind::Refused) when the plug-in gave no reader, [`Malformed`](ErrorKind::Malformed)
    /// for a negative event count.
    pub fn content_reader<E: ContentEvent, T: ContentTarget>(
        &self,
        target: T,
        availability: Availability<E>,
        range: Option<TimeRange<T::Domain>>,
    ) -> Result<ContentReader<'_, E>, Error> {
        const CALL: &str = "create a content reader";
        let _ = availability;
        let record = &*self.record;
        record.ensure_open(CALL)?;
        let plugin_ref = record.content_ref(CALL, target)?;
        let range = range_raw(CALL, range)?;
        let reader =
            record.create_content_reader(CALL, T::which(), plugin_ref, E::TYPE.to_raw(), &range)?;
        if reader == 0 || reader == usize::MAX {
            return Err(Error::new(
                ErrorKind::Refused,
                CALL,
                "the plug-in gave no content reader",
            ));
        }
        record.open_readers.fetch_add(1, Ordering::AcqRel);
        // From here the guard destroys the reader, whatever happens.
        let mut guard = ContentReader {
            record,
            reader,
            count: 0,
            next: 0,
            _event: PhantomData,
        };
        const COUNT: &str = "count the events of a content reader";
        let (c, f) = callback!(record, COUNT, getContentReaderEventCount)?;
        // SAFETY: the plug-in's function with the reader it gave.
        let count = record.call(COUNT, || unsafe { f(c, from_raw(reader)) })?;
        guard.count = usize::try_from(count).map_err(|_| {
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
    /// [`NotFound`](ErrorKind::NotFound) for an unknown source.
    pub fn analysis_incomplete<E: ContentEvent>(
        &self,
        source: AudioSourceId,
    ) -> Result<bool, Error> {
        const CALL: &str = "query whether the analysis is incomplete";
        let record = &*self.record;
        record.ensure_open(CALL)?;
        let plugin_ref = record.content_ref(CALL, source)?;
        let (c, f) = callback!(record, CALL, isAudioSourceContentAnalysisIncomplete)?;
        // SAFETY: the plug-in's function with its own controller ref and the ref it gave.
        let answer = record.call(CALL, || unsafe {
            f(c, from_raw(plugin_ref), E::TYPE.to_raw())
        })?;
        Ok(answer != 0)
    }

    /// `requestAudioSourceContentAnalysis`: asks the plug-in to analyse the source for `types`, all in one
    /// call as the header prefers. Progress arrives in [`Notices`](crate::Notices) and the result as a content
    /// change of the source.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) for an empty list or a type the factory does not list in
    /// [`analyzeable_content_types`](crate::Factory::analyzeable_content_types) (the header: "a non-empty
    /// subset"), [`NotFound`](ErrorKind::NotFound) for an unknown source.
    pub fn request_analysis(
        &mut self,
        source: AudioSourceId,
        types: &[ContentTypeId],
    ) -> Result<(), Error> {
        const CALL: &str = "request an analysis";
        let record = &*self.record;
        record.ensure_open(CALL)?;
        if types.is_empty() {
            return Err(Error::invalid(CALL, "the content types are not empty"));
        }
        let offered = record.factory.analyzeable_content_types();
        if let Some(missing) = types.iter().find(|ty| !offered.contains(ty)) {
            return Err(Error::invalid(
                CALL,
                format_args!("the plug-in does not analyse {missing:?}"),
            ));
        }
        let plugin_ref = record.content_ref(CALL, source)?;
        let raw: Vec<sys::ARAContentType> = types.iter().map(|ty| ty.to_raw() as _).collect();
        let (c, f) = callback!(record, CALL, requestAudioSourceContentAnalysis)?;
        // SAFETY: the plug-in's function and the ref it gave; the types are valid for the call only, which
        // is all the header asks.
        record.call(CALL, || unsafe {
            f(c, from_raw(plugin_ref), raw.len(), raw.as_ptr());
        })
    }
}

/// The events of one content reader, in the order the plug-in gives them. Each item is the event or why it
/// could not be read; the reader is destroyed when it is dropped.
///
/// It borrows the [`DocumentController`]: no model call can be made while it lives.
pub struct ContentReader<'c, E> {
    record: &'c Record,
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
        let record = self.record;
        let event = callback!(record, CALL, getContentReaderDataForEvent).and_then(|(c, f)| {
            let index = i32::try_from(index).expect("an event count is an i32");
            // SAFETY: the plug-in's function with the reader it gave and an index below its count.
            record.call(CALL, || unsafe { f(c, from_raw(self.reader), index) })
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
                Ok(unsafe { E::read(pointer.cast()) })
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
        self.record.destroy_content_reader(self.reader);
        self.record.open_readers.fetch_sub(1, Ordering::AcqRel);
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
