//! The context menu the plugin asked the host for: the menu it keeps, the target it hands the host, and the
//! calls `tutti_test_view_call` makes on them.

use std::sync::Mutex;
use std::sync::PoisonError;

use tutti_vst3_sys::Steinberg::Vst::{
    IComponentHandler3, IComponentHandler3Trait, IContextMenu, IContextMenuItem,
    IContextMenuTarget, IContextMenuTargetTrait, IContextMenuTrait,
};
use tutti_vst3_sys::Steinberg::{
    IPlugView, kInvalidArgument, kNoInterface, kResultFalse, kResultOk, tresult,
};
use tutti_vst3_sys::{Class, ComPtr, ComRef};

use crate::com::{Held, Obj, raw_release};
use crate::object::handler_get;
use crate::record::{kind, push, push_text};
use crate::text::{fill_w, utf16};
use crate::view::{Alive, Out, out, view_call, view_fault};

/// The menu `MENU_CREATE` kept.
static MENU: Mutex<Option<Held<IContextMenu>>> = Mutex::new(None);
/// The plugin's one target object, made by the first add and kept until `MENU_RELEASE`.
/// The menus `MENU_CREATE_KEEP` kept.
static KEPT_ALL: Mutex<Vec<Held<IContextMenu>>> = Mutex::new(Vec::new());
static TARGET: Mutex<Option<Held<IContextMenuTarget>>> = Mutex::new(None);

/// The plugin's `IContextMenuTarget`.
struct MenuTarget {
    _alive: Alive,
}

impl Class for MenuTarget {
    type Interfaces = (IContextMenuTarget,);
}

impl Obj for MenuTarget {}

impl IContextMenuTargetTrait for MenuTarget {
    unsafe fn executeMenuItem(&self, tag: i32) -> tresult {
        push(kind::VIEW_MENU_TARGET, i64::from(tag), 0, 0, 0.0, 0.0);
        if crate::view::fault(view_fault::MENU_TARGET_OPENS_MENU) {
            menu_call(view_call::MENU_CREATE, 7, 0);
            menu_call(view_call::MENU_ADD_ITEM, i64::from(tag) + 1, 0);
            menu_call(view_call::MENU_POPUP, 0, 0);
            drop(MENU.lock().unwrap_or_else(PoisonError::into_inner).take());
        }
        if crate::view::fault(view_fault::MENU_TARGET_FAILS) {
            kResultFalse
        } else {
            kResultOk
        }
    }
}

fn menu() -> Option<ComPtr<IContextMenu>> {
    MENU.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|h| h.0.clone())
}

/// The plugin's target, made if it is not there; null if the allocation failed.
unsafe fn target() -> *mut IContextMenuTarget {
    let mut g = TARGET.lock().unwrap_or_else(PoisonError::into_inner);
    if g.is_none() {
        let p = crate::com::create(MenuTarget {
            _alive: Alive::new(),
        }) as *mut IContextMenuTarget;
        *g = ComPtr::from_raw(p).map(Held);
    }
    g.as_ref().map_or(std::ptr::null_mut(), |h| h.0.as_ptr())
}

fn item(name: &[u16], tag: i32, flags: i32) -> IContextMenuItem {
    let mut it = IContextMenuItem {
        name: [0; 128],
        tag,
        flags,
    };
    fill_w(&mut it.name, name);
    it
}

fn plugin_item(tag: i64) -> IContextMenuItem {
    item(&utf16(&format!("Plugin {tag}")), tag as i32, 0)
}

/// Reads the item `index` of the menu and records it; `(tresult, tag, flags, target)`.
unsafe fn get_item(
    m: &ComPtr<IContextMenu>,
    index: i64,
) -> (tresult, i32, i32, *mut IContextMenuTarget) {
    let mut it = item(&[], 0, 0);
    let mut target: *mut IContextMenuTarget = std::ptr::null_mut();
    let r = m.getItem(index as i32, &mut it, &mut target);
    push(
        kind::VIEW_MENU_ITEM,
        index,
        i64::from(it.tag),
        i64::from(it.flags),
        f64::from(u8::from(!target.is_null())),
        f64::from(r),
    );
    let n = it.name.iter().position(|&u| u == 0).unwrap_or(128);
    push_text(kind::VIEW_MENU_ITEM, &it.name[..n]);
    (r, it.tag, it.flags, target)
}

/// `terminate` under [`view_fault::MENU_COUNT_ON_TERMINATE`](crate::view::view_fault::MENU_COUNT_ON_TERMINATE):
/// records the kept menu's item count.
pub(crate) unsafe fn count_on_terminate() {
    if !crate::view::fault(crate::view::view_fault::MENU_COUNT_ON_TERMINATE) {
        return;
    }
    if let Some(m) = menu() {
        let n = m.getItemCount();
        crate::record::push(
            crate::record::kind::VIEW_CALL,
            1000,
            i64::from(n),
            0,
            0.0,
            0.0,
        );
    }
}

