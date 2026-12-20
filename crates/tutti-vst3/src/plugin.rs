//! `ivstcomponent.h` and the lifecycle half of `ivstaudioprocessor.h`: the plugin, its states and the audio
//! thread.
//!
//! A [`Plugin<S>`] owns the component and, when separate, the edit controller. `S` is the state:
//!
//! ```text
//! create_plugin ─► Plugin<Inactive> ──configure──► Plugin<SetUp> ──activate──► (Plugin<Active>, Processor)
//!                        (terminate only)             ▲  │ configure                    │
//!                                                     │  ▼                              │ deactivate(self)
//!                                                     └── Plugin<SetUp> ◄───────────────┘
//! ```
//!
//! `Inactive` is the state after creation: initialized and connected. `SetUp` is Setup Done (after
//! `setupProcessing`); `Active` is Activated. Processing is not a typestate: it is the audio role's flag
//! ([`AudioThread::start_processing`]). Each call is where its header annotation puts it; where the binding
//! allows more, the method's doc says so.
//!
//! [`activate`](Plugin::activate) splits the plugin into the `Plugin<Active>` (main thread) and a
//! [`Processor`] (any thread, `Send`). The audio thread takes the role with [`Processor::enter`] for one block.
//! [`deactivate`](Plugin::deactivate) takes the role itself, so no block is running when `setActive(false)` is
//! called.
//!
//! The crate documentation has the whole lifecycle with a runnable example, the threading model and the poll
//! loop; this module's items are the types and calls it names.
//!
//! # Examples
//!
//! The states in types: each call consumes the plugin and gives it back in the next state.
//!
//! ```no_run
//! use tutti_vst3::events::EventCapacity;
//! use tutti_vst3::param_changes::ChangeCapacity;
//! use tutti_vst3::plugin::{Inactive, Plugin, Processor};
//! use tutti_vst3::process::ProcessSetup;
//!
//! fn start(plugin: Plugin<Inactive>, setup: ProcessSetup) -> Result<Processor, tutti_vst3::Error> {
//!     let mut plugin = plugin.configure::<f32>(setup)?;
//!     plugin.activate_default_buses()?;
//!     let (_plugin, processor) =
//!         plugin.activate(EventCapacity::default(), ChangeCapacity::default())?;
//!     Ok(processor) // a real host keeps `_plugin` (it is `!Send`) and moves the `Processor` away
//! }
//! # let _ = start;
//! ```
//!
//! # Panics
//!
//! Dropping a `Plugin` on the thread that holds its [`AudioThread`] leaks the plugin and panics (unless the
//! thread is already unwinding): destroying the instance under a live `AudioThread` would be a use after
//! free.
//!
//! # Threads
//!
//! `Plugin<S>` is `!Send`: every controller and component call is `[UI-thread]`, and `!Send` keeps `terminate`
//! on the creating thread.

use std::fmt;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use std::sync::MutexGuard;
use tutti_buffers::{Float, FloatWidth};
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadMarker;
use tutti_rt_scope::ControlDrop;
use tutti_units::{Latency, Losses, Normalized, ParamId, Samples};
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
use crate::error::{
    ActivateError, CloseError, ConfigureError, DeactivateError, Error, ErrorKind, Operation,
};
use crate::events::{ContextRequirements, EventCapacity};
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
use crate::id::{ClassId, InterfaceId, MAX_PARAM_ID, SpeakerMask};
use crate::main_cell::MainCell;
use crate::module::{Module, drain_pending};
use crate::objects::{Fit, Scratch};
use crate::param_changes::ChangeCapacity;
use crate::process::{OutChanges, OutEvents, Process, ProcessMode, ProcessSetup, Tail};
use crate::shared::Shared;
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

/// The state after creation: initialized and connected; `setupProcessing` has not run.
#[derive(Debug)]
pub struct Inactive;
/// What [`Plugin::deactivate`] gives back: the plugin as [`SetUp`], and the refusal when the plugin answered
/// `setActive(false)` with anything but `kResultOk` (the plugin is deactivated all the same).
#[derive(Debug)]
#[non_exhaustive]
pub struct Deactivated {
    plugin: Plugin<SetUp>,
    refusal: Option<Error>,
}

impl Deactivated {
    /// The plugin, set up and inactive.
    #[must_use]
    pub fn into_plugin(self) -> Plugin<SetUp> {
        self.plugin
    }

    /// The plugin and the refusal of `setActive(false)`, if the plugin made one.
    #[must_use]
    pub fn into_parts(self) -> (Plugin<SetUp>, Option<Error>) {
        (self.plugin, self.refusal)
    }

    /// The refusal of `setActive(false)`, if the plugin made one.
    #[must_use]
    pub fn refusal(&self) -> Option<&Error> {
        self.refusal.as_ref()
    }
}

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

pub(crate) struct RoleState {
    gone: bool,
    processing: bool,
    last_system_time: Option<i64>,
    scratch: Scratch,
    tables: Tables,
    refused: tutti_rt_metrics::SharedCounter<Losses>,
}

// SAFETY: the raw pointers of `Tables` point into the tables' own boxes; the state is touched only under the
// role's lock.
unsafe impl Send for RoleState {}

pub(crate) struct Role {
    plugin: PluginPtr,
    shared: Arc<Shared>,
    layout: Layout,
    setup: ProcessSetup,
    width: FloatWidth,
    params: Box<[u32]>,
    change_capacity: ChangeCapacity,
    refused_events: tutti_rt_metrics::SharedCounter<Losses>,
    refused_changes: tutti_rt_metrics::SharedCounter<Losses>,
    refused_blocks: tutti_rt_metrics::SharedCounter<Losses>,
    state: Mutex<RoleState>,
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
    shared: Arc<Shared>,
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
    role: Option<Arc<Role>>,
    configured: Option<Configured>,
    layout: Option<BusLayout>,
    /// The audio buses the app activated: `(is_output, index)`.
    bus_active: std::collections::BTreeSet<(bool, usize)>,
    // Dropped after `destroy`: the plugin may call the host until then.
    _context: Box<dyn ContextObject>,
    exchange: Arc<Exchange>,
    _handler: ComWrapper<Handler>,
    // Last: the library stays loaded until the plugin is gone.
    module: Module,
}

/// A plugin: the component and its controller, in state `S`.
///
/// See the [module docs](self) for the states and the threads.
pub struct Plugin<S: State = Inactive> {
    inner: ManuallyDrop<Box<Inner>>,
    _state: PhantomData<(S, *const ())>,
}

impl<S: State> fmt::Debug for Plugin<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("id", &self.inner.shared.id)
            .field("active", &self.inner.role.is_some())
            .finish()
    }
}

fn creating(kind: ErrorKind, reason: &'static str) -> Error {
    Error::new(Operation::CreatePlugin, kind, reason)
}

