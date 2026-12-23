//! Private: the `Sync` part of one plugin instance's host, shared by the `Plugin` and its `Processor`.
//!
//! It holds no app-supplied closure or trait object, so dropping it on the audio thread runs no app code.

mod lost;
mod notices;
mod panics;
mod refused;
mod threads;

#[cfg(feature = "unstable-drafts")]
mod drafts;

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadId;

#[cfg(feature = "unstable-drafts")]
pub(crate) use drafts::Drafts;
pub(crate) use lost::LostRequests;
#[cfg(feature = "unstable-drafts")]
pub(crate) use notices::FLUSH_EVENTS;
pub(crate) use notices::{PARAMS_FLUSH, PROCESS, PendingNotices, RESTART, Word};
pub(crate) use panics::Panics;
pub(crate) use refused::RefusedCalls;
pub(crate) use threads::Threads;

use crate::cookie_epoch::Epoch;
use crate::logs::LogSender;
use crate::plugin::InstanceId;
use crate::port_activation::PortsOff;

/// What the gui's embedding is, in [`HostState::gui_embedding`]: no gui created.
pub(crate) const GUI_NONE: u8 = 0;
/// An embedded gui was created.
pub(crate) const GUI_EMBEDDED: u8 = 1;
/// A floating gui was created.
pub(crate) const GUI_FLOATING: u8 = 2;

pub(crate) struct HostState {
    pub(crate) id: InstanceId,
    pub(crate) threads: Threads,
    pub(crate) notices: PendingNotices,
    pub(crate) panics: Panics,
    pub(crate) refused: RefusedCalls,
    pub(crate) lost: LostRequests,
    /// Where `clap.log` sends, from any thread.
    pub(crate) log: LogSender,
    /// The parameter cookie epoch: bumped by `params.rescan(ALL)`, so a cookie issued before it reaches the
    /// plugin as null.
    pub(crate) param_epoch: Epoch,
    /// Whether the plugin has been used: set by the calls that use it, never cleared, read only by
    /// `Plugin::keep_until_destroyed`.
    used: AtomicBool,
    /// The audio ports switched off, between activations.
    pub(crate) ports_off: Mutex<PortsOff>,
    /// The embedding of the created gui (`GUI_*`): the one fact the gui callbacks read from any thread.
    gui_embedding: AtomicU8,
    #[cfg(feature = "unstable-drafts")]
    pub(crate) drafts: Drafts,
}

