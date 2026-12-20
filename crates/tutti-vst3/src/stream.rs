//! `ibstream.h`, `ivstattributes.h` (`IStreamAttributes`) and `vstpresetkeys.h`: the stream a plugin saves its
//! state into and loads it from, and the context that says what the state is for.
//!
//! The streams themselves are private: [`PluginState`](crate::ext::state::PluginState) builds an `IBStream`
//! over the caller's value for the length of one call. What is public here is the [`StateContext`], which
//! makes the stream answer `IStreamAttributes` (a plugin may save a different state for a project than for a
//! preset, or name a preset file after it).
//!
//! # The stream
//!
//! An `IBStream` is a heap COM object, because a plugin may keep a reference. It is built over a borrowed
//! reader or writer whose lifetime is erased and guarded by a live flag: when the call returns, the stream is
//! inert and every later call answers `kResultFalse` without touching the (dropped) value. A Rust I/O error
//! becomes `kResultFalse` and is kept, as the first failure of the stream, as the source of the operation's
//! [`Error`]; a panic in the app's `Write` or `Read` is caught, answers `kResultFalse` and ends the stream;
//! after a failure every later call fails without reaching the app's value. A plugin that uses the stream from
//! another thread, passes it a negative count or a null buffer, or calls it from inside the writer breaks the
//! contract: the operation fails ([`ErrorKind::InvalidInput`] for another thread, [`ErrorKind::Malformed`]
//! for the rest). `setStreamSize` answers `kResultFalse`: a `Write + Seek` cannot resize. The app's `Read` is
//! given zeroed buffers, never the plugin's memory.
//!
//! # Examples
//!
//! ```
//! use tutti_vst3::stream::{StateContext, StateType};
//!
//! let context = StateContext::new(StateType::TrackPreset)
//!     .with_name("Warm pad")
//!     .with_file_name("warm-pad");
//! assert_eq!(context.kind, StateType::TrackPreset);
//! ```
//!
//! [`Error`]: crate::Error
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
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
    kResultFalse, kResultOk, tresult,
};
use tutti_vst3_sys::{Class, ComPtr, ComWrapper};

use crate::callbacks::{Attributes, Item, Own};
use crate::error::{Error, ErrorKind, Operation};
use crate::shared::Shared;
use crate::text;

/// What a state is for (`PresetAttributes::kStateType`, `vstpresetkeys.h`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum StateType {
    /// The state of a plugin in a project (`kProject`, "Project").
    Project,
    /// The state a plugin starts with (`kDefault`, "Default").
    Default,
    /// A preset of one track (`kTrackPreset`, "TrackPreset").
    TrackPreset,
}

impl StateType {
    fn key_text(self) -> &'static str {
        match self {
            Self::Project => "Project",
            Self::Default => "Default",
            Self::TrackPreset => "TrackPreset",
        }
    }
}

/// The context of a state a plugin saves or loads: it makes the stream answer `IStreamAttributes`.
///
/// The stream's attribute list holds `StateType` and, when given, `Name`, `FileName` and `FilePathString`
/// (`vstpresetkeys.h`); `getFileName` answers the file name (without its extension) or `kResultFalse` when
/// none was given. A plugin asks for it with `queryInterface` on the stream; without a context the stream
/// answers `kNoInterface`.
///
/// Build one with [`new`](Self::new) and the `with_` methods; the fields are public to read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct StateContext {
    /// What the state is for.
    pub kind: StateType,
    /// The preset's or project's name (`PresetAttributes::kName`).
    pub name: Option<String>,
    /// The file's name without its extension (`getFileName`, `kFileName`).
    pub file_name: Option<String>,
    /// The file's path (`kFilePathStringType`).
    pub file_path: Option<String>,
}

impl StateContext {
    /// A context of `kind` with no name and no file.
    #[must_use]
    pub fn new(kind: StateType) -> Self {
        Self {
            kind,
            name: None,
            file_name: None,
            file_path: None,
        }
    }

    /// The context with the name `name`.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// The context with the file name `file_name`, without its extension.
    #[must_use]
    pub fn with_file_name(mut self, file_name: impl Into<String>) -> Self {
        self.file_name = Some(file_name.into());
        self
    }

    /// The context with the file path `file_path`.
    #[must_use]
    pub fn with_file_path(mut self, file_path: impl Into<String>) -> Self {
        self.file_path = Some(file_path.into());
        self
    }

    /// The attribute list the stream hands out. A string with a NUL cannot be one `TChar` string: it is
    /// cut at the NUL, as the plugin would read it.
    fn attribute_list(&self, own: Own) -> ComWrapper<Attributes> {
        let list = ComWrapper::new(Attributes::new(own));
        let put = |key: &str, value: &str| {
            let units: Vec<u16> = value.encode_utf16().take_while(|&u| u != 0).collect();
            if let Ok(key) = std::ffi::CString::new(key) {
                list.insert(key, Item::Text(units));
            }
        };
        put("StateType", self.kind.key_text());
        if let Some(name) = &self.name {
            put("Name", name);
        }
        if let Some(file_name) = &self.file_name {
            put("FileName", file_name);
        }
        if let Some(file_path) = &self.file_path {
            put("FilePathString", file_path);
        }
        list
    }
}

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

