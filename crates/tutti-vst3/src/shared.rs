//! Private: the `Sync` part of one plugin instance's host, shared by the `Plugin`, its `Processor` and the
//! host objects the plugin holds.
//!
//! It holds the app's `notify` closure (called from any thread that raises a notice, under the panic guard)
//! and no trait object. When a `Processor` is the last holder, dropping it frees the activation and, with it,
//! that closure, on the thread that drops the `Processor`: the app drops a `Processor` off the audio thread.

use std::mem;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadId;
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::{PanicCounter, Payload};
use tutti_rt_scope::RealtimeScope;
use tutti_units::Losses;

use crate::callbacks::MainState;
use crate::ext::gui::ViewRect;
use crate::host::{Changed, Notices, Notify, RestartFlags};
use crate::id::UnitId;
use crate::notifier::Notifier;
use crate::parking::Lot;
use crate::plugin::InstanceId;
use crate::role_token::{HolderToken, VIA_ENTER};
use crate::thread_id;

/// The words of the notice carrier.
#[derive(Clone, Copy)]
pub(crate) enum Word {
    Changed = 0,
    Restart = 1,
    /// The latest `notifyUnitSelection`, stored as the id plus one (0 is none).
    Unit = 2,
    /// A size an editor asked for off the main thread is waiting in `Shared::view_resize`.
    Resize = 3,
}

const WORDS: usize = 4;

/// What [`Shared::realtime_totals`] reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RealtimeTotals {
    pub(crate) wrong_thread_calls: u64,
    pub(crate) panics: u64,
    pub(crate) view_resizes_lost: Losses,
}

/// Panic payloads kept for the control side to drop: a caught payload is never freed where it was caught on
/// a realtime thread.
const RING: usize = 4;

pub(crate) struct Shared {
    pub(crate) id: InstanceId,
    pub(crate) main: MainThreadId,
    notify: Option<Notify>,
    notifier: Notifier<WORDS>,
    /// The latest size an editor asked for off the main thread (`resizeView`): the writer sets it, then raises
    /// `Word::Resize`; the app takes the word, then the value. The lock is held for one copy of a `ViewRect`.
    view_resize: Mutex<Option<ViewRect>>,
    holder: HolderToken,
    /// Whether the thread that holds the role through `Plugin::enter_on_main_thread` (the plugin's own thread) is inside
    /// one of the `AudioThread`'s calls into the plugin. Read only on that thread.
    audio_call: AtomicBool,
    guard: PanicCounter<u64>,
    panics: SharedCounter<u64>,
    /// Whether a call the plugin's bind point ends has reached the plugin: set by those calls, never cleared,
    /// read only by `Plugin::set_bound_value`.
    bind_closed: AtomicBool,
    /// Whether an activation is live (between `activate` and `deactivate`): only then is there a processor
    /// to read the realtime counts, so only then does a realtime thread's event count there.
    processor_live: AtomicBool,
    /// The same two counts for what happened on a realtime thread: the processor's side.
    guard_realtime: PanicCounter<u64>,
    panics_realtime: SharedCounter<u64>,
    pub(crate) commands_lost: SharedCounter<Losses>,
    /// Menus and menu items the binding refused at its caps, and host items cut to them.
    pub(crate) menus_lost: SharedCounter<Losses>,
    pub(crate) edits_lost: SharedCounter<Losses>,
    misthreaded: SharedCounter<u64>,
    misthreaded_realtime: SharedCounter<u64>,
    /// `resizeView` requests dropped because the cell was held (off the realtime threads, and on them).
    view_resizes_lost: SharedCounter<Losses>,
    view_resizes_lost_realtime: SharedCounter<Losses>,
    /// Data-exchange calls the binding declined though they were well formed.
    pub(crate) refused_data: SharedCounter<u64>,
    /// Data-exchange calls that broke the header.
    pub(crate) malformed_data: SharedCounter<u64>,
    /// `lockBlock` calls that found every block taken.
    pub(crate) data_full: SharedCounter<Losses>,
    lot: Arc<Lot>,
    /// What the component handler was called with on other threads of the plugin's, until the main thread's next drain.
    elsewhere: Mutex<Vec<Elsewhere>>,
    borrowed: SharedCounter<u64>,
    ring: [Mutex<Option<Payload>>; RING],
}

/// A call of the component handler's from another thread, as the main thread makes it.
pub(crate) type Elsewhere = Box<dyn FnOnce(&Shared, &mut MainState) + Send>;

/// The most calls that wait for the main thread: far past what a plugin makes between two drains.
const ELSEWHERE: usize = 4096;

