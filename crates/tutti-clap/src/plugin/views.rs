//! The extension views and the other main-thread calls of a plugin.

use super::states::{Active, Inactive, Main};
use super::{Plugin, PluginPtr};
use crate::error::Error;
use crate::ext::ambisonic::PluginAmbisonic;
use crate::ext::audio_ports::PluginAudioPorts;
use crate::ext::audio_ports_activation::{PluginAudioPortsActivation, Record};
use crate::ext::audio_ports_config::{PluginAudioPortsConfig, PluginAudioPortsConfigInfo};
use crate::ext::configurable_audio_ports::PluginConfigurableAudioPorts;
use crate::ext::context_menu::PluginContextMenu;
use crate::ext::gui::PluginGui;
use crate::ext::latency::PluginLatency;
use crate::ext::note_name::PluginNoteName;
use crate::ext::note_ports::PluginNotePorts;
use crate::ext::param_indication::PluginParamIndication;
use crate::ext::params::{Flush, PluginParams};
#[cfg(unix)]
use crate::ext::posix_fd_support::{Fds, PluginPosixFdSupport, PosixFdFlags};
use crate::ext::preset_load::PluginPresetLoad;
use crate::ext::remote_controls::PluginRemoteControls;
use crate::ext::render::PluginRender;
use crate::ext::state::PluginState;
use crate::ext::state_context::PluginStateContext;
use crate::ext::surround::PluginSurround;
use crate::ext::tail::PluginTail;
use crate::ext::timer_support::{PluginTimerSupport, Timers};
use crate::ext::track_info::{PluginTrackInfo, TrackInfo};
use crate::ext::voice_info::PluginVoiceInfo;
use crate::id::Id;
use std::cell::Ref;
use std::ffi::{CStr, c_void};
use std::fmt;
use std::marker::PhantomData;
#[cfg(unix)]
use std::os::fd::RawFd;
use std::ptr::NonNull;
use web_time::Instant;

impl<S: Main> Plugin<S> {
    /// Stores the track the plugin is on and tells the plugin (`track_info.changed`): CLAP's two halves of
    /// one update. The plugin reads the new info from the host, which answers with the stored copy; `None`
    /// answers false. A plugin without the extension is not called.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput), and nothing stored, when the name holds a NUL or is 256 bytes or more, the
    /// the port type holds a NUL, or the port type is not one this plugin
    /// has seen and it has seen `MAX_PORT_TYPES` (64) distinct ones already: each is kept until the plugin is
    /// destroyed, as the header gives the plugin's pointer no lifetime.
    pub fn update_track_info(&mut self, info: Option<TrackInfo>) -> Result<(), Error> {
        let stored = info.as_ref().map(TrackInfo::to_c).transpose()?;
        // The header gives a plugin's copy of `audio_port_type` no lifetime: the strings stay alive until the
        // plugin is destroyed, and an equal string is kept once.
        self.inner
            .host
            .block()
            .main
            .borrow_mut()
            .store_track_info(stored)?;
        if let Some(track) = PluginTrackInfo::<S>::new(self.inner.plugin) {
            track.changed();
        }
        Ok(())
    }

