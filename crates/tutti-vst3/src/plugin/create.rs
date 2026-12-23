//! Making a plugin: its two halves initialized, connected and given their state.

use std::sync::Arc;

use tutti_vst3_sys::Steinberg::Vst::{
    IAudioProcessor, IComponent, IComponentTrait, IConnectionPoint, IDataExchangeReceiver,
    IEditController, IEditControllerTrait, ParameterInfo,
};
use tutti_vst3_sys::Steinberg::{IPluginBase, IPluginBaseTrait, int32};
use tutti_vst3_sys::{ComPtr, ComWrapper};

use crate::bus::IoMode;
use crate::callbacks::{
    ConnectionProxy, ContextObject, Handler, HostContext, MainState, Plain, WithExchange,
};
use crate::error::{Call, Error, ErrorKind};
use crate::exchange::Exchange;
use crate::ext::gui::{GuiEnv, GuiSlot};
use crate::factory::Factory;
use crate::host::Host;
use crate::host_state::HostState;
use crate::id::{ClassId, MAX_PARAM_ID};
use crate::main_cell::MainCell;
use crate::module::drain_pending;
use crate::stream::StreamHandle;
use crate::tresult::{Reading, only_ok, read, refusal};

use super::states::Inactive;
use super::{Controller, Inner, InstanceId, MAX_PARAMS, Plugin, Proxies};

fn creating(kind: ErrorKind, reason: &'static str) -> Error {
    Error::new(Call::CreatePlugin, kind, reason)
}