/// Reads the plugin's parameter ids from `controller`; sorted and without repeats. An item that is not a
/// usable parameter is left out.
fn read_param_ids(controller: &ComPtr<IEditController>) -> Result<Vec<u32>, Error> {
    // SAFETY: a plain query.
    let count = unsafe { controller.getParameterCount() };
    let Ok(count) = usize::try_from(count) else {
        return Err(Error::malformed(
            Operation::ParamsInfo,
            "the controller counted a negative number of parameters",
        ));
    };
    if count > MAX_PARAMS {
        return Err(Error::malformed(
            Operation::ParamsInfo,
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
    let class_info = factory.class_info(class)?.ok_or_else(|| {
        Error::new(
            Operation::CreatePlugin,
            ErrorKind::NotFound,
            "the factory lists no such class",
        )
    })?;
    let shared = Arc::new(Shared::new(
        InstanceId::next(),
        factory.main.thread(),
        host.notify.clone(),
    ));
    factory.module.data.adopt(Arc::clone(shared.lot()));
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
        crate::tresult::ok_or_not_implemented(
            Operation::SetIoMode,
            r,
            "the plugin refused the io mode",
        )
        .map_err(|e| Error::new(Operation::CreatePlugin, e.kind(), e.reason()).with_tresult(r))?;
    }

    // `getControllerClassId` is `[UI-thread & Created]`: after `setIoMode`, before `initialize`. Only
    // `kResultOk` names a separate controller.
    let mut controller_class = [0 as std::ffi::c_char; 16];
    // SAFETY: `controller_class` is a TUID out-parameter.
    let mut separate =
        read(unsafe { component.getControllerClassId(&mut controller_class) }) == Reading::Ok;

    let main_cell_ids = Vec::<u32>::new();
    let mut main_state = MainState::new(host.command_capacity, main_cell_ids, host.edit_capacity);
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
        Arc::clone(&shared),
        factory.main.thread(),
        offered.then_some(host.data_exchange_limit),
    ));
    let context: Box<dyn ContextObject> = if offered {
        Box::new(ComWrapper::new(HostContext::<WithExchange>::new(
            Arc::clone(&shared),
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
            Arc::clone(&shared),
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
        Arc::clone(&shared),
        host.extensions,
        Arc::clone(&state),
    ));
    let context_unknown = context
        .unknown()
        .ok_or_else(|| creating(ErrorKind::Malformed, "the host context has no FUnknown"))?;
    // SAFETY: `initialize` is `[UI-thread & Created]`; the context outlives the plugin object.
    let r = unsafe { base.initialize(context_unknown) };
    if read(r) != Reading::Ok {
        // "If the method does NOT return kResultOk, the object is released": no `terminate`.
        return Err(refusal(
            Operation::CreatePlugin,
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
        shared: Arc::clone(&shared),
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
        role: None,
        configured: None,
        layout: None,
        bus_active: std::collections::BTreeSet::new(),
        _context: context,
        exchange,
        _handler: handler,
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
                    Operation::CreatePlugin,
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
            self.state
                .with(&self.shared, |s| s.reset_edit_ids(ids, host.edit_capacity));
            if let Some(handler) = self
                ._handler
                .as_com_ref::<tutti_vst3_sys::Steinberg::Vst::IComponentHandler>()
            {
                // SAFETY: `[UI-thread & Initialized]`; the handler outlives the controller's use of it
                // (`destroy` clears it).
                let r = unsafe { controller.ptr.setComponentHandler(handler.as_ptr()) };
                only_ok(
                    Operation::CreatePlugin,
                    r,
                    "the controller refused the component handler",
                )?;
            }
        }
        if let (false, Some(controller)) = (
            self.controller.as_ref().is_none_or(|c| c.single),
            self.controller.as_ref(),
        ) {
            self.connect(&component, &controller.ptr.clone())?;
        }
        Ok(())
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
        let proxy_c = ConnectionProxy::new(main, Arc::clone(&self.shared), component_cp.clone());
        let proxy_k = ConnectionProxy::new(main, Arc::clone(&self.shared), controller_cp.clone());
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
                Operation::Connect,
                r,
                "the component's connect did not answer kResultTrue",
            ));
        }
        let proxies = self.proxies.as_ref().expect("just set");
        let r = proxies
            .controller
            .link(face(&proxies.controller), component_cp, self.main);
        only_ok(
            Operation::Connect,
            r,
            "the controller's connect did not answer kResultTrue",
        )?;
        Ok(())
    }

    /// Ends the plugin objects: the handler cleared, the proxies disconnected, `terminate` on the component and
    /// on a separate controller, both released, the main-only payloads taken.
    fn destroy(&mut self) {
        // The view first: it never outlives its controller, and its plugin calls the frame until it ends.
        self.gui.end(&self.shared, &self.state, self.main);
        // The menus the plugin was lent end with the view: their targets are plugin objects, released before
        // the controller that made them is terminated.
        let menus = self
            .state
            .with(&self.shared, |s| std::mem::take(&mut s.menus));
        if let Some(mut menus) = menus {
            menus.end_all(&self.shared, self.main);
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
        crate::ext::run_loop::end_all(&self.shared, &self.run);
        // The context stays referenced by the plugin, which may still call it: it refuses from here, so a
        // registration made while the plugin objects are released leaves nothing behind.
        self._context.end();
        self.processor = None;
        self.component = None;
        if let Some(mut state) = self.state.take(self.main) {
            state.menus.end_all(&self.shared, self.main);
        }
        self.shared.drain_panics();
    }

    fn deactivate(
        &mut self,
        wait: bool,
        held: Option<MutexGuard<'_, RoleState>>,
    ) -> Result<Option<Error>, Error> {
        let Some(role) = self.role.clone() else {
            return Ok(None);
        };
        let busy = || {
            Error::new(
                Operation::Deactivate,
                ErrorKind::Busy,
                "the audio-thread role is held",
            )
        };
        if self.shared.holds_via_enter() {
            // This thread holds an `AudioThread`: waiting for it could never end.
            return Err(busy());
        }
        let mut state = match held {
            Some(held) => held,
            None if wait => role.state.lock(),
            None => role.state.try_lock().ok_or_else(busy)?,
        };
        // `gone` first: no `enter` gets in from here on. The role is held only to stop processing, which is
        // `[processing-thread]`; `setActive(false)` is `[UI-thread]` and runs with none held.
        state.gone = true;
        if state.processing {
            self.shared.hold(false);
            // SAFETY: the plugin's own call; this thread holds the role, so it is the processing thread.
            unsafe { role.plugin.com().setProcessing(0) };
            state.processing = false;
            self.shared.release();
        }
        drop(state);
        // "The host guarantees that all blocks are send before the plug-in is deactivated": no block is
        // running (the role was taken), so what the plugin sent is delivered now, on this thread, and
        // the plugin may close its queues from here on, `setActive(false)` included.
        self.exchange.set_active(false);
        self.exchange.flush();
        // SAFETY: `[UI-thread & Setup Done]` with the role released.
        let result = unsafe { self.component().setActive(0) };
        self.role = None;
        self.layout = None;
        Ok((read(result) != Reading::Ok).then(|| {
            refusal(
                Operation::Deactivate,
                result,
                "the plugin refused setActive(false)",
            )
        }))
    }

    fn finish(mut self: Box<Self>, wait: bool) -> Result<(), Box<Inner>> {
        // Without waiting, the role's lock is taken here and kept until the plugin is deactivated, so no
        // other thread can enter between the probe and the deactivation.
        let role = self.role.clone();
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
            return Ok(());
        }
        if !wait && let Some(role) = &role {
            if self.shared.holds_via_enter() {
                return Err(self);
            }
            match role.state.try_lock() {
                Some(guard) => held = Some(guard),
                None => return Err(self),
            }
        }
        if wait && self.role.is_some() && self.shared.holds_via_enter() {
            // Leak: destroying the instance under a live `AudioThread` would be a use after free.
            std::mem::forget(self);
            assert!(
                std::thread::panicking(),
                "a Plugin was dropped on the thread that holds its AudioThread"
            );
            return Ok(());
        }
        if self.role.is_some() && self.deactivate(wait, held.take()).is_err() {
            return Err(self);
        }
        drop(held);
        self.destroy();
        Ok(())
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
        self.inner.shared.id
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

    /// Whether the plugin's edit controller is an object of its own (a two-component plugin). A
    /// single-component plugin's controller is its component, so it has one state, and a plugin without a
    /// controller has none: [`PluginState::save_controller`] needs this to be `true`, and so does the controller
    /// blob of [`PluginState::load`]. The second state method of a single object
    /// (`IEditController::setState` on the component itself) is unreachable through the binding.
    #[must_use]
    pub fn has_separate_controller(&self) -> bool {
        self.inner.controller.as_ref().is_some_and(|c| !c.single)
    }

    /// How many host callbacks were refused for the thread they came from: cumulative, never reset.
    #[must_use]
    pub fn misthreaded(&self) -> u64 {
        self.inner.shared.misthreaded()
    }

    /// How many data-exchange calls the binding declined though they were well formed: an `openQueue` or
    /// `closeQueue` while the plugin is active, one over the host's
    /// [limit](crate::ext::data_exchange::DataExchangeLimit), one the plugin's controller cannot receive, and a
    /// `closeQueue` of a queue from inside its own receiver's delivery (answered `kResultFalse`: the delivery
    /// is on the stack, and closing under it would wait for itself).
    /// Cumulative, never reset. See [`ext::data_exchange`](crate::ext::data_exchange).
    #[must_use]
    pub fn refused_data(&self) -> u64 {
        self.inner.shared.refused_data.get()
    }

    /// How many data-exchange calls broke the header: a queue size or count of 0 or above the caps, a
    /// misaligned or null argument, an unknown queue or block, a block freed twice. Cumulative, never reset.
    /// (A call from the wrong thread is counted in [`misthreaded`](Self::misthreaded).)
    #[must_use]
    pub fn malformed_data(&self) -> u64 {
        self.inner.shared.malformed_data.get()
    }

    /// How many times the plugin asked for a block (`lockBlock`) and every block of its queue was taken:
    /// cumulative, never reset.
    #[must_use]
    pub fn data_blocks_lost(&self) -> Losses {
        self.inner.shared.data_full.get()
    }

    /// How many objects lent to this plugin are parked now: a state stream or its attribute list, a message,
    /// or the event and parameter-change lists of a block.
    ///
    /// A plugin may call an object it is lent from any thread, keep its pointer, or `addRef` it and keep it.
    /// Nothing lent to a plugin is freed while its module lives: at the end of its life the object is parked,
    /// inert (every call answers a refusal), and then
    /// - if the count is at the host's own (the plugin never touched it, or its references look balanced) the
    ///   next request of its kind takes it back and arms it again, so such objects count once per kind (the
    ///   block's lists, one set per distinct capacity). The count is evidence, not proof: a stray `release` that cancelled a real
    ///   reference makes a held object look balanced, and that stays memory-safe, because the object is never
    ///   freed, only armed again;
    /// - if the count is above it (the plugin still holds the object) it is never reused: one is parked per
    ///   object the plugin keeps, so what this adds up to is bounded by what the plugin itself keeps.
    ///
    /// The parked objects are freed when the plugin's [`Module`] has no holder left, after its exit hook has
    /// run and the library is unloaded.
    #[must_use]
    pub fn parked_objects(&self) -> u64 {
        self.inner.shared.parked_objects()
    }

    /// How many host callbacks panicked: cumulative.
    #[must_use]
    pub fn panicked(&self) -> u64 {
        self.inner.shared.panicked()
    }

    /// How many calls were refused because the app held the state they need: cumulative.
    #[must_use]
    pub fn refused_while_borrowed(&self) -> u64 {
        self.inner.shared.refused_while_borrowed()
    }

    /// The commands the queue could not take: cumulative. Context menus have a counter of their own
    /// ([`menus_lost`](Self::menus_lost)).
    #[must_use]
    pub fn host_events_lost(&self) -> Losses {
        self.inner.shared.commands_lost.get()
    }

    /// The context menus and menu items refused at the caps ([`MAX_MENUS`](crate::ext::context_menu::MAX_MENUS)
    /// and [`MAX_ITEMS`](crate::ext::context_menu::MAX_ITEMS)), and the host's items cut to the cap:
    /// cumulative.
    #[must_use]
    pub fn menus_lost(&self) -> Losses {
        self.inner.shared.menus_lost.get()
    }

    /// The edits the carrier could not take, or the plugin sent out of range: cumulative. A `performEdit` the
    /// controller sends while the app's own `set_value` is running (the controller echoing it) is counted here
    /// too, and is not an edit.
    #[must_use]
    pub fn edits_lost(&self) -> Losses {
        self.inner.shared.edits_lost.get()
    }

    /// What the plugin raised since the last take, cleared: wait-free, callable from any thread that has the
    /// plugin (it is `!Send`, so the thread that made it). What the app does for each notice is in the crate
    /// guide ("Acting on notices").
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::plugin::{Active, Plugin};
    ///
    /// fn after_a_call(plugin: &mut Plugin<Active>) -> bool {
    ///     // True when the plugin is to be deactivated and activated again.
    ///     plugin.take_notices().needs_reactivation()
    /// }
    /// # let _ = after_a_call;
    /// ```
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.shared.take_notices()
    }

    /// The next ordered command, oldest first; read these before [`edits`](Self::take_edits). `None` when the queue
    /// is empty; a command made while it was full is counted in [`host_events_lost`](Self::host_events_lost).
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::host::HostEvent;
    /// use tutti_vst3::plugin::{Plugin, State};
    ///
    /// fn drain<S: State>(plugin: &mut Plugin<S>) {
    ///     while let Some(event) = plugin.next_host_event() {
    ///         if let HostEvent::OpenEditor { name } = event {
    ///             println!("the plugin asks for its {name} view");
    ///         }
    ///     }
    /// }
    /// # let _ = drain::<tutti_vst3::plugin::Inactive>;
    /// ```
    pub fn next_host_event(&mut self) -> Option<HostEvent> {
        self.inner.shared.begin_drain();
        self.inner
            .state
            .with_main(&self.inner.shared, self.inner.main, MainState::pop_command)
            .flatten()
    }

    /// The parameters the plugin edited since the last take, with their latest value; intermediate values of
    /// one id collapse to the last. The host carries each to the plugin's processor as a parameter change.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::plugin::{Plugin, State};
    /// use tutti_vst3::tutti_units::{Normalized, ParamId};
    ///
    /// /// The edits as the `(id, value)` pairs a queue to the audio thread carries.
    /// fn forward<S: State>(plugin: &mut Plugin<S>, queue: &mut Vec<(ParamId, Normalized)>) {
    ///     queue.extend(plugin.take_edits());
    /// }
    /// # let _ = forward::<tutti_vst3::plugin::Inactive>;
    /// ```
    pub fn take_edits(&mut self) -> Edits<'_> {
        self.inner.shared.begin_drain();
        let items = self
            .inner
            .state
            .with_main(&self.inner.shared, self.inner.main, MainState::take_edits)
            .unwrap_or_default();
        Edits {
            items: items.into_iter(),
            _plugin: PhantomData,
        }
    }

    /// Asks the component for an interface by id, as an opaque ref-counted pointer with no safe method on it.
    pub fn raw_interface(&mut self, iid: &InterfaceId) -> Option<RawInterface<'_>> {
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
        Some(RawInterface {
            ptr,
            _plugin: PhantomData,
        })
    }
}

