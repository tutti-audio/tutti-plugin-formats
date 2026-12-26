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

use crate::error::{Error, ErrorKind, UnknownValue};
use crate::ext::View;
use crate::host_state::HostState;
use crate::id::Id;
use crate::plugin::{InstanceId, Main, PluginPtr};

/// What a context menu is for: the plugin as a whole, or one parameter. A plugin that names no
/// target (CLAP's null target, "assume global context") names [`Global`](Self::Global).
///
/// # Examples
///
/// ```
/// use tutti_clap::ContextMenuTarget;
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
/// use tutti_clap::ContextMenuItemKind;
///
/// assert_eq!(u32::from(ContextMenuItemKind::Title), 5);
/// assert_eq!(ContextMenuItemKind::try_from(2), Ok(ContextMenuItemKind::Separator));
/// assert_eq!(ContextMenuItemKind::try_from(6).map_err(|e| e.value()), Err(6));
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
    type Error = UnknownValue;

    fn try_from(raw: u32) -> Result<Self, UnknownValue> {
        match raw {
            CLAP_CONTEXT_MENU_ITEM_ENTRY => Ok(Self::Entry),
            CLAP_CONTEXT_MENU_ITEM_CHECK_ENTRY => Ok(Self::CheckEntry),
            CLAP_CONTEXT_MENU_ITEM_SEPARATOR => Ok(Self::Separator),
            CLAP_CONTEXT_MENU_ITEM_BEGIN_SUBMENU => Ok(Self::BeginSubmenu),
            CLAP_CONTEXT_MENU_ITEM_END_SUBMENU => Ok(Self::EndSubmenu),
            CLAP_CONTEXT_MENU_ITEM_TITLE => Ok(Self::Title),
            other => Err(UnknownValue::new("context menu item kind", other)),
        }
    }
}

/// One item of a context menu.
///
/// # Examples
///
/// ```
/// use tutti_clap::{ContextMenuItem, ContextMenuItemKind};
/// use tutti_clap::Id;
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
/// ([`HostContextMenu::populate`]). It is used on the thread it was given on and only during the
/// call.
pub trait ContextMenuBuilder {
    /// Adds `item`; false when the builder could not (the plugin sees the refusal).
    fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool;

    /// Whether the builder takes items of `kind`.
    fn supports(&self, kind: ContextMenuItemKind) -> bool;
}

/// The plugin's menu, answered by the host: its items for a target, its actions, and its own popup.
///
/// Register it with [`Host::with_context_menu`](crate::Host::with_context_menu) before the plugin
/// is made: registering it offers `clap.context-menu/1` to the plugins. It is called on the
/// instance's main thread, inside the plugin's call, with the [`InstanceId`] of the plugin that
/// made the call; a call made while the trait is running answers false without calling it, and so
/// does a call off the main thread.
///
/// # Examples
///
/// An app that adds one entry of its own to every menu a plugin shows:
///
/// ```
/// use tutti_clap::{ContextMenuBuilder, ContextMenuItem, ContextMenuTarget, Host, HostContextMenu};
/// use tutti_clap::{Id, InstanceId};
/// use tutti_clap::tutti_rt_main_thread::MainThreadMarker;
///
/// struct AppMenu;
///
/// impl HostContextMenu for AppMenu {
///     fn populate(
///         &mut self,
///         _: InstanceId,
///         _: ContextMenuTarget,
///         builder: &mut dyn ContextMenuBuilder,
///     ) -> bool {
///         Id::new(1).is_some_and(|action_id| {
///             let label = "Automate this";
///             builder.add_item(ContextMenuItem::Entry { label, is_enabled: true, action_id })
///         })
///     }
///     fn perform(&mut self, _: InstanceId, _: ContextMenuTarget, action_id: Id) -> bool {
///         Id::new(1) == Some(action_id)
///     }
///     // This app draws no popup for the plugin.
///     fn can_popup(&self, _: InstanceId) -> bool {
///         false
///     }
///     fn popup(&mut self, _: InstanceId, _: ContextMenuTarget, _: i32, _: i32, _: i32) -> bool {
///         false
///     }
/// }
///
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// let host = Host::new(main, "my-host", "0.1")?.with_context_menu(AppMenu);
/// # let _ = host;
/// # Ok(())
/// # }
/// ```
///
/// # What the host must do
///
/// Offering a `HostContextMenu` has no [`HostExtensions`](crate::HostExtensions) flag. The promise
/// is the trait's: [`populate`](Self::populate) adds items through the builder it is given and
/// returns whether it did, [`perform`](Self::perform) runs an action id that `populate` handed out,
/// [`can_popup`](Self::can_popup) says whether the host shows a popup, and [`popup`](Self::popup)
/// shows it.
pub trait HostContextMenu {
    /// Adds the host's items for `target` to the plugin's menu `builder`. True on success.
    fn populate(
        &mut self,
        plugin: InstanceId,
        target: ContextMenuTarget,
        builder: &mut dyn ContextMenuBuilder,
    ) -> bool;

