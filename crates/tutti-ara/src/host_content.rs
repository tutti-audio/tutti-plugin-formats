use std::ffi::{CString, c_void};
use std::sync::Arc;

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;

use crate::content::{BarSignature, Chord, ContentGrade, KeySignature, Note, TempoEntry, Tuning};
use crate::controller_state::ControllerState;
use crate::host::{ptr, with_state};
use crate::table::{Handle, Kind};
use crate::value::{
    AudioSourceId, ContentTypeId, ModificationTime, MusicalContextId, PlaybackTime, TimeRange,
};
use tutti_units::Seconds;

/// What a host content request is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum HostContentSubject {
    /// The song's timeline.
    MusicalContext(MusicalContextId),
    /// What the host knows of an audio source.
    AudioSource(AudioSourceId),
}

/// A request for the events of a subject: all of them, or those that intersect a range (in the song's time
/// for a musical context, in the source's for an audio source).
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum HostContentRequest {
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
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum HostContentEvent {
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

impl HostContentEvent {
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
    /// Whether the binding takes the event: times finite, frequencies finite and above zero, names without a
    /// NUL, chord intervals the header lists. One it does not take is refused and counted when the plug-in asks
    /// for it.
    #[must_use]
    pub fn is_valid(&self) -> bool {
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
pub trait HostContentSource: Send {
    /// How many events there are.
    fn len(&self) -> usize;

    /// Whether there are none.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The event at `index`, below [`len`](Self::len).
    fn event(&mut self, index: usize) -> Option<HostContentEvent>;
}

/// The events as they are: a reader of a list the app already has.
///
/// ```
/// use tutti_ara::{HostContentEvent, HostContentSource};
///
/// let mut source: Box<dyn HostContentSource> = Box::new(Vec::<HostContentEvent>::new());
/// assert!(source.is_empty());
/// assert_eq!(source.event(0), None);
/// ```
impl HostContentSource for Vec<HostContentEvent> {
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn event(&mut self, index: usize) -> Option<HostContentEvent> {
        self.get(index).cloned()
    }
}

/// The content the host gives the plug-in. Called from the model thread, inside a plug-in call.
pub trait ContentAccess: Send + 'static {
    /// The grade of the content of type `content` of `subject`, or `None` when it is not available.
    fn grade(
        &mut self,
        subject: HostContentSubject,
        content: ContentTypeId,
    ) -> Option<ContentGrade>;

    /// A reader of the events of type `content` for `request`, or `None` when the host cannot give them (the
    /// plug-in gets a null reader).
    fn reader(
        &mut self,
        request: HostContentRequest,
        content: ContentTypeId,
    ) -> Option<Box<dyn HostContentSource>>;
}

impl<T: ContentAccess + ?Sized> ContentAccess for Box<T> {
    fn grade(
        &mut self,
        subject: HostContentSubject,
        content: ContentTypeId,
    ) -> Option<ContentGrade> {
        (**self).grade(subject, content)
    }

    fn reader(
        &mut self,
        request: HostContentRequest,
        content: ContentTypeId,
    ) -> Option<Box<dyn HostContentSource>> {
        (**self).reader(request, content)
    }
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
    events: Box<dyn HostContentSource>,
    content: ContentTypeId,
    count: usize,
    raw: Raw,
    /// The name the raw event points at.
    name: Option<CString>,
    last: Option<f64>,
}

// SAFETY: the raw pointers in `Raw` point into the state's own `name` (owned here) or are null; the app's
// `HostContentSource` is `Send`. The state is reached only under its lock.
unsafe impl Send for State {}

/// One reader the app made for the plug-in.
pub(crate) struct HostReader {
    state: Mutex<State>,
}

impl HostReader {
    fn new(events: Box<dyn HostContentSource>, content: ContentTypeId) -> Arc<Self> {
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
            HostContentEvent::Note(n) => Raw::Note(sys::ARAContentNote {
                frequency: n.frequency.map_or(0.0, |f| f.get() as f32),
                pitchNumber: n.pitch.map_or(i32::MIN, crate::content::midi_number),
                volume: n.volume.get() as f32,
                startPosition: n.start.get(),
                attackDuration: n.attack.get(),
                noteDuration: n.duration.get(),
                signalDuration: n.signal_duration.get(),
            }),
            HostContentEvent::Tempo(t) => Raw::Tempo(sys::ARAContentTempoEntry {
                timePosition: t.time.get(),
                quarterPosition: t.quarter.get(),
            }),
            HostContentEvent::Bar(b) => Raw::Bar(sys::ARAContentBarSignature {
                numerator: b.signature.beats_per_bar().get() as i32,
                denominator: b.signature.note_value().get() as i32,
                position: b.position.get(),
            }),
            HostContentEvent::Tuning(t) => {
                self.name = c_name(t.name.as_ref());
                Raw::Tuning(sys::ARAContentTuning {
                    concertPitchFrequency: t.concert_pitch.get() as f32,
                    root: t.root,
                    tunings: t.offsets.map(|cents| cents.get() as f32),
                    name: self.name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                })
            }
            HostContentEvent::Key(k) => {
                self.name = c_name(k.name.as_ref());
                Raw::Key(sys::ARAContentKeySignature {
                    root: k.root,
                    intervals: k.used.map(|used| if used { 0xFF } else { 0 }),
                    name: self.name.as_ref().map_or(std::ptr::null(), |n| n.as_ptr()),
                    position: k.position.get(),
                })
            }
            HostContentEvent::Chord(c) => {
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

/// Whether a reader may be made or content be asked for: on the model thread. Counts what it refuses.
///
/// The header also names the ARA calls to ask from. The SDK's test host checks the thread alone, and JUCE's plug-ins ask
/// from others: they make their playback renderer's audio reader as they are activated, and read the song as they paint.
pub(crate) fn allowed(state: &ControllerState) -> bool {
    if !state.is_model_thread() {
        state.counters.off_model_thread.add(1);
        return false;
    }
    true
}

fn subject_of(state: &ControllerState, raw: usize) -> Option<HostContentSubject> {
    let (kind, handle) = Handle::decode(raw)?;
    let tables = state.tables.lock();
    match kind {
        Kind::MusicalContext => tables
            .contexts
            .get(handle)
            .map(|entry| HostContentSubject::MusicalContext(entry.id)),
        Kind::AudioSource => tables
            .sources
            .get(handle)
            .map(|entry| HostContentSubject::AudioSource(entry.id)),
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
    with_state(
        controller.addr(),
        Kind::ControllerContent,
        sys::kARAFalse,
        |state| {
            let Some(access) = &state.services.content else {
                return sys::kARAFalse;
            };
            if !allowed(state) {
                return sys::kARAFalse;
            }
            let (Some(subject), Ok(content)) = (
                subject_of(state, subject.addr()),
                ContentTypeId::try_from(content),
            ) else {
                state.counters.stale_refs.add(1);
                return sys::kARAFalse;
            };
            let grade = state.try_guarded(|| access.lock().grade(subject, content));
            sys::ARABool::from(grade.flatten().is_some())
        },
    )
}

unsafe extern "C" fn get_grade<S>(
    controller: sys::ARAContentAccessControllerHostRef,
    subject: *mut S,
    content: sys::ARAContentType,
) -> sys::ARAContentGrade {
    with_state(controller.addr(), Kind::ControllerContent, 0, |state| {
        let Some(access) = &state.services.content else {
            return 0;
        };
        if !allowed(state) {
            return 0;
        }
        let (Some(subject), Ok(content)) = (
            subject_of(state, subject.addr()),
            ContentTypeId::try_from(content),
        ) else {
            state.counters.stale_refs.add(1);
            return 0;
        };
        state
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
    with_state(
        controller.addr(),
        Kind::ControllerContent,
        std::ptr::null_mut(),
        |state| {
            let Some(access) = &state.services.content else {
                return std::ptr::null_mut();
            };
            if !allowed(state) {
                return std::ptr::null_mut();
            }
            let (Some(subject), Ok(content)) = (
                subject_of(state, subject.addr()),
                ContentTypeId::try_from(content),
            ) else {
                state.counters.stale_refs.add(1);
                return std::ptr::null_mut();
            };
            let range = if range.is_null() {
                None
            } else {
                // SAFETY: the plug-in passes a range valid for the call, or null.
                let range = unsafe { range.read_unaligned() };
                let (start, duration) = (range.start, range.duration);
                if !(start.is_finite() && duration.is_finite() && duration >= 0.0) {
                    state.counters.bad_arguments.add(1);
                    return std::ptr::null_mut();
                }
                Some((Seconds::new(start), Seconds::new(duration)))
            };
            let request = match subject {
                HostContentSubject::MusicalContext(id) => HostContentRequest::MusicalContext {
                    id,
                    range: range.map(|(s, d)| TimeRange::new(s, d)),
                },
                HostContentSubject::AudioSource(id) => HostContentRequest::AudioSource {
                    id,
                    range: range.map(|(s, d)| TimeRange::new(s, d)),
                },
            };
            let events = state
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
                (_, HostContentSubject::MusicalContext(id)) if needs_map => {
                    let whole = HostContentRequest::MusicalContext { id, range: None };
                    state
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
                state.counters.bad_content.add(1);
                return std::ptr::null_mut();
            }
            let reader = HostReader::new(events, content);
            let handle = state.tables.lock().host_readers.insert(reader);
            ptr(handle.encode(Kind::ContentReader))
        },
    )
}

/// Whether a tempo map read whole is valid: "at least 2 sync points" and "a tempo sync point given at
/// quarter 0, even if there is no actual tempo change at this point in time". (With a range the quarter 0
/// rule holds only if quarter 0 lies in the range, which the app's reader alone knows: not checked.)
fn whole_map_is_valid(events: &mut dyn HostContentSource) -> bool {
    events.len() >= 2
        && matches!(
            events.event(0),
            Some(HostContentEvent::Tempo(first)) if first.quarter.get() == 0.0 && first.time.get().is_finite()
        )
}

fn reader_of(state: &ControllerState, raw: usize) -> Option<Arc<HostReader>> {
    let handle = Handle::decode_kind(raw, Kind::ContentReader)?;
    state.tables.lock().host_readers.get(handle).cloned()
}

unsafe extern "C" fn event_count(
    controller: sys::ARAContentAccessControllerHostRef,
    reader: sys::ARAContentReaderHostRef,
) -> sys::ARAInt32 {
    with_state(controller.addr(), Kind::ControllerContent, 0, |state| {
        if !allowed(state) {
            return 0;
        }
        let Some(reader) = reader_of(state, reader.addr()) else {
            state.counters.stale_refs.add(1);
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
    with_state(
        controller.addr(),
        Kind::ControllerContent,
        std::ptr::null(),
        |state| {
            if !allowed(state) {
                return std::ptr::null();
            }
            let Some(reader) = reader_of(state, reader.addr()) else {
                state.counters.stale_refs.add(1);
                return std::ptr::null();
            };
            let mut reader_state = reader.state.lock();
            let Some(index) = usize::try_from(index)
                .ok()
                .filter(|i| *i < reader_state.count)
            else {
                state.counters.bad_arguments.add(1);
                return std::ptr::null();
            };
            // The app's event source runs under the guard; a panic answers no event.
            let loaded = state.try_guarded(|| reader_state.load(index));
            match loaded {
                Some(Ok(pointer)) => pointer,
                Some(Err(Refusal::OutOfOrder(pointer))) => {
                    state.counters.bad_content.add(1);
                    pointer
                }
                Some(Err(Refusal::Missing | Refusal::Invalid)) => {
                    state.counters.bad_content.add(1);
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
    with_state(controller.addr(), Kind::ControllerContent, (), |state| {
        if !allowed(state) {
            return;
        }
        let removed = Handle::decode_kind(reader.addr(), Kind::ContentReader)
            .and_then(|handle| state.tables.lock().host_readers.remove(handle));
        if removed.is_none() {
            state.counters.stale_refs.add(1);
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
