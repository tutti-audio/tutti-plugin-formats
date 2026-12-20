//! Content the host gives the plug-in: the song's timeline (tempo map, bar signatures, key signatures, chords
//! of a musical context) and what the host knows of an audio source (a known tempo or key).
//!
//! The app implements [`ContentAccess`] and offers it with
//! [`HostServicesBuilder::with_content_access`](crate::HostServicesBuilder::with_content_access); without it
//! the plug-in sees a null interface, which the header allows ("plug-in must check").
//!
//! # Threads
//!
//! "Its functions may only be called from `create...()` or `update...()` for the object currently
//! created/updated, or from `endEditing()` for any object": always the model thread, inside a plug-in call.
//! A callback on another thread, or outside a call, is refused and counted in
//! [`outside_model_call`](crate::Counts::outside_model_call); a thread inside a realtime scope is refused
//! before any lookup and counted in [`misthreaded`](crate::Counts::misthreaded). The access is called with no binding lock held other than its own.
//!
//! # What the binding checks
//!
//! An event the app gives is checked before the plug-in sees it, and one that is not valid is answered
//! `NULL` and counted in [`bad_content`](crate::Counts::bad_content): a number that is not finite, a name
//! with a NUL, a chord interval byte the header does not list (`0`, `1..=13`, `255`), or an event of another
//! content type than the reader's. (A volume outside `0..=1` and a bar signature with a zero side cannot be
//! written: the types refuse them.) A tempo map read whole with fewer than two points ("there must always be
//! at least 2 sync points") or whose first point is not at quarter 0 ("a tempo sync point given at quarter
//! 0") is refused when the reader is made, and counted the same; so is a reader of the bar signatures, key
//! signatures or chords of a musical context whose tempo map (asked of the app whole) is not valid ("a valid
//! tempo map must be provided"). An event that is out of order is delivered and counted ("Event sort order is
//! by ...").

use std::ffi::{CString, c_void};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;

use crate::content::{BarSignature, Chord, ContentGrade, KeySignature, Note, TempoEntry, Tuning};
use crate::host::{ptr, with_record};
use crate::record::Record;
use crate::table::{Handle, Kind};
use crate::value::{
    AudioSourceId, ContentTypeId, ModificationTime, MusicalContextId, PlaybackTime, TimeRange,
};
use tutti_units::Seconds;

/// What a host content request is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostSubject {
    /// The song's timeline.
    MusicalContext(MusicalContextId),
    /// What the host knows of an audio source.
    AudioSource(AudioSourceId),
}

/// A request for the events of a subject: all of them, or those that intersect a range (in the song's time
/// for a musical context, in the source's for an audio source).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostRequest {
    /// Events of a musical context.
    MusicalContext {
        /// The musical context.
        id: MusicalContextId,
        /// The range, or `None` for all of it.
        range: Option<TimeRange<PlaybackTime>>,
    },
    /// Events of an audio source.
    AudioSource {
        /// The audio source.
        id: AudioSourceId,
        /// The range, or `None` for all of it.
        range: Option<TimeRange<ModificationTime>>,
    },
}

/// One event of a host content reader.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum HostEvent {
    /// A note.
    Note(Note),
    /// A point of the tempo map.
    Tempo(TempoEntry),
    /// A bar signature.
    Bar(BarSignature),
    /// The tuning.
    Tuning(Tuning),
    /// A key signature.
    Key(KeySignature),
    /// A chord.
    Chord(Chord),
}

impl HostEvent {
    /// The content type the event belongs to.
    #[must_use]
    pub fn content_type(&self) -> ContentTypeId {
        match self {
            Self::Note(_) => ContentTypeId::Notes,
            Self::Tempo(_) => ContentTypeId::TempoEntries,
            Self::Bar(_) => ContentTypeId::BarSignatures,
            Self::Tuning(_) => ContentTypeId::StaticTuning,
            Self::Key(_) => ContentTypeId::KeySignatures,
            Self::Chord(_) => ContentTypeId::SheetChords,
        }
    }

    /// The position the header sorts the events of a reader by.
    fn position(&self) -> Option<f64> {
        match self {
            Self::Note(n) => Some(n.start.get()),
            Self::Tempo(t) => Some(t.time.get()),
            Self::Bar(b) => Some(b.position.get()),
            Self::Tuning(_) => None,
            Self::Key(k) => Some(k.position.get()),
            Self::Chord(c) => Some(c.position.get()),
        }
    }

