//! Private: the `IPlugFrame` a view is given (`iplugview.h:202-219`), and on Linux the run loop beside it.
//!
//! The frame is lent to the plugin with `setFrame`; a plugin may keep it (most `addRef` it) and call it from
//! any thread, for as long as it likes. It is a [`PinnedWrapper`]: a count never frees it, the view's end
//! makes it inert (every call answers `kResultFalse` and touches nothing) and retires it, and a plugin that
//! touched its count leaves it parked in the plugin's lot for the next view to take back (`parking.rs`).
//!
//! `resizeView` runs on the main thread inside the plugin's call (from `attached`, from `onSize`, or from the
//! plugin's own UI event). Its order is the SDK's `editorhost.cpp:396-419`: the view and the rect are checked,
//! `getSize` is compared with the request, the app's [`HostGui`](crate::ext::gui::HostGui) runs, and `onSize`
//! is called when the view is still not at the size. A `resizeView` that arrives while the call runs (the
//! plugin's `onSize` asking again) answers `kResultFalse` and counts in `refused_while_borrowed`: the cell
//! that holds the app's trait is busy.
//!
//! A call from another thread is refused (`kResultFalse`) and counted in `misthreaded`; the size it asked for
//! is recorded in [`Notices::gui`](crate::host::Notices::gui).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_vst3_sys::Steinberg::{
    IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect as RawRect, kInternalError,
    kInvalidArgument, kResultFalse, kResultOk, tresult,
};
use tutti_vst3_sys::{Class, ComRef, PinnedWrapper};

use crate::ext::gui::ViewRect;
use crate::host::GuiHost;
use crate::main_cell::MainCell;
use crate::shared::Shared;
use crate::tresult::{Reading, read};

/// What only the main thread touches of a frame: the view it is for, and the app's answer.
pub(crate) struct Core {
    /// The address of the view, which the plugin names in `resizeView`; 0 when the frame is unarmed.
    pub(crate) view: usize,
    pub(crate) gui: Option<GuiHost>,
}

pub(crate) struct Frame {
    shared: Arc<Shared>,
    ended: AtomicBool,
    core: MainCell<Core>,
    #[cfg(target_os = "linux")]
    run: MainCell<Option<crate::ext::run_loop::Registrar>>,
}

impl Frame {
    /// A frame armed for `core` (and, on Linux, the run loop `run`).
    pub(crate) fn new(
        shared: &Arc<Shared>,
        main: MainThreadId,
        core: Core,
        #[cfg(target_os = "linux")] run: Option<crate::ext::run_loop::Registrar>,
    ) -> PinnedWrapper<Frame> {
        PinnedWrapper::new(Frame {
            shared: Arc::clone(shared),
            ended: AtomicBool::new(false),
            core: MainCell::new(main, core),
            #[cfg(target_os = "linux")]
            run: MainCell::new(main, run),
        })
    }

    /// Arms a frame taken back from the lot for another view.
    pub(crate) fn rearm(
        &self,
        main: MainThreadMarker,
        core: Core,
        #[cfg(target_os = "linux")] run: Option<crate::ext::run_loop::Registrar>,
    ) {
        let _ = self.core.take(main);
        let _ = self.core.put(main, core);
        #[cfg(target_os = "linux")]
        {
            let _ = self.run.take(main);
            let _ = self.run.put(main, run);
        }
        self.ended.store(false, Ordering::Release);
    }

    /// Makes the frame inert: every call answers a refusal from now on, and what it held of the app's is
    /// dropped here, on the main thread.
    pub(crate) fn end(&self, main: MainThreadMarker) {
        self.ended.store(true, Ordering::Release);
        drop(self.core.take(main));
        #[cfg(target_os = "linux")]
        drop(self.run.take(main));
    }

    fn live(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }

    /// Records a size a plugin asked for off the main thread.
    fn record(&self, rect: Option<RawRect>) {
        let Some(rect) = rect else { return };
        let size = ViewRect::new(rect.left, rect.top, rect.right, rect.bottom);
        if let (Ok(width), Ok(height)) = (u32::try_from(size.width()), u32::try_from(size.height()))
            && self.shared.store_gui_resize(width, height)
        {
            self.shared.notify();
        }
    }
}

