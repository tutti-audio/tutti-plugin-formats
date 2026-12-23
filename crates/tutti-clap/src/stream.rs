//! Private: `clap_ostream` and `clap_istream` over Rust's [`Write`] and [`Read`].
//!
//! The plugin calls the streams from inside `save` or `load`, on the main thread, one call at a time. A
//! Rust I/O error becomes CLAP's `-1` and is kept, with the first failure of the stream, as the source of
//! the operation's `Error`; a panic in the `Write` or `Read` is caught, answers `-1`, and ends the stream
//! (it is a [`Fuse`]). After a failure every later call answers `-1` without reaching the app's value, so a
//! plugin that goes on writing after a `-1` cannot make the app's writer see more.

use std::cell::RefCell;
use std::error::Error as StdError;
use std::ffi::c_void;
use std::fmt;
use std::io::{self, ErrorKind as IoKind, Read, Write};
use std::ptr;
use std::slice;
use std::sync::atomic::{AtomicBool, Ordering};

use clap_sys::stream::{clap_istream, clap_ostream};
use tutti_rt_main_thread::current_thread_id;
use tutti_rt_panic::{Fuse, Fused};

use crate::error::{Error, ErrorKind};
use crate::host_state::HostState;

/// What a panic in the app's `Write` or `Read` said.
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
    /// The plugin broke the stream's rules: a null buffer, or a call from inside the app's own `Write` or
    /// `Read`.
    Misused(&'static str),
}

/// What the two streams share: the first failure, the fuse the app's code runs in, and the plugin's panic
/// count.
struct Core<'a> {
    fuse: Fuse,
    failure: RefCell<Option<Failure>>,
    /// Set when the plugin called the stream from a thread other than the main thread.
    foreign: AtomicBool,
    /// The thread the stream belongs to; 0 is the instance's main thread.
    owner: usize,
    /// The instance's counters; `None` for a stream with no instance (a state converter's).
    host_state: Option<&'a HostState>,
}

impl<'a> Core<'a> {
    fn new(host_state: &'a HostState) -> Self {
        Self {
            fuse: Fuse::new(),
            failure: RefCell::new(None),
            foreign: AtomicBool::new(false),
            owner: 0,
            host_state: Some(host_state),
        }
    }

    /// A core for a stream that belongs to the calling thread, which is not the main thread (a background
    /// save or load).
    #[cfg(feature = "unstable-drafts")]
    fn on_current_thread(host_state: &'a HostState) -> Self {
        Self {
            owner: current_thread_id().get(),
            ..Self::new(host_state)
        }
    }

    /// A core for a stream that belongs to the calling thread and to no plugin instance.
    #[cfg(feature = "unstable-drafts")]
    fn detached() -> Self {
        Self {
            fuse: Fuse::new(),
            failure: RefCell::new(None),
            foreign: AtomicBool::new(false),
            owner: current_thread_id().get(),
            host_state: None,
        }
    }

    /// Whether the calling thread is not the instance's main thread, which is then remembered; it touches
    /// nothing else of the stream.
    fn off_thread(&self) -> bool {
        let off = if self.owner == 0 {
            self.host_state
                .is_some_and(|state| !state.threads.main.is_current())
        } else {
            self.owner != current_thread_id().get()
        };
        if off {
            if let Some(host_state) = self.host_state {
                host_state.refusals.refuse_thread();
            }
            self.foreign.store(true, Ordering::Release);
        }
        off
    }

    /// Records the plugin's misuse of the stream (the first failure stays) and answers CLAP's `-1`.
    fn invalid(&self, what: &'static str) -> i64 {
        self.fail(Failure::Misused(what));
        -1
    }

    fn failed(&self) -> bool {
        self.failure.borrow().is_some()
    }

    /// Keeps `failure` if it is the first.
    fn fail(&self, failure: Failure) {
        let mut slot = self.failure.borrow_mut();
        if slot.is_none() {
            *slot = Some(failure);
        }
    }

    /// Runs the app's code on one stream call: its `io::Result`, with a panic or a failure turned into the
    /// stream's failure and `None`.
    fn run<T>(&self, body: impl FnOnce() -> io::Result<T>) -> Option<T> {
        if self.failed() {
            return None;
        }
        match self.fuse.run(body) {
            Fused::Ran(Ok(value)) => Some(value),
            Fused::Ran(Err(error)) => {
                self.fail(Failure::Io(error));
                None
            }
            Fused::Panicked(payload) | Fused::AlsoPanicked(payload) => {
                if let Some(host_state) = self.host_state {
                    host_state.panics.count();
                }
                self.fail(Failure::Panicked(PanicMessage(
                    payload.message().to_owned(),
                )));
                None
            }
            Fused::Skipped => None,
        }
    }

