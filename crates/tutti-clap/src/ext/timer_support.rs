//! `timer-support.h`: periodic timers a plugin registers with the host.
//!
//! The binding keeps the registrations ([`Plugin::timers`](crate::plugin::Plugin::timers)) and raises
//! [`Changed::TIMERS`](crate::host::Changed::TIMERS) when they change; it never runs a timer. The app
//! schedules them and calls [`PluginTimerSupport::on_timer`] when one is due.
//!
//! A plugin that needs periodic work on the main thread (a gui animation, a polling check) asks the host
//! for a periodic callback. The binding answers the plugin's `register_timer`
//! with a fresh [`Id`] and stores a [`Timer`]; `unregister_timer` removes it.
//!
//! # Using it
//!
//! 1. Offer [`HostExtensions::TIMER_SUPPORT`](crate::host::HostExtensions::TIMER_SUPPORT) with
//!    [`Host::with_extensions`](crate::host::Host::with_extensions).
//! 2. After [`Changed::TIMERS`](crate::host::Changed::TIMERS) shows in
//!    [`Notices::changed`](crate::host::Notices::changed), read [`Plugin::timers`](crate::plugin::Plugin::timers)
//!    and (re)schedule each [`Timer`] on the app's event loop with its period.
//! 3. When a timer is due, call [`PluginTimerSupport::on_timer`] with its id, on the main thread. Get the
//!    view from [`Plugin::timer_support`](crate::plugin::Plugin::timer_support); it exists on an
//!    [`Inactive`](crate::plugin::Inactive) and an [`Active`](crate::plugin::Active) plugin.
//!
//! # What the host must do
//!
//! The flag promises the plugin its timers run: the app honors the registered periods (a host may raise a
//! period it finds too short, which CLAP allows; the binding keeps the period the plugin asked for) and drops
//! the schedule of a timer that is no longer listed. A registration with a period of 0 is refused when the
//! plugin makes it.
//!
//! The [`Timers`] guard holds the table: drop it before calling into the plugin, as the borrow checker
//! requires. While it lives the plugin's `register_timer` and `unregister_timer` are refused, and so is every
//! other main-thread host call that needs the same state (`track_info.get`, the mini-curve hints, any
//! command a plugin queues, the descriptor registrations); each is counted in
//! [`Counts::busy_calls`](crate::plugin::Counts::busy_calls).
//!
//! # Examples
//!
//! Fire every registered timer once:
//!
//! ```no_run
//! use tutti_clap::plugin::{Inactive, Plugin};
//!
//! fn fire_all(plugin: &mut Plugin<Inactive>) {
//!     let due: Vec<_> = plugin.timers().iter().map(|timer| timer.id).collect();
//!     if let Some(mut support) = plugin.timer_support() {
//!         for id in due {
//!             support.on_timer(id);
//!         }
//!     }
//! }
//! ```
//!
//! [`Id`]: crate::id::Id

use std::cell::Ref;
use std::fmt;
use std::marker::PhantomData;
use std::time::Duration;

use clap_sys::ext::timer_support::{CLAP_EXT_TIMER_SUPPORT, clap_plugin_timer_support};

use crate::ext::View;
use crate::id::Id;
use crate::plugin::{Main, PluginPtr};

/// A periodic timer a plugin registered: its [`id`](Self::id) and its [`period`](Self::period).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Timer {
    /// The id the binding gave the plugin, which [`PluginTimerSupport::on_timer`] takes.
    pub id: Id,
    /// The period the plugin asked for, at least 1 ms (a period of 0 is refused when it is registered). CLAP
    /// lets a host raise a short period (timer-support.h suggests that 30 Hz should be allowed); the binding
    /// keeps what was asked, and the app that schedules it may adjust it.
    pub period: Duration,
}

/// The timers a plugin registered, read through [`Plugin::timers`](crate::plugin::Plugin::timers): a guard
/// that reads the timers in registration order ([`iter`](Timers::iter), [`as_slice`](Timers::as_slice)).
///
/// While the guard is alive the plugin's `register_timer` and `unregister_timer` are refused (they answer
/// false), and so is every other main-thread host call that needs the instance's main-thread state
/// (`track_info.get`, the mini-curve hints, the commands a plugin queues, the descriptor registrations). Each
/// is counted in [`Counts::busy_calls`](crate::plugin::Counts::busy_calls), because
/// a plugin may call them from its own event handling, with no call of the app's in progress. Drop the guard
/// before the app's event loop runs, and read again after [`Changed::TIMERS`](crate::host::Changed::TIMERS).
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
    /// [`Plugin::timers`](crate::plugin::Plugin::timers); the plugin is not asked whether it still knows it. A
    /// plugin with no `on_timer` is not called.
    pub fn on_timer(&mut self, id: Id) {
        if let Some(call) = self.view.ext().on_timer {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), id.get()) };
        }
    }
}
