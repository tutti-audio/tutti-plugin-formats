use std::marker::PhantomData;

use clap_sys::ext::latency::{CLAP_EXT_LATENCY, clap_plugin_latency};
use tutti_units::Latency;

use crate::ext::View;
use crate::plugin::{Active, PluginPtr};

/// How late a plugin's output is, so that the app can delay other tracks to keep them in time.
///
/// *Latency* is the delay a plugin adds, in frames (one sample per channel), as a look-ahead
/// limiter does. Ask for this with [`Plugin::latency`](crate::Plugin::latency) on an [`Active`]
/// plugin, which answers `None` when the plugin reports none. This is `clap_plugin_latency`.
///
/// # Examples
///
/// Reading the delay once the plugin is active:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// # let (mut plugin, mut processor) = plugin.activate::<f32>(
/// #     tutti_clap::tutti_units::SampleRate::new(48_000.0).ok_or("rate")?,
/// #     tutti_clap::tutti_units::Samples::new(1),
/// #     tutti_clap::tutti_buffers::MaxBlock::new(tutti_clap::tutti_units::Samples::new(256))
/// #         .ok_or("block")?,
/// #     tutti_clap::EventCapacity::new(16, 256),
/// # )?;
/// use tutti_clap::tutti_units::{Latency, Samples};
///
/// let latency = plugin.latency().ok_or("no latency reported")?.get();
/// assert_eq!(Some(latency), Latency::new(Samples::new(128)));
/// # Ok(())
/// # }
/// ```
///
/// `get` is `[main-thread & (being-activated | active)]`, so an inactive plugin has no such view:
///
/// ```compile_fail,E0599
/// # use tutti_clap::{Inactive, Plugin};
/// fn latency(plugin: &mut Plugin<Inactive>) {
///     let _ = plugin.latency();
/// }
/// ```
///
/// With the `unstable-drafts` feature, a plugin being activated in the background has the view too.
///
/// The latency of an active plugin, zero without the extension:
///
/// ```no_run
/// use tutti_clap::{Active, Plugin};
/// use tutti_clap::tutti_units::Latency;
///
/// fn reported(plugin: &mut Plugin<Active>) -> Latency {
///     plugin.latency().map_or(Latency::ZERO, |latency| latency.get())
/// }
/// ```
///
/// # Using it
///
/// A host delays the other signals to match (plugin delay compensation). The plugin may change its
/// latency only inside `activate`, so it is fixed while the plugin is active. `None` from the
/// accessor is a plugin without the extension: it adds no latency.
///
/// # What the host must do
///
/// A host that offers [`HostExtensions::LATENCY`](crate::HostExtensions::LATENCY) with
/// [`Host::with_extensions`](crate::Host::with_extensions) promises to re-read the latency after
/// [`Changed::LATENCY`](crate::Changed::LATENCY) shows in
/// [`Notices::changed`](crate::Notices::changed) (the plugin says it from `activate`). If the
/// plugin is active, the host also restarts it: the plugin asks with
/// [`Requests::RESTART`](crate::Requests::RESTART), after which the app deactivates the plugin and
/// activates it again, and reads the latency of the new activation.
///
/// # Specification
///
/// `latency.h`.
#[derive(Debug)]
pub struct PluginLatency<'a, C> {
    view: View<'a, clap_plugin_latency>,
    _context: PhantomData<C>,
}

impl<C> PluginLatency<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_LATENCY])?,
            _context: PhantomData,
        })
    }
}

impl PluginLatency<'_, Active> {
    /// The latency the plugin adds, in frames (`[main-thread & (being-activated | active)]`); zero
    /// when the plugin has no `get`.
    ///
    /// The plugin may change it only inside `activate`, so a value read now holds until the plugin
    /// is deactivated.
    #[must_use]
    pub fn get(&self) -> Latency {
        self.view.ext().get.map_or(Latency::ZERO, |get| {
            // SAFETY: the plugin's own function, on the main thread, with the plugin active.
            Latency::from(unsafe { get(self.view.plugin()) })
        })
    }
}

#[cfg(feature = "unstable-drafts")]
#[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
impl PluginLatency<'_, crate::plugin::Activating> {
    /// The latency the plugin adds, in frames (`[main-thread & (being-activated | active)]`):
    /// readable once the activation job has run; zero when the plugin has no `get`.
    #[must_use]
    pub fn get(&self) -> Latency {
        self.view.ext().get.map_or(Latency::ZERO, |get| {
            // SAFETY: the plugin's own function, on the main thread, with the activation done.
            Latency::from(unsafe { get(self.view.plugin()) })
        })
    }
}