    /// Performs the host's action `action_id`, which an earlier [`populate`](Self::populate) gave
    /// the plugin. True on success.
    ///
    /// # Examples
    ///
    /// See [`HostContextMenu`] for an example.
    fn perform(&mut self, plugin: InstanceId, target: ContextMenuTarget, action_id: Id) -> bool;

    /// Whether the host can show a popup menu for the plugin.
    fn can_popup(&self, plugin: InstanceId) -> bool;

    /// Shows the host's popup menu for `target` at (`x`, `y`) on screen `screen` (`popup`). True on
    /// success.
    fn popup(
        &mut self,
        plugin: InstanceId,
        target: ContextMenuTarget,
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

/// A plugin's C builder, as the trait the app's host code takes: [`HostContextMenu::populate`]'s
/// argument.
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

/// The target of a call: [`ContextMenuTarget::Global`] for the null target, `Err(())` for a kind
/// CLAP does not define.
///
/// # Safety
///
/// `target` is null or a target valid for the call.
pub(crate) unsafe fn target_of(
    target: *const clap_context_menu_target,
) -> Result<ContextMenuTarget, ()> {
    // SAFETY: the caller's contract.
    match unsafe { target.as_ref() } {
        None => Ok(ContextMenuTarget::Global),
        Some(target) => ContextMenuTarget::from_c(target).ok_or(()),
    }
}

/// The app's builder behind the plugin's C builder, with the shared state that guards the app's
/// code.
///
/// The app's builder sits in an `UnsafeCell`, so the plugin's C context is only ever a shared
/// reference: the thread check reads `host_state` through it before any `&mut` to the app's builder
/// exists.
struct AppBuilder<'a> {
    app: UnsafeCell<&'a mut dyn ContextMenuBuilder>,
    host_state: &'a HostState,
}

/// Reads an item of `kind` out of its C struct: `None` when the data is missing, a string is not
/// UTF-8, or the id is `CLAP_INVALID_ID`.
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
    let host_state = ctx.host_state;
    // The builder is used on the thread it was provided on, checked before the app's builder is borrowed.
    if !host_state.require_main_context() {
        return false;
    }
    host_state.guarded(false, || {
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
    if !ctx.host_state.require_main_context() {
        return false;
    }
    ctx.host_state.guarded(false, || {
        ContextMenuItemKind::try_from(item_kind).is_ok_and(|kind| {
            // SAFETY: as in `builder_add_item`.
            unsafe { &**ctx.app.get() }.supports(kind)
        })
    })
}

/// The entries a plugin adds to the menu a user opens on one of its knobs.
///
/// A *context menu* is the menu of a right click. An app that draws its own asks the plugin for its
/// entries, and tells it which one was chosen. Ask for this with
/// [`Plugin::context_menu`](crate::Plugin::context_menu), which answers `None` when the plugin adds
/// no entries. This is `clap_plugin_context_menu`, under `clap.context-menu/1` or its compat id,
/// and both calls are `[main-thread]`.
///
/// # Examples
///
/// Collecting the plugin's entries and choosing one:
///
/// ```
/// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let host = Host::new(main, "my-host", "0.1")?;
/// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
/// # let factory = entry.plugin_factory().ok_or("no plugins")?;
/// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
/// use tutti_clap::{ContextMenuBuilder, ContextMenuItem, ContextMenuItemKind, ContextMenuTarget, Id};
///
/// #[derive(Default)]
/// struct Menu(Vec<(String, Id)>);
///
/// impl ContextMenuBuilder for Menu {
///     fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool {
///         if let ContextMenuItem::Entry { label, is_enabled: true, action_id } = item {
///             self.0.push((label.to_owned(), action_id));
///         }
///         true
///     }
///     fn supports(&self, _: ContextMenuItemKind) -> bool {
///         true
///     }
/// }
///
/// let mut context = plugin.context_menu().ok_or("no entries")?;
/// let mut menu = Menu::default();
/// context.populate(ContextMenuTarget::Global, &mut menu)?;
/// assert_eq!(menu.0[0].0, "Open");
///
/// // The user picks the first entry.
/// context.perform(ContextMenuTarget::Global, menu.0[0].1)?;
/// # Ok(())
/// # }
/// ```
///
/// Collecting the labels of the entries for a parameter:
///
/// ```no_run
/// use tutti_clap::{ContextMenuBuilder, ContextMenuItem, ContextMenuItemKind, ContextMenuTarget};
/// use tutti_clap::{Inactive, Plugin};
/// use tutti_clap::tutti_param::ParamId;
///
/// #[derive(Default)]
/// struct Labels(Vec<String>);
///
/// impl ContextMenuBuilder for Labels {
///     fn add_item(&mut self, item: ContextMenuItem<'_>) -> bool {
///         if let ContextMenuItem::Entry { label, .. } = item {
///             self.0.push(label.to_owned());
///         }
///         true
///     }
///     fn supports(&self, kind: ContextMenuItemKind) -> bool {
///         kind == ContextMenuItemKind::Entry
///     }
/// }
///
/// fn entries(plugin: &mut Plugin<Inactive>) -> Result<Vec<String>, tutti_clap::Error> {
///     let Some(mut menu) = plugin.context_menu() else { return Ok(Vec::new()) };
///     let mut labels = Labels::default();
///     menu.populate(ContextMenuTarget::Param(ParamId::new(0)), &mut labels)?;
///     Ok(labels.0)
/// }
/// ```
///
/// # Using it
///
/// CLAP lets each side add entries to the other's menu, and both directions build a menu through
/// [`ContextMenuBuilder`]. For the plugin's entries in the app's menu:
///
/// 1. [`populate`](Self::populate) with a [`ContextMenuTarget`] and the app's builder. The plugin
///    calls [`add_item`](ContextMenuBuilder::add_item) once per [`ContextMenuItem`], and
///    [`supports`](ContextMenuBuilder::supports) to ask which kinds the app can show.
/// 2. When the user picks an entry, [`perform`](Self::perform) with the same target and the entry's
///    action id.
///
/// For the app's entries in the plugin's own menu, implement [`HostContextMenu`] and register it
/// with [`Host::with_context_menu`](crate::Host::with_context_menu). The plugin then calls the
/// trait on the main thread, inside its own call.
///
/// # Specification
///
/// `context-menu.h`.
pub struct PluginContextMenu<'a, C> {
    view: View<'a, clap_plugin_context_menu>,
    host_state: &'a HostState,
    _context: PhantomData<C>,
}

impl<'a, C: Main> PluginContextMenu<'a, C> {
    pub(crate) fn new(plugin: PluginPtr, host_state: &'a HostState) -> Option<Self> {
        Some(Self {
            view: View::lookup(
                plugin,
                &[CLAP_EXT_CONTEXT_MENU, CLAP_EXT_CONTEXT_MENU_COMPAT],
            )?,
            host_state,
            _context: PhantomData,
        })
    }

