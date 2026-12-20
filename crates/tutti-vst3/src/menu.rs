//! Private: the `IContextMenu` a plugin is lent by `createContextMenu` (`ivstcontextmenu.h`).
//!
//! The menu is a [`PinnedWrapper`]: the plugin may keep it past the call that made it, so a count never frees
//! it. The instance keeps at most [`MAX_MENUS`] in a registry on its main-only state; a menu the plugin has
//! released (the registry holds the only count) is ended and retired when the next request needs room, and
//! every menu is ended when the plugin is dropped. Ending takes the builder, the host's items and the
//! plugin's targets out of the menu on the main thread, so they drop there; an ended menu answers
//! `kResultFalse` and touches nothing. The menu is also the target of the host's items: `getItem` hands it
//! out for them, and `executeMenuItem(tag)` runs the builder's [`run_host_item`](ContextMenuBuilder).
//!
//! `popup` calls the builder inside the menu's cell, and the plugin's `executeMenuItem` only after the cell
//! is free again, so the plugin's target may call the menu.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tutti_vst3_sys::Steinberg::Vst::{
    IContextMenu, IContextMenuItem, IContextMenuTarget, IContextMenuTargetTrait, IContextMenuTrait,
};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kOutOfMemory, kResultFalse, kResultOk, tresult};
use tutti_vst3_sys::{Class, ComPtr, ComRef, PinnedWrapper};

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_units::Losses;

use crate::ext::context_menu::{
    ContextMenuBuilder, ContextMenuItem, ItemFlags, MAX_ITEMS, MAX_MENUS,
};
use crate::main_cell::MainCell;
use crate::parking::retire;
use crate::shared::Shared;
use crate::text::{to_string128, utf16};

struct PluginItem {
    item: ContextMenuItem,
    target: ComPtr<IContextMenuTarget>,
}

/// What only the main thread touches of a menu.
pub(crate) struct MenuState {
    builder: Box<dyn ContextMenuBuilder>,
    host: Vec<ContextMenuItem>,
    plugin: Vec<PluginItem>,
}

impl MenuState {
    pub(crate) fn new(mut builder: Box<dyn ContextMenuBuilder>) -> Self {
        let mut host = builder.host_items();
        host.truncate(MAX_ITEMS);
        Self {
            builder,
            host,
            plugin: Vec::new(),
        }
    }

    fn count(&self) -> usize {
        self.host.len() + self.plugin.len()
    }
}

pub(crate) struct Menu {
    shared: Arc<Shared>,
    ended: AtomicBool,
    /// The address of the menu's own `IContextMenuTarget` face, set once the wrapper exists: the host's items
    /// hand it out. The wrapper is pinned, so the address stays valid.
    this: AtomicUsize,
    state: MainCell<MenuState>,
}

impl Class for Menu {
    type Interfaces = (IContextMenu, IContextMenuTarget);
}

fn item_of(item: &ContextMenuItem) -> IContextMenuItem {
    IContextMenuItem {
        name: to_string128(&item.name),
        tag: item.tag,
        flags: item.flags.bits() as i32,
    }
}

impl Menu {
    /// A menu over `state`, with its cell emptied so the caller arms it (a recycled menu is armed the same way).
    pub(crate) fn new(
        shared: &Arc<Shared>,
        main: MainThreadId,
        state: MenuState,
    ) -> PinnedWrapper<Menu> {
        let wrapper = PinnedWrapper::new(Menu {
            shared: Arc::clone(shared),
            ended: AtomicBool::new(false),
            this: AtomicUsize::new(0),
            state: MainCell::new(main, state),
        });
        if let Some(face) = wrapper.as_com_ref::<IContextMenuTarget>() {
            wrapper
                .this
                .store(face.as_ptr() as usize, Ordering::Release);
        }
        wrapper
    }

