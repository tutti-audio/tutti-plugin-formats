//! The draft extensions' views of a plugin (`unstable-drafts`).

use super::Plugin;
use super::states::Inactive;
use super::states::Main;
use crate::error::Error;
use crate::ext::params::Flush;

impl<S: Main> Plugin<S> {
    /// The plugin's extensible audio ports (`clap.extensible-audio-ports/1`), if it has them.
    pub fn extensible_audio_ports(
        &mut self,
    ) -> Option<crate::ext::extensible_audio_ports::PluginExtensibleAudioPorts<'_, S>> {
        crate::ext::extensible_audio_ports::PluginExtensibleAudioPorts::new(
            self.inner.plugin,
            &self.inner.host_state,
        )
    }

    /// The plugin's octave number hook (`clap.octave-number/1`), if it has it.
    pub fn octave_number(
        &mut self,
    ) -> Option<crate::ext::octave_number::PluginOctaveNumber<'_, S>> {
        crate::ext::octave_number::PluginOctaveNumber::new(self.inner.plugin)
    }

    /// The plugin's parameter origins (`clap.params-origin/1`), if it has them.
    pub fn params_origin(
        &mut self,
    ) -> Option<crate::ext::params_origin::PluginParamsOrigin<'_, S>> {
        crate::ext::params_origin::PluginParamsOrigin::new(self.inner.plugin)
    }

    /// The plugin's project location hook (`clap.project-location/2`), if it has it.
    pub fn project_location(
        &mut self,
    ) -> Option<crate::ext::project_location::PluginProjectLocation<'_, S>> {
        crate::ext::project_location::PluginProjectLocation::new(self.inner.plugin)
    }

    /// The plugin's resource directory (`clap.resource-directory/1`), if it has one.
    pub fn resource_directory(
        &mut self,
    ) -> Option<crate::ext::resource_directory::PluginResourceDirectory<'_, S>> {
        crate::ext::resource_directory::PluginResourceDirectory::new(self.inner.plugin)
    }

    /// The plugin's webview (`clap.webview/3`), if it has one.
    pub fn webview(&mut self) -> Option<crate::ext::webview::PluginWebview<'_, S>> {
        crate::ext::webview::PluginWebview::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's triggers (`clap.triggers/1`), if it has them.
    pub fn triggers(&mut self) -> Option<crate::ext::triggers::PluginTriggers<'_, S>> {
        crate::ext::triggers::PluginTriggers::new(self.inner.plugin, &self.inner.host_state)
    }

    /// The plugin's tuning hook (`clap.tuning/2`), if it has it.
    pub fn tuning(&mut self) -> Option<crate::ext::tuning::PluginTuning<'_, S>> {
        crate::ext::tuning::PluginTuning::new(self.inner.plugin)
    }

    /// The plugin's mini curve display (`clap.mini-curve-display/3`), if it has one.
    pub fn mini_curve_display(
        &mut self,
    ) -> Option<crate::ext::mini_curve_display::PluginMiniCurveDisplay<'_, S>> {
        crate::ext::mini_curve_display::PluginMiniCurveDisplay::new(
            self.inner.plugin,
            &mut self.inner.mini_curve_observed,
        )
    }

    /// The plugin's undo deltas (`clap.undo_delta/4`), if it has them.
    pub fn undo_delta(&mut self) -> Option<crate::ext::undo::PluginUndoDelta<'_, S>> {
        crate::ext::undo::PluginUndoDelta::new(self.inner.plugin)
    }

    /// The plugin's undo context (`clap.undo_context/4`), if it has it.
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
    pub fn set_curve_hints(
        &mut self,
        kind: crate::ext::mini_curve_display::CurveKind,
        hints: Option<crate::ext::mini_curve_display::CurveHints>,
    ) -> Result<(), Error> {
        if let Some(h) = &hints
            && !crate::ext::mini_curve_display::hints_valid(kind, h)
        {
            return Err(Error::new(
                crate::error::ErrorKind::InvalidInput,
                "set the curve hints",
                "a hint is not finite, or a minimum is above its maximum",
            ));
        }
        self.inner.host.block().main.borrow_mut().curve_hints[u32::from(kind) as usize] = hints;
        Ok(())
    }
}

impl Plugin<Inactive> {
    /// The plugin's flush events (`clap.flush-events/1`), if it has them: `flush` is `[main-thread &
    /// !active]` here.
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