impl std::fmt::Debug for Edits<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Edits")
            .field("left", &self.items.len())
            .finish_non_exhaustive()
    }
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
fn bus_index(operation: Operation, index: usize) -> Result<int32, Error> {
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
                Operation::BusInfo,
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
        let op = Operation::BusInfo;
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
        let name = text::utf16(&raw.name)
            .ok_or_else(|| Error::malformed(op, "a bus's name has an unpaired surrogate"))?;
        let info = BusInfo::new(media, direction, channels, name)
            .with_kind(if raw.busType == 1 {
                BusType::Aux
            } else {
                BusType::Main
            })
            .with_flags(BusFlags::from_bits_retain(raw.flags));
        if media == MediaType::Audio
            && self.arrangement(direction, index)?.channels().count() != channels as usize
        {
            return Err(Error::malformed(
                op,
                "a bus's channel count disagrees with its arrangement",
            ));
        }
        Ok(info)
    }

    fn arrangement(&self, direction: Direction, index: usize) -> Result<SpeakerMask, Error> {
        let index = bus_index(Operation::SetBusArrangements, index)?;
        let mut raw = 0u64;
        // SAFETY: `raw` is the plugin's out-parameter.
        let r = unsafe {
            self.processor()
                .getBusArrangement(direction_raw(direction), index, &mut raw)
        };
        only_ok(
            Operation::SetBusArrangements,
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
                    Operation::BusInfo,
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
        let masks = |n: usize, direction| -> Result<Vec<SpeakerMask>, Error> {
            (0..n).map(|i| self.arrangement(direction, i)).collect()
        };
        let active = |output: bool, n: usize| -> Vec<bool> {
            (0..n)
                .map(|i| self.bus_active.contains(&(output, i)))
                .collect()
        };
        let records = |output: bool, n: usize| -> Result<Vec<AudioBusLayout>, Error> {
            let direction = if output {
                Direction::Output
            } else {
                Direction::Input
            };
            let masks = masks(n, direction)?;
            Ok(masks
                .into_iter()
                .zip(active(output, n))
                .map(|(mask, on)| AudioBusLayout::new(mask, on))
                .collect())
        };
        let public = BusLayout::new(
            records(false, audio_in.len())?,
            records(true, audio_out.len())?,
            event_in.iter().map(|b| b.channels).collect(),
            event_out.iter().map(|b| b.channels).collect(),
        );
        let active_in = active(false, audio_in.len());
        let active_out = active(true, audio_out.len());
        let indexes =
            |flags: &[bool]| -> Vec<usize> { (0..flags.len()).filter(|&i| flags[i]).collect() };
        Ok(Layout {
            audio_in: audio_in.iter().map(|b| b.channels).collect(),
            audio_out: audio_out.iter().map(|b| b.channels).collect(),
            event_in: event_in.iter().map(|b| b.channels).collect(),
            event_out: event_out.iter().map(|b| b.channels).collect(),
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
                Operation::Configure,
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
                    Operation::Configure,
                    ErrorKind::InvalidInput,
                    "the largest block is above i32::MAX",
                )
            })?,
            sampleRate: setup.sample_rate.get(),
        };
        // SAFETY: `raw` is valid for the call.
        let r = unsafe { self.processor().setupProcessing(&mut raw) };
        only_ok(
            Operation::Configure,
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

    fn latency(&self) -> Result<Latency, Error> {
        // SAFETY: `[UI-thread & Setup Done]`.
        let n = unsafe { self.processor().getLatencySamples() };
        Latency::new(Samples::new(n as usize))
            .ok_or_else(|| Error::malformed(Operation::Latency, "the latency is not a latency"))
    }

    fn activate(
        &mut self,
        events: EventCapacity,
        changes: ChangeCapacity,
    ) -> Result<Arc<Role>, Error> {
        let op = Operation::Activate;
        let Some(configured) = self.configured else {
            return Err(Error::new(
                op,
                ErrorKind::WrongState,
                "the plugin is not set up",
            ));
        };
        if events.count > (1 << 20)
            || events.raw_bytes > (1 << 30)
            || changes.queues > (1 << 16)
            || changes.points > (1 << 20)
        {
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
            Arc::clone(&self.shared),
            events,
            changes,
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
        let refused_blocks = tutti_rt_metrics::SharedCounter::<Losses>::new();
        // SAFETY: `[UI-thread & Setup Done]`.
        let r = unsafe { self.component().setActive(1) };
        only_ok(op, r, "the plugin refused setActive(true)")?;
        // From here the plugin may not open or close a queue; what it opened inside `setActive(true)` stays.
        self.exchange.set_active(true);
        let role = Arc::new(Role {
            plugin: PluginPtr(
                NonNull::new(self.processor().as_ptr()).expect("a ComPtr is non-null"),
            ),
            shared: Arc::clone(&self.shared),
            setup: configured.setup,
            width: configured.width,
            params: params.into_boxed_slice(),
            change_capacity: changes,
            refused_events: (*scratch.refused_events).clone(),
            refused_changes: (*scratch.refused_changes).clone(),
            refused_blocks: refused_blocks.clone(),
            state: Mutex::new_initialized(RoleState {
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
                refused: refused_blocks,
            }),
            layout: layout.clone(),
        });
        self.layout = Some(layout.public);
        self.role = Some(Arc::clone(&role));
        Ok(role)
    }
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
            Operation::BusInfo,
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
                Operation::BusInfo,
                ErrorKind::NotFound,
                "the plugin has no such bus",
            ));
        }
        self.inner.bus_info(media, direction, index)
    }

    /// The route `routing` takes, when the plugin answers one (`getRoutingInfo`): `None` for `kResultFalse`
    /// and for `kNotImplemented`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Malformed`] for a reply that cannot be legal.
    pub fn routing_info(&self, routing: &RoutingInfo) -> Result<Option<RoutingInfo>, Error> {
        let mut input = RawRouting {
            mediaType: media_raw(routing.media),
            busIndex: bus_index(Operation::BusInfo, routing.bus as usize)?,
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
                            Operation::BusInfo,
                            "a routing names a media type that does not exist",
                        ));
                    }
                };
                let bus = u32::try_from(output.busIndex).map_err(|_| {
                    Error::malformed(Operation::BusInfo, "a routing names a negative bus")
                })?;
                let mut out = RoutingInfo::new(media, bus);
                if output.channel >= 0 {
                    out = out.with_channel(output.channel as u32);
                }
                Ok(Some(out))
            }
            Reading::Other => Err(refusal(
                Operation::BusInfo,
                r,
                "the plugin answered a tresult outside the set",
            )),
            _ => Ok(None),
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

    /// Offers the plugin an arrangement per audio bus (`setBusArrangements`): [`ProposalReply::Accepted`] when
    /// it took them, [`ProposalReply::Adapted`] when it kept or chose others.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] for more buses than an `int32` counts, or a count of arrangements that is
    /// not the plugin's count of audio buses (the plugin is not called); [`ErrorKind::Refused`] and
    /// [`ErrorKind::Malformed`] for the plugin's answer.
    pub fn propose_arrangements(
        &mut self,
        inputs: &[SpeakerMask],
        outputs: &[SpeakerMask],
    ) -> Result<ProposalReply, Error> {
        let (Ok(ni), Ok(no)) = (
            int32::try_from(inputs.len()),
            int32::try_from(outputs.len()),
        ) else {
            return Err(Error::new(
                Operation::SetBusArrangements,
                ErrorKind::InvalidInput,
                "too many buses",
            ));
        };
        // The header: the host delivers as many arrangements as the plugin has buses.
        if self.inner.bus_count(MediaType::Audio, Direction::Input)? != inputs.len()
            || self.inner.bus_count(MediaType::Audio, Direction::Output)? != outputs.len()
        {
            return Err(Error::new(
                Operation::SetBusArrangements,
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
                Operation::SetBusArrangements,
                r,
                "the plugin refused the bus arrangements",
            )),
        }
    }

    /// Activates or deactivates a bus (`activateBus`); all buses start inactive. Allowed before
    /// `setupProcessing` as a widening of the header's "Setup Done".
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin declines.
    pub fn activate_bus(
        &mut self,
        media: MediaType,
        direction: Direction,
        index: usize,
        active: bool,
    ) -> Result<(), Error> {
        let index_raw = bus_index(Operation::ActivateBus, index)?;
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
            Operation::ActivateBus,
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
    /// `Operation::Configure`: [`ErrorKind::Unsupported`] when the plugin cannot process `F`;
    /// [`ErrorKind::Refused`] when `setupProcessing` does not answer `kResultOk`. The plugin comes back in
    /// the [`ConfigureError`].
    pub fn configure<F: Float>(
        self,
        setup: ProcessSetup,
    ) -> Result<Plugin<SetUp>, ConfigureError<Inactive>> {
        let mut this = self;
        let f32_ok = this.inner.can_process(FloatWidth::F32);
        let f64_ok = this.inner.can_process(FloatWidth::F64);
        match this.inner.setup(setup, F::WIDTH, f32_ok, f64_ok) {
            Ok(()) => Ok(this.cast()),
            Err(error) => Err(ConfigureError {
                plugin: this,
                error,
            }),
        }
    }
}

