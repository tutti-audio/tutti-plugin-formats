mod callbacks;

use std::collections::HashSet;
use std::ffi::{CString, c_char};
use std::io::{Read, Seek, Write};
use std::ptr::null;

use tutti_ara_sys as sys;

use crate::controller::{DocumentController, Edit, callback};
use crate::controller_state::{ControllerState, array_ptr, from_raw};
use crate::error::{Error, ErrorKind};
use crate::factory::read_text;
use crate::host::ptr;
use crate::table::{Handle, Kind};
use crate::value::{AudioModificationId, AudioSourceId, PersistentId, PersistentIdBuf};
pub(crate) use callbacks::{ARCHIVING, ArchiveSlot};
use callbacks::{Failure, Io, Mode, Operation, ReadIo, WriteIo};

/// What to keep beside an archive you stored.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use std::io::Cursor;
///
/// # let main = main_thread();
/// let mut controller = song(main)?;
/// let info = controller.store(Cursor::new(Vec::new()), None)?;
/// // Keep both in your project file, beside the archive's bytes.
/// println!("{} bytes of {}", info.bytes, info.document_archive_id);
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ArchiveInfo {
    /// How many bytes the plug-in wrote: the high-water mark of its writes.
    pub bytes: u64,
    /// The factory's `documentArchiveID` at the time: "the host must store it alongside the raw
    /// archive bytes".
    pub document_archive_id: PersistentIdBuf,
}

/// What to keep beside an audio file chunk you stored with
/// [`store_audio_file_chunk`](DocumentController::store_audio_file_chunk).
///
/// These are the values of the chunk's iXML entry that come from the plug-in or the model, and the
/// length of its `archiveData`.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// # let main = main_thread();
/// let mut controller = song(main)?;
/// let chunk = controller.store_audio_file_chunk(std::io::Cursor::new(Vec::new()), TAKE)?;
/// // The values of the iXML entry.
/// println!("documentArchiveID {}", chunk.document_archive_id);
/// println!("persistentID {}", chunk.persistent_id);
/// println!("openAutomatically {}", chunk.open_automatically);
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ChunkInfo {
    /// How many bytes the plug-in wrote: the high-water mark of its writes.
    pub bytes: u64,
    /// The `documentArchiveID` the plug-in chose: "likely one of the
    /// [`compatible_document_archive_ids`](crate::FactoryInfo::compatible_document_archive_ids)
    /// rather than the [`document_archive_id`](crate::FactoryInfo::document_archive_id)". The
    /// chunk's `documentArchiveID` element, and the id [`Edit::restore`] takes back.
    pub document_archive_id: PersistentIdBuf,
    /// Whether the chunk's `openAutomatically` element is set: the host loads the archive into a
    /// new audio source, audio modification and playback region when the file is added, without
    /// waiting for the user.
    pub open_automatically: bool,
    /// The persistent id of the audio source the archive was made from: the chunk's `persistentID`
    /// element, the key the plug-in finds its target by when the chunk is restored.
    pub persistent_id: PersistentIdBuf,
}

/// Chooses which objects [`store`](DocumentController::store) writes (`ARAStoreObjectsFilter`).
///
/// Passing no filter stores the whole model. An empty filter stores no object.
///
/// # Examples
///
/// ```
/// # #[allow(dead_code, unused_imports)]
/// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
/// # use arrangement::*;
/// use std::io::Cursor;
/// use tutti_ara::StoreFilter;
///
/// # let main = main_thread();
/// let mut controller = song(main)?;
/// // Only the vocal take and its edit, to copy them to another song.
/// let filter = StoreFilter::new().with_source(TAKE).with_modification(TUNED);
/// let mut archive = Cursor::new(Vec::new());
/// controller.store(&mut archive, Some(&filter))?;
/// # Ok::<(), tutti_ara::Error>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StoreFilter {
    document_data: bool,
    sources: Vec<AudioSourceId>,
    modifications: Vec<AudioModificationId>,
}