/// Reads the plugin's parameter ids from `controller`; sorted and without repeats. An item that is not a
/// usable parameter is left out.
pub(super) fn read_param_ids(controller: &ComPtr<IEditController>) -> Result<Vec<u32>, Error> {
    // SAFETY: a plain query.
    let count = unsafe { controller.getParameterCount() };
    let Ok(count) = usize::try_from(count) else {
        return Err(Error::malformed(
            Call::ParamsInfo,
            "the controller counted a negative number of parameters",
        ));
    };
    if count > MAX_PARAMS {
        return Err(Error::malformed(
            Call::ParamsInfo,
            "the controller counted more parameters than any host supports",
        ));
    }
    let mut ids = Vec::new();
    for index in 0..count {
        // SAFETY: an all-zero `ParameterInfo` is valid plain data.
        let mut info: ParameterInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is the plugin's out-parameter.
        let r = unsafe { controller.getParameterInfo(index as int32, &mut info) };
        // A parameter the plugin cannot describe, or whose id VST 3 reserves, is that item's error (the
        // parameter enumeration reports it); the plugin is still made and the item takes no edits.
        if read(r) != Reading::Ok || info.id > MAX_PARAM_ID {
            continue;
        }
        ids.push(info.id);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// `setIoMode`: a plugin that does not implement it takes the mode as told.
fn set_io_mode(component: &ComPtr<IComponent>, mode: IoMode) -> Result<(), Error> {
    let raw = match mode {
        IoMode::Simple => 0,
        IoMode::Advanced => 1,
        IoMode::OfflineProcessing => 2,
    };
    // SAFETY: `[UI-thread & Created]`.
    let r = unsafe { component.setIoMode(raw) };
    crate::tresult::ok_or_not_implemented(Call::SetIoMode, r, "the plugin refused the io mode")
        .map_err(|e| e.in_call(Call::CreatePlugin).with_tresult(r))
}

fn offers_data_exchange(host: &Host) -> bool {
    host.extensions
        .contains(crate::host::HostExtensions::DATA_EXCHANGE)
}

/// The context object `initialize` is given. It offers data exchange only when the host does.
fn host_context(
    host: &Host,
    host_state: &Arc<HostState>,
    exchange: &Arc<Exchange>,
    #[cfg(target_os = "linux")] run: Option<
        std::rc::Rc<std::cell::RefCell<crate::ext::run_loop::Tables>>,
    >,
) -> Box<dyn ContextObject> {
    #[cfg(target_os = "linux")]
    let registrar = || {
        run.map(|tables| crate::ext::run_loop::Registrar {
            tables,
            owner: crate::ext::run_loop::Owner::Context,
        })
    };
    if offers_data_exchange(host) {
        Box::new(ComWrapper::new(HostContext::<WithExchange>::new(
            Arc::clone(host_state),
            host.name.clone(),
            host.extensions,
            Arc::clone(exchange),
            #[cfg(target_os = "linux")]
            registrar(),
        )))
    } else {
        Box::new(ComWrapper::new(HostContext::<Plain>::new(
            Arc::clone(host_state),
            host.name.clone(),
            host.extensions,
            Arc::clone(exchange),
            #[cfg(target_os = "linux")]
            registrar(),
        )))
    }
}

/// Creates the plugin of `class`: see [`Factory::create_plugin`].
pub(crate) fn create(
    factory: &Factory<'_>,
    class: &ClassId,
    host: &Host,
    io_mode: Option<IoMode>,
) -> Result<Plugin<Inactive>, Error> {
    drain_pending(factory.main);
    let class_info = factory
        .class_info(class)
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => Error::new(
                Call::CreatePlugin,
                ErrorKind::NotFound,
                "the factory lists no such class",
            ),
            _ => error,
        })?;
    let host_state = Arc::new(HostState::new(
        InstanceId::next(),
        factory.main.thread(),
        host.notify.clone(),
    ));
    factory.module.data.adopt(Arc::clone(&host_state.lot));
    let component = factory.raw_create::<IComponent>(class)?;
    let processor = component.cast::<IAudioProcessor>().ok_or_else(|| {
        creating(
            ErrorKind::Unsupported,
            "the component has no IAudioProcessor",
        )
    })?;
    let base = component
        .cast::<IPluginBase>()
        .ok_or_else(|| creating(ErrorKind::Unsupported, "the component has no IPluginBase"))?;
    if let Some(mode) = io_mode {
        set_io_mode(&component, mode)?;
    }

    // `getControllerClassId` is `[UI-thread & Created]`: after `setIoMode`, before `initialize`. Only
    // `kResultOk` names a separate controller.
    let mut controller_class = [0 as std::ffi::c_char; 16];
    // SAFETY: `controller_class` is a TUID out-parameter.
    let mut separate =
        read(unsafe { component.getControllerClassId(&mut controller_class) }) == Reading::Ok;

    let mut main_state = MainState::new();
    main_state.menu_host = host.context_menu.clone();
    let state = Arc::new(MainCell::new(factory.main.thread(), main_state));
    #[cfg(target_os = "linux")]
    let run = std::rc::Rc::new(std::cell::RefCell::new(
        crate::ext::run_loop::Tables::default(),
    ));
    #[cfg(target_os = "linux")]
    let run_offered = host
        .extensions
        .contains(crate::host::HostExtensions::RUN_LOOP);
    let exchange = Arc::new(Exchange::new(
        Arc::clone(&host_state),
        factory.main.thread(),
        offers_data_exchange(host).then_some(host.data_exchange_limit),
    ));
    let context = host_context(
        host,
        &host_state,
        &exchange,
        #[cfg(target_os = "linux")]
        run_offered.then(|| std::rc::Rc::clone(&run)),
    );
    let handler = ComWrapper::new(Handler::new(
        Arc::clone(&host_state),
        host.extensions,
        Arc::clone(&state),
        host.command_capacity,
        host.edit_capacity,
    ));
    let context_unknown = context
        .unknown()
        .ok_or_else(|| creating(ErrorKind::Malformed, "the host context has no FUnknown"))?;
    // SAFETY: `initialize` is `[UI-thread & Created]`; the context outlives the plugin object.
    let r = unsafe { base.initialize(context_unknown) };
    if read(r) != Reading::Ok {
        // "If the method does NOT return kResultOk, the object is released": no `terminate`.
        return Err(refusal(
            Call::CreatePlugin,
            r,
            "the component's initialize did not answer kResultOk",
        ));
    }
    drop(base);
    if !separate {
        // The SDK's `PlugProvider` asks again once the component is initialized: some plugins answer only then.
        // SAFETY: `controller_class` is a TUID out-parameter; the component is initialized.
        separate =
            read(unsafe { component.getControllerClassId(&mut controller_class) }) == Reading::Ok;
    }

    let mut inner = Box::new(Inner {
        host_state: Arc::clone(&host_state),
        class: class_info,
        main: factory.main,
        component: Some(component),
        processor: Some(processor),
        controller: None,
        proxies: None,
        component_initialized: true,
        state,
        gui: GuiSlot::new(GuiEnv {
            gui: host.gui.clone(),
            #[cfg(target_os = "linux")]
            run: run_offered.then(|| std::rc::Rc::clone(&run)),
        }),
        #[cfg(target_os = "linux")]
        run,
        activation: None,
        configured: None,
        layout: None,
        bus_active: std::collections::BTreeSet::new(),
        kept: None,
        _context: context,
        exchange,
        handler,
        module: factory.module.clone(),
    });
    if let Err(error) = inner.finish_creation(factory, separate, &controller_class, host) {
        // Terminate what was initialized, in the reverse of the creation order.
        inner.destroy();
        return Err(error);
    }
    Ok(Plugin::wrap(inner))
}