impl Plugin<SetUp> {
    /// Sets the plugin up again (`setupProcessing`): the SDK's own host calls it after `setActive(false)`.
    ///
    /// # Errors
    ///
    /// As for `Plugin<Inactive>::configure`, with the answers `canProcessSampleSize` gave then.
    pub fn configure<F: Float>(
        self,
        setup: ProcessSetup,
    ) -> Result<Plugin<SetUp>, ConfigureError<SetUp>> {
        let mut this = self;
        let (f32_ok, f64_ok) = this
            .inner
            .configured
            .map_or((true, true), |c| (c.f32_ok, c.f64_ok));
        match this.inner.setup(setup, F::WIDTH, f32_ok, f64_ok) {
            Ok(()) => Ok(this),
            Err(error) => Err(ConfigureError {
                plugin: this,
                error,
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
        let p = self
            .inner
            .component()
            .cast::<IProcessContextRequirements>()?;
        // SAFETY: `[UI-thread & Setup Done]`.
        Some(ContextRequirements::from_bits_retain(unsafe {
            p.getProcessContextRequirements()
        }))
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
                        self.activate_bus(media, direction, index, true)?;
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
    /// nothing. No bus is activated here ([`activate_default_buses`](Self::activate_default_buses) does).
    ///
    /// # Errors
    ///
    /// `Operation::Activate`: [`ErrorKind::InvalidInput`] for a capacity the memory cannot hold,
    /// [`ErrorKind::Refused`] when `setActive(true)` does not answer `kResultOk`, [`ErrorKind::Malformed`]
    /// for a bus or parameter the plugin described badly. The plugin comes back as [`SetUp`].
    pub fn activate(
        self,
        events: EventCapacity,
        changes: ChangeCapacity,
    ) -> Result<(Plugin<Active>, Processor), ActivateError> {
        let mut this = self;
        match this.inner.activate(events, changes) {
            Ok(role) => Ok((this.cast(), Processor::new(role))),
            Err(error) => Err(ActivateError {
                plugin: this,
                error,
            }),
        }
    }
}

impl Plugin<Active> {
    /// Deactivates the plugin: takes the role itself, so no block is running, stops processing if it is on
    /// and calls `setActive(false)`.
    ///
    /// A refused `setActive(false)` still yields the plugin: it comes back as [`SetUp`] in the [`Deactivated`]
    /// and the refusal ([`ErrorKind::Refused`], `Operation::Deactivate`) comes beside it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Busy`] when the calling thread holds an [`AudioThread`] of this plugin.
    pub fn deactivate(self) -> Result<Deactivated, DeactivateError> {
        let mut this = self;
        match this.inner.deactivate(true, None) {
            Ok(refusal) => Ok(Deactivated {
                plugin: this.cast(),
                refusal,
            }),
            Err(error) => Err(DeactivateError {
                plugin: this,
                error,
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
    /// [`ErrorKind::NotFound`] for a bus the plugin does not have.
    pub fn bus_arrangement(
        &self,
        direction: Direction,
        index: usize,
    ) -> Result<SpeakerMask, Error> {
        self.bus_layout()
            .audio(direction)
            .get(index)
            .map(AudioBusLayout::arrangement)
            .ok_or_else(|| {
                Error::new(
                    Operation::SetBusArrangements,
                    ErrorKind::NotFound,
                    "the plugin has no such bus",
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
        let op = Operation::SetPresentationLatency;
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
    /// # Errors
    ///
    /// A [`CloseError`] (`Operation::Close`, [`ErrorKind::Busy`]) giving the plugin back while another thread
    /// holds the [`AudioThread`], or this one does: retry later. `CloseError` is `!Send`; `?` converts it to
    /// an [`Error`] in a function that returns one (the plugin is then dropped), and
    /// [`into_inner`](CloseError::into_inner) keeps it to retry.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::plugin::{Plugin, State};
    ///
    /// fn shut<S: tutti_vst3::plugin::Main>(mut plugin: Plugin<S>) {
    ///     // `close` never waits: while another thread holds the audio-thread role it gives the plugin back.
    ///     while let Err(busy) = plugin.close() {
    ///         plugin = busy.into_inner();
    ///         std::thread::yield_now();
    ///     }
    /// }
    /// # let _ = shut::<tutti_vst3::plugin::Inactive>;
    /// ```
    pub fn close(self) -> Result<(), CloseError<S>> {
        let inner = self.into_inner();
        let main = inner.main;
        match inner.finish(false) {
            Ok(()) => {
                drain_pending(main);
                Ok(())
            }
            Err(inner) => Err(CloseError {
                plugin: Plugin::wrap(inner),
                error: Error::new(
                    Operation::Close,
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
    /// The controller is the component itself.
    pub(crate) single: bool,
    pub(crate) shared: &'a Arc<Shared>,
    pub(crate) edits: &'a MainCell<MainState>,
    pub(crate) main: MainThreadMarker,
}

impl Inner {
    fn parts(&self) -> Parts<'_> {
        Parts {
            component: self.component(),
            controller: self.controller.as_ref().map(|c| &c.ptr),
            single: self.controller.as_ref().is_some_and(|c| c.single),
            shared: &self.shared,
            edits: &self.state,
            main: self.main,
        }
    }
}

impl<S: Main> Plugin<S> {
    /// The edit controller's parameters, `None` when the plugin has no controller. See
    /// [`ext::controller`](crate::ext::controller).
    pub fn params(&mut self) -> Option<PluginParams<'_, S>> {
        PluginParams::new(self.inner.parts())
    }

    /// The plugin's units and programs, `None` when its controller has no `IUnitInfo`. See
    /// [`ext::unit`](crate::ext::unit).
    pub fn units(&mut self) -> Option<PluginUnits<'_, S>> {
        PluginUnits::new(self.inner.parts())
    }

    /// The plugin's note expressions, `None` when its controller has no `INoteExpressionController`. See
    /// [`ext::note_expression`](crate::ext::note_expression).
    pub fn note_expressions(&mut self) -> Option<PluginNoteExpressions<'_, S>> {
        PluginNoteExpressions::new(self.inner.parts())
    }

    /// The plugin's key switches, `None` when its controller has no `IKeyswitchController`. See
    /// [`ext::note_expression`](crate::ext::note_expression).
    pub fn keyswitches(&mut self) -> Option<PluginKeyswitches<'_, S>> {
        PluginKeyswitches::new(self.inner.parts())
    }

    /// The plugin's physical UI mapping, `None` when its controller has no
    /// `INoteExpressionPhysicalUIMapping`. See [`ext::note_expression`](crate::ext::note_expression).
    pub fn physical_ui(&mut self) -> Option<PluginPhysicalUi<'_, S>> {
        PluginPhysicalUi::new(self.inner.parts())
    }

    /// The plugin's MIDI controller mapping, `None` when its controller has neither `IMidiMapping` nor
    /// `IMidiMapping2`. See [`ext::midi_mapping`](crate::ext::midi_mapping).
    pub fn midi_mapping(&mut self) -> Option<PluginMidiMapping<'_, S>> {
        PluginMidiMapping::new(self.inner.parts())
    }

    /// The plugin's MIDI learn, `None` when its controller has neither `IMidiLearn` nor `IMidiLearn2`. See
    /// [`ext::midi_mapping`](crate::ext::midi_mapping).
    pub fn midi_learn(&mut self) -> Option<PluginMidiLearn<'_, S>> {
        PluginMidiLearn::new(self.inner.parts())
    }

    /// The plugin's channel context listener, `None` when its controller has no `IInfoListener`. See
    /// [`ext::channel_context`](crate::ext::channel_context).
    pub fn channel_context(&mut self) -> Option<PluginChannelContext<'_, S>> {
        PluginChannelContext::new(self.inner.parts())
    }

    /// The plugin's XML representation, `None` when its controller has no `IXmlRepresentationController`.
    /// See [`ext::representation`](crate::ext::representation).
    pub fn xml_representation(&mut self) -> Option<PluginXmlRepresentation<'_, S>> {
        PluginXmlRepresentation::new(self.inner.parts())
    }

    /// The plugin's automation state listener, `None` when its controller has no `IAutomationState`. See
    /// [`ext::automation_state`](crate::ext::automation_state).
    pub fn automation_state(&mut self) -> Option<PluginAutomationState<'_, S>> {
        PluginAutomationState::new(self.inner.parts())
    }

    /// The plugin's prefetch support, `None` when its component has no `IPrefetchableSupport`. See
    /// [`ext::prefetch`](crate::ext::prefetch).
    pub fn prefetchable(&mut self) -> Option<PluginPrefetchable<'_, S>> {
        PluginPrefetchable::new(self.inner.parts())
    }

    /// The plugin's parameters by function, `None` when its controller has no `IParameterFunctionName`. See
    /// [`ext::param_names`](crate::ext::param_names).
    pub fn param_function(&mut self) -> Option<PluginParamFunction<'_, S>> {
        PluginParamFunction::new(self.inner.parts())
    }

    /// The plugin's compatible parameters, `None` when its controller has no `IRemapParamID`. See
    /// [`ext::param_names`](crate::ext::param_names).
    pub fn remap_param(&mut self) -> Option<PluginRemapParam<'_, S>> {
        PluginRemapParam::new(self.inner.parts())
    }

    /// The data of the plugin's programs, `None` when its component has no `IProgramListData`. See
    /// [`ext::unit`](crate::ext::unit).
    pub fn program_data(&mut self) -> Option<PluginProgramData<'_, S>> {
        PluginProgramData::new(self.inner.parts())
    }

    /// The data of the plugin's units, `None` when its component has no `IUnitData`. See
    /// [`ext::unit`](crate::ext::unit).
    pub fn unit_data(&mut self) -> Option<PluginUnitData<'_, S>> {
        PluginUnitData::new(self.inner.parts())
    }

    /// The plugin's editor, `None` when the plugin has no edit controller. See [`ext::gui`](crate::ext::gui).
    pub fn gui(&mut self) -> Option<PluginGui<'_, S>> {
        let inner = &mut *self.inner;
        let controller = &inner.controller.as_ref()?.ptr;
        let parts = Parts {
            component: inner.component.as_ref()?,
            controller: Some(controller),
            single: inner.controller.as_ref().is_some_and(|c| c.single),
            shared: &inner.shared,
            edits: &inner.state,
            main: inner.main,
        };
        Some(PluginGui::new(parts, controller, &mut inner.gui))
    }

