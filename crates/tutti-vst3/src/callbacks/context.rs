//! The context object `initialize` is given, and the factory's.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::sync::Arc;

use tutti_vst3_sys::Steinberg::Vst::{
    DataExchangeBlock, IAudioProcessor, IDataExchangeHandlerTrait, IHostApplication,
    IHostApplicationTrait, IPlugInterfaceSupportTrait, String128,
};
use tutti_vst3_sys::Steinberg::{
    FUnknown, TBool, TUID, kInvalidArgument, kResultFalse, kResultOk, tresult, uint32,
};
use tutti_vst3_sys::{Class, ComWrapper, InterfaceList};

use crate::exchange::Exchange;
use crate::host::HostExtensions;
use crate::host_run_loop::{Registrar, RegistrarCell};
use crate::host_state::HostState;

use super::attributes::{Own, create_instance, write_name};

/// The interfaces the binding has a safe method for, per piece: what `isPlugInterfaceSupported` says
/// `kResultTrue` to.
fn supported_interface(iid: &TUID, extensions: HostExtensions) -> bool {
    use tutti_vst3_sys::Steinberg::IPlugViewContentScaleSupport_iid;
    use tutti_vst3_sys::Steinberg::Vst::{
        IAudioPresentationLatency_iid, IAudioProcessor_iid, IComponent_iid, IConnectionPoint_iid,
        IContextMenuTarget_iid, IDataExchangeReceiver_iid, IEditController_iid,
        IParameterFinder_iid, IProcessContextRequirements_iid,
    };
    [
        IComponent_iid,
        IAudioProcessor_iid,
        IEditController_iid,
        IConnectionPoint_iid,
        IAudioPresentationLatency_iid,
        IProcessContextRequirements_iid,
        // The editor: the binding calls `IParameterFinder` and `IPlugViewContentScaleSupport` on a view.
        IParameterFinder_iid,
        IPlugViewContentScaleSupport_iid,
    ]
    .contains(iid)
        // The menu's target is the host's own, handed out for the host's items, once menus are offered.
        || (iid == &IContextMenuTarget_iid
            && extensions.contains(HostExtensions::COMPONENT_HANDLER_3))
        // The receiver of the blocks a plugin's processor sends, once the exchange is offered.
        || (iid == &IDataExchangeReceiver_iid
            && extensions.contains(HostExtensions::DATA_EXCHANGE))
}

/// The interfaces a host context answers `queryInterface` for.
///
/// `tutti-vst3-sys` fixes an object's interface list in its type, so the context is one type per list: the
/// exchange's face is in the list only when the app offered it. A plugin that asks the context for an
/// `IDataExchangeHandler` it does not have gets `kNoInterface`, which is how the SDK's own helper decides to
/// send its blocks as messages.
pub(crate) trait Faces: 'static {
    /// The interfaces, the first being the object's `FUnknown` identity.
    type List: InterfaceList;
}

/// The context of an app that did not offer the data exchange.
pub(crate) struct Plain;

/// The context of an app that offered the data exchange.
pub(crate) struct WithExchange;

/// The context a plugin is initialized with: `IHostApplication`, `IPlugInterfaceSupport`, on Linux
/// `IRunLoop`, and `IDataExchangeHandler` when the app offered it.
pub(crate) struct HostContext<F: Faces> {
    pub(crate) host_state: Arc<HostState>,
    name: String,
    extensions: HostExtensions,
    exchange: Arc<Exchange>,
    pub(crate) run: RegistrarCell,
    _faces: PhantomData<fn() -> F>,
}

impl<F: Faces> HostContext<F> {
    pub(crate) fn new(
        host_state: Arc<HostState>,
        name: String,
        extensions: HostExtensions,
        exchange: Arc<Exchange>,
        run: Option<Registrar>,
    ) -> Self {
        Self {
            run: RegistrarCell::new(host_state.threads.main, run),
            host_state,
            name,
            extensions,
            exchange,
            _faces: PhantomData,
        }
    }

