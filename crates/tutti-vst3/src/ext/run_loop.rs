use std::cell::{Ref, RefCell};
use std::fmt;
use std::iter::FusedIterator;
use std::marker::PhantomData;
use std::os::fd::RawFd;
use std::rc::Rc;
use std::time::Duration;

use tutti_vst3_sys::ComPtr;
use tutti_vst3_sys::ComRef;
use tutti_vst3_sys::Steinberg::Linux::{
    IEventHandler, IEventHandlerTrait, ITimerHandler, ITimerHandlerTrait,
};
use tutti_vst3_sys::Steinberg::{
    kInvalidArgument, kNotImplemented, kResultFalse, kResultOk, tresult,
};
use web_time::Instant;

use crate::host::Changed;
use crate::host_state::{HostState, Word};
use crate::main_cell::MainCell;
use crate::plugin::Main;

/// Who registered a handler: it lives until its owner ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The plugin's host context: until the plugin is dropped.
    Context,
    /// The view with this serial: until the view ends.
    View(u64),
}

#[derive(Debug)]
struct TimerReg {
    id: u64,
    owner: Owner,
    period: Duration,
    next_due: Instant,
    handler: ComPtr<ITimerHandler>,
}

#[derive(Debug)]
struct FdReg {
    id: u64,
    owner: Owner,
    fd: RawFd,
    handler: ComPtr<IEventHandler>,
}

/// The registrations of one plugin instance, in registration order.
#[derive(Default)]
pub(crate) struct Tables {
    next: u64,
    timers: Vec<TimerReg>,
    fds: Vec<FdReg>,
}

impl Tables {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Takes out every registration `owner` made. The caller drops them once the tables are free
    /// again: a handler's release may call the plugin, which may call the host.
    pub(crate) fn end(&mut self, owner: Owner) -> Removed {
        let (gone_timers, timers) = std::mem::take(&mut self.timers)
            .into_iter()
            .partition(|t| t.owner == owner);
        let (gone_fds, fds) = std::mem::take(&mut self.fds)
            .into_iter()
            .partition(|f| f.owner == owner);
        self.timers = timers;
        self.fds = fds;
        Removed {
            timers: gone_timers,
            fds: gone_fds,
        }
    }

    /// Takes out every registration.
    pub(crate) fn clear(&mut self) -> Removed {
        Removed {
            timers: std::mem::take(&mut self.timers),
            fds: std::mem::take(&mut self.fds),
        }
    }
}

/// Registrations taken out of the tables, to be released.
pub(crate) struct Removed {
    timers: Vec<TimerReg>,
    fds: Vec<FdReg>,
}

impl Removed {
    /// What the removal changed, for the app to re-read.
    pub(crate) fn changed(&self) -> Changed {
        let mut changed = Changed::empty();
        changed.set(Changed::TIMERS, !self.timers.is_empty());
        changed.set(Changed::FDS, !self.fds.is_empty());
        changed
    }
}

/// Ends `owner`'s registrations and releases their handlers, with the tables not borrowed, then
/// raises what changed.
pub(crate) fn end_owner(host_state: &HostState, tables: &RefCell<Tables>, owner: Owner) {
    let removed = tables.borrow_mut().end(owner);
    raise(host_state, removed.changed());
    drop(removed);
}

/// Releases every registration of the instance.
pub(crate) fn end_all(host_state: &HostState, tables: &RefCell<Tables>) {
    let removed = tables.borrow_mut().clear();
    raise(host_state, removed.changed());
    drop(removed);
}

/// What a face of the run loop holds: the tables, and who it registers for.
pub(crate) struct Registrar {
    pub(crate) tables: Rc<RefCell<Tables>>,
    pub(crate) owner: Owner,
}

/// The cell a run loop face keeps its registrar in.
pub(crate) type Cell = MainCell<Option<Registrar>>;

fn raise(host_state: &HostState, changed: Changed) {
    if !changed.is_empty() && host_state.notices.raise_bits(Word::Changed, changed.bits()) {
        host_state.notify();
    }
}

