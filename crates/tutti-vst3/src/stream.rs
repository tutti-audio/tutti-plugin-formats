use std::error::Error as StdError;
use std::ffi::c_void;
use std::fmt;
use std::io::{BufRead, Cursor, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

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
use crate::error::{Call, Error, ErrorKind};
use crate::ext::state::{MAX_BLOB_LEN, StateContext};
use crate::host_state::HostState;
use crate::parking::{Fate, LentClass, retire, standing};
use crate::text;

#[derive(Debug)]
pub(crate) struct PanicMessage(pub(crate) String);

impl fmt::Display for PanicMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "panicked: {}", self.0)
    }
}

impl StdError for PanicMessage {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    /// The plugin writes.
    Save,
    /// The plugin reads.
    Load,
}

struct Core {
    live: AtomicBool,
    foreign: AtomicBool,
    /// How the plugin first misused the stream; read without a lock by every call.
    failure: OnceLock<&'static str>,
    /// The blob, in memory: the plugin never reaches the caller's reader or writer.
    io: Mutex<Cursor<Vec<u8>>>,
    direction: Direction,
    /// The only thread the stream answers on, whether or not an instance's counters watch it.
    main: MainThreadId,
    host_state: Option<Arc<HostState>>,
}

impl Core {
    fn fail(&self, what: &'static str) {
        // The first failure is the one kept.
        let _ = self.failure.set(what);
    }

