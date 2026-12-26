//! Private: where a host object keeps what is not `Send`.
//!
//! `ComWrapper::new` needs `C: Send + Sync + 'static`, because a plugin may call `addRef`,
//! `release` and any method from any thread, and the last `release` drops the payload on its
//! thread. A host object's own fields are therefore `Arc`s, atomics and `MainCell`s; the app's
//! trait objects and the plugin pointers the binding holds are inside a `MainCell`, reachable only
//! on the main thread.

use std::cell::{Cell, UnsafeCell};
use std::mem;

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};

use crate::host_state::HostState;

/// A value only the main thread touches.
pub(crate) struct MainCell<T> {
    main: MainThreadId,
    value: UnsafeCell<Option<T>>,
    busy: Cell<bool>,
    /// The cell was ended while a `with` ran: the value is dropped when that `with` returns.
    dead: Cell<bool>,
}

// SAFETY: the value and the flag are touched only by `with` after it has seen the main thread (and that
// the calling thread does not hold the audio-thread role), by `take`, which needs a marker, and by `drop`,
// which leaks a payload that is still there on any other thread. So no two threads touch them.
unsafe impl<T> Send for MainCell<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for MainCell<T> {}

impl<T> MainCell<T> {
    pub(crate) fn new(main: MainThreadId, value: T) -> Self {
        Self {
            main,
            value: UnsafeCell::new(Some(value)),
            busy: Cell::new(false),
            dead: Cell::new(false),
        }
    }

    /// Runs `f` on the value when the caller is in a main-thread context and the value is there and
    /// not borrowed. Otherwise runs nothing: a wrong thread is counted in `wrong_thread_calls`, a
    /// re-entrant call in `busy_calls`, and an emptied cell answers nothing and counts nothing (the
    /// plugin ended).
    pub(crate) fn with<R>(&self, host_state: &HostState, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        if !(self.main.is_current() && !host_state.threads.in_audio_call()) {
            host_state.refuse_thread();
            return None;
        }
        self.borrow(host_state, f)
    }

    /// As [`with`](Self::with), for the app's own call: the marker proves the main thread, so it is
    /// accepted whatever the thread holds. A re-entrant call is still counted in `busy_calls`.
    pub(crate) fn with_main<R>(
        &self,
        host_state: &HostState,
        _main: MainThreadMarker,
        f: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        self.borrow(host_state, f)
    }

    /// Runs `f` on the value; the caller has proved the main thread.
    fn borrow<R>(&self, host_state: &HostState, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        if self.busy.get() {
            host_state.refused.busy.add(1);
            return None;
        }
        // SAFETY: the caller is the main thread, the only thread that touches the cell, and `busy` rules out
        // a second borrow from a re-entrant call.
        let value = unsafe { &mut *self.value.get() };
        let value = value.as_mut()?;
        self.busy.set(true);
        let reset = ResetOnDrop(&self.busy);
        let answer = f(value);
        drop(reset);
        if self.dead.get() {
            // SAFETY: as above; the borrow `f` had has ended.
            drop(unsafe { (*self.value.get()).take() });
        }
        Some(answer)
    }

    /// Ends the cell: the value is dropped now, or, when a `with` is running on it, as that `with`
    /// returns. Nothing the value holds outlives this call's caller by more than the running
    /// `with`. The marker is the proof of the main thread.
    pub(crate) fn end(&self, _main: MainThreadMarker) {
        self.finish();
    }

    /// As [`end`](Self::end), from a host callback: the caller must be in the main-thread context
    /// (else counted in `wrong_thread_calls`, and nothing ends). Whether the cell ended.
    pub(crate) fn end_here(&self, host_state: &HostState) -> bool {
        if !(self.main.is_current() && !host_state.threads.in_audio_call()) {
            host_state.refuse_thread();
            return false;
        }
        self.finish();
        true
    }

    fn finish(&self) {
        if self.busy.get() {
            self.dead.set(true);
        } else {
            // SAFETY: the main thread (the callers' proof) and no `with` running.
            drop(unsafe { (*self.value.get()).take() });
        }
    }

    /// Whether a `with` of this cell is running: a host callback of the instance is on the stack.
    /// Only the main thread's answer is meaningful, and only the main thread asks.
    pub(crate) fn is_busy(&self, _main: MainThreadMarker) -> bool {
        self.busy.get()
    }

    /// Puts `value` in an emptied cell, to arm a recycled object again. The marker is the proof of
    /// the main thread. Nothing moves, and `value` comes back, while a `with` runs on the cell.
    pub(crate) fn put(&self, main: MainThreadMarker, value: T) -> Result<(), T> {
        if self.is_busy(main) {
            return Err(value);
        }
        // SAFETY: a marker exists only on the main thread, where nothing else touches the cell, and `busy`
        // says no `with` holds a borrow of the value.
        unsafe { *self.value.get() = Some(value) };
        self.dead.set(false);
        Ok(())
    }

    /// As [`put`](Self::put), from a host callback: the caller must be in the main-thread context
    /// (else counted in `wrong_thread_calls`, and `value` comes back).
    pub(crate) fn put_here(&self, host_state: &HostState, value: T) -> Result<(), T> {
        if !(self.main.is_current() && !host_state.threads.in_audio_call()) {
            host_state.refuse_thread();
            return Err(value);
        }
        if self.busy.get() {
            return Err(value);
        }
        // SAFETY: the main thread (checked), and `busy` says no `with` holds a borrow of the value.
        unsafe { *self.value.get() = Some(value) };
        self.dead.set(false);
        Ok(())
    }

    /// Moves the value out, unless a `with` is running on it: then nothing moves and `None`
    /// answers. The marker is the proof of the main thread.
    pub(crate) fn take(&self, main: MainThreadMarker) -> Option<T> {
        if self.is_busy(main) {
            return None;
        }
        // SAFETY: a marker exists only on the main thread, where nothing else touches the cell, and `busy`
        // says no `with` holds a borrow of the value.
        unsafe { (*self.value.get()).take() }
    }
}

struct ResetOnDrop<'a>(&'a Cell<bool>);

impl Drop for ResetOnDrop<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl<T> Drop for MainCell<T> {
    fn drop(&mut self) {
        if !self.main.is_current() {
            // Not the main thread: dropping an `Rc` or a plugin pointer here would be wrong. Leak it.
            mem::forget(self.value.get_mut().take());
        }
    }
}

impl<T> std::fmt::Debug for MainCell<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MainCell").finish_non_exhaustive()
    }
}
