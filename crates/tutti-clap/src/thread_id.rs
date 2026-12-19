//! Private: a number naming the calling thread, read without allocating or taking a lock.
//!
//! `std::thread::current` allocates on its first call, so the audio thread cannot use it. The number is
//! the OS's own thread identity, as `tutti-rt-main-thread` reads it.

/// The calling thread's identity, never 0 and, on the targets with a thread query, below `usize::MAX / 2`.
#[cfg(unix)]
pub(crate) fn current() -> usize {
    unsafe extern "C" {
        fn pthread_self() -> usize;
    }
    // SAFETY: `pthread_self` has no preconditions; a `pthread_t` is an integer or pointer of at most
    // pointer size on every unix target.
    unsafe { pthread_self() }
}

/// The calling thread's identity, never 0.
#[cfg(windows)]
pub(crate) fn current() -> usize {
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
    }
    // SAFETY: `GetCurrentThreadId` has no preconditions.
    unsafe { GetCurrentThreadId() as usize }
}

/// The calling thread's identity: the address of a thread-local, which is unique to the thread while it
/// runs and needs no allocation (`u8` has no destructor).
#[cfg(not(any(unix, windows)))]
pub(crate) fn current() -> usize {
    thread_local! {
        static MARK: u8 = const { 0 };
    }
    MARK.with(|m| std::ptr::from_ref(m) as usize)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_id_is_nonzero_and_leaves_room_for_the_holder_bit() {
        let id = super::current();
        assert_ne!(id, 0);
        assert!(id < usize::MAX / 2, "{id:#x} needs its top bit");
        let other = std::thread::spawn(super::current).join().unwrap();
        assert!(other != 0 && other < usize::MAX / 2 && other != id);
    }
}
