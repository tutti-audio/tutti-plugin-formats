//! Which thread is which: the main thread, the holder of the audio-thread role, and what the holder is
//! doing.

#[cfg(feature = "unstable-drafts")]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::{AtomicBool, Ordering};

use clap_sys::plugin::clap_plugin;
use tutti_rt_main_thread::{MainThreadId, current_thread_id};
use tutti_rt_scope::RealtimeScope;

use crate::role_token::{ExecGate, HolderToken, ProcessingMark, VIA_ENTER};

pub(crate) struct Threads {
    pub(crate) main: MainThreadId,
    /// Who holds the audio-thread role.
    holder: HolderToken,
    /// Whether the thread that holds the role is inside an [`AudioCall`]. Read only when that thread is the
    /// plugin's own (`Plugin::enter_on_main_thread`), and only by it.
    audio_call: AtomicBool,
    /// Whether the plugin took the offline render mode.
    offline: AtomicBool,
    /// The plugin whose `process` the role's holder is inside; null outside `process`.
    pub(crate) processing: ProcessingMark,
    /// The OS thread running the plugin's `activate` right now (0 for none): the one thread a
    /// `[main-thread & being-activated]` call is accepted from.
    #[cfg(feature = "unstable-drafts")]
    activating: AtomicUsize,
    /// Whether a `thread_pool.request_exec` is running.
    pub(crate) exec: ExecGate,
}

impl Threads {
    pub(crate) fn new(main: MainThreadId) -> Self {
        Self {
            main,
            holder: HolderToken::new(),
            audio_call: AtomicBool::new(false),
            offline: AtomicBool::new(false),
            processing: ProcessingMark::new(),
            #[cfg(feature = "unstable-drafts")]
            activating: AtomicUsize::new(0),
            exec: ExecGate::new(),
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

    /// The plugin whose `process` the calling thread is inside, if it is: it holds the role and is in the
    /// call.
    pub(crate) fn processing_here(&self) -> Option<*const clap_plugin> {
        let plugin = self.processing.get();
        (!plugin.is_null() && self.is_audio_thread()).then_some(plugin)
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
            threads: self,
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
}

#[cfg(feature = "unstable-drafts")]
impl Threads {
    /// Marks the calling thread as the one running the plugin's `activate` (`false` ends it).
    pub(crate) fn set_activating(&self, on: bool) {
        let who = if on { current_thread_id().get() } else { 0 };
        self.activating.store(who, Ordering::SeqCst);
    }

    /// Whether the calling thread is inside the plugin's `activate`.
    pub(crate) fn is_activating_here(&self) -> bool {
        self.activating.load(Ordering::SeqCst) == current_thread_id().get()
    }
}

/// A call into the plugin as the audio thread, from [`Threads::audio_call`]. It is inside a
/// [`RealtimeScope`] (nested in the app's own, if it entered one) unless the plugin renders offline, and a
/// host callback the plugin makes on its own thread meanwhile (`enter_on_main_thread`) is the audio thread's,
/// not the main thread's.
pub(crate) struct AudioCall<'a> {
    threads: &'a Threads,
    // Dropped after the mark is cleared (`Drop::drop` runs before the fields drop).
    _scope: Option<RealtimeScope>,
}

impl Drop for AudioCall<'_> {
    #[inline]
    fn drop(&mut self) {
        self.threads.audio_call.store(false, Ordering::Relaxed);
    }
}
