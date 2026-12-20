//! Private: the `IContextMenu` a plugin is lent by `createContextMenu` (`ivstcontextmenu.h`).
//!
//! The menu is a [`PinnedWrapper`]: the plugin may keep it past the call that made it, so a count never frees
//! it. The instance keeps at most [`MAX_MENUS`] in a registry on its main-only state; a menu whose count is
//! back at the registry's own (the plugin released the one it was given) is ended and parked at the next
//! request, before the cap is tested, and every menu is ended, before the plugin is terminated, when the plugin
//! is dropped.
//! Ending takes the builder, the host's items and the plugin's targets out of the menu on the main thread (when
//! a call runs inside the menu, as it returns), so they drop there; an ended menu answers `kResultFalse` and
//! touches nothing. An ended menu is never freed before the module unloads. One whose count is at the
//! registry's own is armed again for the next request (the count is evidence, not proof: a stale reference
//! then reaches a live menu, never freed memory); one the plugin still holds stays registered, and is parked
//! for good when the plugin ends.
//! The menu is also the target of the host's items: `getItem` hands it out for them, and
//! `executeMenuItem(tag)` runs the menu's [`run_host_item`](HostMenu).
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

use crate::ext::context_menu::{ContextMenuItem, HostMenu, ItemFlags, MAX_ITEMS, MAX_MENUS};
use crate::main_cell::MainCell;
use crate::parking::{retire, standing};
use crate::shared::Shared;
use crate::text::{to_string128, utf16};

struct PluginItem {
    item: ContextMenuItem,
    /// Absent for a separator or a group item, which have nothing to execute.
    target: Option<ComPtr<IContextMenuTarget>>,
}

/// What only the main thread touches of a menu.
pub(crate) struct MenuState {
    builder: Box<dyn HostMenu>,
    host: Vec<ContextMenuItem>,
    plugin: Vec<PluginItem>,
}

impl MenuState {
    pub(crate) fn new(shared: &Shared, mut builder: Box<dyn HostMenu>) -> Self {
        let mut host = builder.host_items();
        if host.len() > MAX_ITEMS {
            shared
                .menus_lost
                .add(Losses::lost((host.len() - MAX_ITEMS) as u64));
            host.truncate(MAX_ITEMS);
        }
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
        // The bits the plugin gave, unknown ones too: `getItem` hands back what `addItem` took.
        flags: item.flags.bits() as i32,
    }
}

impl Menu {
    /// A menu over `state`.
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

    /// Arms an ended menu again with `state`, for the next request: the plugin's references are balanced (the
    /// caller checked the count). False, with the menu left as it was, when the caller is not in the
    /// main-thread context or a call is still running inside the menu.
    fn rearm(&self, state: MenuState) -> Result<(), MenuState> {
        self.state.put_here(&self.shared, state)?;
        self.ended.store(false, Ordering::Release);
        Ok(())
    }

    /// Ends the menu: inert from here, the state dropped on the main thread (when a call runs inside the
    /// menu, as that call returns).
    pub(crate) fn end(&self, main: MainThreadMarker) {
        self.ended.store(true, Ordering::Release);
        self.state.end(main);
    }

    fn live(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }

    /// Ends the menu from a host callback: as [`end`](Self::end), where the caller is in the main-thread
    /// context. False when the call is off the main thread (the menu is left as it was).
    fn end_here(&self) -> bool {
        if !self.state.end_here(&self.shared) {
            return false;
        }
        self.ended.store(true, Ordering::Release);
        true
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
        // SAFETY: set from this menu's own face; `&self` is alive, so the allocation the face points into is.
        unsafe { ComRef::from_raw(address) }.map(|face| face.to_com_ptr())
    }
}

/// Whether an item has nothing to execute: a separator or a group's start or end.
fn is_structure(flags: ItemFlags) -> bool {
    flags.bits() & (ItemFlags::SEPARATOR.bits() | 1 << 3 | 1 << 4) != 0
}

