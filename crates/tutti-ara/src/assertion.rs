//! The assert function: the one global the plug-in may call from any thread.
//!
//! `ARAInterfaceConfiguration::assertFunctionAddress` points to a **writable cell**: "Be aware that this is a
//! pointer to a function pointer ... This indirection is necessary so that plug-ins can inject their debug
//! code if needed. The pointer must be the same for all instances that use the same API generation." So there
//! is one cell per generation, a `static` of atomic type, holding this module's handler (or null when the
//! app turned asserts off). The last `uninitialize` of a generation puts the handler back, so another
//! plug-in's later assert never calls into a library that is unloaded.
//!
//! The handler may run on a render thread: it counts with atomics, keeps the first diagnosis in a fixed
//! buffer of atomic words (no lock: a `Mutex` allocates its OS lock on first use on macOS), and logs only when the thread is not inside a realtime scope. A panic inside it
//! is caught and counted; nothing unwinds into C. The assert is a **debug facility, never a failure
//! channel**: "it must never be used for flow control in a shipping product", and a release plug-in does not
//! call it. This binding never asserts to the plug-in.

use std::ffi::{CStr, c_char, c_void};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU64, AtomicUsize, Ordering};

use tutti_ara_sys as sys;
use tutti_rt_lock::Mutex;
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::PanicCounter;
use tutti_rt_scope::RealtimeScope;

use crate::record::Operation;
use crate::value::Generation;

/// What the app wants of the plug-in's debug asserts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AssertMode {
    /// The binding's handler counts each assert, keeps the first diagnosis and logs it (off the audio thread).
    Count,
    /// The cell holds null: the plug-in's asserts are suppressed, as in a release build.
    Off,
}

/// How many asserts the plug-ins of one generation raised, by category.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AssertCounts {
    /// `kARAAssertUnspecified`.
    pub unspecified: u64,
    /// `kARAAssertInvalidArgument`.
    pub invalid_argument: u64,
    /// `kARAAssertInvalidState`.
    pub invalid_state: u64,
    /// `kARAAssertInvalidThread`.
    pub invalid_thread: u64,
    /// A category the header does not list.
    pub other: u64,
}

/// The first assert a plug-in raised.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Assertion {
    /// The header's category value.
    pub category: i32,
    /// The plug-in's diagnosis, cut to 256 bytes.
    pub diagnosis: String,
    /// The binding call the thread was in, when the plug-in raised it from inside one (else empty), cut to 64
    /// bytes.
    pub operation: String,
}

const DIAGNOSIS_CAPACITY: usize = 256;

pub(crate) struct Cell {
    /// The cell the plug-in is given a pointer to: a function pointer's worth of atomic.
    cell: AtomicUsize,
    counts: [AtomicU64; 5],
    failed: AtomicBool,
    first: First,
}

const OPERATION_CAPACITY: usize = 64;

/// A byte buffer of atomic words: written once by the thread that claimed it, read after it was published.
/// No lock and no allocation: a `Mutex` allocates its OS lock on first use on some platforms (macOS), which a
/// handler on a render thread must not do.
struct Bytes<const WORDS: usize>([AtomicU64; WORDS]);

impl<const WORDS: usize> Bytes<WORDS> {
    const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; WORDS])
    }

    fn store(&self, bytes: &[u8]) {
        for (word, chunk) in self.0.iter().zip(bytes.chunks(8)) {
            let mut raw = [0; 8];
            raw[..chunk.len()].copy_from_slice(chunk);
            word.store(u64::from_le_bytes(raw), Ordering::Relaxed);
        }
    }

    fn load(&self, length: usize) -> Vec<u8> {
        let mut bytes: Vec<u8> = self
            .0
            .iter()
            .flat_map(|word| word.load(Ordering::Relaxed).to_le_bytes())
            .collect();
        bytes.truncate(length);
        bytes
    }
}

/// The first assertion: claimed by the first thread to raise one (`state` 0 to 1), filled, then published
/// (`state` 2, release). The handler never allocates, frees or locks.
struct First {
    state: AtomicU8,
    category: AtomicI32,
    operation_length: AtomicUsize,
    diagnosis_length: AtomicUsize,
    operation: Bytes<{ OPERATION_CAPACITY / 8 }>,
    diagnosis: Bytes<{ DIAGNOSIS_CAPACITY / 8 }>,
}

impl First {
    const fn new() -> Self {
        Self {
            state: AtomicU8::new(0),
            category: AtomicI32::new(0),
            operation_length: AtomicUsize::new(0),
            diagnosis_length: AtomicUsize::new(0),
            operation: Bytes::new(),
            diagnosis: Bytes::new(),
        }
    }

