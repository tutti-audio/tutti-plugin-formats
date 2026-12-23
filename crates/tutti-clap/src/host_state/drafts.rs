//! What the draft extensions keep for one instance.

use std::sync::atomic::AtomicBool;

pub(crate) struct Drafts {
    /// Whether the plugin subscribed to the host's undo context (`undo.set_wants_context_updates`).
    pub(crate) undo_subscribed: AtomicBool,
}

impl Drafts {
    pub(crate) fn new() -> Self {
        Self {
            undo_subscribed: AtomicBool::new(false),
        }
    }
}
