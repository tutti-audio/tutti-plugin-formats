use std::ffi::c_void;
use std::ptr::{null, null_mut, without_provenance_mut};
use std::sync::Arc;
use tutti_buffers::ChannelCount;

use tutti_ara_sys as sys;
use tutti_units::{FrameOffset, Normalized, SampleRate};

use crate::audio::{AudioAccess, Read, ReaderFormat, ReaderSlot, Staged};
use crate::controller_state::ControllerState;
use crate::events::{AnalysisNotice, Target, span_of};
use crate::registry;
use crate::table::{Handle, Kind, ReaderRef, decode_reader, reader_ref};
use crate::value::{AnalysisState, ContentUpdateFlags, Generation};

/// What tells the app that a playback request was queued.
pub(crate) type Notify = Arc<dyn Fn() + Send + Sync>;

/// What your application offers the plug-in to call: its audio samples, and optionally more.
///
/// Build one with [`HostServices::builder`] and give it to
/// [`Initialized::create_controller`](crate::Initialized::create_controller). The samples are
/// required, because only your application has them. Without an optional service, the plug-in is
/// told that the host does not provide it.
///
/// | Service | Offered with |
/// |---|---|
/// | audio samples | [`builder`](Self::builder), always |
/// | saving and loading the plug-in's archive | always; see [`DocumentController::store`](crate::DocumentController::store) |
/// | reports of what the plug-in changed | [`HostServicesBuilder::with_model_updates`] |
/// | the song's tempo, bars, keys and chords | [`HostServicesBuilder::with_content_access`] |
/// | requests to start, stop or move playback | [`HostServicesBuilder::with_playback_requests`] |
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::HostServices;
///
/// let services = HostServices::builder(NoAudio)
///     .with_model_updates()
///     .with_playback_requests(16)
///     .build();
/// let facts = services.facts();
/// assert!(facts.model_updates());
/// assert_eq!(facts.playback_requests(), Some(16));
/// assert!(!facts.content_access());
/// ```
///
/// # Audio threads
///
/// The header forbids the plug-in these calls on an audio thread. One that comes anyway is refused
/// before any lock is taken, but only if the thread is marked with a
/// [`RealtimeScope`](tutti_rt_scope::RealtimeScope) (see
/// [the crate page](crate#marking-audio-threads)). From an unmarked thread it takes locks, which
/// nothing can detect. [`Counts::realtime_reads`](crate::Counts::realtime_reads),
/// `realtime_requests` and `wrong_thread_calls` count marked threads only.
#[derive(Clone)]
#[non_exhaustive]
pub struct HostServices {
    pub(crate) model_updates: bool,
    pub(crate) audio: Arc<dyn AudioAccess>,
    pub(crate) content: Option<crate::host_content::SharedAccess>,
    /// The capacity of the queue of playback requests, when they are offered.
    pub(crate) playback: Option<usize>,
    /// Called after a request is queued.
    pub(crate) playback_notify: Option<Notify>,
    /// How many playback regions the controller can hold (the cells of the head and tail time).
    pub(crate) max_regions: usize,
}

impl HostServices {
    /// Returns which services are offered, without your code.
    ///
    /// An application that runs the plug-in in another process sends this there.
    ///
    /// See [`HostServices`] for an example.
    #[must_use]
    pub fn facts(&self) -> ServiceFacts {
        ServiceFacts {
            model_updates: self.model_updates,
            content_access: self.content.is_some(),
            playback_requests: self.playback,
            max_regions: self.max_regions,
        }
    }

    /// Returns your audio access.
    #[must_use]
    pub fn audio_access(&self) -> &Arc<dyn AudioAccess> {
        &self.audio
    }

    /// Returns the function given to [`HostServicesBuilder::with_playback_notify`].
    #[must_use]
    pub fn playback_notify(&self) -> Option<&Arc<dyn Fn() + Send + Sync>> {
        self.playback_notify.as_ref()
    }