/// `registerTimer`.
///
/// # Safety
///
/// `handler` is null or the plugin's valid `ITimerHandler`.
pub(crate) unsafe fn register_timer(
    host_state: &HostState,
    cell: &Cell,
    handler: *mut ITimerHandler,
    milliseconds: u64,
) -> tresult {
    // SAFETY: null or valid, the caller's contract.
    let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else {
        return kInvalidArgument;
    };
    if milliseconds == 0 {
        return kInvalidArgument;
    }
    let period = Duration::from_millis(milliseconds);
    let answer = cell.with(host_state, |registrar| {
        let Some(registrar) = registrar else {
            return kNotImplemented;
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            host_state.refused.busy.add(1);
            return kResultFalse;
        };
        let Some(next_due) = Instant::now().checked_add(period) else {
            return kInvalidArgument;
        };
        let owner = registrar.owner;
        if let Some(own) = tables
            .timers
            .iter_mut()
            .find(|t| t.handler.as_ptr() == handler.as_ptr())
        {
            // The same handler again: its period is replaced, its registration stays.
            own.period = period;
            own.next_due = next_due;
        } else {
            let id = tables.id();
            tables.timers.push(TimerReg {
                id,
                owner,
                period,
                next_due,
                handler: handler.to_com_ptr(),
            });
        }
        kResultOk
    });
    let answer = answer.unwrap_or(kResultFalse);
    if answer == kResultOk {
        raise(host_state, Changed::TIMERS);
    }
    answer
}

/// `unregisterTimer`.
///
/// # Safety
///
/// `handler` is null or the plugin's valid `ITimerHandler`.
pub(crate) unsafe fn unregister_timer(
    host_state: &HostState,
    cell: &Cell,
    handler: *mut ITimerHandler,
) -> tresult {
    if handler.is_null() {
        return kInvalidArgument;
    }
    // The handlers go out of the cell and the tables before they are released: a release may call the host.
    let removed = cell.with(host_state, |registrar| {
        let Some(registrar) = registrar else {
            return Err(kNotImplemented);
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            host_state.refused.busy.add(1);
            return Err(kResultFalse);
        };
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut tables.timers)
            .into_iter()
            .partition(|t| t.handler.as_ptr() != handler);
        tables.timers = kept;
        Ok(gone)
    });
    match removed {
        Some(Ok(gone)) => {
            let found = !gone.is_empty();
            drop(gone);
            if found {
                raise(host_state, Changed::TIMERS);
                kResultOk
            } else {
                kResultFalse
            }
        }
        Some(Err(refusal)) => refusal,
        None => kResultFalse,
    }
}

/// `registerEventHandler`.
///
/// # Safety
///
/// `handler` is null or the plugin's valid `IEventHandler`.
pub(crate) unsafe fn register_fd(
    host_state: &HostState,
    cell: &Cell,
    handler: *mut IEventHandler,
    fd: RawFd,
) -> tresult {
    // SAFETY: null or valid, the caller's contract.
    let Some(handler) = (unsafe { ComRef::from_raw(handler) }) else {
        return kInvalidArgument;
    };
    if fd < 0 {
        return kInvalidArgument;
    }
    let answer = cell.with(host_state, |registrar| {
        let Some(registrar) = registrar else {
            return kNotImplemented;
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            host_state.refused.busy.add(1);
            return kResultFalse;
        };
        let owner = registrar.owner;
        if !tables
            .fds
            .iter()
            .any(|f| f.fd == fd && f.handler.as_ptr() == handler.as_ptr())
        {
            let id = tables.id();
            tables.fds.push(FdReg {
                id,
                owner,
                fd,
                handler: handler.to_com_ptr(),
            });
        }
        kResultOk
    });
    let answer = answer.unwrap_or(kResultFalse);
    if answer == kResultOk {
        raise(host_state, Changed::FDS);
    }
    answer
}

