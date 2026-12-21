use std::marker::PhantomData;

use clap_sys::ext::latency::{CLAP_EXT_LATENCY, clap_plugin_latency};
use tutti_units::Latency;

use crate::ext::View;
use crate::plugin::{Active, PluginPtr};

/// The plugin's latency hook (`clap_plugin_latency`): [`get`](Self::get) on the view of an [`Active`] plugin.
/// The view of any other context has no method.
///
/// `get` is `[main-thread & (being-activated | active)]`: it exists on the view of an [`Active`] plugin, so
/// an inactive plugin has none.
///
/// ```compile_fail,E0599
/// # use tutti_clap::{Inactive, Plugin};
/// fn latency(plugin: &mut Plugin<Inactive>) {
///     let _ = plugin.latency();
/// }
/// ```
///
/// ```no_run
/// # use tutti_clap::{Active, Plugin};
/// # use tutti_units::Latency;
/// fn latency(plugin: &mut Plugin<Active>) -> Option<Latency> {
///     plugin.latency().map(|latency| latency.get())
/// }
/// # let _ = latency;
/// ```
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
    /// The latency the plugin adds, in frames (`[main-thread & (being-activated | active)]`); zero when the
    /// plugin has no `get`.
    ///
    /// The plugin may change it only inside `activate`, so a value read now holds until the plugin is
    /// deactivated.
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
    /// The latency the plugin adds, in frames (`[main-thread & (being-activated | active)]`): readable once
    /// the activation job has run; zero when the plugin has no `get`.
    #[must_use]
    pub fn get(&self) -> Latency {
        self.view.ext().get.map_or(Latency::ZERO, |get| {
            // SAFETY: the plugin's own function, on the main thread, with the activation done.
            Latency::from(unsafe { get(self.view.plugin()) })
        })
    }
}