    /// Calls `f` with your content access, or returns `None` if the services have none.
    ///
    /// The access is locked during the call, so `f` must not reach it again.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::HostServices;
    ///
    /// let services = HostServices::builder(NoAudio).build();
    /// assert_eq!(services.with_content(|_| ()), None);
    /// ```
    pub fn with_content<R>(&self, f: impl FnOnce(&mut dyn crate::ContentAccess) -> R) -> Option<R> {
        self.content
            .as_ref()
            .map(|content| f(&mut **content.lock()))
    }

    /// Starts building the services, with your audio access.
    ///
    /// See [`HostServices`] for an example.
    #[must_use]
    pub fn builder(audio: impl AudioAccess) -> HostServicesBuilder {
        HostServicesBuilder {
            model_updates: false,
            audio: Arc::new(audio),
            content: None,
            playback: None,
            playback_notify: None,
            max_regions: HostServicesBuilder::DEFAULT_MAX_REGIONS,
        }
    }
}

impl std::fmt::Debug for HostServices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostServices")
            .field("model_updates", &self.model_updates)
            .field("content", &self.content.is_some())
            .field("playback", &self.playback)
            .field("max_regions", &self.max_regions)
            .finish_non_exhaustive()
    }
}

/// Which services a [`HostServices`] offers, as a plain value. See [`HostServices::facts`].
///
/// With the `serde` feature, reading one back refuses a queue or a region count above the builder's
/// maximum.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use tutti_ara::HostServices;
///
/// let facts = HostServices::builder(NoAudio).with_playback_requests(8).build().facts();
/// assert!(!facts.model_updates());
/// assert!(!facts.content_access());
/// assert_eq!(facts.playback_requests(), Some(8));
/// assert_eq!(facts.max_regions(), HostServices::builder(NoAudio).build().facts().max_regions());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ServiceFacts {
    model_updates: bool,
    content_access: bool,
    playback_requests: Option<usize>,
    max_regions: usize,
}

impl ServiceFacts {
    /// Returns whether the plug-in can report its changes.
    #[must_use]
    pub fn model_updates(&self) -> bool {
        self.model_updates
    }

    /// Returns whether the plug-in can read the song's content.
    #[must_use]
    pub fn content_access(&self) -> bool {
        self.content_access
    }

    /// Returns how many playback commands can be queued, or `None` if playback requests are not
    /// offered.
    #[must_use]
    pub fn playback_requests(&self) -> Option<usize> {
        self.playback_requests
    }

    /// Returns the most playback regions the controller takes.
    #[must_use]
    pub fn max_regions(&self) -> usize {
        self.max_regions
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for ServiceFacts {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(serde::Deserialize)]
        #[serde(rename = "ServiceFacts")]
        struct Wire {
            model_updates: bool,
            content_access: bool,
            playback_requests: Option<usize>,
            max_regions: usize,
        }

        let wire = Wire::deserialize(deserializer)?;
        if wire
            .playback_requests
            .is_some_and(|capacity| capacity > HostServicesBuilder::MAX_PLAYBACK_REQUESTS)
        {
            return Err(serde::de::Error::custom(
                "the playback queue is above HostServicesBuilder::MAX_PLAYBACK_REQUESTS",
            ));
        }
        if wire.max_regions > HostServicesBuilder::MAX_REGIONS {
            return Err(serde::de::Error::custom(
                "the region count is above HostServicesBuilder::MAX_REGIONS",
            ));
        }
        Ok(Self {
            model_updates: wire.model_updates,
            content_access: wire.content_access,
            playback_requests: wire.playback_requests,
            max_regions: wire.max_regions,
        })
    }
}

/// Builds [`HostServices`], which has an example.
#[derive(Clone)]
#[non_exhaustive]
pub struct HostServicesBuilder {
    model_updates: bool,
    audio: Arc<dyn AudioAccess>,
    content: Option<crate::host_content::SharedAccess>,
    playback: Option<usize>,
    playback_notify: Option<Notify>,
    max_regions: usize,
}

impl std::fmt::Debug for HostServicesBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostServicesBuilder")
            .field("model_updates", &self.model_updates)
            .field("content", &self.content.is_some())
            .field("playback", &self.playback)
            .field("max_regions", &self.max_regions)
            .finish_non_exhaustive()
    }
}

