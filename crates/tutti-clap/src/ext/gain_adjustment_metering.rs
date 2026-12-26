use std::marker::PhantomData;

use clap_sys::ext::draft::gain_adjustment_metering::{
    CLAP_EXT_GAIN_ADJUSTMENT_METERING, clap_plugin_gain_adjustment_metering,
};
use tutti_units::Db;

use crate::ext::View;
use crate::host_state::HostState;
use crate::plugin::{Audio, PluginPtr};

/// How much a compressor or limiter is turning the sound down, for a meter next to the plugin.
///
/// Ask for this with `AudioThread::gain_adjustment_metering`, which answers `None` when the plugin
/// reports no gain. It exists in the [`Audio`] context only. This is
/// `clap_plugin_gain_adjustment_metering`, a draft.
///
/// # Examples
///
/// Reading the meter after a block:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_clap_test_plugin::library_path();
/// # // The test plugin offers its draft extensions only when told to.
/// # // SAFETY: the library is the test plugin, and its export of this name takes a `u32`.
/// # let test = unsafe { libloading::Library::new(&path) }?;
/// # let offer = unsafe { test.get::<extern "C" fn(u32)>(b"tutti_test_set_draft_exts\0") }?;
/// # offer(0x7FFF);
/// # let entry = Entry::open(&path)?;
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// # let (mut plugin, mut processor) = plugin.activate::<f32>(
/// #     tutti_clap::tutti_units::SampleRate::new(48_000.0).ok_or("rate")?,
/// #     tutti_clap::tutti_units::Samples::new(1),
/// #     tutti_clap::tutti_buffers::MaxBlock::new(tutti_clap::tutti_units::Samples::new(256))
/// #         .ok_or("block")?,
/// #     tutti_clap::EventCapacity::new(16, 256),
/// # )?;
/// use tutti_clap::tutti_units::Db;
///
/// let (mut audio, _main) = plugin.enter_on_main_thread(&mut processor)?;
/// let mut meter = audio.gain_adjustment_metering().ok_or("no meter")?;
/// assert_eq!(meter.get(), Some(Db::new(-3.5)));
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// The host polls one number, in dB, as often as it paints. Call [`get`](Self::get) after a block
/// was processed and hand the number to the thread that paints through a lock-free latest-value
/// cell (an atomic `f64`, say): the audio thread never waits. Zero is no adjustment, negative a
/// reduction, positive an expansion. The extension is the plugin's only: there is no host flag,
/// notice or duty.
///
/// # Specification
///
/// `gain-adjustment-metering.h` (draft, `clap.gain-adjustment-metering/0`).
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
    /// The gain adjustment of the last sample of the last processed block (`[audio-thread]`): zero
    /// is none (or the plugin is not processing), negative is a reduction, positive an expansion.
    /// `None` when the plugin has no `get` or answers NaN or an infinity.
    ///
    /// # Examples
    ///
    /// See [`PluginGainAdjustmentMetering`] for an example.
    #[must_use]
    pub fn get(&mut self) -> Option<Db> {
        let _call = self.host_state.threads.audio_call();
        let get = self.view.ext().get?;
        // SAFETY: the plugin's own function, with the audio-thread role held.
        Db::finite(unsafe { get(self.view.plugin()) })
    }
}
