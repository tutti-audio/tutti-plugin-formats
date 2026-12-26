//! The ends of a plugin's life: deactivation, close and drop, in CLAP's order.

use super::activation::ActivationState;
use super::states::{Active, Inactive, State};
use super::{Inner, Plugin};
use crate::error::{Error, ErrorKind, Failed};
use crate::host::PluginLog;
use std::any::Any;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::MutexGuard;
use tutti_units::Losses;

impl Inner {
    /// Calls the plugin's `destroy`: the last call into it.
    fn destroy_plugin(&self) {
        if let Some(destroy) = self.plugin.get().destroy {
            // SAFETY: the plugin's own `destroy`, once, on the main thread, with no call outstanding.
            unsafe { destroy(self.plugin.0.as_ptr()) };
        }
    }

    /// Deactivates the active plugin. It uses the role guard passed in, or else takes the role (waiting
    /// for a block in flight when `wait`), ends the activation, stops processing if it is on, and calls
    /// `deactivate` with the role released.
    fn deactivate(
        &mut self,
        wait: bool,
        held: Option<MutexGuard<'_, ActivationState>>,
    ) -> Result<(), Error> {
        let Some(activation) = self.activation.clone() else {
            return Ok(());
        };
        let busy = || {
            Error::new(
                ErrorKind::Busy,
                "deactivate",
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
        // `[audio-thread]`; the plugin's `deactivate` is `[main-thread & active]` and runs with none held.
        state.gone = true;
        state.ports.hand_back(&mut self.host_state.ports_off.lock());
        let plugin = self.plugin.0.as_ptr();
        if state.processing {
            self.host_state.threads.hold(false);
            if let Some(stop) = self.plugin.get().stop_processing {
                // SAFETY: the plugin's own call; this thread holds the role, so it is the audio thread.
                unsafe { stop(plugin) };
            }
            state.processing = false;
            self.host_state.threads.release();
        }
        activation.span.close(self.host_state.audio_totals());
        drop(state);
        #[cfg(feature = "unstable-drafts")]
        self.host_state.release_scratch();
        if let Some(deactivate) = self.plugin.get().deactivate {
            // SAFETY: the plugin's own call, `[main-thread & active]`, with the role released.
            unsafe { deactivate(plugin) };
        }
        self.activation = None;
        Ok(())
    }

    /// Deactivates if active, then destroys, then drops the host and the entry, in that order.
    pub(super) fn finish(mut self: Box<Self>, wait: bool) -> Result<(), Box<Inner>> {
        // Without waiting, the role's lock is taken here and kept until the plugin is deactivated, so no
        // other thread can enter between this probe and the deactivation: everything that can refuse is
        // probed before anything is destroyed.
        let activation = self.activation.clone();
        let mut held = None;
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
            let activation = self.activation.clone();
            if let Some(activation) = activation
                && let Err(inner) = activation.parked.set(self)
            {
                // Another thread than the plugin's cannot hold a `Plugin` (it is `!Send`): leak, never free.
                std::mem::forget(inner);
            }
            return Ok(());
        }
        // A background job ends first: it is canceled, and what it left of an activation is undone.
        #[cfg(feature = "unstable-drafts")]
        if !self.settle_transition(wait) {
            return Err(self);
        }
        // CLAP's order: the gui first, then the activation, then the plugin.
        self.gui.destroy(self.plugin, &self.host_state);
        if self.activation.is_some() {
            if self.deactivate(wait, held.take()).is_err() {
                return Err(self);
            }
        } else {
            drop(held);
        }
        self.destroy_plugin();
        // The kept value goes after the plugin that may use what it holds, on this (the plugin's) thread, and
        // before the host block and the entry.
        drop(self.kept.take());
        self.host_state.panics.bin.clear();
        Ok(())
    }
}

/// What [`Plugin::close`] found when it tore the plugin down.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PluginClosed {
    /// The `clap.log` messages the app had not taken, oldest first: those the plugin logged while
    /// it was deactivated and destroyed are among them.
    pub logs: Vec<PluginLog>,
    /// The plugin's [`Counts::plugin_logs_lost`](crate::Counts::plugin_logs_lost), with what was
    /// lost while it was destroyed.
    pub plugin_logs_lost: Losses,
}

impl<S: State> Drop for Plugin<S> {
    fn drop(&mut self) {
        // SAFETY: `inner` is taken once: here, or by `into_inner`, which never runs this drop.
        let inner = unsafe { ManuallyDrop::take(&mut self.inner) };
        // `wait` is true, so `finish` only fails if it is not waiting.
        let _ = inner.finish(true);
    }
}

impl<S: State> Plugin<S> {
    /// Deactivates the plugin if needed and destroys it, without waiting.
    ///
    /// Use it instead of dropping the plugin when the audio thread may still be running, or to read
    /// the last log messages.
    ///
    /// # Errors
    ///
    /// Returns the plugin in a [`Failed`] ([`ErrorKind::Busy`]) if another thread is inside its
    /// [`AudioThread`](crate::AudioThread), this thread forgot one, or a background job is in
    /// flight. Retry later.
    ///
    /// `Failed` is `!Send`. It converts into [`Error`] (`?` does it), dropping the plugin here,
    /// which waits as `Drop` does. [`into_inner`](Failed::into_inner) keeps the plugin to retry and
    /// [`into_parts`](Failed::into_parts) keeps both.
    ///
    /// # Examples
    ///
    /// Retry while a block is in flight:
    ///
    /// ```
    /// use tutti_clap::{Plugin, State};
    ///
    /// fn shut<S: State>(mut plugin: Plugin<S>) {
    ///     // `close` never waits: while a block is in flight it gives the plugin back.
    ///     while let Err(busy) = plugin.close() {
    ///         plugin = busy.into_inner();
    ///         std::thread::yield_now();
    ///     }
    /// }
    ///
    /// # let _ = shut::<tutti_clap::Inactive>;
    /// ```
    pub fn close(self) -> Result<PluginClosed, Failed<S>> {
        let inner = self.into_inner();
        // The ring outlives the teardown: what the plugin logs while it is destroyed is in it.
        let logs = Arc::clone(&inner.logs);
        match inner.finish(false) {
            Ok(()) => Ok(PluginClosed {
                logs: logs.drain(),
                plugin_logs_lost: logs.losses(),
            }),
            Err(inner) => Err(Failed::new(
                Self::wrap(inner),
                Error::new(
                    ErrorKind::Busy,
                    "close the plugin",
                    "the plugin's audio-thread role or a background job is held",
                ),
                "the plugin was not closed",
            )),
        }
    }
}

