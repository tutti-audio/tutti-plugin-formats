use std::collections::HashSet;
use std::ffi::{CString, c_char};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ptr::null;
use std::sync::atomic::{AtomicU8, Ordering};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;
use tutti_units::Normalized;

use crate::controller::{DocumentController, Edit, callback};
use crate::controller_state::{ControllerState, array_ptr, from_raw};
use crate::error::{Error, ErrorKind};
use crate::factory::read_text;
use crate::host::ptr;
use crate::slot::Guarded;
use crate::table::{Handle, Kind};
use crate::value::{AudioModificationId, AudioSourceId, PersistentId, PersistentIdBuf};

/// The stream of one archive operation, as the callbacks use it.
pub(crate) trait Io: Send {
    fn size(&mut self) -> io::Result<u64>;
    fn read_at(&mut self, position: u64, buffer: &mut [u8]) -> io::Result<()>;
    fn write_at(&mut self, position: u64, buffer: &[u8]) -> io::Result<()>;
}

/// An archive to read.
struct ReadIo<'a, R>(&'a mut R);

impl<R: Read + Seek + Send> Io for ReadIo<'_, R> {
    fn size(&mut self) -> io::Result<u64> {
        let size = self.0.seek(SeekFrom::End(0))?;
        self.0.seek(SeekFrom::Start(0))?;
        Ok(size)
    }

    fn read_at(&mut self, position: u64, buffer: &mut [u8]) -> io::Result<()> {
        self.0.seek(SeekFrom::Start(position))?;
        self.0.read_exact(buffer)
    }

    fn write_at(&mut self, _: u64, _: &[u8]) -> io::Result<()> {
        Err(io::Error::other("an archive being restored is read-only"))
    }
}

/// An archive being written: the high-water mark is how far the plug-in wrote.
struct WriteIo<'a, W> {
    sink: &'a mut W,
    high: u64,
}

impl<W: Write + Seek + Send> Io for WriteIo<'_, W> {
    fn size(&mut self) -> io::Result<u64> {
        Ok(self.high)
    }

    fn read_at(&mut self, _: u64, _: &mut [u8]) -> io::Result<()> {
        Err(io::Error::other("an archive being stored is write-only"))
    }

    fn write_at(&mut self, position: u64, buffer: &[u8]) -> io::Result<()> {
        if position > self.high {
            // The plug-in skipped a range: it reads back as zeros.
            self.sink.seek(SeekFrom::Start(self.high))?;
            let zeros = [0_u8; 4096];
            let mut left = position - self.high;
            while left > 0 {
                let chunk = usize::try_from(left.min(zeros.len() as u64)).unwrap_or(zeros.len());
                self.sink.write_all(&zeros[..chunk])?;
                left -= chunk as u64;
            }
        }
        self.sink.seek(SeekFrom::Start(position))?;
        self.sink.write_all(buffer)?;
        self.high = self.high.max(position + buffer.len() as u64);
        Ok(())
    }
}

/// What [`ArchiveSlot`] records when no operation is open, a restore is, or a store is.
const MODE_NONE: u8 = 0;
const MODE_READ: u8 = 1;
const MODE_WRITE: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Read,
    Write,
}

impl Mode {
    fn code(self) -> u8 {
        match self {
            Self::Read => MODE_READ,
            Self::Write => MODE_WRITE,
        }
    }
}

/// The archive operation in progress, if any, as the archiving callbacks reach it.
pub(crate) struct ArchiveSlot {
    /// The operation of the `store` or `restore` in progress, lent to the callbacks (see
    /// [`crate::slot`](#slots)).
    operation: Guarded<Operation>,
    /// The kind of the operation open (`MODE_*`), so that a progress callback, which carries no archive ref,
    /// is accepted only inside the operation the header allows it in.
    mode: AtomicU8,
}

impl ArchiveSlot {
    pub(crate) fn new() -> Self {
        Self {
            operation: Guarded::new(),
            mode: AtomicU8::new(MODE_NONE),
        }
    }

    /// Lends `operation` to the callbacks and gives the generation their archive ref names.
    ///
    /// # Safety
    ///
    /// As [`Guarded::open`]: the slot is closed, and `operation` stays valid until [`close`](Self::close)
    /// returns.
    unsafe fn open(&self, operation: &Operation) -> u32 {
        self.mode.store(operation.mode.code(), Ordering::Release);
        // SAFETY: the caller keeps `open`'s contract, which is this function's.
        unsafe { self.operation.open(operation) }
    }

    /// Ends the operation, waiting for the callbacks inside; true when one was.
    fn close(&self) -> bool {
        self.mode.store(MODE_NONE, Ordering::Release);
        self.operation.close()
    }

