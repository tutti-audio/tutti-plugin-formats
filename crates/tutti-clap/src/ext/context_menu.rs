//! `context-menu.h`: the plugin's context menu items, and the host's.
//!
//! A context menu is the menu a user opens on a plugin or on one of its parameters. CLAP lets each side
//! contribute items to the other's menu: the host asks the plugin for its items to add them to the host's
//! menu, and the plugin asks the host for its items to add them to the plugin's own menu. Both directions
//! build a menu through the same [`ContextMenuBuilder`] trait. On the plugin side the app implements the
//! builder and the plugin adds its items to it ([`PluginContextMenu::populate`]); on the host side the app
//! implements [`HostContextMenu`] and the binding hands it the plugin's own builder, wrapped as a
//! `&mut dyn ContextMenuBuilder`.
//!
//! # Using it
//!
//! The plugin's items, in the app's menu:
//!
//! 1. [`Plugin::context_menu`](crate::plugin::Plugin::context_menu) gives the view on an
//!    [`Inactive`](crate::plugin::Inactive) or an [`Active`](crate::plugin::Active) plugin (`[main-thread]`),
//!    `None` when the plugin has no menu.
//! 2. [`populate`](PluginContextMenu::populate) with a [`ContextMenuTarget`] (`None` is the plugin as a
//!    whole) and an app builder: the plugin calls [`ContextMenuBuilder::add_item`] once per
//!    [`ContextMenuItem`], and [`supports`](ContextMenuBuilder::supports) to ask which kinds the app can
//!    show. Each entry carries an action id.
//! 3. When the user picks an entry, [`perform`](PluginContextMenu::perform) with the same target and the
//!    entry's action id.
//!
//! The host's items, in the plugin's menu: implement [`HostContextMenu`] and register it with
//! [`Host::with_context_menu`](crate::host::Host::with_context_menu). The plugin then calls the trait on
//! the main thread, inside its own call.
//!
//! # What the host must do
//!
//! Offering a [`HostContextMenu`] has no [`HostExtensions`](crate::host::HostExtensions) flag. The promise is
//! the trait's: [`populate`](HostContextMenu::populate) adds items through the builder it is given and returns
//! whether it did, [`perform`](HostContextMenu::perform) runs an action id that `populate` handed out,
//! [`can_popup`](HostContextMenu::can_popup) says whether the host shows a popup, and
//! [`popup`](HostContextMenu::popup) shows it.
//!
//! # Errors
//!
//! [`ErrorKind::Refused`] is the plugin returning false; [`ErrorKind::Malformed`] is a plugin with the
//! extension and no `populate` or `perform` function. A panic in the app's builder is caught, counted and
//! answered to the plugin as a refused item; it is no error of the call.
//!
//! # Examples
//!
//! Collect a plugin's items for one parameter:
//!
//! ```no_run
//! use tutti_clap::ext::context_menu::{
//!     ContextMenuBuilder, ContextMenuItem, ContextMenuItemKind, ContextMenuTarget,
//! };
//! use tutti_clap::plugin::{Inactive, Plugin};
//! use tutti_clap::tutti_param::ParamId;
//!
//! #[derive(Default)]
//! struct Labels(Vec<String>);
//!
//! impl ContextMenuBuilder for Labels {
//!     fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool {
//!         if let ContextMenuItem::Entry { label, .. } = item {
//!             self.0.push(label.to_owned());
//!         }
//!         true
//!     }
//!     fn supports(&self, kind: ContextMenuItemKind) -> bool {
//!         kind == ContextMenuItemKind::Entry
//!     }
//! }
//!
//! fn entries(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_clap::Error> {
//!     let Some(mut menu) = plugin.context_menu() else { return Ok(Vec::new()) };
//!     let mut labels = Labels::default();
//!     menu.populate(Some(ContextMenuTarget::Param(ParamId::new(0))), &mut labels)?;
//!     Ok(labels.0)
//! }
//! ```
//!
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed

use std::cell::UnsafeCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::ptr;

