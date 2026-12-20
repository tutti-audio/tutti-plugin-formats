//! The interfaces the plug-in calls back (`ARADocumentControllerHostInstance`) and the services the app
//! chooses.
//!
//! The C tables are `static`: every host function takes a controller host ref and no context pointer, so it
//! finds its controller in the registry. A callback runs under the controller's panic
//! guard; a ref that names nothing answers the C fallback and is counted.
//!
//! # What is wired
//!
//! | Interface | This piece |
//! |---|---|
//! | model updates | complete: notifications become [`Event`](crate::Event)s and [`Notices`](crate::Notices), offered with [`HostServicesBuilder::with_model_updates`] |
//! | audio access | complete: the app's [`AudioAccess`] opens a reader per plug-in reader; reads run concurrently on the plug-in's threads, a read on a realtime thread answers silence before any lookup |
//! | archiving | complete: the app's stream is lent to the callbacks for the length of a [`store`](crate::DocumentController::store) or [`restore`](crate::Edit::restore); progress is a level in [`Notices`](crate::Notices) |
//! | content access | complete, optional: [`HostServicesBuilder::with_content_access`]; events are checked before the plug-in sees them |
//! | playback controller | complete, optional: [`HostServicesBuilder::with_playback_requests`]; a render thread's request is counted and dropped before any lookup |
//!
//! An absent optional interface tells the plug-in the host does not provide it; the audio access has no
//! default, because the app alone has the samples.
//!
//! # Realtime threads
//!
//! The header forbids these callbacks on a render thread, and the binding refuses one before any lookup, but
//! it can tell a render thread only by a mark: a thread inside a
//! [`RealtimeScope`](tutti_rt_scope::RealtimeScope). `tutti-clap` and `tutti-vst3` enter one around every
//! audio-thread call they make into a plug-in; **a thread the app runs a plug-in's processing on outside the
//! bindings must enter a `RealtimeScope` itself**. A callback from an unmarked render thread takes the registry's and the tables' locks (the header allows
//! these calls to block, but the plug-in broke the rule and nothing can detect it), and
//! [`rt_reads`](crate::Counts::rt_reads), [`rt_requests`](crate::Counts::rt_requests) and
//! [`misthreaded`](crate::Counts::misthreaded) count marked threads only.

use std::ffi::c_void;
use std::ptr::{null, null_mut, without_provenance_mut};
use std::sync::Arc;

use tutti_ara_sys as sys;
use tutti_units::{FrameOffset, Normalized, SampleRate};

use crate::audio::{AudioAccess, Read, ReaderFormat, ReaderSlot, Staged};
use crate::events::{AnalysisNotice, Target, span_of};
use crate::record::Record;
use crate::registry;
use crate::table::{Handle, Kind, ReaderRef, decode_reader, reader_ref};
use crate::value::{AnalysisState, ContentUpdateFlags, Generation};

/// What the app offers the plug-in to call back. Built with [`HostServices::builder`].
#[derive(Clone)]
#[non_exhaustive]
pub struct HostServices {
    pub(crate) model_updates: bool,
    pub(crate) audio: Arc<dyn AudioAccess>,
    pub(crate) content: Option<crate::host_content::SharedAccess>,
    /// The capacity of the queue of playback requests, when they are offered.
    pub(crate) playback: Option<usize>,
    /// How many playback regions the controller can hold (the cells of the head and tail time).
    pub(crate) max_regions: usize,
}

