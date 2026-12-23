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

/// Names one plugin instance in what the plugin told the host and in the host traits' calls.
///
/// An id is unique in the process and never reused. [`Plugin::id`] gives it; a
/// [`Host::with_notify`](crate::Host::with_notify) wake and the host traits receive it, so one callback
/// can serve several plugins.
///
/// # Examples
///
/// ```
/// use std::collections::HashMap;
/// use tutti_clap::{Inactive, InstanceId, Plugin};
///
/// // The app keys its per-plugin state by the id a wake or a host trait names.
/// fn track(plugins: &[Plugin<Inactive>]) -> HashMap<InstanceId, String> {
///     plugins.iter().map(|p| (p.id(), p.descriptor().name.clone())).collect()
/// }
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

    /// The id as a number.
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
    /// What the plugin logged and the app has not taken. [`Plugin::close`] reads it after the teardown.
    logs: Arc<Logs>,
    activation: Option<Arc<Activation>>,
    /// The adapters of a `flush` on the inactive plugin, and what it refused.
    flusher: Flusher,
    flush_refused: Counter<Losses>,
    /// The gui, if one was created, and the window the plugin was given.
    gui: GuiSlot,
    /// Whether the app said the mini curve is observed (`set_observed`); `render` is refused while not.
    #[cfg(feature = "unstable-drafts")]
    mini_curve_observed: bool,
    /// The background job of the transition the plugin is in, if it is in one.
    #[cfg(feature = "unstable-drafts")]
    transition: Option<Arc<crate::ext::background_progress::Job>>,
    /// The value the app keeps with the plugin (`Plugin::keep_until_destroyed`): dropped after `destroy`, before the
    /// host block and the entry.
    kept: Option<Box<dyn Any + Send>>,
    // Dropped after `destroy`: the plugin may call the host until then, and the host's library must stay
    // loaded until the plugin is gone.
    host: HostHandle,
    entry: Entry,
}

/// A plugin instance on the main thread, in the state `S`.
///
/// It is `!Send`: a plugin's main-thread calls stay on the thread of its [`Host`](crate::Host). Every method that can make
/// the plugin run code takes `&mut self` (or `self`), because the plugin may call back into the host's
/// main-thread tables during any call into it.
///
/// Dropping it runs CLAP's order: a background job (with the `unstable-drafts` feature) is canceled and
/// settled, the gui is destroyed, the plugin is deactivated if it is active, then `destroy`, then the
/// [kept value](Plugin::keep_until_destroyed) is dropped, then the host block and the library keep. The drop of an
/// active plugin waits for a block another thread is processing. [`close`](Self::close) is the call that
/// never waits.
///
/// A thread that is both the plugin's main thread and its audio thread (an offline bounce) takes the role
/// with [`enter_on_main_thread`](Plugin::enter_on_main_thread), whose [`AudioThread`] keeps the plugin mutably borrowed: the
/// borrow keeps it from being dropped or moved by name. A plugin swapped out of the returned `&mut Plugin`
/// (`mem::replace`, `mem::swap`) and dropped while the role is held is torn down when the role ends.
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
/// # Panics
///
/// Never. A plugin dropped on the thread that holds the role through [`enter_on_main_thread`](Plugin::enter_on_main_thread) (one
/// taken out of the returned `&mut Plugin`) is not torn down there: it waits, and the [`AudioThread`]'s drop
/// stops processing if it was started, deactivates and destroys it in the usual order, on this thread. If
/// that [`AudioThread`] was forgotten with `mem::forget`, the plugin is leaked (destroying it under a role
/// that is still held would be a use after free), silently: [`close`](Self::close) is the call that reports a
/// held role. Another thread's forgotten [`AudioThread`] leaves the role held for good, and the drop
/// waits for it as it waits for a block in flight, so use [`close`](Self::close) where an
/// [`AudioThread`] may have leaked.
///
/// # Examples
///
/// Moving through the states, and giving a refused step's plugin back:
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
///     Ok(active.deactivate()?) // `?` here: `Box<dyn Error>` takes the error that hands the plugin back
/// }
/// # let _ = cycle;
/// ```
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

    /// Calls `on_main_thread` (`[main-thread]`): the host's answer to a
    /// [`CALLBACK`](crate::Requests::CALLBACK) request, which it ends. A request the plugin makes from inside
    /// it is another one, and the wake runs for it ([`Host::with_notify`](crate::Host::with_notify)).
    pub fn on_main_thread(&mut self) {
        self.inner.host_state.notices.callback_answered();
        if let Some(call) = self.inner.plugin.get().on_main_thread {
            // SAFETY: the plugin's own call, on the main thread (`Plugin` is `!Send`).
            unsafe { call(self.inner.plugin.0.as_ptr()) };
            self.inner.host.on_main_thread_returned();
        }
    }

    /// The plugin's descriptor, as `clap_plugin::desc` gave it when the plugin was made.
    #[must_use]
    pub fn descriptor(&self) -> &Descriptor {
        &self.inner.descriptor
    }

    /// Marks the plugin used when `reached`: the calls that use it call this once they hold the plugin's view.
    fn mark_used_if(&self, reached: bool) {
        if reached {
            self.inner.host_state.mark_used();
        }
    }

    /// The entry of the library the plugin came from.
    #[must_use]
    pub fn entry(&self) -> &Entry {
        &self.inner.entry
    }

    /// The id naming this plugin in what it told the host.
    #[must_use]
    pub fn id(&self) -> InstanceId {
        self.inner.host_state.id
    }

    /// What the plugin told the host since the last take, and clears it, except a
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
    /// # let _ = after_a_call::<tutti_clap::Inactive>;
    /// ```
    #[must_use]
    pub fn take_notices(&self) -> Notices {
        self.inner.host_state.panics.bin.clear();
        self.inner.host_state.notices.take()
    }

    /// The commands the plugin asked of the app and the app has not taken, oldest first. The iterator drains
    /// them as it goes, so one that is dropped early leaves the rest queued.
    ///
    /// The queue holds up to [`Host::with_command_capacity`](crate::Host::with_command_capacity) commands; a call past it, or one refused by the thread
    /// rule, is counted in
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
    /// # let _ = drain::<tutti_clap::Inactive>;
    /// ```
    pub fn host_events(&mut self) -> impl Iterator<Item = HostEvent> + '_ {
        let host = &self.inner.host;
        std::iter::from_fn(move || host.block().main.borrow_mut().pop())
    }

    /// The messages the plugin logged through `clap.log`, from any thread, and the app has not taken, oldest
    /// first. The iterator drains as it goes, so one that is dropped early leaves the rest held.
    ///
    /// Up to [`Host::with_log_capacity`](crate::Host::with_log_capacity) messages are held; one past that, or longer than
    /// [`MAX_LOG_MESSAGE_BYTES`](crate::MAX_LOG_MESSAGE_BYTES), is counted in [`Counts::plugin_logs_lost`].
    /// [`close`](Plugin::close) returns what is still held; a plugin that is dropped takes it with it.
    pub fn plugin_logs(&mut self) -> impl Iterator<Item = PluginLog> + '_ {
        let logs = &self.inner.logs;
        std::iter::from_fn(move || logs.pop())
    }
}