    /// The plugin's `audio-ports` (`clap.audio-ports`), if it has them. Read the scan before
    /// [`activate`](Plugin::activate); the view has its methods on an active plugin too, where the plugin may
    /// rescan names.
    pub fn audio_ports(&mut self) -> Option<PluginAudioPorts<'_, S>> {
        let view = PluginAudioPorts::new(self.inner.plugin);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's port configurations (`clap.audio-ports-config`), if it has them. Listing and selecting
    /// belong to an inactive plugin: the view of an active one has no methods.
    pub fn audio_ports_config(&mut self) -> Option<PluginAudioPortsConfig<'_, S>> {
        let view = PluginAudioPortsConfig::new(self.inner.plugin, &self.inner.host_state);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's port configuration details (`clap.audio-ports-config-info/1`, or its compat id), if it
    /// has them.
    pub fn audio_ports_config_info(&mut self) -> Option<PluginAudioPortsConfigInfo<'_, S>> {
        let view = PluginAudioPortsConfigInfo::new(self.inner.plugin);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's port activation (`clap.audio-ports-activation/2`, or its compat id), if it has it. On
    /// an active plugin the view only reports `can_activate_while_processing`; `set_active` belongs to the
    /// inactive plugin and the audio thread ([`AudioThread::audio_ports_activation`](crate::AudioThread::audio_ports_activation)).
    pub fn audio_ports_activation(&mut self) -> Option<PluginAudioPortsActivation<'_, S>> {
        let view = PluginAudioPortsActivation::new(
            self.inner.plugin,
            false,
            Record::Instance(&self.inner.host_state),
        );
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's configurable ports (`clap.configurable-audio-ports/1`, or its compat id), if it has
    /// them. Its calls are `[main-thread & !active]`: the view of an active plugin has no methods.
    pub fn configurable_audio_ports(&mut self) -> Option<PluginConfigurableAudioPorts<'_, S>> {
        let view = PluginConfigurableAudioPorts::new(self.inner.plugin);
        self.mark_used_if(view.is_some());
        view
    }

    /// The plugin's note ports (`clap.note-ports`), if it has them.
    pub fn note_ports(&mut self) -> Option<PluginNotePorts<'_, S>> {
        PluginNotePorts::new(self.inner.plugin)
    }

    /// The plugin's surround channel maps (`clap.surround/4`, or its compat id), if it has them.
    pub fn surround(&mut self) -> Option<PluginSurround<'_, S>> {
        PluginSurround::new(self.inner.plugin)
    }

    /// The plugin's ambisonic format (`clap.ambisonic/3`, or its compat id), if it has it.
    pub fn ambisonic(&mut self) -> Option<PluginAmbisonic<'_, S>> {
        PluginAmbisonic::new(self.inner.plugin)
    }

    /// The plugin's track-info hook (`clap.track-info/1`, or its compat id), if it has it.
    pub fn track_info(&mut self) -> Option<PluginTrackInfo<'_, S>> {
        PluginTrackInfo::new(self.inner.plugin)
    }

    /// The plugin's state (`clap.state`), if it has it.
    pub fn state(&mut self) -> Option<PluginState<'_, S>> {
        PluginState::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's contextual state (`clap.state-context/2`), if it has it.
    pub fn state_context(&mut self) -> Option<PluginStateContext<'_, S>> {
        PluginStateContext::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's tail (`clap.tail`), if it has it: `None` is a plugin that says nothing about one.
    pub fn tail(&mut self) -> Option<PluginTail<'_, S>> {
        PluginTail::new(
            self.inner.plugin,
            self.inner.extensions.tail,
            &self.inner.host_state,
        )
    }

    /// The plugin's render hook (`clap.render`), if it has it.
    pub fn render(&mut self) -> Option<PluginRender<'_, S>> {
        PluginRender::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's note names (`clap.note-name`), if it has them.
    pub fn note_name(&mut self) -> Option<PluginNoteName<'_, S>> {
        PluginNoteName::new(self.inner.plugin)
    }

    /// The plugin's remote controls (`clap.remote-controls/2`, or its compat id), if it has them.
    pub fn remote_controls(&mut self) -> Option<PluginRemoteControls<'_, S>> {
        PluginRemoteControls::new(self.inner.plugin)
    }

    /// The plugin's preset loading (`clap.preset-load/2`, or its compat id), if it has it.
    pub fn preset_load(&mut self) -> Option<PluginPresetLoad<'_, S>> {
        PluginPresetLoad::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's gui (`clap.gui`), if it has one.
    pub fn gui(&mut self) -> Option<PluginGui<'_, S>> {
        let inner = &mut *self.inner;
        PluginGui::new(inner.plugin, &inner.host_state, &mut inner.gui)
    }

    /// The plugin's context menu (`clap.context-menu/1`, or its compat id), if it has one.
    pub fn context_menu(&mut self) -> Option<PluginContextMenu<'_, S>> {
        PluginContextMenu::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's timer hook (`clap.timer-support`), if it has it.
    pub fn timer_support(&mut self) -> Option<PluginTimerSupport<'_, S>> {
        PluginTimerSupport::new(self.inner.plugin)
    }

    /// The plugin's descriptor hook (`clap.posix-fd-support`), if it has it.
    #[cfg(unix)]
    pub fn posix_fd_support(&mut self) -> Option<PluginPosixFdSupport<'_, S>> {
        PluginPosixFdSupport::new(self.inner.plugin)
    }

    /// The timers the plugin registered, in registration order. The app calls [`poll_timers`](Self::poll_timers) at
    /// their [`deadline`](Timers::deadline), and reads it again after each call and after
    /// [`Changed::TIMERS`](crate::Changed::TIMERS).
    ///
    /// The guard holds the table: while it is alive the plugin's `register_timer` and `unregister_timer`
    /// (and every other main-thread host call that needs that state: [`Timers`] lists them) are refused and
    /// counted in [`Counts::busy_calls`](crate::Counts::busy_calls), and a call into the plugin cannot
    /// overlap it:
    ///
    /// ```compile_fail,E0502
    /// # use tutti_clap::{Inactive, Plugin};
    /// fn overlap(plugin: &mut Plugin<Inactive>) {
    ///     let timers = plugin.timers();
    ///     plugin.on_main_thread();
    ///     let _ = timers;
    /// }
    /// ```
    #[must_use]
    pub fn timers(&self) -> Timers<'_> {
        Timers(Ref::map(self.inner.host.block().main.borrow(), |state| {
            state.timers.as_slice()
        }))
    }

    /// Calls the plugin's `on_timer` for every timer due at `now` (`[main-thread]`), and answers how many were due.
    /// A timer is called once, and is next due at `now` plus its period. One that a call of this pass unregistered is
    /// not called.
    pub fn poll_timers(&mut self, now: Instant) -> usize {
        let due: Vec<Id> = self
            .inner
            .host
            .block()
            .main
            .borrow_mut()
            .timers
            .iter_mut()
            .filter(|t| t.next_due <= now)
            .map(|t| {
                if let Some(next) = now.checked_add(t.period) {
                    t.next_due = next;
                }
                t.id
            })
            .collect();
        let mut called = 0;
        for id in due {
            if self.timers().iter().any(|t| t.id == id) {
                if let Some(mut hook) = self.timer_support() {
                    hook.on_timer(id);
                }
                called += 1;
            }
        }
        called
    }

    /// Calls the plugin's `on_fd` for `fd`, which has the events `flags` (`[main-thread]`), and answers whether `fd` is
    /// registered. The plugin is not called for a descriptor it does not have now, so an app may go through a list of
    /// ready ones it read before the last call.
    #[cfg(unix)]
    pub fn fd_ready(&mut self, fd: RawFd, flags: PosixFdFlags) -> bool {
        let registered = self.fds().iter().any(|&(known, _)| known == fd);
        if registered && let Some(mut hook) = self.posix_fd_support() {
            hook.on_fd(fd, flags);
        }
        registered
    }

    /// The descriptors the plugin registered and the events it wants, in registration order; the app watches
    /// them and calls [`fd_ready`](Self::fd_ready) when one is ready. Read it again
    /// after [`Changed::FDS`](crate::Changed::FDS). The guard holds the table as [`Timers`] does.
    #[cfg(unix)]
    #[must_use]
    pub fn fds(&self) -> Fds<'_> {
        Fds(Ref::map(self.inner.host.block().main.borrow(), |state| {
            state.fds.as_slice()
        }))
    }

    /// The plugin's extensible audio ports (`clap.extensible-audio-ports/1`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn extensible_audio_ports(
        &mut self,
    ) -> Option<crate::ext::extensible_audio_ports::PluginExtensibleAudioPorts<'_, S>> {
        crate::ext::extensible_audio_ports::PluginExtensibleAudioPorts::new(
            self.inner.plugin,
            &self.inner.host_state,
        )
    }

    /// The plugin's octave number hook (`clap.octave-number/1`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn octave_number(
        &mut self,
    ) -> Option<crate::ext::octave_number::PluginOctaveNumber<'_, S>> {
        crate::ext::octave_number::PluginOctaveNumber::new(self.inner.plugin)
    }

    /// The plugin's parameter origins (`clap.params-origin/1`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn params_origin(
        &mut self,
    ) -> Option<crate::ext::params_origin::PluginParamsOrigin<'_, S>> {
        crate::ext::params_origin::PluginParamsOrigin::new(self.inner.plugin)
    }

    /// The plugin's project location hook (`clap.project-location/2`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn project_location(
        &mut self,
    ) -> Option<crate::ext::project_location::PluginProjectLocation<'_, S>> {
        crate::ext::project_location::PluginProjectLocation::new(self.inner.plugin)
    }

    /// The plugin's resource directory (`clap.resource-directory/1`), if it has one.
    #[cfg(feature = "unstable-drafts")]
    pub fn resource_directory(
        &mut self,
    ) -> Option<crate::ext::resource_directory::PluginResourceDirectory<'_, S>> {
        crate::ext::resource_directory::PluginResourceDirectory::new(self.inner.plugin)
    }

    /// The plugin's webview (`clap.webview/3`), if it has one.
    #[cfg(feature = "unstable-drafts")]
    pub fn webview(&mut self) -> Option<crate::ext::webview::PluginWebview<'_, S>> {
        crate::ext::webview::PluginWebview::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's triggers (`clap.triggers/1`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn triggers(&mut self) -> Option<crate::ext::triggers::PluginTriggers<'_, S>> {
        crate::ext::triggers::PluginTriggers::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's tuning hook (`clap.tuning/2`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn tuning(&mut self) -> Option<crate::ext::tuning::PluginTuning<'_, S>> {
        crate::ext::tuning::PluginTuning::new(self.inner.plugin)
    }

    /// The plugin's mini curve display (`clap.mini-curve-display/3`), if it has one.
    #[cfg(feature = "unstable-drafts")]
    pub fn mini_curve_display(
        &mut self,
    ) -> Option<crate::ext::mini_curve_display::PluginMiniCurveDisplay<'_, S>> {
        crate::ext::mini_curve_display::PluginMiniCurveDisplay::new(
            self.inner.plugin,
            &self.inner.host_state,
        )
    }

    /// The plugin's undo deltas (`clap.undo_delta/4`), if it has them.
    #[cfg(feature = "unstable-drafts")]
    pub fn undo_delta(&mut self) -> Option<crate::ext::undo::PluginUndoDelta<'_, S>> {
        crate::ext::undo::PluginUndoDelta::new(self.inner.plugin)
    }

    /// The plugin's undo context (`clap.undo_context/4`), if it has it.
    #[cfg(feature = "unstable-drafts")]
    pub fn undo_context(&mut self) -> Option<crate::ext::undo::PluginUndoContext<'_, S>> {
        crate::ext::undo::PluginUndoContext::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The hints for the plugin's mini curves of `kind`, which the plugin reads with the host's `get_hints`
    /// (`[main-thread]`); `None` clears them and `get_hints` then answers false.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`](crate::ErrorKind::InvalidInput) when a value is not finite, a minimum is above its maximum, or a kind's
    /// rule fails (a response curve's x minimum must be above 0; a time curve's x minimum must be 0 and its
    /// x maximum above 0); see [`CurveHints`](crate::CurveHints).
    #[cfg(feature = "unstable-drafts")]
    pub fn set_curve_hints(
        &mut self,
        kind: crate::ext::mini_curve_display::CurveKind,
        hints: Option<crate::ext::mini_curve_display::CurveHints>,
    ) -> Result<(), Error> {
        if let Some(h) = &hints
            && !crate::ext::mini_curve_display::hints_valid(kind, h)
        {
            return Err(Error::new(
                crate::ErrorKind::InvalidInput,
                "set the curve hints",
                "a hint is not finite, or a minimum is above its maximum",
            ));
        }
        self.inner.host.block().main.borrow_mut().curve_hints[u32::from(kind) as usize] = hints;
        Ok(())
    }

    /// The plugin's parameter indications (`clap.param-indication/4`, or its compat id), if it has them.
    pub fn param_indication(&mut self) -> Option<PluginParamIndication<'_, S>> {
        PluginParamIndication::new(self.inner.plugin)
    }

    /// What `get_extension` gives for `id`, for an extension this crate does not know: the pointer to the
    /// plugin's vtable of it, `None` when the plugin has none.
    ///
    /// The function is safe; **using the pointer is the caller's `unsafe`**, under these terms:
    ///
    /// - cast it to the extension's C vtable type (the one the id names), and call its functions with this
    ///   plugin's `clap_plugin` pointer, on the thread the extension's header names;
    /// - the [`RawInterface`] borrows the plugin, so the pointer is valid while it lives; the plugin keeps
    ///   the vtable until it is destroyed, but do not use a copy of the pointer after the [`Plugin`] drops or
    ///   is deactivated where the header forbids;
    /// - the binding does not serialize such a call with its own: do not call it while an
    ///   [`AudioThread`](crate::AudioThread) of this plugin is running on another thread unless the header makes it
    ///   `[thread-safe]`.
    ///
    /// `get_extension` is `[thread-safe]`, but it runs plugin code, so it takes `&mut self`.
    pub fn raw_extension(&mut self, id: &CStr) -> Option<RawInterface<'_>> {
        raw_extension(self.inner.plugin, id)
    }

    /// The plugin's `clap_plugin` pointer: the object every extension's functions take as their first
    /// argument. The [`RawInterface`] borrows the plugin, so the pointer is valid while the borrow lives.
    ///
    /// # Safety
    ///
    /// The caller takes on the binding's own invariants for every use of the pointer:
    ///
    /// - cast it to `clap_plugin` and call only what the header allows in the plugin's current state and on
    ///   the thread each function names; never `init`, `destroy`, `activate`, `deactivate`,
    ///   `start_processing`, `stop_processing`, `reset` or `process`, which the binding's states and roles
    ///   own: a call that changes the activation behind the binding's back breaks the rules it enforces;
    /// - never call it while an [`AudioThread`](crate::AudioThread) of this plugin runs on another thread unless the header
    ///   makes the function `[thread-safe]`, as the binding does not serialize such a call with its own;
    /// - never keep the pointer past the borrow.
    ///
    /// Calls through it do not count as a use for [`keep_until_destroyed`](Plugin::keep_until_destroyed), which
    /// only the binding's own entry points close.
    pub unsafe fn raw_plugin(&self) -> RawInterface<'_> {
        RawInterface::new(self.inner.plugin.0.cast())
    }
}