    /// Whether the plug-in may be given this event.
    fn is_valid(&self) -> bool {
        let finite = |values: &[f64]| values.iter().all(|v| v.is_finite());
        let named = |name: &Option<String>| name.as_ref().is_none_or(|name| !name.contains('\0'));
        match self {
            Self::Note(n) => {
                finite(&[
                    n.start.get(),
                    n.attack.get(),
                    n.duration.get(),
                    n.signal_duration.get(),
                ]) && n
                    .frequency
                    .is_none_or(|f| f.get().is_finite() && f.get() > 0.0)
            }
            Self::Tempo(t) => finite(&[t.time.get(), t.quarter.get()]),
            Self::Bar(b) => finite(&[b.position.get()]),
            Self::Tuning(t) => {
                t.concert_pitch.get().is_finite()
                    && t.concert_pitch.get() > 0.0
                    && t.offsets.iter().all(|o| o.get().is_finite())
                    && named(&t.name)
            }
            Self::Key(k) => finite(&[k.position.get()]) && named(&k.name),
            Self::Chord(c) => {
                finite(&[c.position.get()])
                    && named(&c.name)
                    && c.intervals
                        .iter()
                        .all(|byte| crate::content::is_chord_interval(*byte))
            }
        }
    }
}

/// The events of one host content reader. Called from the model thread only.
pub trait EventSource: Send {
    /// How many events there are.
    fn len(&self) -> usize;

    /// Whether there are none.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The event at `index`, below [`len`](Self::len).
    fn event(&mut self, index: usize) -> Option<HostEvent>;
}

/// The content the host gives the plug-in. Called from the model thread, inside a plug-in call.
pub trait ContentAccess: Send + 'static {
    /// The grade of the content of type `content` of `subject`, or `None` when it is not available.
    fn grade(&mut self, subject: HostSubject, content: ContentTypeId) -> Option<ContentGrade>;

    /// A reader of the events of type `content` for `request`, or `None` when the host cannot give them (the
    /// plug-in gets a null reader).
    fn reader(
        &mut self,
        request: HostRequest,
        content: ContentTypeId,
    ) -> Option<Box<dyn EventSource>>;
}

/// The binding's side of the app's access: one lock around it.
pub(crate) type SharedAccess = Arc<Mutex<Box<dyn ContentAccess>>>;

pub(crate) fn shared(access: impl ContentAccess) -> SharedAccess {
    // Taken from the plug-in's calls, so built initialized.
    Arc::new(Mutex::new_initialized(Box::new(access)))
}

/// An event in the shape the plug-in reads, kept until the next call.
enum Raw {
    None,
    Note(sys::ARAContentNote),
    Tempo(sys::ARAContentTempoEntry),
    Bar(sys::ARAContentBarSignature),
    Tuning(sys::ARAContentTuning),
    Key(sys::ARAContentKeySignature),
    Chord(sys::ARAContentChord),
}

struct State {
    events: Box<dyn EventSource>,
    content: ContentTypeId,
    count: usize,
    raw: Raw,
    /// The name the raw event points at.
    name: Option<CString>,
    last: Option<f64>,
}

// SAFETY: the raw pointers in `Raw` point into the state's own `name` (owned here) or are null; the app's
// `EventSource` is `Send`. The state is reached only under its lock.
unsafe impl Send for State {}

/// One reader the app made for the plug-in.
pub(crate) struct HostReader {
    state: Mutex<State>,
}

impl HostReader {
    fn new(events: Box<dyn EventSource>, content: ContentTypeId) -> Arc<Self> {
        let count = events.len().min(i32::MAX as usize);
        Arc::new(Self {
            state: Mutex::new_initialized(State {
                events,
                content,
                count,
                raw: Raw::None,
                name: None,
                last: None,
            }),
        })
    }
}

fn c_name(name: Option<&String>) -> Option<CString> {
    name.and_then(|name| CString::new(name.as_str()).ok())
}