    /// Asks the plugin to add its items for `target` to `builder` (`populate`, `[main-thread]`).
    ///
    /// A panic in `builder` is caught and counted: the item it was adding is refused to the plugin,
    /// and the call goes on.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has
    /// no `populate`.
    ///
    /// # Examples
    ///
    /// See [`PluginContextMenu`] for an example.
    pub fn populate(
        &mut self,
        target: ContextMenuTarget,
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
            host_state: self.host_state,
        };
        let c_builder = clap_context_menu_builder {
            ctx: ptr::from_ref(&ctx).cast_mut().cast(),
            add_item: Some(builder_add_item),
            supports: Some(builder_supports),
        };
        let c_target = target.to_c();
        // SAFETY: the plugin's own function, on the main thread; the target is `c_target`, and the
        // builder's context lives until the call returns.
        let done = unsafe {
            call(
                self.view.plugin(),
                &raw const c_target,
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

    /// Performs the plugin's action `action_id`, which an earlier [`populate`](Self::populate) gave
    /// the app (`perform`, `[main-thread]`); `target` is the one `populate` was given.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Refused`] when the plugin returns false; [`ErrorKind::Malformed`] when it has
    /// no `perform`.
    ///
    /// # Examples
    ///
    /// An action the plugin does not know is refused:
    ///
    /// ```
    /// # use tutti_clap::{Entry, Host, tutti_rt_main_thread::MainThreadMarker};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let host = Host::new(main, "my-host", "0.1")?;
    /// # let entry = Entry::open(tutti_clap_test_plugin::library_path())?;
    /// # let factory = entry.plugin_factory().ok_or("no plugins")?;
    /// # let mut plugin = factory.create_plugin(&host, "tutti.test.effect")?;
    /// use tutti_clap::{ContextMenuTarget, ErrorKind, Id};
    ///
    /// let mut context = plugin.context_menu().ok_or("no entries")?;
    /// let unknown = Id::new(99).ok_or("an id")?;
    /// let refused = context.perform(ContextMenuTarget::Global, unknown);
    /// assert_eq!(refused.unwrap_err().kind(), ErrorKind::Refused);
    /// # Ok(())
    /// # }
    /// ```
    pub fn perform(&mut self, target: ContextMenuTarget, action_id: Id) -> Result<(), Error> {
        let c_target = target.to_c();
        let call = self.view.ext().perform.ok_or_else(|| {
            Error::new(
                ErrorKind::Malformed,
                "perform a context menu action",
                "the plugin has no perform",
            )
        })?;
        // SAFETY: the plugin's own function, on the main thread; the target is `c_target`.
        let done = unsafe { call(self.view.plugin(), &raw const c_target, action_id.get()) };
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
