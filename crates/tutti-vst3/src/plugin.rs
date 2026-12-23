mod audio;

pub use audio::{AudioThread, Processing, Processor, ProcessorCounts};

use std::any::Any;
use std::fmt;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use std::sync::MutexGuard;
use tutti_buffers::{ChannelCount, Float, FloatWidth};
use tutti_param::ParamId;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadCell, MainThreadMarker};
use tutti_rt_scope::ControlDrop;
use tutti_units::{Latency, Losses, Normalized, Samples};
use tutti_vst3_sys::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, BusInfo as RawBusInfo, IAudioPresentationLatency,
    IAudioPresentationLatencyTrait, IAudioProcessor, IAudioProcessorTrait, IComponent,
    IComponentTrait, IConnectionPoint, IDataExchangeReceiver, IEditController,
    IEditControllerTrait, IProcessContextRequirements, IProcessContextRequirementsTrait,
    ParameterInfo, ProcessContext, ProcessData, ProcessSetup as RawSetup,
    RoutingInfo as RawRouting,
};
use tutti_vst3_sys::Steinberg::{FUnknown, IPluginBase, IPluginBaseTrait, int32};
use tutti_vst3_sys::{ComPtr, ComRef, ComWrapper};

use crate::audio_buffer::{AudioInput, SilenceFlags};
use crate::bus::{
    AudioBusLayout, BusFlags, BusInfo, BusLayout, BusType, Direction, IoMode, MediaType,
    ProposalReply, RoutingInfo,
};
use crate::callbacks::{
    ConnectionProxy, ContextObject, Handler, HostContext, MainState, Plain, WithExchange,
};
use crate::error::{Call, Error, ErrorKind, Failed};
use crate::events::{BlockCapacity, ContextRequirements};
use crate::exchange::Exchange;
use crate::ext::automation_state::PluginAutomationState;
use crate::ext::channel_context::PluginChannelContext;
use crate::ext::controller::PluginParams;
use crate::ext::data_exchange::{DataDispatch, DataJob, DataQueues};
use crate::ext::gui::{GuiEnv, GuiSlot, PluginGui};
use crate::ext::messaging::PluginMessaging;
use crate::ext::midi_mapping::{PluginMidiLearn, PluginMidiMapping};
use crate::ext::note_expression::{PluginKeyswitches, PluginNoteExpressions, PluginPhysicalUi};
use crate::ext::param_names::{PluginParamFunction, PluginRemapParam};
use crate::ext::prefetch::PluginPrefetchable;
use crate::ext::representation::PluginXmlRepresentation;
use crate::ext::state::PluginState;
use crate::ext::unit::{PluginProgramData, PluginUnitData, PluginUnits};
use crate::ext::walk::{Source, walk_type};
use crate::factory::{ClassInfo, Factory};
use crate::host::{Host, HostEvent, Notices};
use crate::host_state::HostState;
use crate::id::{ClassId, InterfaceId, MAX_PARAM_ID, SpeakerMask};
use crate::main_cell::MainCell;
use crate::module::{Module, drain_pending};
use crate::objects::{Fit, Scratch};
use crate::process::{OutChanges, OutEvents, Process, ProcessMode, ProcessSetup, Tail};
use crate::stream::StreamHandle;
use crate::text;
use crate::tresult::{Reading, only_ok, read, refusal};

/// The id of a plugin instance, unique in the process; the wake [`Host::with_notify`] gets names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(u64);

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl InstanceId {
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// The number.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

mod sealed {
    pub trait Sealed {}
}

/// A state of a [`Plugin`]: [`Inactive`], [`SetUp`], [`Active`]. Sealed.
pub trait State: sealed::Sealed {}

/// A state of a plugin on the main thread. Sealed.
pub trait Main: State {}

/// The states before activation: bus queries are allowed. Sealed.
pub trait PreActive: Main {}

/// The state before a (re)configuration: initialized and connected, not active. `setupProcessing` must run
/// ([`setup_processing`](Plugin::setup_processing)) before the plugin is activated.
///
/// A new plugin is `Inactive`, and so is a [`SetUp`] plugin handed back by [`Plugin::into_inactive`]:
/// VST 3 lets a host call `setupProcessing` again before activation, so every call of this state is valid
/// after a setup too.
#[derive(Debug)]
pub struct Inactive;
/// The state after `setupProcessing` (Setup Done): the plugin can be activated.
#[derive(Debug)]
pub struct SetUp;
/// The state after `setActive(true)`.
#[derive(Debug)]
pub struct Active;
/// The audio-thread context of a view of the plugin (the audio thread holds the role).
#[derive(Debug)]
pub struct Audio;

impl sealed::Sealed for Inactive {}
impl sealed::Sealed for SetUp {}
impl sealed::Sealed for Active {}
impl sealed::Sealed for Audio {}
impl State for Inactive {}
impl State for SetUp {}
impl State for Active {}
impl State for Audio {}
impl Main for Inactive {}
impl Main for SetUp {}
impl Main for Active {}
impl PreActive for Inactive {}
impl PreActive for SetUp {}

/// A borrowed pointer to the plugin's `IAudioProcessor`, owned by the `Inner` that outlives the role's use of
/// it.
#[derive(Clone, Copy)]
struct PluginPtr(NonNull<IAudioProcessor>);

impl PluginPtr {
    /// The processor as a borrowed interface pointer.
    ///
    /// # Safety
    ///
    /// The plugin object must be alive (its role not gone).
    unsafe fn com(&self) -> ComRef<'_, IAudioProcessor> {
        // SAFETY: the pointer is non-null by construction; the caller keeps the object alive.
        unsafe { ComRef::from_raw_unchecked(self.0.as_ptr()) }
    }
}

// SAFETY: the pointer is dereferenced only under the role's lock after seeing `!gone`, and `Inner::deactivate`
// sets `gone` under that lock before the plugin's object is released. The plugin's `process` is the one call
// made from the audio thread; VST 3 makes the processor callable from any one thread at a time.
unsafe impl Send for PluginPtr {}
// SAFETY: as above.
unsafe impl Sync for PluginPtr {}

/// A `getTailSamples` answer as a [`Tail`].
fn tail_of(raw: u32) -> Tail {
    match raw {
        0 => Tail::None,
        u32::MAX => Tail::Unbounded,
        n => Tail::Finite(Samples::new(n as usize)),
    }
}

/// The most buses of one media type and direction the binding reads from a plugin.
const MAX_BUSES: usize = 4096;

/// The most parameters the binding reads from a plugin.
/// The most parameters a host lists: a count above it is a plugin fault, wherever it is read.
pub(crate) const MAX_PARAMS: usize = 1 << 20;

/// What `activate` reads once: the buses of the plugin.
#[derive(Clone, Debug)]
struct Layout {
    audio_in: Vec<u32>,
    audio_out: Vec<u32>,
    event_in: Vec<u32>,
    event_out: Vec<u32>,
    /// Whether each audio bus is active, and the bus indexes of the active ones in order: the blocks carry
    /// buffers for those only.
    active_in: Vec<bool>,
    active_out: Vec<bool>,
    idx_in: Vec<usize>,
    idx_out: Vec<usize>,
    public: BusLayout,
}

/// The zeroed channels of one inactive output bus.
type SilentChannels = Box<[Box<[u64]>]>;

struct Tables {
    inputs: Box<[AudioBusBuffers]>,
    outputs: Box<[AudioBusBuffers]>,
    in_ptrs: Box<[Box<[*mut std::ffi::c_void]>]>,
    out_ptrs: Box<[Box<[*mut std::ffi::c_void]>]>,
    /// What an inactive bus is given: one zeroed channel shared by every inactive input, and zeroed channels of
    /// their own for each inactive output (a plugin may write to what it is given).
    silent_in: Box<[u64]>,
    silent_out: Box<[SilentChannels]>,
}

/// What the audio-thread role's lock protects.
pub(crate) struct ActivationState {
    gone: bool,
    processing: bool,
    last_system_time: Option<i64>,
    scratch: Scratch,
    tables: Tables,
}

// SAFETY: the raw pointers of `Tables` point into the tables' own boxes; the state is touched only under the
// role's lock.
unsafe impl Send for ActivationState {}

/// The audio-thread half of one activation: shared by the `Plugin` and its `Processor`.
pub(crate) struct Activation {
    plugin: PluginPtr,
    host_state: Arc<HostState>,
    layout: Layout,
    setup: ProcessSetup,
    width: FloatWidth,
    params: Box<[u32]>,
    /// Whether a block's context carries the system time: the plugin asks for it, or says nothing of what it
    /// asks for.
    sends_system_time: bool,
    /// What one block's input lists hold.
    input: BlockCapacity,
    span: audio::Span,
    refused_events: tutti_rt_metrics::SharedCounter<Losses>,
    refused_changes: tutti_rt_metrics::SharedCounter<Losses>,
    state: Mutex<ActivationState>,
    /// A plugin dropped on its own thread while that thread holds the role through `enter_on_main_thread`, until the
    /// `AudioThread` that holds it ends.
    parked: MainThreadCell<Box<Inner>>,
}

#[derive(Clone, Copy)]
struct Configured {
    setup: ProcessSetup,
    f32_ok: bool,
    f64_ok: bool,
    width: FloatWidth,
}

struct Controller {
    ptr: ComPtr<IEditController>,
    /// The controller is the component itself (a single-component plugin).
    single: bool,
    initialized: bool,
}

struct Proxies {
    component: ComWrapper<ConnectionProxy>,
    controller: ComWrapper<ConnectionProxy>,
}

struct Inner {
    host_state: Arc<HostState>,
    class: ClassInfo,
    main: MainThreadMarker,
    component: Option<ComPtr<IComponent>>,
    processor: Option<ComPtr<IAudioProcessor>>,
    controller: Option<Controller>,
    proxies: Option<Proxies>,
    component_initialized: bool,
    state: Arc<MainCell<MainState>>,
    gui: GuiSlot,
    /// The run loop's registrations (Linux).
    #[cfg(target_os = "linux")]
    run: std::rc::Rc<std::cell::RefCell<crate::ext::run_loop::Tables>>,
    activation: Option<Arc<Activation>>,
    configured: Option<Configured>,
    layout: Option<BusLayout>,
    /// The audio buses the app activated: `(is_output, index)`.
    bus_active: std::collections::BTreeSet<(bool, usize)>,
    /// The value the app keeps with the plugin (`Plugin::keep_until_destroyed`): dropped after `destroy`, before the
    /// host context, the exchange and the module.
    kept: Option<Box<dyn Any + Send>>,
    // Dropped after `destroy`: the plugin may call the host until then.
    _context: Box<dyn ContextObject>,
    exchange: Arc<Exchange>,
    handler: ComWrapper<Handler>,
    // Last: the library stays loaded until the plugin is gone.
    module: Module,
}

