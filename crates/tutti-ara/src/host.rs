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
//! | audio access | **default**: every source has a reader, and every read answers `kARAFalse` with silence (the header's "critical, nonrecoverable I/O error": "the buffers must be filled with silence"); counted in `read_failures` |
//! | archiving | **default**: the archive is empty and unreadable, a write answers `kARAFalse`, progress is recorded as a level, the archive id is `""`; none of it is reachable until a `store` or `restore` is made |
//! | content access | **absent**: a null interface, which the header allows ("plug-in must check") |
//! | playback controller | **absent**: a null interface; the host "may ignore" the requests |
//!
//! The defaults answer what the header allows without giving the plug-in a false picture: an unreadable
//! source reads as an I/O error (not as silence that claims to be audio), and an absent optional interface
//! tells the plug-in the host does not provide it.

use std::ffi::c_void;
use std::ptr::{null, null_mut, without_provenance_mut};

use tutti_ara_sys as sys;

use crate::events::{AnalysisNotice, Target, span_of};
use crate::record::{ReaderMeta, Record};
use crate::registry;
use crate::table::{Handle, Kind};
use crate::value::{AnalysisState, ContentUpdateFlags, Generation, Progress};

/// What the app offers the plug-in to call back. Built with [`HostServices::builder`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct HostServices {
    pub(crate) model_updates: bool,
}

impl HostServices {
    /// A builder with nothing optional offered.
    #[must_use]
    pub fn builder() -> HostServicesBuilder {
        HostServicesBuilder::default()
    }
}

/// Builds [`HostServices`].
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct HostServicesBuilder {
    model_updates: bool,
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

    /// The services.
    #[must_use]
    pub fn build(self) -> HostServices {
        HostServices {
            model_updates: self.model_updates,
        }
    }
}

fn ptr<T>(raw: usize) -> *mut T {
    without_provenance_mut(raw)
}

/// Runs a callback body against the controller a host ref names.
fn with_record<R>(raw: usize, kind: Kind, fallback: R, body: impl FnOnce(&Record) -> R) -> R {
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

// ---- audio access (default) ----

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
            let source = Handle::decode_kind(source.addr(), Kind::AudioSource);
            let mut tables = record.tables.lock();
            let channels = source
                .and_then(|handle| tables.sources.get(handle))
                .map(|entry| entry.meta.channel_count);
            let Some(channels) = channels else {
                stale(record);
                return null_mut();
            };
            let reader = tables.readers.insert(ReaderMeta {
                channels,
                use_64_bit: use_64_bit != 0,
            });
            ptr(reader.encode(Kind::AudioReader))
        },
    )
}

unsafe extern "C" fn read_audio_samples(
    controller: sys::ARAAudioAccessControllerHostRef,
    reader: sys::ARAAudioReaderHostRef,
    _position: sys::ARASamplePosition,
    count: sys::ARASampleCount,
    buffers: *const *mut c_void,
) -> sys::ARABool {
    with_record(
        controller.addr(),
        Kind::ControllerAudio,
        sys::kARAFalse,
        |record| {
            let found = Handle::decode_kind(reader.addr(), Kind::AudioReader).and_then(|handle| {
                record
                    .tables
                    .lock()
                    .readers
                    .get(handle)
                    .map(|r| (r.channels, r.use_64_bit))
            });
            // A stale reader: the channel count is not known, so no buffer is touched.
            let Some((channels, use_64_bit)) = found else {
                stale(record);
                return sys::kARAFalse;
            };
            record.counters.read_failures.add(1);
            let element = if use_64_bit { 8 } else { 4 };
            let bytes = usize::try_from(count)
                .ok()
                .and_then(|count| count.checked_mul(element))
                .filter(|bytes| *bytes <= isize::MAX as usize);
            let Some(bytes) = bytes else {
                record.counters.bad_arguments.add(1);
                return sys::kARAFalse;
            };
            if !buffers.is_null() {
                for channel in 0..channels as usize {
                    // SAFETY: the header says `buffers` has one pointer per channel of the source, and the
                    // reader's channel count is the source's, which cannot change while access is enabled.
                    let buffer = unsafe { buffers.add(channel).read() };
                    if !buffer.is_null() {
                        // SAFETY: the plug-in gives each channel room for `samplesPerChannel` samples of the
                        // format it asked for; the byte length was checked against `isize::MAX`.
                        unsafe { buffer.cast::<u8>().write_bytes(0, bytes) };
                    }
                }
            }
            sys::kARAFalse
        },
    )
}

