//! `gui.h`: a plugin's window, embedded in the host's or floating, and what the plugin asks of the host's.
//!
//! A plugin with a gui draws its own window. The host either gives it a parent window to draw into
//! ([`Embedding::Embedded`]) or lets the plugin open a window of its own ([`Embedding::Floating`]). The
//! plugin side is [`PluginGui`]; the host side is split by what the answer needs: `resize_hints_changed` and
//! `closed` are [`GuiNotices`] in [`Notices`](crate::host::Notices); `request_resize`, `request_show` and
//! `request_hide` answer, so they call the app's [`HostGui`], registered with
//! [`Host::with_gui`](crate::host::Host::with_gui).
//!
//! # Using it
//!
//! Every call is `[main-thread]` and exists on an [`Inactive`](crate::plugin::Inactive) and an
//! [`Active`](crate::plugin::Active) plugin: a gui is independent of activation.
//!
//! 1. [`Plugin::gui`](crate::plugin::Plugin::gui) gives the view, `None` when the plugin has no gui.
//! 2. Pick an api and an embedding. [`is_api_supported`](PluginGui::is_api_supported) asks about one;
//!    [`preferred_api`](PluginGui::preferred_api) is the plugin's own hint, which the host need not honor.
//!    An embedded gui needs the [`WindowApi`] of the parent the host will give (`x11` on an X11 window, and
//!    so on); a floating gui may pass `None`.
//! 3. [`create`](PluginGui::create) makes the gui's resources. Nothing is visible yet.
//! 4. Embedded: [`set_scale`](PluginGui::set_scale) if the api uses physical sizes (not Cocoa, UIKit or
//!    webview), [`size`](PluginGui::size), and [`set_parent`](PluginGui::set_parent) with the host's window.
//!    Floating: [`set_transient`](PluginGui::set_transient) keeps the window above the host's, and
//!    [`suggest_title`](PluginGui::suggest_title) names it.
//! 5. [`show`](PluginGui::show) and [`hide`](PluginGui::hide) toggle visibility; the resources stay.
//! 6. An embedded window follows the host window's size: [`can_resize`](PluginGui::can_resize),
//!    [`resize_hints`](PluginGui::resize_hints) and [`adjust_size`](PluginGui::adjust_size) say what is
//!    allowed and [`set_size`](PluginGui::set_size) applies it.
//! 7. [`destroy`](PluginGui::destroy) frees the resources and drops the window object the plugin was given.
//!    Dropping the [`Plugin`](crate::plugin::Plugin) destroys a gui that is still there, before the
//!    activation and the plugin, as CLAP orders it.
//!
//! The view takes the window by value: [`set_parent`](PluginGui::set_parent) and
//! [`set_transient`](PluginGui::set_transient) want a `HasWindowHandle + 'static` and keep it alive until
//! `destroy` or the next call, because the plugin holds the native handle that long.
//!
//! # What the host must do
//!
//! Registering a [`HostGui`] with [`Host::with_gui`](crate::host::Host::with_gui) offers `clap.gui` to the
//! plugins made with that host and promises these:
//!
//! - Answer `request_resize` on the main thread: [`HostGui::request_resize`] returns true if the size is
//!   accepted (and the host then resizes its window; it need not call [`set_size`](PluginGui::set_size)),
//!   and [`request_show`](HostGui::request_show) and [`request_hide`](HostGui::request_hide) show or hide
//!   the host's frame around the gui.
//! - Read [`Notices::gui`](crate::host::Notices::gui) after a [`take_notices`](crate::plugin::Plugin::take_notices):
//!   requests a plugin made off the main thread are recorded there as the last of each kind, and the
//!   app applies them on its own thread ([`set_size`](PluginGui::set_size) to revert a resize that cannot be
//!   satisfied). `closed` with [`was_destroyed`](Closed::was_destroyed) set must be answered with
//!   [`destroy`](PluginGui::destroy).
//! - Re-read [`resize_hints`](PluginGui::resize_hints) after
//!   [`Changed::GUI_RESIZE_HINTS`](crate::host::Changed::GUI_RESIZE_HINTS).
//!
//! # Errors
//!
//! [`ErrorKind::InvalidInput`] is a call the typestate of the gui refuses without calling the plugin: a call
//! before `create`, a call that needs an embedded gui on a floating one (or the reverse), a second `create`,
//! a NUL in a name, a window of the wrong api. [`ErrorKind::Refused`] is the plugin returning false.
//! [`ErrorKind::Malformed`] is a function the plugin must have for the call and has not.
//!
//! # Examples
//!
//! Open an embedded gui in a host window, size it, and close it:
//!
//! ```no_run
//! use tutti_clap::ext::gui::{Embedding, GuiSize, WindowApi};
//! use tutti_clap::plugin::{Inactive, Plugin};
//! use tutti_clap::raw_window_handle::HasWindowHandle;
//!
//! fn open(
//!     plugin: &mut Plugin<Inactive>,
//!     window: impl HasWindowHandle + 'static,
//! ) -> Result<(), tutti_clap::Error> {
//!     let Some(mut gui) = plugin.gui() else { return Ok(()) };
//!     if !gui.is_api_supported(WindowApi::X11, Embedding::Embedded)? {
//!         return Ok(());
//!     }
//!     gui.create(Some(WindowApi::X11), Embedding::Embedded)?;
//!     let _ = gui.set_scale(1.0); // a plugin may ignore the scale: `Refused`
//!     gui.set_parent(window)?;
//!     if gui.can_resize()? {
//!         let wanted = gui.adjust_size(GuiSize::new(800, 600)).unwrap_or(GuiSize::new(800, 600));
//!         gui.set_size(wanted)?;
//!     }
//!     gui.show()?;
//!     assert!(gui.size().is_some());
//!     gui.destroy();
//!     Ok(())
//! }
//! ```
//!
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed

use std::ffi::{CStr, CString, c_char, c_ulong, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::ptr;

use clap_sys::ext::gui::{
    CLAP_EXT_GUI, CLAP_WINDOW_API_COCOA, CLAP_WINDOW_API_UIKIT, CLAP_WINDOW_API_WAYLAND,
    CLAP_WINDOW_API_WIN32, CLAP_WINDOW_API_X11, clap_gui_resize_hints, clap_plugin_gui,
    clap_window, clap_window_handle,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::error::{Error, ErrorKind};
use crate::ext::View;
use crate::plugin::{InstanceId, Main, PluginPtr};
use crate::shared::{GUI_EMBEDDED, GUI_FLOATING, GUI_NONE, Shared};

/// The windowing API a gui is made for (`CLAP_WINDOW_API_*`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::gui::WindowApi;
///
/// assert_eq!(WindowApi::X11.as_str(), "x11");
/// assert_eq!(WindowApi::X11.to_string(), "x11");
/// assert_eq!(WindowApi::from("x11"), WindowApi::X11);
/// assert_eq!(WindowApi::from("Bob").as_str(), "Bob");
/// assert!(matches!(WindowApi::from("Bob"), WindowApi::Other(_)));
/// ```
///
/// One name is one value: [`From<&str>`] is the only way to make an [`Other`](Self::Other), so it never
/// holds a name CLAP defines, and `Eq` and `Hash` agree with the name, with or without the
/// `unstable-drafts` feature. `Display` and `AsRef<str>` give the name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum WindowApi {
    /// `win32`: the parent is an `HWND`.
    Win32,
    /// `cocoa`: the parent is an `NSView`. Cocoa sizes are logical: the host does not call `set_scale`.
    Cocoa,
    /// `uikit`: the parent is a `UIView`. UIKit sizes are logical: the host does not call `set_scale`.
    UiKit,
    /// `x11`: the parent is an X window id.
    X11,
    /// `wayland`: only floating windows (gui.h: embedding is not supported).
    Wayland,
    /// `webview` (draft `clap.webview/3`): the plugin's gui is a web page the host shows. The variant is
    /// always there, so one name is one value in every build; the gui calls that need the webview extension
    /// (`PluginGui::set_parent_webview`) exist with the `unstable-drafts` feature, and without it
    /// [`PluginGui::create`] refuses this api. Sizes are logical: the host does not call `set_scale`.
    Webview,
    /// Any other name a plugin gives, a name CLAP does not define.
    Other(UnknownWindowApi),
}

/// A window api name CLAP does not define: made only by [`WindowApi::from`], so it never holds a name the
/// other variants spell.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct UnknownWindowApi(String);

impl UnknownWindowApi {
    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UnknownWindowApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for UnknownWindowApi {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<&str> for WindowApi {
    /// The API CLAP names `name`, or [`Other`](Self::Other).
    fn from(name: &str) -> Self {
        match name {
            "win32" => Self::Win32,
            "cocoa" => Self::Cocoa,
            "uikit" => Self::UiKit,
            "x11" => Self::X11,
            "wayland" => Self::Wayland,
            "webview" => Self::Webview,
            other => Self::Other(UnknownWindowApi(other.to_owned())),
        }
    }
}

impl fmt::Display for WindowApi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The name, as CLAP spells it.
#[cfg(feature = "serde")]
impl serde::Serialize for WindowApi {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Read through [`From<&str>`], so a name CLAP defines is its own variant and one name is one value.
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for WindowApi {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = <String as serde::Deserialize>::deserialize(deserializer)?;
        Ok(Self::from(name.as_str()))
    }
}

impl AsRef<str> for WindowApi {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl WindowApi {
    /// CLAP's name of the API.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Win32 => "win32",
            Self::Cocoa => "cocoa",
            Self::UiKit => "uikit",
            Self::X11 => "x11",
            Self::Wayland => "wayland",
            Self::Webview => "webview",
            Self::Other(name) => name.as_str(),
        }
    }

    fn to_c(&self) -> Option<CString> {
        let known: &CStr = match self {
            Self::Win32 => CLAP_WINDOW_API_WIN32,
            Self::Cocoa => CLAP_WINDOW_API_COCOA,
            Self::UiKit => CLAP_WINDOW_API_UIKIT,
            Self::X11 => CLAP_WINDOW_API_X11,
            Self::Wayland => CLAP_WINDOW_API_WAYLAND,
            Self::Webview => clap_sys::ext::draft::webview::CLAP_WINDOW_API_WEBVIEW,
            Self::Other(name) => return CString::new(name.as_str()).ok(),
        };
        Some(known.to_owned())
    }
}

/// Whether the plugin's window is inside the host's or the plugin's own (`is_floating`).
///
/// # Examples
///
/// ```
/// use tutti_clap::ext::gui::Embedding;
///
/// assert!(Embedding::Floating.is_floating());
/// assert!(!Embedding::Embedded.is_floating());
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Embedding {
    /// The plugin embeds its window in the parent the host gives ([`PluginGui::set_parent`]).
    Embedded,
    /// The plugin's window is not managed by the host ([`PluginGui::set_transient`] keeps it above one).
    Floating,
}

impl Embedding {
    /// CLAP's `is_floating`.
    #[must_use]
    pub fn is_floating(self) -> bool {
        self == Self::Floating
    }

    fn from_floating(is_floating: bool) -> Self {
        if is_floating {
            Self::Floating
        } else {
            Self::Embedded
        }
    }
}

/// A window size in pixels; the windowing API says whether they are physical or logical.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GuiSize {
    /// The width.
    pub width: u32,
    /// The height.
    pub height: u32,
}

impl GuiSize {
    /// A size of `width` by `height`.
    #[must_use]
    pub const fn new(width: u32, height: u32) -> Self {
        Self { width, height }
    }
}

/// What a plugin says about resizing its embedded window (`clap_gui_resize_hints`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ResizeHints {
    /// The window can be resized horizontally.
    pub can_resize_horizontally: bool,
    /// The window can be resized vertically.
    pub can_resize_vertically: bool,
    /// The window keeps its aspect ratio.
    pub preserve_aspect_ratio: bool,
    /// The ratio's width, when it is kept.
    pub aspect_ratio_width: u32,
    /// The ratio's height, when it is kept.
    pub aspect_ratio_height: u32,
}

