//! The gui the plugin has created, for the callbacks that ask from any thread.

use std::sync::atomic::{AtomicU8, Ordering};

/// What kind of gui is created.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum GuiKind {
    /// No gui is created.
    None,
    /// An embedded gui with a native window.
    Embedded,
    Floating,
    /// An embedded gui that is a webview (`WindowApi::Webview`).
    #[cfg(feature = "unstable-drafts")]
    Webview,
}

/// The created gui's [`GuiKind`], written by the main thread and read from any.
pub(crate) struct CreatedGui(AtomicU8);

impl CreatedGui {
    pub(crate) fn new() -> Self {
        Self(AtomicU8::new(GuiKind::None as u8))
    }

    pub(crate) fn kind(&self) -> GuiKind {
        match self.0.load(Ordering::Acquire) {
            k if k == GuiKind::Embedded as u8 => GuiKind::Embedded,
            k if k == GuiKind::Floating as u8 => GuiKind::Floating,
            #[cfg(feature = "unstable-drafts")]
            k if k == GuiKind::Webview as u8 => GuiKind::Webview,
            _ => GuiKind::None,
        }
    }

    pub(crate) fn set(&self, kind: GuiKind) {
        self.0.store(kind as u8, Ordering::Release);
    }
}