impl HostServicesBuilder {
    /// Lets the plug-in report what it changed.
    ///
    /// Read the reports with [`events`](crate::DocumentController::events) and
    /// [`take_notices`](crate::DocumentController::take_notices). Without this the plug-in is told
    /// not to send them.
    ///
    /// See [`HostServices`] for an example.
    #[must_use]
    pub fn with_model_updates(mut self) -> Self {
        self.model_updates = true;
        self
    }

    /// Lets the plug-in read the song's tempo, bars, keys and chords, and what you know of a
    /// recording.
    ///
    /// See [`ContentAccess`](crate::ContentAccess) for an example.
    #[must_use]
    pub fn with_content_access(mut self, access: impl crate::ContentAccess) -> Self {
        self.content = Some(crate::host_content::shared(access));
        self
    }

    /// Lets the plug-in ask the host to start, stop or move playback.
    ///
    /// The requests are queued until you take them with
    /// [`events`](crate::DocumentController::events) as [`Event::PlaybackRequest`](crate::Event). A
    /// request for a position or a cycle range replaces the one waiting, and is never refused.
    /// Start, stop and enabling the cycle are kept in order, at most `capacity` of them; one more
    /// is dropped and counted in [`playback_requests_lost`](crate::Counts::playback_requests_lost).
    ///
    /// # Panics
    ///
    /// Panics if `capacity` is above [`MAX_PLAYBACK_REQUESTS`](Self::MAX_PLAYBACK_REQUESTS): the
    /// queue is allocated at once, and an unreasonable size would abort the process there.
    ///
    /// # Examples
    ///
    /// See [`HostServices`] for an example.
    #[must_use]
    pub fn with_playback_requests(mut self, capacity: usize) -> Self {
        assert!(
            capacity <= Self::MAX_PLAYBACK_REQUESTS,
            "a playback queue holds at most {} requests, not {capacity}",
            Self::MAX_PLAYBACK_REQUESTS
        );
        self.playback = Some(capacity);
        self
    }

    /// Calls `notify` when a playback request has been queued, so that a sleeping application can
    /// act.
    ///
    /// It runs on the plug-in's thread that made the request, never on a marked audio thread, and
    /// must not call the controller. Without
    /// [`with_playback_requests`](Self::with_playback_requests) it is never called.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use std::sync::mpsc;
    /// use tutti_ara::HostServices;
    ///
    /// let (wake, woken) = mpsc::channel();
    /// let services = HostServices::builder(NoAudio)
    ///     .with_playback_requests(16)
    ///     .with_playback_notify(move || {
    ///         let _ = wake.send(()); // wake the thread that reads `events`
    ///     })
    ///     .build();
    /// assert!(services.playback_notify().is_some());
    /// # drop(woken);
    /// ```
    #[must_use]
    pub fn with_playback_notify(mut self, notify: impl Fn() + Send + Sync + 'static) -> Self {
        self.playback_notify = Some(Arc::new(notify));
        self
    }

    /// The most commands [`with_playback_requests`](Self::with_playback_requests) may queue.
    pub const MAX_PLAYBACK_REQUESTS: usize = 65_536;

    /// Sets how many playback regions the controller can hold at once.
    ///
    /// The default is [`DEFAULT_MAX_REGIONS`](Self::DEFAULT_MAX_REGIONS). The number is fixed
    /// because an audio thread reads each region's head and tail time without a lock (see
    /// [`HeadTailTimes`](crate::HeadTailTimes)), from a table allocated once, 16 bytes a region.
    /// [`create_playback_region`](crate::Edit::create_playback_region) returns
    /// [`Busy`](crate::ErrorKind::Busy) past it.
    ///
    /// # Panics
    ///
    /// Panics if `regions` is above [`MAX_REGIONS`](Self::MAX_REGIONS): the table is allocated at
    /// once, and an unreasonable size would abort the process there.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::HostServices;
    ///
    /// let services = HostServices::builder(NoAudio).with_max_regions(64).build();
    /// assert_eq!(services.facts().max_regions(), 64);
    /// ```
    #[must_use]
    pub fn with_max_regions(mut self, regions: usize) -> Self {
        assert!(
            regions <= Self::MAX_REGIONS,
            "a controller holds at most {} playback regions, not {regions}",
            Self::MAX_REGIONS
        );
        self.max_regions = regions;
        self
    }

