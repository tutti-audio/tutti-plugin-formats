//! `ibstream.h` and `ivstattributes.h` (`IStreamAttributes`): the stream a plugin saves its state into and
//! loads it from.
//!
//! The streams are private: [`PluginState`](crate::ext::state::PluginState) builds an `IBStream` over the
//! caller's value for the length of one call, with an optional
//! [`StateContext`](crate::ext::state::StateContext) that makes it answer `IStreamAttributes`.
//!
//! # The stream
//!
//! An `IBStream` is a heap COM object, a [`PinnedWrapper`]: the plugin gets a pointer for one call, and no
//! count frees it under the binding (a plugin that releases the stream it was lent once too often is
//! harmless). It is built over a borrowed reader or writer whose lifetime is erased and guarded by a live flag:
//! when the call returns, the stream is inert and every later call answers `kResultFalse` without touching the
//! (dropped) value. When the handle drops the object is freed if its count was never touched (the plugin only
//! called it); a plugin that did touch it (`addRef`, a successful `queryInterface`, a `release` it did not
//! own) may hold a reference, so the small inert object is parked in the plugin's lot (see
//! [`Plugin::parked_objects`](crate::plugin::Plugin::parked_objects)). When its count is back at the host's own
//! the next stream of its kind takes it back and re-arms it; when the plugin still holds it, it is never
//! reused. The module frees what is parked after its library is unloaded.
//!
//! A Rust I/O error of the app's `read`, `write` or `seek` becomes `kResultFalse` and is kept, as the first
//! failure of the stream, as the source of the operation's [`Error`]; `Interrupted` is retried; a panic in the
//! app's code is caught, answers `kResultFalse` and ends the stream; after a failure every later call fails
//! without reaching the app's value. A plugin that uses the stream from another thread, passes it a negative
//! count or a null buffer, calls it from inside the writer, reads a write stream or writes a read stream
//! breaks the contract: the operation fails with [`ErrorKind::Malformed`]. `setStreamSize` answers
//! `kResultFalse`: a `Write + Seek` cannot resize. The app's `Read` is given zeroed buffers, never the
//! plugin's memory.
//!
//! # Positions
//!
//! A blob's stream is its own: every position the plugin sees (`seek`, `tell`, `getStreamSize`) is relative
//! to where the blob starts, which is where the caller's `Write + Seek` stood when the call began. A plugin
//! that seeks to 0 to patch the header it wrote cannot reach the caller's bytes before the blob. The readings
//! follow the SDK's `MemoryStream` (`public.sdk/source/common/memorystream.cpp`): a seek past the end is
//! allowed (`seek`, lines 134-158: the cursor is not clamped to the size; a write then extends the stream and a
//! read answers 0 bytes, `read` lines 61-98); `tell` with a null pointer answers `kInvalidArgument` (`tell`,
//! lines 160-167); a null `result` of `seek` is allowed. A seek to before the start is a case the SDK leaves
//! undefined (its cursor goes negative and a later read copies from before the buffer): here it answers
//! `kInvalidArgument`, leaves the position where it was, and the stream stays usable: it is not a failure of
//! the operation. An unknown seek mode answers `kInvalidArgument` too (the SDK ignores it).
//!
//! [`Error`]: crate::Error
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed

use std::error::Error as StdError;
use std::ffi::c_void;
use std::fmt;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadId;
use tutti_rt_panic::{Fuse, Fused};
use tutti_vst3_sys::Steinberg::Vst::{
    IAttributeList, IStreamAttributes, IStreamAttributesTrait, String128,
};
use tutti_vst3_sys::Steinberg::{
    IBStream, IBStreamTrait, ISizeableStream, ISizeableStreamTrait, int32, int64, kInvalidArgument,
    kNotImplemented, kResultFalse, kResultOk, tresult,
};
use tutti_vst3_sys::{Class, PinnedWrapper};

use crate::callbacks::{Attributes, Own};
use crate::error::{Error, ErrorKind, Operation};
use crate::ext::state::StateContext;
use crate::parking::{retire, standing};
use crate::shared::Shared;
use crate::text;

