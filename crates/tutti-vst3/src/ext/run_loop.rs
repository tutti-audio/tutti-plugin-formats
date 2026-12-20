//! `Linux::IRunLoop` (`iplugview.h:278-290`): the timers and file descriptors a plugin asks the host to run
//! (Linux only).
//!
//! Linux has no global event loop a plugin's editor can join, so the host gives it one: a plugin registers an
//! `ITimerHandler` with a period (`registerTimer`) or an `IEventHandler` with a descriptor
//! (`registerEventHandler`), and the host calls them on the main thread. The binding keeps the registrations
//! and starts no thread and no timer: the app drives them from its own loop with [`RunLoop`], which tells it
//! when the next timer is due and which descriptors to watch, and which the app calls when the time has come
//! or a descriptor is readable.
//!
//! The run loop is reached from two objects of the plugin's instance: the host context passed to
//! `initialize` (so a plugin without an editor has one, `iplugview.h:270-271`) and the `IPlugFrame` of a view.
//! Both need [`HostExtensions::RUN_LOOP`](crate::host::HostExtensions::RUN_LOOP) to be offered; without it
//! every call answers `kNotImplemented`. The run loop of the factory's context (`setHostContext`,
//! `iplugview.h:270-272`) is **missing work**, like Wayland: a run loop shared by every plugin of a path has
//! no instance to attribute a timer to, so it needs a design of its own.
//!
//! # Using it
//!
//! 1. Offer [`HostExtensions::RUN_LOOP`](crate::host::HostExtensions::RUN_LOOP) with
//!    [`Host::offer`](crate::host::Host::offer).
//! 2. After [`Changed::TIMERS`](crate::host::Changed::TIMERS) or [`Changed::FDS`](crate::host::Changed::FDS)
//!    shows in [`Notices::changed`](crate::host::Notices::changed), read the [`deadline`](RunLoop::deadline)
//!    and the [`fds`](RunLoop::fds) of [`Plugin::run_loop`](crate::plugin::Plugin::run_loop) and set the
//!    app's own timer and descriptor watches to match.
//! 3. When the deadline has passed, call [`poll`](RunLoop::poll) with the time; when a descriptor is
//!    readable, call [`fd_ready`](RunLoop::fd_ready) with it. Both are `[main-thread]` and run the
//!    plugin's handlers inside the call. [`RunLoop`] is `!Send`, so the loop is the thread that made the plugin.
//!
//! # What the host must do
//!
//! Offering the flag promises the plugin its timers run until it unregisters them and its descriptors are
//! watched for readability. A timer is first due one period after the plugin registered it (by the clock, not by
//! the `now` of [`poll`](RunLoop::poll)). It fires at most once per `poll`, so a loop that falls behind is not
//! answered with a burst; the next due time is `now` plus the period. The binding `addRef`s
//! each handler it stores and releases it when the plugin unregisters it, when the view that registered it
//! ends (a handler registered through the host context ends with the plugin instead), or when the plugin is
//! dropped, on the main thread; it never closes a descriptor, which is the plugin's.
//!
//! The registration calls answer as the header allows: a handler registered again replaces its timer's period
//! (a descriptor registered again for the same handler is one registration), a period of 0 or a negative
//! descriptor is `kInvalidArgument`, and unregistering a handler that is not registered answers `kResultFalse`.
//! A registration or unregistration raises [`Changed::TIMERS`](crate::host::Changed::TIMERS) or
//! [`Changed::FDS`](crate::host::Changed::FDS).
//!
//! A handler may register or unregister handlers (its own, or another's) from inside its callback. Each pass
//! of [`poll`](RunLoop::poll) and [`fd_ready`](RunLoop::fd_ready) works on a snapshot that holds its own
//! reference to each handler and the registration it was taken with, and calls a handler only while that
//! registration is still there: a handler unregistered by an earlier callback of the same pass is not called,
//! and a handler registered later at the address of one released is a registration of its own.
//!
//! The [`Timers`] and [`Fds`] guards hold the tables: while one lives, the plugin's registration calls are
//! refused (they answer `kResultFalse`) and counted in
//! [`Plugin::refused_while_borrowed`](crate::plugin::Plugin::refused_while_borrowed). Drop a guard before the
//! app's event loop runs.
//!
//! # Errors
//!
//! No call of this module returns an error: a registration the plugin makes is answered with its `tresult`
//! (`kNotImplemented` when the run loop is not offered, `kInvalidArgument` for a null handler, a period of 0 or
//! a negative descriptor, `kResultFalse` while a guard holds the tables, off the main thread and for a handler
//! that is not registered), and a call made off the main thread is counted in
//! [`Plugin::misthreaded`](crate::plugin::Plugin::misthreaded).
//!
//! # Examples
//!
//! The app's own poll loop: offer the run loop, then each turn wait until the plugin's next deadline or until
//! one of its descriptors is readable, and hand both to the plugin:
//!
//! ```no_run
//! use std::os::fd::RawFd;
//! use std::time::Duration;
//! use tutti_vst3::host::{Host, HostExtensions};
//! use tutti_vst3::plugin::{Inactive, Plugin};
//! use web_time::Instant;
//!
//! # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
//! let host = Host::new(main, "my host")?.offer(HostExtensions::RUN_LOOP);
//! # let _ = host;
//! # Ok(()) }
//!
//! /// What the app's poller waits on: the descriptors, and how long at most.
//! fn to_watch(plugin: &mut Plugin<Inactive>) -> (Vec<RawFd>, Option<Duration>) {
//!     let run_loop = plugin.run_loop();
//!     let timeout = run_loop
//!         .deadline()
//!         .map(|due| due.saturating_duration_since(Instant::now()));
//!     (run_loop.fds().iter().collect(), timeout)
//! }
//!
//! /// One turn after the poller woke: `ready` are the descriptors it found readable.
//! fn turn(plugin: &mut Plugin<Inactive>, ready: &[RawFd]) {
//!     let mut run_loop = plugin.run_loop();
//!     for fd in ready {
//!         run_loop.fd_ready(*fd);
//!     }
//!     let called = run_loop.poll(Instant::now());
//!     # let _ = called;
//! }
//! # let _ = (to_watch, turn);
//! ```

