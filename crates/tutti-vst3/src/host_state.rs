//! Private: the `Sync` part of one plugin instance's host, shared by the `Plugin`, its `Processor`
//! and the host objects the plugin holds.
//!
//! It holds the app's `notify` closure (called from any thread that raises a notice, under the
//! panic guard) and no trait object. When a `Processor` is the last holder, dropping it frees the
//! activation and, with it, that closure, on the thread that drops the `Processor`: the app drops a
//! `Processor` off the audio thread.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadId, current_thread_id};
use tutti_rt_metrics::{SharedCounterWriter, shared_counter};
use tutti_rt_panic::{PanicCounter, Payload, PayloadBin};
use tutti_rt_scope::RealtimeScope;
use tutti_units::Losses;

use crate::ext::gui::ViewRect;
use crate::host::{Changed, EditStamp, Notices, Notify, RestartFlags};
use crate::id::UnitId;
use crate::notifier::Notifier;
use crate::parking::Lot;
use crate::plugin::InstanceId;
use crate::role_token::{HolderToken, VIA_ENTER};

/// The words of the notice carrier.
#[derive(Clone, Copy)]
pub(crate) enum Word {
    Changed = 0,
    Restart = 1,
    /// The latest `notifyUnitSelection`, stored as the id plus one (0 is none).
    Unit = 2,
    /// A size an editor asked for off the main thread is waiting in [`PendingNotices`].
    Resize = 3,
}

const WORDS: usize = 4;

/// What [`HostState::realtime_totals`] reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RealtimeTotals {
    pub(crate) wrong_thread_calls: u64,
    pub(crate) panics: u64,
    pub(crate) view_resizes_lost: Losses,
}

pub(crate) struct HostState {
    pub(crate) id: InstanceId,
    notify: Option<Notify>,
    edit_stamp: Option<EditStamp>,
    pub(crate) threads: Threads,
    pub(crate) notices: PendingNotices,
    pub(crate) panics: Panics,
    pub(crate) refused: RefusedCalls,
    pub(crate) lost: LostRequests,
    pub(crate) data_exchange: DataExchangeCounts,
    /// The objects lent to the plugin that are parked, until the module's end.
    pub(crate) lot: Arc<Lot>,
    /// Whether the plugin has been used: set by the calls that use it, never cleared, read only by
    /// `Plugin::keep_until_destroyed`.
    used: AtomicBool,
    /// Set as the plugin's end is done: from then on the app's functions are not called, whatever
    /// the plugin does with an object it kept.
    ended: AtomicBool,
}

impl HostState {
    pub(crate) fn new(
        id: InstanceId,
        main: MainThreadId,
        notify: Option<Notify>,
        edit_stamp: Option<EditStamp>,
    ) -> Self {
        Self {
            id,
            notify,
            edit_stamp,
            threads: Threads::new(main),
            notices: PendingNotices::new(),
            panics: Panics::new(),
            refused: RefusedCalls {
                wrong_thread: PerSide::new(|| shared_counter().0),
                busy: shared_counter().0,
            },
            lost: LostRequests {
                commands: shared_counter().0,
                menus: shared_counter().0,
                edits: shared_counter().0,
            },
            data_exchange: DataExchangeCounts {
                refused: shared_counter().0,
                malformed: shared_counter().0,
                full: shared_counter().0,
            },
            lot: Arc::new(Lot::new()),
            used: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        }
    }