impl Class for Frame {
    #[cfg(not(target_os = "linux"))]
    type Interfaces = (IPlugFrame,);
    #[cfg(target_os = "linux")]
    type Interfaces = (IPlugFrame, tutti_vst3_sys::Steinberg::Linux::IRunLoop);
}

/// `resizeView`'s body, on the main thread, with the frame's cell borrowed.
///
/// # Safety
///
/// `view` and `new_size` are the plugin's pointers (each null or valid for the call).
unsafe fn resize(
    core: &mut Core,
    shared: &Shared,
    view: *mut IPlugView,
    new_size: *mut RawRect,
) -> tresult {
    if new_size.is_null() || view.is_null() || core.view == 0 || view as usize != core.view {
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
    let Some(gui) = core.gui.clone() else {
        return kResultFalse;
    };
    let accepted = match gui.try_borrow_mut() {
        Ok(mut gui) => gui.resize_view(
            shared.id,
            ViewRect::new(wanted.left, wanted.top, wanted.right, wanted.bottom),
        ),
        Err(_) => {
            shared.refuse_borrowed();
            false
        }
    };
    if !accepted {
        return kResultFalse;
    }
    let Some(now) = get() else {
        return kInternalError;
    };
    if !same(&now) {
        let mut rect = wanted;
        // SAFETY: the plugin's own view; `rect` is the in-parameter. The answer is not the host's to read:
        // `resizeView` is answered by what the host did.
        unsafe { this.onSize(&mut rect) };
    }
    kResultOk
}

impl IPlugFrameTrait for Frame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut RawRect) -> tresult {
        if !self.live() {
            return kResultFalse;
        }
        self.shared.guarded(kResultFalse, || {
            // SAFETY: the plugin's pointers; `resize` checks them.
            let rect = (!new_size.is_null()).then(|| unsafe { *new_size });
            // SAFETY: as above.
            let answer = self.core.with(&self.shared, |core| unsafe {
                resize(core, &self.shared, view, new_size)
            });
            match answer {
                Some(answer) => answer,
                None => {
                    // A call off the main thread was counted by the cell; the app learns of the size.
                    if !self.shared.is_main_context() {
                        self.record(rect);
                    }
                    kResultFalse
                }
            }
        })
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use tutti_vst3_sys::Steinberg::Linux::{
        FileDescriptor, IEventHandler, IRunLoop, IRunLoopTrait, ITimerHandler, TimerInterval,
    };

    use super::{Frame, kResultFalse, tresult};
    use crate::ext::run_loop::{register_fd, register_timer, unregister_fd, unregister_timer};

    impl IRunLoopTrait for Frame {
        unsafe fn registerEventHandler(
            &self,
            handler: *mut IEventHandler,
            fd: FileDescriptor,
        ) -> tresult {
            if !self.live() {
                return kResultFalse;
            }
            self.shared.guarded(kResultFalse, || {
                // SAFETY: the plugin's handler, null or valid.
                unsafe { register_fd(&self.shared, &self.run, handler, fd) }
            })
        }

        unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
            if !self.live() {
                return kResultFalse;
            }
            self.shared.guarded(kResultFalse, || {
                // SAFETY: the plugin's handler, null or valid.
                unsafe { unregister_fd(&self.shared, &self.run, handler) }
            })
        }

        unsafe fn registerTimer(
            &self,
            handler: *mut ITimerHandler,
            milliseconds: TimerInterval,
        ) -> tresult {
            if !self.live() {
                return kResultFalse;
            }
            self.shared.guarded(kResultFalse, || {
                // SAFETY: the plugin's handler, null or valid.
                unsafe { register_timer(&self.shared, &self.run, handler, milliseconds) }
            })
        }

        unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
            if !self.live() {
                return kResultFalse;
            }
            self.shared.guarded(kResultFalse, || {
                // SAFETY: the plugin's handler, null or valid.
                unsafe { unregister_timer(&self.shared, &self.run, handler) }
            })
        }
    }

    #[allow(dead_code)]
    fn _face(_: *mut IRunLoop) {}
}