impl HostServices {
    /// A builder: the audio access is the one thing every host gives, the rest is optional.
    #[must_use]
    pub fn builder(audio: impl AudioAccess) -> HostServicesBuilder {
        HostServicesBuilder {
            model_updates: false,
            audio: Arc::new(audio),
            content: None,
            playback: None,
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

/// Builds [`HostServices`].
#[derive(Clone)]
#[non_exhaustive]
pub struct HostServicesBuilder {
    model_updates: bool,
    audio: Arc<dyn AudioAccess>,
    content: Option<crate::host_content::SharedAccess>,
    playback: Option<usize>,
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
    /// Offers the model-update interface: the plug-in tells the host what changed, drained by
    /// [`events`](crate::DocumentController::events) and [`take_notices`](crate::DocumentController::take_notices).
    /// Without it the plug-in sees a null interface, and is not told to send them.
    #[must_use]
    pub fn with_model_updates(mut self) -> Self {
        self.model_updates = true;
        self
    }

    /// Offers the content access: the song's timeline and what the host knows of an audio source, read by
    /// the plug-in (see [`ContentAccess`](crate::ContentAccess)). Without it the plug-in sees a null
    /// interface.
    #[must_use]
    pub fn with_content_access(mut self, access: impl crate::ContentAccess) -> Self {
        self.content = Some(crate::host_content::shared(access));
        self
    }

    /// Offers the playback controller: the plug-in's requests to start, stop or move playback are queued
    /// until the app takes them with [`events`](crate::DocumentController::events) as
    /// [`Event::PlaybackRequest`](crate::Event).
    ///
    /// A request to move the position and a request to set the cycle are levels: the queue holds the latest
    /// of each, replaced in place, and never refuses them. The other requests are commands and stay in order;
    /// `capacity` is the most of them held, and one that finds the queue full is dropped and counted in
    /// [`playback_requests_lost`](crate::Counts::playback_requests_lost). Without it the plug-in sees a null
    /// interface.
    ///
    /// # Panics
    ///
    /// If `capacity` is above [`MAX_PLAYBACK_REQUESTS`](Self::MAX_PLAYBACK_REQUESTS): the queue is allocated
    /// once, up front, and an unreasonable capacity would abort the process there.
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

    /// The most commands [`with_playback_requests`](Self::with_playback_requests) may hold.
    pub const MAX_PLAYBACK_REQUESTS: usize = 65_536;

    /// How many playback regions the controller can hold at once: the head and tail time of each is read from
    /// a render thread without a lock (see [`HeadTailTimes`](crate::HeadTailTimes)), from a table allocated
    /// once, here, at [`DEFAULT_MAX_REGIONS`](Self::DEFAULT_MAX_REGIONS) unless this says otherwise (16 bytes a
    /// region). [`create_playback_region`](crate::Edit::create_playback_region) answers
    /// [`Busy`](crate::ErrorKind::Busy) past it, before the plug-in is reached.
    ///
    /// # Panics
    ///
    /// If `regions` is above [`MAX_REGIONS`](Self::MAX_REGIONS): the table is allocated at once and an
    /// unreasonable size would abort the process there.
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

    /// The number of playback regions a controller holds unless [`with_max_regions`](Self::with_max_regions)
    /// says otherwise.
    pub const DEFAULT_MAX_REGIONS: usize = 4_096;

    /// The most regions [`with_max_regions`](Self::with_max_regions) may name.
    pub const MAX_REGIONS: usize = 1 << 20;

    /// The services.
    #[must_use]
    pub fn build(self) -> HostServices {
        HostServices {
            model_updates: self.model_updates,
            audio: self.audio,
            content: self.content,
            playback: self.playback,
            max_regions: self.max_regions,
        }
    }
}

pub(crate) fn ptr<T>(raw: usize) -> *mut T {
    without_provenance_mut(raw)
}

/// Runs a callback body against the controller a host ref names.
///
/// A callback on a thread inside a realtime scope is refused first, before any lookup: the registry and the
/// tables are locks, and no host callback the header allows runs on a render thread.
pub(crate) fn with_record<R>(
    raw: usize,
    kind: Kind,
    fallback: R,
    body: impl FnOnce(&Record) -> R,
) -> R {
    if tutti_rt_scope::RealtimeScope::is_inside() {
        crate::counts::misthreaded();
        return fallback;
    }
    match registry::lookup(raw, kind) {
        Some(record) => record.guarded(fallback, || body(&record)),
        None => {
            crate::counts::late_call();
            fallback
        }
    }
}

fn stale(record: &Record) {
    record.counters.stale_refs.add(1);
}

// ---- audio access ----

unsafe extern "C" fn create_audio_reader(
    controller: sys::ARAAudioAccessControllerHostRef,
    source: sys::ARAAudioSourceHostRef,
    use_64_bit: sys::ARABool,
) -> sys::ARAAudioReaderHostRef {
    with_record(
        controller.addr(),
        Kind::ControllerAudio,
        null_mut(),
        |record| {
            // The header: only from the calls of the model thread (the checks of the content callbacks).
            if !crate::host_content::allowed(record) {
                return null_mut();
            }
            let source = Handle::decode_kind(source.addr(), Kind::AudioSource);
            let found = {
                let tables = record.tables.lock();
                source
                    .and_then(|handle| tables.sources.get(handle))
                    .and_then(|entry| {
                        Some((
                            entry.id,
                            u8::try_from(entry.meta.channel_count).ok()?,
                            SampleRate::new(entry.meta.sample_rate)?,
                            entry.meta.sample_count,
                        ))
                    })
            };
            let Some((id, channels, sample_rate, frames)) = found else {
                // An unknown source, or one with more channels than a reader's ref can say (255).
                stale(record);
                return null_mut();
            };
            let is_64_bit = use_64_bit != 0;
            let format = ReaderFormat {
                channels: u32::from(channels),
                sample_rate,
                frames,
                is_64_bit,
            };
            // The app's call runs with no lock held.
            let opened = record.try_guarded(|| record.services.audio.open(id, format));
            let reader = match opened {
                Some(Ok(reader)) => reader,
                Some(Err(error)) => {
                    record.counters.read_failures.add(1);
                    record.pending.lock().push_read_failure(id, &error);
                    return null_mut();
                }
                None => return null_mut(),
            };
            let slot = ReaderSlot::new(id, channels, is_64_bit, reader);
            let handle = record.tables.lock().readers.insert(slot);
            ptr(reader_ref(handle, channels, is_64_bit))
        },
    )
}

/// Fills the channel buffers of a read with silence. The reader's ref says the channel count and the sample
/// width, so this needs no lookup and serves a stale reader or a controller that is gone alike.
///
/// Returns `false` when the length cannot be a buffer's: nothing is touched.
///
/// # Safety
///
/// `buffers` is null or has one pointer per channel of the reader's source, each null or room for `count`
/// samples of the reader's width (the header's contract of `readAudioSamples`).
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
        crate::counts::rt_read();
        return sys::kARAFalse;
    }
    let mismatched = std::cell::Cell::new(false);
    let answer = with_record(
        controller.addr(),
        Kind::ControllerAudio,
        sys::kARAFalse,
        |record| {
            let Some(named) = named else {
                stale(record);
                record.counters.read_failures.add(1);
                return sys::kARAFalse;
            };
            let slot = record.tables.lock().readers.get(named.handle).cloned();
            let Some(slot) = slot else {
                stale(record);
                record.counters.read_failures.add(1);
                return sys::kARAFalse;
            };
            if slot.channels != named.channels || slot.is_64_bit != named.use_64_bit {
                // The ref says another shape than the reader has: the plug-in's buffers are not known, so
                // none is touched.
                mismatched.set(true);
                stale(record);
                record.counters.read_failures.add(1);
                return sys::kARAFalse;
            }
            let filled = fill(&named);
            let frames = usize::try_from(count).unwrap_or(0);
            if !filled {
                record.counters.bad_read_lengths.add(1);
                record.counters.read_failures.add(1);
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
            match slot.read(record, FrameOffset::new(position), &mut view) {
                Read::Done => {
                    // SAFETY: as above.
                    unsafe { staged.write_back(buffers, frames, named.use_64_bit) };
                    sys::kARATrue
                }
                Read::Busy => {
                    record.counters.concurrent_reads.add(1);
                    record.counters.read_failures.add(1);
                    sys::kARAFalse
                }
                Read::Broken => {
                    record.counters.read_failures.add(1);
                    sys::kARAFalse
                }
                Read::Failed(error) => {
                    record.counters.read_failures.add(1);
                    record.pending.lock().push_read_failure(slot.source, &error);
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
    with_record(controller.addr(), Kind::ControllerAudio, (), |record| {
        let removed = decode_reader(reader.addr())
            .and_then(|named| record.tables.lock().readers.remove(named.handle));
        if removed.is_none() {
            stale(record);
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

/// Notes that a notification arrived, and where: outside `notifyModelUpdates` it is counted, and recorded
/// all the same.
fn note_update(record: &Record) {
    if !record.in_notify.load(std::sync::atomic::Ordering::Acquire) {
        record.counters.model_updates_outside.add(1);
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
    state: sys::ARAAnalysisProgressState,
    value: f32,
) {
    with_record(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |record| {
            note_update(record);
            let id = Handle::decode_kind(source.addr(), Kind::AudioSource)
                .and_then(|handle| record.tables.lock().sources.get(handle).map(|e| e.id));
            let Some(id) = id else {
                stale(record);
                return;
            };
            let (Some(state), Some(progress)) = (
                AnalysisState::from_raw(state),
                Normalized::new(f64::from(value)),
            ) else {
                record.counters.bad_arguments.add(1);
                return;
            };
            record.pending.lock().set_analysis(AnalysisNotice {
                source: id,
                state,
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
    with_record(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |record| {
            note_update(record);
            let id = Handle::decode_kind(source.addr(), Kind::AudioSource)
                .and_then(|handle| record.tables.lock().sources.get(handle).map(|e| e.id));
            match id {
                Some(id) => record.pending.lock().mark(
                    Target::Source(id),
                    span_from(range),
                    ContentUpdateFlags::from_bits_truncate(flags),
                ),
                None => stale(record),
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
    with_record(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |record| {
            note_update(record);
            let id = Handle::decode_kind(modification.addr(), Kind::AudioModification)
                .and_then(|handle| record.tables.lock().modifications.get(handle).map(|e| e.id));
            match id {
                Some(id) => record.pending.lock().mark(
                    Target::Modification(id),
                    span_from(range),
                    ContentUpdateFlags::from_bits_truncate(flags),
                ),
                None => stale(record),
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
    with_record(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |record| {
            note_update(record);
            let id = Handle::decode_kind(region.addr(), Kind::PlaybackRegion)
                .and_then(|handle| record.tables.lock().regions.get(handle).map(|e| e.id));
            match id {
                Some(id) => record.pending.lock().mark(
                    Target::Region(id),
                    span_from(range),
                    ContentUpdateFlags::from_bits_truncate(flags),
                ),
                None => stale(record),
            }
        },
    );
}

unsafe extern "C" fn document_data_changed(controller: sys::ARAModelUpdateControllerHostRef) {
    with_record(
        controller.addr(),
        Kind::ControllerModelUpdate,
        (),
        |record| {
            note_update(record);
            record.pending.lock().mark_document_data();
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

/// The host instance for a controller whose registry slot is `key`: what the plug-in is given, and keeps a
/// pointer to until the controller is destroyed. The optional interfaces that are absent are null, with a
/// null host ref.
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