use clap_sys::ext::context_menu::{
    CLAP_CONTEXT_MENU_ITEM_BEGIN_SUBMENU, CLAP_CONTEXT_MENU_ITEM_CHECK_ENTRY,
    CLAP_CONTEXT_MENU_ITEM_END_SUBMENU, CLAP_CONTEXT_MENU_ITEM_ENTRY,
    CLAP_CONTEXT_MENU_ITEM_SEPARATOR, CLAP_CONTEXT_MENU_ITEM_TITLE,
    CLAP_CONTEXT_MENU_TARGET_KIND_GLOBAL, CLAP_CONTEXT_MENU_TARGET_KIND_PARAM,
    CLAP_EXT_CONTEXT_MENU, CLAP_EXT_CONTEXT_MENU_COMPAT, clap_context_menu_builder,
    clap_context_menu_check_entry, clap_context_menu_entry, clap_context_menu_item_kind,
    clap_context_menu_item_title, clap_context_menu_submenu, clap_context_menu_target,
    clap_plugin_context_menu,
};
use tutti_param::ParamId;

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::id::Id;
use crate::plugin::{InstanceId, Main, PluginPtr};
use crate::shared::Shared;

/// What a context menu is for: the plugin as a whole, or one parameter. A `None` target is CLAP's null
/// target, "assume global context".
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::context_menu::ContextMenuTarget;
/// use tutti_param::ParamId;
///
/// let target = ContextMenuTarget::Param(ParamId::new(3));
/// assert_ne!(target, ContextMenuTarget::Global);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ContextMenuTarget {
    /// `CLAP_CONTEXT_MENU_TARGET_KIND_GLOBAL`.
    Global,
    /// `CLAP_CONTEXT_MENU_TARGET_KIND_PARAM`: the parameter's menu.
    Param(ParamId),
}

impl ContextMenuTarget {
    /// The target a C struct names; `None` for a kind CLAP does not define.
    fn from_c(target: &clap_context_menu_target) -> Option<Self> {
        match target.kind {
            CLAP_CONTEXT_MENU_TARGET_KIND_GLOBAL => Some(Self::Global),
            CLAP_CONTEXT_MENU_TARGET_KIND_PARAM => Some(Self::Param(ParamId::new(target.id))),
            _ => None,
        }
    }

    fn to_c(self) -> clap_context_menu_target {
        match self {
            Self::Global => clap_context_menu_target {
                kind: CLAP_CONTEXT_MENU_TARGET_KIND_GLOBAL,
                id: 0,
            },
            Self::Param(id) => clap_context_menu_target {
                kind: CLAP_CONTEXT_MENU_TARGET_KIND_PARAM,
                id: id.get(),
            },
        }
    }
}

/// The kinds of item a menu holds (`clap_context_menu_item_kind`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::context_menu::ContextMenuItemKind;
///
/// assert_eq!(u32::from(ContextMenuItemKind::Title), 5);
/// assert_eq!(ContextMenuItemKind::try_from(2), Ok(ContextMenuItemKind::Separator));
/// assert_eq!(ContextMenuItemKind::try_from(6), Err(6));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ContextMenuItemKind {
    /// An entry the user can choose.
    Entry,
    /// An entry with a check mark.
    CheckEntry,
    /// A separator line.
    Separator,
    /// The start of a submenu.
    BeginSubmenu,
    /// The end of a submenu.
    EndSubmenu,
    /// A title.
    Title,
}

impl From<ContextMenuItemKind> for u32 {
    fn from(kind: ContextMenuItemKind) -> u32 {
        match kind {
            ContextMenuItemKind::Entry => CLAP_CONTEXT_MENU_ITEM_ENTRY,
            ContextMenuItemKind::CheckEntry => CLAP_CONTEXT_MENU_ITEM_CHECK_ENTRY,
            ContextMenuItemKind::Separator => CLAP_CONTEXT_MENU_ITEM_SEPARATOR,
            ContextMenuItemKind::BeginSubmenu => CLAP_CONTEXT_MENU_ITEM_BEGIN_SUBMENU,
            ContextMenuItemKind::EndSubmenu => CLAP_CONTEXT_MENU_ITEM_END_SUBMENU,
            ContextMenuItemKind::Title => CLAP_CONTEXT_MENU_ITEM_TITLE,
        }
    }
}

impl TryFrom<u32> for ContextMenuItemKind {
    type Error = u32;