/// A plugin: the component and its controller, in state `S`.
///
/// See the module docs for the states and the threads.
pub struct Plugin<S: State = Inactive> {
    inner: ManuallyDrop<Box<Inner>>,
    _state: PhantomData<(S, *const ())>,
}

impl<S: State> fmt::Debug for Plugin<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("id", &self.inner.host_state.id)
            .field("active", &self.inner.activation.is_some())
            .finish()
    }
}

fn creating(kind: ErrorKind, reason: &'static str) -> Error {
    Error::new(Call::CreatePlugin, kind, reason)
}

/// Reads the plugin's parameter ids from `controller`; sorted and without repeats. An item that is not a
/// usable parameter is left out.
fn read_param_ids(controller: &ComPtr<IEditController>) -> Result<Vec<u32>, Error> {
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
        let raw = match mode {
            IoMode::Simple => 0,
            IoMode::Advanced => 1,
            IoMode::OfflineProcessing => 2,
        };
        // SAFETY: `[UI-thread & Created]`.
        let r = unsafe { component.setIoMode(raw) };
        crate::tresult::ok_or_not_implemented(Call::SetIoMode, r, "the plugin refused the io mode")
            .map_err(|e| e.in_call(Call::CreatePlugin).with_tresult(r))?;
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
    let offered = host
        .extensions
        .contains(crate::host::HostExtensions::DATA_EXCHANGE);
    let exchange = Arc::new(Exchange::new(
        Arc::clone(&host_state),
        factory.main.thread(),
        offered.then_some(host.data_exchange_limit),
    ));
    let context: Box<dyn ContextObject> = if offered {
        Box::new(ComWrapper::new(HostContext::<WithExchange>::new(
            Arc::clone(&host_state),
            host.name.clone(),
            host.extensions,
            Arc::clone(&exchange),
            #[cfg(target_os = "linux")]
            run_offered.then(|| crate::ext::run_loop::Registrar {
                tables: std::rc::Rc::clone(&run),
                owner: crate::ext::run_loop::Owner::Context,
            }),
        )))
    } else {
        Box::new(ComWrapper::new(HostContext::<Plain>::new(
            Arc::clone(&host_state),
            host.name.clone(),
            host.extensions,
            Arc::clone(&exchange),
            #[cfg(target_os = "linux")]
            run_offered.then(|| crate::ext::run_loop::Registrar {
                tables: std::rc::Rc::clone(&run),
                owner: crate::ext::run_loop::Owner::Context,
            }),
        )))
    };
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
    fn component(&self) -> &ComPtr<IComponent> {
        self.component
            .as_ref()
            .expect("the component lives until destroy")
    }

    fn processor(&self) -> &ComPtr<IAudioProcessor> {
        self.processor
            .as_ref()
            .expect("the processor lives until destroy")
    }

    /// The controller, the connection and the handler.
    fn finish_creation(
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

    /// Ends the plugin objects: the handler cleared, the proxies disconnected, `terminate` on the component and
    /// on a separate controller, both released, the main-only payloads taken.
    fn destroy(&mut self) {
        // The view first: it never outlives its controller, and its plugin calls the frame until it ends.
        self.gui.end(&self.host_state, &self.state, self.main);
        // The menus the plugin was lent end with the view: their targets are plugin objects, released before
        // the controller that made them is terminated.
        let menus = self
            .state
            .with(&self.host_state, |s| std::mem::take(&mut s.menus));
        if let Some(mut menus) = menus {
            menus.end_all(&self.host_state, self.main);
        }
        // A queue the plugin left open is closed here, without a word to its receiver: the plugin objects are
        // about to be terminated.
        self.exchange.end(self.main);
        if let Some(controller) = &self.controller {
            // SAFETY: the plugin's own call, on the main thread; null clears the handler.
            unsafe { controller.ptr.setComponentHandler(std::ptr::null_mut()) };
        }
        if let Some(proxies) = self.proxies.take() {
            for proxy in [&proxies.component, &proxies.controller] {
                if let Some(face) = proxy.as_com_ref::<IConnectionPoint>() {
                    proxy.unlink(face.as_ptr());
                }
            }
            proxies.component.release_main(self.main);
            proxies.controller.release_main(self.main);
        }
        if let Some(component) = &self.component
            && self.component_initialized
            && let Some(base) = component.cast::<IPluginBase>()
        {
            // SAFETY: `terminate`, once, on the main thread.
            unsafe { base.terminate() };
        }
        if let Some(controller) = self.controller.take()
            && controller.initialized
            && !controller.single
            && let Some(base) = controller.ptr.cast::<IPluginBase>()
        {
            // SAFETY: as above.
            unsafe { base.terminate() };
        }
        // The handlers the plugin registered are released before the plugin objects are.
        #[cfg(target_os = "linux")]
        crate::ext::run_loop::end_all(&self.host_state, &self.run);
        // The context stays referenced by the plugin, which may still call it: it refuses from here, so a
        // registration made while the plugin objects are released leaves nothing behind.
        self._context.end();
        self.processor = None;
        self.component = None;
        if let Some(mut state) = self.state.take(self.main) {
            state.menus.end_all(&self.host_state, self.main);
        }
        self.host_state.panics.drain();
    }

    fn deactivate(
        &mut self,
        wait: bool,
        held: Option<MutexGuard<'_, ActivationState>>,
    ) -> Result<Option<Error>, Error> {
        let Some(activation) = self.activation.clone() else {
            return Ok(None);
        };
        let busy = || {
            Error::new(
                Call::Deactivate,
                ErrorKind::Busy,
                "the audio-thread role is held",
            )
        };
        if self.host_state.threads.holds_via_enter() {
            // This thread forgot an `AudioThread`: waiting for it could never end.
            return Err(busy());
        }
        let mut state = match held {
            Some(held) => held,
            None if wait => activation.state.lock(),
            None => activation.state.try_lock().ok_or_else(busy)?,
        };
        // `gone` first: no `enter` gets in from here on. The role is held only to stop processing, which is
        // `[processing-thread]`; `setActive(false)` is `[UI-thread]` and runs with none held.
        state.gone = true;
        self.host_state.threads.set_processor_live(false);
        if state.processing {
            self.host_state.threads.hold(false);
            // SAFETY: the plugin's own call; this thread holds the role, so it is the processing thread.
            unsafe { activation.plugin.com().setProcessing(0) };
            state.processing = false;
            self.host_state.threads.release();
        }
        drop(state);
        activation.span.close(self.host_state.realtime_totals());
        // "The host guarantees that all blocks are send before the plug-in is deactivated": no block is
        // running (the role was taken), so what the plugin sent is delivered now, on this thread, and
        // the plugin may close its queues from here on, `setActive(false)` included.
        self.exchange.set_active(false);
        self.exchange.flush();
        // SAFETY: `[UI-thread & Setup Done]` with the role released.
        let result = unsafe { self.component().setActive(0) };
        self.activation = None;
        self.layout = None;
        Ok((read(result) != Reading::Ok).then(|| {
            refusal(
                Call::Deactivate,
                result,
                "the plugin refused setActive(false)",
            )
        }))
    }

    /// Tears the plugin down. The value is the plugin's refusal of `setActive(false)`, which ended the
    /// activation all the same.
    fn finish(mut self: Box<Self>, wait: bool) -> Result<Option<Error>, Box<Inner>> {
        // Without waiting, the role's lock is taken here and kept until the plugin is deactivated, so no
        // other thread can enter between the probe and the deactivation.
        let activation = self.activation.clone();
        let mut held = None;
        if self.state.is_busy(self.main) {
            // A host callback of this instance is on the stack, inside a call into the plugin: tearing the
            // plugin down here would free what that call is still using.
            if !wait {
                return Err(self);
            }
            std::mem::forget(self);
            assert!(
                std::thread::panicking(),
                "a Plugin was dropped from inside one of its own host callbacks"
            );
            return Ok(None);
        }
        if !wait && let Some(activation) = &activation {
            if self.host_state.threads.holds_via_enter() {
                return Err(self);
            }
            match activation.state.try_lock() {
                Some(guard) => held = Some(guard),
                None => return Err(self),
            }
        }
        if wait && self.activation.is_some() && self.host_state.threads.holds_via_enter() {
            // This thread holds the role through `enter_on_main_thread` and the plugin was taken out of the `&mut Plugin`
            // that came with it (`mem::replace`, `mem::swap`): waiting for the role could never end, and
            // destroying the instance under a live `AudioThread` would be a use after free. The teardown is
            // deferred to the end of that `AudioThread`, which runs on this thread. An `AudioThread` that
            // was forgotten (`mem::forget`) never ends: the plugin then stays parked, leaked.
            if let Some(activation) = self.activation.clone()
                && let Err(inner) = activation.parked.set(self)
            {
                // Another thread than the plugin's cannot hold a `Plugin` (it is `!Send`): leak, never free.
                std::mem::forget(inner);
            }
            return Ok(None);
        }
        let mut refused = None;
        if self.activation.is_some() {
            match self.deactivate(wait, held.take()) {
                Ok(answer) => refused = answer,
                Err(_) => return Err(self),
            }
        }
        drop(held);
        self.destroy();
        // The kept value goes after the plugin objects it may use, on this (the plugin's) thread, and before
        // the host context, the exchange and the module.
        drop(self.kept.take());
        Ok(refused)
    }
}

impl<S: State> Drop for Plugin<S> {
    fn drop(&mut self) {
        // SAFETY: `inner` is taken once: here, or by `into_inner`, which never runs this drop.
        let inner = unsafe { ManuallyDrop::take(&mut self.inner) };
        let main = inner.main;
        // `wait` is true, so `finish` only fails if it is not waiting.
        let _ = inner.finish(true);
        drain_pending(main);
    }
}

impl<S: State> Plugin<S> {
    fn wrap(inner: Box<Inner>) -> Self {
        Self {
            inner: ManuallyDrop::new(inner),
            _state: PhantomData,
        }
    }

    fn into_inner(self) -> Box<Inner> {
        let mut this = ManuallyDrop::new(self);
        // SAFETY: `this` is never dropped, so `inner` is taken once.
        unsafe { ManuallyDrop::take(&mut this.inner) }
    }

    fn cast<T: State>(self) -> Plugin<T> {
        Plugin::wrap(self.into_inner())
    }

    /// The instance's id.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.inner.host_state.id
    }

    /// The id of the class the plugin was created from.
    #[must_use]
    pub fn class_id(&self) -> &ClassId {
        &self.inner.class.id
    }

    /// The class the plugin was created from, as the factory listed it when the plugin was made.
    #[must_use]
    pub fn class_info(&self) -> &ClassInfo {
        &self.inner.class
    }

    /// The module the plugin came from.
    #[must_use]
    pub fn module(&self) -> &Module {
        &self.inner.module
    }

    /// Whether the plugin has an edit controller (a plugin without one is legal).
    #[must_use]
    pub fn has_controller(&self) -> bool {
        self.inner.controller.is_some()
    }

    /// Every count of the plugin in one value: cumulative except [`Counts::parked_objects`]. See [`Counts`].
    #[must_use]
    pub fn counts(&self) -> Counts {
        let host_state = &self.inner.host_state;
        Counts {
            wrong_thread_calls: host_state.refused.wrong_thread.off_realtime.get(),
            panics: host_state.panics.counts.off_realtime.get(),
            busy_calls: host_state.refused.busy.get(),
            host_events_lost: host_state.lost.commands.get(),
            menus_lost: host_state.lost.menus.get(),
            edits_lost: host_state.lost.edits.get(),
            view_resizes_lost: host_state.notices.view_resizes_lost.off_realtime.get(),
            data_requests_lost: Losses::refused(host_state.data_exchange.refused.get()),
            data_blocks_lost: host_state.data_exchange.full.get(),
            malformed_data_calls: host_state.data_exchange.malformed.get(),
            parked_objects: host_state.lot.len() as u64,
        }
    }

    /// What the plugin raised since the last take, cleared: wait-free, callable from any thread that has the
    /// plugin (it is `!Send`, so the thread that made it). What the app does for each notice is in the crate
    /// guide ("Acting on notices").
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Active, Plugin};
    ///
    /// fn after_a_call(plugin: &mut Plugin<Active>) -> bool {
    ///     // True when the plugin is to be deactivated and activated again.
    ///     plugin.take_notices().needs_reactivation()
    /// }
    /// # let _ = after_a_call;
    /// ```
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.host_state.notices.take()
    }

    /// The ordered commands the plugin queued, oldest first, each removed from the queue as it is read: read
    /// these before [`take_edits`](Self::take_edits). The iterator is lazy, as
    /// [`mpsc::Receiver::try_iter`](std::sync::mpsc::Receiver::try_iter) is: a command not yet read stays queued
    /// when the iterator is dropped, and one raised while it is read is read by it. A command made while the
    /// queue was full is counted in [`Counts::host_events_lost`].
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::HostEvent;
    /// use tutti_vst3::{Plugin, State};
    ///
    /// fn drain<S: State>(plugin: &mut Plugin<S>) {
    ///     for event in plugin.host_events() {
    ///         if let HostEvent::OpenEditor { name } = event {
    ///             println!("the plugin asks for its {name} view");
    ///         }
    ///     }
    /// }
    /// # let _ = drain::<tutti_vst3::Inactive>;
    /// ```
    pub fn host_events(&mut self) -> impl Iterator<Item = HostEvent> + '_ {
        let inner = &self.inner;
        inner.host_state.notices.begin_queue_drain();
        std::iter::from_fn(move || {
            if !inner.host_state.notices.queued() {
                return None;
            }
            inner
                .state
                .with_main(&inner.host_state, inner.main, |_| {
                    inner.handler.raised.lock().pop_command(&inner.host_state)
                })
                .flatten()
        })
    }

    /// The parameters the plugin edited since the last take, with their latest value; intermediate values of
    /// one id collapse to the last. The host carries each to the plugin's processor as a parameter change.
    ///
    /// Unlike [`host_events`](Self::host_events), which is lazy, this is a snapshot taken by the call and removed
    /// from the plugin: an edit raised while it is read waits for the next call, and dropping it unread drops
    /// what is left. It names its type, [`Edits`], because it keeps
    /// the plugin borrowed.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::{Plugin, State};
    /// use tutti_vst3::tutti_units::Normalized;
    /// use tutti_vst3::tutti_param::ParamId;
    ///
    /// /// The edits as the `(id, value)` pairs a queue to the audio thread carries.
    /// fn forward<S: State>(plugin: &mut Plugin<S>, queue: &mut Vec<(ParamId, Normalized)>) {
    ///     queue.extend(plugin.take_edits());
    /// }
    /// # let _ = forward::<tutti_vst3::Inactive>;
    /// ```
    pub fn take_edits(&mut self) -> Edits<'_> {
        let inner = &self.inner;
        let mut items = Vec::new();
        if inner.host_state.notices.begin_queue_drain() {
            items = inner
                .state
                .with_main(&inner.host_state, inner.main, |_| {
                    inner.handler.raised.lock().take_edits(&inner.host_state)
                })
                .unwrap_or_default();
        }
        Edits {
            items: items.into_iter(),
            _plugin: PhantomData,
        }
    }

    /// Asks the component for an interface by id (`queryInterface`), as an opaque ref-counted pointer with no
    /// safe method on it: `None` when the component does not offer the interface. The function is safe; using
    /// the pointer is the caller's `unsafe`, under these terms:
    ///
    /// - cast it to the C type `iid` names and call it on the thread its header names;
    /// - the [`RawInterface`] borrows the plugin and holds its own reference, so the pointer is valid until it
    ///   drops, and the plugin cannot be dropped or closed first;
    /// - the binding does not serialize such a call with its own: do not call it while an
    ///   [`AudioThread`] of this plugin runs on another thread unless the header allows it.
    ///
    /// `queryInterface` runs plugin code, so it takes `&mut self`.
    pub fn raw_component_interface(&mut self, iid: &InterfaceId) -> Option<RawInterface<'_>> {
        let component = self.inner.component.as_ref()?;
        let bytes: [std::ffi::c_char; 16] = iid.to_bytes().map(|b| b as std::ffi::c_char);
        let mut obj: *mut std::ffi::c_void = std::ptr::null_mut();
        let unknown = component.cast::<FUnknown>()?;
        // SAFETY: `bytes` is a TUID; `obj` the out-pointer.
        let r = unsafe {
            let ptr = unknown.as_ptr();
            ((*(*ptr).vtbl).queryInterface)(ptr, &bytes, &mut obj)
        };
        if read(r) != Reading::Ok {
            return None;
        }
        // SAFETY: `kResultOk` with a non-null pointer is an owned reference.
        let ptr = unsafe { ComPtr::<FUnknown>::from_raw(obj.cast()) }?;
        Some(RawInterface::new(ptr))
    }

    /// The plugin's own object: the component (`IComponent`), the one object whose other interfaces
    /// ([`raw_component_interface`](Self::raw_component_interface)) are faces of. The [`RawInterface`] holds a
    /// reference of its own and borrows the plugin.
    ///
    /// # Safety
    ///
    /// The caller takes on the binding's own invariants for every use of the pointer:
    ///
    /// - cast it to the interface it is and call only what the header allows in the plugin's current state and
    ///   on the thread each function names; never `terminate`, `initialize`, `setActive`, `setProcessing`,
    ///   `setupProcessing` or `process`, which the binding's states and roles own: a call that changes the
    ///   activation behind the binding's back breaks the rules it enforces;
    /// - never call it while an [`AudioThread`] of this plugin runs on another thread unless the header makes
    ///   the function callable from any thread, as the binding does not serialize such a call with its own;
    /// - never keep the pointer past the borrow.
    ///
    /// Calls through it do not count as a use for [`keep_until_destroyed`](Plugin::keep_until_destroyed), which
    /// only the binding's own entry points close.
    ///
    /// # Panics
    ///
    /// Never for a plugin the binding made: its component lives until the plugin is torn down, and every
    /// COM object answers `queryInterface` for `FUnknown`.
    #[must_use]
    pub unsafe fn raw_plugin(&self) -> RawInterface<'_> {
        let unknown = self
            .inner
            .component()
            .cast::<FUnknown>()
            .expect("a component is an FUnknown");
        RawInterface::new(unknown)
    }
}