impl State {
    /// The event at `index` in the plug-in's shape, or `None` for one that is refused (counted by the
    /// caller).
    fn load(&mut self, index: usize) -> Result<*const c_void, Refusal> {
        let event = self.events.event(index).ok_or(Refusal::Missing)?;
        if event.content_type() != self.content || !event.is_valid() {
            return Err(Refusal::Invalid);
        }
        let out_of_order = match (event.position(), self.last) {
            (Some(position), Some(last)) => position < last,
            _ => false,
        };
        if let Some(position) = event.position() {
            self.last = Some(position);
        }
        self.name = None;
        self.raw = match &event {
            HostEvent::Note(n) => Raw::Note(sys::ARAContentNote {
                frequency: n.frequency.map_or(0.0, |f| f.get() as f32),
                pitchNumber: n.pitch.map_or(i32::MIN, crate::content::midi_number),
                volume: n.volume.get() as f32,
                startPosition: n.start.get(),
                attackDuration: n.attack.get(),
                noteDuration: n.duration.get(),
                signalDuration: n.signal_duration.get(),
            }),
            HostEvent::Tempo(t) => Raw::Tempo(sys::ARAContentTempoEntry {
                timePosition: t.time.get(),
                quarterPosition: t.quarter.get(),
            }),
            HostEvent::Bar(b) => Raw::Bar(sys::ARAContentBarSignature {
                numerator: b.signature.beats_per_bar().get() as i32,
                denominator: b.signature.note_value().get() as i32,
                position: b.position.get(),
            }),
            HostEvent::Tuning(t) => {
                self.name = c_name(t.name.as_ref());
                Raw::Tuning(sys::ARAContentTuning {
                    concertPitchFrequency: t.concert_pitch.get() as f32,
                    root: t.root,
                    tunings: t.offsets.map(|cents| cents.get() as f32),
                    name: self.name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                })
            }
            HostEvent::Key(k) => {
                self.name = c_name(k.name.as_ref());
                Raw::Key(sys::ARAContentKeySignature {
                    root: k.root,
                    intervals: k.used.map(|used| if used { 0xFF } else { 0 }),
                    name: self.name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                    position: k.position.get(),
                })
            }
            HostEvent::Chord(c) => {
                self.name = c_name(c.name.as_ref());
                Raw::Chord(sys::ARAContentChord {
                    root: c.root,
                    bass: c.bass,
                    intervals: c.intervals,
                    name: self.name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                    position: c.position.get(),
                })
            }
        };
        let pointer: *const c_void = match &self.raw {
            Raw::None => std::ptr::null(),
            Raw::Note(e) => std::ptr::from_ref(e).cast(),
            Raw::Tempo(e) => std::ptr::from_ref(e).cast(),
            Raw::Bar(e) => std::ptr::from_ref(e).cast(),
            Raw::Tuning(e) => std::ptr::from_ref(e).cast(),
            Raw::Key(e) => std::ptr::from_ref(e).cast(),
            Raw::Chord(e) => std::ptr::from_ref(e).cast(),
        };
        if out_of_order {
            Err(Refusal::OutOfOrder(pointer))
        } else {
            Ok(pointer)
        }
    }
}

enum Refusal {
    /// The app has no event at an index below its length.
    Missing,
    /// Not valid, or of another type than the reader's.
    Invalid,
    /// Valid but out of order: still delivered.
    OutOfOrder(*const c_void),
}

/// Whether a content callback may run: on the model thread, inside a plug-in call. Counts what it refuses.
pub(crate) fn allowed(record: &Record) -> bool {
    if !record.is_model_thread() || record.in_call.load(Ordering::Acquire) == 0 {
        record.counters.outside_model_call.add(1);
        return false;
    }
    true
}

fn subject_of(record: &Record, raw: usize) -> Option<HostSubject> {
    let (kind, handle) = Handle::decode(raw)?;
    let tables = record.tables.lock();
    match kind {
        Kind::MusicalContext => tables
            .contexts
            .get(handle)
            .map(|entry| HostSubject::MusicalContext(entry.id)),
        Kind::AudioSource => tables
            .sources
            .get(handle)
            .map(|entry| HostSubject::AudioSource(entry.id)),
        _ => None,
    }
}

fn grade_raw(grade: ContentGrade) -> sys::ARAContentGrade {
    match grade {
        ContentGrade::Initial => 0,
        ContentGrade::Detected => 1,
        ContentGrade::Adjusted => 2,
        ContentGrade::Approved => 3,
        // `ContentGrade` is non-exhaustive: a later grade is a placeholder until it is mapped.
        #[allow(unreachable_patterns)]
        _ => 0,
    }
}

