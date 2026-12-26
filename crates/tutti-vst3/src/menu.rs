//! Private: the `IContextMenu` a plugin is lent by `createContextMenu` (`ivstcontextmenu.h`).
//!
//! The menu is a [`PinnedWrapper`]: the plugin may keep it past the call that made it, so a count
//! never frees it. The instance keeps at most [`MAX_MENUS`] in a registry on its main-only state; a
//! menu whose count is back at the registry's own (the plugin released the one it was given) is
//! ended and parked at the next request, before the cap is tested, and every menu is ended, before
//! the plugin is terminated, when the plugin is dropped. Ending takes the builder, the host's items
//! and the plugin's targets out of the menu on the main thread (when a call runs inside the menu,
//! as it returns), so they drop there; an ended menu answers `kResultFalse` and touches nothing. An
//! ended menu is never freed before the module unloads. One whose count is at the registry's own is
//! armed again for the next request (the count is evidence, not proof: a stale reference then
//! reaches a live menu, never freed memory); one the plugin still holds stays registered, and is
//! parked for good when the plugin ends.
//!
//! A menu whose `popup` the host answered with [`Popup::Later`] is *waiting*: the registry keeps
//! the list `popup` was given, with the targets, and a reference to the menu, so the plugin's
//! `release` does not end it. One menu at most is waiting. It ends when the app runs an item
//! ([`run`]) or dismisses it ([`dismiss`], which the end of the view also calls), when a newer menu
//! starts waiting, and with the plugin.
//!
//! The menu is also the target of the host's items: `getItem` hands it out for them, and
//! `executeMenuItem(tag)` runs the menu's [`run_host_item`](HostMenu).
//!
//! `popup` calls the builder inside the menu's cell, and the plugin's `executeMenuItem` only after
//! the cell is free again, so the plugin's target may call the menu. [`run`] does the same, and
//! calls the target with the registry's cell free too, so the target may ask for another menu.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use tutti_vst3_sys::Steinberg::Vst::{
    IContextMenu, IContextMenuItem, IContextMenuTarget, IContextMenuTargetTrait, IContextMenuTrait,
};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kOutOfMemory, kResultFalse, kResultOk, tresult};
use tutti_vst3_sys::{Class, ComPtr, ComRef, PinnedWrapper};

use tutti_rt_main_thread::{MainThreadId, MainThreadMarker};
use tutti_units::Losses;

use crate::callbacks::MainState;
use crate::error::{Call, Error, ErrorKind};
use crate::ext::context_menu::{ContextMenuItem, HostMenu, ItemFlags, MAX_ITEMS, MAX_MENUS, Popup};
use crate::host_state::HostState;
use crate::main_cell::MainCell;
use crate::parking::{retire, standing};
use crate::text::{to_string128, utf16};
use crate::tresult::only_ok;

#[derive(Clone)]
struct Entry {
    item: ContextMenuItem,
    /// Absent for a separator or a group item, which have nothing to execute.
    target: Option<ComPtr<IContextMenuTarget>>,
}

/// What only the main thread touches of a menu.
pub(crate) struct MenuState {
    builder: Box<dyn HostMenu>,
    host: Vec<ContextMenuItem>,
    plugin: Vec<Entry>,
}