    /// Whether the operation open is of `mode`.
    fn is_open_for(&self, mode: Mode) -> bool {
        self.mode.load(Ordering::Acquire) == mode.code()
    }
}

enum Failure {
    Io(io::Error),
    Panicked,
}

struct Core {
    /// The caller's stream, borrowed for the operation: the slot's protocol ends every use before the call returns.
    io: *mut dyn Io,
    failure: Option<Failure>,
}

// SAFETY: `io` points to a stream that is `Send` (the bound of `store` and `restore`) and is used only while
// the `Mutex` around the core is held.
unsafe impl Send for Core {}

/// One archive operation: what a callback reaches while the slot is open.
pub(crate) struct Operation {
    mode: Mode,
    size: u64,
    document_id: Option<CString>,
    core: Mutex<Core>,
}

impl Operation {
    fn new(mode: Mode, size: u64, document_id: Option<CString>, io: &mut dyn Io) -> Self {
        // SAFETY: only the lifetime of the trait object is erased. The pointer is used only through a callback
        // that entered the slot, and `run` closes the slot, which waits for every entered callback, before the
        // stream's borrow ends.
        let io = unsafe { std::mem::transmute::<*mut dyn Io, *mut (dyn Io + 'static)>(io) };
        Self {
            mode,
            size,
            document_id,
            core: Mutex::new_initialized(Core { io, failure: None }),
        }
    }
}

/// What the app keeps beside the archive it stored.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArchiveInfo {
    /// How many bytes the plug-in wrote: the high-water mark of its writes.
    pub bytes: u64,
    /// The factory's `documentArchiveID` at the time: "the host must store it alongside the raw archive bytes".
    pub document_archive_id: PersistentIdBuf,
}

/// What the app keeps beside the audio file chunk it stored with
/// [`store_audio_file_chunk`](DocumentController::store_audio_file_chunk): the values of the chunk's iXML
/// entry that come from the plug-in or the model, and the length of its `archiveData`.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChunkInfo {
    /// How many bytes the plug-in wrote: the high-water mark of its writes.
    pub bytes: u64,
    /// The `documentArchiveID` the plug-in chose: "likely one of the
    /// [`compatible_document_archive_ids`](crate::FactoryInfo::compatible_document_archive_ids) rather than the
    /// [`document_archive_id`](crate::FactoryInfo::document_archive_id)". The chunk's `documentArchiveID`
    /// element, and the id [`Edit::restore`] takes back.
    pub document_archive_id: PersistentIdBuf,
    /// Whether the chunk's `openAutomatically` element is set: the host loads the archive into a new audio
    /// source, audio modification and playback region when the file is added, without waiting for the user.
    pub open_automatically: bool,
    /// The persistent id of the audio source the archive was made from: the chunk's `persistentID` element,
    /// the key the plug-in finds its target by when the chunk is restored.
    pub persistent_id: PersistentIdBuf,
}

/// Which objects `store` writes (`ARAStoreObjectsFilter`). `None` for the whole graph is the call without a
/// filter; an empty filter stores nothing of the objects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StoreFilter {
    document_data: bool,
    sources: Vec<AudioSourceId>,
    modifications: Vec<AudioModificationId>,
}

impl StoreFilter {
    /// A filter that stores no object and no document data.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the plug-in includes its private, opaque document state: false for copy and paste between
    /// documents; true when the app splits one document into partial archives.
    #[must_use]
    pub fn with_document_data(mut self, document_data: bool) -> Self {
        self.document_data = document_data;
        self
    }

    /// Stores this audio source.
    #[must_use]
    pub fn with_source(mut self, source: AudioSourceId) -> Self {
        self.sources.push(source);
        self
    }

    /// Stores this audio modification.
    #[must_use]
    pub fn with_modification(mut self, modification: AudioModificationId) -> Self {
        self.modifications.push(modification);
        self
    }
}

/// Which archived states `restore` injects into the graph (`ARARestoreObjectsFilter`), by the persistent id they
/// were archived under and the object that takes them now.
///
/// The header's rules for partial archives are checked at the call: persistent ids are unique, a modification
/// is restored by a call that also restores its audio source or after one that did, and the archive saved with
/// document data is restored last of a cycle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RestoreFilter {
    document_data: bool,
    sources: Vec<(PersistentIdBuf, AudioSourceId)>,
    modifications: Vec<(PersistentIdBuf, AudioModificationId)>,
}

impl RestoreFilter {
    /// A filter that restores nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether the plug-in restores its private document state. The archive saved with it must be restored last
    /// in the cycle.
    #[must_use]
    pub fn with_document_data(mut self, document_data: bool) -> Self {
        self.document_data = document_data;
        self
    }