    /// The plugin's run loop, driven by the app. See [`ext::run_loop`](crate::ext::run_loop).
    #[cfg(target_os = "linux")]
    #[cfg_attr(docsrs, doc(cfg(target_os = "linux")))]
    pub fn run_loop(&mut self) -> crate::ext::run_loop::RunLoop<'_, S> {
        crate::ext::run_loop::RunLoop::new(&self.inner.run)
    }

    /// The plugin's state: the component's blob and the controller's. See [`ext::state`](crate::ext::state).
    pub fn state(&mut self) -> PluginState<'_, S> {
        PluginState::new(self.inner.parts())
    }

    /// The connection to the plugin's two halves. See [`ext::messaging`](crate::ext::messaging).
    pub fn messaging(&mut self) -> PluginMessaging<'_, S> {
        PluginMessaging::new(self.inner.parts())
    }

    /// Hands the data-exchange blocks the plugin sent to the receivers of the queues that asked for the main
    /// thread: the number of blocks and queues. Call it when [`Notices::changed`] holds
    /// [`Changed::DATA_BLOCKS`](crate::host::Changed::DATA_BLOCKS), or whenever convenient: with nothing
    /// waiting it does nothing. The receivers run on this thread, inside this call. A queue whose receiver
    /// asked for a background thread is delivered by a [`DataJob`] ([`data_job`](Self::data_job)).
    /// See [`ext::data_exchange`](crate::ext::data_exchange).
    pub fn dispatch_data(&mut self) -> DataDispatch {
        self.inner.exchange.dispatch()
    }

    /// The delivery of the blocks the queues whose receivers asked for a background thread have waiting, as an
    /// inert value the app runs on a thread of its choice ([`DataJob::run`]); `None` when no such queue has a
    /// block waiting. The binding starts no thread. It makes a job and takes nothing from the plugin.
    ///
    /// A second job made before the first ran covers the same blocks: whichever runs first delivers them
    /// and the other finds none. See [`ext::data_exchange`](crate::ext::data_exchange).
    pub fn data_job(&mut self) -> Option<DataJob> {
        let queues = self.inner.exchange.background_pending();
        (!queues.is_empty()).then(|| DataJob::new(queues, self.inner.module.clone()))
    }

    /// The queues the plugin has open, with what each asked for and how many blocks wait. See
    /// [`ext::data_exchange`](crate::ext::data_exchange).
    #[must_use]
    pub fn data_queues(&self) -> DataQueues<'_> {
        DataQueues::new(&self.inner.exchange)
    }
}

