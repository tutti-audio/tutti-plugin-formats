//! The archive operation in progress and what the plug-in calls back inside it: the app's stream,
//! and the host's archiving controller interface.

use std::ffi::CString;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU8, Ordering};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;
use tutti_units::Normalized;

use super::host_assert;
use crate::controller_state::ControllerState;
use crate::slot::Guarded;
use crate::table::{Handle, Kind};

/// The stream of one archive operation, as the callbacks use it.
pub(super) trait Io: Send {
    fn size(&mut self) -> io::Result<u64>;
    fn read_at(&mut self, position: u64, buffer: &mut [u8]) -> io::Result<()>;
    fn write_at(&mut self, position: u64, buffer: &[u8]) -> io::Result<()>;
}

/// An archive to read.
pub(super) struct ReadIo<'a, R>(pub(super) &'a mut R);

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
pub(super) struct WriteIo<'a, W> {
    pub(super) sink: &'a mut W,
    pub(super) high: u64,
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
            // "any range of bytes that was skipped when writing should be filled with 0 by the
            // host" (`ARAInterface.h`).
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
pub(super) enum Mode {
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

// The plug-in may use an archive ref only during the `store` or `restore` call: "the lifetime is
// implicitly defined" (`ARAInterface.h`). The header names no thread for the reads and writes.
/// The archive operation in progress, if any, as the archiving callbacks reach it.
pub(crate) struct ArchiveSlot {
    /// The operation of the `store` or `restore` in progress, lent to the callbacks (see
    /// [`crate::slot`](#slots)).
    operation: Guarded<Operation>,
    /// The kind of the operation open (`MODE_*`), so that a progress callback, which carries no
    /// archive ref, is accepted only inside the operation the header allows it in.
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
    /// As [`Guarded::open`]: the slot is closed, and `operation` stays valid until
    /// [`close`](Self::close) returns.
    pub(super) unsafe fn open(&self, operation: &Operation) -> u32 {
        self.mode.store(operation.mode.code(), Ordering::Release);
        // SAFETY: the caller keeps `open`'s contract, which is this function's.
        unsafe { self.operation.open(operation) }
    }

    /// Ends the operation, waiting for the callbacks inside; true when one was.
    pub(super) fn close(&self) -> bool {
        self.mode.store(MODE_NONE, Ordering::Release);
        self.operation.close()
    }

    /// Whether the operation open is of `mode`.
    fn is_open_for(&self, mode: Mode) -> bool {
        self.mode.load(Ordering::Acquire) == mode.code()
    }
}

pub(super) enum Failure {
    Io(io::Error),
    Panicked,
}

pub(super) struct Core {
    /// The caller's stream, borrowed for the operation: the slot's protocol ends every use before
    /// the call returns.
    io: *mut dyn Io,
    pub(super) failure: Option<Failure>,
}

// SAFETY: `io` points to a stream that is `Send` (the bound of `store` and `restore`) and is used only while
// the `Mutex` around the core is held.
unsafe impl Send for Core {}

/// One archive operation: what a callback reaches while the slot is open.
pub(super) struct Operation {
    pub(super) mode: Mode,
    size: u64,
    document_id: Option<CString>,
    pub(super) core: Mutex<Core>,
}

impl Operation {
    pub(super) fn new(
        mode: Mode,
        size: u64,
        document_id: Option<CString>,
        io: &mut dyn Io,
    ) -> Self {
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

// ---- the host's archiving callbacks ----

impl ControllerState {
    /// Runs `body` for an archive callback of `mode`: it reaches the operation only while the slot
    /// is live and the ref names its generation; any other callback is late and counted.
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

    /// Runs one use of the app's stream: serialised by `try_lock`, skipped once a failure is
    /// recorded, guarded against a panic of the app's code.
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