    /// Restores the state archived under `archived` into `current`.
    #[must_use]
    pub fn with_source(mut self, archived: PersistentId<'_>, current: AudioSourceId) -> Self {
        self.sources.push((archived.to_owned_id(), current));
        self
    }

    /// Restores the state archived under `archived` into `current`.
    #[must_use]
    pub fn with_modification(
        mut self,
        archived: PersistentId<'_>,
        current: AudioModificationId,
    ) -> Self {
        self.modifications.push((archived.to_owned_id(), current));
        self
    }
}

/// What the restores of one edit cycle did, for the order rules of partial archives.
#[derive(Default)]
pub(crate) struct RestoreCycle {
    /// A restore without a filter restored everything.
    all: bool,
    sources: HashSet<AudioSourceId>,
    document_data: bool,
}

impl RestoreCycle {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }
}

fn host_assert(state: &ControllerState, text: &std::ffi::CStr) {
    crate::assertion::host_assert(state.generation, sys::kARAAssertInvalidArgument, text);
}

/// Runs one operation: opens the slot for `operation`, makes the call, closes the slot and gives the failure
/// of the stream, if any, as the result.
fn run(
    state: &ControllerState,
    call: &'static str,
    operation: &Operation,
    plugin: impl FnOnce(usize) -> Result<sys::ARABool, Error>,
) -> Result<(), Error> {
    // SAFETY: the slot is closed (an operation takes the controller `&mut`, so there is one at a time), and
    // `operation` outlives the `close` below, which waits for every callback inside.
    let generation = unsafe { state.archive.open(operation) };
    let reference = Handle {
        slot: 0,
        generation,
    }
    .encode(Kind::Archive);
    let answered = plugin(reference);
    if state.archive.close() {
        state.counters.late_archive_calls.add(1);
    }
    let failure = operation.core.lock().failure.take();
    let answered = answered?;
    match failure {
        Some(Failure::Io(error)) => Err(Error::with_source(
            ErrorKind::Io,
            call,
            "the archive stream failed",
            error,
        )),
        Some(Failure::Panicked) => Err(Error::in_call(
            ErrorKind::Panicked,
            call,
            "the archive stream panicked",
        )),
        None if answered == sys::kARAFalse => Err(Error::in_call(
            ErrorKind::Refused,
            call,
            "the plug-in answered false: it could not write or decode the archive",
        )),
        None => Ok(()),
    }
}

fn not_found(call: &'static str, what: &str, id: u64) -> Error {
    Error::in_call(
        ErrorKind::NotFound,
        call,
        format_args!("the controller holds no {what} {id}"),
    )
}