    fn try_from(raw: u32) -> Result<Self, u32> {
        match raw {
            CLAP_CONTEXT_MENU_ITEM_ENTRY => Ok(Self::Entry),
            CLAP_CONTEXT_MENU_ITEM_CHECK_ENTRY => Ok(Self::CheckEntry),
            CLAP_CONTEXT_MENU_ITEM_SEPARATOR => Ok(Self::Separator),
            CLAP_CONTEXT_MENU_ITEM_BEGIN_SUBMENU => Ok(Self::BeginSubmenu),
            CLAP_CONTEXT_MENU_ITEM_END_SUBMENU => Ok(Self::EndSubmenu),
            CLAP_CONTEXT_MENU_ITEM_TITLE => Ok(Self::Title),
            other => Err(other),
        }
    }
}

/// One item of a context menu.
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::context_menu::{ContextMenuItem, ContextMenuItemKind};
/// use tutti_clap::id::Id;
///
/// let item = ContextMenuItem::Entry { label: "Reset", is_enabled: true, action_id: Id::new(1).unwrap() };
/// assert_eq!(item.kind(), ContextMenuItemKind::Entry);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ContextMenuItem<'a> {
    /// An entry; choosing it makes the owner of the menu `perform` its action.
    Entry {
        /// The entry's text.
        label: &'a str,
        /// Whether the user can choose it.
        is_enabled: bool,
        /// The action `perform` takes.
        action_id: Id,
    },
    /// An entry with a check mark.
    CheckEntry {
        /// The entry's text.
        label: &'a str,
        /// Whether the user can choose it.
        is_enabled: bool,
        /// Whether it is checked.
        is_checked: bool,
        /// The action `perform` takes.
        action_id: Id,
    },
    /// A separator line.
    Separator,
    /// The start of a submenu, to the matching [`EndSubmenu`](Self::EndSubmenu).
    BeginSubmenu {
        /// The submenu's text.
        label: &'a str,
        /// Whether the user can open it.
        is_enabled: bool,
    },
    /// The end of the submenu begun last.
    EndSubmenu,
    /// A title.
    Title {
        /// The title's text.
        title: &'a str,
        /// Whether it is enabled.
        is_enabled: bool,
    },
}

impl ContextMenuItem<'_> {
    /// The item's kind.
    #[must_use]
    pub fn kind(&self) -> ContextMenuItemKind {
        match self {
            Self::Entry { .. } => ContextMenuItemKind::Entry,
            Self::CheckEntry { .. } => ContextMenuItemKind::CheckEntry,
            Self::Separator => ContextMenuItemKind::Separator,
            Self::BeginSubmenu { .. } => ContextMenuItemKind::BeginSubmenu,
            Self::EndSubmenu => ContextMenuItemKind::EndSubmenu,
            Self::Title { .. } => ContextMenuItemKind::Title,
        }
    }
}

/// Where the items of a context menu go (`clap_context_menu_builder`), as [`std::fmt::Write`] is
/// where text goes.
///
/// The app implements it to receive a plugin's items ([`PluginContextMenu::populate`]); the binding
/// implements it over the plugin's own builder to hand the app's items to a plugin
/// ([`HostContextMenu::populate`]). It is used on the thread it was given on and only during the call.
pub trait ContextMenuBuilder {
    /// Adds `item`; false when the builder could not (the plugin sees the refusal).
    fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool;

    /// Whether the builder takes items of `kind`.
    fn supports(&self, kind: ContextMenuItemKind) -> bool;
}

/// The plugin's menu, answered by the host: its items for a target, its actions, and its own popup.
///
/// Register it with [`Host::with_context_menu`](crate::host::Host::with_context_menu) before the plugin is made:
/// registering it offers `clap.context-menu/1` to the plugins. It is called on the instance's main thread,
/// inside the plugin's call, with the [`InstanceId`] of the plugin that made the call; a call made while the
/// trait is running answers false without calling it, and so does a call off the main thread.
pub trait HostContextMenu {
    /// Adds the host's items for `target` to the plugin's menu `builder`. True on success.
    fn populate(
        &mut self,
        plugin: InstanceId,
        target: Option<ContextMenuTarget>,
        builder: &mut dyn ContextMenuBuilder,
    ) -> bool;

