//! What the draft extensions keep for one instance.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use tutti_rt_main_thread::current_thread_id;

use super::{PendingNotices, Word};
use crate::busy::Busy;
use crate::cookie_epoch::Epoch;
use crate::ext::background_progress::Jobs;
use crate::ext::scratch_memory::ScratchPool;

pub(crate) struct Drafts {
    /// The trigger cookie epoch: bumped by `triggers.rescan(ALL)`.
    pub(crate) trigger_epoch: Epoch,
    /// Whether the plugin subscribed to the host's undo context (`undo.set_wants_context_updates`).
    pub(crate) undo_subscribed: AtomicBool,
    /// Whether the created gui is a webview (`WindowApi::Webview`).
    pub(crate) gui_webview: AtomicBool,
    /// Whether the app said the mini curve is observed (`set_observed`); `render` is refused while not.
    pub(crate) mini_curve_observed: AtomicBool,
    /// The OS thread running the plugin's `activate` right now (0 for none): the one thread a
    /// `[main-thread & being-activated]` call is accepted from.
    activating: AtomicUsize,
    /// The bytes the plugin's last `scratch_memory.reserve` got; 0 for none.
    pub(crate) scratch_reserved: AtomicU32,
    /// The app's scratch pool, if it gave one.
    pub(crate) scratch: Option<ScratchPool>,
    /// Whether a background save or load holds the state slot.
    pub(crate) state_busy: Busy,
    /// The background jobs of the instance the host's `background_progress` answers for.
    pub(crate) jobs: Jobs,
}

impl Drafts {
    pub(crate) fn new() -> Self {
        Self {
            trigger_epoch: Epoch::new(),
            undo_subscribed: AtomicBool::new(false),
            gui_webview: AtomicBool::new(false),
            mini_curve_observed: AtomicBool::new(false),
            activating: AtomicUsize::new(0),
            scratch_reserved: AtomicU32::new(0),
            scratch: None,
            state_busy: Busy::new(),
            jobs: Jobs::default(),
        }
    }

    /// Marks the calling thread as the one running the plugin's `activate` (`false` ends it).
    pub(crate) fn set_activating(&self, on: bool) {
        let who = if on { current_thread_id().get() } else { 0 };
        self.activating.store(who, Ordering::SeqCst);
    }

    /// Whether the calling thread is inside the plugin's `activate`.
    pub(crate) fn is_activating_here(&self) -> bool {
        self.activating.load(Ordering::SeqCst) == current_thread_id().get()
    }

    /// Ends the scratch reservation (deactivating releases it).
    pub(crate) fn release_scratch(&self) {
        self.scratch_reserved.store(0, Ordering::Release);
    }

    /// `triggers.rescan(flags)`: ends the trigger epoch when `ALL` is among them, then raises the flags. The
    /// caller must wake the app if this returns true (once per take).
    pub(crate) fn rescan_triggers(&self, notices: &PendingNotices, ends: bool, flags: u32) -> bool {
        notices.rescan(&self.trigger_epoch, ends, Word::Triggers, flags)
    }
}
