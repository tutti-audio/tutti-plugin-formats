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

use crate::ext::gui::GuiNotices;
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
}

const WORDS: usize = 3;

/// Panic payloads kept for the control side to drop: a caught payload is never freed where it was caught on
/// a realtime thread.
const RING: usize = 4;

pub(crate) struct Shared {
    pub(crate) id: InstanceId,
    pub(crate) main: MainThreadId,
    notify: Option<Notify>,
    notifier: Notifier<WORDS>,
    holder: HolderToken,
    /// Whether the thread that holds the role through `Plugin::enter_here` (the plugin's own thread) is inside
    /// one of the `AudioThread`'s calls into the plugin. Read only on that thread.
    audio_call: AtomicBool,
    guard: PanicCounter<u64>,
    panics: SharedCounter<u64>,
    pub(crate) commands_lost: SharedCounter<Losses>,
    /// Menus and menu items the binding refused at its caps, and host items cut to them.
    pub(crate) menus_lost: SharedCounter<Losses>,
    pub(crate) edits_lost: SharedCounter<Losses>,
    misthreaded: SharedCounter<u64>,
    /// `setActive(false)` calls the plugin answered with a refusal.
    deactivate_refused: SharedCounter<u64>,
    /// Data-exchange calls the binding declined though they were well formed.
    pub(crate) refused_data: SharedCounter<u64>,
    /// Data-exchange calls that broke the header.
    pub(crate) malformed_data: SharedCounter<u64>,
    /// `lockBlock` calls that found every block taken.
    pub(crate) data_full: SharedCounter<Losses>,
    lot: Arc<Lot>,
    borrowed: SharedCounter<u64>,
    ring: [Mutex<Option<Payload>>; RING],
}

impl Shared {
    pub(crate) fn new(id: InstanceId, main: MainThreadId, notify: Option<Notify>) -> Self {
        let panics = SharedCounter::new();
        Self {
            id,
            main,
            notify,
            notifier: Notifier::new(),
            holder: HolderToken::new(),
            audio_call: AtomicBool::new(false),
            commands_lost: SharedCounter::new(),
            menus_lost: SharedCounter::new(),
            edits_lost: SharedCounter::new(),
            misthreaded: SharedCounter::new(),
            deactivate_refused: SharedCounter::new(),
            refused_data: SharedCounter::new(),
            malformed_data: SharedCounter::new(),
            data_full: SharedCounter::new(),
            lot: Arc::new(Lot::new()),
            borrowed: SharedCounter::new(),
            guard: PanicCounter::new(panics.clone()),
            panics,
            ring: std::array::from_fn(|_| Mutex::new_initialized(None)),
        }
    }

    /// Runs `body` (a callback the plugin made) under the panic guard: a panic is counted, its payload is
    /// parked for the control side, and `refusal` is answered.
    pub(crate) fn guarded<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        match self.guard.run(body) {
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

    pub(crate) fn panicked(&self) -> u64 {
        self.panics.get()
    }

    pub(crate) fn count_panic(&self) {
        self.panics.add(1);
    }

    pub(crate) fn lot(&self) -> &Arc<Lot> {
        &self.lot
    }

    pub(crate) fn parked_objects(&self) -> u64 {
        self.lot.len() as u64
    }

    pub(crate) fn deactivate_refusals(&self) -> u64 {
        self.deactivate_refused.get()
    }

    pub(crate) fn count_deactivate_refusal(&self) {
        self.deactivate_refused.add(1);
    }

    pub(crate) fn misthreaded(&self) -> u64 {
        self.misthreaded.get()
    }

    pub(crate) fn refused_while_borrowed(&self) -> u64 {
        self.borrowed.get()
    }

    /// Counts a call refused because the app holds the state it needs, or because it is re-entrant.
    pub(crate) fn refuse_borrowed(&self) {
        self.borrowed.add(1);
    }

    /// Counts a call from the wrong thread.
    pub(crate) fn refuse_thread(&self) {
        self.misthreaded.add(1);
    }

    /// Whether the app should be woken after a raise, whatever thread raised it: only the first raise since
    /// the last drain (`take_notices`, `next_host_event` or `take_edits`).
    pub(crate) fn wake_due(&self) -> bool {
        self.notifier.wake_due()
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

    /// Stores the size a plugin asked for off the main thread: the last one wins, and the two sides are one
    /// atomic value. Both sides are in `0..=i32::MAX`; bit 63 says a size is there. Whether a wake is due.
    pub(crate) fn store_gui_resize(&self, width: u32, height: u32) -> bool {
        let wide = 1 << 63 | u64::from(width & 0x7FFF_FFFF) << 31 | u64::from(height & 0x7FFF_FFFF);
        self.notifier.store_wide(wide);
        self.wake_due()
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
            gui: GuiNotices::from_wide(self.notifier.take_wide()),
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
    /// thread holds it through `enter_here` for as long as the `AudioThread` lives (an offline thread is both
    /// the main and the audio thread), so a main-thread call (`is_main_context`) is not an audio call.
    pub(crate) fn is_audio_thread(&self) -> bool {
        self.holder_is_here().is_some()
    }

    /// Whether the calling thread holds the role through `enter` or `enter_here`.
    pub(crate) fn holds_via_enter(&self) -> bool {
        self.holder_is_here() == Some(VIA_ENTER)
    }

    /// Marks the plugin's own thread as inside (or done with) a call of its `enter_here` `AudioThread` into
    /// the plugin.
    pub(crate) fn set_audio_call(&self, inside: bool) {
        self.audio_call.store(inside, Ordering::Relaxed);
    }

    /// Whether the calling thread holds the role through `enter`/`enter_here` and is inside a call into the
    /// plugin as the audio thread: another thread than the plugin's for as long as it holds the role, the
    /// plugin's own thread only inside the `AudioThread`'s calls.
    pub(crate) fn in_audio_call(&self) -> bool {
        self.holds_via_enter()
            && (!self.main.is_current() || self.audio_call.load(Ordering::Relaxed))
    }

    /// Whether the calling thread is realtime: it is the audio thread through `enter` or `enter_here`, or runs
    /// inside a realtime scope.
    pub(crate) fn is_realtime(&self) -> bool {
        self.in_audio_call() || RealtimeScope::is_inside()
    }

    /// Whether the calling thread is the host's main thread and not inside an audio call (the plugin's own
    /// thread that runs `process` through `enter_here` is refused there, and accepted while the app calls the
    /// plugin's main-thread methods).
    pub(crate) fn is_main_context(&self) -> bool {
        self.main.is_current() && !self.in_audio_call()
    }
}
