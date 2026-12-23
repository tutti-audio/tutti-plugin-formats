//! Private: the `Sync` part of one plugin instance's host, shared by the `Plugin` and its `Processor`.
//!
//! It holds no app-supplied closure or trait object, so dropping it on the audio thread runs no app code.

use std::mem;
#[cfg(feature = "unstable-drafts")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use clap_sys::plugin::clap_plugin;
use tutti_rt_lock::Mutex;
use tutti_rt_main_thread::{MainThreadId, current_thread_id};
use tutti_rt_metrics::SharedCounter;
use tutti_rt_panic::{PanicCounter, Payload};
use tutti_rt_request_flags::{AtomicRequestFlags, RequestFlag, RequestFlags};
use tutti_rt_scope::RealtimeScope;

#[cfg(feature = "unstable-drafts")]
use crate::busy::Busy;
use crate::cookie_epoch::Epoch;
use crate::ext::audio_ports::AudioPortsRescan;
use crate::ext::gui::{GuiClosed, GuiNotices, GuiSize};
use crate::ext::note_ports::NotePortsRescan;
use crate::ext::params::ParamRescan;
use crate::host::{Changed, Notices, Requests};
use crate::id::Id;
use crate::logs::LogSender;
use crate::notifier::Notifier;
use crate::plugin::InstanceId;
use crate::port_activation::PortsOff;
use crate::role_token::{ExecGate, HolderToken, ProcessingMark, VIA_ENTER};
use tutti_units::Losses;

pub(crate) const RESTART: RequestFlag = RequestFlag::new(0).unwrap();
pub(crate) const PROCESS: RequestFlag = RequestFlag::new(1).unwrap();
pub(crate) const PARAMS_FLUSH: RequestFlag = RequestFlag::new(3).unwrap();
#[cfg(feature = "unstable-drafts")]
pub(crate) const FLUSH_EVENTS: RequestFlag = RequestFlag::new(4).unwrap();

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
    /// Draft `mini_curve_display.changed`: the flags, ORed.
    #[cfg(feature = "unstable-drafts")]
    MiniCurve = 7,
    /// Draft `triggers.rescan`: the flags, ORed.
    #[cfg(feature = "unstable-drafts")]
    Triggers = 8,
    /// Draft `mini_curve_display.set_dynamic`: 1 for static, 2 for dynamic; 0 for none. A latest value.
    #[cfg(feature = "unstable-drafts")]
    MiniCurveDynamic = 9,
}

/// How many `u32` notice words a [`Notifier`] holds.
const WORDS: usize = 10;

/// The wide word that holds the last requested gui size.
const WIDE_SIZE: usize = 0;
/// The wide word that holds the last `param_hovered.update`.
#[cfg(feature = "unstable-drafts")]
const WIDE_HOVERED: usize = 1;
/// A hovered parameter is packed with this bit set so that the parameter 0 is not "none".
#[cfg(feature = "unstable-drafts")]
const HOVERED_PRESENT: u64 = 1 << 62;

/// What the gui's embedding is, in [`HostState::gui_embedding`]: no gui created.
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

