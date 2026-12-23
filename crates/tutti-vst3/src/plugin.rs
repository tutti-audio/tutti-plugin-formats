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
use activation::Configured;
pub use audio::{AudioThread, Processing, Processor, ProcessorCounts};
pub use buses::Buses;
pub(crate) use buses::{bus_index, direction_raw, media_raw};
pub(crate) use create::create;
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
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tutti_rt_main_thread::MainThreadMarker;
use tutti_vst3_sys::Steinberg::Vst::{IAudioProcessor, IComponent, IEditController};
use tutti_vst3_sys::{ComPtr, ComWrapper};

use crate::bus::BusLayout;
use crate::callbacks::{ConnectionProxy, ContextObject, Handler, MainState};
use crate::exchange::Exchange;
use crate::ext::gui::GuiSlot;
use crate::factory::ClassInfo;
use crate::host_state::HostState;
use crate::id::ClassId;
use crate::main_cell::MainCell;
use crate::module::Module;

/// The id of a plugin instance, unique in the process; the wake [`Host::with_notify`] gets names it.
///
/// [`Host::with_notify`]: crate::host::Host::with_notify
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

/// The most parameters the binding reads from a plugin: a higher count is a plugin fault.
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