    /// The plugin has ended: the run loop answers `kNotImplemented` from here and holds nothing.
    pub(crate) fn end(&self) {
        self.run.release(&self.host_state);
    }
}

impl<F: Faces> Class for HostContext<F> {
    type Interfaces = F::List;
}

/// What a plugin instance holds of its host context, whichever interfaces it answers.
pub(crate) trait ContextObject {
    /// The context's `FUnknown`, to give to `initialize`.
    fn unknown(&self) -> Option<*mut FUnknown>;
    /// The plugin has ended.
    fn end(&self);
}

impl<F: Faces> ContextObject for ComWrapper<HostContext<F>> {
    fn unknown(&self) -> Option<*mut FUnknown> {
        self.as_com_ref::<FUnknown>().map(|r| r.as_ptr())
    }

    fn end(&self) {
        HostContext::end(self);
    }
}

impl<F: Faces> IHostApplicationTrait for HostContext<F> {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        self.host_state
            .guarded(kResultFalse, || write_name(&self.name, name))
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            if !self.host_state.threads.is_main_context() || self.host_state.threads.is_realtime() {
                self.host_state.refuse_thread();
                if !obj.is_null() {
                    // SAFETY: non-null, the plugin's.
                    unsafe { obj.write(std::ptr::null_mut()) };
                }
                return kResultFalse;
            }
            // SAFETY: the plugin's pointers, checked inside.
            unsafe { create_instance(&Own::of(&self.host_state), cid, iid, obj) }
        })
    }
}

impl<F: Faces> IPlugInterfaceSupportTrait for HostContext<F> {
    unsafe fn isPlugInterfaceSupported(&self, iid: *const TUID) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            if iid.is_null() {
                return kInvalidArgument;
            }
            // SAFETY: non-null, the plugin's `TUID`.
            if supported_interface(unsafe { &*iid }, self.extensions) {
                kResultOk
            } else {
                kResultFalse
            }
        })
    }
}

impl<F: Faces> IDataExchangeHandlerTrait for HostContext<F> {
    unsafe fn openQueue(
        &self,
        processor: *mut IAudioProcessor,
        block_size: uint32,
        num_blocks: uint32,
        alignment: uint32,
        user_context: uint32,
        out_id: *mut uint32,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's pointers; `open` only compares `processor` and checks `out_id`.
            unsafe {
                self.exchange.open(
                    processor,
                    block_size,
                    num_blocks,
                    alignment,
                    user_context,
                    out_id,
                )
            }
        })
    }

    unsafe fn closeQueue(&self, queue_id: uint32) -> tresult {
        self.host_state
            .guarded(kResultFalse, || self.exchange.close(queue_id))
    }

    unsafe fn lockBlock(&self, queue_id: uint32, block: *mut DataExchangeBlock) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            // SAFETY: the plugin's `block`, null or writable; `lock` checks it.
            unsafe { self.exchange.lock(queue_id, block) }
        })
    }

    unsafe fn freeBlock(
        &self,
        queue_id: uint32,
        block_id: uint32,
        send_to_controller: TBool,
    ) -> tresult {
        self.host_state.guarded(kResultFalse, || {
            self.exchange
                .free(queue_id, block_id, send_to_controller != 0)
        })
    }
}

/// The context `setHostContext` gets: `IHostApplication` only, no per-host state.
pub(crate) struct FactoryContext {
    own: Own,
}

impl FactoryContext {
    pub(crate) fn new() -> Self {
        Self {
            own: Own::default(),
        }
    }
}

impl Class for FactoryContext {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for FactoryContext {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        self.own
            .run(kResultFalse, || write_name("tutti-vst3", name))
    }

    unsafe fn createInstance(
        &self,
        cid: *mut TUID,
        iid: *mut TUID,
        obj: *mut *mut c_void,
    ) -> tresult {
        self.own.run(kResultFalse, || {
            // SAFETY: the plugin's pointers, checked inside.
            unsafe { create_instance(&self.own, cid, iid, obj) }
        })
    }
}
