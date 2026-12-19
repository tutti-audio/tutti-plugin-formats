//! Private: the `Sync` part of one plugin instance's host, shared by the `Plugin` and its `Processor`.
//!
//! It holds no app-supplied closure or trait object, so dropping it on the audio thread runs no app code.

use std::mem;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU64, AtomicUsize, Ordering};

use clap_sys::plugin::clap_plugin;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::MainThreadId;
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::{PanicCounter, Payload};
use tutti_rt_request_flags::{AtomicRequestFlags, RequestFlag, RequestFlags};
use tutti_rt_scope::RealtimeScope;

use crate::ext::audio_ports::AudioPortsRescan;
use crate::ext::gui::{Closed, GuiNotices, GuiSize};
use crate::ext::note_ports::NotePortsRescan;
use crate::ext::params::ParamRescan;
use crate::host::{Changed, Notices, Requests};
use crate::id::Id;
use crate::notifier::Notifier;
use crate::plugin::InstanceId;
use crate::thread_id;
use tutti_units::Losses;

pub(crate) const RESTART: RequestFlag = RequestFlag::new(0).unwrap();
pub(crate) const PROCESS: RequestFlag = RequestFlag::new(1).unwrap();
pub(crate) const CALLBACK: RequestFlag = RequestFlag::new(2).unwrap();
pub(crate) const PARAMS_FLUSH: RequestFlag = RequestFlag::new(3).unwrap();

/// The notice words that are ORed bit sets: each is one atomic, so a take reads each whole.
#[derive(Clone, Copy)]
pub(crate) enum Word {
    Changed = 0,
    AudioPorts = 1,
    NotePorts = 2,
    Params = 3,
    /// The page `remote_controls.suggest_page` named last, plus one; 0 for none. A latest value, not a set.
    SuggestPage = 4,
    /// The last `request_show` (2) or `request_hide` (1); 0 for none. A latest value.
    GuiVisible = 5,
    /// `gui.closed`: bit 0 for a call, bit 1 for a call that said the gui was destroyed.
    GuiClosed = 6,
}

/// What the gui's embedding is, in [`Shared::gui_embedding`]: no gui created.
pub(crate) const GUI_NONE: u8 = 0;
/// An embedded gui was created.
pub(crate) const GUI_EMBEDDED: u8 = 1;
/// A floating gui was created.
pub(crate) const GUI_FLOATING: u8 = 2;

/// A size is packed with this bit set so that a size of 0 by 0 is not "none".
const SIZE_PRESENT: u64 = 1 << 62;
/// The largest side a packed size holds.
pub(crate) const SIZE_SIDE_MAX: u32 = i32::MAX as u32;

/// How many caught panic payloads wait for the main thread to free them.
const RING: usize = 4;

/// The kind of hold a thread has on the audio-thread role, the low bit of the holder word.
const VIA_ENTER: usize = 1;

