use bitflags::bitflags;
use tutti_param::ParamId;

use crate::plugin::InstanceId;

/// The most menus one plugin may have at once: 8.
///
/// A menu the plugin has released makes room. A request past the limit is answered null, and
/// counted in [`Counts::menus_lost`](crate::Counts::menus_lost).
pub const MAX_MENUS: usize = 8;

/// The most items of one menu, the host's and the plugin's together: 64.
///
/// An item the plugin adds past it is answered `kOutOfMemory`, and a longer list of host items is
/// cut to it. Each is counted in [`Counts::menus_lost`](crate::Counts::menus_lost).
pub const MAX_ITEMS: usize = 64;

bitflags! {
    /// How a menu item looks: greyed out, ticked, or a separator line (`IContextMenuItem::Flags`).
    ///
    /// A plugin's bits are kept as they came, unknown ones too.
    ///
    /// # Examples
    ///
    /// A group's start and end share bits with other flags, so check for them first:
    ///
    /// ```
    /// use tutti_vst3::ItemFlags;
    ///
    /// assert!(ItemFlags::GROUP_START.contains(ItemFlags::DISABLED));
    /// assert!(ItemFlags::GROUP_END.contains(ItemFlags::SEPARATOR));
    /// assert!(!ItemFlags::DISABLED.contains(ItemFlags::GROUP_START));
    /// ```
    ///
    /// # Specification
    ///
    /// The header's `kIsGroupStart` (10) is `8 | kIsDisabled` and `kIsGroupEnd` (17) is
    /// `16 | kIsSeparator` (`ivstcontextmenu.h:37-49`).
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

/// One line of a menu: its text, the number that says which it is, and how it looks
/// (`IContextMenuItem`).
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
    /// Creates an item with no flags.
    ///
    /// See [`ContextMenuItem`] for an example.
    #[must_use]
    pub fn new(name: impl Into<String>, tag: i32) -> Self {
        Self {
            name: name.into(),
            tag,
            flags: ItemFlags::empty(),
        }
    }

    /// Sets the flags.
    ///
    /// See [`ContextMenuItem`] for an example.
    #[must_use]
    pub fn with_flags(mut self, flags: ItemFlags) -> Self {
        self.flags = flags;
        self
    }
}

/// What happened to a menu the plugin asked to show, as [`HostMenu::popup`] answers it.
///
/// # Examples
///
/// ```
/// use tutti_vst3::Popup;
///
/// // The user clicked the second line.
/// let answer = Popup::Chosen(1);
/// assert_ne!(answer, Popup::Dismissed);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Popup {
    /// The user chose the item at this index of the list `popup` was given.
    ///
    /// An index outside the list, or of a disabled item or a separator, counts as a dismissal.
    Chosen(usize),
    /// The menu was closed with nothing chosen.
    Dismissed,
    /// The choice comes later: the app makes it with
    /// [`Plugin::run_menu_item`](crate::Plugin::run_menu_item), or gives up with
    /// [`Plugin::dismiss_menu`](crate::Plugin::dismiss_menu).
    Later,
}

/// The app's side of right-clicking in a plugin's window: it makes the menu.
///
/// A plugin's editor asks the host for a menu, for a knob or for the whole window, so that the host
/// can add lines such as "Automate" or "Reset". Register it with
/// [`Host::with_context_menu`](crate::Host::with_context_menu), which also offers
/// [`HostExtensions::COMPONENT_HANDLER_3`](crate::HostExtensions::COMPONENT_HANDLER_3).
///
/// # Examples
///
/// A host that adds a "Reset" line to every knob's menu:
///
/// ```no_run
/// use tutti_vst3::{ContextMenuItem, Host, HostContextMenu, HostMenu, InstanceId, Popup};
/// use tutti_vst3::tutti_param::ParamId;
///
/// struct Menus;
/// struct Menu(Option<ParamId>);
///
/// impl HostContextMenu for Menus {
///     fn create_menu(
///         &mut self,
///         _plugin: InstanceId,
///         param: Option<ParamId>,
///     ) -> Option<Box<dyn HostMenu>> {
///         Some(Box::new(Menu(param)))
///     }
/// }
///
/// impl HostMenu for Menu {
///     fn host_items(&mut self) -> Vec<ContextMenuItem> {
///         self.0.map(|_| ContextMenuItem::new("Reset", 1)).into_iter().collect()
///     }
///     fn run_host_item(&mut self, tag: i32) -> bool {
///         tag == 1 // reset the parameter here
///     }
///     fn popup(&mut self, _items: &[ContextMenuItem], _x: i32, _y: i32) -> Popup {
///         Popup::Dismissed // show them at (x, y) and answer what the user picked
///     }
/// }
///
/// # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
/// let host = Host::new(main, "my host")?.with_context_menu(Menus);
/// # let _ = host;
/// # Ok(()) }
/// ```
///
/// # Using it
///
/// 1. Implement this trait and register it.
/// 2. [`create_menu`](Self::create_menu) runs when the plugin calls `createContextMenu`, with the
///    plugin's [`InstanceId`] and the parameter the menu is for.
/// 3. [`HostMenu::host_items`] is asked once, when the menu is made. The plugin may add its own
///    items with `addItem` and remove them with `removeItem`.
/// 4. When the plugin calls `popup`, [`HostMenu::popup`] gets your items and then the plugin's, and
///    answers a [`Popup`].
///
/// # What you promise
///
/// Registering the trait promises that you answer on the main thread, inside the plugin's call, and
/// never call the plugin that is calling. The [`HostMenu`] is dropped on the main thread.
///
/// # When a request is refused
///
/// The plugin gets no menu (null) when:
///
/// - no `HostContextMenu` is registered, or [`create_menu`](Self::create_menu) answers `None`;
/// - the parameter id is above `0x7FFFFFFF`;
/// - the view it names is not the editor [`PluginGui`](crate::PluginGui) made (a null view stands
///   for the whole plugin, though the header asks for a valid one);
/// - the trait is already running
///   ([`Counts::busy_calls`](crate::Counts::busy_calls)), or the call is not on the main thread
///   ([`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls));
/// - [`MAX_MENUS`] menus exist.
///
/// A panic in your trait is caught and counted in [`Counts::panics`](crate::Counts::panics).
///
/// # What the binding does
///
/// It answers `createContextMenu` with a COM menu object that holds your [`HostMenu`], its items
/// and the plugin's, each with the plugin's `IContextMenuTarget`.
///
/// The plugin's `popup` answers `kResultFalse` when the menu could not be shown (another thread,
/// the menu busy, the menu ended). It answers `kResultOk` when it was shown, chosen from, dismissed
/// or left waiting.
///
/// A selectable item the plugin adds has a target. A separator or a group item may have none
/// (`getItem`: "target could be not assigned"); `addItem` refuses any other item without one
/// (`kInvalidArgument`).
///
/// The menu object is lent to the plugin, which may keep it as long as it likes. It is never freed
/// while the module lives, nor while the plugin holds a count on it, and is inert once it has ended
/// (every call answers
/// `kResultFalse`): a waiting menu when its choice is made or given up, every menu when the plugin
/// ends.
///
/// [`Counts::menus_lost`](crate::Counts::menus_lost) counts the losses at the two limits: a menu
/// past [`MAX_MENUS`], an `addItem` past [`MAX_ITEMS`] and each of your items cut. It is
/// cumulative.
///
/// # Specification
///
/// `IComponentHandler3::createContextMenu` (`ivstcontextmenu.h`), `[UI-thread]`.
pub trait HostContextMenu {
    /// Returns a menu for `param`, or for the whole window when `param` is `None`.
    ///
    /// `None` answers the plugin null, so it shows no menu.
    ///
    /// See [`HostContextMenu`] for an example.
    fn create_menu(
        &mut self,
        plugin: InstanceId,
        param: Option<ParamId>,
    ) -> Option<Box<dyn HostMenu>>;
}

