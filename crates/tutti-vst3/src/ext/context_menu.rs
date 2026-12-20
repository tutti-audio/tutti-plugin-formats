//! `ivstcontextmenu.h`: the context menu a plugin asks the host for (`IComponentHandler3::createContextMenu`).
//!
//! A plugin's editor asks the host for a menu for a parameter (or for the view as a whole), adds its own
//! items, and asks the host to pop it up where the user clicked. The host's part is the app's: it adds its
//! own items (a parameter's "learn", "reset"), shows the merged list and runs what the user chose. The app
//! gives the binding a [`HostContextMenu`] with [`Host::with_context_menu`](crate::host::Host::with_context_menu)
//! (which offers [`HostExtensions::COMPONENT_HANDLER_3`](crate::host::HostExtensions::COMPONENT_HANDLER_3)),
//! and it answers every request with a [`ContextMenuBuilder`].
//!
//! # What the binding does
//!
//! `createContextMenu` is `[UI-thread]` and runs on the main thread inside the plugin's call. The binding
//! answers it with a COM menu object that holds the builder, the host's items (asked once, when the menu is
//! made) and the items the plugin adds with `addItem`, each with the plugin's `IContextMenuTarget`. When the
//! plugin calls `popup`, the builder's [`popup`](ContextMenuBuilder::popup) gets the host's items followed by
//! the plugin's, and answers the index the user chose, if any. A host item is run with
//! [`run_host_item`](ContextMenuBuilder::run_host_item); a plugin item calls the plugin's
//! `executeMenuItem(tag)` after the builder's call has returned.
//!
//! The menu object is lent to the plugin, which may keep it as long as it likes. It is inert after the
//! plugin ends (every call answers `kResultFalse`), and the binding keeps at most
//! [`MAX_MENUS`] live: a request that would exceed it answers null and counts in
//! [`Plugin::host_events_lost`](crate::plugin::Plugin::host_events_lost) (a plugin that releases its menus frees
//! the room).
//!
//! A request is refused (null, nothing counted) when [`HostExtensions::COMPONENT_HANDLER_3`] is not offered,
//! when the view the plugin names is not the view [`PluginGui`](crate::ext::gui::PluginGui) made, and when
//! the call is not on the main thread (counted in [`Plugin::misthreaded`](crate::plugin::Plugin::misthreaded)).
//!
//! # Examples
//!
//! A host that adds one item and shows nothing:
//!
//! ```
//! use tutti_vst3::ext::context_menu::{ContextMenuBuilder, ContextMenuItem, HostContextMenu, ItemFlags};
//! use tutti_vst3::plugin::InstanceId;
//! use tutti_vst3::tutti_units::ParamId;
//!
//! struct Menus;
//! struct Menu;
//!
//! impl HostContextMenu for Menus {
//!     fn create_menu(
//!         &mut self,
//!         _plugin: InstanceId,
//!         _param: Option<ParamId>,
//!     ) -> Option<Box<dyn ContextMenuBuilder>> {
//!         Some(Box::new(Menu))
//!     }
//! }
//!
//! impl ContextMenuBuilder for Menu {
//!     fn host_items(&mut self) -> Vec<ContextMenuItem> {
//!         vec![ContextMenuItem::new("Reset", 1)]
//!     }
//!     fn run_host_item(&mut self, tag: i32) -> bool {
//!         tag == 1
//!     }
//!     fn popup(&mut self, items: &[ContextMenuItem], _x: i32, _y: i32) -> Option<usize> {
//!         items.iter().position(|item| !item.flags.contains(ItemFlags::DISABLED))
//!     }
//! }
//! ```
//!
//! [`HostExtensions::COMPONENT_HANDLER_3`]: crate::host::HostExtensions::COMPONENT_HANDLER_3

use bitflags::bitflags;
use tutti_units::ParamId;

use crate::plugin::InstanceId;