unsafe extern "C" fn destroy_audio_reader(
    controller: sys::ARAAudioAccessControllerHostRef,
    reader: sys::ARAAudioReaderHostRef,
) {
    with_record(controller.addr(), Kind::ControllerAudio, (), |record| {
        let removed = Handle::decode_kind(reader.addr(), Kind::AudioReader)
            .and_then(|handle| record.tables.lock().readers.remove(handle));
        if removed.is_none() {
            stale(record);
        }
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

// ---- archiving (default) ----

unsafe extern "C" fn archive_size(
    _controller: sys::ARAArchivingControllerHostRef,
    _reader: sys::ARAArchiveReaderHostRef,
) -> sys::ARASize {
    0
}

unsafe extern "C" fn read_archive_bytes(
    _controller: sys::ARAArchivingControllerHostRef,
    _reader: sys::ARAArchiveReaderHostRef,
    _position: sys::ARASize,
    _length: sys::ARASize,
    _buffer: *mut sys::ARAByte,
) -> sys::ARABool {
    sys::kARAFalse
}

unsafe extern "C" fn write_archive_bytes(
    _controller: sys::ARAArchivingControllerHostRef,
    _writer: sys::ARAArchiveWriterHostRef,
    _position: sys::ARASize,
    _length: sys::ARASize,
    _buffer: *const sys::ARAByte,
) -> sys::ARABool {
    sys::kARAFalse
}

fn progress_of(value: f32) -> Option<Progress> {
    Progress::new(value)
}

unsafe extern "C" fn archiving_progress(
    controller: sys::ARAArchivingControllerHostRef,
    value: f32,
) {
    with_record(
        controller.addr(),
        Kind::ControllerArchiving,
        (),
        |record| match progress_of(value) {
            Some(progress) => record.pending.lock().set_archiving(progress),
            None => record.counters.bad_arguments.add(1),
        },
    );
}

unsafe extern "C" fn unarchiving_progress(
    controller: sys::ARAArchivingControllerHostRef,
    value: f32,
) {
    with_record(
        controller.addr(),
        Kind::ControllerArchiving,
        (),
        |record| match progress_of(value) {
            Some(progress) => record.pending.lock().set_unarchiving(progress),
            None => record.counters.bad_arguments.add(1),
        },
    );
}

unsafe extern "C" fn document_archive_id(
    _controller: sys::ARAArchivingControllerHostRef,
    _reader: sys::ARAArchiveReaderHostRef,
) -> sys::ARAPersistentID {
    const EMPTY: &std::ffi::CStr = c"";
    EMPTY.as_ptr()
}

static ARCHIVING: sys::ARAArchivingControllerInterface = sys::ARAArchivingControllerInterface {
    structSize: sys::implemented_size::<sys::ARAArchivingControllerInterface>(
        "getDocumentArchiveID",
    ),
    getArchiveSize: Some(archive_size),
    readBytesFromArchive: Some(read_archive_bytes),
    writeBytesToArchive: Some(write_archive_bytes),
    notifyDocumentArchivingProgress: Some(archiving_progress),
    notifyDocumentUnarchivingProgress: Some(unarchiving_progress),
    getDocumentArchiveID: Some(document_archive_id),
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
            let (Some(state), Some(progress)) =
                (AnalysisState::from_raw(state), progress_of(value))
            else {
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
    Box::new(sys::ARADocumentControllerHostInstance {
        structSize: sys::implemented_size::<sys::ARADocumentControllerHostInstance>(
            "playbackControllerInterface",
        ),
        audioAccessControllerHostRef: ptr(key.encode(Kind::ControllerAudio)),
        audioAccessControllerInterface: &raw const AUDIO_ACCESS,
        archivingControllerHostRef: ptr(key.encode(Kind::ControllerArchiving)),
        archivingControllerInterface: &raw const ARCHIVING,
        contentAccessControllerHostRef: null_mut(),
        contentAccessControllerInterface: null(),
        modelUpdateControllerHostRef: update_ref,
        modelUpdateControllerInterface: update_table,
        playbackControllerHostRef: null_mut(),
        playbackControllerInterface: null(),
    })
}