impl DocumentController {
    /// `storeObjectsToArchive`: the plug-in writes its archive of the document, or of the objects of `filter`, to
    /// `sink`. "Archives may only be created from documents that are not being currently edited": the call
    /// takes the controller `&mut`, which an [`Edit`] holds. Call
    /// [`notify_model_updates`](Self::notify_model_updates) first, from the same stack frame, so the app
    /// knows what changed since the last archive.
    ///
    /// The plug-in may write from any thread of its own while the call runs, and a stashed archive ref is dead
    /// when it returns. `sink` is written as the plug-in writes and flushed at the end; after an error it may
    /// hold part of an archive.
    ///
    /// The archive's positions are the stream's absolute positions from 0: the binding seeks to the plug-in's
    /// position with `SeekFrom::Start` and ignores where the stream stood when the call began, so a stream that
    /// is to hold more than the archive is the caller's to slice. A range the plug-in skips reads back as zeros.
    ///
    /// # Errors
    ///
    /// [`Busy`](ErrorKind::Busy) while a content reader is open (a forgotten guard) or an edit cycle is,
    /// [`NotFound`](ErrorKind::NotFound) for an object of the filter the controller does not hold,
    /// [`Io`](ErrorKind::Io) or [`Panicked`](ErrorKind::Panicked) for the stream,
    /// [`Refused`](ErrorKind::Refused) when the plug-in answered `false`.
    pub fn store(
        &mut self,
        mut sink: impl Write + Seek + Send,
        filter: Option<&StoreFilter>,
    ) -> Result<ArchiveInfo, Error> {
        const CALL: &str = "store the archive";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_idle(CALL)?;
        let (controller, store) = callback!(state, CALL, storeObjectsToArchive)?;
        let (sources, modifications) = match filter {
            Some(filter) => {
                let tables = state.tables.lock();
                let sources = filter
                    .sources
                    .iter()
                    .map(|id| {
                        tables
                            .sources
                            .live(*id)
                            .map(|(_, e)| -> sys::ARAAudioSourceRef { from_raw(e.plugin_ref) })
                            .ok_or_else(|| not_found(CALL, "audio source", id.get()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let modifications = filter
                    .modifications
                    .iter()
                    .map(|id| {
                        tables
                            .modifications
                            .live(*id)
                            .map(|(_, e)| -> sys::ARAAudioModificationRef {
                                from_raw(e.plugin_ref)
                            })
                            .ok_or_else(|| not_found(CALL, "audio modification", id.get()))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                (sources, modifications)
            }
            None => (Vec::new(), Vec::new()),
        };
        let raw_filter = filter.map(|filter| sys::ARAStoreObjectsFilter {
            structSize: sys::implemented_size::<sys::ARAStoreObjectsFilter>(
                "audioModificationRefs",
            ),
            documentData: sys::ARABool::from(filter.document_data),
            audioSourceRefsCount: sources.len(),
            audioSourceRefs: array_ptr(&sources),
            audioModificationRefsCount: modifications.len(),
            audioModificationRefs: array_ptr(&modifications),
        });
        let mut io = WriteIo {
            sink: &mut sink,
            high: 0,
        };
        let operation = Operation::new(Mode::Write, 0, None, &mut io);
        run(state, CALL, &operation, |reference| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; the archive ref is a key the
                // callbacks check; the filter and the ref arrays outlive the call.
                unsafe {
                    store(
                        controller,
                        ptr(reference),
                        raw_filter.as_ref().map_or(null(), std::ptr::from_ref),
                    )
                }
            })
        })?;
        io.sink.flush().map_err(|error| {
            Error::with_source(ErrorKind::Io, CALL, "flushing the archive failed", error)
        })?;
        Ok(ArchiveInfo {
            bytes: io.high,
            document_archive_id: PersistentIdBuf::new(state.factory.info().document_archive_id())
                .map_err(|error| {
                Error::with_source(
                    ErrorKind::Malformed,
                    CALL,
                    "the factory's documentArchiveID is not a persistent id",
                    error,
                )
            })?,
        })
    }
}

impl DocumentController {
    /// `storeAudioSourceToAudioFileChunk`: the plug-in writes an archive of `source` suitable for the audio
    /// file's ARA chunk to `sink`, and says which `documentArchiveID` it chose and whether the chunk opens
    /// automatically. "Archives may only be created from documents that are not being currently edited": as
    /// [`store`](Self::store), the call takes the controller `&mut`, which an [`Edit`] holds.
    ///
    /// `sink` is written and flushed as by [`store`](Self::store); after an error it may hold part of an
    /// archive.
    ///
    /// The binding writes no file and no XML. `sink` receives the raw archive: the bytes of the chunk's
    /// `archiveData` element, before Base64. What the app puts in the iXML entry (`ARAAudioFileChunks.h`,
    /// under `<ARA><audioSources><audioSource>`):
    ///
    /// | element | from |
    /// |---|---|
    /// | `documentArchiveID` | [`ChunkInfo::document_archive_id`] (the dictionary key) |
    /// | `openAutomatically` | [`ChunkInfo::open_automatically`] |
    /// | `persistentID` | [`ChunkInfo::persistent_id`] |
    /// | `archiveData` | the bytes in `sink`, Base64 |
    /// | `suggestedPlugIn` | [`FactoryInfo::plug_in_name`](crate::FactoryInfo::plug_in_name), `lowestSupportedVersion` (the app's choice, as the chunk's author; [`FactoryInfo::version`](crate::FactoryInfo::version) is the plug-in's own), [`manufacturer_name`](crate::FactoryInfo::manufacturer_name), [`information_url`](crate::FactoryInfo::information_url) |
    /// | `createDistinctAudioModification` | the app's (the plug-in does not say) |
    ///
    /// # Restoring from a chunk
    ///
    /// Reading a chunk is the ordinary restore: the app finds the `audioSource` entry whose
    /// `documentArchiveID` is the factory's [`document_archive_id`](crate::FactoryInfo::document_archive_id) or one
    /// of its [`compatible_document_archive_ids`](crate::FactoryInfo::compatible_document_archive_ids) (reading
    /// "is unaffected by" [`supports_storing_audio_file_chunks`](crate::FactoryInfo::supports_storing_audio_file_chunks)),
    /// decodes `archiveData`, creates the audio source with its properties set first and restores the bytes
    /// into it under the entry's `persistentID`. A modification of the source is created and restored too
    /// when the entry says `openAutomatically`.
    ///
    /// ```
    /// use std::io::Cursor;
    /// use tutti_ara::{
    ///     AudioSourceId, AudioSourceProperties, DocumentController, Error, PersistentId, RestoreFilter,
    /// };
    ///
    /// /// `data` is a chunk's decoded `archiveData`; `archive_id` and `archived` are its
    /// /// `documentArchiveID` and `persistentID`; `properties` describe the file the chunk came from.
    /// fn open_chunk(
    ///     controller: &mut DocumentController,
    ///     data: Vec<u8>,
    ///     archive_id: PersistentId<'_>,
    ///     archived: PersistentId<'_>,
    ///     properties: &AudioSourceProperties<'_>,
    /// ) -> Result<(), Error> {
    ///     let id = AudioSourceId::new(7);
    ///     let mut edit = controller.edit()?;
    ///     edit.create_audio_source(id, properties)?;
    ///     let filter = RestoreFilter::new().with_source(archived, id);
    ///     edit.restore(Cursor::new(data), archive_id, Some(&filter))
    /// }
    /// # let _ = open_chunk;
    /// ```
    ///
    /// # Errors
    ///
    /// [`Unsupported`](ErrorKind::Unsupported) when the factory's
    /// [`supports_storing_audio_file_chunks`](crate::FactoryInfo::supports_storing_audio_file_chunks) is `false`
    /// (the header: "Hosts must check" it; the plug-in is not called), [`Busy`](ErrorKind::Busy) while a
    /// content reader or an edit cycle is open, [`NotFound`](ErrorKind::NotFound) for an unknown source,
    /// [`Io`](ErrorKind::Io) or [`Panicked`](ErrorKind::Panicked) for the stream,
    /// [`Refused`](ErrorKind::Refused) when the plug-in answered `false`,
    /// [`Malformed`](ErrorKind::Malformed) when it answered `true` with a missing or invalid
    /// `documentArchiveID`.
    pub fn store_audio_file_chunk(
        &mut self,
        mut sink: impl Write + Seek + Send,
        source: AudioSourceId,
    ) -> Result<ChunkInfo, Error> {
        const CALL: &str = "store the audio file chunk";
        let state = &*self.state;
        state.ensure_open(CALL)?;
        state.ensure_idle(CALL)?;
        if !state.factory.info().supports_storing_audio_file_chunks() {
            return Err(Error::in_call(
                ErrorKind::Unsupported,
                CALL,
                "the factory's supportsStoringAudioFileChunks is false",
            ));
        }
        let (controller, store) = callback!(state, CALL, storeAudioSourceToAudioFileChunk)?;
        let (plugin_ref, persistent_id) = {
            let tables = state.tables.lock();
            tables
                .sources
                .live(source)
                .map(|(_, e)| (e.plugin_ref, e.meta.persistent_id.clone()))
                .ok_or_else(|| not_found(CALL, "audio source", source.get()))?
        };
        let source_ref: sys::ARAAudioSourceRef = from_raw(plugin_ref);
        let mut archive_id: sys::ARAPersistentID = null();
        let mut open: sys::ARABool = sys::kARAFalse;
        let mut io = WriteIo {
            sink: &mut sink,
            high: 0,
        };
        let operation = Operation::new(Mode::Write, 0, None, &mut io);
        run(state, CALL, &operation, |reference| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller and source refs; the archive ref is a
                // key the callbacks check; the two out-pointers are valid locals for the call.
                unsafe {
                    store(
                        controller,
                        ptr(reference),
                        source_ref,
                        &raw mut archive_id,
                        &raw mut open,
                    )
                }
            })
        })?;
        io.sink.flush().map_err(|error| {
            Error::with_source(ErrorKind::Io, CALL, "flushing the archive failed", error)
        })?;
        // The plug-in's string is read at once: the header gives it no lifetime.
        let text = read_text(archive_id, CALL, "the documentArchiveID")?;
        let document_archive_id = PersistentIdBuf::new(text).map_err(|error| {
            Error::with_source(
                ErrorKind::Malformed,
                CALL,
                "the plug-in's documentArchiveID is not a persistent id",
                error,
            )
        })?;
        Ok(ChunkInfo {
            bytes: io.high,
            document_archive_id,
            open_automatically: open != sys::kARAFalse,
            persistent_id,
        })
    }
}