/// `unregisterEventHandler`: every descriptor of the handler.
///
/// # Safety
///
/// `handler` is null or the plugin's valid `IEventHandler`.
pub(crate) unsafe fn unregister_fd(
    host_state: &HostState,
    cell: &Cell,
    handler: *mut IEventHandler,
) -> tresult {
    if handler.is_null() {
        return kInvalidArgument;
    }
    let removed = cell.with(host_state, |registrar| {
        let Some(registrar) = registrar else {
            return Err(kNotImplemented);
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            host_state.refused.busy.add(1);
            return Err(kResultFalse);
        };
        let (kept, gone): (Vec<_>, Vec<_>) = std::mem::take(&mut tables.fds)
            .into_iter()
            .partition(|f| f.handler.as_ptr() != handler);
        tables.fds = kept;
        Ok(gone)
    });
    match removed {
        Some(Ok(gone)) => {
            let found = !gone.is_empty();
            drop(gone);
            if found {
                raise(host_state, Changed::FDS);
                kResultOk
            } else {
                kResultFalse
            }
        }
        Some(Err(refusal)) => refusal,
        None => kResultFalse,
    }
}

/// One timer a plugin asked for, to be called again and again.
///
/// [`RunLoop::timers`] lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Timer {
    /// The registration's id, unique in the plugin instance and never reused.
    pub id: u64,
    /// The period the plugin asked for, at least one millisecond.
    pub period: Duration,
    /// When the timer is next due.
    pub next_due: Instant,
}

/// The timers a plugin asked for, in the order it asked, from [`RunLoop::timers`].
///
/// While this value lives, the plugin cannot add or remove a timer: its calls are refused and
/// counted in [`Counts::busy_calls`](crate::Counts::busy_calls). Drop it before your event loop
/// runs. It is `!Send`.
pub struct Timers<'a>(Ref<'a, Tables>);

impl Timers<'_> {
    /// Returns an iterator over the timers.
    ///
    /// See [`RunLoop`] for an example.
    pub fn iter(&self) -> TimerIter<'_> {
        TimerIter(self.0.timers.iter())
    }

    /// Returns how many timers there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.timers.len()
    }

    /// Returns whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.timers.is_empty()
    }
}

impl<'g> IntoIterator for &'g Timers<'_> {
    type Item = Timer;
    type IntoIter = TimerIter<'g>;

    fn into_iter(self) -> TimerIter<'g> {
        self.iter()
    }
}

/// An iterator over the timers of a [`Timers`], in the order they were registered.
#[derive(Clone, Debug)]
pub struct TimerIter<'g>(std::slice::Iter<'g, TimerReg>);

impl TimerIter<'_> {
    fn item(t: &TimerReg) -> Timer {
        Timer {
            id: t.id,
            period: t.period,
            next_due: t.next_due,
        }
    }
}

impl Iterator for TimerIter<'_> {
    type Item = Timer;

    fn next(&mut self) -> Option<Timer> {
        self.0.next().map(Self::item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for TimerIter<'_> {
    fn next_back(&mut self) -> Option<Timer> {
        self.0.next_back().map(Self::item)
    }
}

impl ExactSizeIterator for TimerIter<'_> {}

impl FusedIterator for TimerIter<'_> {}

impl fmt::Debug for Timers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The file descriptors a plugin asked the app to wait on, from [`RunLoop::fds`].
///
/// There is one item for each registration, so a descriptor registered for two handlers appears
/// twice.
///
/// While this value lives, the plugin cannot add or remove one: its calls are refused and counted
/// in [`Counts::busy_calls`](crate::Counts::busy_calls). Drop it before your event loop runs. It is
/// `!Send`.
pub struct Fds<'a>(Ref<'a, Tables>);

impl Fds<'_> {
    /// Returns an iterator over the descriptors.
    ///
    /// See [`RunLoop`] for an example.
    pub fn iter(&self) -> FdIter<'_> {
        FdIter(self.0.fds.iter())
    }

    /// Returns how many registrations there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.fds.len()
    }

    /// Returns whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.fds.is_empty()
    }
}

impl<'g> IntoIterator for &'g Fds<'_> {
    type Item = RawFd;
    type IntoIter = FdIter<'g>;

    fn into_iter(self) -> FdIter<'g> {
        self.iter()
    }
}

/// An iterator over the descriptors of an [`Fds`], in the order they were registered.
#[derive(Clone, Debug)]
pub struct FdIter<'g>(std::slice::Iter<'g, FdReg>);

impl FdIter<'_> {
    fn item(t: &FdReg) -> RawFd {
        t.fd
    }
}