impl std::fmt::Debug for Edits<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edits")
            .field("left", &self.items.len())
            .finish_non_exhaustive()
    }
}

/// The counts of one [`Plugin`], read with [`Plugin::counts`]: each cumulative and never reset, except
/// [`parked_objects`](Self::parked_objects).
///
/// A count of items the binding refused or lost is a [`Losses`]; every other count is a `u64`.
///
/// Each event is counted once, where it happens. What happened on a realtime thread (a plugin's call from
/// `process`) is in [`ProcessorCounts`], and what happened anywhere else is here, so adding the two
/// readings never counts a call twice.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counts {
    /// Host callbacks refused for the thread they came from, made off the realtime threads (those are
    /// [`ProcessorCounts::wrong_thread_calls`]). A plugin that makes such a call has a bug (the header marks
    /// each callback's thread): nothing was acted on.
    pub wrong_thread_calls: u64,
    /// Host callbacks that panicked (in app code the callback ran) off the realtime threads (those are
    /// [`ProcessorCounts::panics`]). The panic never reached C.
    pub panics: u64,
    /// Calls refused because the app held the state they need, or because they were re-entrant: the call
    /// answered the interface's refusal.
    pub busy_calls: u64,
    /// The commands the queue could not take: an end ([`EndEdit`](crate::HostEvent::EndEdit),
    /// [`FinishGroupEdit`](crate::HostEvent::FinishGroupEdit), [`ProgressFinish`](crate::HostEvent::ProgressFinish))
    /// is lost only with its start. Context menus have a count of their own
    /// ([`menus_lost`](Self::menus_lost)).
    pub host_events_lost: Losses,
    /// The context menus and menu items refused at the caps ([`MAX_MENUS`](crate::MAX_MENUS)
    /// and [`MAX_ITEMS`](crate::MAX_ITEMS)), and the host's items cut to the cap.
    pub menus_lost: Losses,
    /// The edits the carrier could not take, or the plugin sent out of range. A `performEdit` the controller
    /// sends while the app's own `set_value` is running (the controller echoing it) is not an edit and is not counted.
    pub edits_lost: Losses,
    /// The sizes an editor asked for off the main thread ([`Notices::view_resize`](Notices::view_resize))
    /// that were dropped because the cell was held at that moment: the carrier never waits. Those made on a
    /// realtime thread are [`ProcessorCounts::view_resizes_lost`].
    pub view_resizes_lost: Losses,
    /// The data-exchange calls the binding declined though they were well formed (`refused`): an `openQueue`
    /// or `closeQueue` while the plugin is active, one over the host's
    /// [limit](crate::DataExchangeLimit), one the plugin's controller cannot receive, and a
    /// `closeQueue` of a queue from inside its own receiver's delivery (answered `kResultFalse`: the delivery
    /// is on the stack, and closing under it would wait for itself). See
    /// [Data exchange](#data-exchange).
    pub data_requests_lost: Losses,
    /// The times the plugin asked for a block (`lockBlock`) and every block of its queue was taken.
    pub data_blocks_lost: Losses,
    /// The data-exchange calls that broke the header: a queue size or count of 0 or above the caps, a
    /// misaligned or null argument, an unknown queue or block, a block freed twice. (A call from the wrong
    /// thread is counted in [`wrong_thread_calls`](Self::wrong_thread_calls).)
    pub malformed_data_calls: u64,
    /// **Not cumulative**: the objects lent to this plugin that are parked now (a state stream or its
    /// attribute list, a message, or the event and parameter-change lists of a block).
    ///
    /// A plugin may call an object it is lent from any thread, keep its pointer, or `addRef` it and keep it.
    /// Nothing lent to a plugin is freed while its module lives: at the end of its life the object is parked,
    /// inert (every call answers a refusal), and then
    /// - if the count is at the host's own (the plugin never touched it, or its references look balanced) the
    ///   next request of its kind takes it back and arms it again, so such objects count once per kind (the
    ///   block's lists, one set per distinct capacity). The count is evidence, not proof: a stray `release`
    ///   that cancelled a real reference makes a held object look balanced, and that stays memory-safe,
    ///   because the object is never freed, only armed again;
    /// - if the count is above it (the plugin still holds the object) it is never reused: one is parked per
    ///   object the plugin keeps, so what this adds up to is bounded by what the plugin itself keeps.
    ///
    /// The parked objects are freed when the plugin's [`Module`] has no holder left, after its exit hook has
    /// run and the library is unloaded.
    pub parked_objects: u64,
}

