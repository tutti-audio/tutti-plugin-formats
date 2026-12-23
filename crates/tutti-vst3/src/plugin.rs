mod activation;
mod audio;
mod buses;
mod create;
mod lifecycle;
mod raw;
mod reads;
mod states;
mod teardown;
mod views;

pub(crate) use activation::Activation;
use activation::{ActivationState, Configured, Tables, tail_of};
pub use audio::{AudioThread, Processing, Processor, ProcessorCounts};
pub use buses::Buses;
use buses::Layout;
pub(crate) use buses::{bus_index, direction_raw, media_raw};
pub(crate) use create::create;
use create::read_param_ids;
pub use lifecycle::Deactivated;
pub use raw::RawInterface;
pub use reads::{Counts, Edits};
pub use states::{Active, Audio, Inactive, Main, PreActive, SetUp, State};
pub use teardown::PluginClosed;
pub(crate) use views::Parts;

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

/// The most parameters the binding reads from a plugin.
/// The most parameters a host lists: a count above it is a plugin fault, wherever it is read.
pub(crate) const MAX_PARAMS: usize = 1 << 20;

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
}
