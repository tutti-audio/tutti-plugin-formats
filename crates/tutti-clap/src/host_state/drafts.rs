//! What the draft extensions keep for one instance.

use std::sync::atomic::AtomicBool;

use crate::busy::Busy;
use crate::ext::background_progress::Jobs;

pub(crate) struct Drafts {
    /// Whether the plugin subscribed to the host's undo context (`undo.set_wants_context_updates`).
    pub(crate) undo_subscribed: AtomicBool,
    /// Whether the app said the mini curve is observed (`set_observed`); `render` is refused while not.
    pub(crate) mini_curve_observed: AtomicBool,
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
            state_busy: Busy::new(),
            jobs: Jobs::default(),
        }
    }
}