impl Plugin<Inactive> {
    /// The plugin's parameters (`clap.params`), if it has them; `flush` is `[main-thread]` here.
    pub fn params(&mut self) -> Option<PluginParams<'_, Inactive>> {
        let inner = &mut *self.inner;
        PluginParams::new(
            inner.plugin,
            inner.extensions.params,
            &inner.host_state,
            Flush::Inactive(&mut inner.flusher),
        )
    }

    /// The plugin's flush events (`clap.flush-events/1`), if it has them: `flush` is `[main-thread &
    /// !active]` here.
    #[cfg(feature = "unstable-drafts")]
    pub fn flush_events(
        &mut self,
    ) -> Option<crate::ext::flush_events::PluginFlushEvents<'_, Inactive>> {
        let inner = &mut *self.inner;
        crate::ext::flush_events::PluginFlushEvents::new(
            inner.plugin,
            &inner.host_state,
            Flush::Inactive(&mut inner.flusher),
        )
    }
}

impl Plugin<Active> {
    /// The plugin's parameters (`clap.params`), if it has them; `flush` is the audio thread's while the
    /// plugin is active ([`AudioThread::params`](crate::AudioThread::params)).
    pub fn params(&mut self) -> Option<PluginParams<'_, Active>> {
        PluginParams::new(
            self.inner.plugin,
            self.inner.extensions.params,
            &self.inner.host_state,
            Flush::None,
        )
    }

    /// The plugin's latency (`clap.latency`), if it has it: `[main-thread & (being-activated | active)]`.
    pub fn latency(&mut self) -> Option<PluginLatency<'_, Active>> {
        PluginLatency::new(self.inner.plugin)
    }

    /// The plugin's voice info (`clap.voice-info`), if it has it: `[main-thread & active]`.
    pub fn voice_info(&mut self) -> Option<PluginVoiceInfo<'_, Active>> {
        PluginVoiceInfo::new(self.inner.plugin)
    }
}