/// The edited parameters: `(id, latest value)`.
#[derive(Clone)]
pub struct Edits<'a> {
    items: std::vec::IntoIter<(u32, f64)>,
    _plugin: PhantomData<&'a mut ()>,
}

impl Iterator for Edits<'_> {
    type Item = (ParamId, Normalized);

    fn next(&mut self) -> Option<Self::Item> {
        let (id, value) = self.items.next()?;
        Some((ParamId::new(id), Normalized::new(value)?))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl ExactSizeIterator for Edits<'_> {}
impl std::iter::FusedIterator for Edits<'_> {}

/// A `queryInterface` result: an opaque ref-counted pointer. `!Send`.
pub struct RawInterface<'a> {
    ptr: ComPtr<FUnknown>,
    _plugin: PhantomData<&'a mut ()>,
}

impl RawInterface<'_> {
    pub(crate) fn new(ptr: ComPtr<FUnknown>) -> Self {
        Self {
            ptr,
            _plugin: PhantomData,
        }
    }

    /// The pointer. The reference is the `RawInterface`'s: it is valid until this value drops.
    #[must_use]
    pub fn as_ptr(&self) -> *mut std::ffi::c_void {
        self.ptr.as_ptr().cast()
    }
}

impl fmt::Debug for RawInterface<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawInterface")
            .field("interface", &self.ptr.as_ptr())
            .finish_non_exhaustive()
    }
}

// ---- reading the buses ----

/// A bus index as the C ABI's `int32`.
pub(crate) fn bus_index(operation: Call, index: usize) -> Result<int32, Error> {
    int32::try_from(index).map_err(|_| {
        Error::new(
            operation,
            ErrorKind::InvalidInput,
            "the bus index does not fit an int32",
        )
    })
}

pub(crate) fn media_raw(media: MediaType) -> i32 {
    match media {
        MediaType::Audio => 0,
        MediaType::Event => 1,
    }
}

pub(crate) fn direction_raw(direction: Direction) -> i32 {
    match direction {
        Direction::Input => 0,
        Direction::Output => 1,
    }
}

impl Inner {
    fn bus_count(&self, media: MediaType, direction: Direction) -> Result<usize, Error> {
        // SAFETY: `[UI-thread & Initialized]`.
        let n = unsafe {
            self.component()
                .getBusCount(media_raw(media), direction_raw(direction))
        };
        usize::try_from(n).map_err(|_| {
            Error::malformed(
                Call::BusInfo,
                "the component counted a negative number of buses",
            )
        })
    }