    /// Performs the host's action `action_id`, which an earlier [`populate`](Self::populate) gave the
    /// plugin. True on success.
    fn perform(
        &mut self,
        plugin: InstanceId,
        target: Option<ContextMenuTarget>,
        action_id: Id,
    ) -> bool;

    /// Whether the host can show a popup menu for the plugin.
    fn can_popup(&self, plugin: InstanceId) -> bool;

    /// Shows the host's popup menu for `target` at (`x`, `y`) on screen `screen` (`popup`). True on success.
    fn popup(
        &mut self,
        plugin: InstanceId,
        target: Option<ContextMenuTarget>,
        screen: i32,
        x: i32,
        y: i32,
    ) -> bool;
}

/// The strings and struct of one item, built for a C builder and alive for its call.
#[allow(
    dead_code,
    reason = "each CString is kept alive for the pointer in its struct, and never read"
)]
enum Built {
    Entry(CString, clap_context_menu_entry),
    Check(CString, clap_context_menu_check_entry),
    Submenu(CString, clap_context_menu_submenu),
    Title(CString, clap_context_menu_item_title),
    Bare,
}

impl Built {
    fn new(item: ContextMenuItem<'_>) -> Option<Built> {
        let text = |s: &str| CString::new(s).ok();
        Some(match item {
            ContextMenuItem::Entry {
                label,
                is_enabled,
                action_id,
            } => {
                let label = text(label)?;
                let data = clap_context_menu_entry {
                    label: label.as_ptr(),
                    is_enabled,
                    action_id: action_id.get(),
                };
                Built::Entry(label, data)
            }
            ContextMenuItem::CheckEntry {
                label,
                is_enabled,
                is_checked,
                action_id,
            } => {
                let label = text(label)?;
                let data = clap_context_menu_check_entry {
                    label: label.as_ptr(),
                    is_enabled,
                    is_checked,
                    action_id: action_id.get(),
                };
                Built::Check(label, data)
            }
            ContextMenuItem::BeginSubmenu { label, is_enabled } => {
                let label = text(label)?;
                let data = clap_context_menu_submenu {
                    label: label.as_ptr(),
                    is_enabled,
                };
                Built::Submenu(label, data)
            }
            ContextMenuItem::Title { title, is_enabled } => {
                let title = text(title)?;
                let data = clap_context_menu_item_title {
                    title: title.as_ptr(),
                    is_enabled,
                };
                Built::Title(title, data)
            }
            ContextMenuItem::Separator | ContextMenuItem::EndSubmenu => Built::Bare,
        })
    }

    fn data(&self) -> *const c_void {
        match self {
            Built::Entry(_, data) => ptr::from_ref(data).cast(),
            Built::Check(_, data) => ptr::from_ref(data).cast(),
            Built::Submenu(_, data) => ptr::from_ref(data).cast(),
            Built::Title(_, data) => ptr::from_ref(data).cast(),
            Built::Bare => ptr::null(),
        }
    }
}

/// A plugin's C builder, as the trait the app's host code takes: [`HostContextMenu::populate`]'s argument.
pub(crate) struct PluginBuilder<'a> {
    builder: &'a clap_context_menu_builder,
}

impl<'a> PluginBuilder<'a> {
    /// # Safety
    ///
    /// `builder` is a builder the plugin gave for the duration of the call this wrapper lives in.
    pub(crate) unsafe fn new(builder: &'a clap_context_menu_builder) -> Self {
        Self { builder }
    }
}

impl ContextMenuBuilder for PluginBuilder<'_> {
    fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool {
        let (Some(add), Some(built)) = (self.builder.add_item, Built::new(item)) else {
            return false;
        };
        // SAFETY: the plugin's own function with its builder, an item kind and that kind's struct (or null
        // for a kind with no data), which `built` keeps alive until the call returns.
        unsafe { add(self.builder, u32::from(item.kind()), built.data()) }
    }

    fn supports(&self, kind: ContextMenuItemKind) -> bool {
        self.builder.supports.is_some_and(|supports| {
            // SAFETY: the plugin's own function with its builder.
            unsafe { supports(self.builder, u32::from(kind)) }
        })
    }
}

