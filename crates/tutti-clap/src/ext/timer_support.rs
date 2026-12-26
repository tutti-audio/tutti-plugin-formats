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
    /// The period the plugin asked for, at least 1 ms (a period of 0 is refused when it is
    /// registered). CLAP lets a host raise a short period (timer-support.h suggests that 30 Hz
    /// should be allowed); the binding keeps what was asked, and the app that schedules it may
    /// adjust it.
    pub period: Duration,
    /// When [`Plugin::poll_timers`](crate::Plugin::poll_timers) next calls it.
    pub next_due: Instant,
}

/// The timers a plugin registered, read through [`Plugin::timers`](crate::Plugin::timers): a guard
/// that reads the timers in registration order ([`iter`](Timers::iter),
/// [`as_slice`](Timers::as_slice)).
///
/// While the guard is alive the plugin's `register_timer` and `unregister_timer` are refused (they
/// answer false), and so is every other main-thread host call that needs the instance's main-thread
/// state (`track_info.get`, the mini-curve hints, the commands a plugin queues, the descriptor
/// registrations). Each is counted in [`Counts::busy_calls`](crate::Counts::busy_calls), because a
/// plugin may call them from its own event handling, with no call of the app's in progress. Drop
/// the guard before the app's event loop runs, and read again after
/// [`Changed::TIMERS`](crate::Changed::TIMERS).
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

/// Runs a plugin's periodic timers, which keep the meters in its window moving.
///
/// A plugin asks the host to call it back every so often, for example to redraw. An app usually
/// does not need this type: [`Plugin::poll_timers`](crate::Plugin::poll_timers) calls the timers
/// that are due. An app that schedules them itself asks for it with
/// [`Plugin::timer_support`](crate::Plugin::timer_support). This is `clap_plugin_timer_support`.
///
/// # Examples
///
/// The loop of an app that lets the library track the timers:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use std::time::Instant;
///
/// // Once around the app's event loop:
/// let next = plugin.timers().deadline(); // sleep no later than this
/// assert_eq!(next, None, "this plugin registered no timer");
/// assert_eq!(plugin.poll_timers(Instant::now()), 0);
/// # Ok(())
/// # }
/// ```
///
/// Firing every registered timer once:
///
/// ```no_run
/// use tutti_clap::{Inactive, Plugin};
///
/// fn fire_all(plugin: &mut Plugin<Inactive>) {
///     let due: Vec<_> = plugin.timers().iter().map(|timer| timer.id).collect();
///     if let Some(mut support) = plugin.timer_support() {
///         for id in due {
///             support.on_timer(id);
///         }
///     }
/// }
/// ```
///
/// # Using it
///
/// The binding keeps the registrations ([`Plugin::timers`](crate::Plugin::timers)) and raises
/// [`Changed::TIMERS`](crate::Changed::TIMERS) when they change; it never runs a timer. The app
/// schedules them.
///
/// 1. Offer [`HostExtensions::TIMER_SUPPORT`](crate::HostExtensions::TIMER_SUPPORT) with
///    [`Host::with_extensions`](crate::Host::with_extensions).
/// 2. After [`Changed::TIMERS`](crate::Changed::TIMERS) shows in
///    [`Notices::changed`](crate::Notices::changed), read [`Plugin::timers`](crate::Plugin::timers)
///    and (re)schedule each [`Timer`] on the app's event loop with its period.
/// 3. When a timer is due, call [`on_timer`](Self::on_timer) with its id, on the main thread.
///
/// # What the host must do
///
/// The flag promises the plugin its timers run. The app honors the registered periods (a host may
/// raise a period it finds too short, which CLAP allows; the binding keeps the period the plugin
/// asked for). It drops the schedule of a timer that is no longer listed. Drop the [`Timers`] guard
/// before calling into the plugin.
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
    /// [`Plugin::timers`](crate::Plugin::timers); the plugin is not asked whether it still knows
    /// it. A plugin with no `on_timer` is not called.
    ///
    /// [`Plugin::poll_timers`](crate::Plugin::poll_timers) calls it for the timers that are due;
    /// this is for an app that schedules them itself.
    ///
    /// # Examples
    ///
    /// Firing every registered timer by hand:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// let ids: Vec<_> = plugin.timers().iter().map(|timer| timer.id).collect();
    /// let mut support = plugin.timer_support().ok_or("no timers")?;
    /// for id in ids {
    ///     support.on_timer(id);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub fn on_timer(&mut self, id: Id) {
        if let Some(call) = self.view.ext().on_timer {
            // SAFETY: the plugin's own function, on the main thread.
            unsafe { call(self.view.plugin(), id.get()) };
        }
    }
}