    /// Runs `body` (a callback the plugin made) under the panic guard: a panic is counted, its
    /// payload is kept for the control side or dropped, and `refusal` is answered.
    pub(crate) fn guarded<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        let guard = self.panics.guards.on(self.threads.counts_as_realtime());
        match guard.run(body) {
            Ok(r) => r,
            Err(payload) => {
                self.panics.dispose(payload, self.threads.is_realtime());
                refusal
            }
        }
    }

    /// The plugin's end is done: [`notify`](Self::notify) and [`edit_stamp`](Self::edit_stamp) call
    /// nothing of the app's from here on.
    pub(crate) fn end(&self) {
        self.ended.store(true, Ordering::Release);
    }

    fn ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }

    /// Wakes the app: calls its `notify` closure under the guard, unless the plugin has ended.
    pub(crate) fn notify(&self) {
        if let Some(notify) = &self.notify
            && !self.ended()
        {
            self.guarded((), || notify(self.id));
        }
    }

    /// The stamp of an edit made now: what the app's `edit_stamp` function returns, if it has one.
    pub(crate) fn edit_stamp(&self) -> Option<u64> {
        let stamp = self.edit_stamp.as_ref().filter(|_| !self.ended())?;
        self.guarded(None, || Some(stamp(self.id)))
    }

    /// Counts a call from the wrong thread.
    pub(crate) fn refuse_thread(&self) {
        self.refused
            .wrong_thread
            .on(self.threads.counts_as_realtime())
            .add(1);
    }

    /// The realtime side's running totals: refused calls, panics, lost resize requests.
    pub(crate) fn realtime_totals(&self) -> RealtimeTotals {
        RealtimeTotals {
            wrong_thread_calls: self.refused.wrong_thread.realtime.reader().get(),
            panics: self.panics.counts.realtime.reader().get(),
            view_resizes_lost: self.notices.view_resizes_lost.realtime.reader().get(),
        }
    }

    /// Marks the plugin used: a call that counts as a use is about to reach it.
    pub(crate) fn mark_used(&self) {
        self.used.store(true, Ordering::Relaxed);
    }

    /// Whether a call that counts as a use has reached the plugin.
    pub(crate) fn is_used(&self) -> bool {
        self.used.load(Ordering::Relaxed)
    }
}

/// One thing for each side an event is counted on: the processor's side is what happened on a
/// realtime thread while an activation is live, the other is everything else.
pub(crate) struct PerSide<T> {
    pub(crate) off_realtime: T,
    pub(crate) realtime: T,
}

impl<T> PerSide<T> {
    fn new(make: impl Fn() -> T) -> Self {
        Self {
            off_realtime: make(),
            realtime: make(),
        }
    }

    /// The side of a realtime thread's event, or the other.
    fn on(&self, realtime: bool) -> &T {
        if realtime {
            &self.realtime
        } else {
            &self.off_realtime
        }
    }
}

/// Which threads are which: the plugin's main thread, the holder of the audio-thread role, and
/// whether there is a processor for a realtime thread's events to count against.
pub(crate) struct Threads {
    pub(crate) main: MainThreadId,
    holder: HolderToken,
    /// Whether the thread that holds the role through `Plugin::enter_on_main_thread` (the plugin's
    /// own thread) is inside one of the `AudioThread`'s calls into the plugin. Read only on that
    /// thread.
    audio_call: AtomicBool,
    /// Whether an activation is live (between `activate` and `deactivate`): only then is there a
    /// processor to read the realtime counts, so only then does a realtime thread's event count
    /// there.
    processor_live: AtomicBool,
}

impl Threads {
    fn new(main: MainThreadId) -> Self {
        Self {
            main,
            holder: HolderToken::new(),
            audio_call: AtomicBool::new(false),
            processor_live: AtomicBool::new(false),
        }
    }

    /// Records that the calling thread holds the audio-thread role.
    pub(crate) fn hold(&self, via_enter: bool) {
        self.holder.hold(current_thread_id().get(), via_enter);
    }

    pub(crate) fn release(&self) {
        self.holder.release();
    }

    fn holder_is_here(&self) -> Option<usize> {
        self.holder.held_by(current_thread_id().get())
    }

    /// Whether the calling thread holds the audio-thread role, either way: `is_audio_thread`. The
    /// plugin's own thread holds it through `enter_on_main_thread` for as long as the `AudioThread`
    /// lives (an offline thread is both the main and the audio thread), so a main-thread call
    /// (`is_main_context`) is not an audio call.
    pub(crate) fn is_audio_thread(&self) -> bool {
        self.holder_is_here().is_some()
    }

    /// Whether the calling thread holds the role through `enter` or `enter_on_main_thread`.
    pub(crate) fn holds_via_enter(&self) -> bool {
        self.holder_is_here() == Some(VIA_ENTER)
    }

    /// Marks the plugin's own thread as inside (or done with) a call of its `enter_on_main_thread`
    /// `AudioThread` into the plugin.
    #[inline]
    pub(crate) fn set_audio_call(&self, inside: bool) {
        self.audio_call.store(inside, Ordering::Relaxed);
    }

    /// Whether the calling thread holds the role through `enter`/`enter_on_main_thread` and is
    /// inside a call into the plugin as the audio thread: another thread than the plugin's for as
    /// long as it holds the role, the plugin's own thread only inside the `AudioThread`'s calls.
    pub(crate) fn in_audio_call(&self) -> bool {
        self.holds_via_enter()
            && (!self.main.is_current() || self.audio_call.load(Ordering::Relaxed))
    }