impl Iterator for FdIter<'_> {
    type Item = RawFd;

    fn next(&mut self) -> Option<RawFd> {
        self.0.next().map(Self::item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for FdIter<'_> {
    fn next_back(&mut self) -> Option<RawFd> {
        self.0.next_back().map(Self::item)
    }
}

impl ExactSizeIterator for FdIter<'_> {}

impl FusedIterator for FdIter<'_> {}

impl fmt::Debug for Fds<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The timers that keep a plugin's editor moving on Linux, and the events it waits for.
///
/// Linux has no event loop that all windows share, so a plugin asks the host to call it: after a
/// period (a *timer*), or when a file descriptor has something to read. Without this, the meters
/// and knobs of most editors stay still.
///
/// Ask with [`Plugin::run_loop`](crate::Plugin::run_loop), after offering
/// [`HostExtensions::RUN_LOOP`](crate::HostExtensions::RUN_LOOP) with
/// [`Host::with_extensions`](crate::Host::with_extensions). The app drives it from its own loop:
/// the binding starts no thread and no timer.
///
/// # Examples
///
/// Each turn, wait until the plugin's next deadline or until one of its descriptors can be read,
/// then hand both to the plugin:
///
/// ```no_run
/// use std::os::fd::RawFd;
/// use std::time::Duration;
/// use tutti_vst3::{Host, HostExtensions, Inactive, Plugin};
/// use web_time::Instant;
///
/// /// What the app's poller waits on: the descriptors, and how long at most.
/// fn to_wait_on(plugin: &mut Plugin<Inactive>) -> (Vec<RawFd>, Option<Duration>) {
///     let run_loop = plugin.run_loop();
///     let timeout = run_loop
///         .deadline()
///         .map(|due| due.saturating_duration_since(Instant::now()));
///     (run_loop.fds().iter().collect(), timeout)
/// }
///
/// /// One turn after the poller woke: `ready` are the descriptors it found readable.
/// fn turn(plugin: &mut Plugin<Inactive>, ready: &[RawFd]) {
///     let mut run_loop = plugin.run_loop();
///     for fd in ready {
///         run_loop.fd_ready(*fd);
///     }
///     run_loop.poll(Instant::now());
/// }
/// # let _ = (to_wait_on, turn);
/// # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
/// // First offer it, before the plugin is made.
/// let host = Host::new(main, "my host")?.with_extensions(HostExtensions::RUN_LOOP);
/// # let _ = host;
/// # Ok(()) }
/// ```
///
/// A plugin that has asked for nothing has nothing to wait for:
///
/// ```
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// use web_time::Instant;
///
/// let mut run_loop = plugin.run_loop();
/// assert_eq!(run_loop.deadline(), None);
/// assert!(run_loop.timers().is_empty() && run_loop.fds().is_empty());
/// assert_eq!(run_loop.poll(Instant::now()), 0);
/// # Ok(())
/// # }
/// ```
///
/// # When to look again
///
/// [`Notices::changed`](crate::Notices::changed) shows [`Changed::TIMERS`](crate::Changed::TIMERS)
/// or [`Changed::FDS`](crate::Changed::FDS) when the plugin added or removed one. Read
/// [`deadline`](Self::deadline) and [`fds`](Self::fds) again then.
///
/// # What the app promises
///
/// Offering the flag promises the plugin that its timers run until it removes them, and that its
/// descriptors are waited on for reading. The binding never closes a descriptor, which is the
/// plugin's.
///
/// A handler is released when the plugin removes it, when the editor that registered it ends (one
/// registered without an editor ends with the plugin), or when the plugin is dropped.
///
/// # How a plugin registers
///
/// A plugin registers an `ITimerHandler` with a period (`registerTimer`), or an `IEventHandler`
/// with a descriptor (`registerEventHandler`). The answers are:
///
/// - a handler registered again replaces its timer's period, and a descriptor registered again for
///   the same handler is one registration;
/// - a period of 0, a negative descriptor or a null handler is `kInvalidArgument`;
/// - removing a handler that is not registered answers `kResultFalse`;
/// - without the flag, every call answers `kNotImplemented`;
/// - while a [`Timers`] or [`Fds`] value lives, or off the main thread, it is `kResultFalse`.
///
/// No method here returns an error. A call made off the main thread is counted in
/// [`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls).
///
/// A handler may register or remove handlers from inside its callback. Each call of
/// [`poll`](Self::poll) or [`fd_ready`](Self::fd_ready) works on a copy taken at its start, with
/// its own reference to each handler. A handler removed by an earlier callback is not called, and
/// one registered later at the address of a released one is a registration of its own.
///
/// # Specification
///
/// `Linux::IRunLoop` (`iplugview.h:278-290`), `[main-thread]`. It is reached from the host context
/// of `initialize`, so a plugin with no editor has one too, and from a view's `IPlugFrame`. The run
/// loop of the factory's context (`iplugview.h:270-272`) is missing work. It is `!Send`. Every
/// state of the plugin offers it.
pub struct RunLoop<'a, C> {
    tables: &'a Rc<RefCell<Tables>>,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for RunLoop<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunLoop")
            .field(
                "timers",
                &self.tables.try_borrow().map(|t| t.timers.len()).ok(),
            )
            .field("fds", &self.tables.try_borrow().map(|t| t.fds.len()).ok())
            .finish_non_exhaustive()
    }
}

