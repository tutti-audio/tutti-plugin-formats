use bitflags::bitflags;
use tutti_param::ParamId;

use crate::plugin::InstanceId;

/// How many menus a plugin may hold at once.
pub const MAX_MENUS: usize = 8;

/// How many items one menu holds, the host's and the plugin's together.
pub const MAX_ITEMS: usize = 64;

bitflags! {
    /// The flags of a menu item (`IContextMenuItem::Flags`, `ivstcontextmenu.h:37-49`).
    ///
    /// The header's `kIsGroupStart` (10) and `kIsGroupEnd` (17) are values that contain others: start is
    /// `8 | kIsDisabled` and end is `16 | kIsSeparator`, so [`GROUP_START`](Self::GROUP_START) and
    /// [`GROUP_END`](Self::GROUP_END) overlap [`DISABLED`](Self::DISABLED) and
    /// [`SEPARATOR`](Self::SEPARATOR). A plugin's bits are kept as they came, unknown ones too.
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
/// use tutti_vst3::{ContextMenuItem, ItemFlags};
///
/// let item = ContextMenuItem::new("Mute", 4).with_flags(ItemFlags::CHECKED);
/// assert_eq!(item.name, "Mute");
/// assert!(item.flags.contains(ItemFlags::CHECKED));
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ContextMenuItem {
    /// The text; a longer one is cut to 127 UTF-16 units when the plugin reads it.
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

/// What became of a menu the plugin popped up: the answer of [`HostMenu::popup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Popup {
    /// The user chose the item at this index of the list `popup` was given. An index outside it, or of a
    /// disabled item or a separator, is a dismissal.
    Chosen(usize),
    /// The menu was closed with nothing chosen.
    Dismissed,
    /// The choice comes later: the app makes it with [`Plugin::run_menu_item`](crate::Plugin::run_menu_item),
    /// or gives up with [`Plugin::dismiss_menu`](crate::Plugin::dismiss_menu).
    Later,
}

/// The app's answer to a plugin's request for a context menu, called on the instance's main thread inside
/// the plugin's call. Register it with [`Host::with_context_menu`](crate::Host::with_context_menu).
pub trait HostContextMenu {
    /// The plugin asks for a menu for `param`, or for the whole view when `param` is `None`. `None` answers
    /// the plugin with null (no menu).
    fn create_menu(
        &mut self,
        plugin: InstanceId,
        param: Option<ParamId>,
    ) -> Option<Box<dyn HostMenu>>;
}

/// The host's side of one context menu: what the app shows and runs for the menu a plugin asked for.
///
/// The trait runs on the main thread and must not call the plugin from inside [`popup`](Self::popup) or
/// [`host_items`](Self::host_items), which run inside the plugin's call. It is dropped on the main thread, when
/// the menu ends.
///
/// [`popup`](Self::popup) either waits for the user and answers [`Popup::Chosen`] or [`Popup::Dismissed`], or
/// opens a menu that does not wait and answers [`Popup::Later`]: the plugin's call returns at once, and the
/// binding keeps the menu until the app calls [`Plugin::run_menu_item`](crate::Plugin::run_menu_item) or
/// [`Plugin::dismiss_menu`](crate::Plugin::dismiss_menu). An instance keeps one waiting menu: a newer one that
/// answers [`Popup::Later`] replaces it. The waiting menu also ends when the plugin's view is destroyed and
/// with the plugin. Each of these drops the `HostMenu`, so its `Drop` is where an app closes what it still
/// shows.
///
/// # Examples
///
/// An app whose own loop draws the menu: `popup` only records what to show.
///
/// ```
/// use std::cell::RefCell;
/// use std::rc::Rc;
///
/// use tutti_vst3::{ContextMenuItem, HostMenu, Main, Plugin, Popup};
///
/// /// The menu on screen, which the app's UI draws each frame.
/// type OnScreen = Rc<RefCell<Option<Vec<ContextMenuItem>>>>;
///
/// struct Menu(OnScreen);
///
/// impl HostMenu for Menu {
///     fn run_host_item(&mut self, _tag: i32) -> bool {
///         false // this host adds no items
///     }
///     fn popup(&mut self, items: &[ContextMenuItem], _x: i32, _y: i32) -> Popup {
///         *self.0.borrow_mut() = Some(items.to_vec());
///         Popup::Later
///     }
/// }
///
/// /// The app's loop, when the user clicks the item at `index`.
/// fn clicked<S: Main>(
///     plugin: &mut Plugin<S>,
///     screen: &OnScreen,
///     index: usize,
/// ) -> Result<(), tutti_vst3::Error> {
///     screen.borrow_mut().take();
///     plugin.run_menu_item(index)
/// }
/// # let _ = clicked::<tutti_vst3::Active>;
/// ```
pub trait HostMenu {
    /// The items the host adds to the menu, asked once, when the menu is made. The default is none.
    fn host_items(&mut self) -> Vec<ContextMenuItem> {
        Vec::new()
    }

    /// Runs the host item with `tag`: the user chose it (in [`popup`](Self::popup), or later with
    /// [`Plugin::run_menu_item`](crate::Plugin::run_menu_item)), or the plugin called the target `getItem` gave
    /// it. True when the item ran.
    fn run_host_item(&mut self, tag: i32) -> bool;

    /// Shows `items` at (`x`, `y`) of the view. The host's items come first, in the order of
    /// [`host_items`](Self::host_items), then the plugin's, in the order it added them.
    fn popup(&mut self, items: &[ContextMenuItem], x: i32, y: i32) -> Popup;
}
