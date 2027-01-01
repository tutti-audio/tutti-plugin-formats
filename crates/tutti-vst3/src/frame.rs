//! Private: the `IPlugFrame` a view is given (`iplugview.h:202-219`), and on Linux the run loop
//! beside it.
//!
//! The frame is lent to the plugin with `setFrame`; a plugin may keep it (most `addRef` it) and
//! call it from any thread, for as long as it likes. It is a [`PinnedWrapper`]: a count never frees
//! it, the view's end makes it inert (every call answers `kResultFalse` and touches nothing) and
//! retires it by its count (`parking.rs`): never freed while the module lives, since a thread of
//! the plugin may be inside `resizeView` as the view ends. At the owner's count (never touched, or
//! `setFrame(nullptr)` released it) it is parked for the next view to take back; still in use,
//! never reused, and never freed while that count is held.
//!
//! `resizeView` runs on the main thread inside the plugin's call (from `attached`, from `onSize`,
//! or from the plugin's own UI event). Its order is the SDK's `editorhost.cpp:396-419`: the view
//! and the rect are checked, `getSize` is compared with the request, the app's
//! [`HostGui`](crate::HostGui) runs, and `onSize` is called when the view is still not at the size.
//! A `resizeView` from inside that `onSize` is answered as any other. One that arrives while the
//! app's `HostGui` runs answers `kResultFalse` and counts in `busy_calls`: the cell that holds the
//! app's trait is busy.
//!
//! A call from another thread is refused (`kResultFalse`) and counted in `wrong_thread_calls`; the
//! size it asked for is recorded in [`Notices::view_resize`](crate::Notices::view_resize).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_vst3_sys::Steinberg::{
    IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect as RawRect, kInternalError,
    kInvalidArgument, kResultFalse, kResultOk, tresult,
};
use tutti_vst3_sys::{ComRef, PinnedWrapper};

use crate::ext::gui::ViewRect;
use crate::host::GuiHost;
use crate::host_run_loop::{Registrar, RegistrarCell};
use crate::host_state::HostState;
use crate::main_cell::MainCell;
use crate::parking::LentClass;
use crate::tresult::{Reading, read};

/// What only the main thread touches of a frame: the view it is for, and the app's answer.
pub(crate) struct Core {
    /// The address of the view, which the plugin names in `resizeView`; 0 when the frame is
    /// unarmed.
    pub(crate) view: usize,
    pub(crate) gui: Option<GuiHost>,
}

pub(crate) struct Frame {
    pub(crate) host_state: Arc<HostState>,
    ended: AtomicBool,
    core: MainCell<Core>,
    pub(crate) run: RegistrarCell,
}

impl Frame {
    /// A frame armed for `core` (and, on Linux, the run loop `run`).
    pub(crate) fn new(
        host_state: &Arc<HostState>,
        main: MainThreadId,
        core: Core,
        run: Option<Registrar>,
    ) -> PinnedWrapper<Frame> {
        PinnedWrapper::new(Frame {
            host_state: Arc::clone(host_state),
            ended: AtomicBool::new(false),
            core: MainCell::new(main, core),
            run: RegistrarCell::new(main, run),
        })
    }

    /// Arms a frame taken back from the lot for another view; the cores come back when the frame is
    /// busy.
    pub(crate) fn rearm(
        &self,
        main: MainThreadMarker,
        core: Core,
        run: Option<Registrar>,
    ) -> Result<(), Core> {
        drop(self.core.take(main));
        self.core.put(main, core)?;
        self.run.rearm(main, run);
        self.ended.store(false, Ordering::Release);
        Ok(())
    }

    /// Makes the frame inert: every call answers a refusal from now on, and what it had of the
    /// app's is dropped here, on the main thread (when a call runs inside the frame, as it
    /// returns).
    pub(crate) fn end(&self, main: MainThreadMarker) {
        self.ended.store(true, Ordering::Release);
        self.core.end(main);
        self.run.end(main);
    }

    pub(crate) fn live(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }
}

