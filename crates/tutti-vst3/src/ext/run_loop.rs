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
/// [`Counts::busy_calls`](crate::Counts::busy_calls). It is `!Send`.
pub struct Timers<'a>(Ref<'a, Tables>);

impl Timers<'_> {
    /// The timers.
    pub fn iter(&self) -> TimerIter<'_> {
        TimerIter(self.0.timers.iter())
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

impl<'g> IntoIterator for &'g Timers<'_> {
    type Item = Timer;
    type IntoIter = TimerIter<'g>;

    fn into_iter(self) -> TimerIter<'g> {
        self.iter()
    }
}

/// The timers of a [`Timers`] guard, in registration order.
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

/// The descriptors a plugin registered, in registration order: a guard over the tables.
///
/// One item for each registration, so a descriptor registered for two handlers appears twice. While the guard
/// lives, the plugin's registration calls are refused and counted in
/// [`Counts::busy_calls`](crate::Counts::busy_calls). It is `!Send`.
pub struct Fds<'a>(Ref<'a, Tables>);

impl Fds<'_> {
    /// The descriptors.
    pub fn iter(&self) -> FdIter<'_> {
        FdIter(self.0.fds.iter())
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

impl<'g> IntoIterator for &'g Fds<'_> {
    type Item = RawFd;
    type IntoIter = FdIter<'g>;

    fn into_iter(self) -> FdIter<'g> {
        self.iter()
    }
}

/// The descriptors of a [`Fds`] guard, in registration order.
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

/// The run loop of a plugin, driven by the app: taken with [`Plugin::run_loop`](crate::Plugin::run_loop).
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