    /// How many playback regions a controller holds unless
    /// [`with_max_regions`](Self::with_max_regions) says otherwise.
    pub const DEFAULT_MAX_REGIONS: usize = 4_096;

    /// The most regions [`with_max_regions`](Self::with_max_regions) accepts.
    pub const MAX_REGIONS: usize = 1 << 20;

    /// Returns the services.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use tutti_ara::HostServices;
    ///
    /// let services = HostServices::builder(NoAudio).with_model_updates().build();
    /// assert!(services.facts().model_updates());
    /// ```
    #[must_use]
    pub fn build(self) -> HostServices {
        HostServices {
            model_updates: self.model_updates,
            audio: self.audio,
            content: self.content,
            playback: self.playback,
            playback_notify: self.playback_notify,
            max_regions: self.max_regions,
        }
    }
}

pub(crate) fn ptr<T>(raw: usize) -> *mut T {
    without_provenance_mut(raw)
}

/// Runs a callback body against the controller a host ref names.
///
/// A callback on a thread inside a realtime scope is refused first, before any lookup: the registry
/// and the tables are locks, and no host callback the header allows runs on a render thread.
pub(crate) fn with_state<R>(
    raw: usize,
    kind: Kind,
    fallback: R,
    body: impl FnOnce(&ControllerState) -> R,
) -> R {
    if tutti_rt_scope::RealtimeScope::is_inside() {
        crate::counts::wrong_thread_call();
        return fallback;
    }
    match registry::lookup(raw, kind) {
        Some(state) => state.guarded(fallback, || body(&state)),
        None => {
            crate::counts::late_call();
            fallback
        }
    }
}

fn stale(state: &ControllerState) {
    state.counters.stale_refs.add(1);
}

// ---- audio access ----

unsafe extern "C" fn create_audio_reader(
    controller: sys::ARAAudioAccessControllerHostRef,
    source: sys::ARAAudioSourceHostRef,
    use_64_bit: sys::ARABool,
) -> sys::ARAAudioReaderHostRef {
    with_state(
        controller.addr(),
        Kind::ControllerAudio,
        null_mut(),
        |state| {
            if !crate::host_content::allowed(state) {
                return null_mut();
            }
            let source = Handle::decode_kind(source.addr(), Kind::AudioSource);
            let found = {
                let tables = state.tables.lock();
                source
                    .and_then(|handle| tables.sources.get(handle))
                    .and_then(|entry| {
                        Some((
                            entry.id,
                            u8::try_from(entry.meta.channel_count.count()).ok()?,
                            SampleRate::new(entry.meta.sample_rate)?,
                            entry.meta.sample_count,
                        ))
                    })
            };
            let Some((id, channels, sample_rate, frames)) = found else {
                // An unknown source, or one with more channels than a reader's ref can say (255).
                stale(state);
                return null_mut();
            };
            let is_64_bit = use_64_bit != 0;
            let format = ReaderFormat {
                channels: ChannelCount::from_count(u16::from(channels)),
                sample_rate,
                frames,
                is_64_bit,
            };
            // The app's call runs with no lock held.
            let opened = state.try_guarded(|| state.services.audio.open(id, format));
            let reader = match opened {
                Some(Ok(reader)) => reader,
                Some(Err(error)) => {
                    state.counters.read_failures.add(1);
                    state.pending.lock().push_read_failure(id, &error);
                    return null_mut();
                }
                None => return null_mut(),
            };
            let slot = ReaderSlot::new(id, channels, is_64_bit, reader);
            let handle = state.tables.lock().readers.insert(slot);
            ptr(reader_ref(handle, channels, is_64_bit))
        },
    )
}