impl StoreFilter {
    /// Creates a filter that stores no object and no document data.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets whether the plug-in includes its private, opaque state of the document.
    ///
    /// Use `false` to copy and paste between documents, and `true` when you split one document into
    /// partial archives.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::StoreFilter;
    ///
    /// assert_ne!(StoreFilter::new(), StoreFilter::new().with_document_data(true));
    /// ```
    #[must_use]
    pub fn with_document_data(mut self, document_data: bool) -> Self {
        self.document_data = document_data;
        self
    }

    /// Adds this audio source to what is stored.
    ///
    /// See [`StoreFilter`] for an example.
    #[must_use]
    pub fn with_source(mut self, source: AudioSourceId) -> Self {
        self.sources.push(source);
        self
    }

    /// Adds this audio modification to what is stored.
    ///
    /// See [`StoreFilter`] for an example.
    #[must_use]
    pub fn with_modification(mut self, modification: AudioModificationId) -> Self {
        self.modifications.push(modification);
        self
    }
}

/// Chooses which saved states [`restore`](Edit::restore) loads, and into which objects
/// (`ARARestoreObjectsFilter`).
///
/// Each entry names a state by the [`PersistentId`] it was saved under and the object that takes it
/// now, so saved edits can go into a new copy of a recording.
///
/// The header's rules for partial archives are checked at the call: persistent ids are unique, a
/// modification is restored by a call that restores its audio source or after one that did, and the
/// archive saved with document data is restored last in an edit cycle.
///
/// # Examples
///
/// ```
/// use tutti_ara::{AudioModificationId, AudioSourceId, PersistentId, RestoreFilter};
///
/// let filter = RestoreFilter::new()
///     .with_source(PersistentId::try_from("vocal-take-1")?, AudioSourceId::new(7))
///     .with_modification(PersistentId::try_from("vocal-take-1-tuned")?, AudioModificationId::new(7));
/// # Ok::<(), tutti_ara::PersistentIdError>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct RestoreFilter {
    document_data: bool,
    sources: Vec<(PersistentIdBuf, AudioSourceId)>,
    modifications: Vec<(PersistentIdBuf, AudioModificationId)>,
}

impl RestoreFilter {
    /// Creates a filter that restores nothing.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets whether the plug-in restores its private state of the document.
    ///
    /// The archive saved with it must be restored last in the cycle.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_ara::RestoreFilter;
    ///
    /// assert_ne!(RestoreFilter::new(), RestoreFilter::new().with_document_data(true));
    /// ```
    #[must_use]
    pub fn with_document_data(mut self, document_data: bool) -> Self {
        self.document_data = document_data;
        self
    }

    /// Restores the state saved under `archived` into the source `current`.
    ///
    /// See [`RestoreFilter`] for an example.
    #[must_use]
    pub fn with_source(mut self, archived: PersistentId<'_>, current: AudioSourceId) -> Self {
        self.sources.push((archived.to_owned_id(), current));
        self
    }