/// The target of a call: `Ok(None)` for the null target, `Err(())` for a kind CLAP does not define.
///
/// # Safety
///
/// `target` is null or a target valid for the call.
pub(crate) unsafe fn target_of(
    target: *const clap_context_menu_target,
) -> Result<Option<ContextMenuTarget>, ()> {
    // SAFETY: the caller's contract.
    match unsafe { target.as_ref() } {
        None => Ok(None),
        Some(target) => ContextMenuTarget::from_c(target).map(Some).ok_or(()),
    }
}

/// A C target for an optional one; null for `None`.
pub(crate) fn target_to_c(target: Option<ContextMenuTarget>) -> Option<clap_context_menu_target> {
    target.map(ContextMenuTarget::to_c)
}

/// The app's builder behind the plugin's C builder, with the shared state that guards the app's code.
///
/// The app's builder sits in an `UnsafeCell`, so the plugin's C context is only ever a shared reference: the
/// thread check reads `shared` through it before any `&mut` to the app's builder exists.
struct AppBuilder<'a> {
    app: UnsafeCell<&'a mut dyn ContextMenuBuilder>,
    shared: &'a Shared,
}

/// Reads an item of `kind` out of its C struct: `None` when the data is missing, a string is not UTF-8, or
/// the id is `CLAP_INVALID_ID`.
///
/// # Safety
///
/// `data` is null or the struct `kind` names, with NUL-terminated strings, valid for the call.
unsafe fn read_item<'a>(
    kind: ContextMenuItemKind,
    data: *const c_void,
) -> Option<ContextMenuItem<'a>> {
    let text = |s: *const c_char| -> Option<&'a str> {
        if s.is_null() {
            return None;
        }
        // SAFETY: the caller's contract: a NUL-terminated string.
        unsafe { CStr::from_ptr(s) }.to_str().ok()
    };
    // SAFETY: the caller's contract: `data` is the struct of `kind`, null only for a kind with no data.
    unsafe {
        match kind {
            ContextMenuItemKind::Separator => Some(ContextMenuItem::Separator),
            ContextMenuItemKind::EndSubmenu => Some(ContextMenuItem::EndSubmenu),
            ContextMenuItemKind::Entry => {
                let d = data.cast::<clap_context_menu_entry>().as_ref()?;
                Some(ContextMenuItem::Entry {
                    label: text(d.label)?,
                    is_enabled: d.is_enabled,
                    action_id: Id::new(d.action_id)?,
                })
            }
            ContextMenuItemKind::CheckEntry => {
                let d = data.cast::<clap_context_menu_check_entry>().as_ref()?;
                Some(ContextMenuItem::CheckEntry {
                    label: text(d.label)?,
                    is_enabled: d.is_enabled,
                    is_checked: d.is_checked,
                    action_id: Id::new(d.action_id)?,
                })
            }
            ContextMenuItemKind::BeginSubmenu => {
                let d = data.cast::<clap_context_menu_submenu>().as_ref()?;
                Some(ContextMenuItem::BeginSubmenu {
                    label: text(d.label)?,
                    is_enabled: d.is_enabled,
                })
            }
            ContextMenuItemKind::Title => {
                let d = data.cast::<clap_context_menu_item_title>().as_ref()?;
                Some(ContextMenuItem::Title {
                    title: text(d.title)?,
                    is_enabled: d.is_enabled,
                })
            }
        }
    }
}

