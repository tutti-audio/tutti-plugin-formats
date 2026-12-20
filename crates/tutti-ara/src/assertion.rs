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
//! buffer under a `try_lock`, and logs only when the thread is not inside a realtime scope. A panic inside it
//! is caught and counted; nothing unwinds into C. The assert is a **debug facility, never a failure
//! channel**: "it must never be used for flow control in a shipping product", and a release plug-in does not
//! call it. This binding never asserts to the plug-in.

use std::ffi::{CStr, c_char, c_void};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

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
    /// The binding call the thread was in, when the plug-in raised it from inside one (else empty).
    pub operation: &'static str,
}

const DIAGNOSIS_CAPACITY: usize = 256;

pub(crate) struct Cell {
    /// The cell the plug-in is given a pointer to: a function pointer's worth of atomic.
    cell: AtomicUsize,
    counts: [AtomicU64; 5],
    failed: AtomicBool,
    first: Mutex<First>,
}

/// The first assertion, in a fixed buffer: the handler never allocates or frees.
struct First {
    set: bool,
    category: i32,
    operation: &'static str,
    length: usize,
    diagnosis: [u8; DIAGNOSIS_CAPACITY],
}

impl First {
    const fn new() -> Self {
        Self {
            set: false,
            category: 0,
            operation: "",
            length: 0,
            diagnosis: [0; DIAGNOSIS_CAPACITY],
        }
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
            first: Mutex::new(First::new()),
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
    let first = CELLS[index(generation)].first.lock();
    first.set.then(|| Assertion {
        category: first.category,
        diagnosis: String::from_utf8_lossy(&first.diagnosis[..first.length]).into_owned(),
        operation: first.operation,
    })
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
        if let Some(mut first) = cell.first.try_lock()
            && !first.set
        {
            first.set = true;
            first.category = category;
            first.operation = operation;
            first.length = bytes.len();
            first.diagnosis[..bytes.len()].copy_from_slice(bytes);
        }
    });
}
