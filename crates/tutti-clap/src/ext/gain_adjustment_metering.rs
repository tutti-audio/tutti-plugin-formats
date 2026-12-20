//! `gain-adjustment-metering.h` (draft, `clap.gain-adjustment-metering/0`): the gain a plugin is applying.
//!
//! A compressor, limiter or gate reports how much it is turning the signal down (or up) so a host can draw
//! a gain-reduction meter next to the strip. The host polls one number, in dB, as often as it paints. This
//! is a draft: it may change in any CLAP release.
//!
//! # Using it
//!
//! 1. Take the view from the audio thread of an activation with
//!    [`AudioThread::gain_adjustment_metering`](crate::plugin::AudioThread::gain_adjustment_metering):
//!    `None` when the plugin has no such extension. The view exists in the [`Audio`] context only, so
//!    `get` is `[audio-thread]` by construction.
//! 2. Call [`get`](PluginGainAdjustmentMetering::get) after a block was processed and hand the number to
//!    the thread that paints through a lock-free latest-value cell (an atomic `f64`, say): the audio thread
//!    never waits.
//!
//! The host has no duty: the extension is the plugin's only, and there is no host flag or notice for it.
//!
//! The number is the plugin's raw answer. Zero is no adjustment (or a plugin that is not processing),
//! negative is a reduction, positive an expansion. A plugin may answer a NaN or an infinity; the caller
//! decides what to paint then.

use std::marker::PhantomData;

use clap_sys::ext::draft::gain_adjustment_metering::{
    CLAP_EXT_GAIN_ADJUSTMENT_METERING, clap_plugin_gain_adjustment_metering,
};

use crate::ext::View;
use crate::plugin::{Audio, PluginPtr};

/// The plugin's gain-adjustment meter (`clap_plugin_gain_adjustment_metering`); it exists in the [`Audio`]
/// context only.
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::plugin::AudioThread;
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
    _context: PhantomData<C>,
}

impl<C> PluginGainAdjustmentMetering<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_GAIN_ADJUSTMENT_METERING])?,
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
        let _scope = tutti_rt_scope::RealtimeScope::enter();
        self.view.ext().get.map_or(0.0, |get| {
            // SAFETY: the plugin's own function, with the audio-thread role held.
            unsafe { get(self.view.plugin()) }
        })
    }
}