// ---- the audio thread ----

/// The audio-thread half of an activated plugin: `Send` and `Sync`, holds nothing of the app's and nothing
/// main-thread. `Sync` so the counters ([`refused_events`](Self::refused_events), [`refused_blocks`](Self::refused_blocks),
/// ...) read from any thread through `&self`; the role itself is taken with `&mut self`
/// ([`enter`](Self::enter)), so one holder at a time. See the crate docs' [Threads](crate#threads) section.
///
/// A `Processor` that outlives its [`Plugin`] answers [`ErrorKind::Gone`]. Dropping it while the [`Plugin`]
/// lives frees nothing and runs no app code. When it is the last holder (the `Plugin` is gone) dropping it
/// frees the activation and the app's `notify` closure on the dropping thread, so the app drops it off the
/// audio thread.
pub struct Processor {
    role: Arc<Role>,
    _control: ControlDrop<Processor>,
}

impl fmt::Debug for Processor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Processor")
            .field("plugin", &self.role.shared.id)
            .finish_non_exhaustive()
    }
}

impl Processor {
    fn new(role: Arc<Role>) -> Self {
        Self {
            _control: ControlDrop::new(),
            role,
        }
    }

    /// Takes the audio-thread role for one block, without waiting.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Gone`] when the activation has ended, [`ErrorKind::Busy`] when the role is held.
    pub fn enter(&mut self) -> Result<AudioThread<'_>, Error> {
        let role = &*self.role;
        let Some(guard) = role.state.try_lock() else {
            return Err(Error::new(
                Operation::Enter,
                ErrorKind::Busy,
                "the audio-thread role is held",
            ));
        };
        if guard.gone {
            return Err(Error::new(
                Operation::Enter,
                ErrorKind::Gone,
                "the plugin was deactivated",
            ));
        }
        role.shared.hold(true);
        Ok(AudioThread { role, guard })
    }

    /// The events the plugin wrote that the process lists refused, over this activation: cumulative.
    #[must_use]
    pub fn refused_events(&self) -> Losses {
        self.role.refused_events.get()
    }

    /// The `process` and `flush` calls that returned an error while processing: the binding refused the block
    /// before calling the plugin (`InvalidInput`), or the plugin answered anything but `kResultOk`. A call
    /// before `start_processing` (`NotProcessing`) is not counted. Cumulative.
    #[must_use]
    pub fn refused_blocks(&self) -> Losses {
        self.role.refused_blocks.get()
    }

    /// The parameter points the plugin wrote that the process lists refused: cumulative.
    #[must_use]
    pub fn refused_changes(&self) -> Losses {
        self.role.refused_changes.get()
    }
}