struct Core {
    fuse: Fuse,
    live: AtomicBool,
    foreign: AtomicBool,
    failure: Mutex<Option<Failure>>,
    io: Mutex<Target>,
    /// The only thread the stream answers on, whether or not an instance's counters watch it.
    main: MainThreadId,
    shared: Option<Arc<Shared>>,
}

impl Core {
    fn fail(&self, failure: Failure) {
        let mut slot = self.failure.lock();
        if slot.is_none() {
            *slot = Some(failure);
        }
    }

    fn failed(&self) -> bool {
        self.failure.lock().is_some()
    }

    /// Whether the call is refused: the stream ended, failed, or the caller is not on the main thread.
    fn refused(&self) -> bool {
        if !self.live.load(Ordering::Acquire) || self.failed() {
            return true;
        }
        if !self.main.is_current() {
            if let Some(shared) = &self.shared {
                shared.refuse_thread();
            }
            self.foreign.store(true, Ordering::Release);
            return true;
        }
        false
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
}

/// The stream object. `X` is what a context adds: nothing, or the `IStreamAttributes` answers.
struct Stream<X> {
    core: Arc<Core>,
    context: X,
}

/// A stream with no context: it does not answer `IStreamAttributes`.
struct Plain;

/// A stream with a context: its `IStreamAttributes` answers.
struct Contextual {
    file_name: Option<String128>,
    attributes: ComWrapper<Attributes>,
}

impl Class for Stream<Plain> {
    type Interfaces = (IBStream, ISizeableStream);
}

impl Class for Stream<Contextual> {
    type Interfaces = (IBStream, ISizeableStream, IStreamAttributes);
}

impl IStreamAttributesTrait for Stream<Contextual> {
    unsafe fn getFileName(&self, name: *mut String128) -> tresult {
        if self.core.refused() || name.is_null() {
            return kResultFalse;
        }
        match self.context.file_name {
            Some(file_name) => {
                // SAFETY: non-null, the plugin's `String128`.
                unsafe { name.write(file_name) };
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        if self.core.refused() {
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
        if self.core.refused() {
            return kResultFalse;
        }
        let Ok(wanted) = usize::try_from(num_bytes) else {
            self.core
                .fail(Failure::Misused("the plugin read a negative byte count"));
            return kInvalidArgument;
        };
        if buffer.is_null() && wanted > 0 {
            self.core
                .fail(Failure::Misused("the plugin read into a null buffer"));
            return kInvalidArgument;
        }
        let mut done = 0usize;
        let mut chunk = [0u8; 4096];
        while done < wanted {
            let n = (wanted - done).min(chunk.len());
            let got = self.core.with_io(|t| match t {
                // SAFETY: live; the pointer is the borrowed reader.
                Target::Read(r) => unsafe { (**r).read(&mut chunk[..n]) },
                _ => Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "not a readable stream",
                )),
            });
            let Some(got) = got else { return kResultFalse };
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
        if self.core.refused() {
            return kResultFalse;
        }
        let Ok(len) = usize::try_from(num_bytes) else {
            self.core
                .fail(Failure::Misused("the plugin wrote a negative byte count"));
            return kInvalidArgument;
        };
        if buffer.is_null() && len > 0 {
            self.core
                .fail(Failure::Misused("the plugin wrote from a null buffer"));
            return kInvalidArgument;
        }
        let mut done = 0usize;
        while done < len {
            // SAFETY: `buffer` holds `len` readable bytes.
            let src =
                unsafe { std::slice::from_raw_parts(buffer.cast::<u8>().add(done), len - done) };
            let wrote = self.core.with_io(|t| match t {
                // SAFETY: live; the pointer is the borrowed writer.
                Target::Write(w) => unsafe { (**w).write(src) },
                _ => Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "not a writable stream",
                )),
            });
            let Some(wrote) = wrote else {
                return kResultFalse;
            };
            if wrote == 0 {
                self.core
                    .fail(Failure::Io(io::Error::from(io::ErrorKind::WriteZero)));
                return kResultFalse;
            }
            done += wrote;
        }
        if !num_written.is_null() {
            // SAFETY: non-null, the plugin's.
            unsafe { num_written.write(count(done)) };
        }
        kResultOk
    }

    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        if self.core.refused() {
            return kResultFalse;
        }
        let from = match mode {
            0 => u64::try_from(pos).map(SeekFrom::Start).ok(),
            1 => Some(SeekFrom::Current(pos)),
            2 => Some(SeekFrom::End(pos)),
            _ => None,
        };
        let Some(from) = from else {
            return kInvalidArgument;
        };
        let at = self.core.with_io(|t| match t {
            // SAFETY: live; the pointers are the borrowed value.
            Target::Write(w) => unsafe { (**w).seek(from) },
            // SAFETY: as above.
            Target::Read(r) => unsafe { (**r).seek(from) },
            Target::Ended => Err(io::Error::from(io::ErrorKind::BrokenPipe)),
        });
        match at {
            Some(at) => {
                if !result.is_null() {
                    // SAFETY: non-null, the plugin's.
                    unsafe { result.write(i64::try_from(at).unwrap_or(i64::MAX)) };
                }
                kResultOk
            }
            None => kResultFalse,
        }
    }

    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        // SAFETY: the same contract as `seek`.
        unsafe { self.seek(0, 1, pos) }
    }
}