impl Edit<'_> {
    /// `restoreObjectsFromArchive`: the plug-in reads the archive in `source`, at the positions it asks for,
    /// and injects the archived states
    /// into the graph the app rebuilt in this cycle. "An unarchiving session is conceptually identical to an
    /// editing session": create the model, call this (any number of times in a cycle), then end the cycle,
    /// then create and bind the plug-in instances. `archive_id` is the `documentArchiveID` stored beside the
    /// archive; the plug-in reads it back to choose its decoder.
    ///
    /// The app checks the stored id against
    /// [`FactoryInfo::document_archive_id`](crate::FactoryInfo::document_archive_id) and
    /// [`compatible_document_archive_ids`](crate::FactoryInfo::compatible_document_archive_ids) before it calls.
    /// The archive that was stored with document data is restored last of a cycle. The binding is
    /// conservative about it: an unfiltered restore (`filter` is `None`) may carry document data, so it counts
    /// as one that did, and any restore after it in the same cycle is refused, though the header allows
    /// several restores per cycle and an unfiltered archive may have none.
    ///
    /// After an error `source` is left wherever the plug-in last read, and the plug-in may have restored part
    /// of the archive.
    ///
    /// # Errors
    ///
    /// [`InvalidInput`](ErrorKind::InvalidInput) when a rule of partial archives is broken (a duplicate
    /// persistent id, a modification whose source is neither in the filter nor restored earlier in the cycle, a
    /// restore after the one that carried document data), [`NotFound`](ErrorKind::NotFound) for an object the
    /// controller does not hold, [`Busy`](ErrorKind::Busy) while a content reader is open,
    /// [`Io`](ErrorKind::Io) or [`Panicked`](ErrorKind::Panicked) for the stream,
    /// [`Refused`](ErrorKind::Refused) when the plug-in answered `false`: it could not decode the archive.
    pub fn restore(
        &mut self,
        mut source: impl Read + Seek + Send,
        archive_id: PersistentId<'_>,
        filter: Option<&RestoreFilter>,
    ) -> Result<(), Error> {
        const CALL: &str = "restore from the archive";
        let state = &*self.controller.state;
        state.ensure_open(CALL)?;
        state.ensure_no_readers(CALL)?;
        let (controller, restore) = callback!(state, CALL, restoreObjectsFromArchive)?;
        if state.edit_cycle.restored.lock().document_data {
            return Err(Error::invalid(
                CALL,
                "the archive saved with document data is restored last, and one was restored in this cycle",
            ));
        }
        let prepared = filter
            .map(|filter| prepare(state, CALL, filter))
            .transpose()?;
        let size = ReadIo(&mut source).size().map_err(|error| {
            Error::with_source(ErrorKind::Io, CALL, "the archive's size is unknown", error)
        })?;
        let document_id = CString::new(archive_id.as_str())
            .map_err(|_| Error::invalid(CALL, "the archive id has a NUL byte"))?;
        let mut io = ReadIo(&mut source);
        let operation = Operation::new(Mode::Read, size, Some(document_id), &mut io);
        let raw_filter = prepared.as_ref().map(Prepared::raw);
        run(state, CALL, &operation, |reference| {
            state.call(CALL, || {
                // SAFETY: the plug-in's function with its own controller ref; the archive ref is a key the
                // callbacks check; the filter and its arrays outlive the call.
                unsafe {
                    restore(
                        controller,
                        ptr(reference),
                        raw_filter.as_ref().map_or(null(), std::ptr::from_ref),
                    )
                }
            })
        })?;
        let mut cycle = state.edit_cycle.restored.lock();
        match (filter, &prepared) {
            (Some(filter), Some(prepared)) => {
                cycle
                    .sources
                    .extend(prepared.restored_sources.iter().copied());
                cycle.document_data |= filter.document_data;
            }
            _ => {
                cycle.all = true;
                cycle.document_data = true;
            }
        }
        Ok(())
    }
}