/// Fills the channel buffers of a read with silence. The reader's ref says the channel count and
/// the sample width, so this needs no lookup and serves a stale reader or a controller that is gone
/// alike.
///
/// Returns `false` when the length cannot be a buffer's: nothing is touched.
///
/// # Safety
///
/// `buffers` is null or has one pointer per channel of the reader's source, each null or room for
/// `count` samples of the reader's width (the header's contract of `readAudioSamples`).
unsafe fn fill_silence(
    reader: &ReaderRef,
    count: sys::ARASampleCount,
    buffers: *const *mut c_void,
) -> bool {
    let element = if reader.use_64_bit { 8 } else { 4 };
    let bytes = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(element))
        .filter(|bytes| *bytes <= isize::MAX as usize);
    let Some(bytes) = bytes else {
        return false;
    };
    if !buffers.is_null() {
        for channel in 0..usize::from(reader.channels) {
            // SAFETY: one pointer per channel, per the contract above.
            let buffer = unsafe { buffers.add(channel).read() };
            if !buffer.is_null() {
                // SAFETY: room for `count` samples of the width, and the byte length is at most `isize::MAX`.
                unsafe { buffer.cast::<u8>().write_bytes(0, bytes) };
            }
        }
    }
    true
}

unsafe extern "C" fn read_audio_samples(
    controller: sys::ARAAudioAccessControllerHostRef,
    reader: sys::ARAAudioReaderHostRef,
    position: sys::ARASamplePosition,
    count: sys::ARASampleCount,
    buffers: *const *mut c_void,
) -> sys::ARABool {
    // "In case of failing in this call, the buffers must be filled with silence". The channel count a read
    // fills comes from the ref the plug-in holds, which only the lookup below can check against what the host
    // recorded: a read that finds its reader fills after that check, so a forged ref never sets how many
    // buffers are written. A read that has no reader to check (a render thread, a stale ref) fills by the ref
    // alone, as the header's contract of `readAudioSamples` allows.
    let named = decode_reader(reader.addr());
    let fill = |named: &ReaderRef| {
        // SAFETY: the contract of `readAudioSamples`, which is `fill_silence`'s.
        unsafe { fill_silence(named, count, buffers) }
    };
    // A render thread never reaches the registry or a table: this is checked before any lookup.
    if tutti_rt_scope::RealtimeScope::is_inside() {
        if let Some(named) = &named {
            fill(named);
        }
        crate::counts::realtime_read();
        return sys::kARAFalse;
    }
    let mismatched = std::cell::Cell::new(false);
    let answer = with_state(
        controller.addr(),
        Kind::ControllerAudio,
        sys::kARAFalse,
        |state| {
            let Some(named) = named else {
                stale(state);
                state.counters.read_failures.add(1);
                return sys::kARAFalse;
            };
            let slot = state.tables.lock().readers.get(named.handle).cloned();
            let Some(slot) = slot else {
                stale(state);
                state.counters.read_failures.add(1);
                return sys::kARAFalse;
            };
            if slot.channels != named.channels || slot.is_64_bit != named.use_64_bit {
                // The ref says another shape than the reader has: the plug-in's buffers are not known, so
                // none is touched.
                mismatched.set(true);
                stale(state);
                state.counters.read_failures.add(1);
                return sys::kARAFalse;
            }
            let filled = fill(&named);
            let frames = usize::try_from(count).unwrap_or(0);
            if !filled {
                state.counters.bad_read_lengths.add(1);
                state.counters.read_failures.add(1);
                return sys::kARAFalse;
            }
            // SAFETY: the contract of `readAudioSamples`, with the length `fill_silence` accepted.
            let staged = unsafe {
                Staged::new(
                    buffers,
                    usize::from(named.channels),
                    frames,
                    named.use_64_bit,
                )
            };
            let mut view = staged.buffers(frames, named.use_64_bit);
            match slot.read(state, FrameOffset::new(position), &mut view) {
                Read::Done => {
                    // SAFETY: as above.
                    unsafe { staged.write_back(buffers, frames, named.use_64_bit) };
                    sys::kARATrue
                }
                Read::Busy => {
                    state.counters.concurrent_reads.add(1);
                    state.counters.read_failures.add(1);
                    sys::kARAFalse
                }
                Read::Broken => {
                    state.counters.read_failures.add(1);
                    sys::kARAFalse
                }
                Read::Failed(error) => {
                    state.counters.read_failures.add(1);
                    state.pending.lock().push_read_failure(slot.source, &error);
                    sys::kARAFalse
                }
            }
        },
    );
    if answer != sys::kARATrue
        && !mismatched.get()
        && let Some(named) = named
    {
        // A failed read leaves silence, whatever the app wrote before it failed (and a reader that was not
        // found, or a controller that is gone, is filled by the ref alone).
        fill(&named);
    }
    answer
}