impl Inner {
    /// The controller, the connection and the handler.
    pub(super) fn finish_creation(
        &mut self,
        factory: &Factory<'_>,
        separate: bool,
        controller_class: &[std::ffi::c_char; 16],
        host: &Host,
    ) -> Result<(), Error> {
        let component = self.component().clone();
        if separate {
            let class = ClassId::from_bytes(controller_class.map(|b| b as u8));
            let controller = factory.raw_create::<IEditController>(&class)?;
            let base = controller.cast::<IPluginBase>().ok_or_else(|| {
                creating(ErrorKind::Unsupported, "the controller has no IPluginBase")
            })?;
            let context = self._context.unknown().ok_or_else(|| {
                creating(ErrorKind::Malformed, "the host context has no FUnknown")
            })?;
            // SAFETY: `[UI-thread & Created]`.
            let r = unsafe { base.initialize(context) };
            if read(r) != Reading::Ok {
                return Err(refusal(
                    Call::CreatePlugin,
                    r,
                    "the controller's initialize did not answer kResultOk",
                ));
            }
            self.controller = Some(Controller {
                ptr: controller,
                single: false,
                initialized: true,
            });
        } else if let Some(single) = component.cast::<IEditController>() {
            // The single-component probe, after `initialize` (the SDK's own order).
            self.controller = Some(Controller {
                ptr: single,
                single: true,
                initialized: false,
            });
        }
        if self.exchange.is_offered()
            && let Some(controller) = &self.controller
            && let Some(receiver) = controller.ptr.cast::<IDataExchangeReceiver>()
        {
            // The receiver of a two-component plugin is its controller's, and of a single-component one the
            // component's own: known before the plugin can ask for a queue (it may in `connect`).
            self.exchange.arm(receiver);
        }
        if let Some(controller) = &self.controller {
            let ids = read_param_ids(&controller.ptr)?;
            self.handler
                .raised
                .lock()
                .reset_edit_ids(&self.host_state, &ids, host.edit_capacity);
            if let Some(handler) = self
                .handler
                .as_com_ref::<tutti_vst3_sys::Steinberg::Vst::IComponentHandler>()
            {
                // SAFETY: `[UI-thread & Initialized]`; the handler outlives the controller's use of it
                // (`destroy` clears it).
                let r = unsafe { controller.ptr.setComponentHandler(handler.as_ptr()) };
                only_ok(
                    Call::CreatePlugin,
                    r,
                    "the controller refused the component handler",
                )?;
            }
        }
        if let Some(controller) = &self.controller {
            let (controller, single) = (controller.ptr.clone(), controller.single);
            // One object is not connected to itself (`PlugProvider`); it is told its component state as any
            // controller is (`basewrapper.cpp`).
            if !single {
                self.connect(&component, &controller)?;
            }
            self.tell_component_state(&component, &controller);
        }
        Ok(())
    }

    /// Gives the controller the component's state, so that its parameters are the component's from the start, as
    /// the SDK's own wrapper does (`basewrapper.cpp`). As there, a side that refuses is no failure of the creation.
    ///
    /// These calls do not count as a use of the plugin: no companion API forbids them before its bind.
    fn tell_component_state(
        &self,
        component: &ComPtr<IComponent>,
        controller: &ComPtr<IEditController>,
    ) {
        let main = self.main.thread();
        let stream = StreamHandle::writer(main, Some(Arc::clone(&self.host_state)), None);
        // SAFETY: `[UI-thread & Connected]`; the stream lives for the length of the call.
        let saved = read(unsafe { component.getState(stream.as_ptr()) }) == Reading::Ok;
        let bytes = match stream.finish(Call::CreatePlugin) {
            Ok(bytes) if saved && !bytes.is_empty() => bytes,
            _ => return,
        };
        let stream = StreamHandle::reader(bytes, main, Some(Arc::clone(&self.host_state)), None);
        // SAFETY: as above.
        unsafe { controller.setComponentState(stream.as_ptr()) };
    }

    /// The SDK's `connectComponents`: each side behind a proxy, the destination stored before `connect`.
    fn connect(
        &mut self,
        component: &ComPtr<IComponent>,
        controller: &ComPtr<IEditController>,
    ) -> Result<(), Error> {
        let component_cp = component.cast::<IConnectionPoint>().ok_or_else(|| {
            creating(
                ErrorKind::Malformed,
                "the component of a two-component plugin has no IConnectionPoint",
            )
        })?;
        let controller_cp = controller.cast::<IConnectionPoint>().ok_or_else(|| {
            creating(
                ErrorKind::Malformed,
                "the controller of a two-component plugin has no IConnectionPoint",
            )
        })?;
        let main = self.main.thread();
        let proxy_c =
            ConnectionProxy::new(main, Arc::clone(&self.host_state), component_cp.clone());
        let proxy_k =
            ConnectionProxy::new(main, Arc::clone(&self.host_state), controller_cp.clone());
        let face = |w: &ComWrapper<ConnectionProxy>| {
            w.as_com_ref::<IConnectionPoint>()
                .map(|r| r.as_ptr())
                .unwrap_or(std::ptr::null_mut())
        };
        // componentCP->connect(controllerICP), then controllerCP->connect(componentICP).
        let r = proxy_c.link(face(&proxy_c), controller_cp, self.main);
        let ok1 = read(r) == Reading::Ok;
        self.proxies = Some(Proxies {
            component: proxy_c,
            controller: proxy_k,
        });
        if !ok1 {
            return Err(refusal(
                Call::Connect,
                r,
                "the component's connect did not answer kResultTrue",
            ));
        }
        let proxies = self.proxies.as_ref().expect("just set");
        let r = proxies
            .controller
            .link(face(&proxies.controller), component_cp, self.main);
        only_ok(
            Call::Connect,
            r,
            "the controller's connect did not answer kResultTrue",
        )?;
        Ok(())
    }
}