    /// Marks an activation live or ended.
    pub(crate) fn set_processor_live(&self, live: bool) {
        self.processor_live.store(live, Ordering::Release);
    }

    /// Whether an event on the calling thread is the processor's to count: the thread is realtime
    /// and an activation is live.
    fn counts_as_realtime(&self) -> bool {
        self.processor_live.load(Ordering::Acquire) && self.is_realtime()
    }

    /// Whether the calling thread is realtime: it is the audio thread through `enter` or
    /// `enter_on_main_thread`, or runs inside a realtime scope.
    pub(crate) fn is_realtime(&self) -> bool {
        self.in_audio_call() || RealtimeScope::is_inside()
    }

    /// Whether the calling thread is the host's main thread and not inside an audio call (the
    /// plugin's own thread that runs `process` through `enter_on_main_thread` is refused there, and
    /// accepted while the app calls the plugin's main-thread methods).
    pub(crate) fn is_main_context(&self) -> bool {
        self.main.is_current() && !self.in_audio_call()
    }
}

/// The notices the plugin raised and the app has not taken yet.
pub(crate) struct PendingNotices {
    notifier: Notifier<WORDS>,
    /// The latest size an editor asked for off the main thread (`resizeView`): the writer sets it,
    /// then raises `Word::Resize`; the app takes the word, then the value. The lock is taken for
    /// one copy of a `ViewRect`.
    view_resize: Mutex<Option<ViewRect>>,
    /// `resizeView` requests dropped because the cell was held.
    pub(crate) view_resizes_lost: PerSide<SharedCounterWriter<Losses>>,
}

impl PendingNotices {
    fn new() -> Self {
        Self {
            notifier: Notifier::new(),
            view_resize: Mutex::new_initialized(None),
            view_resizes_lost: PerSide::new(|| shared_counter().0),
        }
    }

    /// Whether the app should be woken after a raise, whatever thread raised it: only the first
    /// raise since the last drain (`take_notices`, `host_events` or `take_edits`).
    pub(crate) fn wake_due(&self) -> bool {
        self.notifier.wake_due()
    }

    /// Records whether commands or edits are queued: the caller has their lock.
    pub(crate) fn set_queued(&self, queued: bool) {
        self.notifier.set_queued(queued);
    }

    /// Whether commands or edits are queued.
    pub(crate) fn queued(&self) -> bool {
        self.notifier.queued()
    }

