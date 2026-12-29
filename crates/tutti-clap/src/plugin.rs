//! A plugin instance: [`Plugin`] on the main thread, [`Processor`] on the audio thread.

pub(crate) mod activate;
pub(crate) mod activation;
mod audio_thread;
#[cfg(feature = "unstable-drafts")]
mod background;
mod counts;
mod create;
pub(crate) mod descriptor;
#[cfg(feature = "unstable-drafts")]
mod draft_views;
pub(crate) mod layout;
mod states;
mod teardown;
mod views;

use crate::callbacks::HostHandle;
use crate::entry::Entry;
use crate::ext::Extensions;
use crate::ext::gui::GuiSlot;
use crate::ext::params::ParamRescan;
use crate::host::{HostEvent, Notices, PluginLog};
use crate::host_state::HostState;
use crate::logs::Logs;
use crate::process::Flusher;
use activation::Activation;
use clap_sys::plugin::clap_plugin;
use std::any::Any;
use std::fmt;
use std::marker::PhantomData;
use std::mem::ManuallyDrop;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tutti_rt_metrics::Counter;
use tutti_units::Losses;

pub use audio_thread::{AudioThread, Processing, Processor};
#[cfg(feature = "unstable-drafts")]
pub use background::{Activating, Deactivating, Transition, Unfinished};
pub use counts::{Counts, ProcessorCounts};
pub use descriptor::Descriptor;
pub use states::{Active, Audio, Inactive, Main, State};
pub use teardown::PluginClosed;
pub use views::RawInterface;

/// The number that names one plugin instance.
///
/// It appears in what a plugin tells the host and in the calls of the host traits, so that one
/// callback can serve several plugins. [`Plugin::id`] returns it. An id is unique in the process
/// and never reused.
///
/// # Examples
///
/// Keep your own data for each plugin under its id:
///
/// ```
/// use std::collections::HashMap;
/// use tutti_clap::{Inactive, InstanceId, Plugin};
///
/// fn track(plugins: &[Plugin<Inactive>]) -> HashMap<InstanceId, String> {
///     plugins.iter().map(|p| (p.id(), p.descriptor().name.clone())).collect()
/// }
///
/// # let _ = track;
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InstanceId(u64);

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl InstanceId {
    /// A new id, unique in this process.
    pub(crate) fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }

    /// Returns the id as a number.
    #[must_use]
    pub fn get(self) -> u64 {
        self.0
    }
}

/// A `clap_plugin` the typestate lets one thread at a time call.
#[derive(Clone, Copy)]
pub(crate) struct PluginPtr(pub(crate) NonNull<clap_plugin>);

// SAFETY: the pointer is only called through the rules of CLAP's thread annotations, which the `Plugin`
// (main thread) and the audio-thread role (one holder at a time) enforce; the plugin is trusted to follow
// CLAP.
unsafe impl Send for PluginPtr {}

// SAFETY: as above; `get_extension` is the one call CLAP allows from any thread.
unsafe impl Sync for PluginPtr {}

impl PluginPtr {
    pub(crate) fn get(&self) -> &clap_plugin {
        // SAFETY: the plugin is live until `destroy`, which runs after every holder of a `PluginPtr`
        // has stopped calling (the role is `gone`).
        unsafe { self.0.as_ref() }
    }
}

struct Inner {
    plugin: PluginPtr,
    extensions: Extensions,
    descriptor: Descriptor,
    host_state: Arc<HostState>,
    /// What the plugin logged and the app has not taken. [`Plugin::close`] reads it after the
    /// teardown.
    logs: Arc<Logs>,
    activation: Option<Arc<Activation>>,
    /// The adapters of a `flush` on the inactive plugin, and what it refused.
    flusher: Flusher,
    flush_refused: Counter<Losses>,
    /// The gui, if one was created, and the window the plugin was given.
    gui: GuiSlot,
    /// Whether the app said the mini curve is observed (`set_observed`); `render` is refused while
    /// not.
    #[cfg(feature = "unstable-drafts")]
    mini_curve_observed: bool,
    /// The background job of the transition the plugin is in, if it is in one.
    #[cfg(feature = "unstable-drafts")]
    transition: Option<Arc<crate::ext::background_progress::Job>>,
    /// The value the app keeps with the plugin (`Plugin::keep_until_destroyed`): dropped after
    /// `destroy`, before the host block and the entry.
    kept: Option<Box<dyn Any + Send>>,
    // Dropped after `destroy`: the plugin may call the host until then, and the host's library must stay
    // loaded until the plugin is gone.
    host: HostHandle,
    entry: Entry,
}

