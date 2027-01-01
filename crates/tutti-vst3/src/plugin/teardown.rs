//! Ending a plugin: closing it, dropping it and terminating its objects.

use std::mem::ManuallyDrop;

use tutti_vst3_sys::Steinberg::Vst::{IConnectionPoint, IEditControllerTrait};
use tutti_vst3_sys::Steinberg::{IPluginBase, IPluginBaseTrait};

use crate::error::{Call, Error, ErrorKind, Failed};
use crate::module::drain_pending;

use super::states::{Main, State};
use super::{Inner, Plugin};

impl Inner {
    /// Ends the plugin objects: the handler cleared, the proxies disconnected, `terminate` on the
    /// component and on a separate controller, both released, the main-only payloads taken.
    pub(super) fn destroy(&mut self) {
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
        self.run.end_all(&self.host_state);
        // The context stays referenced by the plugin, which may still call it: it refuses from here, so a
        // registration made while the plugin objects are released leaves nothing behind.
        self._context.end();
        self.processor = None;
        self.component = None;
        if let Some(mut state) = self.state.take(self.main) {
            state.menus.end_all(&self.host_state, self.main);
        }
        self.host_state.panics.bin.clear();
        self.host_state.end();
    }

    /// Tears the plugin down. The value is the plugin's refusal of `setActive(false)`, which ended
    /// the activation all the same.
    pub(super) fn finish(mut self: Box<Self>, wait: bool) -> Result<Option<Error>, Box<Inner>> {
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

/// What [`Plugin::close`] returns.
#[derive(Debug)]
pub struct PluginClosed {
    /// The plugin's refusal of `setActive(false)`, if it was still active and refused.
    pub refused: Option<Error>,
}

impl<S: Main> Plugin<S> {
    /// Destroys the plugin without waiting: deactivates it if needed, then terminates and releases
    /// it.
    ///
    /// Use it rather than a drop when you want to know about a problem. A plugin that refuses
    /// `setActive(false)` is destroyed all the same, and [`PluginClosed::refused`] has its answer.
    ///
    /// # Errors
    ///
    /// A [`Failed`] with [`ErrorKind::Busy`] ("close the plugin") gives the plugin back while
    /// another thread has the [`AudioThread`], this one forgot it, or a host callback of the plugin
    /// is running (your app closed it from the `with_notify` function of its own callback). Retry
    /// later. `Failed` is `!Send`: `?` converts it to an [`Error`] (dropping the plugin), and
    /// [`into_inner`](Failed::into_inner) keeps the plugin to try again.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::{Plugin, State};
    ///
    /// fn shut<S: tutti_vst3::Main>(mut plugin: Plugin<S>) {
    ///     // While another thread has the audio-thread role, the plugin comes back.
    ///     while let Err(busy) = plugin.close() {
    ///         plugin = busy.into_inner();
    ///         std::thread::yield_now();
    ///     }
    /// }
    /// # let _ = shut::<tutti_vst3::Inactive>;
    /// ```
    ///
    /// [`AudioThread`]: super::audio::AudioThread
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