    fn bus_info(
        &self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<BusInfo, Error> {
        let op = Call::BusInfo;
        // SAFETY: an all-zero `BusInfo` is valid plain data.
        let mut raw: RawBusInfo = unsafe { std::mem::zeroed() };
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe {
            self.component().getBusInfo(
                media_raw(media),
                direction_raw(direction),
                index as int32,
                &mut raw,
            )
        };
        only_ok(op, r, "the component declined to describe a bus it counted")?;
        let Ok(channels) = u32::try_from(raw.channelCount) else {
            return Err(Error::malformed(op, "a bus has a negative channel count"));
        };
        let channels = ChannelCount::try_from(channels)
            .map_err(|_| Error::malformed(op, "a bus has more channels than a host can hold"))?;
        let name = text::utf16(&raw.name)
            .ok_or_else(|| Error::malformed(op, "a bus's name has an unpaired surrogate"))?;
        let info = BusInfo::new(media, direction, channels, name)
            .with_kind(if raw.busType == 1 {
                BusType::Aux
            } else {
                BusType::Main
            })
            .with_flags(BusFlags::from_bits_retain(raw.flags));
        if media != MediaType::Audio {
            return Ok(info);
        }
        // The SDK's host sizes a bus's buffers from `BusInfo::channelCount` and never asks for the arrangement
        // (hosting/processdata.cpp), and its AU wrapper uses a bus whose arrangement is refused
        // (auwrapper/auwrapper.mm, `AUWrapper::Initialize`). So a refusal leaves the bus without one, and the two
        // counts are not compared, although they "should be always return the same information"
        // (ivstaudioprocessor.h).
        Ok(match self.arrangement(direction, index) {
            Ok(arrangement) => info.with_arrangement(arrangement),
            Err(_) => info,
        })
    }

    fn arrangement(&self, direction: Direction, index: usize) -> Result<SpeakerMask, Error> {
        let index = bus_index(Call::SetBusArrangements, index)?;
        let mut raw = 0u64;
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe {
            self.processor()
                .getBusArrangement(direction_raw(direction), index, &mut raw)
        };
        only_ok(
            Call::SetBusArrangements,
            r,
            "the plugin declined to give a bus arrangement",
        )?;
        Ok(SpeakerMask::from_bits(raw))
    }

    /// Everything `activate` needs to know of the buses, read once.
    fn read_layout(&self) -> Result<Layout, Error> {
        let read = |media, direction| -> Result<Vec<BusInfo>, Error> {
            let count = self.bus_count(media, direction)?;
            if count > MAX_BUSES {
                return Err(Error::malformed(
                    Call::BusInfo,
                    "the component counted more buses than any host supports",
                ));
            }
            (0..count)
                .map(|i| self.bus_info(media, direction, i))
                .collect()
        };
        let audio_in = read(MediaType::Audio, Direction::Input)?;
        let audio_out = read(MediaType::Audio, Direction::Output)?;
        let event_in = read(MediaType::Event, Direction::Input)?;
        let event_out = read(MediaType::Event, Direction::Output)?;
        let active = |output: bool, n: usize| -> Vec<bool> {
            (0..n)
                .map(|i| self.bus_active.contains(&(output, i)))
                .collect()
        };
        let records = |output: bool, buses: &[BusInfo]| -> Vec<AudioBusLayout> {
            buses
                .iter()
                .zip(active(output, buses.len()))
                .map(|(bus, on)| AudioBusLayout::new(bus.channels, bus.arrangement, on))
                .collect()
        };
        let public = BusLayout::new(
            records(false, &audio_in),
            records(true, &audio_out),
            event_in.iter().map(|b| u32::from(b.channels)).collect(),
            event_out.iter().map(|b| u32::from(b.channels)).collect(),
        );
        let active_in = active(false, audio_in.len());
        let active_out = active(true, audio_out.len());
        let indexes =
            |flags: &[bool]| -> Vec<usize> { (0..flags.len()).filter(|&i| flags[i]).collect() };
        Ok(Layout {
            audio_in: audio_in.iter().map(|b| u32::from(b.channels)).collect(),
            audio_out: audio_out.iter().map(|b| u32::from(b.channels)).collect(),
            event_in: event_in.iter().map(|b| u32::from(b.channels)).collect(),
            event_out: event_out.iter().map(|b| u32::from(b.channels)).collect(),
            idx_in: indexes(&active_in),
            idx_out: indexes(&active_out),
            active_in,
            active_out,
            public,
        })
    }

    fn can_process(&self, width: FloatWidth) -> bool {
        let size = match width {
            FloatWidth::F32 => 0,
            FloatWidth::F64 => 1,
        };
        // SAFETY: `(Initialized | Connected)`.
        read(unsafe { self.processor().canProcessSampleSize(size) }) == Reading::Ok
    }

    fn setup(
        &mut self,
        setup: ProcessSetup,
        width: FloatWidth,
        f32_ok: bool,
        f64_ok: bool,
    ) -> Result<(), Error> {
        let supported = match width {
            FloatWidth::F32 => f32_ok,
            FloatWidth::F64 => f64_ok,
        };
        if !supported {
            return Err(Error::new(
                Call::SetupProcessing,
                ErrorKind::Unsupported,
                "the plugin does not process samples of this type",
            ));
        }
        let mut raw = RawSetup {
            processMode: match setup.mode {
                ProcessMode::Realtime => 0,
                ProcessMode::Offline => 2,
            },
            symbolicSampleSize: match width {
                FloatWidth::F32 => 0,
                FloatWidth::F64 => 1,
            },
            maxSamplesPerBlock: i32::try_from(setup.max_block.get()).map_err(|_| {
                Error::new(
                    Call::SetupProcessing,
                    ErrorKind::InvalidInput,
                    "the largest block is above i32::MAX",
                )
            })?,
            sampleRate: setup.sample_rate.get(),
        };
        self.host_state.mark_used();
        // SAFETY: `raw` is valid for the call.
        let r = unsafe { self.processor().setupProcessing(&mut raw) };
        only_ok(
            Call::SetupProcessing,
            r,
            "the plugin refused setupProcessing",
        )?;
        self.configured = Some(Configured {
            setup,
            f32_ok,
            f64_ok,
            width,
        });
        Ok(())
    }

    /// `getProcessContextRequirements`, `None` without the interface.
    fn context_requirements(&self) -> Option<ContextRequirements> {
        let p = self.component().cast::<IProcessContextRequirements>()?;
        // SAFETY: `[UI-thread & Setup Done]`.
        Some(ContextRequirements::from_bits_retain(unsafe {
            p.getProcessContextRequirements()
        }))
    }

    fn latency(&self) -> Result<Latency, Error> {
        // SAFETY: `[UI-thread & Setup Done]`.
        let n = unsafe { self.processor().getLatencySamples() };
        Latency::new(Samples::new(n as usize))
            .ok_or_else(|| Error::malformed(Call::Latency, "the latency is not a latency"))
    }

    fn activate(
        &mut self,
        input: BlockCapacity,
        output: BlockCapacity,
    ) -> Result<Arc<Activation>, Error> {
        let op = Call::Activate;
        // `activate` is a method of `Plugin<SetUp>`, which only `setup_processing` makes, after storing this.
        let configured = self
            .configured
            .expect("a set up plugin has its configuration");
        let too_large = |capacity: BlockCapacity| {
            capacity.events.count > (1 << 20)
                || capacity.events.raw_bytes > (1 << 30)
                || capacity.changes.queues > (1 << 16)
                || capacity.changes.points > (1 << 20)
        };
        if too_large(input) || too_large(output) {
            return Err(Error::new(
                op,
                ErrorKind::InvalidInput,
                "a capacity is beyond what the binding reserves",
            ));
        }
        let layout = self.read_layout()?;
        let params = match &self.controller {
            Some(c) => read_param_ids(&c.ptr)?,
            None => Vec::new(),
        };
        let scratch = Scratch::new(
            Arc::clone(&self.host_state),
            input,
            output,
            &layout.event_in,
            &layout.event_out,
        );
        type Ptrs = Box<[Box<[*mut std::ffi::c_void]>]>;
        let table = |channels: &[u32]| -> (Box<[AudioBusBuffers]>, Ptrs) {
            let ptrs: Ptrs = channels
                .iter()
                .map(|&c| vec![std::ptr::null_mut(); (c as usize).max(1)].into_boxed_slice())
                .collect();
            let buffers = ptrs
                .iter()
                .map(|p| AudioBusBuffers {
                    numChannels: 0,
                    silenceFlags: 0,
                    __field0: AudioBusBuffers__type0 {
                        channelBuffers32: p.as_ptr().cast_mut().cast(),
                    },
                })
                .collect();
            (buffers, ptrs)
        };
        let (inputs, in_ptrs) = table(&layout.audio_in);
        let (outputs, out_ptrs) = table(&layout.audio_out);
        // The buffers of the inactive buses: zeroed, sized for the largest block of either sample type.
        let block = configured.setup.max_block.get();
        let any_inactive_in = layout.active_in.iter().any(|a| !a);
        let silent_in = vec![0u64; if any_inactive_in { block } else { 0 }].into_boxed_slice();
        let silent_out = layout
            .audio_out
            .iter()
            .zip(&layout.active_out)
            .map(|(&channels, &active)| {
                (0..if active { 0 } else { channels })
                    .map(|_| vec![0u64; block].into_boxed_slice())
                    .collect::<Box<[_]>>()
            })
            .collect::<Box<[_]>>();
        let sends_system_time = self
            .context_requirements()
            .is_none_or(|needs| needs.contains(ContextRequirements::SYSTEM_TIME));
        // SAFETY: `[UI-thread & Setup Done]`.
        let r = unsafe { self.component().setActive(1) };
        only_ok(op, r, "the plugin refused setActive(true)")?;
        // From here the plugin may not open or close a queue; what it opened inside `setActive(true)` stays.
        self.exchange.set_active(true);
        self.host_state.threads.set_processor_live(true);
        let activation = Arc::new(Activation {
            plugin: PluginPtr(
                NonNull::new(self.processor().as_ptr()).expect("a ComPtr is non-null"),
            ),
            host_state: Arc::clone(&self.host_state),
            setup: configured.setup,
            width: configured.width,
            params: params.into_boxed_slice(),
            sends_system_time,
            input,
            span: audio::Span::open(self.host_state.realtime_totals()),
            refused_events: (*scratch.refused_events).clone(),
            refused_changes: (*scratch.refused_changes).clone(),
            state: Mutex::new_initialized(ActivationState {
                gone: false,
                processing: false,
                last_system_time: None,
                scratch,
                tables: Tables {
                    inputs,
                    outputs,
                    in_ptrs,
                    out_ptrs,
                    silent_in,
                    silent_out,
                },
            }),
            layout: layout.clone(),
            parked: MainThreadCell::new(self.host_state.threads.main),
        });
        self.layout = Some(layout.public);
        self.activation = Some(Arc::clone(&activation));
        Ok(activation)
    }
}

/// What [`Plugin::close`] gives back.
#[derive(Debug)]
pub struct PluginClosed {
    /// The plugin's refusal of `setActive(false)`, when it was still active and refused.
    pub refused: Option<Error>,
}

/// What [`Plugin::deactivate`] gives back.
#[derive(Debug)]
pub struct Deactivated {
    /// The plugin, set up again.
    pub plugin: Plugin<SetUp>,
    /// The plugin's refusal of `setActive(false)`, which ended the activation all the same.
    pub refused: Option<Error>,
}

walk_type! {
    /// The buses of one media type and direction: see [`Plugin::buses`].
    Buses<'a> over BusSource<'a> => BusInfo
}

/// What [`Buses`] reads an index with.
#[derive(Clone, Copy)]
pub(crate) struct BusSource<'a> {
    inner: &'a Inner,
    media: MediaType,
    direction: Direction,
}

impl Source for BusSource<'_> {
    type Item = BusInfo;

    fn read(&mut self, index: usize) -> Result<BusInfo, Error> {
        self.inner.bus_info(self.media, self.direction, index)
    }
}