// For the views that borrow it: the instance, not its counters.
impl std::fmt::Debug for HostState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostState")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl HostState {
    /// The state of the instance `id`, whose `clap.log` messages go into `log`.
    pub(crate) fn new(id: InstanceId, main: MainThreadId, log: LogSender) -> Self {
        Self {
            id,
            threads: Threads::new(main),
            notices: PendingNotices::new(main),
            panics: Panics::new(),
            refused: RefusedCalls::new(),
            lost: LostRequests::new(),
            log,
            param_epoch: Epoch::new(),
            used: AtomicBool::new(false),
            ports_off: Mutex::new_initialized(PortsOff::default()),
            gui_embedding: AtomicU8::new(GUI_NONE),
            #[cfg(feature = "unstable-drafts")]
            drafts: Drafts::new(),
        }
    }

    /// The cookie epochs now: what the cookies a block gets must have been issued in.
    #[inline]
    pub(crate) fn cookie_key(&self) -> crate::codec::CookieKey {
        crate::codec::CookieKey {
            instance: self.id,
            epoch: self.param_epoch.now(),
            #[cfg(feature = "unstable-drafts")]
            trigger_epoch: self.drafts.trigger_epoch.now(),
        }
    }

    /// `params.rescan(flags)`: ends the parameter epoch when `ALL` is among them, then raises the flags. The
    /// caller must wake the app if this returns true (once per take).
    pub(crate) fn rescan_params(&self, ends: bool, flags: u32) -> bool {
        self.notices
            .rescan(&self.param_epoch, ends, Word::Params, flags)
    }

    /// Runs a callback body under the panic guard; a panic answers `refusal`.
    pub(crate) fn guarded<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        self.panics
            .run(refusal, || self.threads.is_realtime(), body)
    }

    /// As [`guarded`](Self::guarded), for a body that runs on a thread the binding does not own (a pool
    /// thread): a caught payload is parked for the main thread, never dropped there.
    pub(crate) fn guarded_parked<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        self.panics.run(refusal, || true, body)
    }

    /// The audio side's running totals: refused `[audio-thread]` callbacks, then panics.
    pub(crate) fn audio_totals(&self) -> [u64; 2] {
        [
            self.refused.wrong_thread.realtime.get(),
            self.panics.on_audio(),
        ]
    }

    /// [`Threads::is_main_context`], counting a refusal in [`RefusedCalls::wrong_thread`]: the check of a callback
    /// that is `[main-thread]` and has no other answer on another thread.
    pub(crate) fn require_main_context(&self) -> bool {
        self.threads.is_main_context() || self.refused.refuse_thread()
    }

    /// The embedding of the created gui, one of the `GUI_*` consts.
    pub(crate) fn gui_embedding(&self) -> u8 {
        self.gui_embedding.load(Ordering::Acquire)
    }

    pub(crate) fn set_gui_embedding(&self, embedding: u8) {
        self.gui_embedding.store(embedding, Ordering::Release);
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

#[cfg(test)]
mod tests {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use tutti_rt_main_thread::MainThreadMarker;
    use tutti_rt_panic::PayloadBin;
    use tutti_rt_scope::RealtimeScope;

    use super::*;

    thread_local! {
        static COUNTING: Cell<bool> = const { Cell::new(false) };
        static FREES: Cell<u64> = const { Cell::new(0) };
    }

    struct Counting;

    // SAFETY: every call is forwarded to `System`; the counter is a thread-local `Cell`.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: the caller's contract is `System`'s.
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            if COUNTING.try_with(Cell::get).unwrap_or(false) {
                let _ = FREES.try_with(|c| c.set(c.get() + 1));
            }
            // SAFETY: the caller's contract is `System`'s.
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    fn frees_during(f: impl FnOnce()) -> u64 {
        FREES.with(|c| c.set(0));
        COUNTING.with(|c| c.set(true));
        f();
        COUNTING.with(|c| c.set(false));
        FREES.with(Cell::get)
    }

    /// What the platform's unwinder frees for one caught panic whose payload is forgotten: the baseline a
    /// parked payload must not exceed.
    fn unwinder_frees() -> u64 {
        std::panic::set_hook(Box::new(|_| {}));
        frees_during(|| {
            let payload = std::panic::catch_unwind(|| panic!("a baseline panic")).unwrap_err();
            std::mem::forget(payload);
        })
    }

    #[test]
    fn a_parked_panic_on_another_thread_is_freed_only_by_the_drain() {
        std::panic::set_hook(Box::new(|_| {}));
        // SAFETY: the test is the main thread of its own `HostState`.
        let main = unsafe { MainThreadMarker::new_unchecked() }.thread();
        let host_state = HostState::new(InstanceId::next(), main, tutti_rt_log::channel(0).0);
        let during = std::thread::scope(|s| {
            s.spawn(|| {
                frees_during(|| host_state.guarded_parked((), || panic!("a pool task panics")))
            })
            .join()
            .unwrap()
        });
        assert_eq!(host_state.panics.total(), 1);
        // The unwinder's own frees are the baseline; a dropped payload would add to them.
        let baseline = unwinder_frees();
        assert!(
            during <= baseline,
            "the payload was freed on the pool thread: {during}"
        );
        assert_eq!(
            frees_during(|| host_state.panics.bin.clear()),
            1,
            "freed by the drain"
        );
    }

    #[test]
    fn more_panics_than_the_bin_holds_are_never_freed_on_a_realtime_thread_and_never_wait() {
        std::panic::set_hook(Box::new(|_| {}));
        // SAFETY: the test is the main thread of its own `HostState`.
        let main = unsafe { MainThreadMarker::new_unchecked() }.thread();
        let host_state = HostState::new(InstanceId::next(), main, tutti_rt_log::channel(0).0);
        let panics = PayloadBin::CAPACITY + 2;
        let during = frees_during(|| {
            let _scope = RealtimeScope::enter();
            for _ in 0..panics {
                host_state.guarded((), || panic!("a callback panics"));
            }
        });
        assert_eq!(host_state.panics.total(), panics as u64);
        // The unwinder's own frees per caught panic are the baseline; a payload freed would add to them.
        let baseline = unwinder_frees();
        assert!(
            during <= baseline * panics as u64,
            "a payload was freed under the scope: {during}"
        );
        let drained = frees_during(|| host_state.panics.bin.clear());
        assert_eq!(
            drained,
            PayloadBin::CAPACITY as u64,
            "the bin held its capacity of payloads; the rest were forgotten"
        );
    }
}