/// Whether the user may choose an item: not disabled, not a separator.
fn is_selectable(flags: ItemFlags) -> bool {
    !flags.intersects(ItemFlags::DISABLED | ItemFlags::SEPARATOR)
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
                (item_of(&plugin.item), plugin.target.clone())
            } else {
                return kInvalidArgument;
            };
            // SAFETY: the plugin's out-parameters, non-null for `item` (checked) and checked for `target`.
            unsafe {
                item.write(written);
                if !target.is_null() {
                    // "Target could be not assigned": a separator or group item has none.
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
        let Some(name) = utf16(&item.name) else {
            return kInvalidArgument;
        };
        let entry = ContextMenuItem {
            name,
            tag: item.tag,
            flags: ItemFlags::from_bits_retain(item.flags as u32),
        };
        // SAFETY: null or the plugin's target.
        let target = unsafe { ComRef::from_raw(target) }.map(|t| t.to_com_ptr());
        // A selectable item with nothing to execute has no meaning; a separator or a group item has none.
        if target.is_none() && !is_structure(entry.flags) {
            return kInvalidArgument;
        }
        self.on_state(kResultFalse, |s| {
            if s.count() >= MAX_ITEMS {
                self.shared.menus_lost.add(Losses::lost(1));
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
        // The removed target is released after the menu's cell is free again.
        let removed = if self.live() {
            self.shared.guarded(None, || {
                self.state
                    .with(&self.shared, |s| {
                        let at = s.plugin.iter().position(|p| {
                            p.item.tag == tag
                                && (target.is_null()
                                    || p.target.as_ref().is_some_and(|t| t.as_ptr() == target))
                        })?;
                        Some(s.plugin.remove(at))
                    })
                    .flatten()
            })
        } else {
            None
        };
        if removed.is_some() {
            kResultOk
        } else {
            kResultFalse
        }
    }

    unsafe fn popup(&self, x: i32, y: i32) -> tresult {
        if !self.live() {
            return kResultFalse;
        }
        // `None`: the menu could not be shown (the wrong thread, a busy cell, an ended menu). `Some(None)`:
        // it was shown and nothing was chosen, or the choice ran a host item.
        let shown = self.shared.guarded(None, || {
            self.state.with(&self.shared, |s| {
                let items: Vec<ContextMenuItem> = s
                    .host
                    .iter()
                    .cloned()
                    .chain(s.plugin.iter().map(|p| p.item.clone()))
                    .collect();
                let at = s.builder.popup(&items, x, y)?;
                // An index outside the list, a disabled item and a separator are a dismissal.
                let chosen = items.get(at).filter(|i| is_selectable(i.flags))?;
                if at < s.host.len() {
                    s.builder.run_host_item(chosen.tag);
                    None
                } else {
                    let target = s.plugin.get(at - s.host.len())?.target.clone()?;
                    Some((target, chosen.tag))
                }
            })
        });
        let Some(chosen) = shown else {
            return kResultFalse;
        };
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
            let known = s
                .host
                .iter()
                .any(|h| h.tag == tag && is_selectable(h.flags));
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
    /// loss is counted). A menu the plugin released is armed again; one it still holds is never reused.
    pub(crate) fn make(
        &mut self,
        shared: &Arc<Shared>,
        main: MainThreadId,
        state: MenuState,
    ) -> *mut IContextMenu {
        // A menu the plugin seems to have released holds only the registry's count: the count decides only
        // whether there is room. The menu is ended here, on the main thread, and parked.
        let mut at = 0;
        while at < self.menus.len() {
            if self.menus[at].ref_count() <= 1 && self.menus[at].end_here() {
                let menu = self.menus.swap_remove(at);
                let fate = standing(&menu);
                retire(Some(shared.lot()), menu, fate);
            } else {
                at += 1;
            }
        }
        if self.menus.len() >= MAX_MENUS {
            shared.menus_lost.add(Losses::lost(1));
            return std::ptr::null_mut();
        }
        let menu = match shared.lot().take::<PinnedWrapper<Menu>>() {
            Some(parked) => match parked.rearm(state) {
                Ok(()) => parked,
                Err(state) => {
                    let fate = standing(&parked);
                    retire(Some(shared.lot()), parked, fate);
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

    /// Ends every menu when the plugin ends. Each is parked: the plugin owns a count of its own (the one
    /// `createContextMenu` gave it) until it releases it, and a thread of the plugin may be inside a call.
    pub(crate) fn end_all(&mut self, shared: &Arc<Shared>, main: MainThreadMarker) {
        for menu in self.menus.drain(..) {
            menu.end(main);
            let fate = standing(&menu);
            retire(Some(shared.lot()), menu, fate);
        }
    }
}