pub(crate) struct Shared {
    pub(crate) id: InstanceId,
    pub(crate) main: MainThreadId,
    requests: AtomicRequestFlags,
    notifier: Notifier<7>,
    /// Who holds the audio-thread role: `thread << 1 | VIA_ENTER` for `Processor::enter`, `thread << 1` for
    /// the main side (`deactivate`); 0 for nobody.
    holder: AtomicUsize,
    /// The parameter cookie epoch: bumped by `params.rescan(ALL)`, so a cookie issued before it reaches the
    /// plugin as null.
    pub(crate) epoch: AtomicU64,
    /// The embedding of the created gui (`GUI_*`): the one fact the gui callbacks read from any thread.
    gui_embedding: AtomicU8,
    /// The plugin whose `process` the role's holder is inside; null outside `process`.
    processing: AtomicPtr<clap_plugin>,
    /// Whether a `thread_pool.request_exec` is running: CLAP forbids a second, concurrent or from a task.
    exec_busy: AtomicBool,
    guard: PanicCounter<u64>,
    panics: SharedCounter<u64>,
    /// Main-thread commands lost: queue full, or refused for being on the wrong thread, inside `process` or
    /// re-entrant.
    pub(crate) commands_lost: SharedCounter<Losses>,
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
            notifier: Notifier::new(),
            holder: AtomicUsize::new(0),
            epoch: AtomicU64::new(0),
            gui_embedding: AtomicU8::new(GUI_NONE),
            processing: AtomicPtr::new(std::ptr::null_mut()),
            exec_busy: AtomicBool::new(false),
            commands_lost: SharedCounter::new(),
            guard: PanicCounter::new(panics.clone()),
            panics,
            ring: std::array::from_fn(|_| Mutex::new(None)),
        }
    }

    /// Runs a callback body under the panic guard; a panic answers `refusal`.
    pub(crate) fn guarded<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        self.run_guarded(refusal, false, body)
    }

    /// As [`guarded`](Self::guarded), for a body that runs on a thread the binding does not own (a pool
    /// thread): a caught payload is parked for the main thread, never dropped there.
    pub(crate) fn guarded_parked<R>(&self, refusal: R, body: impl FnOnce() -> R) -> R {
        self.run_guarded(refusal, true, body)
    }

    fn run_guarded<R>(&self, refusal: R, park: bool, body: impl FnOnce() -> R) -> R {
        match self.guard.run(body) {
            Ok(r) => r,
            Err(payload) => {
                self.dispose(payload, park);
                refusal
            }
        }
    }

    fn dispose(&self, payload: Payload, park: bool) {
        if !park && !self.is_realtime() {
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

    /// Whether the app is to be woken for a notice raised now: a thread other than the main thread raised
    /// it and no wake is pending (one wake per take).
    fn wake_due(&self) -> bool {
        self.notifier.wake_due(!self.main.is_current())
    }

    /// Records a request; the caller must wake the app if this returns true (once per take).
    pub(crate) fn raise(&self, flag: RequestFlag) -> bool {
        self.requests.raise(flag);
        self.wake_due()
    }

    /// ORs `bits` into a notice word; the caller must wake the app if this returns true (once per take).
    pub(crate) fn raise_bits(&self, word: Word, bits: u32) -> bool {
        if bits == 0 {
            // Nothing was raised: nothing to wake for.
            return false;
        }
        self.notifier.or_bits(word as usize, bits);
        self.wake_due()
    }

    /// Replaces the latest value of notice word `word` with `value`; the caller must wake the app if this
    /// returns true (once per take).
    pub(crate) fn store_latest(&self, word: Word, value: u32) -> bool {
        self.notifier.store_word(word as usize, value);
        self.wake_due()
    }

    /// Replaces the latest requested gui size; `false` (nothing stored) when a side is above `i32::MAX`. The
    /// caller must wake the app if the second value is true (once per take).
    pub(crate) fn store_size(&self, size: GuiSize) -> Option<bool> {
        if size.width > SIZE_SIDE_MAX || size.height > SIZE_SIDE_MAX {
            return None;
        }
        let packed = SIZE_PRESENT | (u64::from(size.width) << 31) | u64::from(size.height);
        self.notifier.store_wide(packed);
        Some(self.wake_due())
    }

    /// Counts a panic the binding caught outside a host callback (a state stream's `Write` or `Read`).
    pub(crate) fn count_panic(&self) {
        self.panics.add(1);
    }

    /// Everything raised since the last take, cleared.
    pub(crate) fn take_notices(&self) -> Notices {
        self.notifier.begin_take();
        let taken: RequestFlags = self.requests.take();
        let mut requests = Requests::empty();
        requests.set(Requests::RESTART, taken.contains(RESTART));
        requests.set(Requests::PROCESS, taken.contains(PROCESS));
        requests.set(Requests::CALLBACK, taken.contains(CALLBACK));
        requests.set(Requests::PARAMS_FLUSH, taken.contains(PARAMS_FLUSH));
        let word = |w: Word| self.notifier.take_word(w as usize);
        let packed = self.notifier.take_wide();
        let closed = word(Word::GuiClosed);
        let gui = GuiNotices {
            resize: (packed & SIZE_PRESENT != 0).then(|| GuiSize {
                width: ((packed >> 31) & u64::from(SIZE_SIDE_MAX)) as u32,
                height: (packed & u64::from(SIZE_SIDE_MAX)) as u32,
            }),
            visible: word(Word::GuiVisible).checked_sub(1).map(|v| v == 1),
            closed: (closed & 1 != 0).then_some(Closed {
                was_destroyed: closed & 2 != 0,
            }),
        };
        Notices {
            gui,
            requests,
            changed: Changed::from_bits_retain(word(Word::Changed)),
            audio_ports: AudioPortsRescan::from_bits_retain(word(Word::AudioPorts)),
            note_ports: NotePortsRescan::from_bits_retain(word(Word::NotePorts)),
            params: ParamRescan::from_bits_retain(word(Word::Params)),
            suggest_page: word(Word::SuggestPage).checked_sub(1).and_then(Id::new),
        }
    }

    /// The embedding of the created gui, one of the `GUI_*` consts.
    pub(crate) fn gui_embedding(&self) -> u8 {
        self.gui_embedding.load(Ordering::Acquire)
    }

    pub(crate) fn set_gui_embedding(&self, embedding: u8) {
        self.gui_embedding.store(embedding, Ordering::Release);
    }

    /// Marks the holder of the role as inside `plugin`'s `process`.
    pub(crate) fn enter_process(&self, plugin: *const clap_plugin) {
        self.processing.store(plugin.cast_mut(), Ordering::SeqCst);
    }

    pub(crate) fn leave_process(&self) {
        self.processing
            .store(std::ptr::null_mut(), Ordering::SeqCst);
    }

    /// The plugin whose `process` the calling thread is inside, if it is: it holds the role and is in the
    /// call.
    pub(crate) fn processing_here(&self) -> Option<*const clap_plugin> {
        let plugin = self.processing.load(Ordering::SeqCst);
        (!plugin.is_null() && self.is_audio_thread()).then_some(plugin.cast_const())
    }

    /// Claims the one `request_exec` there may be at a time; `false` when one is running.
    pub(crate) fn begin_exec(&self) -> bool {
        !self.exec_busy.swap(true, Ordering::AcqRel)
    }

    pub(crate) fn end_exec(&self) {
        self.exec_busy.store(false, Ordering::Release);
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
    pub(crate) fn is_main_context(&self) -> bool {
        self.main.is_current() && !self.holds_via_enter()
    }
}

#[cfg(test)]
mod tests {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    use tutti_rt_main_thread::MainThreadMarker;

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

    #[test]
    fn a_parked_panic_on_another_thread_is_freed_only_by_the_drain() {
        std::panic::set_hook(Box::new(|_| {}));
        // SAFETY: the test is the main thread of its own `Shared`.
        let main = unsafe { MainThreadMarker::new_unchecked() }.thread();
        let shared = Shared::new(InstanceId::next(), main);
        let during = std::thread::scope(|s| {
            s.spawn(|| frees_during(|| shared.guarded_parked((), || panic!("a pool task panics"))))
                .join()
                .unwrap()
        });
        assert_eq!(shared.panicked(), 1);
        // The unwinder's own record is one free; a dropped payload would add to it.
        assert!(
            during <= 1,
            "the payload was freed on the pool thread: {during}"
        );
        assert_eq!(
            frees_during(|| shared.drain_panics()),
            1,
            "freed by the drain"
        );
    }

    #[test]
    fn more_panics_than_the_ring_holds_are_never_freed_on_a_realtime_thread_and_never_wait() {
        std::panic::set_hook(Box::new(|_| {}));
        // SAFETY: the test is the main thread of its own `Shared`.
        let main = unsafe { MainThreadMarker::new_unchecked() }.thread();
        let shared = Shared::new(InstanceId::next(), main);
        let panics = RING + 2;
        let during = frees_during(|| {
            let _scope = RealtimeScope::enter();
            for _ in 0..panics {
                shared.guarded((), || panic!("a callback panics"));
            }
        });
        assert_eq!(shared.panicked(), panics as u64);
        // One free per caught panic is the unwinder's own record; a payload freed would add to it.
        assert!(
            during <= panics as u64,
            "a payload was freed under the scope: {during}"
        );
        let drained = frees_during(|| shared.drain_panics());
        assert_eq!(
            drained, RING as u64,
            "the ring held its capacity of payloads; the rest were forgotten"
        );
    }
}