impl Shared {
    pub(crate) fn new(id: InstanceId, main: MainThreadId, notify: Option<Notify>) -> Self {
        let panics = SharedCounter::new();
        let panics_realtime = SharedCounter::new();
        Self {
            id,
            main,
            notify,
            notifier: Notifier::new(),
            view_resize: Mutex::new_initialized(None),
            holder: HolderToken::new(),
            audio_call: AtomicBool::new(false),
            bind_closed: AtomicBool::new(false),
            processor_live: AtomicBool::new(false),
            commands_lost: SharedCounter::new(),
            menus_lost: SharedCounter::new(),
            edits_lost: SharedCounter::new(),
            misthreaded: SharedCounter::new(),
            misthreaded_realtime: SharedCounter::new(),
            view_resizes_lost: SharedCounter::new(),
            view_resizes_lost_realtime: SharedCounter::new(),
            refused_data: SharedCounter::new(),
            malformed_data: SharedCounter::new(),
            data_full: SharedCounter::new(),
            lot: Arc::new(Lot::new()),
            elsewhere: Mutex::new_initialized(Vec::new()),
            borrowed: SharedCounter::new(),
            guard: PanicCounter::new(panics.clone()),
            panics,
            guard_realtime: PanicCounter::new(panics_realtime.clone()),
            panics_realtime,
            ring: std::array::from_fn(|_| Mutex::new_initialized(None)),
        }
    }