/// The app's answer to a resize, with the frame's cell borrowed for exactly that call: a
/// `resizeView` that arrives while the app's trait runs cannot be answered by it and is refused
/// (`kResultFalse`, counted in `busy_calls`), as the SDK's host refuses one from inside its own
/// window resize (`editorhost.cpp:408-415`).
fn ask_app(frame: &Frame, gui: &GuiHost, wanted: &RawRect) -> bool {
    frame
        .core
        .with(&frame.host_state, |_| match gui.try_borrow_mut() {
            Ok(mut gui) => gui.resize_view(
                frame.host_state.id,
                ViewRect::new(wanted.left, wanted.top, wanted.right, wanted.bottom),
            ),
            Err(_) => {
                frame.host_state.refused.busy.add(1);
                false
            }
        })
        .unwrap_or(false)
}

/// `resizeView`'s body on the main thread, in the order of `editorhost.cpp:396-419`.
///
/// # Safety
///
/// `view` and `new_size` are the plugin's pointers (each null or valid for the call).
unsafe fn resize(
    frame: &Frame,
    view: *mut IPlugView,
    new_size: *mut RawRect,
    armed: (usize, Option<GuiHost>),
) -> tresult {
    let (armed_view, gui) = armed;
    if new_size.is_null() || view.is_null() || armed_view == 0 || view as usize != armed_view {
        return kInvalidArgument;
    }
    // SAFETY: non-null, the plugin's `ViewRect`.
    let wanted = unsafe { *new_size };
    if wanted.right < wanted.left || wanted.bottom < wanted.top {
        return kInvalidArgument;
    }
    // SAFETY: the view is the one this frame was armed for, alive until the frame is made inert, which
    // happens before the view is released.
    let this = unsafe { ComRef::<IPlugView>::from_raw_unchecked(view) };
    let get = || {
        // SAFETY: an all-zero `ViewRect` is valid plain data.
        let mut rect: RawRect = unsafe { std::mem::zeroed() };
        // SAFETY: `rect` is the plugin's out-parameter.
        let r = unsafe { this.getSize(&mut rect) };
        (read(r) == Reading::Ok).then_some(rect)
    };
    let same = |a: &RawRect| {
        (a.left, a.top, a.right, a.bottom) == (wanted.left, wanted.top, wanted.right, wanted.bottom)
    };
    let Some(current) = get() else {
        return kInternalError;
    };
    if same(&current) {
        return kResultOk;
    }
    let Some(gui) = gui else {
        return kResultFalse;
    };
    if !ask_app(frame, &gui, &wanted) {
        return kResultFalse;
    }
    let Some(now) = get() else {
        return kInternalError;
    };
    if !same(&now) {
        let mut rect = wanted;
        // SAFETY: the plugin's own view; `rect` is the in-parameter. The answer is not the host's to read:
        // `resizeView` is answered by what the host did. No cell is borrowed here, so the plugin may ask again
        // from inside `onSize`.
        unsafe { this.onSize(&mut rect) };
    }
    kResultOk
}

impl LentClass for Frame {}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut RawRect) -> tresult {
        if !self.live() {
            return kResultFalse;
        }
        self.host_state.guarded(kResultFalse, || {
            // The cell is borrowed only to read what the frame was armed with.
            let armed = self
                .core
                .with(&self.host_state, |core| (core.view, core.gui.clone()));
            match armed {
                // SAFETY: as above.
                Some(armed) => unsafe { resize(self, view, new_size, armed) },
                // A call off the main thread was counted by the cell (`wrong_thread_calls`): the host does not
                // resize, and the size asked for is a notice the app reads and applies on its own thread.
                None => {
                    if !new_size.is_null() {
                        // SAFETY: non-null, the plugin's `ViewRect`.
                        let wanted = ViewRect::from_raw(unsafe { &*new_size });
                        if wanted.is_valid()
                            && self
                                .host_state
                                .notices
                                .store_view_resize(wanted, &self.host_state.threads)
                        {
                            self.host_state.notify();
                        }
                    }
                    kResultFalse
                }
            }
        })
    }
}