use std::cell::{Ref, RefCell};
use std::fmt;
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
use crate::main_cell::MainCell;
use crate::plugin::Main;
use crate::shared::{Shared, Word};

/// Who registered a handler: it lives until its owner ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    /// The plugin's host context: until the plugin is dropped.
    Context,
    /// The view with this serial: until the view ends.
    View(u64),
}

struct TimerReg {
    id: u64,
    owner: Owner,
    period: Duration,
    next_due: Instant,
    handler: ComPtr<ITimerHandler>,
}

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

    /// Takes out every registration `owner` made. The caller drops them once the tables are free again: a
    /// handler's release may call the plugin, which may call the host.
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

/// Ends `owner`'s registrations and releases their handlers with no borrow held; raises what changed.
pub(crate) fn end_owner(shared: &Shared, tables: &RefCell<Tables>, owner: Owner) {
    let removed = tables.borrow_mut().end(owner);
    raise(shared, removed.changed());
    drop(removed);
}

/// Releases every registration of the instance.
pub(crate) fn end_all(shared: &Shared, tables: &RefCell<Tables>) {
    let removed = tables.borrow_mut().clear();
    raise(shared, removed.changed());
    drop(removed);
}

/// What a face of the run loop holds: the tables, and who it registers for.
pub(crate) struct Registrar {
    pub(crate) tables: Rc<RefCell<Tables>>,
    pub(crate) owner: Owner,
}

/// The cell a run loop face keeps its registrar in.
pub(crate) type Cell = MainCell<Option<Registrar>>;

fn raise(shared: &Shared, changed: Changed) {
    if !changed.is_empty() && shared.raise_bits(Word::Changed, changed.bits()) {
        shared.notify();
    }
}