pub(super) fn raw_extension<'a>(plugin: PluginPtr, id: &CStr) -> Option<RawInterface<'a>> {
    let get = plugin.get().get_extension?;
    // SAFETY: the plugin's own function with its pointer and a NUL-terminated id.
    NonNull::new(unsafe { get(plugin.0.as_ptr(), id.as_ptr()) }.cast_mut()).map(RawInterface::new)
}

/// A pointer to a vtable the plugin, the library or a provider gave out (`get_extension`, `get_factory`),
/// which the binding does not know: opaque, with no safe method on it. It borrows what it came from, so it
/// does not outlive it. `!Send`.
///
/// Using the pointer is the caller's `unsafe`: cast it to the C type the id names and call it under the
/// header's thread rules.
pub struct RawInterface<'a> {
    ptr: NonNull<c_void>,
    _owner: PhantomData<&'a mut *const ()>,
}

impl RawInterface<'_> {
    pub(crate) fn new(ptr: NonNull<c_void>) -> Self {
        Self {
            ptr,
            _owner: PhantomData,
        }
    }

    pub(crate) fn non_null(&self) -> NonNull<c_void> {
        self.ptr
    }

    /// The pointer. It is valid while the value it was asked of lives (this borrow's owner).
    #[must_use]
    pub fn as_ptr(&self) -> *mut c_void {
        self.ptr.as_ptr()
    }
}

impl fmt::Debug for RawInterface<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RawInterface")
            .field("interface", &self.ptr)
            .finish_non_exhaustive()
    }
}