/// `closed`: the plugin's floating window was closed, or the connection to the gui was lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Closed {
    /// The gui was destroyed: the app must call [`PluginGui::destroy`] to acknowledge it.
    pub was_destroyed: bool,
}

/// What a plugin asked about its gui from a thread other than the main one, or told the app, since the last
/// [`take_notices`](crate::plugin::Plugin::take_notices).
///
/// Each field is a level: the last request wins (`closed` keeps `was_destroyed` once it was true). The three
/// requests ([`resize`](Self::resize), [`visible`](Self::visible)) are recorded only when they are made off
/// the main thread, where a call to the app's [`HostGui`] would run app code on the plugin's thread; on the
/// main thread they reach the [`HostGui`] and are not recorded.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct GuiNotices {
    /// `request_resize`, off the main thread: the last size asked for. The call answered true, as gui.h says
    /// of a call off the main thread: the host acknowledged it and will process it asynchronously (calling
    /// [`PluginGui::set_size`] to revert it if it cannot be satisfied). A request with a side above
    /// `i32::MAX` is not recorded and answers false.
    pub resize: Option<GuiSize>,
    /// `request_show` (`Some(true)`) or `request_hide` (`Some(false)`), off the main thread: the last one. They
    /// answered true: the binding's own choice, since gui.h states no rule for them.
    pub visible: Option<bool>,
    /// `closed`.
    pub closed: Option<Closed>,
}

/// The app's answers to a plugin's gui requests, called on the instance's main thread inside the plugin's call.
///
/// Register it with [`Host::with_gui`](crate::host::Host::with_gui) before the plugin is made: registering it offers
/// `clap.gui` to the plugins. Every call carries the [`InstanceId`] of the plugin that made it.
///
/// A call made on another thread does not reach the trait (see [`GuiNotices`]), nor does a
/// [`request_resize`](Self::request_resize) of a floating gui (gui.h makes it `[thread-safe & !floating]`: the
/// binding answers false). A call made while the trait is running (it called the plugin, which called the host
/// again) answers false without calling it. The trait must not call the plugin that is calling it.
pub trait HostGui {
    /// The plugin asks the host to resize the client area of its embedded window. True if the new size is
    /// accepted; the host does not have to call [`PluginGui::set_size`].
    fn request_resize(&mut self, plugin: InstanceId, size: GuiSize) -> bool;

    /// The plugin asks the host to show its gui. True on success.
    fn request_show(&mut self, plugin: InstanceId) -> bool;

    /// The plugin asks the host to hide its gui. True on success.
    fn request_hide(&mut self, plugin: InstanceId) -> bool;
}