unsafe extern "C" fn builder_add_item(
    builder: *const clap_context_menu_builder,
    item_kind: clap_context_menu_item_kind,
    item_data: *const c_void,
) -> bool {
    // SAFETY: `ctx` is the `AppBuilder` of the `populate` call this builder was made for, which the plugin
    // may call only during that call.
    let Some(ctx) = (unsafe {
        builder
            .as_ref()
            .and_then(|b| b.ctx.cast::<AppBuilder<'_>>().as_ref())
    }) else {
        return false;
    };
    let shared = ctx.shared;
    // The builder is used on the thread it was provided on, checked before the app's builder is borrowed.
    if !shared.require_main_context() {
        return false;
    }
    shared.guarded(false, || {
        let Ok(kind) = ContextMenuItemKind::try_from(item_kind) else {
            return false;
        };
        // SAFETY: the plugin passes `kind`'s struct, with NUL-terminated strings, valid for the call.
        match unsafe { read_item(kind, item_data) } {
            // SAFETY: this is the main thread of `populate`, where the app's builder was lent for the call;
            // `add_item` is not re-entered (the app's builder cannot call the plugin's).
            Some(item) => unsafe { &mut **ctx.app.get() }.add_item(item),
            None => false,
        }
    })
}

unsafe extern "C" fn builder_supports(
    builder: *const clap_context_menu_builder,
    item_kind: clap_context_menu_item_kind,
) -> bool {
    // SAFETY: as in `builder_add_item`.
    let Some(ctx) = (unsafe {
        builder
            .as_ref()
            .and_then(|b| b.ctx.cast::<AppBuilder<'_>>().as_ref())
    }) else {
        return false;
    };
    if !ctx.shared.require_main_context() {
        return false;
    }
    ctx.shared.guarded(false, || {
        ContextMenuItemKind::try_from(item_kind).is_ok_and(|kind| {
            // SAFETY: as in `builder_add_item`.
            unsafe { &**ctx.app.get() }.supports(kind)
        })
    })
}

/// The plugin's context menu (`clap_plugin_context_menu`), under `clap.context-menu/1` or its compat id:
/// [`populate`](Self::populate) and [`perform`](Self::perform), both `[main-thread]`. The module docs are
/// the guide.
pub struct PluginContextMenu<'a, C> {
    view: View<'a, clap_plugin_context_menu>,
    shared: &'a Shared,
    _context: PhantomData<C>,
}

impl<'a, C: Main> PluginContextMenu<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, shared: &'a Shared) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[CLAP_EXT_CONTEXT_MENU, CLAP_EXT_CONTEXT_MENU_COMPAT],
            )?,
            shared,
            _context: PhantomData,
        })
    }

    /// Asks the plugin to add its items for `target` to `builder` (`populate`, `[main-thread]`); a `None`
    /// target is CLAP's null target, "assume global context".
    ///
    /// A panic in `builder` is caught and counted: the item it was adding is refused to the plugin, and the
    /// call goes on.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has no `populate`.
    pub fn populate(
        &mut self,
        target: Option<ContextMenuTarget>,
        builder: &mut dyn ContextMenuBuilder,
    ) -> Result<(), Error> {
        let Some(call) = self.view.ext().populate else {
            return Err(Error::new(
                ErrorKind::Malformed,
                "populate a context menu",
                "the plugin has no populate",
            ));
        };
        let ctx = AppBuilder {
            app: UnsafeCell::new(builder),
            shared: self.shared,
        };
        let c_builder = clap_context_menu_builder {
            ctx: ptr::from_ref(&ctx).cast_mut().cast(),
            add_item: Some(builder_add_item),
            supports: Some(builder_supports),
        };
        let c_target = target_to_c(target);
        // SAFETY: the plugin's own function, on the main thread; the target is null or `c_target`, and the
        // builder's context lives until the call returns.
        let done = unsafe {
            call(
                self.view.plugin(),
                c_target.as_ref().map_or(ptr::null(), ptr::from_ref),
                &raw const c_builder,
            )
        };
        done.then_some(()).ok_or_else(|| {
            Error::new(
                ErrorKind::Refused,
                "populate a context menu",
                "the plugin returned false",
            )
        })
    }

    /// Performs the plugin's action `action_id`, which an earlier [`populate`](Self::populate) gave the app
    /// (`perform`, `[main-thread]`); `target` is the one `populate` was given.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has no `perform`.
    pub fn perform(
        &mut self,
        target: Option<ContextMenuTarget>,
        action_id: Id,
    ) -> Result<(), Error> {
        let c_target = target_to_c(target);
        let call = self.view.ext().perform.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "perform a context menu action",
                "the plugin has no perform",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread; the target is null or `c_target`.
        let done = unsafe {
            call(
                self.view.plugin(),
                c_target.as_ref().map_or(ptr::null(), ptr::from_ref),
                action_id.get(),
            )
        };
        done.then_some(()).ok_or_else(|| {
            Error::new(
                ErrorKind::Refused,
                "perform a context menu action",
                "the plugin returned false",
            )
        })
    }
}

impl<C> fmt::Debug for PluginContextMenu<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginContextMenu")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}
