//! `tutti-ara` against an independent C plug-in that records what its host sent.
//!
//! The plug-in's state is global: every test takes it through `rig::plug`, and nextest runs each test in
//! its own process.
#![allow(
    unsafe_code,
    clippy::undocumented_unsafe_blocks,
    reason = "every `unsafe` here is a call into the C test plug-in, whose globals the rig's lock serialises; the plug-in's functions say what each does"
)]

mod algorithms;
mod archive;
mod audio;
mod content;
mod edit;
mod head_tail;
mod host_content;
mod host_side;
mod init;
mod playback;
mod rig;
mod serving;

mod alloc {
    //! A global allocator that counts the allocations and frees made on a thread inside a realtime scope.

    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicU64, Ordering};

    use tutti_rt_scope::RealtimeScope;

    pub(crate) static IN_SCOPE: AtomicU64 = AtomicU64::new(0);

    pub(crate) struct Checking;

    // SAFETY: every call is `System`'s.
    unsafe impl GlobalAlloc for Checking {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if RealtimeScope::is_inside() {
                IN_SCOPE.fetch_add(1, Ordering::Relaxed);
            }
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            if RealtimeScope::is_inside() {
                IN_SCOPE.fetch_add(1, Ordering::Relaxed);
            }
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            if RealtimeScope::is_inside() {
                IN_SCOPE.fetch_add(1, Ordering::Relaxed);
            }
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }
}

#[global_allocator]
static ALLOCATOR: alloc::Checking = alloc::Checking;
