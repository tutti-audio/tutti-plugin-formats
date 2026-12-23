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