    /// [`begin_drain`](Self::begin_drain) for the commands and edits, and whether any are queued.
    /// It writes nothing when there is nothing to take.
    pub(crate) fn begin_queue_drain(&self) -> bool {
        self.notifier.begin_queue_take()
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

    /// Stores the size an editor asked for off the main thread, the latest replacing an earlier
    /// one; whether a wake is due. It never waits: when the cell is in use (the app is taking it,
    /// or another thread is storing) the request is dropped and counted.
    pub(crate) fn store_view_resize(&self, rect: ViewRect, threads: &Threads) -> bool {
        let Some(mut cell) = self.view_resize.try_lock() else {
            self.view_resizes_lost
                .on(threads.counts_as_realtime())
                .add(Losses::lost(1));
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

    /// Takes every notice.
    pub(crate) fn take(&self) -> Notices {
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
}

/// The guards the plugin's callbacks run under, what they counted, and the payloads they caught.
pub(crate) struct Panics {
    guards: PerSide<PanicCounter<u64>>,
    pub(crate) counts: PerSide<SharedCounterWriter<u64>>,
    /// Payloads caught on a realtime thread, kept for the control side to drop: a caught payload is
    /// never freed where it was caught there. The control side clears it.
    pub(crate) bin: PayloadBin,
}

impl Panics {
    fn new() -> Self {
        let counts = PerSide::new(|| shared_counter().0);
        Self {
            guards: PerSide {
                off_realtime: PanicCounter::new(counts.off_realtime.clone()),
                realtime: PanicCounter::new(counts.realtime.clone()),
            },
            counts,
            bin: PayloadBin::new(),
        }
    }

    fn dispose(&self, payload: Payload, realtime: bool) {
        if realtime {
            self.bin.put(payload);
        } else {
            drop(payload);
        }
    }
}

/// The plugin's calls the host refused.
pub(crate) struct RefusedCalls {
    /// Calls refused for the thread they came from.
    pub(crate) wrong_thread: PerSide<SharedCounterWriter<u64>>,
    /// Calls refused because the app holds the state they need, or because they are re-entrant.
    pub(crate) busy: SharedCounterWriter<u64>,
}

/// What the plugin asked of the app and the binding dropped.
pub(crate) struct LostRequests {
    pub(crate) commands: SharedCounterWriter<Losses>,
    /// Menus and menu items the binding refused at its caps, and host items cut to them.
    pub(crate) menus: SharedCounterWriter<Losses>,
    pub(crate) edits: SharedCounterWriter<Losses>,
}

/// The data-exchange calls that did not go through.
pub(crate) struct DataExchangeCounts {
    /// Calls the binding declined though they were well formed.
    pub(crate) refused: SharedCounterWriter<u64>,
    /// Calls that broke the header.
    pub(crate) malformed: SharedCounterWriter<u64>,
    /// `lockBlock` calls that found every block taken.
    pub(crate) full: SharedCounterWriter<Losses>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_state() -> HostState {
        // SAFETY: a test thread stands in for the main thread; nothing here needs the real one.
        let main = unsafe { tutti_rt_main_thread::MainThreadMarker::new_unchecked() }.thread();
        HostState::new(InstanceId::next(), main, None, None)
    }

    /// The refused calls and panics counted off the realtime threads.
    fn off_realtime(host_state: &HostState) -> (u64, u64) {
        (
            host_state.refused.wrong_thread.off_realtime.reader().get(),
            host_state.panics.counts.off_realtime.reader().get(),
        )
    }

    /// The same counts for the realtime threads.
    fn realtime(host_state: &HostState) -> (u64, u64) {
        (
            host_state.refused.wrong_thread.realtime.reader().get(),
            host_state.panics.counts.realtime.reader().get(),
        )
    }

    #[test]
    fn a_panic_and_a_wrong_thread_call_on_a_realtime_thread_are_the_processors_while_an_activation_is_live()
     {
        let host_state = host_state();
        // No activation: a realtime thread's event is counted on the plugin's side.
        {
            let _scope = RealtimeScope::enter();
            host_state.refuse_thread();
            host_state.guarded((), || panic!("a callback of the app"));
        }
        assert_eq!(off_realtime(&host_state), (1, 1));
        assert_eq!(realtime(&host_state), (0, 0));
        host_state.threads.set_processor_live(true);
        {
            let _scope = RealtimeScope::enter();
            host_state.refuse_thread();
            host_state.guarded((), || panic!("a callback of the app"));
        }
        assert_eq!(realtime(&host_state), (1, 1));
        assert_eq!(off_realtime(&host_state), (1, 1), "once each");
        // Off the realtime threads the event is the plugin's again.
        host_state.refuse_thread();
        assert_eq!(off_realtime(&host_state).0, 2);
        assert_eq!(realtime(&host_state).0, 1);
    }

    #[test]
    fn a_resize_request_while_the_cell_is_held_does_not_wait_and_is_counted() {
        let host_state = host_state();
        let rect = ViewRect::new(0, 0, 640, 480);
        {
            let _held = host_state.notices.view_resize.lock();
            // Held by the app (or another thread): the request is dropped, counted, and nothing waits.
            assert!(
                !host_state
                    .notices
                    .store_view_resize(rect, &host_state.threads)
            );
            assert_eq!(
                host_state
                    .notices
                    .view_resizes_lost
                    .off_realtime
                    .reader()
                    .get(),
                Losses::lost(1)
            );
            // On a realtime thread of a live activation it is the processor's count, and nothing waits there either.
            host_state.threads.set_processor_live(true);
            let _scope = RealtimeScope::enter();
            assert!(
                !host_state
                    .notices
                    .store_view_resize(rect, &host_state.threads)
            );
        }
        assert_eq!(
            host_state.notices.view_resizes_lost.realtime.reader().get(),
            Losses::lost(1)
        );
        assert_eq!(
            host_state
                .notices
                .view_resizes_lost
                .off_realtime
                .reader()
                .get(),
            Losses::lost(1),
            "counted once"
        );
        assert_eq!(
            host_state.notices.take().view_resize,
            None,
            "nothing was stored"
        );
        // Released, the next request is kept.
        host_state
            .notices
            .store_view_resize(rect, &host_state.threads);
        assert_eq!(host_state.notices.take().view_resize, Some(rect));
    }
}