/// One menu: the app's own lines, how it is shown, and what a click does.
///
/// Your [`HostContextMenu`] makes one for each request. [`popup`](Self::popup) either waits for the
/// user and answers [`Popup::Chosen`] or [`Popup::Dismissed`], or opens a menu that does not wait
/// and answers [`Popup::Later`].
///
/// A host item is run with [`run_host_item`](Self::run_host_item). A plugin's item is run by the
/// plugin (`IContextMenuTarget::executeMenuItem`), after the menu's call has returned.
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
///
/// # Waiting or later
///
/// The SDK's example calls `popup` and then `release`, and says nothing of when `popup` returns. A
/// host that can wait inside the call (a native menu with its own event loop) answers `Chosen` or
/// `Dismissed`. A host whose own loop draws the menu, or one that hosts the plugin for another
/// process, cannot: it opens its menu and answers `Later`.
///
/// # After `Later`
///
/// The plugin's `popup` returns `kResultOk` at once, the plugin releases the menu, and the binding
/// keeps its items and targets until the menu ends. It waits for
/// [`Plugin::run_menu_item`](crate::Plugin::run_menu_item) or
/// [`Plugin::dismiss_menu`](crate::Plugin::dismiss_menu). The index is into the list `popup` was
/// given, whatever the plugin adds or removes afterwards.
///
/// A plugin has one waiting menu: a newer one that answers `Later` replaces it. A newer menu
/// answered at once leaves it waiting, and a waiting menu popped up again stops waiting unless the
/// answer is `Later` once more.
///
/// Destroying the editor ends the waiting menu, since a target is called only while the plug view
/// exists ("UI-thread & (Initialized | Connected) & plugView"). This holds for a menu asked for
/// with a null view too. Dropping or closing the plugin ends it, before the plugin is terminated.
///
/// A menu that ends drops its `HostMenu`, on the main thread, so close what you still show in
/// `Drop`.
///
/// # Threads
///
/// The trait runs on the main thread. It must not call the plugin from inside
/// [`popup`](Self::popup) or [`host_items`](Self::host_items), which run inside the plugin's call.
pub trait HostMenu {
    /// Returns the lines the app adds to the menu. The default is none.
    ///
    /// It is asked once, when the menu is made. A list longer than [`MAX_ITEMS`] is cut.
    ///
    /// See [`HostContextMenu`] for an example.
    fn host_items(&mut self) -> Vec<ContextMenuItem> {
        Vec::new()
    }

    /// Runs the app's item with `tag`, and returns whether it ran.
    ///
    /// It is called when the user chose it (in [`popup`](Self::popup), or later with
    /// [`Plugin::run_menu_item`](crate::Plugin::run_menu_item)), or when the plugin called the
    /// target `getItem` gave it. A disabled item or a separator is never run.
    ///
    /// See [`HostContextMenu`] for an example.
    fn run_host_item(&mut self, tag: i32) -> bool;

    /// Shows `items` at (`x`, `y`) of the editor, and says what the user did.
    ///
    /// The app's items come first, in the order of [`host_items`](Self::host_items), then the
    /// plugin's, in the order it added them.
    ///
    /// See [`HostMenu`] for an example.
    fn popup(&mut self, items: &[ContextMenuItem], x: i32, y: i32) -> Popup;
}
