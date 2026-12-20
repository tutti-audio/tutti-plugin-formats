//! The Linux run loop client: four slots, each with a timer handler and an event handler of the plugin, a
//! socket pair for the event handler, and the run loop each registration went through. Linux only.
//!
//! The plugin holds a reference to a handler while it is registered (and, under
//! `view_fault::RL_TIMER_UNREGISTER_SELF`, until `removed`); it never holds its lock across a call into the
//! host, because the host may call a handler from inside a registration.

use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::sync::PoisonError;

use tutti_vst3_sys::Steinberg::Linux::{
    IEventHandler, IEventHandlerTrait, IRunLoop, IRunLoopTrait, ITimerHandler, ITimerHandlerTrait,
};
use tutti_vst3_sys::Steinberg::{FUnknown, kInvalidArgument, kNoInterface, kResultOk, tresult};
use tutti_vst3_sys::{Class, ComPtr, Interface};

use crate::com::{Held, Obj, bytes_tuid, create, raw_query, raw_release};
use crate::object::host_get;
use crate::record::{kind, push};
use crate::view::{Alive, Out, fault, frame, out, view_call, view_fault};

const SLOTS: usize = 4;

struct Slot {
    timer: Option<Held<ITimerHandler>>,
    event: Option<Held<IEventHandler>>,
    /// The run loop and its source the timer was registered with.
    timer_loop: Option<(Held<IRunLoop>, i64)>,
    fd_loop: Option<(Held<IRunLoop>, i64)>,
    timer_on: bool,
    fd_on: bool,
    /// The registered end and its peer.
    pair: Option<(UnixStream, UnixStream)>,
}

impl Slot {
    const NEW: Slot = Slot {
        timer: None,
        event: None,
        timer_loop: None,
        fd_loop: None,
        timer_on: false,
        fd_on: false,
        pair: None,
    };
}

static STATE: Mutex<[Slot; SLOTS]> = Mutex::new([const { Slot::NEW }; SLOTS]);

fn state() -> std::sync::MutexGuard<'static, [Slot; SLOTS]> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

struct TimerH {
    slot: usize,
    _alive: Alive,
}

impl Class for TimerH {
    type Interfaces = (ITimerHandler,);
}

impl Obj for TimerH {}

impl ITimerHandlerTrait for TimerH {
    unsafe fn onTimer(&self) {
        on_timer(self.slot);
    }
}

struct EventH {
    slot: usize,
    _alive: Alive,
}

impl Class for EventH {
    type Interfaces = (IEventHandler,);
}

impl Obj for EventH {}

impl IEventHandlerTrait for EventH {
    unsafe fn onFDIsSet(&self, fd: i32) {
        on_fd(self.slot, fd);
    }
}

fn rec(op: i64, slot: i64, source: i64, x: f64, r: tresult) {
    push(kind::VIEW_RUN_LOOP, op, slot, source, x, f64::from(r));
}

/// The component's release (`Comp::drop`) under [`view_fault::RL_REGISTER_ON_RELEASE`]: asks the host
/// context's run loop for a timer, records the answer and keeps nothing.
pub(crate) fn register_on_release() {
    let Some(host) = RELEASE_HOST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };
    // SAFETY: the plugin's own reference keeps the host context alive.
    unsafe {
        let Some(rl) = host.0.cast::<IRunLoop>() else {
            return;
        };
        let r = register_timer(0, 20, 1, &rl);
        if r == kResultOk {
            unregister_timer(0, &rl, 1, false);
        }
    }
}

/// The host context kept past `terminate` for [`register_on_release`] (the slots are cleared there).
static RELEASE_HOST: Mutex<Option<Held<FUnknown>>> = Mutex::new(None);

/// `terminate` under [`view_fault::RL_REGISTER_ON_RELEASE`]: keeps a reference to the host context.
pub(crate) fn keep_host_for_release() {
    if fault(view_fault::RL_REGISTER_ON_RELEASE)
        && let Some(host) = host_get()
    {
        *RELEASE_HOST.lock().unwrap_or_else(PoisonError::into_inner) = Some(Held(host));
    }
}

/// The slot's timer handler, made if it is not there.
unsafe fn ensure_timer(slot: usize) -> *mut ITimerHandler {
    let mut g = state();
    if g[slot].timer.is_none() {
        let p = create(TimerH {
            slot,
            _alive: Alive::new(),
        }) as *mut ITimerHandler;
        g[slot].timer = ComPtr::from_raw(p).map(Held);
    }
    g[slot]
        .timer
        .as_ref()
        .map_or(std::ptr::null_mut(), |h| h.0.as_ptr())
}