/// The audio-thread role, held: `[processing-thread]` calls.
///
/// Made by [`Processor::enter`], released when dropped. Forgetting it leaves the role held for good (a
/// deadlock, not undefined behaviour). It is `!Send`.
pub struct AudioThread<'a> {
    role: &'a Role,
    guard: MutexGuard<'a, RoleState>,
}

impl fmt::Debug for AudioThread<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioThread")
            .field("processing", &self.guard.processing)
            .finish_non_exhaustive()
    }
}

impl Drop for AudioThread<'_> {
    fn drop(&mut self) {
        self.role.shared.release();
    }
}

impl AudioThread<'_> {
    /// Whether `start_processing` has run.
    #[must_use]
    pub fn is_processing(&self) -> bool {
        self.guard.processing
    }

    /// How many host callbacks panicked: cumulative.
    #[must_use]
    pub fn panicked(&self) -> u64 {
        self.role.shared.panicked()
    }

    /// How many host callbacks of this plugin were refused for the thread they were made on: cumulative, the
    /// count [`Plugin::misthreaded`] reads.
    #[must_use]
    pub fn misthreaded(&self) -> u64 {
        self.role.shared.misthreaded()
    }

    /// `setProcessing(true)`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::AlreadyProcessing`]; [`ErrorKind::Refused`] when the plugin answers anything but
    /// `kResultOk` or `kNotImplemented`.
    pub fn start_processing(&mut self) -> Result<(), Error> {
        if self.guard.processing {
            return Err(Error::new(
                Operation::StartProcessing,
                ErrorKind::AlreadyProcessing,
                "the plugin is processing already",
            ));
        }
        // SAFETY: the role is held and not gone: the pointer is valid.
        let r = unsafe { self.role.plugin.com().setProcessing(1) };
        crate::tresult::ok_or_not_implemented(
            Operation::StartProcessing,
            r,
            "the plugin refused setProcessing(true)",
        )?;
        self.guard.processing = true;
        Ok(())
    }

    /// `setProcessing(false)`. Allowed without a `process` between the two.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotProcessing`]; [`ErrorKind::Refused`] as for `start_processing`.
    pub fn stop_processing(&mut self) -> Result<(), Error> {
        if !self.guard.processing {
            return Err(Error::new(
                Operation::StopProcessing,
                ErrorKind::NotProcessing,
                "the plugin is not processing",
            ));
        }
        // SAFETY: as in `start_processing`.
        let r = unsafe { self.role.plugin.com().setProcessing(0) };
        crate::tresult::ok_or_not_implemented(
            Operation::StopProcessing,
            r,
            "the plugin refused setProcessing(false)",
        )?;
        self.guard.processing = false;
        Ok(())
    }

    /// The plugin's tail (`getTailSamples`), asked on the audio thread: `0` is none, `u32::MAX` is unbounded.
    /// The call is the plugin's, made between blocks, never during one: it is the plugin's own cheap reading.
    #[must_use]
    pub fn tail(&self) -> Tail {
        // SAFETY: as in `start_processing`.
        tail_of(unsafe { self.role.plugin.com().getTailSamples() })
    }

    /// Processes one block.
    ///
    /// # Errors
    ///
    /// `Operation::Process`. [`ErrorKind::NotProcessing`] before `start_processing`.
    /// [`ErrorKind::InvalidInput`], the plugin not called: a frame count above the largest block; a number
    /// of buffers that is not the number of active audio buses (an inactive bus is given the binding's own
    /// silent buffer), or channel counts that differ from `getBusInfo`; a buffer that does not hold `frames`; a sample type other
    /// than the configured one; input events for another block length, more than the activation's capacity,
    /// unsorted, or with a bus, channel, note id or value the plugin cannot be given; queues unsorted,
    /// repeated by id, with an id the plugin does not export, an offset at or past `frames` or more points
    /// than the capacity; a transport whose sample rate differs from the setup's or whose system time does not
    /// increase; prefetch under an offline setup. [`ErrorKind::Refused`] when `process` answers anything but
    /// `kResultOk`.
    pub fn process<F: Float>(&mut self, block: Process<'_, '_, '_, F>) -> Result<(), Error> {
        run_process(self.role, &mut self.guard, block, false)
    }

    /// Flushes parameters without audio (`numChannels` 0 on every bus). Needs `start_processing`.
    ///
    /// # Errors
    ///
    /// As [`process`](Self::process).
    pub fn flush(
        &mut self,
        in_changes: &[crate::param_changes::ParamQueue<'_>],
        out_changes: &mut OutChanges,
    ) -> Result<(), Error> {
        let block = Process::<f32>::new(Samples::ZERO)
            .in_changes(in_changes)
            .out_changes(out_changes);
        run_process(self.role, &mut self.guard, block, true)
    }
}

fn invalid(reason: &'static str) -> Error {
    Error::new(Operation::Process, ErrorKind::InvalidInput, reason)
}

fn fit_error(fit: Fit) -> Error {
    match fit {
        Fit::Events => invalid("more input events than the activation's capacity"),
        Fit::Event(_) => invalid(
            "an input event names a bus, a channel, a note id or a value the plugin cannot be given",
        ),
        Fit::Changes => invalid("more parameter queues or points than the activation's capacity"),
    }
}

/// One `process` call.
fn run_process<F: Float>(
    role: &Role,
    guard: &mut MutexGuard<'_, RoleState>,
    process: Process<'_, '_, '_, F>,
    flush: bool,
) -> Result<(), Error> {
    if !guard.processing {
        return Err(Error::new(
            Operation::Process,
            ErrorKind::NotProcessing,
            "the plugin is not processing",
        ));
    }
    let result = run_checked(role, guard, process, flush);
    if result.is_err() {
        guard.refused.add(Losses::refused(1));
    }
    result
}

