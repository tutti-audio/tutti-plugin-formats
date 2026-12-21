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
/// The trait runs on the main thread inside the plugin's call and must not call the plugin that is calling
/// it. It is dropped on the main thread, when the menu ends.
pub trait HostMenu {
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
    ///
    /// An index outside `items`, or of a disabled item or a separator, is a dismissal: nothing runs, and the
    /// plugin is answered as for any shown menu.
    fn popup(&mut self, items: &[ContextMenuItem], x: i32, y: i32) -> Option<usize>;
}