unsafe extern "C" fn is_available<S>(
    controller: sys::ARAContentAccessControllerHostRef,
    subject: *mut S,
    content: sys::ARAContentType,
) -> sys::ARABool {
    with_record(
        controller.addr(),
        Kind::ControllerContent,
        sys::kARAFalse,
        |record| {
            let Some(access) = &record.services.content else {
                return sys::kARAFalse;
            };
            if !allowed(record) {
                return sys::kARAFalse;
            }
            let (Some(subject), Ok(content)) = (
                subject_of(record, subject.addr()),
                ContentTypeId::try_from(content),
            ) else {
                record.counters.stale_refs.add(1);
                return sys::kARAFalse;
            };
            let grade = record.try_guarded(|| access.lock().grade(subject, content));
            sys::ARABool::from(grade.flatten().is_some())
        },
    )
}

unsafe extern "C" fn get_grade<S>(
    controller: sys::ARAContentAccessControllerHostRef,
    subject: *mut S,
    content: sys::ARAContentType,
) -> sys::ARAContentGrade {
    with_record(controller.addr(), Kind::ControllerContent, 0, |record| {
        let Some(access) = &record.services.content else {
            return 0;
        };
        if !allowed(record) {
            return 0;
        }
        let (Some(subject), Ok(content)) = (
            subject_of(record, subject.addr()),
            ContentTypeId::try_from(content),
        ) else {
            record.counters.stale_refs.add(1);
            return 0;
        };
        record
            .try_guarded(|| access.lock().grade(subject, content))
            .flatten()
            .map_or(0, grade_raw)
    })
}

unsafe extern "C" fn create_reader<S>(
    controller: sys::ARAContentAccessControllerHostRef,
    subject: *mut S,
    content: sys::ARAContentType,
    range: *const sys::ARAContentTimeRange,
) -> sys::ARAContentReaderHostRef {
    with_record(
        controller.addr(),
        Kind::ControllerContent,
        std::ptr::null_mut(),
        |record| {
            let Some(access) = &record.services.content else {
                return std::ptr::null_mut();
            };
            if !allowed(record) {
                return std::ptr::null_mut();
            }
            let (Some(subject), Ok(content)) = (
                subject_of(record, subject.addr()),
                ContentTypeId::try_from(content),
            ) else {
                record.counters.stale_refs.add(1);
                return std::ptr::null_mut();
            };
            let range = if range.is_null() {
                None
            } else {
                // SAFETY: the plug-in passes a range valid for the call, or null.
                let range = unsafe { range.read_unaligned() };
                let (start, duration) = (range.start, range.duration);
                if !(start.is_finite() && duration.is_finite() && duration >= 0.0) {
                    record.counters.bad_arguments.add(1);
                    return std::ptr::null_mut();
                }
                Some((Seconds::new(start), Seconds::new(duration)))
            };
            let request = match subject {
                HostSubject::MusicalContext(id) => HostRequest::MusicalContext {
                    id,
                    range: range.map(|(s, d)| TimeRange::new(s, d)),
                },
                HostSubject::AudioSource(id) => HostRequest::AudioSource {
                    id,
                    range: range.map(|(s, d)| TimeRange::new(s, d)),
                },
            };
            let events = record
                .try_guarded(|| access.lock().reader(request, content))
                .flatten();
            let Some(mut events) = events else {
                return std::ptr::null_mut();
            };
            // The header's rules of the tempo map: a whole map has at least two sync points, the first at
            // quarter 0; and the bar, key and chord events of a musical context need a valid map.
            let needs_map = matches!(
                content,
                ContentTypeId::BarSignatures
                    | ContentTypeId::KeySignatures
                    | ContentTypeId::SheetChords
            );
            let map_valid = match (content, subject) {
                (ContentTypeId::TempoEntries, _) => {
                    range.is_some() || whole_map_is_valid(&mut *events)
                }
                (_, HostSubject::MusicalContext(id)) if needs_map => {
                    let whole = HostRequest::MusicalContext { id, range: None };
                    record
                        .try_guarded(|| {
                            access
                                .lock()
                                .reader(whole, ContentTypeId::TempoEntries)
                                .is_some_and(|mut map| whole_map_is_valid(&mut *map))
                        })
                        .unwrap_or(false)
                }
                _ => true,
            };
            if !map_valid {
                record.counters.bad_content.add(1);
                return std::ptr::null_mut();
            }
            let reader = HostReader::new(events, content);
            let handle = record.tables.lock().host_readers.insert(reader);
            ptr(handle.encode(Kind::ContentReader))
        },
    )
}