/// A restore filter resolved against the tables: the C strings and arrays the call needs.
struct Prepared {
    document_data: bool,
    _strings: Vec<CString>,
    source_archive: Vec<*const c_char>,
    source_current: Vec<*const c_char>,
    modification_archive: Vec<*const c_char>,
    modification_current: Vec<*const c_char>,
    restored_sources: Vec<AudioSourceId>,
}

impl Prepared {
    fn raw(&self) -> sys::ARARestoreObjectsFilter {
        sys::ARARestoreObjectsFilter {
            structSize: sys::implemented_size::<sys::ARARestoreObjectsFilter>(
                "audioModificationCurrentIDs",
            ),
            documentData: sys::ARABool::from(self.document_data),
            audioSourceIDsCount: self.source_archive.len(),
            audioSourceArchiveIDs: array_ptr(&self.source_archive),
            audioSourceCurrentIDs: array_ptr(&self.source_current),
            audioModificationIDsCount: self.modification_archive.len(),
            audioModificationArchiveIDs: array_ptr(&self.modification_archive),
            audioModificationCurrentIDs: array_ptr(&self.modification_current),
        }
    }
}

fn prepare(
    state: &ControllerState,
    call: &'static str,
    filter: &RestoreFilter,
) -> Result<Prepared, Error> {
    let unique = |ids: &mut dyn Iterator<Item = &PersistentIdBuf>, what: &str| {
        let mut seen = HashSet::new();
        for id in ids {
            if !seen.insert(id.as_str()) {
                return Err(Error::invalid(
                    call,
                    format_args!("the archived {what} persistent id {id} is named twice"),
                ));
            }
        }
        Ok(())
    };
    unique(&mut filter.sources.iter().map(|(id, _)| id), "audio source")?;
    unique(
        &mut filter.modifications.iter().map(|(id, _)| id),
        "audio modification",
    )?;
    let tables = state.tables.lock();
    let cycle = state.edit_cycle.restored.lock();
    let mut strings = Vec::new();
    let mut c_string = |text: &str| -> Result<*const c_char, Error> {
        let c = CString::new(text)
            .map_err(|_| Error::invalid(call, "a persistent id has a NUL byte"))?;
        let pointer = c.as_ptr();
        strings.push(c);
        Ok(pointer)
    };
    let mut prepared = Prepared {
        document_data: filter.document_data,
        _strings: Vec::new(),
        source_archive: Vec::new(),
        source_current: Vec::new(),
        modification_archive: Vec::new(),
        modification_current: Vec::new(),
        restored_sources: Vec::new(),
    };
    for (archived, current) in &filter.sources {
        let (_, entry) = tables
            .sources
            .live(*current)
            .ok_or_else(|| not_found(call, "audio source", current.get()))?;
        prepared.source_archive.push(c_string(archived.as_str())?);
        prepared
            .source_current
            .push(c_string(entry.meta.persistent_id.as_str())?);
        prepared.restored_sources.push(*current);
    }
    for (archived, current) in &filter.modifications {
        let (_, entry) = tables
            .modifications
            .live(*current)
            .ok_or_else(|| not_found(call, "audio modification", current.get()))?;
        let source = entry.meta.source;
        if !cycle.all
            && !cycle.sources.contains(&source)
            && !filter.sources.iter().any(|(_, id)| *id == source)
        {
            return Err(Error::invalid(
                call,
                format_args!(
                    "the audio modification {} is restored by a call that neither names its audio source {} nor follows one that restored it",
                    current.get(),
                    source.get()
                ),
            ));
        }
        prepared
            .modification_archive
            .push(c_string(archived.as_str())?);
        prepared
            .modification_current
            .push(c_string(entry.meta.persistent_id.as_str())?);
    }
    prepared._strings = strings;
    Ok(prepared)
}

