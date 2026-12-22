use std::cell::Ref;
use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use web_time::Instant;

use clap_sys::ext::timer_support::{CLAP_EXT_TIMER_SUPPORT, clap_plugin_timer_support};

use crate::ext::View;
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};

/// A periodic timer a plugin registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Timer {
    /// The id the binding gave the plugin, which [`PluginTimerSupport::on_timer`] takes.
    pub id: Id,
    /// The period the plugin asked for, at least 1 ms (a period of 0 is refused when it is registered). CLAP
    /// lets a host raise a short period (timer-support.h suggests that 30 Hz should be allowed); the binding
    /// keeps what was asked, and the app that schedules it may adjust it.
    pub period: Duration,
    /// When [`Plugin::poll_timers`](crate::Plugin::poll_timers) next calls it.
    pub next_due: Instant,
}

/// The timers a plugin registered, read through [`Plugin::timers`](crate::Plugin::timers): a guard
/// that reads the timers in registration order ([`iter`](Timers::iter), [`as_slice`](Timers::as_slice)).
///
/// While the guard is alive the plugin's `register_timer` and `unregister_timer` are refused (they answer
/// false), and so is every other main-thread host call that needs the instance's main-thread state
/// (`track_info.get`, the mini-curve hints, the commands a plugin queues, the descriptor registrations). Each
/// is counted in [`Counts::busy_calls`](crate::Counts::busy_calls), because
/// a plugin may call them from its own event handling, with no call of the app's in progress. Drop the guard
/// before the app's event loop runs, and read again after [`Changed::TIMERS`](crate::Changed::TIMERS).
///
/// It is not `Send`: a plugin's main-thread tables stay on the main thread.
pub struct Timers<'a>(pub(crate) Ref<'a, [Timer]>);

impl Timers<'_> {
    /// The timers, in registration order.
    #[must_use]
    pub fn as_slice(&self) -> &[Timer] {
        &self.0
    }

    /// An iterator over the timers, in registration order.
    pub fn iter(&self) -> std::slice::Iter<'_, Timer> {
        self.0.iter()
    }

    /// When the earliest timer is due, `None` when there is none.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.iter().map(|t| t.next_due).min()
    }

    /// How many timers there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<'g> IntoIterator for &'g Timers<'_> {
    type Item = &'g Timer;
    type IntoIter = std::slice::Iter<'g, Timer>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl fmt::Debug for Timers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The plugin's timer hook (`clap_plugin_timer_support`): [`on_timer`](Self::on_timer), `[main-thread]`.
///
/// The module docs are the guide.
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

    /// Tells the plugin timer `id` is due (`on_timer`, `[main-thread]`). The id is one of
    /// [`Plugin::timers`](crate::Plugin::timers); the plugin is not asked whether it still knows it. A
    /// plugin with no `on_timer` is not called.
    ///
    /// [`Plugin::poll_timers`](crate::Plugin::poll_timers) calls it for the timers that are due; this is for an app
    /// that schedules them itself.
    pub fn on_timer(&mut self, id: Id) {
        if let Some(call) = self.view.ext().on_timer {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), id.get()) };
        }
    }
}
