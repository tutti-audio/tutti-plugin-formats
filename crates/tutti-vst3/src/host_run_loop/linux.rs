//! The run loop as the host's objects keep it, on Linux: the instance's registrations, what a face
//! of the loop registers with, and `IRunLoop` on the host context and the view's frame.

use std::cell::RefCell;
use std::rc::Rc;

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_vst3_sys::Class;
use tutti_vst3_sys::Steinberg::Linux::{
    FileDescriptor, IEventHandler, IRunLoop, IRunLoopTrait, ITimerHandler, TimerInterval,
};
use tutti_vst3_sys::Steinberg::Vst::{
    IDataExchangeHandler, IHostApplication, IPlugInterfaceSupport,
};
use tutti_vst3_sys::Steinberg::{IPlugFrame, kResultFalse, tresult};

use crate::callbacks::{Faces, HostContext, Plain, WithExchange};
pub(crate) use crate::ext::run_loop::Registrar;
use crate::ext::run_loop::{
    Owner, Tables, end_all, end_owner, register_fd, register_timer, unregister_fd, unregister_timer,
};
use crate::frame::Frame;
use crate::host_state::HostState;
use crate::main_cell::MainCell;

/// The registrations of one plugin instance, and whether the app offered the plugin a run loop.
#[derive(Clone)]
pub(crate) struct Registrations {
    tables: Rc<RefCell<Tables>>,
    offered: bool,
}

impl Registrations {
    pub(crate) fn new(offered: bool) -> Self {
        Self {
            tables: Rc::default(),
            offered,
        }
    }

    fn registrar(&self, owner: Owner) -> Option<Registrar> {
        self.offered.then(|| Registrar {
            tables: Rc::clone(&self.tables),
            owner,
        })
    }

    /// What the host context registers with, when the run loop is offered.
    pub(crate) fn context_registrar(&self) -> Option<Registrar> {
        self.registrar(Owner::Context)
    }

    /// What the frame of the view `serial` registers with, when the run loop is offered.
    pub(crate) fn view_registrar(&self, serial: u64) -> Option<Registrar> {
        self.registrar(Owner::View(serial))
    }

    /// Releases what the view `serial` registered.
    pub(crate) fn end_view(&self, host_state: &HostState, serial: u64) {
        if self.offered {
            end_owner(host_state, &self.tables, Owner::View(serial));
        }
    }

    /// Releases every registration of the instance.
    pub(crate) fn end_all(&self, host_state: &HostState) {
        end_all(host_state, &self.tables);
    }

    pub(crate) fn tables(&self) -> &Rc<RefCell<Tables>> {
        &self.tables
    }
}

/// Where a face of the run loop keeps what it registers with.
pub(crate) struct RegistrarCell(MainCell<Option<Registrar>>);

impl RegistrarCell {
    pub(crate) fn new(main: MainThreadId, registrar: Option<Registrar>) -> Self {
        Self(MainCell::new(main, registrar))
    }

    /// Replaces the registrar, for another view. The caller has shown that no call runs inside the
    /// face.
    pub(crate) fn rearm(&self, main: MainThreadMarker, registrar: Option<Registrar>) {
        drop(self.0.take(main));
        // An emptied cell takes a value unless a `with` runs on it, which none does.
        let _ = self.0.put(main, registrar);
    }

    /// Drops the registrar: registering answers `kNotImplemented` from here.
    pub(crate) fn release(&self, host_state: &HostState) {
        let released = self.0.with(host_state, Option::take);
        drop(released);
    }

    /// Ends the cell, on the main thread.
    pub(crate) fn end(&self, main: MainThreadMarker) {
        self.0.end(main);
    }
}

impl Faces for Plain {
    type List = (IHostApplication, IPlugInterfaceSupport, IRunLoop);
}

impl Faces for WithExchange {
    type List = (
        IHostApplication,
        IPlugInterfaceSupport,
        IRunLoop,
        IDataExchangeHandler,
    );
}

impl<F: Faces> IRunLoopTrait for HostContext<F> {
    unsafe fn registerEventHandler(
        &self,
        handler: *mut IEventHandler,
        fd: FileDescriptor,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's handler, null or valid.
            unsafe { register_fd(&self.host_state, &self.run.0, handler, fd) }
        })
    }

    unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: as above.
            unsafe { unregister_fd(&self.host_state, &self.run.0, handler) }
        })
    }

    unsafe fn registerTimer(
        &self,
        handler: *mut ITimerHandler,
        milliseconds: TimerInterval,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: as above.
            unsafe { register_timer(&self.host_state, &self.run.0, handler, milliseconds) }
        })
    }

    unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: as above.
            unsafe { unregister_timer(&self.host_state, &self.run.0, handler) }
        })
    }
}

impl Class for Frame {
    type Interfaces = (IPlugFrame, IRunLoop);
}

impl IRunLoopTrait for Frame {
    unsafe fn registerEventHandler(
        &self,
        handler: *mut IEventHandler,
        fd: FileDescriptor,
    ) -> tresult {
        if !self.live() {
            return kResultFalse;
        }
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's handler, null or valid.
            unsafe { register_fd(&self.host_state, &self.run.0, handler, fd) }
        })
    }

    unsafe fn unregisterEventHandler(&self, handler: *mut IEventHandler) -> tresult {
        if !self.live() {
            return kResultFalse;
        }
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's handler, null or valid.
            unsafe { unregister_fd(&self.host_state, &self.run.0, handler) }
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
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's handler, null or valid.
            unsafe { register_timer(&self.host_state, &self.run.0, handler, milliseconds) }
        })
    }

    unsafe fn unregisterTimer(&self, handler: *mut ITimerHandler) -> tresult {
        if !self.live() {
            return kResultFalse;
        }
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's handler, null or valid.
            unsafe { unregister_timer(&self.host_state, &self.run.0, handler) }
        })
    }
}
