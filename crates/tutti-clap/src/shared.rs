//! Private: the `Sync` part of one plugin instance's host, shared by the `Plugin` and its `Processor`.
//!
//! It holds no app-supplied closure or trait object, so dropping it on the audio thread runs no app code.

use std::mem;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadId;
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::{PanicCounter, Payload};
use tutti_rt_request_flags::{AtomicRequestFlags, RequestFlag, RequestFlags};
use tutti_rt_scope::RealtimeScope;

use crate::host::Requests;
use crate::plugin::InstanceId;
use crate::thread_id;

pub(crate) const RESTART: RequestFlag = RequestFlag::new(0).unwrap();
pub(crate) const PROCESS: RequestFlag = RequestFlag::new(1).unwrap();
pub(crate) const CALLBACK: RequestFlag = RequestFlag::new(2).unwrap();

/// How many caught panic payloads wait for the main thread to free them.
const RING: usize = 4;

/// The kind of hold a thread has on the audio-thread role, the low bit of the holder word.
const VIA_ENTER: usize = 1;

pub(crate) struct Shared {
    pub(crate) id: InstanceId,
    pub(crate) main: MainThreadId,
    requests: AtomicRequestFlags,
    wake_pending: AtomicBool,
    /// Who holds the audio-thread role: `thread << 1 | VIA_ENTER` for `Processor::enter`, `thread << 1` for
    /// the main side (`deactivate`); 0 for nobody.
    holder: AtomicUsize,
    /// The cookie epoch: bumped when the plugin's parameters are rescanned, which nothing does yet.
    pub(crate) epoch: AtomicU64,
    guard: PanicCounter<u64>,
    panics: SharedCounter<u64>,
    /// Payloads caught on a realtime thread, which must not free them there.
    ring: [Mutex<Option<Payload>>; RING],
}

impl Shared {
    pub(crate) fn new(id: InstanceId, main: MainThreadId) -> Self {
        let panics = SharedCounter::new();
        Self {
            id,
            main,
            requests: AtomicRequestFlags::new(),
            wake_pending: AtomicBool::new(false),
            holder: AtomicUsize::new(0),
            epoch: AtomicU64::new(0),
            guard: PanicCounter::new(panics.clone()),
            panics,
            ring: std::array::from_fn(|_| Mutex::new(None)),
        }
    }

    /// Runs a callback body under the panic guard; a panic answers `refusal`.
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

    /// Frees the payloads caught on realtime threads; call on a thread where freeing is allowed.
    pub(crate) fn drain_panics(&self) {
        for slot in &self.ring {
            let taken = slot.lock().take();
            drop(taken);
        }
    }

    pub(crate) fn panicked(&self) -> u64 {
        self.panics.get()
    }

    /// Records a request; `wake` is whether a thread other than the main thread raised it, in which case the
    /// caller must wake the app if this returns true (once per take).
    pub(crate) fn raise(&self, flag: RequestFlag) -> bool {
        self.requests.raise(flag);
        !self.main.is_current() && !self.wake_pending.swap(true, Ordering::SeqCst)
    }

    pub(crate) fn take_requests(&self) -> Requests {
        self.wake_pending.store(false, Ordering::SeqCst);
        let taken: RequestFlags = self.requests.take();
        let mut requests = Requests::empty();
        requests.set(Requests::RESTART, taken.contains(RESTART));
        requests.set(Requests::PROCESS, taken.contains(PROCESS));
        requests.set(Requests::CALLBACK, taken.contains(CALLBACK));
        requests
    }

    /// Records that the calling thread holds the audio-thread role.
    pub(crate) fn hold(&self, via_enter: bool) {
        let token = (thread_id::current() << 1) | (usize::from(via_enter) * VIA_ENTER);
        self.holder.store(token, Ordering::SeqCst);
    }

    pub(crate) fn release(&self) {
        self.holder.store(0, Ordering::SeqCst);
    }

    fn holder_is_here(&self) -> Option<usize> {
        let held = self.holder.load(Ordering::SeqCst);
        (held != 0 && held >> 1 == thread_id::current()).then_some(held & VIA_ENTER)
    }

    /// Whether the calling thread holds the audio-thread role, either way: `is_audio_thread`.
    pub(crate) fn is_audio_thread(&self) -> bool {
        self.holder_is_here().is_some()
    }

    /// Whether the calling thread holds the role through `Processor::enter`.
    pub(crate) fn holds_via_enter(&self) -> bool {
        self.holder_is_here() == Some(VIA_ENTER)
    }

    /// Whether the calling thread is on a realtime path: it holds the role through `enter`, or is inside a
    /// `RealtimeScope`.
    pub(crate) fn is_realtime(&self) -> bool {
        self.holds_via_enter() || RealtimeScope::is_inside()
    }

    /// Whether a callback may touch main-thread state: the main thread, and not holding the role through
    /// `enter` (the offline path runs `process` on the main thread, where such a call is refused).
    #[allow(
        dead_code,
        reason = "the guard of the main-thread callbacks, which later pieces add"
    )]
    pub(crate) fn is_main_context(&self) -> bool {
        self.main.is_current() && !self.holds_via_enter()
    }
}
