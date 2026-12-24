use std::sync::atomic::{AtomicUsize, Ordering};

type Logger = unsafe extern "C" fn(u32, usize, usize, usize, usize, u32);

unsafe extern "C" {
    /// The hook macOS's allocator calls for each of its operations, on the thread that makes it. It sees the
    /// system's own allocations as well as Rust's.
    static mut malloc_logger: Option<Logger>;

    safe fn pthread_self() -> usize;
}

/// The thread being counted, or 0. It is no thread-local: macOS allocates those on their first use, which would
/// call the hook from the hook.
static COUNTED: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe extern "C" fn log(_kind: u32, _: usize, _: usize, _: usize, _: usize, _: u32) {
    if COUNTED.load(Ordering::Relaxed) == pthread_self() {
        COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// How many allocations and frees `call` makes on this thread, by anyone's code. One test of a process counts at a
/// time, as nextest runs them.
pub(crate) fn count(call: impl FnOnce()) -> usize {
    // SAFETY: the hook allocates nothing, and the allocator reads a pointer-sized word.
    unsafe { malloc_logger = Some(log) };
    COUNT.store(0, Ordering::Relaxed);
    COUNTED.store(pthread_self(), Ordering::Relaxed);
    call();
    COUNTED.store(0, Ordering::Relaxed);
    COUNT.load(Ordering::Relaxed)
}