// ---- the host's archiving callbacks ----

impl ControllerState {
    /// Runs `body` for an archive callback of `mode`: it reaches the operation only while the slot is live and the
    /// ref names its generation; any other callback is late and counted.
    fn archive_call<R>(
        &self,
        reference: usize,
        mode: Mode,
        fallback: R,
        body: impl FnOnce(&Operation) -> R,
    ) -> R {
        let Some(handle) = Handle::decode_kind(reference, Kind::Archive) else {
            self.counters.late_archive_calls.add(1);
            return fallback;
        };
        let Some(entry) = self.archive.operation.enter(handle.generation) else {
            self.counters.late_archive_calls.add(1);
            return fallback;
        };
        let operation = entry.payload();
        if operation.mode != mode {
            self.counters.bad_arguments.add(1);
            return fallback;
        }
        body(operation)
    }

    /// Runs one use of the app's stream: serialised by `try_lock`, skipped once a failure is recorded, guarded
    /// against a panic of the app's code.
    fn use_stream(
        &self,
        operation: &Operation,
        work: impl FnOnce(&mut dyn Io) -> io::Result<()>,
    ) -> bool {
        let Some(mut core) = operation.core.try_lock() else {
            self.counters.concurrent_archive_calls.add(1);
            return false;
        };
        if core.failure.is_some() {
            return false;
        }
        // SAFETY: the operation is open (the entry holds the slot's count) and the core's lock is held: the
        // stream is used by this call alone.
        let io = unsafe { &mut *core.io };
        match self.try_guarded(|| work(io)) {
            Some(Ok(())) => true,
            Some(Err(error)) => {
                core.failure = Some(Failure::Io(error));
                false
            }
            None => {
                core.failure = Some(Failure::Panicked);
                false
            }
        }
    }
}

unsafe extern "C" fn archive_size(
    controller: sys::ARAArchivingControllerHostRef,
    reader: sys::ARAArchiveReaderHostRef,
) -> sys::ARASize {
    crate::host::with_state(controller.addr(), Kind::ControllerArchiving, 0, |state| {
        state.archive_call(reader.addr(), Mode::Read, 0, |operation| {
            usize::try_from(operation.size).unwrap_or(usize::MAX)
        })
    })
}

