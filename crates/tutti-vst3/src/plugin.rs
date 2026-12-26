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
use crate::host_run_loop::Registrations;
use crate::host_state::HostState;
use crate::id::ClassId;
use crate::main_cell::MainCell;
use crate::module::Module;

/// A number that names one plugin instance, unique in the process.
///
/// The function given to [`Host::with_notify`] is told which plugin raised something by this id.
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

    /// Returns the number.
    ///
    /// See [`Plugin`] for an example.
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
    /// The run loop's registrations; there are none off Linux.
    run: Registrations,
    activation: Option<Arc<Activation>>,
    configured: Option<Configured>,
    layout: Option<BusLayout>,
    /// The audio buses the app activated: `(is_output, index)`.
    bus_active: std::collections::BTreeSet<(bool, usize)>,
    /// The value the app keeps with the plugin (`Plugin::keep_until_destroyed`): dropped after
    /// `destroy`, before the host context, the exchange and the module.
    kept: Option<Box<dyn Any + Send>>,
    // Dropped after `destroy`: the plugin may call the host until then.
    _context: Box<dyn ContextObject>,
    exchange: Arc<Exchange>,
    handler: ComWrapper<Handler>,
    // Last: the library stays loaded until the plugin is gone.
    module: Module,
}

/// A loaded plugin, such as one effect or one instrument, in the state `S`.
///
/// This is the handle your *main thread* uses. You get one from
/// [`Factory::create_plugin`](crate::Factory::create_plugin) and move it through its states. Audio
/// is processed by a separate [`Processor`], which [`activate`](Plugin::activate) gives you.
///
/// # How the states follow each other
///
/// ```text
/// create_plugin ─► Plugin<Inactive> ──setup_processing──► Plugin<SetUp> ──activate──► (Plugin<Active>, Processor)
///                        (terminate only)             ▲  │ setup_processing             │
///                                                     │  ▼                              │ deactivate(self)
///                                                     └── Plugin<SetUp> ◄───────────────┘
/// ```
///
/// Each call is where its header annotation puts it; where the binding allows more, the method's
/// doc says so. Every controller and component call is `[UI-thread]`, and a `Plugin` being `!Send`
/// keeps `terminate` on the creating thread.
///
/// # Examples
///
/// From a new plugin to an active one and back:
///
/// ```
/// use tutti_vst3::tutti_buffers::MaxBlock;
/// use tutti_vst3::tutti_units::{SampleRate, Samples};
/// use tutti_vst3::{BlockCapacity, InterfaceId, ProcessSetup};
/// # use tutti_vst3::{Host, Module};
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, tutti_vst3_test_plugin::library_path())?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.filter_map(Result::ok)
/// #     .find(|c| c.is_effect()).ok_or("none")?;
/// let host = Host::new(main, "my host")?;
/// let mut plugin = factory.create_plugin(&host, &class.id)?;
///
/// // Who is it?
/// assert_eq!(plugin.class_id(), &class.id);
/// assert_eq!(plugin.class_info(), &class);
/// assert_eq!(plugin.module().path(), module.path());
/// assert!(plugin.has_controller());
/// println!("instance {}", plugin.id().get());
///
/// // Set it up for a sample type, a sample rate and a largest block.
/// assert!(plugin.can_process::<f32>());
/// let setup = ProcessSetup::new(
///     MaxBlock::new(Samples::new(64)).ok_or("block")?,
///     SampleRate::new(48_000.0).ok_or("rate")?,
/// );
/// let mut plugin = plugin.setup_processing::<f32>(setup)?;
/// plugin.activate_default_buses()?;
/// let delay = plugin.latency()?;
/// let ring_out = plugin.tail();
/// let needs = plugin.context_requirements();
///
/// // Activate. The `Processor` goes to the audio thread.
/// let (mut plugin, _processor) =
///     plugin.activate(BlockCapacity::default(), BlockCapacity::default())?;
/// assert_eq!(plugin.latency()?, delay);
/// assert_eq!(plugin.tail(), ring_out);
/// assert_eq!(plugin.counts().panics, 0);
///
/// // A bare pointer to an interface this crate has no wrapper for.
/// let icomponent = InterfaceId::from_inline_uid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802);
/// let object = plugin.raw_component_interface(&icomponent).ok_or("no IComponent")?;
/// assert!(!object.as_ptr().is_null());
/// drop(object);
///
/// let stopped = plugin.deactivate()?;
/// assert!(stopped.refused.is_none());
/// let plugin = stopped.plugin.into_inactive();
/// assert!(plugin.close()?.refused.is_none());
/// # let _ = needs;
/// # Ok(())
/// # }
/// ```
///
/// # The states
///
/// `S` is [`Inactive`] (made, not set up), [`SetUp`] or [`Active`]. A call that VST 3 forbids in a
/// state does not exist on that state, so it does not compile.
///
/// A plugin that is not set up cannot be activated or deactivated:
///
/// ```compile_fail,E0599
/// use tutti_vst3::{Inactive, Plugin};
/// fn skip_setup(plugin: Plugin<Inactive>) {
///     let _ = plugin.activate(Default::default(), Default::default());
/// }
/// ```
///
/// ```compile_fail,E0599
/// use tutti_vst3::{Inactive, Plugin};
/// fn never_active(plugin: Plugin<Inactive>) {
///     let _ = plugin.deactivate();
/// }
/// ```
///
/// An active plugin cannot be activated again, set up again or have a bus switched on:
///
/// ```compile_fail,E0599
/// use tutti_vst3::{Active, Plugin};
/// fn again(plugin: Plugin<Active>) {
///     let _ = plugin.activate(Default::default(), Default::default());
/// }
/// ```
///
/// ```compile_fail,E0599
/// use tutti_vst3::{Active, Plugin};
/// use tutti_vst3::ProcessSetup;
/// fn reconfigure(plugin: Plugin<Active>, setup: ProcessSetup) {
///     let _ = plugin.setup_processing::<f32>(setup);
/// }
/// ```
///
/// ```compile_fail,E0599
/// use tutti_vst3::{Direction, MediaType};
/// use tutti_vst3::{Active, Plugin};
/// fn bus(plugin: &mut Plugin<Active>) {
///     let _ = plugin.activate_bus(MediaType::Audio, Direction::Input, 0);
/// }
/// ```
///
/// The audio thread's calls belong to [`AudioThread`], not to this handle:
///
/// ```compile_fail,E0599
/// use tutti_vst3::{Active, Plugin};
/// fn on_main(plugin: &mut Plugin<Active>) {
///     let _ = plugin.start_processing();
/// }
/// ```
///
/// ```compile_fail,E0599
/// use tutti_vst3::{Active, Plugin};
/// fn on_main(plugin: &mut Plugin<Active>) {
///     let _ = plugin.process(todo!::<tutti_vst3::Process<'_, '_, '_, f32>>());
/// }
/// ```
///
/// A block of `f32` takes `f32` buffers:
///
/// ```compile_fail,E0308
/// use tutti_vst3::AudioBufferMut;
/// use tutti_vst3::Process;
/// use tutti_vst3::tutti_units::Samples;
/// fn mixed(out: &mut [AudioBufferMut<'_, f64>]) {
///     let _ = Process::<f32>::new(Samples::new(64)).audio_outputs(out);
/// }
/// ```
///
/// A view borrows the plugin mutably, so two views of one plugin are never alive together:
///
/// ```compile_fail,E0499
/// use tutti_vst3::{Inactive, Plugin};
/// fn two(plugin: &mut Plugin<Inactive>) {
///     let params = plugin.params();
///     let state = plugin.state();
///     let _ = (params, state);
/// }
/// ```
///
/// Processing is not a state. It is a flag of the audio thread
/// ([`AudioThread::is_processing`]), because the audio thread flips it while the main thread holds
/// the `Plugin<Active>`.
///
/// # While the audio thread is processing
///
/// The main thread keeps working while the audio thread is inside a block.
///
/// | Call on a `Plugin<Active>` | What happens |
/// |---|---|
/// | The views (`params()`, `state()`, `gui()`, ...), [`bus_layout`](Plugin::bus_layout), [`latency`](Plugin::latency), [`tail`](Plugin::tail) | Run at once. VST 3 allows every `[UI-thread]` call during `process`, and the binding adds no lock |
/// | [`take_notices`](Plugin::take_notices), [`host_events`](Plugin::host_events), [`take_edits`](Plugin::take_edits), [`dispatch_data`](Plugin::dispatch_data), the counts | Run at once: they read what was recorded |
/// | [`deactivate`](Plugin::deactivate), and dropping the plugin | Wait for the block to end, then run |
/// | [`close`](Plugin::close) | Never waits: gives the plugin back with [`ErrorKind::Busy`](crate::ErrorKind::Busy) |
///
/// # Which types can move between threads
///
/// A [`Processor`] and a [`Module`] can go to another thread. A `Plugin` cannot, nor can the
/// [`Host`](crate::Host) or a view of the plugin:
///
/// ```
/// fn is_send<T: Send>() {}
/// fn is_sync<T: Sync>() {}
/// is_send::<tutti_vst3::Processor>();
/// is_send::<tutti_vst3::Module>();
/// is_sync::<tutti_vst3::Module>();
/// is_send::<tutti_vst3::Error>();
/// is_sync::<tutti_vst3::Error>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_vst3::Plugin<tutti_vst3::Inactive>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_vst3::Plugin<tutti_vst3::Active>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_vst3::Host>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_vst3::PluginState<'static, tutti_vst3::Inactive>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_vst3::PluginParams<'static, tutti_vst3::Inactive>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_vst3::AudioThread<'static>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_sync<T: Sync>() {}
/// is_sync::<tutti_vst3::AudioThread<'static>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_vst3::Failed<tutti_vst3::SetUp>>();
/// ```
///
/// The binding takes the role's lock in the calls of this table that wait or refuse, and in no
/// other main-thread call.
///
/// What a plugin makes of a state save that runs beside its own `process` is the plugin's rule.
///
/// # Component and controller
///
/// A VST 3 plugin has two parts. The *component* processes audio. The *edit controller* has the
/// parameters and the editor window. They are one object, or two classes of the factory.
///
/// With two, the factory lists the controller with the category
/// [`Category::ComponentController`](crate::Category::ComponentController). You pass the
/// *component's* id to [`create_plugin`](crate::Factory::create_plugin), and the binding creates
/// and connects the controller itself.
///
/// For your app this means:
///
/// - **State is two blobs.** The plugin's [`state`](Plugin::state) saves the component's and the
///   controller's own. A load gives the component's bytes to `setState` and to the controller's
///   `setComponentState`, so the controller's parameters follow. This holds for a single-object
///   plugin too.
/// - **The halves talk** through [messages](crate::PluginMessaging) and
///   [data exchange](crate::DataExchangeLimit). You can send a message to either half, and do not
///   see the plugin's own traffic.
/// - **Edits come from the controller.** The app carries each to the processor, and sends its own
///   `set_value` values there as parameter changes too.
/// - **Every view is offered in every state**, and activation leaves the controller alone.
///
/// # Dropping a plugin
///
/// Dropping a plugin ends it like [`close`](Plugin::close), but *waits* for a block in progress.
/// Processing stops if it was started and `setActive(false)` runs. The editor, its context menus
/// and any data-exchange queue the plugin left open are closed. The component handler is cleared,
/// the connection proxies disconnected, `terminate` runs on the component and on a separate
/// controller, and both are released. The library's exit hook runs when the last user of the
/// [`Module`] is gone.
///
/// A plugin swapped out of the borrow that [`enter_on_main_thread`](Plugin::enter_on_main_thread)
/// returned, and dropped while the role is in use, is ended when the [`AudioThread`] ends. If that
/// `AudioThread` is forgotten (`mem::forget`), the plugin is leaked.
///
/// # Panics
///
/// Dropping a plugin from inside one of its own host callbacks panics, unless the thread is already
/// panicking. The instance is then leaked instead of destroyed under a live call. A panic in a host
/// callback is caught and counted ([`Counts::panics`]), never carried into C.
///
/// A swapped-out plugin is ended by the `AudioThread`'s drop, on that thread: processing stops if
/// it was started, and the plugin is deactivated and destroyed in the usual order. Destroying it
/// while the role is in use would be a use after free, so with a forgotten `AudioThread` it is
/// leaked, silently. [`close`](Plugin::close) is the call that reports a role in use. A drop does
/// not report a plugin's refusal of `setActive(false)`; `close` does.
// `tests/host/auto_traits.rs` pins which types are `Send` and `Sync`, type by type.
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

    /// Returns the number that names this instance.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.inner.host_state.id
    }

    /// Returns the id of the class the plugin was created from.
    #[must_use]
    pub fn class_id(&self) -> &ClassId {
        &self.inner.class.id
    }

    /// Returns the class the plugin was created from, as the factory listed it then.
    #[must_use]
    pub fn class_info(&self) -> &ClassInfo {
        &self.inner.class
    }

    /// Returns the module the plugin came from.
    #[must_use]
    pub fn module(&self) -> &Module {
        &self.inner.module
    }

    /// Returns `true` if the plugin has an edit controller. A plugin without one is legal.
    ///
    /// [`params`](Plugin::params) and the other views of the controller are then `None`.
    #[must_use]
    pub fn has_controller(&self) -> bool {
        self.inner.controller.is_some()
    }
}
