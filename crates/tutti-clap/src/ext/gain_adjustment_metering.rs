use std::marker::PhantomData;

use clap_sys::ext::draft::gain_adjustment_metering::{
    CLAP_EXT_GAIN_ADJUSTMENT_METERING, clap_plugin_gain_adjustment_metering,
};

use crate::ext::View;
use crate::plugin::{Audio, PluginPtr};
use crate::shared::Shared;

/// The plugin's gain-adjustment meter (`clap_plugin_gain_adjustment_metering`); it exists in the [`Audio`]
/// context only.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::AudioThread;
/// # use tutti_units::Db;
/// fn reduction(audio: &mut AudioThread<'_>) -> Option<Db> {
///     let db = audio.gain_adjustment_metering()?.get();
///     db.is_finite().then(|| Db::new(db))
/// }
/// # let _ = reduction;
/// ```
#[derive(Debug)]
pub struct PluginGainAdjustmentMetering<'a, C> {
    view: View<'a, clap_plugin_gain_adjustment_metering>,
    shared: &'a Shared,
    _context: PhantomData<C>,
}

impl<'a, C> PluginGainAdjustmentMetering<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_GAIN_ADJUSTMENT_METERING])?,
            shared,
            _context: PhantomData,
        })
    }
}

impl PluginGainAdjustmentMetering<'_, Audio> {
    /// The gain adjustment of the last sample of the last processed block, in dB (`[audio-thread]`): zero is
    /// none (or the plugin is not processing), negative is a reduction, positive an expansion. The raw
    /// answer, so a plugin's NaN is the caller's to see ([`Db::new`](tutti_units::Db::new) takes any
    /// float). `0.0` when the plugin has no `get`.
    #[must_use]
    pub fn get(&mut self) -> f64 {
        let _scope = self.shared.realtime_scope();
        self.view.ext().get.map_or(0.0, |get| {
            // SAFETY: the plugin's own function, with the audio-thread role held.
            unsafe { get(self.view.plugin()) }
        })
    }
}
