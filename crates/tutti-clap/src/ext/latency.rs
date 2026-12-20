//! `latency.h`: the latency a plugin adds.
//!
//! A plugin that looks ahead or filters with delay reports how many frames its output lags its input, so the
//! host can delay the other signals to match (plugin delay compensation). The latency is fixed while the
//! plugin is active: the plugin may change it only inside `activate`.
//!
//! # Using it
//!
//! 1. [`Plugin::latency`](crate::plugin::Plugin::latency) exists on an [`Active`] plugin only
//!    (`[main-thread & (being-activated | active)]`); an inactive plugin has no accessor, so the call does
//!    not compile. `None` is a plugin without the extension: it adds no latency.
//! 2. [`PluginLatency::get`] reads the frames as a [`Latency`], zero when the plugin has no `get`. With the
//!    `unstable-drafts` feature the view of a plugin whose background activation has succeeded has it too.
//!
//! # What the host must do
//!
//! A host that offers [`HostExtensions::LATENCY`](crate::host::HostExtensions::LATENCY) with
//! [`Host::with_extensions`](crate::host::Host::with_extensions) promises to re-read the latency after
//! [`Changed::LATENCY`](crate::host::Changed::LATENCY) shows in
//! [`Notices::changed`](crate::host::Notices::changed) (the plugin says it from `activate`), and, if the
//! plugin is active, to restart it: the plugin asks with
//! [`Requests::RESTART`](crate::host::Requests::RESTART), after which the app deactivates the plugin and
//! activates it again, and reads the latency of the new activation.
//!
//! # Examples
//!
//! ```no_run
//! use tutti_clap::plugin::{Active, Plugin};
//! use tutti_clap::tutti_units::Latency;
//!
//! fn reported(plugin: &mut Plugin<Active>) -> Latency {
//!     plugin.latency().map_or(Latency::ZERO, |latency| latency.get())
//! }
//! ```
//!
//! [`Active`]: crate::plugin::Active
//! [`Latency`]: crate::tutti_units::Latency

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
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// fn latency(plugin: &mut Plugin<Inactive>) {
///     let _ = plugin.latency();
/// }
/// ```
///
/// ```no_run
/// # use tutti_clap::plugin::{Active, Plugin};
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