unsafe extern "C" fn destroy_audio_reader(
    controller: sys::ARAAudioAccessControllerHostRef,
    reader: sys::ARAAudioReaderHostRef,
) {
    with_state(controller.addr(), Kind::ControllerAudio, (), |state| {
        let removed = decode_reader(reader.addr())
            .and_then(|named| state.tables.lock().readers.remove(named.handle));
        if removed.is_none() {
            stale(state);
        }
        // The app's reader is dropped here, with no lock held.
        drop(removed);
    });
}

static AUDIO_ACCESS: sys::ARAAudioAccessControllerInterface =
    sys::ARAAudioAccessControllerInterface {
        structSize: sys::implemented_size::<sys::ARAAudioAccessControllerInterface>(
            "destroyAudioReader",
        ),
        createAudioReaderForSource: Some(create_audio_reader),
        readAudioSamples: Some(read_audio_samples),
        destroyAudioReader: Some(destroy_audio_reader),
    };

// ---- model updates ----

/// Notes that a notification arrived, and where: outside `notifyModelUpdates` it is counted, and
/// recorded all the same.
fn note_update(state: &ControllerState) {
    if !state.in_notify.load(std::sync::atomic::Ordering::Acquire) {
        state.counters.model_updates_outside.add(1);
    }
}

fn span_from(range: *const sys::ARAContentTimeRange) -> Option<(f64, f64)> {
    if range.is_null() {
        return None;
    }
    // SAFETY: the plug-in passes a pointer to an `ARAContentTimeRange` valid for the call, or null.
    let range = unsafe { range.read_unaligned() };
    span_of(range.start, range.duration)
}

unsafe extern "C" fn analysis_progress(
    controller: sys::ARAModelUpdateControllerHostRef,
    source: sys::ARAAudioSourceHostRef,
    reported: sys::ARAAnalysisProgressState,
    value: f32,
) {
    with_state(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |state| {
            note_update(state);
            let id = Handle::decode_kind(source.addr(), Kind::AudioSource)
                .and_then(|handle| state.tables.lock().sources.get(handle).map(|e| e.id));
            let Some(id) = id else {
                stale(state);
                return;
            };
            let (Some(analysis), Some(progress)) = (
                AnalysisState::from_raw(reported),
                Normalized::new(f64::from(value)),
            ) else {
                state.counters.bad_arguments.add(1);
                return;
            };
            state.pending.lock().set_analysis(AnalysisNotice {
                source: id,
                state: analysis,
                progress,
            });
        },
    );
}

unsafe extern "C" fn source_content_changed(
    controller: sys::ARAModelUpdateControllerHostRef,
    source: sys::ARAAudioSourceHostRef,
    range: *const sys::ARAContentTimeRange,
    flags: sys::ARAContentUpdateFlags,
) {
    with_state(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |state| {
            note_update(state);
            let id = Handle::decode_kind(source.addr(), Kind::AudioSource)
                .and_then(|handle| state.tables.lock().sources.get(handle).map(|e| e.id));
            match id {
                Some(id) => state.pending.lock().mark(
                    Target::Source(id),
                    span_from(range),
                    ContentUpdateFlags::from_bits_truncate(flags),
                ),
                None => stale(state),
            }
        },
    );
}

unsafe extern "C" fn modification_content_changed(
    controller: sys::ARAModelUpdateControllerHostRef,
    modification: sys::ARAAudioModificationHostRef,
    range: *const sys::ARAContentTimeRange,
    flags: sys::ARAContentUpdateFlags,
) {
    with_state(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |state| {
            note_update(state);
            let id = Handle::decode_kind(modification.addr(), Kind::AudioModification)
                .and_then(|handle| state.tables.lock().modifications.get(handle).map(|e| e.id));
            match id {
                Some(id) => state.pending.lock().mark(
                    Target::Modification(id),
                    span_from(range),
                    ContentUpdateFlags::from_bits_truncate(flags),
                ),
                None => stale(state),
            }
        },
    );
}

