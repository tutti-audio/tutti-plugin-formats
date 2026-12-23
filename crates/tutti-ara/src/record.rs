//! The controller record: everything the plug-in's callbacks and the app's handle share.
//!
//! One `Record` per document controller, held by an `Arc` that the handle, every bound value and the
//! registry's callbacks clone. It outlives the handle (a late plug-in call finds it) until the last of them
//! is gone. No lock in it is held across a plug-in call: a callback the plug-in makes from inside a call takes
//! the same locks, and `tutti_rt_lock::Mutex` is not re-entrant.

use crate::HostServices;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadId;
use tutti_rt_panic::PanicCounter;

use crate::archive::{Operation as ArchiveOperation, RestoreCycle};
use crate::counts::Counters;
use crate::error::{Error, ErrorKind};
use crate::events::EventQueue;
use crate::factory::{Companion, Factory, Initialized};
use crate::head_tail::HeadTailShared;
use crate::slot::Guarded;
use crate::table::{Handle, ObjectTable, Slab};
use crate::value::{
    AudioModificationId, AudioSourceId, Generation, MusicalContextId, PersistentIdBuf,
    PlaybackRegionId, RegionSequenceId, TransformationFlags,
};

/// A plug-in's ref as the pointer-sized value the tables keep.
pub(crate) fn to_raw<T>(pointer: *mut T) -> usize {
    pointer.expose_provenance()
}

/// The plug-in's ref a table kept: the pointer the plug-in gave, handed back to it.
pub(crate) fn from_raw<T>(raw: usize) -> *mut T {
    std::ptr::with_exposed_provenance_mut(raw)
}

/// The pointer of an array handed to the plug-in with its count: NULL for an empty one, as the header asks
/// ("count 0 ... pointer NULL"), never the dangling pointer an empty `Vec` has.
pub(crate) fn array_ptr<T>(items: &[T]) -> *const T {
    if items.is_empty() {
        std::ptr::null()
    } else {
        items.as_ptr()
    }
}

/// Reads a versioned struct a plug-in owns: the bytes its `structSize` covers, and a zero for every field
/// that is not wholly inside them. Reading `size_of::<T>()` bytes would read past a smaller struct, and a
/// field cut in half is not a pointer.
///
/// # Safety
///
/// `source` points to a `T` whose first `struct_size` bytes are readable.
pub(crate) unsafe fn read_versioned<T: sys::Versioned>(source: *const T, struct_size: usize) -> T {
    // SAFETY: an all-zero bit pattern is the `Default` of every generated struct: integers, null pointers
    // and `None` function pointers.
    let mut copy: T = unsafe { std::mem::zeroed() };
    let bytes = struct_size.min(size_of::<T>());
    // SAFETY: the caller guarantees `struct_size` readable bytes at `source`, and `copy` has `size_of::<T>()`
    // writable bytes; the two do not overlap.
    unsafe {
        std::ptr::copy_nonoverlapping(
            source.cast::<u8>(),
            std::ptr::from_mut(&mut copy).cast::<u8>(),
            bytes,
        );
    }
    for field in T::FIELDS {
        if field.end() > bytes {
            // SAFETY: the field lies inside `copy`, and zero is a valid value of every field type.
            unsafe {
                std::ptr::write_bytes(
                    std::ptr::from_mut(&mut copy).cast::<u8>().add(field.offset),
                    0,
                    field.size,
                );
            }
        }
    }
    copy
}

/// Where an audio source's samples may be read (§ samples access): the plug-in creates its readers inside
/// `enableAudioSourceSamplesAccess(true)`, which is why `Enabled` is set before the call, and `Disabling`
/// lasts until the plug-in's disable call has returned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Access {
    Disabled,
    Enabled,
    Disabling,
}

pub(crate) struct ContextMeta {
    /// Region sequences in this context.
    pub(crate) sequences: u32,
}

pub(crate) struct SequenceMeta {
    pub(crate) context: MusicalContextId,
    /// Playback regions on this sequence.
    pub(crate) regions: u32,
    /// Renderer memberships that name this sequence.
    pub(crate) members: u32,
}

pub(crate) struct SourceMeta {
    pub(crate) persistent_id: PersistentIdBuf,
    pub(crate) sample_count: tutti_units::Samples,
    pub(crate) sample_rate: f64,
    pub(crate) channel_count: u32,
    pub(crate) access: Access,
    pub(crate) deactivated: bool,
    /// Audio modifications of this source.
    pub(crate) modifications: u32,
    /// Those that are not deactivated.
    pub(crate) active_modifications: u32,
}

pub(crate) struct ModificationMeta {
    pub(crate) source: AudioSourceId,
    pub(crate) persistent_id: PersistentIdBuf,
    pub(crate) deactivated: bool,
    /// Playback regions of this modification.
    pub(crate) regions: u32,
}

pub(crate) struct RegionMeta {
    pub(crate) modification: AudioModificationId,
    pub(crate) sequence: RegionSequenceId,
    /// Renderer memberships that name this region.
    pub(crate) members: u32,
}