impl<S: PreActive> Plugin<S> {
    /// The buses of `media` and `direction`: `len` is `getBusCount` read once; an item the plugin refuses
    /// is that item's `Err` and the walk goes on.
    ///
    /// The header annotates the bus calls "Initialized"; every state before activation offers them.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] when the count is negative.
    pub fn buses(&self, media: MediaType, direction: Direction) -> Result<Buses<'_>, Error> {
        Ok(Buses::new(
            Call::BusInfo,
            Ok(self.inner.bus_count(media, direction)?),
            BusSource {
                inner: &self.inner,
                media,
                direction,
            },
        ))
    }

    /// One bus, by its index: its identity (`activate_bus` and the order of a block's buffers name it).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for an index the plugin does not have; [`ErrorKind::Malformed`] for a bad
    /// reply.
    pub fn bus_info(
        &self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<BusInfo, Error> {
        if index >= self.inner.bus_count(media, direction)? {
            return Err(Error::new(
                Call::BusInfo,
                ErrorKind::NotFound,
                "the plugin has no such bus",
            ));
        }
        self.inner.bus_info(media, direction, index)
    }

    /// The route `routing` takes, when the plugin answers one (`getRoutingInfo`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] for `kResultFalse` and [`ErrorKind::Unsupported`] for `kNotImplemented` (no route);
    /// [`ErrorKind::Malformed`] for a reply that cannot be legal.
    pub fn routing_info(&self, routing: &RoutingInfo) -> Result<RoutingInfo, Error> {
        let mut input = RawRouting {
            mediaType: media_raw(routing.media),
            busIndex: bus_index(Call::BusInfo, routing.bus as usize)?,
            channel: routing
                .channel
                .and_then(|c| i32::try_from(c).ok())
                .unwrap_or(-1),
        };
        let mut output = input;
        // SAFETY: both are the plugin's in- and out-parameters.
        let r = unsafe {
            self.inner
                .component()
                .getRoutingInfo(&mut input, &mut output)
        };
        match read(r) {
            Reading::Ok => {
                let media = match output.mediaType {
                    0 => MediaType::Audio,
                    1 => MediaType::Event,
                    _ => {
                        return Err(Error::malformed(
                            Call::BusInfo,
                            "a routing names a media type that does not exist",
                        ));
                    }
                };
                let bus = u32::try_from(output.busIndex).map_err(|_| {
                    Error::malformed(Call::BusInfo, "a routing names a negative bus")
                })?;
                let mut out = RoutingInfo::new(media, bus);
                if output.channel >= 0 {
                    out = out.with_channel(output.channel as u32);
                }
                Ok(out)
            }
            Reading::Other => Err(refusal(
                Call::BusInfo,
                r,
                "the plugin answered a tresult outside the set",
            )),
            _ => Err(refusal(Call::BusInfo, r, "the plugin gave no route")),
        }
    }

    /// The arrangement of an audio bus.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin declines.
    pub fn bus_arrangement(
        &self,
        direction: Direction,
        index: usize,
    ) -> Result<SpeakerMask, Error> {
        self.inner.arrangement(direction, index)
    }

    /// Offers the plugin new arrangements for some of its audio buses, of either direction
    /// (`setBusArrangements`): the call carries one arrangement per bus, each `changes` names and, for every other
    /// bus, the one `getBusArrangement` answers now, as the SDK's side chain test does
    /// (testsuite/bus/sidechainarrangement.cpp). Nothing is filled in or altered: an empty arrangement, asked for
    /// or current, is offered as it is (the SDK's wrappers send one for a bus of no channels).
    ///
    /// What the plugin did is read back with [`bus_info`](Self::bus_info) or
    /// [`bus_arrangement`](Self::bus_arrangement), whatever the reply.
    ///
    /// # Errors
    ///
    /// Before the plugin is offered anything: [`ErrorKind::InvalidInput`] for a bus named twice,
    /// [`ErrorKind::NotFound`] for a bus the plugin does not have, [`ErrorKind::Refused`] and
    /// [`ErrorKind::Malformed`] for an unnamed bus whose arrangement cannot be read (the call takes one for every
    /// bus, so give it one in `changes`). Then as
    /// [`set_bus_arrangements`](Self::set_bus_arrangements).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # use tutti_vst3::{Direction, Error, Inactive, Plugin, SpeakerMask};
    /// # fn demo(plugin: &mut Plugin<Inactive>) -> Result<(), Error> {
    /// plugin.propose_arrangements(&[(Direction::Output, 0, SpeakerMask::MONO)])?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn propose_arrangements(
        &mut self,
        changes: &[(Direction, usize, SpeakerMask)],
    ) -> Result<ProposalReply, Error> {
        let error = |kind, what| Error::new(Call::SetBusArrangements, kind, what);
        let buses = |direction| -> Result<Vec<Option<SpeakerMask>>, Error> {
            let count = self.inner.bus_count(MediaType::Audio, direction)?;
            if count > MAX_BUSES {
                return Err(Error::malformed(
                    Call::BusInfo,
                    "the component counted more buses than any host supports",
                ));
            }
            Ok(vec![None; count])
        };
        let mut inputs = buses(Direction::Input)?;
        let mut outputs = buses(Direction::Output)?;
        for &(direction, index, mask) in changes {
            let list = match direction {
                Direction::Input => &mut inputs,
                Direction::Output => &mut outputs,
            };
            let slot = list
                .get_mut(index)
                .ok_or_else(|| error(ErrorKind::NotFound, "no such audio bus"))?;
            if slot.replace(mask).is_some() {
                return Err(error(
                    ErrorKind::InvalidInput,
                    "a bus is given two arrangements",
                ));
            }
        }
        let complete = |direction, list: Vec<Option<SpeakerMask>>| {
            list.into_iter()
                .enumerate()
                .map(|(index, asked)| {
                    asked.map_or_else(|| self.inner.arrangement(direction, index), Ok)
                })
                .collect::<Result<Vec<_>, Error>>()
        };
        let inputs = complete(Direction::Input, inputs)?;
        let outputs = complete(Direction::Output, outputs)?;
        self.set_bus_arrangements(&inputs, &outputs)
    }

    /// Offers the plugin an arrangement per audio bus (`setBusArrangements`): [`ProposalReply::Accepted`] when
    /// it took them, [`ProposalReply::Adapted`] when it kept or chose others.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for more buses than an `int32` counts, or a count of arrangements that is
    /// not the plugin's count of audio buses (the plugin is not called); [`ErrorKind::Refused`] and
    /// [`ErrorKind::Malformed`] for the plugin's answer.
    pub fn set_bus_arrangements(
        &mut self,
        inputs: &[SpeakerMask],
        outputs: &[SpeakerMask],
    ) -> Result<ProposalReply, Error> {
        let (Ok(ni), Ok(no)) = (
            int32::try_from(inputs.len()),
            int32::try_from(outputs.len()),
        ) else {
            return Err(Error::new(
                Call::SetBusArrangements,
                ErrorKind::InvalidInput,
                "too many buses",
            ));
        };
        // The header: the host delivers as many arrangements as the plugin has buses.
        if self.inner.bus_count(MediaType::Audio, Direction::Input)? != inputs.len()
            || self.inner.bus_count(MediaType::Audio, Direction::Output)? != outputs.len()
        {
            return Err(Error::new(
                Call::SetBusArrangements,
                ErrorKind::InvalidInput,
                "the arrangements are not one per audio bus of the plugin",
            ));
        }
        let mut ins: Vec<u64> = inputs.iter().map(|m| m.bits()).collect();
        let mut outs: Vec<u64> = outputs.iter().map(|m| m.bits()).collect();
        // SAFETY: the arrays are valid for the counts; the plugin reads them during the call.
        let r = unsafe {
            self.inner
                .processor()
                .setBusArrangements(ins.as_mut_ptr(), ni, outs.as_mut_ptr(), no)
        };
        match read(r) {
            Reading::Ok => Ok(ProposalReply::Accepted),
            Reading::False => Ok(ProposalReply::Adapted),
            _ => Err(refusal(
                Call::SetBusArrangements,
                r,
                "the plugin refused the bus arrangements",
            )),
        }
    }

    /// Activates a bus (`activateBus(.., true)`); all buses start inactive. Allowed before `setupProcessing` as
    /// a widening of the header's "Setup Done".
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin declines.
    pub fn activate_bus(
        &mut self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<(), Error> {
        self.set_bus_active(media, direction, index, true)
    }

    /// Deactivates a bus (`activateBus(.., false)`). As [`activate_bus`](Self::activate_bus).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin declines.
    pub fn deactivate_bus(
        &mut self,
        media: MediaType,
        direction: Direction,
        index: usize,
    ) -> Result<(), Error> {
        self.set_bus_active(media, direction, index, false)
    }

    fn set_bus_active(
        &mut self,
        media: MediaType,
        direction: Direction,
        index: usize,
        active: bool,
    ) -> Result<(), Error> {
        let index_raw = bus_index(Call::ActivateBus, index)?;
        // SAFETY: `[UI-thread]`.
        let r = unsafe {
            self.inner.component().activateBus(
                media_raw(media),
                direction_raw(direction),
                index_raw,
                u8::from(active),
            )
        };
        only_ok(
            Call::ActivateBus,
            r,
            "the plugin refused to (de)activate the bus",
        )?;
        if media == MediaType::Audio {
            let key = (direction == Direction::Output, index);
            if active {
                self.inner.bus_active.insert(key);
            } else {
                self.inner.bus_active.remove(&key);
            }
        }
        Ok(())
    }
}

impl Plugin<Inactive> {
    /// Keeps `value` until the plugin is destroyed: the app's own value, one per plugin, which the binding
    /// never looks inside.
    ///
    /// The value is dropped after the plugin objects are terminated and released and before the host context,
    /// the data-exchange state and the module, on the plugin's thread, as part of the teardown of
    /// [`close`](Plugin::close), of a drop and of the deferred teardown of a plugin swapped out under
    /// [`enter_on_main_thread`](Plugin::enter_on_main_thread). It is dropped exactly once.
    ///
    /// The value must be given before the plugin is used. The calls that make it (`createInstance`,
    /// `initialize`, the controller, the connection, and the component's state given to a separate controller)
    /// do not count. A plugin is used by a call that the header of a companion API forbids before its bind: a state load ([`load_component`](crate::PluginState::load_component), [`load_controller`](crate::PluginState::load_controller)),
    /// the editor's `createView` ([`create_editor`]), and
    /// [`setup_processing`](Plugin::setup_processing) (`setupProcessing`): a refused `setup_processing` hands the plugin back used,
    /// and so does [`into_inactive`](Plugin::into_inactive) on a plugin that was set up. `setActive` and `getProcessContextRequirements`
    /// need a configured plugin, so it has been used by their types. [`activate_bus`](Plugin::activate_bus)
    /// and the reads of a bus or a parameter do not count. The plugin is used once the call reaches it, not when
    /// it succeeds, and stays used; a call refused before it reaches the plugin does not count.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the plugin has been used, or when it holds a value already.
    /// `value` is dropped on this thread in both cases.
    ///
    /// [`create_editor`]: crate::PluginGui::create_editor
    pub fn keep_until_destroyed(&mut self, value: Box<dyn Any + Send>) -> Result<(), Error> {
        const SET: Call = Call::KeepUntilDestroyed;
        if self.inner.host_state.is_used() {
            return Err(Error::new(
                SET,
                ErrorKind::InvalidInput,
                "the plugin has already been used",
            ));
        }
        if self.inner.kept.is_some() {
            return Err(Error::new(
                SET,
                ErrorKind::InvalidInput,
                "the plugin holds a value already",
            ));
        }
        self.inner.kept = Some(value);
        Ok(())
    }

    /// Whether the plugin processes samples of type `F` (`canProcessSampleSize`): only here.
    #[must_use]
    pub fn can_process<F: Float>(&self) -> bool {
        self.inner.can_process(F::WIDTH)
    }

    /// Sets the plugin up (`setupProcessing`) for samples of type `F`; asks `canProcessSampleSize` for both
    /// sample types and keeps the answers.
    ///
    /// # Errors
    ///
    /// "set up processing": [`ErrorKind::Unsupported`] when the plugin cannot process `F`;
    /// [`ErrorKind::Refused`] when `setupProcessing` does not answer `kResultOk`. The plugin comes back in
    /// the [`Failed`].
    pub fn setup_processing<F: Float>(
        self,
        setup: ProcessSetup,
    ) -> Result<Plugin<SetUp>, Failed<Inactive>> {
        let mut this = self;
        let f32_ok = this.inner.can_process(FloatWidth::F32);
        let f64_ok = this.inner.can_process(FloatWidth::F64);
        match this.inner.setup(setup, F::WIDTH, f32_ok, f64_ok) {
            Ok(()) => Ok(this.cast()),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not configured",
            }),
        }
    }
}

impl Plugin<SetUp> {
    /// Marks the plugin [`Inactive`] again, without calling it: the plugin is initialized, connected and not
    /// active, and `setupProcessing` has to run ([`setup_processing`](Plugin::setup_processing)) before it is activated.
    ///
    /// VST 3 lets a host call `setupProcessing` again before activation, which is what
    /// [`Inactive`] to [`SetUp`] does, so every call of an `Inactive` plugin is valid after a setup. The
    /// binding's records stay as they were: the plugin stays used for
    /// [`keep_until_destroyed`](Plugin::keep_until_destroyed), the sample widths
    /// `canProcessSampleSize` answered are asked again by the next `setup_processing`, and the last setup is replaced
    /// by the next one that succeeds (activation is reached only through a successful `setup_processing`).
    #[must_use]
    pub fn into_inactive(self) -> Plugin<Inactive> {
        self.cast()
    }