    /// The end of the operation: the first failure is its error, else `accepted` decides.
    fn finish(
        self,
        call: &'static str,
        accepted: bool,
        reasons: (&'static str, &'static str, &'static str),
    ) -> Result<(), Error> {
        let (io_reason, panic_reason, refused_reason) = reasons;
        if self.foreign.load(Ordering::Acquire) {
            return Err(Error::new(
                ErrorKind::Malformed,
                call,
                "the plugin used the stream from another thread",
            ));
        }
        match self.failure.into_inner() {
            Some(Failure::Io(error)) => {
                Err(Error::with_source(ErrorKind::Io, call, io_reason, error))
            }
            Some(Failure::Misused(what)) => Err(Error::new(ErrorKind::Malformed, call, what)),
            Some(Failure::Panicked(message)) => Err(Error::with_source(
                ErrorKind::Panicked,
                call,
                panic_reason,
                message,
            )),
            None if accepted => Ok(()),
            None => Err(Error::new(ErrorKind::Refused, call, refused_reason)),
        }
    }
}

/// A `clap_ostream` over a [`Write`].
pub(crate) struct OutStream<'a> {
    writer: RefCell<&'a mut dyn Write>,
    core: Core<'a>,
}

impl<'a> OutStream<'a> {
    pub(crate) fn new(writer: &'a mut dyn Write, host_state: &'a HostState) -> Self {
        Self {
            writer: RefCell::new(writer),
            core: Core::new(host_state),
        }
    }

    /// A stream that belongs to the calling thread, which is not the main thread.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn on_current_thread(writer: &'a mut dyn Write, host_state: &'a HostState) -> Self {
        Self {
            writer: RefCell::new(writer),
            core: Core::on_current_thread(host_state),
        }
    }

    /// A stream that belongs to the calling thread and to no plugin instance.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn detached(writer: &'a mut dyn Write) -> Self {
        Self {
            writer: RefCell::new(writer),
            core: Core::detached(),
        }
    }

    /// The C stream: valid while `self` is alive and not moved.
    pub(crate) fn c_stream(&self) -> clap_ostream {
        clap_ostream {
            ctx: ptr_to(self),
            write: Some(write),
        }
    }

    /// Ends `call`, which the plugin answered `accepted` to.
    pub(crate) fn finish(self, call: &'static str, accepted: bool) -> Result<(), Error> {
        self.core.finish(
            call,
            accepted,
            (
                "the writer failed",
                "the writer panicked",
                "the plugin refused it",
            ),
        )
    }

    fn write(&self, buffer: *const c_void, size: u64) -> i64 {
        if self.core.off_thread() {
            return -1;
        }
        if self.core.failed() {
            return -1;
        }
        if size == 0 {
            return 0;
        }
        if buffer.is_null() {
            return self.core.invalid("the plugin wrote from a null buffer");
        }
        let len = clamp(size);
        // SAFETY: the plugin passes a readable buffer of `size` bytes (clap/stream.h); a length past
        // `isize::MAX` is cut to it.
        let bytes = unsafe { slice::from_raw_parts(buffer.cast::<u8>(), len) };
        let Ok(mut writer) = self.writer.try_borrow_mut() else {
            // The plugin called back into the stream from inside the writer.
            return self
                .core
                .invalid("the plugin used the stream from inside the writer");
        };
        let written = self.core.run(|| {
            let n = loop {
                match writer.write(bytes) {
                    Err(e) if e.kind() == IoKind::Interrupted => {}
                    other => break other?,
                }
            };
            match n {
                0 => Err(io::Error::new(
                    IoKind::WriteZero,
                    "the writer accepted no bytes",
                )),
                n if n > len => Err(io::Error::other(
                    "the writer took more bytes than it was given",
                )),
                n => Ok(n),
            }
        });
        written.map_or(-1, |n| n as i64)
    }
}

/// A `clap_istream` over a [`Read`].
pub(crate) struct InStream<'a> {
    reader: RefCell<&'a mut dyn Read>,
    core: Core<'a>,
}

impl<'a> InStream<'a> {
    pub(crate) fn new(reader: &'a mut dyn Read, host_state: &'a HostState) -> Self {
        Self {
            reader: RefCell::new(reader),
            core: Core::new(host_state),
        }
    }