/// The slot's event handler and the descriptor of its pair's registered end, made if not there.
unsafe fn ensure_event(slot: usize) -> (*mut IEventHandler, i32) {
    let mut g = state();
    if g[slot].event.is_none() {
        let p = create(EventH {
            slot,
            _alive: Alive::new(),
        }) as *mut IEventHandler;
        g[slot].event = ComPtr::from_raw(p).map(Held);
    }
    if g[slot].pair.is_none()
        && let Ok((a, b)) = UnixStream::pair()
    {
        // A handler reads one byte if it is there; it never waits.
        let _ = a.set_nonblocking(true);
        g[slot].pair = Some((a, b));
    }
    let fd = g[slot].pair.as_ref().map_or(-1, |(a, _)| a.as_raw_fd());
    let p = g[slot]
        .event
        .as_ref()
        .map_or(std::ptr::null_mut(), |h| h.0.as_ptr());
    (p, fd)
}

fn timer_loop_of(slot: usize) -> Option<(ComPtr<IRunLoop>, i64)> {
    let g = state();
    let s = &g[slot];
    if !s.timer_on {
        return None;
    }
    s.timer_loop.as_ref().map(|(l, src)| (l.0.clone(), *src))
}

unsafe fn register_timer(slot: usize, ms: i64, source: i64, rl: &ComPtr<IRunLoop>) -> tresult {
    let p = ensure_timer(slot);
    let r = rl.registerTimer(p, ms as u64);
    rec(1, slot as i64, source, ms as f64, r);
    if r == kResultOk {
        let old = {
            let mut g = state();
            g[slot].timer_on = true;
            g[slot].timer_loop.replace((Held(rl.clone()), source))
        };
        drop(old);
    }
    r
}

/// Unregisters the slot's timer; the plugin's reference to the handler is dropped after the call unless
/// `keep_ref` (the handler is running).
unsafe fn unregister_timer(
    slot: usize,
    rl: &ComPtr<IRunLoop>,
    source: i64,
    keep_ref: bool,
) -> tresult {
    let p = ensure_timer(slot);
    let r = rl.unregisterTimer(p);
    rec(2, slot as i64, source, 0.0, r);
    let (old_loop, old_timer) = {
        let mut g = state();
        g[slot].timer_on = false;
        (
            g[slot].timer_loop.take(),
            if keep_ref { None } else { g[slot].timer.take() },
        )
    };
    drop(old_loop);
    drop(old_timer);
    r
}

unsafe fn register_fd(slot: usize, source: i64, rl: &ComPtr<IRunLoop>) -> (tresult, i32) {
    let (p, fd) = ensure_event(slot);
    let r = rl.registerEventHandler(p, fd);
    rec(3, slot as i64, source, f64::from(fd), r);
    if r == kResultOk {
        let old = {
            let mut g = state();
            g[slot].fd_on = true;
            g[slot].fd_loop.replace((Held(rl.clone()), source))
        };
        drop(old);
    }
    (r, fd)
}

unsafe fn unregister_fd(slot: usize, source: i64, rl: &ComPtr<IRunLoop>) -> (tresult, i32) {
    let (p, fd) = ensure_event(slot);
    let r = rl.unregisterEventHandler(p);
    rec(4, slot as i64, source, f64::from(fd), r);
    let (old_loop, old_event) = {
        let mut g = state();
        g[slot].fd_on = false;
        (g[slot].fd_loop.take(), g[slot].event.take())
    };
    drop(old_loop);
    drop(old_event);
    (r, fd)
}

unsafe fn on_timer(slot: usize) {
    push(kind::VIEW_TIMER, slot as i64, 0, 0, 0.0, 0.0);
    let own = timer_loop_of(slot);
    if fault(view_fault::RL_TIMER_UNREGISTER_SELF)
        && let Some((rl, src)) = &own
    {
        unregister_timer(slot, rl, *src, true);
    }
    if slot == 0
        && fault(view_fault::RL_TIMER_UNREGISTER_OTHER)
        && let Some((rl, src)) = timer_loop_of(1)
    {
        unregister_timer(1, &rl, src, false);
    }
    if slot == 0
        && fault(view_fault::RL_TIMER_REGISTER_IN_CALLBACK)
        && let (Some((rl, src)), None) = (&own, timer_loop_of(2))
    {
        register_timer(2, 10, *src, rl);
    }
}

