//! `clap_host_context_menu`: the plugin asks the app's [`HostContextMenu`](crate::HostContextMenu)
//! on the main thread; the plugin's own builder is wrapped as the same builder trait the app implements.

use clap_sys::ext::context_menu::{
    clap_context_menu_builder, clap_context_menu_target, clap_host_context_menu,
};
use clap_sys::host::clap_host;
use clap_sys::id::clap_id;

use super::{app_trait, block};
use crate::ext::context_menu::{PluginBuilder, target_of};
use crate::id::Id;

pub(super) static CONTEXT_MENU: clap_host_context_menu = clap_host_context_menu {
    populate: Some(populate),
    perform: Some(perform),
    can_popup: Some(can_popup),
    popup: Some(popup),
};

unsafe extern "C" fn populate(
    host: *const clap_host,
    target: *const clap_context_menu_target,
    builder: *const clap_context_menu_builder,
) -> bool {
    // SAFETY: the plugin passes the `clap_host` it was given.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        // SAFETY: the plugin passes null or a target valid for the call.
        let Ok(target) = (unsafe { target_of(target) }) else {
            return false;
        };
        // SAFETY: the plugin passes a builder valid for this call.
        let Some(builder) = (unsafe { builder.as_ref() }) else {
            return false;
        };
        let id = block.host_state.id;
        // SAFETY: the builder is the plugin's for the length of this call, which the wrapper lives in.
        let mut wrapped = unsafe { PluginBuilder::new(builder) };
        app_trait(block, &block.context_menu, false, |menu| {
            menu.populate(id, target, &mut wrapped)
        })
    })
}

unsafe extern "C" fn perform(
    host: *const clap_host,
    target: *const clap_context_menu_target,
    action_id: clap_id,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        // SAFETY: the plugin passes null or a target valid for the call.
        let Ok(target) = (unsafe { target_of(target) }) else {
            return false;
        };
        let Some(action) = Id::new(action_id) else {
            return false;
        };
        let id = block.host_state.id;
        app_trait(block, &block.context_menu, false, |menu| {
            menu.perform(id, target, action)
        })
    })
}

unsafe extern "C" fn can_popup(host: *const clap_host) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        let id = block.host_state.id;
        app_trait(block, &block.context_menu, false, |menu| menu.can_popup(id))
    })
}

unsafe extern "C" fn popup(
    host: *const clap_host,
    target: *const clap_context_menu_target,
    screen_index: i32,
    x: i32,
    y: i32,
) -> bool {
    // SAFETY: as above.
    let Some(block) = (unsafe { block(host) }) else {
        return false;
    };
    block.host_state.guarded(false, || {
        // SAFETY: the plugin passes null or a target valid for the call.
        let Ok(target) = (unsafe { target_of(target) }) else {
            return false;
        };
        let id = block.host_state.id;
        app_trait(block, &block.context_menu, false, |menu| {
            menu.popup(id, target, screen_index, x, y)
        })
    })
}