/// `registerTimer`.
///
/// # Safety
///
/// `handler` is null or the plugin's valid `ITimerHandler`.
pub(crate) unsafe fn register_timer(
    shared: &Shared,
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
    let answer = cell.with(shared, |registrar| {
        let Some(registrar) = registrar else {
            return kNotImplemented;
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            shared.refuse_borrowed();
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
        raise(shared, Changed::TIMERS);
    }
    answer
}

/// `unregisterTimer`.
///
/// # Safety
///
/// `handler` is null or the plugin's valid `ITimerHandler`.
pub(crate) unsafe fn unregister_timer(
    shared: &Shared,
    cell: &Cell,
    handler: *mut ITimerHandler,
) -> tresult {
    if handler.is_null() {
        return kInvalidArgument;
    }
    // The handlers go out of the cell and the tables before they are released: a release may call the host.
    let removed = cell.with(shared, |registrar| {
        let Some(registrar) = registrar else {
            return Err(kNotImplemented);
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            shared.refuse_borrowed();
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
                raise(shared, Changed::TIMERS);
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
    shared: &Shared,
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
    let answer = cell.with(shared, |registrar| {
        let Some(registrar) = registrar else {
            return kNotImplemented;
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            shared.refuse_borrowed();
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
        raise(shared, Changed::FDS);
    }
    answer
}

/// `unregisterEventHandler`: every descriptor of the handler.
///
/// # Safety
///
/// `handler` is null or the plugin's valid `IEventHandler`.
pub(crate) unsafe fn unregister_fd(
    shared: &Shared,
    cell: &Cell,
    handler: *mut IEventHandler,
) -> tresult {
    if handler.is_null() {
        return kInvalidArgument;
    }
    let removed = cell.with(shared, |registrar| {
        let Some(registrar) = registrar else {
            return Err(kNotImplemented);
        };
        let Ok(mut tables) = registrar.tables.try_borrow_mut() else {
            shared.refuse_borrowed();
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
                raise(shared, Changed::FDS);
                kResultOk
            } else {
                kResultFalse
            }
        }
        Some(Err(refusal)) => refusal,
        None => kResultFalse,
    }
}

/// A periodic timer a plugin registered.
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

/// The timers a plugin registered, in registration order: a guard over the tables.
///
/// While it lives, the plugin's registration calls are refused and counted in
/// [`Plugin::refused_while_borrowed`](crate::plugin::Plugin::refused_while_borrowed). It is `!Send`.
pub struct Timers<'a>(Ref<'a, Tables>);

impl Timers<'_> {
    /// The timers.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = Timer> + '_ {
        self.0.timers.iter().map(|t| Timer {
            id: t.id,
            period: t.period,
            next_due: t.next_due,
        })
    }

    /// How many timers there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.timers.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.timers.is_empty()
    }
}

impl fmt::Debug for Timers<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The descriptors a plugin registered, in registration order: a guard over the tables.
///
/// One item for each registration, so a descriptor registered for two handlers appears twice. While the guard
/// lives, the plugin's registration calls are refused and counted in
/// [`Plugin::refused_while_borrowed`](crate::plugin::Plugin::refused_while_borrowed). It is `!Send`.
pub struct Fds<'a>(Ref<'a, Tables>);

impl Fds<'_> {
    /// The descriptors.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = RawFd> + '_ {
        self.0.fds.iter().map(|f| f.fd)
    }

    /// How many registrations there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.fds.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.fds.is_empty()
    }
}

impl fmt::Debug for Fds<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// The run loop of a plugin, driven by the app: taken with [`Plugin::run_loop`](crate::plugin::Plugin::run_loop).
/// The module docs are the guide.
///
/// It is `!Send`: the registrations stay on the main thread.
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

    /// When the earliest timer is due, `None` when there is none.
    #[must_use]
    pub fn deadline(&self) -> Option<Instant> {
        self.tables.borrow().timers.iter().map(|t| t.next_due).min()
    }

    /// The timers, as a guard (see [`Timers`]).
    #[must_use]
    pub fn timers(&self) -> Timers<'_> {
        Timers(self.tables.borrow())
    }

    /// The descriptors, as a guard (see [`Fds`]).
    #[must_use]
    pub fn fds(&self) -> Fds<'_> {
        Fds(self.tables.borrow())
    }

    /// Calls `ITimerHandler::onTimer` of every timer due at `now` (`[main-thread]`), and answers how many it
    /// called. A timer is called once, and is next due at `now` plus its period. A handler that a callback of
    /// this pass unregistered is not called.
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

    /// Calls `IEventHandler::onFDIsSet(fd)` of every handler registered for `fd` (`[main-thread]`), and
    /// answers how many it called; 0 when `fd` is not registered.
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