unsafe fn on_fd(slot: usize, fd: i32) {
    let read = {
        let mut g = state();
        match g[slot].pair.as_mut() {
            Some((a, _)) => {
                let mut byte = [0u8; 1];
                matches!((&*a).read(&mut byte), Ok(1))
            }
            None => false,
        }
    };
    push(
        kind::VIEW_FD,
        slot as i64,
        i64::from(fd),
        i64::from(read),
        0.0,
        0.0,
    );
    if slot == 0 && fault(view_fault::RL_FD_UNREGISTER_TIMERS) {
        for s in 0..2 {
            if let Some((rl, src)) = timer_loop_of(s) {
                unregister_timer(s, &rl, src, false);
            }
        }
    }
}

/// `removed`: unregisters what the view registered (unless `RL_KEEP_ON_REMOVED`) and drops the plugin's own
/// references to the handlers (and, when it unregistered, closes the socket pairs).
pub(crate) unsafe fn on_removed() {
    let keep = fault(view_fault::RL_KEEP_ON_REMOVED);
    for slot in 0..SLOTS {
        if !keep {
            if let Some((rl, src)) = timer_loop_of(slot) {
                unregister_timer(slot, &rl, src, false);
            }
            let fd_loop = {
                let g = state();
                let s = &g[slot];
                if s.fd_on {
                    s.fd_loop.as_ref().map(|(l, src)| (l.0.clone(), *src))
                } else {
                    None
                }
            };
            if let Some((rl, src)) = fd_loop {
                unregister_fd(slot, src, &rl);
            }
        }
        let old = {
            let mut g = state();
            let s = &mut g[slot];
            s.timer_on = false;
            s.fd_on = false;
            (
                s.timer.take(),
                s.event.take(),
                s.timer_loop.take(),
                s.fd_loop.take(),
                if keep { None } else { s.pair.take() },
            )
        };
        drop(old);
    }
}

/// The run loop of `source`: 0 the kept frame, 1 the host context.
unsafe fn source_loop(source: i64) -> Result<ComPtr<IRunLoop>, i32> {
    match source {
        0 => frame()
            .ok_or(view_call::NO_FRAME)?
            .cast::<IRunLoop>()
            .ok_or(kNoInterface),
        1 => host_get()
            .ok_or(view_call::NO_HOST)?
            .cast::<IRunLoop>()
            .ok_or(kNoInterface),
        _ => Err(view_call::BAD_KIND),
    }
}