    /// A stream that belongs to the calling thread, which is not the main thread.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn on_current_thread(reader: &'a mut dyn Read, host_state: &'a HostState) -> Self {
        Self {
            reader: RefCell::new(reader),
            core: Core::on_current_thread(host_state),
        }
    }

    /// A stream that belongs to the calling thread and to no plugin instance.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn detached(reader: &'a mut dyn Read) -> Self {
        Self {
            reader: RefCell::new(reader),
            core: Core::detached(),
        }
    }

    /// The C stream: valid while `self` is alive and not moved.
    pub(crate) fn c_stream(&self) -> clap_istream {
        clap_istream {
            ctx: ptr_to(self),
            read: Some(read),
        }
    }

    /// Ends `call`, which the plugin answered `accepted` to.
    pub(crate) fn finish(self, call: &'static str, accepted: bool) -> Result<(), Error> {
        self.core.finish(
            call,
            accepted,
            (
                "the reader failed",
                "the reader panicked",
                "the plugin refused it",
            ),
        )
    }

    fn read(&self, buffer: *mut c_void, size: u64) -> i64 {
        if self.core.off_thread() {
            return -1;
        }
        if self.core.failed() {
            return -1;
        }
        if size == 0 {
            return 0;
        }
        if buffer.is_null() {
            return self.core.invalid("the plugin read into a null buffer");
        }
        // A short read is legal, so the request is cut to what is zeroed here: the app's `Read` is never
        // handed memory the plugin left uninitialised.
        let len = clamp(size).min(READ_CAP);
        // SAFETY: the plugin passes a writable buffer of `size >= len` bytes (clap/stream.h).
        unsafe { ptr::write_bytes(buffer.cast::<u8>(), 0, len) };
        // SAFETY: the `len` bytes are initialised and writable, and nothing else reaches them during the call.
        let bytes = unsafe { slice::from_raw_parts_mut(buffer.cast::<u8>(), len) };
        let Ok(mut reader) = self.reader.try_borrow_mut() else {
            return self
                .core
                .invalid("the plugin used the stream from inside the reader");
        };
        let read = self.core.run(|| {
            let n = loop {
                match reader.read(bytes) {
                    Err(e) if e.kind() == IoKind::Interrupted => {}
                    other => break other?,
                }
            };
            if n > len {
                return Err(io::Error::other(
                    "the reader gave more bytes than there was room for",
                ));
            }
            Ok(n)
        });
        read.map_or(-1, |n| n as i64)
    }
}

/// The most one `read` of the app's `Read` is asked for: the part of the plugin's buffer that is zeroed first.
const READ_CAP: usize = 64 * 1024;

/// A byte count CLAP gives as `u64`, as the largest slice Rust allows.
fn clamp(size: u64) -> usize {
    usize::try_from(size).map_or(isize::MAX as usize, |n| n.min(isize::MAX as usize))
}

fn ptr_to<T>(stream: &T) -> *mut c_void {
    std::ptr::from_ref(stream).cast_mut().cast()
}

/// The stream behind a `ctx` this module made.
///
/// # Safety
///
/// `ctx` is the `ctx` of a stream from `c_stream`, whose `T` is alive.
unsafe fn from_ctx<'x, T>(ctx: *mut c_void) -> Option<&'x T> {
    // SAFETY: by the caller's contract; only shared references are made, the mutable parts are `RefCell`s.
    unsafe { ctx.cast::<T>().as_ref() }
}

unsafe extern "C" fn write(stream: *const clap_ostream, buffer: *const c_void, size: u64) -> i64 {
    // SAFETY: the plugin passes the stream it was given.
    let Some(stream) = (unsafe { stream.as_ref() }) else {
        return -1;
    };
    // SAFETY: its `ctx` is the `OutStream` of the `save` call that is running; its lifetime parameter is
    // only that of the borrowed writer, which outlives the call.
    match unsafe { from_ctx::<OutStream<'static>>(stream.ctx) } {
        Some(out) => out.write(buffer, size),
        None => -1,
    }
}

unsafe extern "C" fn read(stream: *const clap_istream, buffer: *mut c_void, size: u64) -> i64 {
    // SAFETY: the plugin passes the stream it was given.
    let Some(stream) = (unsafe { stream.as_ref() }) else {
        return -1;
    };
    // SAFETY: its `ctx` is the `InStream` of the `load` call that is running (see `write`).
    match unsafe { from_ctx::<InStream<'static>>(stream.ctx) } {
        Some(input) => input.read(buffer, size),
        None => -1,
    }
}