/// A reader or writer the stream was built over.
pub(crate) trait WriteSeek: Write + Seek {}
impl<T: Write + Seek + ?Sized> WriteSeek for T {}
pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek + ?Sized> ReadSeek for T {}

enum Target {
    Write(*mut (dyn WriteSeek + 'static)),
    Read(*mut (dyn ReadSeek + 'static)),
    Ended,
}

// SAFETY: the pointers are dereferenced only under the `io` lock and only while `live` is set, which the
// owning `StreamHandle` clears before the borrowed value goes away, on the thread that made the stream.
unsafe impl Send for Target {}

impl Target {
    /// The value's `Seek`.
    fn seeker(&mut self) -> io::Result<&mut dyn Seek> {
        match self {
            // SAFETY: live (the caller holds the `io` lock and saw `live`); the pointer is the borrowed value.
            Target::Write(w) => Ok(unsafe { &mut **w }),
            // SAFETY: as above.
            Target::Read(r) => Ok(unsafe { &mut **r }),
            Target::Ended => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        }
    }
}

#[derive(Debug)]
pub(crate) struct PanicMessage(pub(crate) String);

impl fmt::Display for PanicMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "panicked: {}", self.0)
    }
}

impl StdError for PanicMessage {}

enum Failure {
    Io(io::Error),
    Panicked(PanicMessage),
    Misused(&'static str),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// The plugin writes, the app's `Write` takes it.
    Save,
    /// The plugin reads, the app's `Read` gives it.
    Load,
}

struct Core {
    fuse: Fuse,
    live: AtomicBool,
    foreign: AtomicBool,
    /// Set with the first failure; read first, without a lock, by every call.
    failed: AtomicBool,
    failure: Mutex<Option<Failure>>,
    io: Mutex<Target>,
    direction: Direction,
    /// Where the blob starts in the app's value; every position the plugin sees is relative to it.
    base: u64,
    /// The only thread the stream answers on, whether or not an instance's counters watch it.
    main: MainThreadId,
    shared: Option<Arc<Shared>>,
}

/// Where a seek lands: relative to the blob, or before its start.
enum Landed {
    At(u64),
    BeforeStart,
}

fn retry<T>(mut call: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match call() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

impl Core {
    fn fail(&self, failure: Failure) {
        let mut slot = self.failure.lock();
        if slot.is_none() {
            *slot = Some(failure);
            self.failed.store(true, Ordering::Release);
        }
    }

    /// Whether the call is refused: the stream ended, the caller is not on the main thread, or it failed.
    /// Lock-free: a plugin's other thread never waits on the main thread's bookkeeping.
    fn refused(&self) -> bool {
        if !self.live.load(Ordering::Acquire) {
            return true;
        }
        if !self.main.is_current() {
            if let Some(shared) = &self.shared {
                shared.refuse_thread();
            }
            self.foreign.store(true, Ordering::Release);
            return true;
        }
        self.failed.load(Ordering::Acquire)
    }

    /// Runs `body` over the app's value; `None` on a failure (kept), a panic (kept, counted) or a
    /// re-entrant call (kept as misuse).
    fn with_io<T>(&self, body: impl FnOnce(&mut Target) -> io::Result<T>) -> Option<T> {
        let Some(mut target) = self.io.try_lock() else {
            self.fail(Failure::Misused(
                "the plugin called the stream from inside the stream",
            ));
            return None;
        };
        match self.fuse.run(|| body(&mut target)) {
            Fused::Ran(Ok(value)) => Some(value),
            Fused::Ran(Err(error)) => {
                self.fail(Failure::Io(error));
                None
            }
            Fused::Panicked(payload) | Fused::AlsoPanicked(payload) => {
                if let Some(shared) = &self.shared {
                    shared.count_panic();
                }
                self.fail(Failure::Panicked(PanicMessage(
                    payload.message().to_owned(),
                )));
                None
            }
            Fused::Skipped => None,
        }
    }

    /// Moves to `pos` from `mode` (0 start of the blob, 1 here, 2 end of the value), relative to the blob.
    fn seek_relative(&self, target: &mut Target, pos: i64, mode: i32) -> io::Result<Landed> {
        let base = i128::from(self.base);
        let s = target.seeker()?;
        let here = s.stream_position()?;
        let wanted = match mode {
            0 => base + i128::from(pos),
            1 => i128::from(here) + i128::from(pos),
            _ => i128::from(s.seek(SeekFrom::End(0))?) + i128::from(pos),
        };
        let wanted = u64::try_from(wanted).ok().filter(|&w| w >= self.base);
        let Some(wanted) = wanted else {
            s.seek(SeekFrom::Start(here))?;
            return Ok(Landed::BeforeStart);
        };
        let at = s.seek(SeekFrom::Start(wanted))?;
        Ok(Landed::At(at - self.base))
    }
}

/// The stream object. `X` is what a context adds: nothing, or the `IStreamAttributes` answers.
struct Stream<X> {
    /// The call the stream serves: replaced when a parked stream is taken back for the next call.
    core: Mutex<Arc<Core>>,
    context: X,
}

impl<X> Stream<X> {
    fn core(&self) -> Arc<Core> {
        Arc::clone(&self.core.lock())
    }
}

/// A stream with no context: it does not answer `IStreamAttributes`.
struct Plain;

/// A stream with a context: its `IStreamAttributes` answers.
struct Contextual {
    file_stem: Mutex<Option<String128>>,
    attributes: PinnedWrapper<Attributes>,
    /// Ends the attribute list with the call.
    ended: Arc<AtomicBool>,
}

impl Class for Stream<Plain> {
    type Interfaces = (IBStream, ISizeableStream);
}

impl Class for Stream<Contextual> {
    type Interfaces = (IBStream, ISizeableStream, IStreamAttributes);
}

impl IStreamAttributesTrait for Stream<Contextual> {
    unsafe fn getFileName(&self, name: *mut String128) -> tresult {
        if self.core().refused() || name.is_null() {
            return kResultFalse;
        }
        match *self.context.file_stem.lock() {
            Some(file_stem) => {
                // SAFETY: non-null, the plugin's `String128`.
                unsafe { name.write(file_stem) };
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        if self.core().refused() {
            return std::ptr::null_mut();
        }
        self.context
            .attributes
            .as_com_ref::<IAttributeList>()
            .map_or(std::ptr::null_mut(), |r| r.as_ptr())
    }
}

fn count(n: usize) -> int32 {
    int32::try_from(n).unwrap_or(int32::MAX)
}

impl<X: Send + Sync + 'static> IBStreamTrait for Stream<X> {
    unsafe fn read(&self, buffer: *mut c_void, num_bytes: int32, num_read: *mut int32) -> tresult {
        if !num_read.is_null() {
            // SAFETY: non-null, the plugin's.
            unsafe { num_read.write(0) };
        }
        if self.core().refused() {
            return kResultFalse;
        }
        if self.core().direction != Direction::Load {
            self.core().fail(Failure::Misused(
                "the plugin read from a stream it saves into",
            ));
            return kNotImplemented;
        }
        let Ok(wanted) = usize::try_from(num_bytes) else {
            self.core()
                .fail(Failure::Misused("the plugin read a negative byte count"));
            return kInvalidArgument;
        };
        if buffer.is_null() && wanted > 0 {
            self.core()
                .fail(Failure::Misused("the plugin read into a null buffer"));
            return kInvalidArgument;
        }
        let mut done = 0usize;
        let mut chunk = [0u8; 4096];
        while done < wanted {
            let n = (wanted - done).min(chunk.len());
            let got = self.core().with_io(|t| match t {
                // SAFETY: live; the pointer is the borrowed reader.
                Target::Read(r) => retry(|| unsafe { (**r).read(&mut chunk[..n]) }),
                _ => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            });
            let Some(got) = got else { return kResultFalse };
            // A reader that reports more than it was asked for is clamped: the plugin's buffer has `n` bytes.
            let got = got.min(n);
            if got == 0 {
                break;
            }
            // SAFETY: `buffer` has `wanted` bytes of room; `done + got <= wanted`.
            unsafe {
                std::ptr::copy_nonoverlapping(chunk.as_ptr(), buffer.cast::<u8>().add(done), got)
            };
            done += got;
        }
        if !num_read.is_null() {
            // SAFETY: non-null, the plugin's.
            unsafe { num_read.write(count(done)) };
        }
        kResultOk
    }

    unsafe fn write(
        &self,
        buffer: *mut c_void,
        num_bytes: int32,
        num_written: *mut int32,
    ) -> tresult {
        if !num_written.is_null() {
            // SAFETY: non-null, the plugin's.
            unsafe { num_written.write(0) };
        }
        if self.core().refused() {
            return kResultFalse;
        }
        if self.core().direction != Direction::Save {
            self.core().fail(Failure::Misused(
                "the plugin wrote to a stream it loads from",
            ));
            return kNotImplemented;
        }
        let Ok(len) = usize::try_from(num_bytes) else {
            self.core()
                .fail(Failure::Misused("the plugin wrote a negative byte count"));
            return kInvalidArgument;
        };
        if buffer.is_null() && len > 0 {
            self.core()
                .fail(Failure::Misused("the plugin wrote from a null buffer"));
            return kInvalidArgument;
        }
        let mut done = 0usize;
        while done < len {
            // SAFETY: `buffer` holds `len` readable bytes.
            let src =
                unsafe { std::slice::from_raw_parts(buffer.cast::<u8>().add(done), len - done) };
            let wrote = self.core().with_io(|t| match t {
                // SAFETY: live; the pointer is the borrowed writer.
                Target::Write(w) => retry(|| unsafe { (**w).write(src) }),
                _ => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            });
            let Some(wrote) = wrote else {
                return kResultFalse;
            };
            if wrote == 0 {
                self.core()
                    .fail(Failure::Io(io::Error::from(io::ErrorKind::WriteZero)));
                return kResultFalse;
            }
            // A writer that reports more than it was given is clamped.
            done += wrote.min(len - done);
        }
        if !num_written.is_null() {
            // SAFETY: non-null, the plugin's.
            unsafe { num_written.write(count(done)) };
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        if self.core().refused() {
            return kResultFalse;
        }
        if !(0..=2).contains(&mode) {
            return kInvalidArgument;
        }
        let landed = self
            .core()
            .with_io(|t| self.core().seek_relative(t, pos, mode));
        match landed {
            Some(Landed::At(at)) => {
                if !result.is_null() {
                    // SAFETY: non-null, the plugin's.
                    unsafe { result.write(i64::try_from(at).unwrap_or(i64::MAX)) };
                }
                kResultOk
            }
            Some(Landed::BeforeStart) => kInvalidArgument,
            None => kResultFalse,
        }
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        if self.core().refused() {
            return kResultFalse;
        }
        let at = self.core().with_io(|t| {
            Ok(t.seeker()?
                .stream_position()?
                .saturating_sub(self.core().base))
        });
        match at {
            Some(at) => {
                // SAFETY: non-null, the plugin's.
                unsafe { pos.write(i64::try_from(at).unwrap_or(i64::MAX)) };
                kResultOk
            }
            None => kResultFalse,
        }
    }
}

impl<X: Send + Sync + 'static> ISizeableStreamTrait for Stream<X> {
    unsafe fn getStreamSize(&self, size: *mut int64) -> tresult {
        if self.core().refused() || size.is_null() {
            return kResultFalse;
        }
        let end = self.core().with_io(|t| {
            let s = t.seeker()?;
            let here = s.stream_position()?;
            let end = s.seek(SeekFrom::End(0))?;
            s.seek(SeekFrom::Start(here))?;
            Ok(end.saturating_sub(self.core().base))
        });
        match end {
            Some(end) => {
                // SAFETY: non-null, the plugin's.
                unsafe { size.write(i64::try_from(end).unwrap_or(i64::MAX)) };
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn setStreamSize(&self, _size: int64) -> tresult {
        kResultFalse
    }
}

/// The stream object, plain or with a context.
enum Object {
    Plain(PinnedWrapper<Stream<Plain>>),
    Contextual(PinnedWrapper<Stream<Contextual>>),
}

/// A stream the binding owns for the length of one call.
pub(crate) struct StreamHandle {
    core: Arc<Core>,
    object: Option<Object>,
    /// Ends the context's attribute list with the stream.
    ended: Arc<AtomicBool>,
}

impl StreamHandle {
    fn new(
        mut target: Target,
        direction: Direction,
        main: MainThreadId,
        shared: Option<Arc<Shared>>,
        context: Option<&StateContext>,
    ) -> Self {
        let (base, failure) = match target.seeker().and_then(|s| s.stream_position()) {
            Ok(base) => (base, None),
            Err(error) => (0, Some(Failure::Io(error))),
        };
        let core = Arc::new(Core {
            fuse: Fuse::new(),
            live: AtomicBool::new(true),
            foreign: AtomicBool::new(false),
            failed: AtomicBool::new(failure.is_some()),
            failure: Mutex::new_initialized(failure),
            io: Mutex::new_initialized(target),
            direction,
            base,
            main,
            shared: shared.clone(),
        });
        let lot = shared.as_ref().map(|s| s.lot());
        let (object, ended) = match context {
            None => {
                let object = match lot.and_then(|l| l.take::<PinnedWrapper<Stream<Plain>>>()) {
                    Some(parked) => {
                        *parked.core.lock() = Arc::clone(&core);
                        parked
                    }
                    None => PinnedWrapper::new(Stream {
                        core: Mutex::new_initialized(Arc::clone(&core)),
                        context: Plain,
                    }),
                };
                (Object::Plain(object), Arc::new(AtomicBool::new(false)))
            }
            Some(context) => {
                let file_stem = context.file_stem.as_deref().map(text::to_string128);
                let items = context.items();
                let object = match lot.and_then(|l| l.take::<PinnedWrapper<Stream<Contextual>>>()) {
                    Some(parked) => {
                        // Re-armed in the order a plugin cannot see: the content first, then the flag
                        // that lets the attribute list answer, then the core that lets the stream answer.
                        parked.context.attributes.replace(items);
                        *parked.context.file_stem.lock() = file_stem;
                        parked.context.ended.store(false, Ordering::Release);
                        *parked.core.lock() = Arc::clone(&core);
                        parked
                    }
                    None => {
                        let (own, ended) = Own::lent(shared.as_ref());
                        let attributes = PinnedWrapper::new(Attributes::new(own));
                        for (key, item) in items {
                            attributes.insert(key, item);
                        }
                        PinnedWrapper::new(Stream {
                            core: Mutex::new_initialized(Arc::clone(&core)),
                            context: Contextual {
                                file_stem: Mutex::new_initialized(file_stem),
                                attributes,
                                ended,
                            },
                        })
                    }
                };
                let ended = Arc::clone(&object.context.ended);
                (Object::Contextual(object), ended)
            }
        };
        Self {
            core,
            object: Some(object),
            ended,
        }
    }

    /// A stream the plugin writes into.
    pub(crate) fn writer(
        writer: &mut (dyn WriteSeek + '_),
        main: MainThreadId,
        shared: Option<Arc<Shared>>,
        context: Option<&StateContext>,
    ) -> Self {
        let ptr: *mut (dyn WriteSeek + '_) = writer;
        // SAFETY: the lifetime is erased; the pointer is used only while `live` is set, and `finish` (or
        // drop) clears it before `writer`'s borrow ends.
        let ptr: *mut (dyn WriteSeek + 'static) = unsafe { std::mem::transmute(ptr) };
        Self::new(Target::Write(ptr), Direction::Save, main, shared, context)
    }

    /// A stream the plugin reads from.
    pub(crate) fn reader(
        reader: &mut (dyn ReadSeek + '_),
        main: MainThreadId,
        shared: Option<Arc<Shared>>,
        context: Option<&StateContext>,
    ) -> Self {
        let ptr: *mut (dyn ReadSeek + '_) = reader;
        // SAFETY: as in `writer`.
        let ptr: *mut (dyn ReadSeek + 'static) = unsafe { std::mem::transmute(ptr) };
        Self::new(Target::Read(ptr), Direction::Load, main, shared, context)
    }

    /// The `IBStream` the plugin is given; valid while the handle lives.
    pub(crate) fn as_ptr(&self) -> *mut IBStream {
        match &self.object {
            Some(Object::Plain(o)) => o.as_com_ref::<IBStream>().map(|r| r.as_ptr()),
            Some(Object::Contextual(o)) => o.as_com_ref::<IBStream>().map(|r| r.as_ptr()),
            None => None,
        }
        .unwrap_or(std::ptr::null_mut())
    }

    /// Makes the stream inert: no call reaches the app's value, and the context's attribute list answers
    /// refusals.
    fn end(&self) {
        self.core.live.store(false, Ordering::Release);
        self.ended.store(true, Ordering::Release);
        // The lock waits for a call another thread has in flight, so the borrow the stream was built over ends
        // only after the last of them (`with_io` never waits on the handle, so this cannot deadlock).
        *self.core.io.lock() = Target::Ended;
    }

    /// Ends the stream (it becomes inert) and reads its verdict: the first failure is the error, else
    /// `accepted` decides.
    pub(crate) fn finish(
        self,
        operation: Operation,
        accepted: bool,
        reasons: (&'static str, &'static str, &'static str),
    ) -> Result<(), Error> {
        self.end();
        let (io_reason, panic_reason, refused_reason) = reasons;
        if self.core.foreign.load(Ordering::Acquire) {
            return Err(Error::new(
                operation,
                ErrorKind::Malformed,
                "the plugin used the stream from another thread",
            ));
        }
        match self.core.failure.lock().take() {
            Some(Failure::Io(error)) => Err(Error::with_source(
                operation,
                ErrorKind::Io,
                io_reason,
                error,
            )),
            Some(Failure::Misused(what)) => Err(Error::new(operation, ErrorKind::Malformed, what)),
            Some(Failure::Panicked(m)) => Err(Error::with_source(
                operation,
                ErrorKind::Panicked,
                panic_reason,
                m,
            )),
            None if accepted => Ok(()),
            None => Err(Error::new(operation, ErrorKind::Refused, refused_reason)),
        }
    }
}

/// Frees the stream if no plugin can still hold it, and parks it (inert) if one may.
///
/// The count cannot say who holds a reference (one stray `release` cancels another part's `addRef`), so it
/// decides nothing: an object whose count was ever touched, or whose attribute list's was, is parked in the
/// plugin's lot and the next call of its kind takes it back. A plugin that only called the stream, as the COM
/// rules allow for an object lent for one call, parks nothing.
impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.end();
        let lot = self.core.shared.as_ref().map(|s| Arc::clone(s.lot()));
        match self.object.take() {
            Some(Object::Plain(o)) => {
                let fate = standing(&o);
                retire(lot.as_deref(), o, fate);
            }
            Some(Object::Contextual(o)) => {
                let fate = standing(&o).and(standing(&o.context.attributes));
                retire(lot.as_deref(), o, fate);
            }
            None => {}
        }
    }
}

/// Reads `reader` to its end, under a panic guard, up to `limit` bytes: an I/O error is [`ErrorKind::Io`] with
/// the error as its source, a panic is [`ErrorKind::Panicked`], more than `limit` bytes is
/// [`ErrorKind::InvalidInput`].
pub(crate) fn read_all(
    reader: &mut dyn Read,
    limit: usize,
    operation: Operation,
    reasons: (&'static str, &'static str, &'static str),
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let wanted = limit as u64 + 1;
    match Fuse::new().run(|| reader.take(wanted).read_to_end(&mut bytes)) {
        Fused::Ran(Ok(_)) if bytes.len() > limit => {
            Err(Error::new(operation, ErrorKind::InvalidInput, reasons.2))
        }
        Fused::Ran(Ok(_)) => Ok(bytes),
        Fused::Ran(Err(error)) => Err(Error::with_source(
            operation,
            ErrorKind::Io,
            reasons.0,
            error,
        )),
        Fused::Panicked(payload) | Fused::AlsoPanicked(payload) => Err(Error::with_source(
            operation,
            ErrorKind::Panicked,
            reasons.1,
            PanicMessage(payload.message().to_owned()),
        )),
        Fused::Skipped => Err(Error::new(operation, ErrorKind::Panicked, reasons.1)),
    }
}
