//! The connection proxy between the component and the controller.

use std::sync::Arc;

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_vst3_sys::Steinberg::Vst::{IConnectionPoint, IConnectionPointTrait, IMessage};
use tutti_vst3_sys::Steinberg::{kResultFalse, tresult};
use tutti_vst3_sys::{Class, ComPtr, ComWrapper};

use crate::host_state::HostState;
use crate::main_cell::MainCell;
use crate::tresult::{Reading, read};

struct ProxyState {
    src: ComPtr<IConnectionPoint>,
    dst: Option<ComPtr<IConnectionPoint>>,
}

/// Sits between the two components: the plugin sees the proxy, never the other component, so the
/// binding can refuse a message from the wrong thread.
pub(crate) struct ConnectionProxy {
    host_state: Arc<HostState>,
    state: MainCell<ProxyState>,
}

impl ConnectionProxy {
    pub(crate) fn new(
        main: MainThreadId,
        host_state: Arc<HostState>,
        src: ComPtr<IConnectionPoint>,
    ) -> ComWrapper<ConnectionProxy> {
        ComWrapper::new(ConnectionProxy {
            state: MainCell::new(main, ProxyState { src, dst: None }),
            host_state,
        })
    }

    /// The SDK's `ConnectionProxy::connect`: the destination is stored before `src.connect(this)`,
    /// and cleared when `src` does not answer `kResultTrue`.
    pub(crate) fn link(
        &self,
        this: *mut IConnectionPoint,
        other: ComPtr<IConnectionPoint>,
        main: MainThreadMarker,
    ) -> tresult {
        let _ = main;
        // The destination is stored before `src.connect(this)`, and the cell is released before the call: a
        // plugin whose `connect` answers through this proxy (the SDK's own does) finds it free.
        let Some(src) = self.state.with(&self.host_state, |s| {
            if s.dst.is_some() {
                return None;
            }
            s.dst = Some(other);
            Some(s.src.clone())
        }) else {
            return kResultFalse;
        };
        let Some(src) = src else {
            return kResultFalse;
        };
        // SAFETY: `this` is the proxy's own live face; `src` is the plugin's connection point.
        let r = unsafe { src.connect(this) };
        if read(r) != Reading::Ok {
            let _ = self.state.with(&self.host_state, |s| s.dst = None);
        }
        r
    }

    /// Disconnects: the destination cleared, then `src.disconnect(this)` with the cell free.
    pub(crate) fn unlink(&self, this: *mut IConnectionPoint) {
        let src = self
            .state
            .with(&self.host_state, |s| s.dst.take().map(|_| s.src.clone()))
            .flatten();
        if let Some(src) = src {
            // SAFETY: as in `link`.
            unsafe { src.disconnect(this) };
        }
    }

    pub(crate) fn release_main(&self, main: MainThreadMarker) {
        drop(self.state.take(main));
    }
}

impl Class for ConnectionProxy {
    type Interfaces = (IConnectionPoint,);
}

impl IConnectionPointTrait for ConnectionProxy {
    unsafe fn connect(&self, _other: *mut IConnectionPoint) -> tresult {
        kResultFalse
    }

    unsafe fn disconnect(&self, _other: *mut IConnectionPoint) -> tresult {
        kResultFalse
    }

    unsafe fn notify(&self, message: *mut IMessage) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // The destination is cloned out of the cell and the cell released before the call: a plugin that
            // answers from inside its `notify` through this proxy finds it free.
            let Some(Some(dst)) = self.state.with(&self.host_state, |s| s.dst.clone()) else {
                return kResultFalse;
            };
            // SAFETY: `message` is the plugin's, valid for the call.
            unsafe { dst.notify(message) }
        })
    }
}
