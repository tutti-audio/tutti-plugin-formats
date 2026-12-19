//! `timer-support.h`: periodic timers a plugin registers with the host.
//!
//! The binding keeps the registrations ([`Plugin::timers`](crate::plugin::Plugin::timers)) and raises
//! [`Changed::TIMERS`](crate::host::Changed::TIMERS) when they change; it never runs a timer. The app
//! schedules them and calls [`PluginTimerSupport::on_timer`] when one is due.

use std::cell::Ref;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::time::Duration;

use clap_sys::ext::timer_support::{CLAP_EXT_TIMER_SUPPORT, clap_plugin_timer_support};

use crate::ext::View;
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};

/// A periodic timer a plugin registered.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
/// use tutti_clap::ext::timer_support::Timer;
/// use tutti_clap::id::Id;
///
/// let timer = Timer { id: Id::new(1).unwrap(), period: Duration::from_millis(33) };
/// assert_eq!(timer.period.as_millis(), 33);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Timer {
    /// The id the binding gave the plugin, which [`PluginTimerSupport::on_timer`] takes.
    pub id: Id,
    /// The period the plugin asked for, at least 1 ms (a period of 0 is refused when it is registered). CLAP lets a host adjust a short period; the binding keeps what was
    /// asked, and the app that schedules it may adjust it (30 Hz should be allowed).
    pub period: Duration,
}

/// The timers a plugin registered, read through [`Plugin::timers`](crate::plugin::Plugin::timers): a guard
/// that dereferences to the slice, in registration order.
///
/// While the guard is alive the plugin's `register_timer` and `unregister_timer` are refused (they answer
/// false and are counted in [`Plugin::host_events_lost`](crate::plugin::Plugin::host_events_lost)), because
/// a plugin may call them from its own event handling, with no call of the app's in progress. Drop the guard
/// before the app's event loop runs, and read again after [`Changed::TIMERS`](crate::host::Changed::TIMERS).
///
/// It is not `Send`: a plugin's main-thread tables stay on the main thread.
pub struct Timers<'a>(pub(crate) Ref<'a, [Timer]>);

impl Deref for Timers<'_> {
    type Target = [Timer];

    fn deref(&self) -> &[Timer] {
        &self.0
    }
}

impl fmt::Debug for Timers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The plugin's timer hook (`clap_plugin_timer_support`).
#[derive(Debug)]
pub struct PluginTimerSupport<'a, C> {
    view: View<'a, clap_plugin_timer_support>,
    _context: PhantomData<C>,
}

impl<C: Main> PluginTimerSupport<'_, C> {
    pub(crate) fn new(plugin: PluginPtr) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_TIMER_SUPPORT])?,
            _context: PhantomData,
        })
    }

    /// Tells the plugin timer `id` is due (`on_timer`, `[main-thread]`).
    pub fn on_timer(&mut self, id: Id) {
        if let Some(call) = self.view.ext().on_timer {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), id.get()) };
        }
    }
}