pub(crate) struct HostState {
    pub(crate) id: InstanceId,
    pub(crate) main: MainThreadId,
    requests: AtomicRequestFlags,
    notifier: Notifier<WORDS>,
    /// Who holds the audio-thread role.
    holder: HolderToken,
    /// The parameter cookie epoch: bumped by `params.rescan(ALL)`, so a cookie issued before it reaches the
    /// plugin as null.
    epoch: Epoch,
    /// The trigger cookie epoch: bumped by `triggers.rescan(ALL)`.
    #[cfg(feature = "unstable-drafts")]
    trigger_epoch: Epoch,
    /// Whether the plugin subscribed to the host's undo context (`undo.set_wants_context_updates`).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) undo_subscribed: AtomicBool,
    /// Whether the created gui is a webview (`WindowApi::Webview`).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) gui_webview: AtomicBool,
    /// Whether the app said the mini curve is observed (`set_observed`); `render` is refused while not.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) mini_curve_observed: AtomicBool,
    /// The OS thread running the plugin's `activate` right now (0 for none): the one thread a
    /// `[main-thread & being-activated]` call is accepted from.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) activating: AtomicUsize,
    /// The bytes the plugin's last `scratch_memory.reserve` got; 0 for none.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) scratch_reserved: std::sync::atomic::AtomicU32,
    /// The app's scratch pool, if it gave one.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) scratch: Option<crate::ext::scratch_memory::ScratchPool>,
    /// Whether a background save or load holds the state slot.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) state_busy: Busy,
    /// The background jobs of the instance the host's `background_progress` answers for.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) jobs: crate::ext::background_progress::Jobs,
    /// Whether the plugin has been used: set by the calls that use it, never cleared, read only by
    /// `Plugin::keep_until_destroyed`.
    used: AtomicBool,
    /// `request_callback` was called and `on_main_thread` has not been since.
    callback_owed: AtomicBool,
    /// Where `clap.log` sends, from any thread.
    pub(crate) log: LogSender,
    /// `clap.log` messages the callback could not read: null, or not UTF-8.
    pub(crate) logs_refused: SharedCounter<Losses>,
    /// The audio ports switched off, between activations.
    pub(crate) ports_off: Mutex<PortsOff>,
    /// The embedding of the created gui (`GUI_*`): the one fact the gui callbacks read from any thread.
    gui_embedding: AtomicU8,
    /// Whether the thread that holds the role is inside an [`AudioCall`]. Read only when that thread is the
    /// plugin's own (`Plugin::enter_on_main_thread`), and only by it.
    audio_call: AtomicBool,
    /// Whether the plugin took the offline render mode.
    offline: AtomicBool,
    /// The plugin whose `process` the role's holder is inside; null outside `process`.
    processing: ProcessingMark,
    /// Whether a `thread_pool.request_exec` is running.
    exec_busy: ExecGate,
    guard: PanicCounter<u64>,
    panics: SharedCounter<u64>,
    /// The panics among `panics` caught on the audio side: inside a realtime path or on a pool thread.
    audio_panics: SharedCounter<u64>,
    /// Main-thread commands lost: queue full, oversize or unreadable. A call refused for its thread or for a
    /// borrowed state is counted in the two readings below, never here.
    pub(crate) commands_lost: SharedCounter<Losses>,
    /// Host callbacks refused for the thread they were made on.
    misthreaded: SharedCounter<u64>,
    /// `[audio-thread]` host callbacks refused for the thread they were made on.
    audio_misthreaded: SharedCounter<u64>,
    /// Main-thread callbacks refused because the app (or a re-entrant call) held the state they need.
    borrowed: SharedCounter<u64>,
    /// Payloads caught on a realtime thread, which must not free them there.
    ring: [Mutex<Option<Payload>>; RING],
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
        let panics = SharedCounter::new();
        Self {
            id,
            main,
            requests: AtomicRequestFlags::new(),
            notifier: Notifier::new(),
            holder: HolderToken::new(),
            epoch: Epoch::new(),
            #[cfg(feature = "unstable-drafts")]
            trigger_epoch: Epoch::new(),
            #[cfg(feature = "unstable-drafts")]
            undo_subscribed: AtomicBool::new(false),
            #[cfg(feature = "unstable-drafts")]
            gui_webview: AtomicBool::new(false),
            #[cfg(feature = "unstable-drafts")]
            mini_curve_observed: AtomicBool::new(false),
            #[cfg(feature = "unstable-drafts")]
            activating: AtomicUsize::new(0),
            #[cfg(feature = "unstable-drafts")]
            scratch_reserved: std::sync::atomic::AtomicU32::new(0),
            #[cfg(feature = "unstable-drafts")]
            scratch: None,
            #[cfg(feature = "unstable-drafts")]
            state_busy: Busy::new(),
            #[cfg(feature = "unstable-drafts")]
            jobs: crate::ext::background_progress::Jobs::default(),
            used: AtomicBool::new(false),
            callback_owed: AtomicBool::new(false),
            ports_off: Mutex::new_initialized(PortsOff::default()),
            log,
            logs_refused: SharedCounter::new(),
            gui_embedding: AtomicU8::new(GUI_NONE),
            audio_call: AtomicBool::new(false),
            offline: AtomicBool::new(false),
            processing: ProcessingMark::new(),
            exec_busy: ExecGate::new(),
            commands_lost: SharedCounter::new(),
            misthreaded: SharedCounter::new(),
            audio_misthreaded: SharedCounter::new(),
            audio_panics: SharedCounter::new(),
            borrowed: SharedCounter::new(),
            guard: PanicCounter::new(panics.clone()),
            panics,
            ring: std::array::from_fn(|_| Mutex::new_initialized(None)),
        }
    }

    /// Marks the calling thread as the one running the plugin's `activate` (`false` ends it).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn set_activating(&self, on: bool) {
        let who = if on { current_thread_id().get() } else { 0 };
        self.activating.store(who, Ordering::SeqCst);
    }

    /// Whether the calling thread is inside the plugin's `activate`.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn is_activating_here(&self) -> bool {
        self.activating.load(Ordering::SeqCst) == current_thread_id().get()
    }

    /// Ends the scratch reservation (deactivating releases it).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn release_scratch(&self) {
        self.scratch_reserved.store(0, Ordering::Release);
    }

    /// Gives the instance the app's scratch pool.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn with_scratch(
        mut self,
        pool: Option<crate::ext::scratch_memory::ScratchPool>,
    ) -> Self {
        self.scratch = pool;
        self
    }

    /// The cookie epochs now: what the cookies a block gets must have been issued in.
    #[inline]
    pub(crate) fn cookie_key(&self) -> crate::codec::CookieKey {
        crate::codec::CookieKey {
            instance: self.id,
            epoch: self.epoch.now(),
            #[cfg(feature = "unstable-drafts")]
            trigger_epoch: self.trigger_epoch.now(),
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
                if park || self.is_realtime() {
                    self.audio_panics.add(1);
                }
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

    /// The audio side's running totals: refused `[audio-thread]` callbacks, then panics.
    pub(crate) fn audio_totals(&self) -> [u64; 2] {
        [self.audio_misthreaded(), self.audio_panicked()]
    }

    /// Panics caught on the audio side (inside a realtime path or on a pool thread).
    pub(crate) fn audio_panicked(&self) -> u64 {
        self.audio_panics.get()
    }

    /// Panics caught everywhere else: the main side.
    pub(crate) fn main_panicked(&self) -> u64 {
        // The audio count is read first: a panic increments `panics` before `audio_panics`.
        let audio = self.audio_panics.get();
        self.panics.get().saturating_sub(audio)
    }

    #[cfg(test)]
    pub(crate) fn panicked(&self) -> u64 {
        self.panics.get()
    }

    /// How many `[audio-thread]` callbacks were refused for the thread they came from.
    pub(crate) fn audio_misthreaded(&self) -> u64 {
        self.audio_misthreaded.get()
    }

    /// How many `[main-thread]` callbacks were refused for the thread they came from.
    pub(crate) fn misthreaded(&self) -> u64 {
        self.misthreaded.get()
    }

    /// How many callbacks were refused for a borrowed main-thread state.
    pub(crate) fn refused_while_borrowed(&self) -> u64 {
        self.borrowed.get()
    }

    /// Counts one callback refused for a borrowed state; answers `false`.
    pub(crate) fn refuse_borrowed(&self) -> bool {
        self.borrowed.add(1);
        false
    }

    /// Counts one `[main-thread]` callback refused for its thread; answers `false` so a check reads
    /// `ok || refuse`.
    pub(crate) fn refuse_thread(&self) -> bool {
        self.misthreaded.add(1);
        false
    }

    /// Counts one `[audio-thread]` callback refused for its thread; answers `false`.
    pub(crate) fn refuse_audio_thread(&self) -> bool {
        self.audio_misthreaded.add(1);
        false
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

    /// Records a `request_callback`; the caller must wake the app if this returns true (once per take).
    pub(crate) fn owe_callback(&self) -> bool {
        self.callback_owed.swap(true, Ordering::Release);
        self.wake_due()
    }

    /// `on_main_thread` is about to be called: a request made from now on is another one.
    pub(crate) fn callback_answered(&self) {
        self.callback_owed.swap(false, Ordering::Acquire);
    }

    /// Whether the app is to be woken for a callback owed when `on_main_thread` returns.
    pub(crate) fn callback_wake_due(&self) -> bool {
        self.callback_owed.load(Ordering::Acquire) && self.notifier.wake_due(true)
    }

    /// The parameter cookie epoch now.
    pub(crate) fn param_epoch(&self) -> u64 {
        self.epoch.now()
    }

    /// The trigger cookie epoch now.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn trigger_epoch(&self) -> u64 {
        self.trigger_epoch.now()
    }

    /// `params.rescan(flags)`: ends the parameter epoch when `ALL` is among them, then raises the flags. The
    /// caller must wake the app if this returns true (once per take).
    pub(crate) fn rescan_params(&self, ends: bool, flags: u32) -> bool {
        self.epoch.rescan(
            ends,
            &self.notifier,
            Word::Params as usize,
            flags,
            !self.main.is_current(),
        )
    }

    /// `triggers.rescan(flags)`, as [`rescan_params`](Self::rescan_params) for the trigger epoch.
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn rescan_triggers(&self, ends: bool, flags: u32) -> bool {
        self.trigger_epoch.rescan(
            ends,
            &self.notifier,
            Word::Triggers as usize,
            flags,
            !self.main.is_current(),
        )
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
        self.notifier.store_wide(WIDE_SIZE, packed);
        Some(self.wake_due())
    }

    /// Replaces the last `param_hovered.update`; the caller must wake the app if this returns true (once per
    /// take).
    #[cfg(feature = "unstable-drafts")]
    pub(crate) fn store_hovered(&self, hovered: Option<u32>) -> bool {
        // `u32::MAX` (CLAP's invalid id) in the low word is "nothing hovered".
        let packed = HOVERED_PRESENT | u64::from(hovered.unwrap_or(u32::MAX));
        self.notifier.store_wide(WIDE_HOVERED, packed);
        self.wake_due()
    }

    /// Forgets what the plugin said of the gui that has now ended: a size it wanted, and that it was closed.
    pub(crate) fn forget_gui(&self) {
        self.notifier.take_wide(WIDE_SIZE);
        self.notifier.take_word(Word::GuiClosed as usize);
    }

    /// Counts a panic the binding caught outside a host callback (a state stream's `Write` or `Read`).
    pub(crate) fn count_panic(&self) {
        self.panics.add(1);
    }

    /// Everything raised since the last take, cleared; an owed callback is named and stays owed.
    pub(crate) fn take_notices(&self) -> Notices {
        self.notifier.begin_take();
        let taken: RequestFlags = self.requests.take();
        let mut requests = Requests::empty();
        requests.set(Requests::RESTART, taken.contains(RESTART));
        requests.set(Requests::PROCESS, taken.contains(PROCESS));
        requests.set(
            Requests::CALLBACK,
            self.callback_owed.load(Ordering::Acquire),
        );
        requests.set(Requests::PARAMS_FLUSH, taken.contains(PARAMS_FLUSH));
        #[cfg(feature = "unstable-drafts")]
        requests.set(Requests::FLUSH_EVENTS, taken.contains(FLUSH_EVENTS));
        let word = |w: Word| self.notifier.take_word(w as usize);
        let packed = self.notifier.take_wide(WIDE_SIZE);
        let closed = word(Word::GuiClosed);
        let gui = GuiNotices {
            resize: (packed & SIZE_PRESENT != 0).then(|| GuiSize {
                width: ((packed >> 31) & u64::from(SIZE_SIDE_MAX)) as u32,
                height: (packed & u64::from(SIZE_SIDE_MAX)) as u32,
            }),
            visible: word(Word::GuiVisible).checked_sub(1).map(|v| v == 1),
            closed: (closed & 1 != 0).then_some(GuiClosed {
                was_destroyed: closed & 2 != 0,
            }),
        };
        #[cfg(feature = "unstable-drafts")]
        let hovered = {
            let packed = self.notifier.take_wide(WIDE_HOVERED);
            (packed & HOVERED_PRESENT != 0).then(|| {
                // The low word is a `clap_id`; CLAP's invalid id is "nothing hovered".
                match (packed & u64::from(u32::MAX)) as u32 {
                    u32::MAX => crate::host::Hover::Nothing,
                    id => crate::host::Hover::Param(tutti_param::ParamId::new(id)),
                }
            })
        };
        Notices {
            #[cfg(feature = "unstable-drafts")]
            hovered,
            #[cfg(feature = "unstable-drafts")]
            mini_curve: crate::ext::mini_curve_display::MiniCurveChanged::from_bits_retain(word(
                Word::MiniCurve,
            )),
            #[cfg(feature = "unstable-drafts")]
            triggers: crate::ext::triggers::TriggerRescan::from_bits_retain(word(Word::Triggers)),
            #[cfg(feature = "unstable-drafts")]
            mini_curve_dynamic: word(Word::MiniCurveDynamic).checked_sub(1).map(|v| v == 1),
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
    #[inline]
    pub(crate) fn enter_process(&self, plugin: *const clap_plugin) {
        self.processing.enter(plugin);
    }

    #[inline]
    pub(crate) fn leave_process(&self) {
        self.processing.leave();
    }

    /// The plugin whose `process` the calling thread is inside, if it is: it holds the role and is in the
    /// call.
    pub(crate) fn processing_here(&self) -> Option<*const clap_plugin> {
        let plugin = self.processing.get();
        (!plugin.is_null() && self.is_audio_thread()).then_some(plugin)
    }

    /// Claims the one `request_exec` there may be at a time; `false` when one is running.
    pub(crate) fn begin_exec(&self) -> bool {
        self.exec_busy.begin()
    }

    pub(crate) fn end_exec(&self) {
        self.exec_busy.end();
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

    /// Marks the plugin used: a call that counts as a use is about to reach it.
    pub(crate) fn mark_used(&self) {
        self.used.store(true, Ordering::Relaxed);
    }

    /// Whether a call that counts as a use has reached the plugin.
    pub(crate) fn is_used(&self) -> bool {
        self.used.load(Ordering::Relaxed)
    }

    /// Records the render mode the plugin took.
    pub(crate) fn set_offline(&self, offline: bool) {
        self.offline.store(offline, Ordering::Release);
    }

    /// Marks the calling thread, the role's holder, as inside an audio-thread call into the plugin, until the
    /// [`AudioCall`] drops: every `[audio-thread]` call the binding makes for the holder goes through this.
    #[inline]
    pub(crate) fn audio_call(&self) -> AudioCall<'_> {
        self.audio_call.store(true, Ordering::Relaxed);
        AudioCall {
            host_state: self,
            _scope: self.realtime_scope(),
        }
    }

    /// The scope audio-thread code runs in: none for a plugin that renders offline, which may block
    /// there.
    pub(crate) fn realtime_scope(&self) -> Option<RealtimeScope> {
        (!self.offline.load(Ordering::Acquire)).then(RealtimeScope::enter)
    }

    /// Whether the calling thread holds the role through `enter`/`enter_on_main_thread` and is inside a call into the
    /// plugin as the audio thread. Another thread than the plugin's is the audio thread for as long as it
    /// holds the role; the plugin's own thread only inside the `AudioThread`'s calls, because between them
    /// the app makes main-thread calls on it.
    fn in_audio_call(&self) -> bool {
        self.holds_via_enter()
            && (!self.main.is_current() || self.audio_call.load(Ordering::Relaxed))
    }

    /// Whether the calling thread is on a realtime path: it is the audio thread through `enter` or
    /// `enter_on_main_thread`, or is inside a `RealtimeScope`.
    pub(crate) fn is_realtime(&self) -> bool {
        self.in_audio_call() || RealtimeScope::is_inside()
    }

    /// Whether a callback may touch main-thread state: the main thread, and not inside an audio call (the
    /// plugin's own thread that runs `process` through `enter_on_main_thread` is refused there, and accepted while the
    /// app calls the plugin's main-thread methods).
    pub(crate) fn is_main_context(&self) -> bool {
        self.main.is_current() && !self.in_audio_call()
    }

    /// [`is_main_context`](Self::is_main_context), counting a refusal in [`misthreaded`](Self::misthreaded):
    /// the check of a callback that is `[main-thread]` and has no other answer on another thread.
    pub(crate) fn require_main_context(&self) -> bool {
        self.is_main_context() || self.refuse_thread()
    }
}

/// A call into the plugin as the audio thread, from [`HostState::audio_call`]. It is inside a
/// [`RealtimeScope`] (nested in the app's own, if it entered one) unless the plugin renders offline, and a
/// host callback the plugin makes on its own thread meanwhile (`enter_on_main_thread`) is the audio thread's,
/// not the main thread's.
pub(crate) struct AudioCall<'a> {
    host_state: &'a HostState,
    // Dropped after the mark is cleared (`Drop::drop` runs before the fields drop).
    _scope: Option<RealtimeScope>,
}

impl Drop for AudioCall<'_> {
    #[inline]
    fn drop(&mut self) {
        self.host_state.audio_call.store(false, Ordering::Relaxed);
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
        assert_eq!(host_state.panicked(), 1);
        // The unwinder's own frees are the baseline; a dropped payload would add to them.
        let baseline = unwinder_frees();
        assert!(
            during <= baseline,
            "the payload was freed on the pool thread: {during}"
        );
        assert_eq!(
            frees_during(|| host_state.drain_panics()),
            1,
            "freed by the drain"
        );
    }

    #[test]
    fn more_panics_than_the_ring_holds_are_never_freed_on_a_realtime_thread_and_never_wait() {
        std::panic::set_hook(Box::new(|_| {}));
        // SAFETY: the test is the main thread of its own `HostState`.
        let main = unsafe { MainThreadMarker::new_unchecked() }.thread();
        let host_state = HostState::new(InstanceId::next(), main, tutti_rt_log::channel(0).0);
        let panics = RING + 2;
        let during = frees_during(|| {
            let _scope = RealtimeScope::enter();
            for _ in 0..panics {
                host_state.guarded((), || panic!("a callback panics"));
            }
        });
        assert_eq!(host_state.panicked(), panics as u64);
        // The unwinder's own frees per caught panic are the baseline; a payload freed would add to them.
        let baseline = unwinder_frees();
        assert!(
            during <= baseline * panics as u64,
            "a payload was freed under the scope: {during}"
        );
        let drained = frees_during(|| host_state.drain_panics());
        assert_eq!(
            drained, RING as u64,
            "the ring held its capacity of payloads; the rest were forgotten"
        );
    }
}