unsafe extern "C" fn read_archive_bytes(
    controller: sys::ARAArchivingControllerHostRef,
    reader: sys::ARAArchiveReaderHostRef,
    position: sys::ARASize,
    length: sys::ARASize,
    buffer: *mut sys::ARAByte,
) -> sys::ARABool {
    // The buffer is zeroed before anything can refuse or fail.
    let room = isize::try_from(length).is_ok();
    if room && length > 0 && !buffer.is_null() {
        // SAFETY: the plug-in passes room for `length` bytes (the header's contract), and the length fits an
        // allocation.
        unsafe { buffer.write_bytes(0, length) };
    }
    crate::host::with_state(
        controller.addr(),
        Kind::ControllerArchiving,
        sys::kARAFalse,
        |state| {
            state.archive_call(reader.addr(), Mode::Read, sys::kARAFalse, |operation| {
                let end = (position as u64).checked_add(length as u64);
                if !room || end.is_none_or(|end| end > operation.size) {
                    state.counters.bad_arguments.add(1);
                    host_assert(
                        state,
                        c"readBytesFromArchive reads beyond the end of the archive",
                    );
                    return sys::kARAFalse;
                }
                if length == 0 {
                    return sys::kARATrue;
                }
                if buffer.is_null() {
                    state.counters.bad_arguments.add(1);
                    return sys::kARAFalse;
                }
                // SAFETY: room for `length` bytes, checked above to fit an allocation.
                let target = unsafe { std::slice::from_raw_parts_mut(buffer, length) };
                sys::ARABool::from(
                    state.use_stream(operation, |io| io.read_at(position as u64, target)),
                )
            })
        },
    )
}

unsafe extern "C" fn write_archive_bytes(
    controller: sys::ARAArchivingControllerHostRef,
    writer: sys::ARAArchiveWriterHostRef,
    position: sys::ARASize,
    length: sys::ARASize,
    buffer: *const sys::ARAByte,
) -> sys::ARABool {
    crate::host::with_state(
        controller.addr(),
        Kind::ControllerArchiving,
        sys::kARAFalse,
        |state| {
            state.archive_call(writer.addr(), Mode::Write, sys::kARAFalse, |operation| {
                if isize::try_from(length).is_err()
                    || (position as u64).checked_add(length as u64).is_none()
                {
                    state.counters.bad_arguments.add(1);
                    return sys::kARAFalse;
                }
                if length == 0 {
                    return sys::kARATrue;
                }
                if buffer.is_null() {
                    state.counters.bad_arguments.add(1);
                    return sys::kARAFalse;
                }
                // SAFETY: `length` readable bytes (the header's contract), checked to fit an allocation.
                let data = unsafe { std::slice::from_raw_parts(buffer, length) };
                sys::ARABool::from(
                    state.use_stream(operation, |io| io.write_at(position as u64, data)),
                )
            })
        },
    )
}

unsafe extern "C" fn archiving_progress(
    controller: sys::ARAArchivingControllerHostRef,
    value: f32,
) {
    crate::host::with_state(controller.addr(), Kind::ControllerArchiving, (), |state| {
        // "This may only be called from storeObjectsToArchive()": a call with no store open is the plug-in's
        // error, counted.
        match Normalized::new(f64::from(value)) {
            Some(progress) if state.archive.is_open_for(Mode::Write) => {
                state.pending.lock().set_archiving(progress);
            }
            _ => state.counters.bad_arguments.add(1),
        }
    });
}

unsafe extern "C" fn unarchiving_progress(
    controller: sys::ARAArchivingControllerHostRef,
    value: f32,
) {
    crate::host::with_state(controller.addr(), Kind::ControllerArchiving, (), |state| {
        // "This may only be called from ... restoreObjectsFromArchive()": a call with no restore open is the
        // plug-in's error, counted.
        match Normalized::new(f64::from(value)) {
            Some(progress) if state.archive.is_open_for(Mode::Read) => {
                state.pending.lock().set_unarchiving(progress);
            }
            _ => state.counters.bad_arguments.add(1),
        }
    });
}

unsafe extern "C" fn document_archive_id(
    controller: sys::ARAArchivingControllerHostRef,
    reader: sys::ARAArchiveReaderHostRef,
) -> sys::ARAPersistentID {
    const EMPTY: &std::ffi::CStr = c"";
    crate::host::with_state(
        controller.addr(),
        Kind::ControllerArchiving,
        EMPTY.as_ptr(),
        |state| {
            state.archive_call(reader.addr(), Mode::Read, EMPTY.as_ptr(), |operation| {
                // Owned by the operation, which outlives the archive reader the plug-in was given.
                operation
                    .document_id
                    .as_ref()
                    .map_or(EMPTY.as_ptr(), |id| id.as_ptr())
            })
        },
    )
}

pub(crate) static ARCHIVING: sys::ARAArchivingControllerInterface =
    sys::ARAArchivingControllerInterface {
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