/// The gui a plugin has: whether one was created, and the window object the plugin was given.
///
/// The plugin keeps the handle of a window until `destroy` or the next `set_parent` or `set_transient`,
/// longer than any borrow of the call, so the binding keeps the window object here and drops it only after
/// the call that ends the plugin's use of it returned.
#[derive(Default)]
pub(crate) struct GuiSlot {
    embedding: Option<Embedding>,
    /// The api the gui was created for; `None` for a floating gui created with none.
    api: Option<WindowApi>,
    window: Option<Box<dyn HasWindowHandle>>,
    /// Whether the webview gui was given its parent.
    #[cfg(feature = "unstable-drafts")]
    webview_parented: bool,
}

impl fmt::Debug for GuiSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuiSlot")
            .field("embedding", &self.embedding)
            .field("window", &self.window.is_some())
            .finish()
    }
}

impl GuiSlot {
    /// Whether a gui was created and not destroyed.
    pub(crate) fn is_created(&self) -> bool {
        self.embedding.is_some()
    }

    /// Calls the plugin's `destroy` if a gui exists, then drops the window.
    pub(crate) fn destroy(&mut self, plugin: PluginPtr, shared: &Shared) {
        if self.embedding.take().is_none() {
            return;
        }
        self.api = None;
        #[cfg(feature = "unstable-drafts")]
        {
            self.webview_parented = false;
        }
        if let Some(view) = View::<clap_plugin_gui>::lookup(plugin, &[CLAP_EXT_GUI])
            && let Some(destroy) = view.ext().destroy
        {
            // SAFETY: the plugin's own function, on the main thread, with a gui created.
            unsafe { destroy(view.plugin()) };
        }
        shared.set_gui_embedding(GUI_NONE);
        #[cfg(feature = "unstable-drafts")]
        shared
            .gui_webview
            .store(false, std::sync::atomic::Ordering::Release);
        // After `destroy` returned: the plugin no longer holds the handle.
        self.window = None;
    }
}

/// The plugin's gui (`clap_plugin_gui`), taken with [`Plugin::gui`](crate::plugin::Plugin::gui). The module
/// docs are the guide.
///
/// Every call is `[main-thread]`. The ones CLAP marks `& !floating` (`can_resize`, `resize_hints`,
/// `adjust_size`, `set_size`, `set_parent`) are refused with [`ErrorKind::InvalidInput`] on a floating gui, and
/// the ones marked `& floating` (`set_transient`, `suggest_title`) on an embedded one. A call that needs a
/// created gui is refused (or answers `None` or `false`) before [`create`](Self::create).
///
/// # Examples
///
/// ```no_run
/// # use tutti_clap::ext::gui::{Embedding, WindowApi};
/// # use tutti_clap::plugin::{Inactive, Plugin};
/// # fn open(plugin: &mut Plugin<Inactive>, window: impl raw_window_handle::HasWindowHandle + 'static)
/// #     -> Result<(), tutti_clap::Error> {
/// let mut gui = plugin.gui().expect("a gui");
/// gui.create(Some(WindowApi::X11), Embedding::Embedded)?;
/// gui.set_parent(window)?;
/// gui.show()?;
/// # Ok(()) }
/// ```
pub struct PluginGui<'a, C> {
    view: View<'a, clap_plugin_gui>,
    slot: &'a mut GuiSlot,
    shared: &'a Shared,
    _context: PhantomData<C>,
}

fn invalid(call: &'static str, what: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, call, what)
}

fn refused(call: &'static str, what: &'static str) -> Error {
    Error::new(ErrorKind::Refused, call, what)
}

fn malformed(call: &'static str, what: &'static str) -> Error {
    Error::new(ErrorKind::Malformed, call, what)
}

/// The `clap_window` of a raw handle: its api name and the handle's value.
fn clap_window_of(
    call: &'static str,
    raw: RawWindowHandle,
) -> Result<(&'static CStr, clap_window_handle), Error> {
    let none = ptr::null_mut::<c_void>();
    let mut specific = clap_window_handle { ptr: none };
    let api = match raw {
        RawWindowHandle::Win32(handle) => {
            specific.win32 = handle.hwnd.get() as *mut c_void;
            CLAP_WINDOW_API_WIN32
        }
        RawWindowHandle::AppKit(handle) => {
            specific.cocoa = handle.ns_view.as_ptr();
            CLAP_WINDOW_API_COCOA
        }
        RawWindowHandle::UiKit(handle) => {
            specific.uikit = handle.ui_view.as_ptr();
            CLAP_WINDOW_API_UIKIT
        }
        RawWindowHandle::Xlib(handle) => {
            if handle.window == 0 {
                return Err(invalid(call, "an Xlib window id of 0 is no window"));
            }
            specific.x11 = handle.window;
            CLAP_WINDOW_API_X11
        }
        RawWindowHandle::Xcb(handle) => {
            specific.x11 = c_ulong::from(handle.window.get());
            CLAP_WINDOW_API_X11
        }
        RawWindowHandle::Wayland(_) => {
            return Err(invalid(
                call,
                "gui.h does not support a Wayland window, so embedding is not supported there",
            ));
        }
        _ => {
            return Err(invalid(
                call,
                "the window's handle is of a kind no CLAP window api carries",
            ));
        }
    };
    Ok((api, specific))
}