/// How many menus a plugin may hold at once.
pub const MAX_MENUS: usize = 8;

/// How many items one menu holds, the host's and the plugin's together.
pub const MAX_ITEMS: usize = 64;

bitflags! {
    /// The flags of a menu item (`IContextMenuItem::Flags`, `ivstcontextmenu.h:37-49`).
    ///
    /// The header's `kIsGroupStart` and `kIsGroupEnd` are a combination of the others
    /// (`kIsSeparator | kIsDisabled`-shaped values 10 and 17), so [`GROUP_START`](Self::GROUP_START) and
    /// [`GROUP_END`](Self::GROUP_END) overlap [`DISABLED`](Self::DISABLED) and [`SEPARATOR`](Self::SEPARATOR).
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    pub struct ItemFlags: u32 {
        /// `kIsSeparator`: the item is a separator line.
        const SEPARATOR = 1;
        /// `kIsDisabled`: the item is shown, greyed out.
        const DISABLED = 1 << 1;
        /// `kIsChecked`: the item has a check mark.
        const CHECKED = 1 << 2;
        /// `kIsGroupStart` (`10`): the item starts a group of items; its name is the group's.
        const GROUP_START = 1 << 3 | 1 << 1;
        /// `kIsGroupEnd` (`17`): the item ends a group.
        const GROUP_END = 1 << 4 | 1;
    }
}

/// An item of a context menu (`IContextMenuItem`).
///
/// # Examples
///
/// ```
/// use tutti_vst3::ext::context_menu::{ContextMenuItem, ItemFlags};
///
/// let item = ContextMenuItem::new("Mute", 4).with_flags(ItemFlags::CHECKED);
/// assert_eq!(item.name, "Mute");
/// assert!(item.flags.contains(ItemFlags::CHECKED));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ContextMenuItem {
    /// The text, at most 127 UTF-16 units.
    pub name: String,
    /// The item's tag: what `executeMenuItem` is called with.
    pub tag: i32,
    /// The item's flags, as bits (`flags` of the header).
    pub flags: ItemFlags,
}

impl ContextMenuItem {
    /// An item with no flags.
    #[must_use]
    pub fn new(name: impl Into<String>, tag: i32) -> Self {
        Self {
            name: name.into(),
            tag,
            flags: ItemFlags::empty(),
        }
    }

    /// With `flags`.
    #[must_use]
    pub fn with_flags(mut self, flags: ItemFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// The app's answer to a plugin's request for a context menu, called on the instance's main thread inside
/// the plugin's call. Register it with [`Host::with_context_menu`](crate::host::Host::with_context_menu).
pub trait HostContextMenu {
    /// The plugin asks for a menu for `param`, or for the whole view when `param` is `None`. `None` answers
    /// the plugin with null (no menu).
    fn create_menu(
        &mut self,
        plugin: InstanceId,
        param: Option<ParamId>,
    ) -> Option<Box<dyn ContextMenuBuilder>>;
}

/// The host's side of one context menu.
///
/// The trait runs on the main thread inside the plugin's call and must not call the plugin that is calling
/// it. It is dropped on the main thread, when the menu ends.
pub trait ContextMenuBuilder {
    /// The items the host adds to the menu, asked once, when the menu is made. The default is none.
    fn host_items(&mut self) -> Vec<ContextMenuItem> {
        Vec::new()
    }

    /// Runs the host item with `tag`: the user chose it in [`popup`](Self::popup) (or the plugin called the
    /// target `getItem` gave it). True when the item ran.
    fn run_host_item(&mut self, tag: i32) -> bool;

    /// Shows `items` at (`x`, `y`) of the view and answers the index of the one the user chose, `None` when
    /// the menu was dismissed. The host's items come first, in the order of
    /// [`host_items`](Self::host_items), then the plugin's, in the order it added them.
    fn popup(&mut self, items: &[ContextMenuItem], x: i32, y: i32) -> Option<usize>;
}
