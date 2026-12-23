use std::marker::PhantomData;

use clap_sys::ext::draft::gain_adjustment_metering::{
    CLAP_EXT_GAIN_ADJUSTMENT_METERING, clap_plugin_gain_adjustment_metering,
};
use tutti_units::Db;

use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Audio, PluginPtr};

/// The plugin's gain-adjustment meter (`clap_plugin_gain_adjustment_metering`); it exists in the [`Audio`]
/// context only.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::AudioThread;
/// # use tutti_units::Db;
/// fn reduction(audio: &mut AudioThread<'_>) -> Option<Db> {
///     audio.gain_adjustment_metering()?.get()
/// }
/// # let _ = reduction;
/// ```
#[derive(Debug)]
pub struct PluginGainAdjustmentMetering<'a, C> {
    view: View<'a, clap_plugin_gain_adjustment_metering>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<'a, C> PluginGainAdjustmentMetering<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_GAIN_ADJUSTMENT_METERING])?,
            host_state,
            _context: PhantomData,
        })
    }
}

impl PluginGainAdjustmentMetering<'_, Audio> {
    /// The gain adjustment of the last sample of the last processed block (`[audio-thread]`): zero is none (or
    /// the plugin is not processing), negative is a reduction, positive an expansion. `None` when the plugin
    /// has no `get` or answers NaN or an infinity.
    #[must_use]
    pub fn get(&mut self) -> Option<Db> {
        let _call = self.host_state.threads.audio_call();
        let get = self.view.ext().get?;
        // SAFETY: the plugin's own function, with the audio-thread role held.
        Db::finite(unsafe { get(self.view.plugin()) })
    }
}
