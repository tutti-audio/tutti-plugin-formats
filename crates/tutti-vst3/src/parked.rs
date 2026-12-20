//! Private: where a `Plugin` dropped under its own thread's audio-thread role waits for the end of that role.
//!
//! The `Plugin` is `!Send` and the role is shared with the `Send` `Processor`, so the slot holds the plugin
//! behind the plugin's thread id, as the other main-thread state does: only that thread puts a value in or
//! takes one out.

use std::cell::UnsafeCell;
use std::mem::ManuallyDrop;

use tutti_rt_main_thread::MainThreadId;

/// A value only the plugin's own thread touches. It is never dropped with the slot: what is still in it when
/// the last owner goes is leaked (and reported), because tearing a plugin down is the owner's call, in order
/// and on the plugin's own thread, and the slot may go on another.
pub(crate) struct Parked<T> {
    main: MainThreadId,
    slot: UnsafeCell<Option<ManuallyDrop<T>>>,
}

// SAFETY: the slot is touched only by `park` and `take`, each after seeing that the calling thread is the
// plugin's own thread; `Drop` never reads it. So no two threads touch it, whatever thread owns the cell.
unsafe impl<T> Send for Parked<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Parked<T> {}

impl<T> Parked<T> {
    pub(crate) fn new(main: MainThreadId) -> Self {
        Self {
            main,
            slot: UnsafeCell::new(None),
        }
    }

    /// Puts `value` in the slot; it comes back from any other thread than the plugin's.
    pub(crate) fn park(&self, value: T) -> Result<(), T> {
        if !self.main.is_current() {
            return Err(value);
        }
        // SAFETY: the plugin's own thread, the only one that touches the slot; no reference to it is alive
        // across these calls.
        unsafe { *self.slot.get() = Some(ManuallyDrop::new(value)) };
        Ok(())
    }

    /// Takes the value out, on the plugin's own thread; `None` elsewhere and when there is none.
    pub(crate) fn take(&self) -> Option<T> {
        if !self.main.is_current() {
            return None;
        }
        // SAFETY: as in `park`.
        unsafe { (*self.slot.get()).take() }.map(ManuallyDrop::into_inner)
    }
}

impl<T> Drop for Parked<T> {
    fn drop(&mut self) {
        if self.slot.get_mut().is_some() {
            tracing::error!(
                target: "tutti_vst3::plugin",
                "a plugin dropped under the audio-thread role was never torn down: the `AudioThread` that held \
                 the role was forgotten, so the plugin instance is leaked"
            );
        }
    }
}