/// The calls on the context menu; see [`view_call`].
pub(crate) unsafe fn menu_call(kind_: u32, a: i64, b: i64) -> Out {
    use view_call as k;
    if kind_ == k::MENU_CREATE || kind_ == k::MENU_CREATE_KEEP {
        let Some(handler) = handler_get() else {
            return out(k::NO_HANDLER);
        };
        let Some(h3) = handler.cast::<IComponentHandler3>() else {
            return out(kNoInterface);
        };
        let id = a as u32;
        let id_ptr = if a < 0 {
            std::ptr::null()
        } else {
            &id as *const u32
        };
        let view = crate::view::last_view_ptr() as *mut IPlugView;
        let made = h3.createContextMenu(view, id_ptr);
        let held = !made.is_null();
        if kind_ == k::MENU_CREATE_KEEP {
            if let Some(menu) = ComPtr::from_raw(made) {
                KEPT_ALL
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(Held(menu));
            }
            return Out {
                r: kResultOk,
                c: i64::from(held),
                x: a as f64,
                y: 0.0,
            };
        }
        let old = {
            let mut g = MENU.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *g, ComPtr::from_raw(made).map(Held))
        };
        drop(old);
        return Out {
            r: kResultOk,
            c: i64::from(held),
            x: a as f64,
            y: 0.0,
        };
    }
    if kind_ == k::MENU_RELEASE {
        let old = MENU.lock().unwrap_or_else(PoisonError::into_inner).take();
        let had = old.is_some();
        drop(old);
        drop(std::mem::take(
            &mut *KEPT_ALL.lock().unwrap_or_else(PoisonError::into_inner),
        ));
        drop(TARGET.lock().unwrap_or_else(PoisonError::into_inner).take());
        return Out {
            r: kResultOk,
            c: i64::from(had),
            x: 0.0,
            y: 0.0,
        };
    }
    let Some(m) = menu() else {
        return out(k::NO_MENU);
    };
    match kind_ {
        k::MENU_ITEM_COUNT => {
            let n = m.getItemCount();
            Out {
                r: n,
                c: i64::from(n),
                x: 0.0,
                y: 0.0,
            }
        }
        k::MENU_GET_ITEM => {
            let (r, tag, flags, target) = get_item(&m, a);
            raw_release(target as *mut std::ffi::c_void);
            Out {
                r,
                c: i64::from(tag),
                x: f64::from(u8::from(!target.is_null())),
                y: f64::from(flags),
            }
        }
        k::MENU_EXECUTE_HOST_ITEM => {
            let (got, tag, _flags, target) = get_item(&m, a);
            let r = if got != kResultOk {
                got
            } else if target.is_null() {
                kInvalidArgument
            } else {
                match ComRef::from_raw(target) {
                    Some(t) => t.executeMenuItem(tag),
                    None => kInvalidArgument,
                }
            };
            raw_release(target as *mut std::ffi::c_void);
            Out {
                r,
                c: i64::from(tag),
                x: f64::from(u8::from(!target.is_null())),
                y: f64::from(got),
            }
        }
        k::MENU_ADD_ITEM | k::MENU_ADD_ITEM_BAD_NAME | k::MENU_ADD_ITEM_NULL_TARGET => {
            let it = match kind_ {
                k::MENU_ADD_ITEM => item(&utf16(&format!("Plugin {a}")), a as i32, b as i32),
                k::MENU_ADD_ITEM_BAD_NAME => {
                    let mut name = utf16("Bad");
                    name.push(0xD800);
                    item(&name, a as i32, 0)
                }
                _ => item(&utf16(&format!("Plugin {a}")), a as i32, b as i32),
            };
            let t = if kind_ == k::MENU_ADD_ITEM_NULL_TARGET {
                std::ptr::null_mut()
            } else {
                target()
            };
            Out {
                r: m.addItem(&it, t),
                c: a,
                x: it.flags as f64,
                y: 0.0,
            }
        }
        k::MENU_REMOVE_ITEM => {
            let it = plugin_item(a);
            let t = target();
            Out {
                r: m.removeItem(&it, t),
                c: a,
                x: 0.0,
                y: 0.0,
            }
        }
        k::MENU_POPUP => Out {
            r: m.popup(a as i32, b as i32),
            c: a,
            x: b as f64,
            y: 0.0,
        },
        _ => out(k::BAD_KIND),
    }
}