impl MenuState {
    pub(crate) fn new(host_state: &HostState, mut builder: Box<dyn HostMenu>) -> Self {
        let mut host = builder.host_items();
        if host.len() > MAX_ITEMS {
            host_state
                .lost
                .menus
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
    host_state: Arc<HostState>,
    ended: AtomicBool,
    /// The address of the menu's own `IContextMenuTarget` face, set once the wrapper exists: the
    /// host's items hand it out. The wrapper is pinned, so the address stays valid.
    this: AtomicUsize,
    /// The instance's main-only state, where the registry is: a menu that starts or stops waiting
    /// tells it.
    owner: Weak<MainCell<MainState>>,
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
        host_state: &Arc<HostState>,
        main: MainThreadId,
        owner: Weak<MainCell<MainState>>,
        state: MenuState,
    ) -> PinnedWrapper<Menu> {
        let wrapper = PinnedWrapper::new(Menu {
            host_state: Arc::clone(host_state),
            ended: AtomicBool::new(false),
            this: AtomicUsize::new(0),
            owner,
            state: MainCell::new(main, state),
        });
        if let Some(face) = wrapper.as_com_ref::<IContextMenuTarget>() {
            wrapper
                .this
                .store(face.as_ptr() as usize, Ordering::Release);
        }
        wrapper
    }

    /// Arms an ended menu again with `state`, for the next request: the plugin's references are
    /// balanced (the caller checked the count). False, with the menu left as it was, when the
    /// caller is not in the main-thread context or a call is still running inside the menu.
    fn rearm(&self, state: MenuState) -> Result<(), MenuState> {
        self.state.put_here(&self.host_state, state)?;
        self.ended.store(false, Ordering::Release);
        Ok(())
    }

    /// Ends the menu: inert from here, the state dropped on the main thread (when a call runs
    /// inside the menu, as that call returns).
    pub(crate) fn end(&self, main: MainThreadMarker) {
        self.ended.store(true, Ordering::Release);
        self.state.end(main);
    }

    fn live(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }

    /// Ends the menu from a host callback: as [`end`](Self::end), where the caller is in the
    /// main-thread context. False when the call is off the main thread (the menu is left as it
    /// was).
    fn end_here(&self) -> bool {
        if !self.state.end_here(&self.host_state) {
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
        self.host_state.guarded(refusal, || {
            self.state.with(&self.host_state, body).unwrap_or(refusal)
        })
    }

    /// What names the menu in the registry.
    fn address(&self) -> usize {
        self.this.load(Ordering::Acquire)
    }

    /// The host's own target, with a count for the plugin.
    fn own_target(&self) -> Option<ComPtr<IContextMenuTarget>> {
        let address = self.address() as *mut IContextMenuTarget;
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
                self.host_state.lost.menus.add(Losses::lost(1));
                return kOutOfMemory;
            }
            s.plugin.push(Entry {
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
            self.host_state.guarded(None, || {
                self.state
                    .with(&self.host_state, |s| {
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
        let own = self.own_target();
        // `None`: the menu could not be shown (the wrong thread, a busy cell, an ended menu).
        let shown = self.host_state.guarded(None, || {
            self.state.with(&self.host_state, |s| {
                let host = s.host.iter().map(|item| Entry {
                    item: item.clone(),
                    target: own.clone(),
                });
                let listed: Vec<Entry> = host.chain(s.plugin.iter().cloned()).collect();
                let items: Vec<ContextMenuItem> = listed.iter().map(|e| e.item.clone()).collect();
                let at = match s.builder.popup(&items, x, y) {
                    Popup::Later => return Shown::Later(listed),
                    Popup::Dismissed => return Shown::Now(None),
                    Popup::Chosen(at) => at,
                };
                // An index outside the list, a disabled item and a separator are a dismissal.
                let chosen = listed.get(at).filter(|e| is_selectable(e.item.flags));
                if at < s.host.len() {
                    if let Some(chosen) = chosen {
                        s.builder.run_host_item(chosen.item.tag);
                    }
                    Shown::Now(None)
                } else {
                    Shown::Now(chosen.and_then(|e| Some((e.target.clone()?, e.item.tag))))
                }
            })
        });
        let owner = self.owner.upgrade();
        match shown {
            None => kResultFalse,
            Some(Shown::Later(items)) => {
                // The menu may have ended while the app's `popup` ran, and the plugin with it.
                let (Some(menu), Some(owner), true) = (own, owner, self.live()) else {
                    return kResultFalse;
                };
                let waiting = Waiting { menu, items };
                // What the menu replaces is dropped here, with both cells free.
                match owner.with(&self.host_state, |s| s.menus.wait(waiting)) {
                    Some(_replaced) => kResultOk,
                    None => kResultFalse,
                }
            }
            Some(Shown::Now(chosen)) => {
                // The choice is made: a menu that was waiting for it waits no more.
                let _waited = owner.and_then(|owner| {
                    owner.with(&self.host_state, |s| s.menus.stop_waiting(self.address()))
                });
                if let Some((target, tag)) = chosen {
                    self.host_state.guarded(kResultFalse, || {
                        // SAFETY: the plugin's own target, kept by the clone, on the main thread, with the
                        // cell free.
                        unsafe { target.executeMenuItem(tag) }
                    });
                }
                kResultOk
            }
        }
    }
}

/// What the app's `popup` answered, read inside the menu's cell.
enum Shown {
    /// Dismissed, or chosen: a host item has run, a plugin item's target and tag are here to run.
    Now(Option<(ComPtr<IContextMenuTarget>, i32)>),
    /// The list the app was given, to keep until it chooses.
    Later(Vec<Entry>),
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

/// A menu the app has yet to choose from.
pub(crate) struct Waiting {
    /// The binding's own reference to the menu, which puts the menu's count above the registry's,
    /// so that it is not reused.
    menu: ComPtr<IContextMenuTarget>,
    /// What `popup` was given, in order; a host item's target is the menu itself.
    items: Vec<Entry>,
}

impl Waiting {
    fn address(&self) -> usize {
        self.menu.as_ptr() as usize
    }
}

/// The menus an instance has lent, at most [`MAX_MENUS`].
#[derive(Default)]
pub(crate) struct Registry {
    menus: Vec<PinnedWrapper<Menu>>,
    waiting: Option<Waiting>,
}

impl Registry {
    /// A menu over `state` for the plugin, with the count the plugin owns; null when there is no
    /// room (the loss is counted). A menu the plugin released is armed again; one it still holds is
    /// never reused.
    pub(crate) fn make(
        &mut self,
        host_state: &Arc<HostState>,
        main: MainThreadId,
        owner: Weak<MainCell<MainState>>,
        state: MenuState,
    ) -> *mut IContextMenu {
        // A menu the plugin seems to have released holds only the registry's count: the count decides only
        // whether there is room. The menu is ended here, on the main thread, and parked.
        let mut at = 0;
        while at < self.menus.len() {
            if self.menus[at].ref_count() <= 1 && self.menus[at].end_here() {
                let menu = self.menus.swap_remove(at);
                let fate = standing(&menu);
                retire(Some(&host_state.lot), menu, fate);
            } else {
                at += 1;
            }
        }
        if self.menus.len() >= MAX_MENUS {
            host_state.lost.menus.add(Losses::lost(1));
            return std::ptr::null_mut();
        }
        let menu = match host_state.lot.take::<PinnedWrapper<Menu>>() {
            Some(parked) => match parked.rearm(state) {
                Ok(()) => parked,
                Err(state) => {
                    let fate = standing(&parked);
                    retire(Some(&host_state.lot), parked, fate);
                    Menu::new(host_state, main, owner, state)
                }
            },
            None => Menu::new(host_state, main, owner, state),
        };
        let given = menu
            .to_com_ptr::<IContextMenu>()
            .map_or(std::ptr::null_mut(), ComPtr::into_raw);
        self.menus.push(menu);
        given
    }

    fn find(&self, address: usize) -> Option<&PinnedWrapper<Menu>> {
        self.menus.iter().find(|menu| menu.address() == address)
    }

    /// Makes `waiting` the waiting menu, ending the one it replaces, which is returned for the
    /// caller to drop.
    fn wait(&mut self, waiting: Waiting) -> Option<Waiting> {
        let new = waiting.address();
        let old = self.waiting.replace(waiting);
        if let Some(old) = &old
            && old.address() != new
            && let Some(menu) = self.find(old.address())
        {
            menu.end_here();
        }
        old
    }

    /// Stops waiting for a choice from the menu at `address`, which stays as it is.
    fn stop_waiting(&mut self, address: usize) -> Option<Waiting> {
        self.waiting.take_if(|w| w.address() == address)
    }

    /// Takes the waiting menu to run its item `index`, with that item's target and tag. Nothing
    /// changes on an error.
    fn choose(
        &mut self,
        index: usize,
    ) -> Result<(Waiting, ComPtr<IContextMenuTarget>, i32), Error> {
        let error = |kind, what| Error::new(Call::MenuRun, kind, what);
        let gone = || error(ErrorKind::Gone, "no menu is waiting for a choice");
        let waiting = self.waiting.take().ok_or_else(gone)?;
        let chosen = match waiting.items.get(index) {
            None => Err(error(ErrorKind::NotFound, "the menu has no such item")),
            Some(entry) => entry
                .target
                .clone()
                .filter(|_| is_selectable(entry.item.flags))
                .map(|target| (target, entry.item.tag))
                .ok_or_else(|| {
                    error(
                        ErrorKind::InvalidInput,
                        "the item is disabled, a separator or a group's start or end",
                    )
                }),
        };
        match chosen {
            Ok((target, tag)) => Ok((waiting, target, tag)),
            Err(e) => {
                self.waiting = Some(waiting);
                Err(e)
            }
        }
    }

    /// Ends the menu at `address` after its item ran, unless the plugin popped it up again
    /// meanwhile.
    fn finish(&mut self, address: usize, main: MainThreadMarker) {
        if self.waiting.as_ref().is_none_or(|w| w.address() != address)
            && let Some(menu) = self.find(address)
        {
            menu.end(main);
        }
    }

    /// Ends the waiting menu without a choice; it is returned for the caller to drop.
    fn dismiss(&mut self, main: MainThreadMarker) -> Option<Waiting> {
        let waiting = self.waiting.take()?;
        if let Some(menu) = self.find(waiting.address()) {
            menu.end(main);
        }
        Some(waiting)
    }

    /// Ends every menu when the plugin ends. Each is parked: the plugin owns a count of its own
    /// (the one `createContextMenu` gave it) until it releases it, and a thread of the plugin may
    /// be inside a call.
    pub(crate) fn end_all(&mut self, host_state: &Arc<HostState>, main: MainThreadMarker) {
        // First, so that the binding's own reference does not count as the plugin's.
        drop(self.waiting.take());
        for menu in self.menus.drain(..) {
            menu.end(main);
            let fate = standing(&menu);
            retire(Some(&host_state.lot), menu, fate);
        }
    }
}

/// Runs the item `index` of the waiting menu and ends the menu. The target is called with both
/// cells free.
pub(crate) fn run(
    state: &MainCell<MainState>,
    host_state: &HostState,
    main: MainThreadMarker,
    index: usize,
) -> Result<(), Error> {
    let busy = || {
        Error::new(
            Call::MenuRun,
            ErrorKind::Busy,
            "one of the plugin's host callbacks is running",
        )
    };
    let (waiting, target, tag) = state
        .with_main(host_state, main, |s| s.menus.choose(index))
        .ok_or_else(busy)??;
    host_state.mark_used();
    let answer = host_state.guarded(kResultFalse, || {
        // SAFETY: the item's own target, on the main thread, with both cells free; `waiting` keeps the menu.
        unsafe { target.executeMenuItem(tag) }
    });
    state.with_main(host_state, main, |s| {
        s.menus.finish(waiting.address(), main)
    });
    only_ok(Call::MenuRun, answer, "the item did not run")
}

/// Ends the waiting menu, if there is one, without a choice.
pub(crate) fn dismiss(state: &MainCell<MainState>, host_state: &HostState, main: MainThreadMarker) {
    // Dropped here, with the cell free: the last release of a target runs the plugin's code.
    let _waiting = state.with_main(host_state, main, |s| s.menus.dismiss(main));
}