impl<'a, C: Main> RunLoop<'a, C> {
    pub(crate) fn new(tables: &'a Rc<RefCell<Tables>>) -> Self {
        Self {
            tables,
            _context: PhantomData,
        }
    }

    /// Returns when the earliest timer is due, `None` when there is none.
    ///
    /// See [`RunLoop`] for an example.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.tables.borrow().timers.iter().map(|t| t.next_due).min()
    }

    /// Returns the timers the plugin asked for.
    ///
    /// See [`RunLoop`] for an example.
    #[must_use]
    pub fn timers(&self) -> Timers<'_> {
        Timers(self.tables.borrow())
    }

    /// Returns the descriptors the plugin asked the app to wait on.
    ///
    /// See [`RunLoop`] for an example.
    #[must_use]
    pub fn fds(&self) -> Fds<'_> {
        Fds(self.tables.borrow())
    }

    /// Calls every timer that is due at `now`, and returns how many it called (`onTimer`).
    ///
    /// A timer is first due one period after the plugin registered it, by the clock and not by
    /// `now`. It fires at most once per call, so an app that falls behind gets no burst; it is next
    /// due at `now` plus its period. A timer that an earlier callback of this call removed is not
    /// called.
    ///
    /// See [`RunLoop`] for an example.
    pub fn poll(&mut self, now: Instant) -> usize {
        let due: Vec<(u64, ComPtr<ITimerHandler>)> = {
            let mut tables = self.tables.borrow_mut();
            tables
                .timers
                .iter_mut()
                .filter(|t| t.next_due <= now)
                .map(|t| {
                    if let Some(next) = now.checked_add(t.period) {
                        t.next_due = next;
                    }
                    (t.id, t.handler.clone())
                })
                .collect()
        };
        let mut called = 0;
        for (id, handler) in &due {
            if self.tables.borrow().timers.iter().any(|t| t.id == *id) {
                // SAFETY: the plugin's own handler, kept alive by the snapshot's reference, on the main
                // thread, with no borrow of the tables held.
                unsafe { handler.onTimer() };
                called += 1;
            }
        }
        called
    }

    /// Calls every handler registered for `fd`, and returns how many it called (`onFDIsSet`).
    ///
    /// It returns 0 when `fd` is not registered. A handler that an earlier callback of this call
    /// removed is not called.
    ///
    /// See [`RunLoop`] for an example.
    pub fn fd_ready(&mut self, fd: RawFd) -> usize {
        let ready: Vec<(u64, ComPtr<IEventHandler>)> = self
            .tables
            .borrow()
            .fds
            .iter()
            .filter(|f| f.fd == fd)
            .map(|f| (f.id, f.handler.clone()))
            .collect();
        let mut called = 0;
        for (id, handler) in &ready {
            if self.tables.borrow().fds.iter().any(|f| f.id == *id) {
                // SAFETY: as in `poll`.
                unsafe { handler.onFDIsSet(fd) };
                called += 1;
            }
        }
        called
    }
}