    /// Sets the plugin up again (`setupProcessing`): the SDK's own host calls it after `setActive(false)`.
    ///
    /// # Errors
    ///
    /// As for `Plugin<Inactive>::setup_processing`, with the answers `canProcessSampleSize` gave then.
    pub fn setup_processing<F: Float>(
        self,
        setup: ProcessSetup,
    ) -> Result<Plugin<SetUp>, Failed<SetUp>> {
        let mut this = self;
        let (f32_ok, f64_ok) = this
            .inner
            .configured
            .map_or((true, true), |c| (c.f32_ok, c.f64_ok));
        match this.inner.setup(setup, F::WIDTH, f32_ok, f64_ok) {
            Ok(()) => Ok(this),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not configured",
            }),
        }
    }

    /// The plugin's latency in samples (`getLatencySamples`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] for a latency no `Latency` holds.
    pub fn latency(&self) -> Result<Latency, Error> {
        self.inner.latency()
    }

    /// The plugin's tail (`getTailSamples`): `0` is none, `u32::MAX` is unbounded.
    #[must_use]
    pub fn tail(&self) -> Tail {
        // SAFETY: `[UI-thread & Setup Done]`.
        tail_of(unsafe { self.inner.processor().getTailSamples() })
    }

    /// What the plugin needs of the process context, `None` when it has no `IProcessContextRequirements`: a
    /// plugin without it (any plugin before VST 3.7) is sent the whole context, so the app fills in everything it
    /// has.
    #[must_use]
    pub fn context_requirements(&self) -> Option<ContextRequirements> {
        self.inner.context_requirements()
    }

    /// Activates every bus the plugin flags `kDefaultActive`: policy the app opts into.
    ///
    /// # Errors
    ///
    /// The first bus that cannot be read or activated.
    pub fn activate_default_buses(&mut self) -> Result<(), Error> {
        for media in [MediaType::Audio, MediaType::Event] {
            for direction in [Direction::Input, Direction::Output] {
                let infos: Vec<BusInfo> =
                    self.buses(media, direction)?.collect::<Result<_, _>>()?;
                for (index, info) in infos.iter().enumerate() {
                    if info.flags.contains(BusFlags::DEFAULT_ACTIVE) {
                        self.activate_bus(media, direction, index)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Activates the plugin (`setActive(true)`) and splits it into the main-thread `Plugin<Active>` and the
    /// [`Processor`].
    ///
    /// Reserves, before `setActive(true)`, everything `process` needs, so the audio thread allocates
    /// nothing: lists for blocks of `input` from the app and of `output` from the plugin. No bus is activated here ([`activate_default_buses`](Self::activate_default_buses) does).
    ///
    /// # Errors
    ///
    /// "activate": [`ErrorKind::InvalidInput`] for a capacity the memory cannot hold,
    /// [`ErrorKind::Refused`] when `setActive(true)` does not answer `kResultOk`, [`ErrorKind::Malformed`]
    /// for a bus or parameter the plugin described badly. The plugin comes back as [`SetUp`].
    pub fn activate(
        self,
        input: BlockCapacity,
        output: BlockCapacity,
    ) -> Result<(Plugin<Active>, Processor), Failed<SetUp>> {
        let mut this = self;
        match this.inner.activate(input, output) {
            Ok(activation) => Ok((this.cast(), Processor::new(activation))),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not activated",
            }),
        }
    }
}

impl Plugin<Active> {
    /// Takes the audio-thread role on this thread, which is also the plugin's main thread (an offline bounce),
    /// for as long as the [`AudioThread`] lives.
    ///
    /// Returns the [`AudioThread`] and the plugin, as `split_at_mut` returns two halves: one lifetime ties both
    /// borrows to the [`AudioThread`], so the plugin stays mutably borrowed while the [`AudioThread`] is used
    /// (it drops after the last use of either), whether or not the returned `&mut Plugin` is. The borrow keeps
    /// the plugin from being dropped, closed, deactivated or moved by name meanwhile, and the main-thread
    /// calls the app makes go through the returned `&mut Plugin`. A plugin swapped out of that borrow
    /// (`mem::replace`, `mem::swap`) and dropped meanwhile is torn down when this [`AudioThread`] ends. Hold the [`AudioThread`] for one block, as with [`Processor::enter`]. A
    /// processor on another thread uses [`Processor::enter`], which refuses on the plugin's thread.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `processor` is not this plugin's current activation's (an ended
    /// activation's included), [`ErrorKind::Busy`] when the role is held.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Active, Plugin, Processor};
    ///
    /// fn block(plugin: &mut Plugin<Active>, processor: &mut Processor) -> Result<(), tutti_vst3::Error> {
    ///     let (mut audio, plugin) = plugin.enter_on_main_thread(processor)?;
    ///     let processing = audio.start_processing()?;
    ///     // processing.process(..)?;
    ///     plugin.host_events().for_each(drop); // a main-thread call, through the returned borrow
    ///     Ok(())
    /// }
    /// # let _ = block;
    /// ```
    pub fn enter_on_main_thread<'a>(
        &'a mut self,
        processor: &'a mut Processor,
    ) -> Result<(AudioThread<'a>, &'a mut Plugin<Active>), Error> {
        let own = matches!(&self.inner.activation, Some(activation) if Arc::ptr_eq(activation, &processor.activation));
        if !own {
            return Err(Error::new(
                Call::Enter,
                ErrorKind::InvalidInput,
                "the processor belongs to another plugin or activation",
            ));
        }
        let guard = processor.take(audio::Thread::Plugin)?;
        Ok((
            AudioThread {
                activation: &processor.activation,
                guard: ManuallyDrop::new(guard),
                here: true,
            },
            self,
        ))
    }

    /// Deactivates the plugin: takes the role itself, so no block is running, stops processing if it is on
    /// and calls `setActive(false)`.
    ///
    /// A plugin that refuses `setActive(false)` is deactivated all the same: it comes back set up in
    /// [`Deactivated::plugin`], and [`Deactivated::refused`] holds its answer.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Busy`] when the calling thread forgot (`mem::forget`) an [`AudioThread`] of this plugin: one of
    /// [`enter_on_main_thread`](Self::enter_on_main_thread) keeps the plugin borrowed, so the call does not compile while it lives.
    pub fn deactivate(self) -> Result<Deactivated, Failed<Active>> {
        let mut this = self;
        match this.inner.deactivate(true, None) {
            Ok(refused) => Ok(Deactivated {
                plugin: this.cast(),
                refused,
            }),
            Err(error) => Err(Failed {
                plugin: this,
                error,
                text: "the plugin was not deactivated",
            }),
        }
    }

    /// The buses read at activation: no call into the plugin.
    ///
    /// # Panics
    ///
    /// Never: an active plugin has read its layout.
    #[must_use]
    pub fn bus_layout(&self) -> &BusLayout {
        self.inner
            .layout
            .as_ref()
            .expect("an active plugin has a layout")
    }

    /// The latency, to read after each activation.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] for a latency no `Latency` holds.
    pub fn latency(&self) -> Result<Latency, Error> {
        self.inner.latency()
    }

    /// The plugin's tail (`getTailSamples`): `0` is none, `u32::MAX` is unbounded. It can change with the
    /// parameters: read it again after a change.
    #[must_use]
    pub fn tail(&self) -> Tail {
        // SAFETY: `[UI-thread & Setup Done]`.
        tail_of(unsafe { self.inner.processor().getTailSamples() })
    }

    /// The arrangement of an audio bus, from the layout read at activation.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for a bus the plugin does not have, [`ErrorKind::Refused`] for one whose
    /// arrangement it declined to give.
    pub fn bus_arrangement(
        &self,
        direction: Direction,
        index: usize,
    ) -> Result<SpeakerMask, Error> {
        let error = |kind, what| Error::new(Call::SetBusArrangements, kind, what);
        self.bus_layout()
            .audio(direction)
            .get(index)
            .ok_or_else(|| error(ErrorKind::NotFound, "the plugin has no such bus"))?
            .arrangement()
            .ok_or_else(|| {
                error(
                    ErrorKind::Refused,
                    "the plugin declined to give a bus arrangement",
                )
            })
    }

    /// Tells the plugin the latency from the bus to the interface; `0` is none or unknown.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] when the plugin has no `IAudioPresentationLatency`;
    /// [`ErrorKind::Refused`] otherwise.
    pub fn set_presentation_latency(
        &mut self,
        direction: Direction,
        bus: usize,
        latency: Latency,
    ) -> Result<(), Error> {
        let op = Call::SetPresentationLatency;
        let Some(p) = self.inner.component().cast::<IAudioPresentationLatency>() else {
            return Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the plugin has no IAudioPresentationLatency",
            ));
        };
        let bus = bus_index(op, bus)?;
        // SAFETY: `[UI-thread & Activated]`.
        let r = unsafe {
            p.setAudioPresentationLatencySamples(
                direction_raw(direction),
                bus,
                latency.get().get() as u32,
            )
        };
        match read(r) {
            Reading::Ok => Ok(()),
            Reading::NotImplemented => Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the plugin does not take a presentation latency",
            )
            .with_tresult(r)),
            _ => Err(refusal(
                op,
                r,
                "the plugin refused the presentation latency",
            )),
        }
    }
}

impl<S: Main> Plugin<S> {
    /// Ends the plugin without waiting: deactivates if needed, terminates and releases.
    ///
    /// A plugin that refuses `setActive(false)` is torn down all the same, and [`PluginClosed::refused`] holds its
    /// answer. A drop ends the plugin the same way and says nothing: `close` is the call that reports.
    ///
    /// # Errors
    ///
    /// A [`Failed`] ("close the plugin", [`ErrorKind::Busy`]) giving the plugin back while another thread
    /// holds the [`AudioThread`], or this one forgot it: retry later. `Failed` is `!Send`; `?` converts it to
    /// an [`Error`] in a function that returns one (the plugin is then dropped), and
    /// [`into_inner`](Failed::into_inner) keeps it to retry.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Plugin, State};
    ///
    /// fn shut<S: tutti_vst3::Main>(mut plugin: Plugin<S>) {
    ///     // `close` never waits: while another thread holds the audio-thread role it gives the plugin back.
    ///     while let Err(busy) = plugin.close() {
    ///         plugin = busy.into_inner();
    ///         std::thread::yield_now();
    ///     }
    /// }
    /// # let _ = shut::<tutti_vst3::Inactive>;
    /// ```
    pub fn close(self) -> Result<PluginClosed, Failed<S>> {
        let inner = self.into_inner();
        let main = inner.main;
        match inner.finish(false) {
            Ok(refused) => {
                drain_pending(main);
                Ok(PluginClosed { refused })
            }
            Err(inner) => Err(Failed {
                plugin: Plugin::wrap(inner),
                text: "the plugin was not closed",
                error: Error::new(
                    Call::Close,
                    ErrorKind::Busy,
                    "the plugin's audio-thread role is held or one of its host callbacks is running",
                ),
            }),
        }
    }
}