impl<'a, C> PluginGui<'a, C> {
    pub(crate) fn new(
        plugin: PluginPtr,
        shared: &'a Shared,
        slot: &'a mut GuiSlot,
    ) -> Option<Self> {
        Some(Self {
            view: View::lookup(plugin, &[CLAP_EXT_GUI])?,
            slot,
            shared,
            _context: PhantomData,
        })
    }

    /// The created gui's embedding, or the refusal of `call`.
    fn created(&self, call: &'static str) -> Result<Embedding, Error> {
        self.slot
            .embedding
            .ok_or_else(|| invalid(call, "no gui was created"))
    }

    /// Refuses `call` unless the gui was created with `needed`.
    fn require(&self, call: &'static str, needed: Embedding) -> Result<(), Error> {
        let have = self.created(call)?;
        if have == needed {
            Ok(())
        } else if needed == Embedding::Embedded {
            Err(invalid(call, "the gui is floating"))
        } else {
            Err(invalid(call, "the gui is embedded"))
        }
    }
}

impl<C: Main> PluginGui<'_, C> {
    /// Whether the plugin supports `api`, in a floating or an embedded window (`is_api_supported`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when the api's name holds a NUL; [`ErrorKind::Malformed`] when the plugin
    /// has no `is_api_supported`.
    pub fn is_api_supported(&self, api: WindowApi, embedding: Embedding) -> Result<bool, Error> {
        let call =
            self.view.ext().is_api_supported.ok_or_else(|| {
                malformed("check the gui api", "the plugin has no is_api_supported")
            })?;
        let name = api
            .to_c()
            .ok_or_else(|| invalid("check the gui api", "the api's name holds a NUL"))?;
        // SAFETY: the plugin's own function, on the main thread, with a NUL-terminated name.
        Ok(unsafe { call(self.view.plugin(), name.as_ptr(), embedding.is_floating()) })
    }

    /// The api and embedding the plugin prefers (`get_preferred_api`): a hint, which the host does not have
    /// to honor. `None` when the plugin has none, or names an api that is not UTF-8.
    #[must_use]
    pub fn preferred_api(&self) -> Option<(WindowApi, Embedding)> {
        let call = self.view.ext().get_preferred_api?;
        let mut api: *const c_char = ptr::null();
        let mut floating = false;
        // SAFETY: the plugin's own function, on the main thread; both out-parameters are writable.
        if !unsafe { call(self.view.plugin(), &raw mut api, &raw mut floating) } || api.is_null() {
            return None;
        }
        // SAFETY: the plugin sets `api` to one of its NUL-terminated `CLAP_WINDOW_API_*` constants.
        let name = unsafe { CStr::from_ptr(api) }.to_str().ok()?;
        Some((WindowApi::from(name), Embedding::from_floating(floating)))
    }

    /// Creates the gui's resources (`create`); it is not visible until [`show`](Self::show). `api` may be
    /// `None` for a floating window only.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when a gui exists already, `api` holds a NUL, an embedded window has no
    /// `api`, or a webview gui is floating (a webview api needs the `unstable-drafts` feature, and is refused
    /// without it); [`ErrorKind::Malformed`] when the plugin has no `create`; [`ErrorKind::Refused`] when the
    /// plugin returns false.
    pub fn create(&mut self, api: Option<WindowApi>, embedding: Embedding) -> Result<(), Error> {
        const CREATE: &str = "create the gui";
        if self.slot.is_created() {
            return Err(invalid(CREATE, "a gui exists already"));
        }
        #[cfg(not(feature = "unstable-drafts"))]
        if matches!(api, Some(WindowApi::Webview)) {
            return Err(invalid(
                CREATE,
                "the webview api is a draft and needs unstable-drafts",
            ));
        }
        #[cfg(feature = "unstable-drafts")]
        if matches!(api, Some(WindowApi::Webview)) && embedding == Embedding::Floating {
            return Err(invalid(CREATE, "a webview gui is embedded"));
        }
        let name = match (&api, embedding) {
            (None, Embedding::Embedded) => {
                return Err(invalid(CREATE, "an embedded window needs an api"));
            }
            (None, Embedding::Floating) => None,
            (Some(api), _) => Some(
                api.to_c()
                    .ok_or_else(|| invalid(CREATE, "the api's name holds a NUL"))?,
            ),
        };
        let Some(call) = self.view.ext().create else {
            return Err(malformed(CREATE, "the plugin has no create"));
        };
        // The plugin may call the host's gui requests (and `webview.send`) from `create`: they see the
        // embedding and the webview.
        #[cfg(feature = "unstable-drafts")]
        self.shared.gui_webview.store(
            matches!(api, Some(WindowApi::Webview)),
            std::sync::atomic::Ordering::Release,
        );
        self.shared.set_gui_embedding(match embedding {
            Embedding::Embedded => GUI_EMBEDDED,
            Embedding::Floating => GUI_FLOATING,
        });
        self.shared.close_bind_point();
        // SAFETY: the plugin's own function, on the main thread; the name is null or NUL-terminated.
        let made = unsafe {
            call(
                self.view.plugin(),
                name.as_ref().map_or(ptr::null(), |n| n.as_ptr()),
                embedding.is_floating(),
            )
        };
        if !made {
            self.shared.set_gui_embedding(GUI_NONE);
            #[cfg(feature = "unstable-drafts")]
            self.shared
                .gui_webview
                .store(false, std::sync::atomic::Ordering::Release);
            return Err(refused(CREATE, "the plugin refused to create its gui"));
        }
        self.slot.embedding = Some(embedding);
        self.slot.api = api;
        Ok(())
    }

    /// Frees the gui's resources (`destroy`), then drops the window the plugin was given. Nothing happens
    /// when no gui exists. The next [`create`](Self::create) may pick another api and embedding.
    pub fn destroy(&mut self) {
        self.slot.destroy(self.view.plugin_ptr(), self.shared);
    }

    /// Sets the absolute scale, `2.0` being 200% (`set_scale`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when `scale` is not a positive finite number or no gui exists;
    /// [`ErrorKind::Refused`] when the plugin ignored it or could not apply it, which CLAP allows (a plugin may
    /// work the factor out itself); [`ErrorKind::Unsupported`] when the gui was created for Cocoa or UIKit
    /// (logical sizes; gui.h: "don't call `set_scale()`") or a webview, where the plugin is not called;
    /// [`ErrorKind::Malformed`] when the plugin has no `set_scale`.
    pub fn set_scale(&mut self, scale: f64) -> Result<(), Error> {
        const SET_SCALE: &str = "set the gui scale";
        if !(scale.is_finite() && scale > 0.0) {
            return Err(invalid(
                SET_SCALE,
                "the scale is not a positive finite number",
            ));
        }
        if !self.slot.is_created() {
            return Err(invalid(SET_SCALE, "no gui was created"));
        }
        // gui.h: Cocoa and UIKit use logical sizes, and the host does not call `set_scale()` there.
        if matches!(self.slot.api, Some(WindowApi::Cocoa | WindowApi::UiKit)) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "set the gui scale",
                "a Cocoa or UIKit gui uses logical sizes",
            ));
        }
        if matches!(self.slot.api, Some(WindowApi::Webview)) {
            return Err(Error::new(
                ErrorKind::Unsupported,
                "set the gui scale",
                "a webview gui has logical sizes",
            ));
        }
        let call = self
            .view
            .ext()
            .set_scale
            .ok_or_else(|| malformed(SET_SCALE, "the plugin has no set_scale"))?;
        // SAFETY: the plugin's own function, on the main thread, with a gui created.
        unsafe { call(self.view.plugin(), scale) }
            .then_some(())
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Refused,
                    "set the gui scale",
                    "the plugin did not apply it",
                )
            })
    }

    /// The gui's current size (`get_size`); `None` when no gui exists or the plugin could not say.
    #[must_use]
    pub fn size(&self) -> Option<GuiSize> {
        if !self.slot.is_created() {
            return None;
        }
        let call = self.view.ext().get_size?;
        let mut size = GuiSize::default();
        // SAFETY: the plugin's own function, on the main thread, with a gui created; both are writable.
        unsafe {
            call(
                self.view.plugin(),
                &raw mut size.width,
                &raw mut size.height,
            )
        }
        .then_some(size)
    }

    /// Whether the embedded window can be resized by dragging (`can_resize`, `[main-thread & !floating]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] on a floating gui or before [`create`](Self::create).
    pub fn can_resize(&self) -> Result<bool, Error> {
        self.require("check whether the gui resizes", Embedding::Embedded)?;
        // SAFETY: the plugin's own function, on the main thread, with an embedded gui created.
        Ok(self
            .view
            .ext()
            .can_resize
            .is_some_and(|call| unsafe { call(self.view.plugin()) }))
    }

    /// The plugin's hints on how to resize the embedded window (`get_resize_hints`,
    /// `[main-thread & !floating]`). The app reads them again after
    /// [`Changed::GUI_RESIZE_HINTS`](crate::host::Changed::GUI_RESIZE_HINTS).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] on a floating gui or before [`create`](Self::create);
    /// [`ErrorKind::Refused`] when the plugin gives no hints (it returns false, which gui.h treats as "none":
    /// a normal answer, not a fault); [`ErrorKind::Malformed`] when it has no `get_resize_hints`.
    pub fn resize_hints(&self) -> Result<ResizeHints, Error> {
        self.require("read the gui resize hints", Embedding::Embedded)?;
        let refused = || {
            Error::new(
                ErrorKind::Refused,
                "read the gui resize hints",
                "the plugin has none",
            )
        };
        let call = self.view.ext().get_resize_hints.ok_or_else(|| {
            malformed(
                "read the gui resize hints",
                "the plugin has no get_resize_hints",
            )
        })?;
        let mut hints = clap_gui_resize_hints {
            can_resize_horizontally: false,
            can_resize_vertically: false,
            preserve_aspect_ratio: false,
            aspect_ratio_width: 0,
            aspect_ratio_height: 0,
        };
        // SAFETY: the plugin's own function, on the main thread; `hints` is writable.
        let given = unsafe { call(self.view.plugin(), &raw mut hints) };
        given
            .then_some(ResizeHints {
                can_resize_horizontally: hints.can_resize_horizontally,
                can_resize_vertically: hints.can_resize_vertically,
                preserve_aspect_ratio: hints.preserve_aspect_ratio,
                aspect_ratio_width: hints.aspect_ratio_width,
                aspect_ratio_height: hints.aspect_ratio_height,
            })
            .ok_or_else(refused)
    }

    /// The closest usable size that fits in `size` (`adjust_size`, `[main-thread & !floating]`); it does not
    /// change the size.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] on a floating gui or before [`create`](Self::create);
    /// [`ErrorKind::Refused`] when the plugin could not adjust it (it returns false);
    /// [`ErrorKind::Malformed`] when it has no `adjust_size`.
    pub fn adjust_size(&self, size: GuiSize) -> Result<GuiSize, Error> {
        self.require("adjust the gui size", Embedding::Embedded)?;
        let refused = || {
            Error::new(
                ErrorKind::Refused,
                "adjust the gui size",
                "the plugin could not adjust it",
            )
        };
        let call = self
            .view
            .ext()
            .adjust_size
            .ok_or_else(|| malformed("adjust the gui size", "the plugin has no adjust_size"))?;
        let mut adjusted = size;
        // SAFETY: the plugin's own function, on the main thread; both are writable.
        let done = unsafe {
            call(
                self.view.plugin(),
                &raw mut adjusted.width,
                &raw mut adjusted.height,
            )
        };
        done.then_some(adjusted).ok_or_else(refused)
    }

    /// Sets the embedded window's size (`set_size`, `[main-thread & !floating]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] on a floating gui or before [`create`](Self::create);
    /// [`ErrorKind::Refused`] when the plugin could not resize; [`ErrorKind::Malformed`] when it has no
    /// `set_size`.
    pub fn set_size(&mut self, size: GuiSize) -> Result<(), Error> {
        const SET_SIZE: &str = "set the gui size";
        self.require(SET_SIZE, Embedding::Embedded)?;
        let call = self
            .view
            .ext()
            .set_size
            .ok_or_else(|| malformed(SET_SIZE, "the plugin has no set_size"))?;
        // SAFETY: the plugin's own function, on the main thread, with an embedded gui created.
        let done = unsafe { call(self.view.plugin(), size.width, size.height) };
        done.then_some(())
            .ok_or_else(|| refused(SET_SIZE, "the plugin could not resize its window"))
    }

    /// Embeds the plugin's window in `window` (`set_parent`, `[main-thread & !floating]`).
    ///
    /// The plugin keeps the window's handle until [`destroy`](Self::destroy) or the next `set_parent`, longer
    /// than any borrow of this call, so the binding keeps the window object, dropping it only after the call
    /// that ends the plugin's use of it returned. An app that has only a raw handle (a foreign toolkit's view)
    /// wraps it in a type of its own that implements [`HasWindowHandle`]; making that handle is the `unsafe`
    /// (`WindowHandle::borrow_raw`), so the claim sits with the code that can make it.
    ///
    /// A call the plugin refuses keeps the window the plugin has already; `window` is dropped.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] on a floating gui, before [`create`](Self::create), when the window gives
    /// no handle, when its handle is a Wayland one (gui.h: "embed is currently not supported") or of a
    /// kind no `clap_window` carries, or when its api is not the one the gui was created for;
    /// [`ErrorKind::Malformed`] when the plugin has no `set_parent`; [`ErrorKind::Refused`] when the plugin
    /// returns false.
    pub fn set_parent(&mut self, window: impl HasWindowHandle + 'static) -> Result<(), Error> {
        self.attach("set the gui parent", Embedding::Embedded, window)
    }

    /// Gives a webview gui its parent (`set_parent`, `[main-thread & !floating]`): a `clap_window` of api
    /// `"webview"` whose pointer is null, as webview.h requires ("The pointer in clap_window must be NULL,
    /// but sizing methods are useful").
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] on a floating gui, before [`create`](Self::create), or when the gui was
    /// not created with [`WindowApi::Webview`] or already given its parent; [`ErrorKind::Refused`] when the
    /// plugin returns false.
    #[cfg(feature = "unstable-drafts")]
    #[cfg_attr(docsrs, doc(cfg(feature = "unstable-drafts")))]
    pub fn set_parent_webview(&mut self) -> Result<(), Error> {
        const CALL: &str = "set the webview parent";
        self.require(CALL, Embedding::Embedded)?;
        if self.slot.api != Some(WindowApi::Webview) {
            return Err(invalid(CALL, "the gui was not created for a webview"));
        }
        if self.slot.webview_parented {
            return Err(invalid(CALL, "the webview already has its parent"));
        }
        let Some(call) = self.view.ext().set_parent else {
            return Err(malformed(CALL, "the plugin has no set_parent"));
        };
        let c_window = clap_window {
            api: clap_sys::ext::draft::webview::CLAP_WINDOW_API_WEBVIEW.as_ptr(),
            specific: clap_sys::ext::gui::clap_window_handle {
                ptr: std::ptr::null_mut(),
            },
        };
        // SAFETY: the plugin's own function, on the main thread; the api name is static and the pointer null.
        if unsafe { call(self.view.plugin(), &raw const c_window) } {
            self.slot.webview_parented = true;
            Ok(())
        } else {
            Err(refused(CALL, "the plugin refused the webview parent"))
        }
    }

    /// Keeps the plugin's floating window above `window` (`set_transient`, `[main-thread & floating]`); the
    /// window is kept as [`set_parent`](Self::set_parent) keeps its window.
    ///
    /// # Errors
    ///
    /// As [`set_parent`](Self::set_parent), with `set_transient` as the plugin's call, and
    /// [`ErrorKind::InvalidInput`] on an embedded gui.
    pub fn set_transient(&mut self, window: impl HasWindowHandle + 'static) -> Result<(), Error> {
        self.attach("set the gui transient window", Embedding::Floating, window)
    }

    fn attach(
        &mut self,
        call_text: &'static str,
        needed: Embedding,
        window: impl HasWindowHandle + 'static,
    ) -> Result<(), Error> {
        self.require(call_text, needed)?;
        let raw = window
            .window_handle()
            .map_err(|e| {
                Error::with_source(
                    ErrorKind::InvalidInput,
                    call_text,
                    "the window gives no handle",
                    e,
                )
            })?
            .as_raw();
        let (api, specific) = clap_window_of(call_text, raw)?;
        if let Some(created) = &self.slot.api
            && created.as_str().as_bytes() != api.to_bytes()
        {
            return Err(invalid(
                call_text,
                "the window's api is not the one the gui was created for",
            ));
        }
        let ext = self.view.ext();
        let call = if needed == Embedding::Embedded {
            ext.set_parent
        } else {
            ext.set_transient
        };
        let Some(call) = call else {
            return Err(malformed(call_text, "the plugin has no such call"));
        };
        let c_window = clap_window {
            api: api.as_ptr(),
            specific,
        };
        // SAFETY: the plugin's own function, on the main thread; `c_window` and its api name live until the
        // call returns, and the window it names is kept in the slot below, which outlives the plugin's use.
        let taken = unsafe { call(self.view.plugin(), &raw const c_window) };
        if !taken {
            return Err(refused(call_text, "the plugin refused the window"));
        }
        // The plugin now holds the new handle: the previous window drops here, after the call returned.
        self.slot.window = Some(Box::new(window));
        Ok(())
    }

    /// Suggests a title for a floating window (`suggest_title`, `[main-thread & floating]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] on an embedded gui, before [`create`](Self::create), or when the title
    /// holds a NUL. A plugin with no `suggest_title` is not called and the call succeeds.
    pub fn suggest_title(&mut self, title: &str) -> Result<(), Error> {
        const CALL: &str = "suggest the gui title";
        self.require(CALL, Embedding::Floating)?;
        let title = CString::new(title).map_err(|_| invalid(CALL, "the title holds a NUL byte"))?;
        if let Some(call) = self.view.ext().suggest_title {
            // SAFETY: the plugin's own function, on the main thread, with a NUL-terminated title.
            unsafe { call(self.view.plugin(), title.as_ptr()) };
        }
        Ok(())
    }

    /// Shows the window (`show`, `[main-thread]`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before [`create`](Self::create); [`ErrorKind::Refused`] when the plugin
    /// returns false; [`ErrorKind::Malformed`] when it has no `show`.
    pub fn show(&mut self) -> Result<(), Error> {
        self.visibility("show the gui", self.view.ext().show)
    }

    /// Hides the window (`hide`): its resources stay.
    ///
    /// # Errors
    ///
    /// As [`show`](Self::show).
    pub fn hide(&mut self) -> Result<(), Error> {
        self.visibility("hide the gui", self.view.ext().hide)
    }

    fn visibility(
        &self,
        name: &'static str,
        call: Option<unsafe extern "C" fn(*const clap_sys::plugin::clap_plugin) -> bool>,
    ) -> Result<(), Error> {
        self.created(name)?;
        let call = call.ok_or_else(|| malformed(name, "the plugin has no such function"))?;
        // SAFETY: the plugin's own function, on the main thread, with a gui created.
        let done = unsafe { call(self.view.plugin()) };
        done.then_some(())
            .ok_or_else(|| refused(name, "the plugin refused"))
    }
}

impl<C> fmt::Debug for PluginGui<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginGui")
            .field("view", &self.view)
            .finish_non_exhaustive()
    }
}