/// Whether a tempo map read whole is valid: "at least 2 sync points" and "a tempo sync point given at
/// quarter 0, even if there is no actual tempo change at this point in time". (With a range the quarter 0
/// rule holds only if quarter 0 lies in the range, which the app's reader alone knows: not checked.)
fn whole_map_is_valid(events: &mut dyn EventSource) -> bool {
    events.len() >= 2
        && matches!(
            events.event(0),
            Some(HostEvent::Tempo(first)) if first.quarter.get() == 0.0 && first.time.get().is_finite()
        )
}

fn reader_of(record: &Record, raw: usize) -> Option<Arc<HostReader>> {
    let handle = Handle::decode_kind(raw, Kind::ContentReader)?;
    record.tables.lock().host_readers.get(handle).cloned()
}

unsafe extern "C" fn event_count(
    controller: sys::ARAContentAccessControllerHostRef,
    reader: sys::ARAContentReaderHostRef,
) -> sys::ARAInt32 {
    with_record(controller.addr(), Kind::ControllerContent, 0, |record| {
        if !allowed(record) {
            return 0;
        }
        let Some(reader) = reader_of(record, reader.addr()) else {
            record.counters.stale_refs.add(1);
            return 0;
        };
        i32::try_from(reader.state.lock().count).unwrap_or(i32::MAX)
    })
}

unsafe extern "C" fn data_for_event(
    controller: sys::ARAContentAccessControllerHostRef,
    reader: sys::ARAContentReaderHostRef,
    index: sys::ARAInt32,
) -> *const c_void {
    with_record(
        controller.addr(),
        Kind::ControllerContent,
        std::ptr::null(),
        |record| {
            if !allowed(record) {
                return std::ptr::null();
            }
            let Some(reader) = reader_of(record, reader.addr()) else {
                record.counters.stale_refs.add(1);
                return std::ptr::null();
            };
            let mut state = reader.state.lock();
            let Some(index) = usize::try_from(index).ok().filter(|i| *i < state.count) else {
                record.counters.bad_arguments.add(1);
                return std::ptr::null();
            };
            // The app's event source runs under the guard; a panic answers no event.
            let loaded = record.try_guarded(|| state.load(index));
            match loaded {
                Some(Ok(pointer)) => pointer,
                Some(Err(Refusal::OutOfOrder(pointer))) => {
                    record.counters.bad_content.add(1);
                    pointer
                }
                Some(Err(Refusal::Missing | Refusal::Invalid)) => {
                    record.counters.bad_content.add(1);
                    std::ptr::null()
                }
                None => std::ptr::null(),
            }
        },
    )
}

unsafe extern "C" fn destroy_reader(
    controller: sys::ARAContentAccessControllerHostRef,
    reader: sys::ARAContentReaderHostRef,
) {
    with_record(controller.addr(), Kind::ControllerContent, (), |record| {
        if !allowed(record) {
            return;
        }
        let removed = Handle::decode_kind(reader.addr(), Kind::ContentReader)
            .and_then(|handle| record.tables.lock().host_readers.remove(handle));
        if removed.is_none() {
            record.counters.stale_refs.add(1);
        }
        // The app's source is dropped here, with no lock held.
        drop(removed);
    });
}

pub(crate) static CONTENT_ACCESS: sys::ARAContentAccessControllerInterface =
    sys::ARAContentAccessControllerInterface {
        structSize: sys::implemented_size::<sys::ARAContentAccessControllerInterface>(
            "destroyContentReader",
        ),
        isMusicalContextContentAvailable: Some(
            is_available::<sys::ARAMusicalContextHostRefMarkupType>,
        ),
        getMusicalContextContentGrade: Some(get_grade::<sys::ARAMusicalContextHostRefMarkupType>),
        createMusicalContextContentReader: Some(
            create_reader::<sys::ARAMusicalContextHostRefMarkupType>,
        ),
        isAudioSourceContentAvailable: Some(is_available::<sys::ARAAudioSourceHostRefMarkupType>),
        getAudioSourceContentGrade: Some(get_grade::<sys::ARAAudioSourceHostRefMarkupType>),
        createAudioSourceContentReader: Some(create_reader::<sys::ARAAudioSourceHostRefMarkupType>),
        getContentReaderEventCount: Some(event_count),
        getContentReaderDataForEvent: Some(data_for_event),
        destroyContentReader: Some(destroy_reader),
    };