    /// Restores the state saved under `archived` into the modification `current`.
    ///
    /// See [`RestoreFilter`] for an example.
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

/// Runs one operation: opens the slot for `operation`, makes the call, closes the slot and gives
/// the failure of the stream, if any, as the result.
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
    /// Saves the plug-in's state of the document to `sink` (`storeObjectsToArchive`).
    ///
    /// This is what to keep in your project file: the plug-in's edits, as opaque bytes. With a
    /// [`StoreFilter`] only some objects are written; `None` writes all of it. Keep the returned
    /// [`ArchiveInfo`] beside the bytes.
    ///
    /// Call [`notify_model_updates`](Self::notify_model_updates) just before, so that you know what
    /// changed since the last save. "Archives may only be created from documents that are not being
    /// currently edited": the call takes the controller `&mut`, which an [`Edit`] holds.
    ///
    /// The plug-in may write from any thread of its own while the call runs. The archive's
    /// positions are the stream's own positions from 0: the call seeks with `SeekFrom::Start`,
    /// whatever position the stream had, so give it a stream to itself. A range the plug-in skips
    /// reads back as zeros. The stream is flushed at the end, and after an error it may hold part
    /// of an archive.
    ///
    /// The header names no thread for these calls, so one from any thread not marked as an audio
    /// thread is answered. Calls take turns on the stream; one that finds it busy is refused and
    /// counted in
    /// [`Counts::concurrent_archive_calls`](crate::Counts::concurrent_archive_calls). A call that
    /// arrives after `store` returned is refused without touching your stream, and counted in
    /// [`late_archive_calls`](crate::Counts::late_archive_calls). [`restore`](Edit::restore) treats
    /// its stream the same way.
    ///
    /// The first failure of the stream (an `io::Error`, or a panic of yours) is kept, every later
    /// call of the plug-in is refused, and the error returned carries it. A read past the end of an
    /// archive is refused too; the header calls it "a programming error (and should thus be
    /// asserted by the host)", so it raises the host's own assert `InvalidArgument`, counted in
    /// [`Initialized::assertions`](crate::Initialized::assertions).
    ///
    /// # Errors
    ///
    /// Returns
    ///
    /// - [`Busy`](ErrorKind::Busy) while a content reader or an edit cycle is open;
    /// - [`NotFound`](ErrorKind::NotFound) for an object of the filter the controller does not
    ///   hold;
    /// - [`Io`](ErrorKind::Io) if the stream failed, with the `io::Error` as the source, or
    ///   [`Panicked`](ErrorKind::Panicked) if it panicked;
    /// - [`Refused`](ErrorKind::Refused) if the plug-in answered no.
    ///
    /// # Examples
    ///
    /// Saving, then loading the bytes into the same model:
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use std::io::Cursor;
    ///
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// controller.notify_model_updates()?;
    /// let mut archive = Cursor::new(Vec::new());
    /// let info = controller.store(&mut archive, None)?;
    /// assert_eq!(info.bytes, archive.get_ref().len() as u64);
    /// let format = controller.factory().info().document_archive_id();
    /// assert_eq!(info.document_archive_id.as_str(), format);
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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
    /// Saves the plug-in's state of one recording, to put inside the audio file
    /// (`storeAudioSourceToAudioFileChunk`).
    ///
    /// A file that carries it opens with its edits in any host that knows ARA. This crate writes no
    /// file and no XML: `sink` receives the raw archive, which is the chunk's `archiveData` element
    /// before Base64. It is written and flushed as by [`store`](Self::store).
    ///
    /// # What goes in the file
    ///
    /// The entry is in the file's iXML, under `<ARA><audioSources><audioSource>`
    /// (`ARAAudioFileChunks.h`):
    ///
    /// | element | from |
    /// |---|---|
    /// | `documentArchiveID` | [`ChunkInfo::document_archive_id`] (the dictionary key) |
    /// | `openAutomatically` | [`ChunkInfo::open_automatically`] |
    /// | `persistentID` | [`ChunkInfo::persistent_id`] |
    /// | `archiveData` | the bytes in `sink`, Base64 |
    /// | `suggestedPlugIn` | [`FactoryInfo::plug_in_name`](crate::FactoryInfo::plug_in_name), `lowestSupportedVersion` (your choice, as the chunk's author; [`FactoryInfo::version`](crate::FactoryInfo::version) is the plug-in's own), [`manufacturer_name`](crate::FactoryInfo::manufacturer_name), [`information_url`](crate::FactoryInfo::information_url) |
    /// | `createDistinctAudioModification` | yours (the plug-in does not say) |
    ///
    /// # Restoring from a chunk
    ///
    /// Reading a chunk is an ordinary restore. Find the `audioSource` entry whose
    /// `documentArchiveID` the plug-in reads ([`reads_archive`](crate::FactoryInfo::reads_archive);
    /// reading "is unaffected by"
    /// [`supports_storing_audio_file_chunks`](crate::FactoryInfo::supports_storing_audio_file_chunks)).
    /// Decode `archiveData`, create the audio source with its properties set first, and restore the
    /// bytes into it under the entry's `persistentID`. When the entry says `openAutomatically`,
    /// create and restore a modification of it too.
    ///
    /// # Errors
    ///
    /// Returns
    ///
    /// - [`Unsupported`](ErrorKind::Unsupported) if the plug-in cannot write chunks
    ///   ([`supports_storing_audio_file_chunks`](crate::FactoryInfo::supports_storing_audio_file_chunks);
    ///   "Hosts must check" it);
    /// - [`Busy`](ErrorKind::Busy) while a content reader or an edit cycle is open;
    /// - [`NotFound`](ErrorKind::NotFound) for an unknown source;
    /// - [`Io`](ErrorKind::Io) or [`Panicked`](ErrorKind::Panicked) for the stream;
    /// - [`Refused`](ErrorKind::Refused) if the plug-in answered no;
    /// - [`Malformed`](ErrorKind::Malformed) if it answered yes with a missing or invalid
    ///   `documentArchiveID`.
    ///
    /// # Examples
    ///
    /// Saving the chunk of the take, and opening it again as a new source:
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// use std::io::Cursor;
    /// use tutti_ara::RestoreFilter;
    ///
    /// # let main = main_thread();
    /// let mut controller = song(main)?;
    /// let mut data = Cursor::new(Vec::new());
    /// let chunk = controller.store_audio_file_chunk(&mut data, TAKE)?;
    /// assert_eq!(chunk.persistent_id.as_str(), "vocal-take-1");
    /// assert!(controller.factory().info().reads_archive(chunk.document_archive_id.as_str()));
    ///
    /// // In another song, with `data` decoded from the file: here, one this plug-in saved.
    /// let mut other = empty(main);
    /// let mut edit = other.edit()?;
    /// # let properties = take_properties();
    /// edit.create_audio_source(TAKE, &properties)?;
    /// let filter = RestoreFilter::new().with_source(chunk.persistent_id.as_id(), TAKE);
    /// edit.restore(saved_archive(), chunk.document_archive_id.as_id(), Some(&filter))?;
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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
    /// Loads saved state from `source` into the model (`restoreObjectsFromArchive`).
    ///
    /// First build the model again in this edit cycle, then restore, then end the cycle, and only
    /// then make and bind the plug-in instances: "An unarchiving session is conceptually identical
    /// to an editing session". `archive_id` is the [`ArchiveInfo::document_archive_id`] you kept,
    /// by which the plug-in chooses its decoder. Check that the plug-in reads it with
    /// [`reads_archive`](crate::FactoryInfo::reads_archive). The plug-in reads `source` at the
    /// positions it asks for.
    ///
    /// # Order of several restores
    ///
    /// The archive stored with document data is restored last in a cycle. A restore with no filter
    /// may carry document data, so it counts as one that did, and a restore after it in the same
    /// cycle is refused. The header allows more than that.
    ///
    /// # Errors
    ///
    /// Returns
    ///
    /// - [`InvalidInput`](ErrorKind::InvalidInput) if a rule of partial archives is broken (a
    ///   duplicate persistent id, a modification whose source is neither in the filter nor restored
    ///   earlier in the cycle, a restore after one that carried document data);
    /// - [`NotFound`](ErrorKind::NotFound) for an object the controller does not hold;
    /// - [`Busy`](ErrorKind::Busy) while a content reader is open;
    /// - [`Io`](ErrorKind::Io) or [`Panicked`](ErrorKind::Panicked) for the stream;
    /// - [`Refused`](ErrorKind::Refused) if the plug-in could not decode the archive.
    ///
    /// After an error `source` is left wherever the plug-in last read, and the plug-in may have
    /// restored part of the archive.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[allow(dead_code, unused_imports)]
    /// # mod arrangement { include!(concat!(env!("CARGO_MANIFEST_DIR"), "/docs/arrangement.inc")); }
    /// # use arrangement::*;
    /// # let main = main_thread();
    /// let mut controller = song(main)?; // the model, built again
    /// # let format = controller.factory().info().document_archive_id().to_owned();
    /// let mut edit = controller.edit()?;
    /// // `saved_archive` stands for the file you stored, `format` for the id kept beside it.
    /// edit.restore(saved_archive(), PersistentId::new(&format).unwrap(), None)?;
    /// edit.finish();
    /// # Ok::<(), tutti_ara::Error>(())
    /// ```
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