    /// Whether the call is refused: the stream ended, the caller is not on the main thread, or it
    /// failed. Lock-free: a plugin's other thread never waits on the main thread's bookkeeping.
    fn refused(&self) -> bool {
        if !self.live.load(Ordering::Acquire) {
            return true;
        }
        if !self.main.is_current() {
            if let Some(host_state) = &self.host_state {
                host_state.refuse_thread();
            }
            self.foreign.store(true, Ordering::Release);
            return true;
        }
        self.failure.get().is_some()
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

impl LentClass for Stream<Plain> {}

impl LentClass for Stream<Contextual> {
    fn others(&self) -> Fate {
        standing(&self.context.attributes)
    }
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
        let core = self.core();
        if core.direction != Direction::Load {
            core.fail("the plugin read from a stream it saves into");
            return kNotImplemented;
        }
        let Ok(wanted) = usize::try_from(num_bytes) else {
            core.fail("the plugin read a negative byte count");
            return kInvalidArgument;
        };
        if buffer.is_null() && wanted > 0 {
            core.fail("the plugin read into a null buffer");
            return kInvalidArgument;
        }
        let mut io = core.io.lock();
        // A cursor over memory: empty at and past the end, and never an error.
        let rest = io.fill_buf().unwrap_or_default();
        let done = wanted.min(rest.len());
        if done > 0 {
            // SAFETY: `buffer` has `wanted >= done` bytes of room, and `rest` holds `done`.
            unsafe { std::ptr::copy_nonoverlapping(rest.as_ptr(), buffer.cast::<u8>(), done) };
        }
        io.consume(done);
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
        let core = self.core();
        if core.direction != Direction::Save {
            core.fail("the plugin wrote to a stream it loads from");
            return kNotImplemented;
        }
        let Ok(len) = usize::try_from(num_bytes) else {
            core.fail("the plugin wrote a negative byte count");
            return kInvalidArgument;
        };
        if buffer.is_null() && len > 0 {
            core.fail("the plugin wrote from a null buffer");
            return kInvalidArgument;
        }
        // A write of no bytes does nothing: the cursor would pad the blob up to its position.
        if len > 0 {
            let mut io = core.io.lock();
            // Checked before the write: the cursor allocates everything up to its position.
            let end = io.position().checked_add(len as u64);
            if end.is_none_or(|end| end > MAX_BLOB_LEN as u64) {
                core.fail("the plugin wrote past MAX_BLOB_LEN bytes");
                return kResultFalse;
            }
            // SAFETY: `buffer` is non-null and holds `len` readable bytes.
            let bytes = unsafe { std::slice::from_raw_parts(buffer.cast::<u8>(), len) };
            if io.write_all(bytes).is_err() {
                return kResultFalse;
            }
        }
        if !num_written.is_null() {
            // SAFETY: non-null, the plugin's.
            unsafe { num_written.write(count(len)) };
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let core = self.core();
        if core.refused() {
            return kResultFalse;
        }
        let mut io = core.io.lock();
        let from = match mode {
            0 => 0,
            1 => io.position(),
            2 => io.get_ref().len() as u64,
            _ => return kInvalidArgument,
        };
        // Before the blob's start is refused and moves nothing.
        let Some(at) = from.checked_add_signed(pos) else {
            return kInvalidArgument;
        };
        io.set_position(at);
        if !result.is_null() {
            // SAFETY: non-null, the plugin's.
            unsafe { result.write(i64::try_from(at).unwrap_or(i64::MAX)) };
        }
        kResultOk
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        let core = self.core();
        if pos.is_null() {
            return kInvalidArgument;
        }
        if core.refused() {
            return kResultFalse;
        }
        let at = core.io.lock().position();
        // SAFETY: non-null, the plugin's.
        unsafe { pos.write(i64::try_from(at).unwrap_or(i64::MAX)) };
        kResultOk
    }
}

impl<X: Send + Sync + 'static> ISizeableStreamTrait for Stream<X> {
    unsafe fn getStreamSize(&self, size: *mut int64) -> tresult {
        if self.core().refused() || size.is_null() {
            return kResultFalse;
        }
        let end = self.core().io.lock().get_ref().len();
        // SAFETY: non-null, the plugin's.
        unsafe { size.write(i64::try_from(end).unwrap_or(i64::MAX)) };
        kResultOk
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
        bytes: Vec<u8>,
        direction: Direction,
        main: MainThreadId,
        host_state: Option<Arc<HostState>>,
        context: Option<&StateContext>,
    ) -> Self {
        let core = Arc::new(Core {
            live: AtomicBool::new(true),
            foreign: AtomicBool::new(false),
            failure: OnceLock::new(),
            io: Mutex::new_initialized(Cursor::new(bytes)),
            direction,
            main,
            host_state: host_state.clone(),
        });
        let lot = host_state.as_ref().map(|s| &s.lot);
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
                        let (own, ended) = Own::lent(host_state.as_ref());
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

    /// A stream the plugin writes into; [`finish`](Self::finish) returns what it wrote.
    pub(crate) fn writer(
        main: MainThreadId,
        host_state: Option<Arc<HostState>>,
        context: Option<&StateContext>,
    ) -> Self {
        Self::new(Vec::new(), Direction::Save, main, host_state, context)
    }

    /// A stream the plugin reads `bytes` from; [`finish`](Self::finish) returns them.
    pub(crate) fn reader(
        bytes: Vec<u8>,
        main: MainThreadId,
        host_state: Option<Arc<HostState>>,
        context: Option<&StateContext>,
    ) -> Self {
        Self::new(bytes, Direction::Load, main, host_state, context)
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

    /// Makes the stream inert, takes its bytes, and makes the context's attribute list answer
    /// refusals.
    fn end(&self) -> Vec<u8> {
        self.core.live.store(false, Ordering::Release);
        self.ended.store(true, Ordering::Release);
        std::mem::take(&mut *self.core.io.lock()).into_inner()
    }

    /// Ends the stream and returns its bytes, or how the plugin misused it.
    pub(crate) fn finish(self, operation: Call) -> Result<Vec<u8>, Error> {
        let bytes = self.end();
        if self.core.foreign.load(Ordering::Acquire) {
            return Err(Error::new(
                operation,
                ErrorKind::Malformed,
                "the plugin used the stream from another thread",
            ));
        }
        match self.core.failure.get() {
            Some(what) => Err(Error::new(operation, ErrorKind::Malformed, what)),
            None => Ok(bytes),
        }
    }
}

/// Parks the stream (inert) in the plugin's lot; it is never freed while the module lives, nor
/// while the plugin holds a count on it.
///
/// The count cannot say who holds a reference (one stray `release` cancels another part's `addRef`,
/// and a thread of the plugin may be inside a call), so it only chooses: at the owner's count (also
/// for its attribute list), the next call of its kind takes the stream back; above it, it is kept
/// and never reused.
impl Drop for StreamHandle {
    fn drop(&mut self) {
        drop(self.end());
        let lot = self.core.host_state.as_ref().map(|s| Arc::clone(&s.lot));
        match self.object.take() {
            Some(Object::Plain(o)) => retire(lot.as_deref(), o),
            Some(Object::Contextual(o)) => retire(lot.as_deref(), o),
            None => {}
        }
    }
}

/// Reads `reader` to its end, under a panic guard, up to `limit` bytes: an I/O error is
/// [`ErrorKind::Io`] with the error as its source, a panic is [`ErrorKind::Panicked`], more than
/// `limit` bytes is [`ErrorKind::InvalidInput`].
pub(crate) fn read_all(
    reader: &mut dyn Read,
    limit: usize,
    operation: Call,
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

/// Writes `bytes` to `writer`, under a panic guard: an I/O error is [`ErrorKind::Io`] with the
/// error as its source, a panic is [`ErrorKind::Panicked`].
pub(crate) fn write_all(
    writer: &mut dyn Write,
    bytes: &[u8],
    operation: Call,
    reasons: (&'static str, &'static str, &'static str),
) -> Result<(), Error> {
    match Fuse::new().run(|| writer.write_all(bytes)) {
        Fused::Ran(Ok(())) => Ok(()),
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
