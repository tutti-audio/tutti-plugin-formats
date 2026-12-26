//! `clap_host_gui`: a plugin's gui requests. The ones that answer reach the app's
//! [`HostGui`](crate::HostGui) on the main thread; off it they are recorded as a level;
//! `resize_hints_changed` and `closed` are levels from any thread.

use clap_sys::ext::gui::clap_host_gui;
use clap_sys::host::clap_host;

use super::{HostBlock, app_trait, block, raise_bits, wake};
use crate::ext::gui::GuiSize;
use crate::host::Changed;
use crate::host_state::{GuiKind, Word};

pub(super) static GUI: clap_host_gui = clap_host_gui {
    resize_hints_changed: Some(resize_hints_changed),
    request_resize: Some(request_resize),
    request_show: Some(request_show),
    request_hide: Some(request_hide),
    closed: Some(closed),
};

unsafe extern "C" fn resize_hints_changed(host: *const clap_host) {
    // SAFETY: the plugin passes the `clap_host` it was given.
    if let Some(block) = unsafe { block(host) }
        // `[thread-safe & !floating]`: a floating gui has no hints to read.
        && block.host_state.gui.kind() != GuiKind::Floating
    {
        raise_bits(block, Word::Changed, Changed::GUI_RESIZE_HINTS.bits());
    }
}

unsafe extern "C" fn request_resize(host: *const clap_host, width: u32, height: u32) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        // `[thread-safe & !floating]`: a floating gui's request is refused, unrecorded.
        if block.host_state.gui.kind() == GuiKind::Floating {
            return false;
        }
        let size = GuiSize { width, height };
        if block.host_state.threads.is_main_context() {
            let id = block.host_state.id;
            return app_trait(block, &block.gui, false, |gui| gui.request_resize(id, size));
        }
        // Off the main thread the call only has to be acknowledged (gui.h).
        match block.host_state.notices.store_size(size) {
            Some(due) => {
                wake(block, due);
                true
            }
            None => false,
        }
    })
}

/// A `request_show` or `request_hide`: the app's answer on the main thread and true elsewhere, recorded as a level when
/// it is true.
fn request_visible(
    block: &HostBlock,
    shown: bool,
    ask: impl FnOnce(&mut dyn crate::ext::gui::HostGui) -> bool,
) -> bool {
    block.host_state.guarded(false, || {
        if block.host_state.threads.is_main_context()
            && !app_trait(block, &block.gui, false, |gui| ask(gui))
        {
            return false;
        }
        let due = block
            .host_state
            .notices
            .store_latest(Word::GuiVisible, if shown { 2 } else { 1 });
        wake(block, due);
        true
    })
}

unsafe extern "C" fn request_show(host: *const clap_host) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    let id = block.host_state.id;
    request_visible(block, true, |gui| gui.request_show(id))
}

unsafe extern "C" fn request_hide(host: *const clap_host) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    let id = block.host_state.id;
    request_visible(block, false, |gui| gui.request_hide(id))
}

unsafe extern "C" fn closed(host: *const clap_host, was_destroyed: bool) {
    // SAFETY: as above.
    if let Some(block) = unsafe { block(host) } {
        raise_bits(block, Word::GuiClosed, 1 | (u32::from(was_destroyed) << 1));
    }
}