    fn record(&self, category: i32, operation: &str, diagnosis: &[u8]) {
        if self
            .state
            .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            return;
        }
        let operation = &operation.as_bytes()[..operation.len().min(OPERATION_CAPACITY)];
        self.category.store(category, Ordering::Relaxed);
        self.operation_length
            .store(operation.len(), Ordering::Relaxed);
        self.diagnosis_length
            .store(diagnosis.len(), Ordering::Relaxed);
        self.operation.store(operation);
        self.diagnosis.store(diagnosis);
        self.state.store(2, Ordering::Release);
    }

    fn get(&self) -> Option<Assertion> {
        (self.state.load(Ordering::Acquire) == 2).then(|| Assertion {
            category: self.category.load(Ordering::Relaxed),
            diagnosis: String::from_utf8_lossy(
                &self
                    .diagnosis
                    .load(self.diagnosis_length.load(Ordering::Relaxed)),
            )
            .into_owned(),
            operation: String::from_utf8_lossy(
                &self
                    .operation
                    .load(self.operation_length.load(Ordering::Relaxed)),
            )
            .into_owned(),
        })
    }
}

impl Cell {
    const fn new() -> Self {
        Self {
            cell: AtomicUsize::new(0),
            counts: [
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
                AtomicU64::new(0),
            ],
            failed: AtomicBool::new(false),
            first: First::new(),
        }
    }

    pub(crate) fn pointer(&self) -> *mut sys::ARAAssertFunction {
        self.cell.as_ptr().cast()
    }
}

static CELLS: [Cell; 2] = [Cell::new(), Cell::new()];
static USERS: Mutex<[u32; 2]> = Mutex::new([0; 2]);
static GUARD: LazyLock<PanicCounter<u64>> =
    LazyLock::new(|| PanicCounter::new(SharedCounter::new()));

fn index(generation: Generation) -> usize {
    match generation {
        Generation::V2_0Final => 0,
        Generation::V2_3Final => 1,
    }
}

fn handler_address(index: usize) -> usize {
    let handler: unsafe extern "C" fn(i32, *const c_void, *const c_char) = match index {
        0 => handler::<0>,
        _ => handler::<1>,
    };
    handler as usize
}

/// A user of the generation's cell: the first sets it by `mode`.
pub(crate) fn acquire(generation: Generation, mode: AssertMode) -> &'static Cell {
    let i = index(generation);
    // The guard is built here, on the control side, so the handler never builds it.
    LazyLock::force(&GUARD);
    let mut users = USERS.lock();
    if users[i] == 0 {
        let value = match mode {
            AssertMode::Count => handler_address(i),
            AssertMode::Off => 0,
        };
        CELLS[i].cell.store(value, Ordering::SeqCst);
    }
    users[i] += 1;
    &CELLS[i]
}

/// The last user of the generation resets the cell to the handler, whatever the plug-in wrote into it.
pub(crate) fn release(generation: Generation) {
    let i = index(generation);
    let mut users = USERS.lock();
    users[i] = users[i].saturating_sub(1);
    if users[i] == 0 {
        CELLS[i].cell.store(handler_address(i), Ordering::SeqCst);
    }
}

/// The host's own assert: the one the header names (a read past the end of an archive). It counts in the
/// generation's cell like a plug-in's, and the first one is kept.
pub(crate) fn host_assert(generation: Generation, category: i32, diagnosis: &CStr) {
    // SAFETY: the handler's contract is a NUL-terminated string valid for the call.
    unsafe {
        match index(generation) {
            0 => handler::<0>(category, std::ptr::null(), diagnosis.as_ptr()),
            _ => handler::<1>(category, std::ptr::null(), diagnosis.as_ptr()),
        }
    }
}

pub(crate) fn counts(generation: Generation) -> AssertCounts {
    let cell = &CELLS[index(generation)];
    let get = |i: usize| cell.counts[i].load(Ordering::Relaxed);
    AssertCounts {
        unspecified: get(0),
        invalid_argument: get(1),
        invalid_state: get(2),
        invalid_thread: get(3),
        other: get(4),
    }
}

pub(crate) fn failed(generation: Generation) -> bool {
    CELLS[index(generation)].failed.load(Ordering::Relaxed)
}

pub(crate) fn first(generation: Generation) -> Option<Assertion> {
    CELLS[index(generation)].first.get()
}

unsafe extern "C" fn handler<const GENERATION: usize>(
    category: i32,
    _problematic_argument: *const c_void,
    diagnosis: *const c_char,
) {
    // A panic is caught and counted: nothing unwinds into C, and no debug build panics here.
    let _ = GUARD.run(|| {
        let cell = &CELLS[GENERATION];
        let slot = match category {
            sys::kARAAssertUnspecified => 0,
            sys::kARAAssertInvalidArgument => 1,
            sys::kARAAssertInvalidState => 2,
            sys::kARAAssertInvalidThread => 3,
            _ => 4,
        };
        cell.counts[slot].fetch_add(1, Ordering::Relaxed);
        cell.failed.store(true, Ordering::Relaxed);
        let bytes: &[u8] = if diagnosis.is_null() {
            &[]
        } else {
            // SAFETY: the plug-in passes a NUL-terminated string valid for the call (the header's `diagnosis`).
            let bytes = unsafe { CStr::from_ptr(diagnosis) }.to_bytes();
            &bytes[..bytes.len().min(DIAGNOSIS_CAPACITY)]
        };
        let operation = Operation::current();
        if !RealtimeScope::is_inside() {
            tracing::error!(
                category,
                operation,
                "an ARA plug-in asserted: {}",
                String::from_utf8_lossy(bytes)
            );
        }
        cell.first.record(category, operation, bytes);
    });
}