    /// Arms a menu taken back from the lot; the state comes back when the menu is busy or off the main thread.
    pub(crate) fn rearm(&self, state: MenuState) -> Result<(), MenuState> {
        self.state.arm(&self.shared, state)?;
        self.ended.store(false, Ordering::Release);
        Ok(())
    }

    /// Ends the menu: inert from here, the state taken out on the main thread.
    pub(crate) fn end(&self, main: MainThreadMarker) {
        self.ended.store(true, Ordering::Release);
        drop(self.state.take(main));
    }

    fn live(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }

    /// Ends the menu from a host callback: as [`end`](Self::end), where the caller is in the main-thread
    /// context. False when the menu is busy or the call is off the main thread.
    fn end_here(&self) -> bool {
        self.ended.store(true, Ordering::Release);
        match self.state.release(&self.shared) {
            Some(state) => {
                drop(state);
                true
            }
            None => false,
        }
    }

    /// `body` on the state under the panic guard; `refusal` when the menu cannot run it.
    fn on_state<R: Copy>(&self, refusal: R, body: impl FnOnce(&mut MenuState) -> R) -> R {
        if !self.live() {
            return refusal;
        }
        self.shared.guarded(refusal, || {
            self.state.with(&self.shared, body).unwrap_or(refusal)
        })
    }

    /// The host's own target, with a count for the plugin.
    fn own_target(&self) -> Option<ComPtr<IContextMenuTarget>> {
        let address = self.this.load(Ordering::Acquire) as *mut IContextMenuTarget;
        // SAFETY: set from the pinned wrapper's own face, which is never freed.
        unsafe { ComRef::from_raw(address) }.map(|face| face.to_com_ptr())
    }
}

impl IContextMenuTrait for Menu {
    unsafe fn getItemCount(&self) -> i32 {
        self.on_state(0, |s| s.count() as i32)
    }

    unsafe fn getItem(
        &self,
        index: i32,
        item: *mut IContextMenuItem,
        target: *mut *mut IContextMenuTarget,
    ) -> tresult {
        if item.is_null() || index < 0 {
            return kInvalidArgument;
        }
        let index = index as usize;
        let own = self.own_target();
        self.on_state(kResultFalse, |s| {
            let (written, given) = if let Some(host) = s.host.get(index) {
                (item_of(host), own.clone())
            } else if let Some(plugin) = s.plugin.get(index - s.host.len()) {
                (item_of(&plugin.item), Some(plugin.target.clone()))
            } else {
                return kInvalidArgument;
            };
            // SAFETY: the plugin's out-parameters, non-null for `item` (checked) and checked for `target`.
            unsafe {
                item.write(written);
                if !target.is_null() {
                    target.write(given.map_or(std::ptr::null_mut(), ComPtr::into_raw));
                }
            }
            kResultOk
        })
    }

    unsafe fn addItem(
        &self,
        item: *const IContextMenuItem,
        target: *mut IContextMenuTarget,
    ) -> tresult {
        if item.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: non-null, the plugin's item, read for the call.
        let item = unsafe { &*item };
        // SAFETY: null or the plugin's target.
        let Some(target) = (unsafe { ComRef::from_raw(target) }) else {
            return kInvalidArgument;
        };
        let Some(name) = utf16(&item.name) else {
            return kInvalidArgument;
        };
        let entry = ContextMenuItem {
            name,
            tag: item.tag,
            flags: ItemFlags::from_bits_truncate(item.flags as u32),
        };
        let target = target.to_com_ptr();
        self.on_state(kResultFalse, |s| {
            if s.count() >= MAX_ITEMS {
                self.shared.commands_lost.add(Losses::lost(1));
                return kOutOfMemory;
            }
            s.plugin.push(PluginItem {
                item: entry,
                target,
            });
            kResultOk
        })
    }