unsafe extern "C" fn region_content_changed(
    controller: sys::ARAModelUpdateControllerHostRef,
    region: sys::ARAPlaybackRegionHostRef,
    range: *const sys::ARAContentTimeRange,
    flags: sys::ARAContentUpdateFlags,
) {
    with_state(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |state| {
            note_update(state);
            let id = Handle::decode_kind(region.addr(), Kind::PlaybackRegion)
                .and_then(|handle| state.tables.lock().regions.get(handle).map(|e| e.id));
            match id {
                Some(id) => state.pending.lock().mark(
                    Target::Region(id),
                    span_from(range),
                    ContentUpdateFlags::from_bits_truncate(flags),
                ),
                None => stale(state),
            }
        },
    );
}

unsafe extern "C" fn document_data_changed(controller: sys::ARAModelUpdateControllerHostRef) {
    with_state(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |state| {
            note_update(state);
            state.pending.lock().mark_document_data();
        },
    );
}

/// The 2.0 Final table ends at `notifyPlaybackRegionContentChanged`, the 2.3 table adds
/// `notifyDocumentDataChanged`: the same functions, the `structSize` of the generation.
const fn model_update_table(last_field: &str) -> sys::ARAModelUpdateControllerInterface {
    sys::ARAModelUpdateControllerInterface {
        structSize: sys::implemented_size::<sys::ARAModelUpdateControllerInterface>(last_field),
        notifyAudioSourceAnalysisProgress: Some(analysis_progress),
        notifyAudioSourceContentChanged: Some(source_content_changed),
        notifyAudioModificationContentChanged: Some(modification_content_changed),
        notifyPlaybackRegionContentChanged: Some(region_content_changed),
        notifyDocumentDataChanged: Some(document_data_changed),
    }
}

static MODEL_UPDATE_2_0: sys::ARAModelUpdateControllerInterface =
    model_update_table("notifyPlaybackRegionContentChanged");
static MODEL_UPDATE_2_3: sys::ARAModelUpdateControllerInterface =
    model_update_table("notifyDocumentDataChanged");

/// The host instance for a controller whose registry slot is `key`: what the plug-in is given, and
/// keeps a pointer to until the controller is destroyed. The optional interfaces that are absent
/// are null, with a null host ref.
pub(crate) fn host_instance(
    key: Handle,
    services: &HostServices,
    generation: Generation,
) -> Box<sys::ARADocumentControllerHostInstance> {
    let model_update = match generation {
        Generation::V2_0Final => &raw const MODEL_UPDATE_2_0,
        Generation::V2_3Final => &raw const MODEL_UPDATE_2_3,
    };
    let (update_ref, update_table) = if services.model_updates {
        (ptr(key.encode(Kind::ControllerModelUpdate)), model_update)
    } else {
        (null_mut(), null())
    };
    let (content_ref, content_table) = if services.content.is_some() {
        (
            ptr(key.encode(Kind::ControllerContent)),
            &raw const crate::host_content::CONTENT_ACCESS,
        )
    } else {
        (null_mut(), null())
    };
    let (playback_ref, playback_table) = if services.playback.is_some() {
        (
            ptr(key.encode(Kind::ControllerPlayback)),
            &raw const crate::playback::PLAYBACK,
        )
    } else {
        (null_mut(), null())
    };
    Box::new(sys::ARADocumentControllerHostInstance {
        structSize: sys::implemented_size::<sys::ARADocumentControllerHostInstance>(
            "playbackControllerInterface",
        ),
        audioAccessControllerHostRef: ptr(key.encode(Kind::ControllerAudio)),
        audioAccessControllerInterface: &raw const AUDIO_ACCESS,
        archivingControllerHostRef: ptr(key.encode(Kind::ControllerArchiving)),
        archivingControllerInterface: &raw const crate::archive::ARCHIVING,
        contentAccessControllerHostRef: content_ref,
        contentAccessControllerInterface: content_table,
        modelUpdateControllerHostRef: update_ref,
        modelUpdateControllerInterface: update_table,
        playbackControllerHostRef: playback_ref,
        playbackControllerInterface: playback_table,
    })
}
