//! What the draft extensions keep for one instance.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::busy::Busy;
use crate::ext::background_progress::Jobs;
use crate::ext::scratch_memory::ScratchPool;

pub(crate) struct Drafts {
    /// Whether the plugin subscribed to the host's undo context (`undo.set_wants_context_updates`).
    pub(crate) undo_subscribed: AtomicBool,
    /// Whether the app said the mini curve is observed (`set_observed`); `render` is refused while not.
    pub(crate) mini_curve_observed: AtomicBool,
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
            undo_subscribed: AtomicBool::new(false),
            mini_curve_observed: AtomicBool::new(false),
            scratch_reserved: AtomicU32::new(0),
            scratch: None,
            state_busy: Busy::new(),
            jobs: Jobs::default(),
        }
    }

    /// Ends the scratch reservation (deactivating releases it).
    pub(crate) fn release_scratch(&self) {
        self.scratch_reserved.store(0, Ordering::Release);
    }
}