    unsafe fn removeItem(
        &self,
        item: *const IContextMenuItem,
        target: *mut IContextMenuTarget,
    ) -> tresult {
        if item.is_null() {
            return kInvalidArgument;
        }
        // SAFETY: non-null, the plugin's item.
        let tag = unsafe { (*item).tag };
        self.on_state(kResultFalse, |s| {
            let at = s.plugin.iter().position(|p| {
                p.item.tag == tag && (target.is_null() || p.target.as_ptr() == target)
            });
            match at {
                Some(at) => {
                    s.plugin.remove(at);
                    kResultOk
                }
                None => kResultFalse,
            }
        })
    }

    unsafe fn popup(&self, x: i32, y: i32) -> tresult {
        if !self.live() {
            return kResultFalse;
        }
        let chosen = self.shared.guarded(None, || {
            self.state
                .with(&self.shared, |s| {
                    let items: Vec<ContextMenuItem> = s
                        .host
                        .iter()
                        .cloned()
                        .chain(s.plugin.iter().map(|p| p.item.clone()))
                        .collect();
                    let at = s.builder.popup(&items, x, y)?;
                    if let Some(host) = s.host.get(at) {
                        let tag = host.tag;
                        s.builder.run_host_item(tag);
                        None
                    } else {
                        let plugin = s.plugin.get(at - s.host.len())?;
                        Some((plugin.target.clone(), plugin.item.tag))
                    }
                })
                .flatten()
        });
        if let Some((target, tag)) = chosen {
            self.shared.guarded(kResultFalse, || {
                // SAFETY: the plugin's own target, kept by the clone, on the main thread, with the cell free.
                unsafe { target.executeMenuItem(tag) }
            });
        }
        kResultOk
    }
}

impl IContextMenuTargetTrait for Menu {
    unsafe fn executeMenuItem(&self, tag: i32) -> tresult {
        self.on_state(kResultFalse, |s| {
            let known = s.host.iter().any(|h| h.tag == tag);
            if known && s.builder.run_host_item(tag) {
                kResultOk
            } else {
                kResultFalse
            }
        })
    }
}

/// The menus an instance has lent, at most [`MAX_MENUS`].
#[derive(Default)]
pub(crate) struct Registry {
    menus: Vec<PinnedWrapper<Menu>>,
}

impl Registry {
    /// A menu over `state` for the plugin, with the count the plugin owns; null when there is no room (the
    /// loss is counted).
    pub(crate) fn make(
        &mut self,
        shared: &Arc<Shared>,
        main: MainThreadId,
        state: MenuState,
    ) -> *mut IContextMenu {
        // A menu the plugin released holds only the registry's count: it ends here, on the main thread.
        let mut at = 0;
        while at < self.menus.len() {
            if self.menus[at].ref_count() <= 1 && self.menus[at].end_here() {
                let menu = self.menus.swap_remove(at);
                let touched = menu.count_touched();
                retire(Some(shared.lot()), menu, touched);
            } else {
                at += 1;
            }
        }
        if self.menus.len() >= MAX_MENUS {
            shared.commands_lost.add(Losses::lost(1));
            return std::ptr::null_mut();
        }
        let menu = match shared.lot().take::<PinnedWrapper<Menu>>() {
            Some(menu) => match menu.rearm(state) {
                Ok(()) => menu,
                Err(state) => {
                    retire(Some(shared.lot()), menu, true);
                    Menu::new(shared, main, state)
                }
            },
            None => Menu::new(shared, main, state),
        };
        let given = menu
            .to_com_ptr::<IContextMenu>()
            .map_or(std::ptr::null_mut(), ComPtr::into_raw);
        self.menus.push(menu);
        given
    }

    /// Ends every menu when the plugin ends.
    pub(crate) fn end_all(&mut self, shared: &Arc<Shared>, main: MainThreadMarker) {
        for menu in self.menus.drain(..) {
            menu.end(main);
            // The plugin owns a count of its own (the one `createContextMenu` gave it) until it releases it.
            let touched = menu.count_touched() || menu.ref_count() > 1;
            retire(Some(shared.lot()), menu, touched);
        }
    }
}