/// Everything the binding tracks of the model.
///
/// `pub` only because the sealed `ContentTarget` trait names it in a signature; the module is private, so
/// nothing outside the crate can reach it.
pub struct Tables {
    pub(crate) contexts: ObjectTable<MusicalContextId, ContextMeta>,
    pub(crate) sequences: ObjectTable<RegionSequenceId, SequenceMeta>,
    pub(crate) sources: ObjectTable<AudioSourceId, SourceMeta>,
    pub(crate) modifications: ObjectTable<AudioModificationId, ModificationMeta>,
    pub(crate) regions: ObjectTable<PlaybackRegionId, RegionMeta>,
    /// The readers the app's audio access made: a reader's ref holds its format, the entry its life.
    pub(crate) readers: Slab<Arc<crate::audio::ReaderSlot>>,
    /// The readers of host content the app made for the plug-in.
    pub(crate) host_readers: Slab<Arc<crate::host_content::HostReader>>,
    /// The persistent ids of the audio sources and of the audio modifications: each unique within its kind.
    pub(crate) source_persistent_ids: HashSet<PersistentIdBuf>,
    pub(crate) modification_persistent_ids: HashSet<PersistentIdBuf>,
}

impl std::fmt::Debug for Tables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tables").finish_non_exhaustive()
    }
}

impl Tables {
    pub(crate) fn new() -> Self {
        Self {
            contexts: ObjectTable::new(),
            sequences: ObjectTable::new(),
            sources: ObjectTable::new(),
            modifications: ObjectTable::new(),
            regions: ObjectTable::new(),
            readers: Slab::with_max_generation(crate::table::READER_MAX_GENERATION),
            host_readers: Slab::new(),
            source_persistent_ids: HashSet::new(),
            modification_persistent_ids: HashSet::new(),
        }
    }
}

/// The plug-in's side of a controller: its ref and a copy of its interface table (a copy of the part its
/// `structSize` covers, so a smaller table is read only as far as it goes).
pub(crate) struct PluginInstance {
    pub(crate) controller: sys::ARADocumentControllerRef,
    pub(crate) interface: sys::ARADocumentControllerInterface,
}

pub(crate) struct Record {
    pub(crate) key: OnceLock<Handle>,
    /// The initialization this controller lives under; released after `destroyDocumentController`.
    pub(crate) init: Mutex<Option<Initialized>>,
    pub(crate) factory: Factory,
    pub(crate) companion: Companion,
    pub(crate) generation: Generation,
    pub(crate) supported_transformations: TransformationFlags,
    /// The thread the controller was made on: the model thread.
    pub(crate) thread: MainThreadId,
    /// The host instance the plug-in holds a pointer to until the controller is destroyed.
    pub(crate) host_instance: Box<sys::ARADocumentControllerHostInstance>,
    pub(crate) instance: OnceLock<PluginInstance>,
    /// What render threads read of the regions' head and tail time; absent when the plug-in has no such call.
    pub(crate) head_tail: OnceLock<Arc<HeadTailShared>>,
    pub(crate) tables: Mutex<Tables>,
    pub(crate) pending: Mutex<EventQueue>,
    pub(crate) counters: Counters,
    /// The archive of the `store` or `restore` in progress, lent to the callbacks (see [`crate::slot`](#slots)).
    pub(crate) archive: Guarded<ArchiveOperation>,
    /// The kind of the archive operation open (`archive::MODE_*`), so that a progress callback, which carries no
    /// archive ref, is accepted only inside the operation the header allows it in.
    pub(crate) archive_mode: AtomicU8,
    /// What the restores of the open edit cycle did.
    pub(crate) cycle: Mutex<RestoreCycle>,
    /// Content readers the app holds open (`mem::forget` leaves them counted).
    pub(crate) open_readers: AtomicU32,
    /// Plug-in calls the model thread is inside (the audio readers may be made only then).
    pub(crate) in_call: AtomicU32,
    /// What the app gave: the audio access.
    pub(crate) services: HostServices,
    guard: PanicCounter<u64>,
    /// An edit cycle is open (or was left open by a forgotten guard).
    pub(crate) editing: AtomicBool,
    /// `notifyModelUpdates` is running: the only time the plug-in may send model-update notifications.
    pub(crate) in_notify: AtomicBool,
    /// Shutdown has begun: no model call is made any more.
    pub(crate) closed: AtomicBool,
    /// The app's handle and every bound value.
    pub(crate) holders: AtomicU32,
}

// SAFETY: the raw pointers in a record are the plug-in's controller ref and interface (which ARA lets any
// thread hold; calls through them are made only by the model thread, by `&mut` handles or by the last
// holder on the model thread) and the host instance's pointers to `static` tables. Everything else is
// `Send + Sync` by its own type or behind a lock.
unsafe impl Send for Record {}
// SAFETY: as for `Send`: shared access reaches the pointers only to copy or compare them, and every mutable
// field is an atomic or behind a lock.
unsafe impl Sync for Record {}