/// What a view of the controller, the state or the connection needs of a plugin, borrowed from it.
#[derive(Clone, Copy)]
pub(crate) struct Parts<'a> {
    pub(crate) component: &'a ComPtr<IComponent>,
    pub(crate) controller: Option<&'a ComPtr<IEditController>>,
    pub(crate) host_state: &'a Arc<HostState>,
    pub(crate) edits: &'a MainCell<MainState>,
    pub(crate) main: MainThreadMarker,
}

impl Inner {
    fn parts(&self) -> Parts<'_> {
        Parts {
            component: self.component(),
            controller: self.controller.as_ref().map(|c| &c.ptr),
            host_state: &self.host_state,
            edits: &self.state,
            main: self.main,
        }
    }
}

impl<S: Main> Plugin<S> {
    /// The edit controller's parameters, `None` when the plugin has no controller. See
    /// [Controller](#controller).
    pub fn params(&mut self) -> Option<PluginParams<'_, S>> {
        PluginParams::new(self.inner.parts())
    }

    /// The plugin's units and programs, `None` when its controller has no `IUnitInfo`. See
    /// [Units](#unit).
    pub fn units(&mut self) -> Option<PluginUnits<'_, S>> {
        PluginUnits::new(self.inner.parts())
    }

    /// The plugin's note expressions, `None` when its controller has no `INoteExpressionController`. See
    /// [Note expression](#note-expression).
    pub fn note_expressions(&mut self) -> Option<PluginNoteExpressions<'_, S>> {
        PluginNoteExpressions::new(self.inner.parts())
    }

    /// The plugin's key switches, `None` when its controller has no `IKeyswitchController`. See
    /// [Note expression](#note-expression).
    pub fn keyswitches(&mut self) -> Option<PluginKeyswitches<'_, S>> {
        PluginKeyswitches::new(self.inner.parts())
    }

    /// The plugin's physical UI mapping, `None` when its controller has no
    /// `INoteExpressionPhysicalUIMapping`. See [Note expression](#note-expression).
    pub fn physical_ui(&mut self) -> Option<PluginPhysicalUi<'_, S>> {
        PluginPhysicalUi::new(self.inner.parts())
    }

    /// The plugin's MIDI controller mapping, `None` when its controller has neither `IMidiMapping` nor
    /// `IMidiMapping2`. See [MIDI mapping](#midi-mapping).
    pub fn midi_mapping(&mut self) -> Option<PluginMidiMapping<'_, S>> {
        PluginMidiMapping::new(self.inner.parts())
    }

    /// The plugin's MIDI learn, `None` when its controller has neither `IMidiLearn` nor `IMidiLearn2`. See
    /// [MIDI mapping](#midi-mapping).
    pub fn midi_learn(&mut self) -> Option<PluginMidiLearn<'_, S>> {
        PluginMidiLearn::new(self.inner.parts())
    }

    /// The plugin's channel context listener, `None` when its controller has no `IInfoListener`. See
    /// [Channel context](#channel-context).
    pub fn channel_context(&mut self) -> Option<PluginChannelContext<'_, S>> {
        PluginChannelContext::new(self.inner.parts())
    }

    /// The plugin's XML representation, `None` when its controller has no `IXmlRepresentationController`.
    /// See [Representation](#representation).
    pub fn xml_representation(&mut self) -> Option<PluginXmlRepresentation<'_, S>> {
        PluginXmlRepresentation::new(self.inner.parts())
    }

    /// The plugin's automation state listener, `None` when its controller has no `IAutomationState`. See
    /// [Automation state](#automation-state).
    pub fn automation_state(&mut self) -> Option<PluginAutomationState<'_, S>> {
        PluginAutomationState::new(self.inner.parts())
    }

    /// The plugin's prefetch support, `None` when its component has no `IPrefetchableSupport`. See
    /// [Prefetch](#prefetch).
    pub fn prefetchable(&mut self) -> Option<PluginPrefetchable<'_, S>> {
        PluginPrefetchable::new(self.inner.parts())
    }

    /// The plugin's parameters by function, `None` when its controller has no `IParameterFunctionName`. See
    /// [Param names](#param-names).
    pub fn param_function(&mut self) -> Option<PluginParamFunction<'_, S>> {
        PluginParamFunction::new(self.inner.parts())
    }

    /// The plugin's compatible parameters, `None` when its controller has no `IRemapParamID`. See
    /// [Param names](#param-names).
    pub fn remap_param(&mut self) -> Option<PluginRemapParam<'_, S>> {
        PluginRemapParam::new(self.inner.parts())
    }

    /// The data of the plugin's programs, `None` when its component has no `IProgramListData`. See
    /// [Units](#unit).
    pub fn program_data(&mut self) -> Option<PluginProgramData<'_, S>> {
        PluginProgramData::new(self.inner.parts())
    }

    /// The data of the plugin's units, `None` when its component has no `IUnitData`. See
    /// [Units](#unit).
    pub fn unit_data(&mut self) -> Option<PluginUnitData<'_, S>> {
        PluginUnitData::new(self.inner.parts())
    }

    /// Runs the item at `index` of the context menu that waits for a choice, and ends that menu. `index` is into
    /// the list [`HostMenu::popup`](crate::HostMenu::popup) was given when it answered
    /// [`Popup::Later`](crate::Popup::Later). A host item runs as
    /// [`run_host_item`](crate::HostMenu::run_host_item), a plugin item as its target's `executeMenuItem`. The
    /// target may call the host from inside, and may ask for another menu. See
    /// [Context menu](#context-menu).
    ///
    /// # Errors
    ///
    /// All "run a context menu item". [`ErrorKind::Gone`] when no menu is waiting (it was run, dismissed or
    /// replaced, or the view was destroyed); [`ErrorKind::NotFound`] for an index outside the list;
    /// [`ErrorKind::InvalidInput`] for a disabled item, a separator or a group's start or end. The menu still
    /// waits after those two. For an answer other than `kResultOk` the kind the `tresult` names
    /// ([`ErrorKind::Refused`] for `kResultFalse`, also for a host item that did not run or panicked); the
    /// menu has ended. [`ErrorKind::Busy`] from inside one of the plugin's own host callbacks.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{ErrorKind, Main, Plugin};
    ///
    /// /// What the app's own menu answered, some frames after `popup`.
    /// fn picked<S: Main>(plugin: &mut Plugin<S>, choice: Option<usize>) -> Result<(), tutti_vst3::Error> {
    ///     let Some(index) = choice else {
    ///         plugin.dismiss_menu();
    ///         return Ok(());
    ///     };
    ///     match plugin.run_menu_item(index) {
    ///         // The plugin's view closed while the menu was on screen.
    ///         Err(error) if error.kind() == ErrorKind::Gone => Ok(()),
    ///         result => result,
    ///     }
    /// }
    /// # let _ = picked::<tutti_vst3::Active>;
    /// ```
    pub fn run_menu_item(&mut self, index: usize) -> Result<(), Error> {
        let inner = &*self.inner;
        crate::menu::run(&inner.state, &inner.host_state, inner.main, index)
    }

    /// Ends the context menu that waits for a choice, running nothing. Without one it does nothing.
    pub fn dismiss_menu(&mut self) {
        let inner = &*self.inner;
        crate::menu::dismiss(&inner.state, &inner.host_state, inner.main);
    }

    /// The plugin's editor, `None` when the plugin has no edit controller. See [GUI](#gui).
    pub fn gui(&mut self) -> Option<PluginGui<'_, S>> {
        let inner = &mut *self.inner;
        let controller = &inner.controller.as_ref()?.ptr;
        let parts = Parts {
            component: inner.component.as_ref()?,
            controller: Some(controller),
            host_state: &inner.host_state,
            edits: &inner.state,
            main: inner.main,
        };
        Some(PluginGui::new(parts, controller, &mut inner.gui))
    }

    /// The plugin's run loop, driven by the app. See [Run loop](#run-loop).
    #[cfg(target_os = "linux")]
    #[cfg_attr(docsrs, doc(cfg(target_os = "linux")))]
    pub fn run_loop(&mut self) -> crate::ext::run_loop::RunLoop<'_, S> {
        crate::ext::run_loop::RunLoop::new(&self.inner.run)
    }

    /// The plugin's state: the component's blob and the controller's. See [State](#state).
    pub fn state(&mut self) -> PluginState<'_, S> {
        PluginState::new(self.inner.parts(), self.inner.class.id)
    }

    /// The connection to the plugin's two halves. See [Messaging](#messaging).
    pub fn messaging(&mut self) -> PluginMessaging<'_, S> {
        PluginMessaging::new(self.inner.parts())
    }

    /// Hands the data-exchange blocks the plugin sent to the receivers of the queues that asked for the main
    /// thread: the number of blocks and queues. Call it when [`Notices::changed`] holds
    /// [`Changed::DATA_BLOCKS`](crate::Changed::DATA_BLOCKS), or whenever convenient: with nothing
    /// waiting it does nothing. The receivers run on this thread, inside this call. A queue whose receiver
    /// asked for a background thread is delivered by a [`DataJob`] ([`data_job`](Self::data_job)).
    /// See [Data exchange](#data-exchange).
    pub fn dispatch_data(&mut self) -> DataDispatch {
        self.inner.exchange.dispatch()
    }

    /// The delivery of the blocks the queues whose receivers asked for a background thread have waiting, as an
    /// inert value the app runs on a thread of its choice ([`DataJob::run`]); `None` when no such queue has a
    /// block waiting. The binding starts no thread. It makes a job and takes nothing from the plugin.
    ///
    /// A second job made before the first ran covers the same blocks: whichever runs first delivers them
    /// and the other finds none. See [Data exchange](#data-exchange).
    pub fn data_job(&mut self) -> Option<DataJob> {
        let queues = self.inner.exchange.background_pending();
        (!queues.is_empty()).then(|| DataJob::new(queues, self.inner.module.clone()))
    }

    /// The queues the plugin has open, with what each asked for and how many blocks wait. See
    /// [Data exchange](#data-exchange).
    #[must_use]
    pub fn data_queues(&self) -> DataQueues<'_> {
        DataQueues::new(&self.inner.exchange)
    }
}