    /// Runs `body` (a callback the plugin made) under the panic guard: a panic is counted, its payload is
    /// parked for the control side, and `refusal` is answered.
    pub(crate) fn guarded<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        let guard = if self.counts_as_realtime() {
            &self.guard_realtime
        } else {
            &self.guard
        };
        match guard.run(body) {
            Ok(r) => r,
            Err(payload) => {
                self.dispose(payload);
                refusal
            }
        }
    }

    fn dispose(&self, payload: Payload) {
        if !self.is_realtime() {
            drop(payload);
            return;
        }
        let mut payload = Some(payload);
        for slot in &self.ring {
            if let Some(mut held) = slot.try_lock()
                && held.is_none()
            {
                *held = payload.take();
                return;
            }
        }
        // The ring is full: leaking one payload is the price of never freeing here.
        mem::forget(payload);
    }

    /// Drops the payloads parked by callbacks that ran on a realtime thread. Control side only.
    pub(crate) fn drain_panics(&self) {
        for slot in &self.ring {
            let taken = slot.lock().take();
            drop(taken);
        }
    }

    /// Wakes the app: calls its `notify` closure under the guard.
    pub(crate) fn notify(&self) {
        if let Some(notify) = &self.notify {
            self.guarded((), || notify(self.id));
        }
    }

    /// The panics of callbacks that ran off the realtime threads.
    pub(crate) fn panicked(&self) -> u64 {
        self.panics.get()
    }

    /// The panics of callbacks that ran on a realtime thread.
    pub(crate) fn panicked_realtime(&self) -> u64 {
        self.panics_realtime.get()
    }

    pub(crate) fn count_panic(&self) {
        if self.counts_as_realtime() {
            self.panics_realtime.add(1);
        } else {
            self.panics.add(1);
        }
    }

    pub(crate) fn lot(&self) -> &Arc<Lot> {
        &self.lot
    }

    pub(crate) fn parked_objects(&self) -> u64 {
        self.lot.len() as u64
    }

    /// The calls refused for their thread that came from a thread that is not realtime.
    pub(crate) fn misthreaded(&self) -> u64 {
        self.misthreaded.get()
    }

    /// The realtime side's running totals: refused calls, panics, lost resize requests.
    pub(crate) fn realtime_totals(&self) -> RealtimeTotals {
        RealtimeTotals {
            wrong_thread_calls: self.misthreaded_realtime(),
            panics: self.panicked_realtime(),
            view_resizes_lost: self.view_resizes_lost_realtime(),
        }
    }

    /// The resize requests dropped because the cell was held, off the realtime threads.
    pub(crate) fn view_resizes_lost(&self) -> Losses {
        self.view_resizes_lost.get()
    }

    /// The resize requests dropped because the cell was held, on a realtime thread.
    pub(crate) fn view_resizes_lost_realtime(&self) -> Losses {
        self.view_resizes_lost_realtime.get()
    }

    /// The calls refused for their thread that came from a realtime thread.
    pub(crate) fn misthreaded_realtime(&self) -> u64 {
        self.misthreaded_realtime.get()
    }

    pub(crate) fn refused_while_borrowed(&self) -> u64 {
        self.borrowed.get()
    }

    /// Counts a call refused because the app holds the state it needs, or because it is re-entrant.
    pub(crate) fn refuse_borrowed(&self) {
        self.borrowed.add(1);
    }

    /// Leaves `call` for the main thread's next drain; `false`, counted as a lost command, when [`ELSEWHERE`] wait.
    /// Not for a realtime thread: it locks and allocates.
    pub(crate) fn leave(&self, call: Elsewhere) -> bool {
        let mut calls = self.elsewhere.lock();
        if calls.len() >= ELSEWHERE {
            self.commands_lost.add(Losses::lost(1));
            return false;
        }
        calls.push(call);
        true
    }

    /// The calls left since the last take, in order.
    pub(crate) fn take_elsewhere(&self) -> Vec<Elsewhere> {
        std::mem::take(&mut *self.elsewhere.lock())
    }

    /// Counts a call from the wrong thread.
    pub(crate) fn refuse_thread(&self) {
        if self.counts_as_realtime() {
            self.misthreaded_realtime.add(1);
        } else {
            self.misthreaded.add(1);
        }
    }

    /// Whether the app should be woken after a raise, whatever thread raised it: only the first raise since
    /// the last drain (`take_notices`, `host_events` or `take_edits`).
    pub(crate) fn wake_due(&self) -> bool {
        self.notifier.wake_due()
    }

    /// Wakes the app, once a drain.
    pub(crate) fn wake(&self) {
        if self.wake_due() {
            self.notify();
        }
    }

    /// Starts a drain: the next raise wakes the app again.
    pub(crate) fn begin_drain(&self) {
        self.notifier.begin_take();
    }

    /// ORs `bits` into `word`; whether a wake is due.
    pub(crate) fn raise_bits(&self, word: Word, bits: u32) -> bool {
        if bits == 0 {
            return false;
        }
        self.notifier.or_bits(word as usize, bits);
        self.wake_due()
    }

    /// Stores the latest unit selection; whether a wake is due.
    pub(crate) fn store_unit(&self, unit: UnitId) -> bool {
        // The word holds the id plus one: 0 is "no selection".
        self.notifier
            .store_word(Word::Unit as usize, unit.get() as u32 + 1);
        self.wake_due()
    }

    /// Stores the size an editor asked for off the main thread, the latest replacing an earlier one; whether a
    /// wake is due. It never waits: when the cell is held (the app is taking it, or another thread is storing)
    /// the request is dropped and counted.
    pub(crate) fn store_view_resize(&self, rect: ViewRect) -> bool {
        let Some(mut cell) = self.view_resize.try_lock() else {
            let lost = if self.counts_as_realtime() {
                &self.view_resizes_lost_realtime
            } else {
                &self.view_resizes_lost
            };
            lost.add(Losses::lost(1));
            return false;
        };
        *cell = Some(rect);
        drop(cell);
        self.notifier.store_word(Word::Resize as usize, 1);
        self.wake_due()
    }

    /// Forgets a size asked for by a view that has now ended.
    pub(crate) fn forget_view_resize(&self) {
        self.notifier.take_word(Word::Resize as usize);
        self.view_resize.lock().take();
    }

    pub(crate) fn take_notices(&self) -> Notices {
        self.begin_drain();
        let word = |w: Word| self.notifier.take_word(w as usize);
        Notices {
            restart: RestartFlags::from_bits_retain(word(Word::Restart)),
            changed: Changed::from_bits_retain(word(Word::Changed)),
            unit: word(Word::Unit)
                .checked_sub(1)
                .and_then(|id| UnitId::new(id as i32)),
            view_resize: (word(Word::Resize) != 0)
                .then(|| self.view_resize.lock().take())
                .flatten(),
        }
    }

    /// Records that the calling thread holds the audio-thread role.
    pub(crate) fn hold(&self, via_enter: bool) {
        self.holder.hold(thread_id::current(), via_enter);
    }

    pub(crate) fn release(&self) {
        self.holder.release();
    }

    fn holder_is_here(&self) -> Option<usize> {
        self.holder.held_by(thread_id::current())
    }

    /// Whether the calling thread holds the audio-thread role, either way: `is_audio_thread`. The plugin's own
    /// thread holds it through `enter_on_main_thread` for as long as the `AudioThread` lives (an offline thread is both
    /// the main and the audio thread), so a main-thread call (`is_main_context`) is not an audio call.
    pub(crate) fn is_audio_thread(&self) -> bool {
        self.holder_is_here().is_some()
    }

    /// Whether the calling thread holds the role through `enter` or `enter_on_main_thread`.
    pub(crate) fn holds_via_enter(&self) -> bool {
        self.holder_is_here() == Some(VIA_ENTER)
    }

    /// Marks the plugin's own thread as inside (or done with) a call of its `enter_on_main_thread` `AudioThread` into
    /// the plugin.
    pub(crate) fn set_audio_call(&self, inside: bool) {
        self.audio_call.store(inside, Ordering::Relaxed);
    }

    /// Whether the calling thread holds the role through `enter`/`enter_on_main_thread` and is inside a call into the
    /// plugin as the audio thread: another thread than the plugin's for as long as it holds the role, the
    /// plugin's own thread only inside the `AudioThread`'s calls.
    pub(crate) fn in_audio_call(&self) -> bool {
        self.holds_via_enter()
            && (!self.main.is_current() || self.audio_call.load(Ordering::Relaxed))
    }

    /// Closes the plugin's bind point: a call that ends it is about to reach the plugin.
    pub(crate) fn close_bind_point(&self) {
        self.bind_closed.store(true, Ordering::Relaxed);
    }

    /// Whether a call that ends the bind point has reached the plugin.
    pub(crate) fn bind_point_closed(&self) -> bool {
        self.bind_closed.load(Ordering::Relaxed)
    }

    /// Marks an activation live or ended.
    pub(crate) fn set_processor_live(&self, live: bool) {
        self.processor_live.store(live, Ordering::Release);
    }

    /// Whether an event on the calling thread is the processor's to count: the thread is realtime and an
    /// activation is live.
    fn counts_as_realtime(&self) -> bool {
        self.processor_live.load(Ordering::Acquire) && self.is_realtime()
    }

    /// Whether the calling thread is realtime: it is the audio thread through `enter` or `enter_on_main_thread`, or runs
    /// inside a realtime scope.
    pub(crate) fn is_realtime(&self) -> bool {
        self.in_audio_call() || RealtimeScope::is_inside()
    }

    /// Whether the calling thread is one of the plugin's own that is not realtime.
    pub(crate) fn is_elsewhere(&self) -> bool {
        !self.main.is_current() && !self.is_realtime()
    }

    /// Whether the calling thread is the host's main thread and not inside an audio call (the plugin's own
    /// thread that runs `process` through `enter_on_main_thread` is refused there, and accepted while the app calls the
    /// plugin's main-thread methods).
    pub(crate) fn is_main_context(&self) -> bool {
        self.main.is_current() && !self.in_audio_call()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Shared {
        // SAFETY: a test thread stands in for the main thread; nothing here needs the real one.
        let main = unsafe { tutti_rt_main_thread::MainThreadMarker::new_unchecked() }.thread();
        Shared::new(InstanceId::next(), main, None)
    }

    #[test]
    fn a_panic_and_a_wrong_thread_call_on_a_realtime_thread_are_the_processors_while_an_activation_is_live()
     {
        let shared = shared();
        // No activation: a realtime thread's event is counted on the plugin's side.
        {
            let _scope = RealtimeScope::enter();
            shared.refuse_thread();
            shared.guarded((), || panic!("a callback of the app"));
        }
        assert_eq!((shared.misthreaded(), shared.panicked()), (1, 1));
        assert_eq!(
            (shared.misthreaded_realtime(), shared.panicked_realtime()),
            (0, 0)
        );
        shared.set_processor_live(true);
        {
            let _scope = RealtimeScope::enter();
            shared.refuse_thread();
            shared.guarded((), || panic!("a callback of the app"));
        }
        assert_eq!(
            (shared.misthreaded_realtime(), shared.panicked_realtime()),
            (1, 1)
        );
        assert_eq!(
            (shared.misthreaded(), shared.panicked()),
            (1, 1),
            "once each"
        );
        // Off the realtime threads the event is the plugin's again.
        shared.refuse_thread();
        assert_eq!(shared.misthreaded(), 2);
        assert_eq!(shared.misthreaded_realtime(), 1);
    }

    #[test]
    fn a_resize_request_while_the_cell_is_held_does_not_wait_and_is_counted() {
        let shared = shared();
        let rect = ViewRect::new(0, 0, 640, 480);
        {
            let _held = shared.view_resize.lock();
            // Held by the app (or another thread): the request is dropped, counted, and nothing waits.
            assert!(!shared.store_view_resize(rect));
            assert_eq!(shared.view_resizes_lost(), Losses::lost(1));
            // On a realtime thread of a live activation it is the processor's count, and nothing waits there either.
            shared.set_processor_live(true);
            let _scope = RealtimeScope::enter();
            assert!(!shared.store_view_resize(rect));
        }
        assert_eq!(shared.view_resizes_lost_realtime(), Losses::lost(1));
        assert_eq!(shared.view_resizes_lost(), Losses::lost(1), "counted once");
        assert_eq!(
            shared.take_notices().view_resize,
            None,
            "nothing was stored"
        );
        // Released, the next request is kept.
        shared.store_view_resize(rect);
        assert_eq!(shared.take_notices().view_resize, Some(rect));
    }
}