fn run_checked<F: Float>(
    role: &Role,
    state: &mut RoleState,
    process: Process<'_, '_, '_, F>,
    flush: bool,
) -> Result<(), Error> {
    let Process {
        frames,
        audio_inputs,
        mut audio_outputs,
        in_events,
        mut out_events,
        in_changes,
        mut out_changes,
        transport,
        prefetch,
    } = process;
    if F::WIDTH != role.width {
        return Err(invalid("the block's sample type is not the configured one"));
    }
    let n = frames.get();
    if n > role.setup.max_block.get() {
        return Err(invalid("the block is longer than the largest block"));
    }
    if prefetch && role.setup.mode == ProcessMode::Offline {
        return Err(invalid("a prefetch block under an offline setup"));
    }
    if let Some(events) = &in_events
        && events.frames() != frames
    {
        return Err(invalid(
            "the input events were made for another block length",
        ));
    }
    if in_changes.len() > role.change_capacity.queues {
        return Err(invalid(
            "more parameter queues than the activation's capacity",
        ));
    }
    for (i, queue) in in_changes.iter().enumerate() {
        if role.params.binary_search(&queue.id.get()).is_err() {
            return Err(invalid(
                "a parameter queue names an id the plugin does not export",
            ));
        }
        if in_changes[..i].iter().any(|q| q.id == queue.id) {
            return Err(invalid("a parameter id has more than one queue"));
        }
        if queue.points.len() > role.change_capacity.points
            || queue.points.windows(2).any(|w| w[0].offset > w[1].offset)
            || queue.points.iter().any(|p| p.offset as usize >= n.max(1))
        {
            return Err(invalid(
                "a parameter queue is unsorted, outside the block or over capacity",
            ));
        }
    }
    let sample_rate = role.setup.sample_rate.get();
    let layout = &role.layout;
    if !flush {
        if audio_inputs.len() != layout.idx_in.len() {
            return Err(invalid(
                "the block's input buffers differ from the plugin's active input buses",
            ));
        }
        if audio_outputs.as_ref().map_or(0, |o| o.len()) != layout.idx_out.len() {
            return Err(invalid(
                "the block's output buffers differ from the plugin's active output buses",
            ));
        }
    }
    let tables = &mut state.tables;
    if flush {
        for (buf, ptrs) in tables.inputs.iter_mut().zip(tables.in_ptrs.iter_mut()) {
            buf.numChannels = 0;
            buf.silenceFlags = 0;
            buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
        }
        for (buf, ptrs) in tables.outputs.iter_mut().zip(tables.out_ptrs.iter_mut()) {
            buf.numChannels = 0;
            buf.silenceFlags = 0;
            buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
        }
    } else {
        // An inactive bus is given the binding's own zeroed buffers: a shared one for inputs (marked silent),
        // channels of its own for outputs.
        for (i, _) in layout.active_out.iter().enumerate().filter(|(_, a)| !**a) {
            let channels = layout.audio_out[i] as usize;
            let ptrs = &mut tables.out_ptrs[i];
            for (c, slot) in ptrs.iter_mut().enumerate().take(channels) {
                *slot = tables.silent_out[i][c].as_mut_ptr().cast();
            }
            let buf = &mut tables.outputs[i];
            buf.numChannels = channels as i32;
            buf.silenceFlags = 0;
            buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
        }
        for (i, _) in layout.active_in.iter().enumerate().filter(|(_, a)| !**a) {
            let channels = layout.audio_in[i] as usize;
            let ptrs = &mut tables.in_ptrs[i];
            for slot in ptrs.iter_mut().take(channels) {
                *slot = tables.silent_in.as_ptr().cast_mut().cast();
            }
            let buf = &mut tables.inputs[i];
            buf.numChannels = channels as i32;
            buf.silenceFlags = SilenceFlags::first(channels).raw();
            buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
        }
        let mut empty: [crate::audio_buffer::AudioBufferMut<'_, F>; 0] = [];
        let outputs: &mut [crate::audio_buffer::AudioBufferMut<'_, F>] =
            match audio_outputs.as_deref_mut() {
                Some(o) => o,
                None => &mut empty,
            };
        for (output, &i) in outputs.iter_mut().zip(&layout.idx_out) {
            let ptrs = &mut tables.out_ptrs[i];
            let channels = output.planes.channels().count();
            if channels != layout.audio_out[i] as usize || output.planes.frames().get() != n {
                return Err(invalid(
                    "an output buffer differs from its bus in channels or frames",
                ));
            }
            for (c, slot) in ptrs.iter_mut().enumerate().take(channels) {
                *slot = output.planes.plane_mut(c).as_mut_ptr().cast();
            }
            let buf = &mut tables.outputs[i];
            buf.numChannels = channels as i32;
            buf.silenceFlags = 0;
            buf.__field0.channelBuffers32 = ptrs.as_mut_ptr().cast();
        }
        for (input, &i) in audio_inputs.iter().zip(&layout.idx_in) {
            let (channels, silence) = match input {
                AudioInput::Buffer(b) => {
                    let ptrs = &mut tables.in_ptrs[i];
                    let channels = b.planes.channels().count();
                    if channels != layout.audio_in[i] as usize || b.planes.frames().get() != n {
                        return Err(invalid(
                            "an input buffer differs from its bus in channels or frames",
                        ));
                    }
                    for (c, slot) in ptrs.iter_mut().enumerate().take(channels) {
                        *slot = b.planes.plane(c).as_ptr().cast_mut().cast();
                    }
                    (channels, b.silence.raw())
                }
                AudioInput::InPlace => {
                    let channels = layout.audio_in[i] as usize;
                    if !layout.active_out.get(i).copied().unwrap_or(false)
                        || layout.audio_out.get(i).copied() != Some(channels as u32)
                    {
                        return Err(invalid(
                            "an in-place input needs an active output bus of the same index and width",
                        ));
                    }
                    let out = &tables.out_ptrs[i];
                    tables.in_ptrs[i][..channels].copy_from_slice(&out[..channels]);
                    (channels, 0)
                }
            };
            let buf = &mut tables.inputs[i];
            buf.numChannels = channels as i32;
            buf.silenceFlags = silence;
            buf.__field0.channelBuffers32 = tables.in_ptrs[i].as_mut_ptr().cast();
        }
    }
    state
        .scratch
        .fill(
            in_events.as_ref(),
            in_changes,
            u32::try_from(n).unwrap_or(u32::MAX),
            out_events.is_some(),
            out_changes.is_some(),
        )
        .map_err(fit_error)?;
    if let Some(e) = out_events.as_deref_mut() {
        e.clear();
    }
    if let Some(c) = out_changes.as_deref_mut() {
        c.clear();
    }
    // Strictly increasing from block to block, on the clock `IComponentHandlerSystemTime` answers.
    let system_time =
        crate::host::system_time().max(state.last_system_time.map_or(i64::MIN, |t| t + 1));
    state.last_system_time = Some(system_time);
    let mut context: ProcessContext = crate::events::codec::context(
        transport.unwrap_or(&crate::events::Transport::new()),
        sample_rate,
        system_time,
    );
    let mut data = ProcessData {
        processMode: if role.setup.mode == ProcessMode::Offline {
            2
        } else {
            i32::from(prefetch)
        },
        symbolicSampleSize: match role.width {
            FloatWidth::F32 => 0,
            FloatWidth::F64 => 1,
        },
        numSamples: n as i32,
        numInputs: tables.inputs.len() as i32,
        numOutputs: tables.outputs.len() as i32,
        inputs: tables.inputs.as_mut_ptr(),
        outputs: tables.outputs.as_mut_ptr(),
        inputParameterChanges: state.scratch.in_changes_ptr(),
        outputParameterChanges: state.scratch.out_changes_ptr(),
        inputEvents: state.scratch.in_events_ptr(),
        outputEvents: state.scratch.out_events_ptr(),
        processContext: &mut context,
    };
    state.scratch.begin();
    // SAFETY: the role is held and the plugin not gone; every pointer of `data` is valid for the call and
    // owned by `state`, the app's buffers (borrowed for the call) or the local context.
    let r = unsafe { role.plugin.com().process(&mut data) };
    state.scratch.end();
    // Read back the silence flags the plugin left on the outputs.
    if !flush && let Some(outputs) = audio_outputs.as_mut() {
        for (output, &i) in outputs.iter_mut().zip(&role.layout.idx_out) {
            output.silence = SilenceFlags::from_raw(state.tables.outputs[i].silenceFlags);
        }
    }
    match (out_events.as_mut(), out_changes.as_mut()) {
        (Some(e), Some(c)) => state.scratch.copy_out(e, c),
        (Some(e), None) => state
            .scratch
            .copy_out(e, &mut OutChanges::with_capacity(ChangeCapacity::new(0, 0))),
        (None, Some(c)) => state
            .scratch
            .copy_out(&mut OutEvents::with_capacity(EventCapacity::new(0, 0)), c),
        (None, None) => {}
    }
    if read(r) != Reading::Ok {
        return Err(refusal(
            Operation::Process,
            r,
            "the plugin's process did not answer kResultOk",
        ));
    }
    Ok(())
}