impl Plugin<Inactive> {
    /// Keeps a value of yours until the plugin is destroyed.
    ///
    /// Use it for something that must live as long as the plugin does, such as a resource you
    /// handed it through [`raw_plugin`](Plugin::raw_plugin). The binding never looks inside. A
    /// plugin keeps one such value.
    ///
    /// The value is dropped exactly once, on the plugin's thread, after the plugin's `destroy` and
    /// before the host and the library are released. That holds for [`close`](Plugin::close), for a
    /// drop, for a refused activation's dropped plugin and for a plugin swapped out under
    /// [`enter_on_main_thread`](Plugin::enter_on_main_thread).
    ///
    /// Give it before the plugin is used.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidInput`] if the plugin has been used, or has a value already.
    /// `value` is dropped on this thread in both cases.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Inactive, Plugin};
    ///
    /// fn attach(plugin: &mut Plugin<Inactive>) -> Result<(), tutti_clap::Error> {
    ///     // Dropped after the plugin's `destroy`. Call this before `activate`.
    ///     plugin.keep_until_destroyed(Box::new(String::from("licence data")))
    /// }
    ///
    /// # let _ = attach;
    /// ```
    ///
    /// # What counts as use
    ///
    /// A plugin is used by any call that reaches it beyond its descriptor and extension lookup:
    ///
    /// - [`activate`](Self::activate) (and `activate_in_background` with the `unstable-drafts`
    ///   feature);
    /// - a state or state-context `load`, a preset load's `from_location`, a window's `create`;
    /// - a `flush` of the params or of the draft flush-events extension;
    /// - the accessors of the audio-ports family ([`audio_ports`](Plugin::audio_ports),
    ///   [`audio_ports_config`](Plugin::audio_ports_config),
    ///   [`audio_ports_config_info`](Plugin::audio_ports_config_info),
    ///   [`audio_ports_activation`](Plugin::audio_ports_activation),
    ///   [`configurable_audio_ports`](Plugin::configurable_audio_ports)), when the plugin has the
    ///   extension.
    ///
    /// `latency` and `process` need an activated plugin, so their types already mean it has been
    /// used. The plugin is used once a call reaches it, not when the call succeeds, and stays used:
    /// one returned by `deactivate` or by a refused activation has been used. A call refused before
    /// it reaches the plugin (a frame count out of range, a missing extension) does not count.
    pub fn keep_until_destroyed(&mut self, value: Box<dyn Any + Send>) -> Result<(), Error> {
        const SET: &str = "keep a value until destroyed";
        if self.inner.host_state.is_used() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                SET,
                "the plugin has already been used",
            ));
        }
        if self.inner.kept.is_some() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                SET,
                "the plugin holds a value already",
            ));
        }
        self.inner.kept = Some(value);
        Ok(())
    }
}

impl Plugin<Active> {
    /// Ends the activation and returns the inactive plugin.
    ///
    /// This is CLAP's `deactivate` (`[main-thread & active]`). It takes the audio-thread role,
    /// waiting for a block another thread is processing (offline it is this thread's), stops
    /// processing if it is on, and deactivates. This activation's [`Processor`](crate::Processor)
    /// then returns [`ErrorKind::Gone`].
    ///
    /// # Errors
    ///
    /// Gives the plugin back with [`ErrorKind::Busy`] when this thread itself forgot
    /// (`mem::forget`) an [`AudioThread`](crate::AudioThread) of this plugin, because the wait
    /// could never end.
    ///
    /// `Failed<Active>` is `!Send`. It converts into [`Error`] (`?` does it), dropping the plugin;
    /// [`into_inner`](Failed::into_inner) keeps the plugin and [`into_parts`](Failed::into_parts)
    /// keeps both.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_clap::{Active, Inactive, Plugin};
    ///
    /// // `Busy` only after this thread forgot an `AudioThread` (`mem::forget`); one of `enter_on_main_thread` borrows
    /// // the plugin, so `deactivate` does not compile while it lives.
    /// fn stop(plugin: Plugin<Active>) -> Plugin<Inactive> {
    ///     match plugin.deactivate() {
    ///         Ok(inactive) => inactive,
    ///         Err(busy) => busy.into_inner().deactivate().ok().expect("the role is free now"),
    ///     }
    /// }
    ///
    /// # let _ = stop;
    /// ```
    pub fn deactivate(self) -> Result<Plugin<Inactive>, Failed<Active>> {
        let mut inner = self.into_inner();
        match inner.deactivate(true, None) {
            Ok(()) => Ok(Plugin::wrap(inner)),
            Err(error) => Err(Failed::new(
                Plugin::wrap(inner),
                error,
                "the plugin was not deactivated",
            )),
        }
    }
}