/// The run loop calls; see [`view_call`].
pub(crate) unsafe fn run_loop_call(kind_: u32, a: i64, b: i64, c: i64) -> Out {
    use view_call as k;
    if kind_ == k::RL_QUERY {
        let frame_ref = frame();
        let host_ref = host_get();
        let target: *mut FUnknown = match b {
            0 => match &frame_ref {
                Some(f) => f.as_ptr() as *mut FUnknown,
                None => return out(k::NO_FRAME),
            },
            1 => match &host_ref {
                Some(h) => h.as_ptr(),
                None => return out(k::NO_HOST),
            },
            _ => return out(k::BAD_KIND),
        };
        let q = raw_query(target, &bytes_tuid(IRunLoop::IID));
        let got = q.result == kResultOk && !q.ptr.is_null() && q.ptr as usize != 1;
        if got {
            raw_release(q.ptr);
        }
        rec(0, -1, b, 0.0, q.result);
        return Out {
            r: q.result,
            c: i64::from(got),
            x: f64::from(u8::from(q.null)),
            y: b as f64,
        };
    }
    if !(0..SLOTS as i64).contains(&c) {
        return out(k::BAD_KIND);
    }
    let slot = c as usize;
    if kind_ == k::RL_FD_WRITE {
        let mut g = state();
        let wrote = match g[slot].pair.as_mut() {
            Some((_, peer)) => (&*peer).write_all(&[1]).is_ok(),
            None => false,
        };
        return Out {
            r: if wrote { kResultOk } else { kInvalidArgument },
            c,
            x: f64::from(u8::from(wrote)),
            y: 0.0,
        };
    }
    let rl = match source_loop(b) {
        Ok(rl) => rl,
        Err(code) => return out(code),
    };
    match kind_ {
        k::RL_REGISTER_TIMER => Out {
            r: register_timer(slot, a, b, &rl),
            c,
            x: a as f64,
            y: b as f64,
        },
        k::RL_UNREGISTER_TIMER => Out {
            r: unregister_timer(slot, &rl, b, false),
            c,
            x: 0.0,
            y: b as f64,
        },
        k::RL_REGISTER_FD => {
            let (r, fd) = register_fd(slot, b, &rl);
            Out {
                r,
                c,
                x: f64::from(fd),
                y: b as f64,
            }
        }
        k::RL_UNREGISTER_FD => {
            let (r, fd) = unregister_fd(slot, b, &rl);
            Out {
                r,
                c,
                x: f64::from(fd),
                y: b as f64,
            }
        }
        _ => out(k::BAD_KIND),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::{OBJECTS_ALIVE, call_view, set_exts, set_faults, view_ext};
    use std::sync::atomic::Ordering;
    use tutti_vst3_sys::ComRef;
    use tutti_vst3_sys::Steinberg::{
        IPlugFrame, IPlugFrameTrait, IPlugView, IPlugViewTrait, ViewRect,
    };

    /// A host frame that is also a run loop and keeps (with its own references) what is registered.
    struct Frame {
        timers: Mutex<Vec<Held<ITimerHandler>>>,
        events: Mutex<Vec<Held<IEventHandler>>>,
    }

    impl Class for Frame {
        type Interfaces = (IPlugFrame, IRunLoop);
    }
    impl Obj for Frame {}
    impl IPlugFrameTrait for Frame {
        unsafe fn resizeView(&self, _: *mut IPlugView, _: *mut ViewRect) -> tresult {
            kResultOk
        }
    }
    impl IRunLoopTrait for Frame {
        unsafe fn registerEventHandler(&self, h: *mut IEventHandler, _fd: i32) -> tresult {
            let held = Held(ComRef::from_raw(h).unwrap().to_com_ptr());
            self.events.lock().unwrap().push(held);
            kResultOk
        }
        unsafe fn unregisterEventHandler(&self, h: *mut IEventHandler) -> tresult {
            self.events.lock().unwrap().retain(|e| e.0.as_ptr() != h);
            kResultOk
        }
        unsafe fn registerTimer(&self, h: *mut ITimerHandler, _ms: u64) -> tresult {
            let held = Held(ComRef::from_raw(h).unwrap().to_com_ptr());
            self.timers.lock().unwrap().push(held);
            kResultOk
        }
        unsafe fn unregisterTimer(&self, h: *mut ITimerHandler) -> tresult {
            self.timers.lock().unwrap().retain(|t| t.0.as_ptr() != h);
            kResultOk
        }
    }

    fn call(k: u32, a: i64, b: i64, c: i64) -> i32 {
        // SAFETY: the view calls take no pointers but the null out record.
        unsafe { call_view(k, a, b, c, std::ptr::null_mut()) }
    }

    fn alive() -> u32 {
        OBJECTS_ALIVE.load(Ordering::SeqCst)
    }

    /// Makes a view with a frame, registers a timer (slot 1) and an fd (slot 2) through the frame's run loop.
    unsafe fn setup() -> (ComPtr<IPlugView>, ComPtr<IPlugFrame>) {
        set_exts(view_ext::VIEW);
        let frame = ComPtr::from_raw(create(Frame {
            timers: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
        }) as *mut IPlugFrame)
        .unwrap();
        let view = ComPtr::from_raw(crate::view::create(c"editor".as_ptr())).unwrap();
        view.setFrame(frame.as_ptr());
        assert_eq!(call(view_call::RL_REGISTER_TIMER, 20, 0, 1), kResultOk);
        assert_eq!(call(view_call::RL_REGISTER_FD, 0, 0, 2), kResultOk);
        assert_eq!(call(view_call::RL_FD_WRITE, 0, 0, 2), kResultOk);
        assert_eq!(alive(), 3);
        (view, frame)
    }

    #[test]
    fn removed_unregisters_and_the_host_lets_the_handlers_go() {
        // SAFETY: the plugin's own objects and a frame made here, called from this thread.
        unsafe {
            let (view, frame) = setup();
            view.removed();
            assert_eq!(alive(), 1);
            assert_eq!(
                call(view_call::RL_REGISTER_TIMER, 20, 7, 1),
                view_call::BAD_KIND
            );
            assert_eq!(call(view_call::RL_FD_WRITE, 0, 0, 2), kInvalidArgument);
            view.setFrame(std::ptr::null_mut());
            drop(frame);
            drop(view);
            assert_eq!(alive(), 0);
        }
    }

    #[test]
    fn a_kept_registration_is_the_hosts_to_release() {
        // SAFETY: as above.
        unsafe {
            let (view, frame) = setup();
            set_faults(view_fault::RL_KEEP_ON_REMOVED);
            view.removed();
            // The plugin let go of its references; the frame's run loop still holds both handlers.
            assert_eq!(alive(), 3);
            view.setFrame(std::ptr::null_mut());
            drop(frame);
            drop(view);
            assert_eq!(alive(), 0);
        }
    }
}