impl<X: Send + Sync + 'static> ISizeableStreamTrait for Stream<X> {
    unsafe fn getStreamSize(&self, size: *mut int64) -> tresult {
        if self.core.refused() || size.is_null() {
            return kResultFalse;
        }
        let end = self.core.with_io(|t| {
            let (here, end) = match t {
                // SAFETY: live; the pointers are the borrowed value.
                Target::Write(w) => unsafe {
                    let w = &mut **w;
                    let here = w.stream_position()?;
                    (here, w.seek(SeekFrom::End(0))?)
                },
                // SAFETY: as above.
                Target::Read(r) => unsafe {
                    let r = &mut **r;
                    let here = r.stream_position()?;
                    (here, r.seek(SeekFrom::End(0))?)
                },
                Target::Ended => return Err(io::Error::from(io::ErrorKind::BrokenPipe)),
            };
            match t {
                // SAFETY: as above.
                Target::Write(w) => unsafe { (**w).seek(SeekFrom::Start(here))? },
                // SAFETY: as above.
                Target::Read(r) => unsafe { (**r).seek(SeekFrom::Start(here))? },
                Target::Ended => 0,
            };
            Ok(end)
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

/// A stream the binding owns for the length of one call.
pub(crate) struct StreamHandle {
    core: Arc<Core>,
    /// The one reference the handle holds; the object lives while the plugin holds more.
    ptr: ComPtr<IBStream>,
}

impl StreamHandle {
    fn new(
        target: Target,
        main: MainThreadId,
        shared: Option<Arc<Shared>>,
        context: Option<&StateContext>,
    ) -> Self {
        let own = shared.as_ref().map_or_else(Own::default, Own::of);
        let core = Arc::new(Core {
            fuse: Fuse::new(),
            live: AtomicBool::new(true),
            foreign: AtomicBool::new(false),
            failure: Mutex::new_initialized(None),
            io: Mutex::new_initialized(target),
            main,
            shared,
        });
        let ptr = match context {
            None => ComWrapper::new(Stream {
                core: Arc::clone(&core),
                context: Plain,
            })
            .to_com_ptr::<IBStream>(),
            Some(context) => ComWrapper::new(Stream {
                core: Arc::clone(&core),
                context: Contextual {
                    file_name: context.file_name.as_deref().map(text::to_string128),
                    attributes: context.attribute_list(own),
                },
            })
            .to_com_ptr::<IBStream>(),
        };
        Self {
            ptr: ptr.expect("a stream object answers IBStream"),
            core,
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
        Self::new(Target::Write(ptr), main, shared, context)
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
        Self::new(Target::Read(ptr), main, shared, context)
    }

    /// The `IBStream` the plugin is given; valid while the handle lives.
    pub(crate) fn as_ptr(&self) -> *mut IBStream {
        self.ptr.as_ptr()
    }

    /// Ends the stream (it becomes inert) and reads its verdict: the first failure is the error, else
    /// `accepted` decides.
    pub(crate) fn finish(
        self,
        operation: Operation,
        accepted: bool,
        reasons: (&'static str, &'static str, &'static str),
    ) -> Result<(), Error> {
        self.core.live.store(false, Ordering::Release);
        *self.core.io.lock() = Target::Ended;
        let (io_reason, panic_reason, refused_reason) = reasons;
        if self.core.foreign.load(Ordering::Acquire) {
            return Err(Error::new(
                operation,
                ErrorKind::InvalidInput,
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

impl Drop for StreamHandle {
    fn drop(&mut self) {
        self.core.live.store(false, Ordering::Release);
        // `finish` already ended it; a drop without `finish` ends it here. The lock waits for a call another
        // thread has in flight, so the borrow the stream was built over ends only after the last of them
        // (`with_io` never waits on the handle, so this cannot deadlock).
        *self.core.io.lock() = Target::Ended;
    }
}

/// Reads `reader` to its end, under a panic guard: an I/O error is [`ErrorKind::Io`] with the error as its
/// source, a panic is [`ErrorKind::Panicked`].
pub(crate) fn read_all(
    reader: &mut dyn Read,
    operation: Operation,
    reasons: (&'static str, &'static str),
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    match Fuse::new().run(|| reader.read_to_end(&mut bytes)) {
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