/// One loaded instrument or effect, as the main thread sees it.
///
/// [`PluginFactory::create_plugin`](crate::PluginFactory::create_plugin) makes one in the state
/// [`Inactive`]. [`activate`](Plugin::activate) turns it into a `Plugin<Active>`, which can play,
/// and the audio thread's [`Processor`]. The state `S` decides which methods exist.
///
/// It is `!Send`: a plugin's main-thread calls stay on the thread of its [`Host`](crate::Host).
/// Every method that can make the plugin run code takes `&mut self` or `self`, because the plugin
/// may call back into the host during any call into it.
///
/// # Examples
///
/// Activate a plugin, then give it back:
///
/// ```
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::EventCapacity;
/// use tutti_clap::tutti_buffers::MaxBlock;
/// use tutti_clap::tutti_units::{SampleRate, Samples};
///
/// fn cycle(plugin: Plugin<Inactive>) -> Result<Plugin<Inactive>, Box<dyn std::error::Error>> {
///     let (active, processor) = plugin.activate::<f32>(
///         SampleRate::new(44_100.0).ok_or("rate")?,
///         Samples::new(1),
///         MaxBlock::new(Samples::new(512)).ok_or("block")?,
///         EventCapacity::new(16, 0),
///     )?;
///     drop(processor); // the audio side is done: `deactivate` ends the activation
///     Ok(active.deactivate()?) // `?`: `Box<dyn Error>` takes the error that returns the plugin
/// }
///
/// # let _ = cycle;
/// ```
///
/// # Dropping
///
/// Dropping it runs CLAP's order:
///
/// 1. a background job (with the `unstable-drafts` feature) is canceled and finished off;
/// 2. the window is destroyed;
/// 3. the plugin is deactivated, if it is active;
/// 4. `destroy` is called;
/// 5. the [kept value](Plugin::keep_until_destroyed) is dropped;
/// 6. the host and the library are released.
///
/// The drop of an active plugin waits for a block another thread is processing.
/// [`close`](Self::close) is the call that never waits.
///
/// # Borrowed while one thread is both
///
/// An offline render has one thread that is both main and audio thread. It uses
/// [`enter_on_main_thread`](Plugin::enter_on_main_thread), whose [`AudioThread`] keeps the plugin
/// mutably borrowed. These do not compile. Dropping the plugin meanwhile:
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn drop_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     drop(plugin); // error[E0505]: the `AudioThread` keeps the plugin borrowed
///     drop(audio);
/// }
/// ```
///
/// Letting go of the returned `&mut Plugin` early does not free the plugin:
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn drop_after_the_half_is_dropped(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     let _ = half;
///     drop(plugin); // error[E0505]: the `AudioThread` still lives
///     drop(audio);
/// }
/// ```
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn close_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     let _ = plugin.close(); // error[E0505]
///     drop(audio);
/// }
/// ```
///
/// ```compile_fail,E0505
/// use tutti_clap::{Active, Plugin, Processor};
///
/// fn move_while_held(mut plugin: Plugin<Active>, mut processor: Processor) {
///     let (audio, _plugin) = plugin.enter_on_main_thread(&mut processor).unwrap();
///     let moved = plugin; // error[E0505]
///     drop(audio);
///     drop(moved);
/// }
/// ```
///
/// # States
///
/// ```text
///                 activate                  enter (per block), or enter_on_main_thread
///   Plugin<Inactive> ─────▶ Plugin<Active> + Processor ─────▶ AudioThread
///         ▲                        │                              │ start_processing ▶ Processing: process
///         └────── deactivate ──────┘                              ▼
///                                                          released at the end of the block
/// ```
///
/// | Where | Calls |
/// |---|---|
/// | `Plugin<Inactive>` | [`activate`](Plugin::activate); the scans of ports, parameters and state; `flush` of the parameters |
/// | `Plugin<Active>` | [`deactivate`](Plugin::deactivate), [`enter_on_main_thread`](Plugin::enter_on_main_thread); the same scans where CLAP allows them while active; `latency`, `voice_info` |
/// | any `Plugin<S>` | [`take_notices`](Plugin::take_notices), [`host_events`](Plugin::host_events), [`on_main_thread`](Plugin::on_main_thread), [`close`](Plugin::close), [`descriptor`](Plugin::descriptor), the counters |
/// | [`Processor`] | [`enter`](Processor::enter) (never waits; refused on the plugin's own thread), [`counts`](Processor::counts) |
/// | [`AudioThread`] | [`start_processing`](AudioThread::start_processing), [`process`](Processing::process) (on the [`Processing`] it gives), [`stop_processing`](AudioThread::stop_processing), [`reset`](AudioThread::reset), the `Audio` views |
///
/// With the `unstable-drafts` feature a plugin is also `Activating` or `Deactivating` while a
/// background job runs (`Plugin::activate_in_background`); those states have only the calls that
/// cannot race the job. [`State`] and [`Main`] are sealed traits: they name the states and cannot
/// be implemented elsewhere.
///
/// # While the audio thread is running
///
/// While the audio thread is inside a block, the main thread keeps working. Only the calls below
/// take the role's lock.
///
/// | Main-thread call on a `Plugin<Active>` while another thread holds the role | What happens |
/// |---|---|
/// | the `[main-thread]` methods of the extension views (`params()` reads, `state()` save and load, `gui()`, `audio_ports()`, `latency()`, ...) | run at once: CLAP allows every `[main-thread]` call during `process`, and the binding adds no lock. What the plugin makes of a state save beside its own `process` is the plugin's rule |
/// | [`take_notices`](Plugin::take_notices), [`host_events`](Plugin::host_events), [`on_main_thread`](Plugin::on_main_thread), [`update_track_info`](Plugin::update_track_info), the counters | run at once: they read what the callbacks recorded |
/// | [`timers`](Plugin::timers), [`fds`](Plugin::fds) | run at once; while the guard lives, the plugin's own registration calls are refused and counted in [`busy_calls`](Counts::busy_calls) |
/// | [`deactivate`](Plugin::deactivate), and dropping the plugin | **wait** for the block in flight to end, then run. A thread that holds an [`AudioThread`] of [`enter_on_main_thread`](Plugin::enter_on_main_thread) cannot call them by name (the `AudioThread` keeps the plugin borrowed); a plugin swapped out of the returned borrow and dropped there is torn down when the `AudioThread` ends |
/// | [`close`](Plugin::close) | **never waits**: returns the plugin in a [`Failed`](crate::Failed) (`Busy`) while the role is taken |
/// | the calls of an inactive plugin (`flush`, port configuration, `activate`) | do not exist on a `Plugin<Active>`: the types remove them |
///
/// # Calls a state does not have
///
/// An active plugin cannot be activated again:
///
/// ```compile_fail,E0599
/// use tutti_clap::{Active, Plugin};
/// fn again(plugin: Plugin<Active>) {
///     let _ = plugin.activate::<f32>(todo!(), todo!(), todo!(), todo!());
/// }
/// ```
///
/// An inactive plugin cannot be deactivated:
///
/// ```compile_fail,E0599
/// use tutti_clap::{Inactive, Plugin};
/// fn never_active(plugin: Plugin<Inactive>) {
///     let _ = plugin.deactivate();
/// }
/// ```
///
/// The audio thread's calls belong to [`AudioThread`], not to the main-thread handle:
///
/// ```compile_fail,E0599
/// use tutti_clap::{Active, Plugin};
/// fn on_main(plugin: &mut Plugin<Active>) {
///     let _ = plugin.start_processing();
/// }
/// ```
///
/// ```compile_fail,E0599
/// use tutti_clap::{Active, Plugin};
/// fn on_main(plugin: &mut Plugin<Active>) {
///     let _ = plugin.process(todo!::<tutti_clap::Process<'_, '_, '_, f32>>());
/// }
/// ```
///
/// A view borrows the plugin mutably, so two views of one plugin are never alive together:
///
/// ```compile_fail,E0499
/// use tutti_clap::{Inactive, Plugin};
/// fn two(plugin: &mut Plugin<Inactive>) {
///     let params = plugin.params();
///     let state = plugin.state();
///     let _ = (params, state);
/// }
/// ```
///
/// # Threads it may move between
///
/// A plugin and the views of it stay on their thread, so these do not compile:
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_clap::Plugin<tutti_clap::Inactive>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_send<T: Send>() {}
/// is_send::<tutti_clap::PluginState<'static, tutti_clap::Inactive>>();
/// ```
///
/// ```compile_fail,E0277
/// fn is_sync<T: Sync>() {}
/// is_sync::<tutti_clap::PluginState<'static, tutti_clap::Inactive>>();
/// ```
///
/// # Panics
///
/// Never. A plugin dropped on the thread that has the role through
/// [`enter_on_main_thread`](Plugin::enter_on_main_thread) (one taken out of the returned
/// `&mut Plugin`) is not torn down there. The [`AudioThread`]'s drop stops processing if it was
/// started, then deactivates and destroys it in the usual order.
///
/// Two leaks follow from forgetting an [`AudioThread`] with `mem::forget`:
///
/// - if it is this thread's own, the plugin is leaked, silently (destroying it under a role still
///   taken would be a use after free);
/// - if it is another thread's, the role stays taken for good and the drop waits for ever.
///
/// Use [`close`](Self::close) where an [`AudioThread`] may have leaked: it reports a taken role.
pub struct Plugin<S: State = Inactive> {
    inner: ManuallyDrop<Box<Inner>>,
    _state: PhantomData<(S, *const ())>,
}

impl<S: State> fmt::Debug for Plugin<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Plugin")
            .field("id", &self.inner.host_state.id)
            .field("plugin", &self.inner.descriptor.id)
            .field("active", &self.inner.activation.is_some())
            .finish()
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

    /// Calls the plugin back on the main thread, which it asked for.
    ///
    /// This is CLAP's `on_main_thread` (`[main-thread]`), the answer to a
    /// [`CALLBACK`](crate::Requests::CALLBACK) request, which it ends. A request the plugin makes
    /// from inside it is a new one, and the wake runs for it
    /// ([`Host::with_notify`](crate::Host::with_notify)).
    ///
    /// See [`take_notices`](Self::take_notices) for an example.
    pub fn on_main_thread(&mut self) {
        self.inner.host_state.notices.callback_answered();
        if let Some(call) = self.inner.plugin.get().on_main_thread {
            // SAFETY: the plugin's own call, on the main thread (`Plugin` is `!Send`).
            unsafe { call(self.inner.plugin.0.as_ptr()) };
            self.inner.host.on_main_thread_returned();
        }
    }

    /// Returns the plugin's descriptor, as `clap_plugin::desc` gave it when the plugin was made.
    #[must_use]
    pub fn descriptor(&self) -> &Descriptor {
        &self.inner.descriptor
    }

    /// Marks the plugin used when `reached`: the calls that use it call this once they hold the
    /// plugin's view.
    fn mark_used_if(&self, reached: bool) {
        if reached {
            self.inner.host_state.mark_used();
        }
    }

    /// Returns the library the plugin came from.
    #[must_use]
    pub fn entry(&self) -> &Entry {
        &self.inner.entry
    }

    /// Returns the id that names this plugin in what it told the host.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.inner.host_state.id
    }

    /// Returns what the plugin told the host since the last take, and clears it.
    ///
    /// The exception is a
    /// [`CALLBACK`](crate::Requests::CALLBACK) request, which stands until
    /// [`on_main_thread`](Self::on_main_thread) is called. Wait-free apart from freeing the
    /// panic payloads caught on realtime threads, which it does here, on the thread that may free.
    ///
    /// Call it after every call into the plugin on the main thread, after every block, and when the
    /// [`Host::with_notify`](crate::Host::with_notify) wake fires.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::Requests;
    /// use tutti_clap::{Plugin, State};
    ///
    /// fn after_a_call<S: State>(plugin: &mut Plugin<S>) {
    ///     let notices = plugin.take_notices();
    ///     if notices.requests.contains(Requests::CALLBACK) {
    ///         plugin.on_main_thread();
    ///     }
    ///     // With the callback answered and nothing raised since, a second take names no request.
    ///     assert!(plugin.take_notices().requests.is_empty());
    /// }
    ///
    /// # let _ = after_a_call::<tutti_clap::Inactive>;
    /// ```
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.host_state.panics.bin.clear();
        self.inner.host_state.notices.take()
    }

    /// Returns what the plugin said of its parameters since the last take, and clears it.
    ///
    /// It is [`Notices::params`] alone: every other notice stays for
    /// [`take_notices`](Self::take_notices), and the
    /// [`Host::with_notify`](crate::Host::with_notify) wake still runs once until that call.
    ///
    /// Call it before you send the plugin a value. The plugin's values are the newer ones after a
    /// rescan with [`ParamRescan::VALUES`](crate::ParamRescan::VALUES), so of the values you have
    /// not sent yet, those from before the rescan are to be dropped and those after it are not.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{ParamRescan, Plugin, State};
    ///
    /// /// Adds `value` to the values that wait for a block.
    /// fn set<S: State>(plugin: &mut Plugin<S>, waiting: &mut Vec<f64>, value: f64) {
    ///     if plugin.take_params_rescan().contains(ParamRescan::VALUES) {
    ///         waiting.clear();
    ///     }
    ///     waiting.push(value);
    /// }
    ///
    /// # let _ = set::<tutti_clap::Inactive>;
    /// ```
    #[must_use]
    pub fn take_params_rescan(&self) -> ParamRescan {
        self.inner.host_state.notices.take_params()
    }

    /// Returns the commands the plugin sent that you have not taken, oldest first.
    ///
    /// The iterator drains
    /// them as it goes, so one that is dropped early leaves the rest queued.
    ///
    /// The queue holds up to [`Host::with_command_capacity`](crate::Host::with_command_capacity)
    /// commands; a call past it, or one refused by the thread rule, is counted in
    /// [`Counts::host_events_lost`], never waited on.
    ///
    /// # Examples
    ///
    /// Drain the queue after each call into the plugin, in order:
    ///
    /// ```
    /// use tutti_clap::HostEvent;
    /// use tutti_clap::{Plugin, State};
    ///
    /// fn drain<S: State>(plugin: &mut Plugin<S>) -> usize {
    ///     let mut handled = 0;
    ///     for event in plugin.host_events() {
    ///         match event {
    ///             HostEvent::ParamsClear { .. } => handled += 1, // clear what the app holds
    ///             _ => {} // `HostEvent` is `#[non_exhaustive]`
    ///         }
    ///     }
    ///     handled
    /// }
    ///
    /// # let _ = drain::<tutti_clap::Inactive>;
    /// ```
    pub fn host_events(&mut self) -> impl Iterator<Item = HostEvent> + '_ {
        let host = &self.inner.host;
        std::iter::from_fn(move || host.block().main.borrow_mut().pop())
    }

    /// Returns the messages the plugin logged that you have not taken, oldest first.
    ///
    /// These are its `clap.log` messages, from any thread. The iterator drains as it goes, so one
    /// that is dropped early leaves the rest for later.
    ///
    /// Up to [`Host::with_log_capacity`](crate::Host::with_log_capacity) messages are stored; one
    /// past that, or longer than [`MAX_LOG_MESSAGE_BYTES`](crate::MAX_LOG_MESSAGE_BYTES), is
    /// counted in [`Counts::plugin_logs_lost`]. [`close`](Plugin::close) returns what is still
    /// stored; a plugin that is dropped takes it with it.
    pub fn plugin_logs(&mut self) -> impl Iterator<Item = PluginLog> + '_ {
        let logs = &self.inner.logs;
        std::iter::from_fn(move || logs.pop())
    }
}