impl Record {
    pub(crate) fn new(
        init: Initialized,
        companion: Companion,
        supported_transformations: TransformationFlags,
        thread: MainThreadId,
        host_instance: Box<sys::ARADocumentControllerHostInstance>,
        services: HostServices,
    ) -> Self {
        let counters = Counters::new();
        let guard = PanicCounter::new(counters.panicked.clone());
        Self {
            key: OnceLock::new(),
            generation: init.generation(),
            factory: init.factory().clone(),
            init: Mutex::new(Some(init)),
            companion,
            supported_transformations,
            thread,
            host_instance,
            instance: OnceLock::new(),
            head_tail: OnceLock::new(),
            // Both are taken from the plug-in's threads, so built initialized.
            tables: Mutex::new_initialized(Tables::new()),
            pending: Mutex::new_initialized(EventQueue::with_request_capacity(
                services.playback.unwrap_or(0),
            )),
            counters,
            archive: Guarded::new(),
            archive_mode: AtomicU8::new(crate::archive::MODE_NONE),
            cycle: Mutex::new_initialized(RestoreCycle::default()),
            open_readers: AtomicU32::new(0),
            in_call: AtomicU32::new(0),
            services,
            guard,
            editing: AtomicBool::new(false),
            in_notify: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            holders: AtomicU32::new(1),
        }
    }

    /// Runs one plug-in call under the panic guard. The plug-in is in C and cannot unwind into us, but a
    /// plug-in written in Rust can, and the app's callbacks run inside these calls.
    pub(crate) fn call<R>(&self, call: &'static str, body: impl FnOnce() -> R) -> Result<R, Error> {
        let _operation = Operation::enter(call);
        let _inside = InCall::enter(&self.in_call);
        self.guard.run(body).map_err(|payload| {
            let reason = payload.message().to_owned();
            dispose(payload);
            Error::in_call(ErrorKind::Panicked, call, reason)
        })
    }

    /// Runs the body of a callback the plug-in made, under the guard; a panic is counted and answered with
    /// `fallback`.
    pub(crate) fn guarded<R>(&self, fallback: R, body: impl FnOnce() -> R) -> R {
        match self.guard.run(body) {
            Ok(value) => value,
            Err(payload) => {
                dispose(payload);
                fallback
            }
        }
    }

    /// As [`guarded`](Self::guarded) for a body that has no fallback: `None` when it panicked (counted).
    pub(crate) fn try_guarded<R>(&self, body: impl FnOnce() -> R) -> Option<R> {
        match self.guard.run(body) {
            Ok(value) => Some(value),
            Err(payload) => {
                dispose(payload);
                None
            }
        }
    }

    /// `Busy` while an edit cycle or a content reader is open: the calls that need the document idle.
    pub(crate) fn ensure_idle(&self, call: &'static str) -> Result<(), Error> {
        if self.editing() {
            return Err(Error::in_call(
                ErrorKind::Busy,
                call,
                "an edit cycle is open",
            ));
        }
        self.ensure_no_readers(call)
    }

    /// `Busy` while a content reader is open.
    pub(crate) fn ensure_no_readers(&self, call: &'static str) -> Result<(), Error> {
        if self.open_readers.load(Ordering::Acquire) != 0 {
            return Err(Error::in_call(
                ErrorKind::Busy,
                call,
                "a content reader is open: a guard was forgotten",
            ));
        }
        Ok(())
    }

    pub(crate) fn instance(&self, call: &'static str) -> Result<&PluginInstance, Error> {
        self.instance
            .get()
            .ok_or_else(|| Error::in_call(ErrorKind::Gone, call, "the controller is not created"))
    }

    pub(crate) fn is_model_thread(&self) -> bool {
        self.thread.is_current()
    }

    pub(crate) fn editing(&self) -> bool {
        self.editing.load(Ordering::Acquire)
    }
}

/// Counts a plug-in call of the model thread while it runs.
struct InCall<'a>(&'a AtomicU32);

impl<'a> InCall<'a> {
    fn enter(count: &'a AtomicU32) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count)
    }
}

impl Drop for InCall<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The name of the call the thread is in, for the first assertion's report.
mod operation {
    use std::cell::Cell;

    thread_local! {
        static CURRENT: Cell<&'static str> = const { Cell::new("") };
    }

    pub(crate) struct Operation(&'static str);

    impl Operation {
        pub(crate) fn enter(call: &'static str) -> Self {
            Self(CURRENT.replace(call))
        }

        pub(crate) fn current() -> &'static str {
            CURRENT.try_with(Cell::get).unwrap_or("")
        }
    }

    impl Drop for Operation {
        fn drop(&mut self) {
            let _ = CURRENT.try_with(|current| current.set(self.0));
        }
    }
}
pub(crate) use operation::Operation;

/// Frees a caught panic's payload on a thread where freeing is allowed; a thread inside a realtime scope
/// leaks it instead of panicking in a debug build.
fn dispose(payload: tutti_rt_panic::Payload) {
    if tutti_rt_scope::RealtimeScope::is_inside() {
        std::mem::forget(payload);
    }
}
