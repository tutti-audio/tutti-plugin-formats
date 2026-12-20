//! `iplugview.h`, `iplugviewcontentscalesupport.h` and `ivstplugview.h`: a plugin's editor, embedded in a
//! window of the host's.
//!
//! The plugin draws its own view and the host gives it a parent window to draw into (`attached`). The plugin
//! side is [`PluginGui`]; the host side is the `IPlugFrame` the binding gives the view, whose one call,
//! `resizeView`, answers through the app's [`HostGui`], registered with
//! [`Host::offer_gui`](crate::host::Host::offer_gui).
//!
//! # Using it
//!
//! Every call is `[UI-thread]` (the headers annotate only `setContentScaleFactor`, and the binding reads the
//! rest the same way: `Plugin` is `!Send`, so a view call cannot leave the thread that built the plugin) and
//! exists on an [`Inactive`](crate::plugin::Inactive), a [`SetUp`](crate::plugin::SetUp) and an
//! [`Active`](crate::plugin::Active) plugin: an editor is independent of activation.
//!
//! 1. [`Plugin::gui`](crate::plugin::Plugin::gui) gives the view, `None` when the plugin has no controller.
//! 2. [`create`](PluginGui::create) asks the controller for its editor ([`ViewType::Editor`]); `Ok(false)` is
//!    a plugin with no editor. The frame is set at once, so the plugin may ask to resize from `attached`.
//! 3. [`is_platform_supported`](PluginGui::is_platform_supported) asks about [`PlatformType::NATIVE`], the
//!    kind of window this OS embeds. [`set_scale`](PluginGui::set_scale) comes before or after the next step.
//! 4. [`set_parent`](PluginGui::set_parent) attaches the view to a window of the app. The window is taken by
//!    value, as the CLAP binding takes it: the plugin holds its native handle until the view ends, so the
//!    binding keeps the window object alive that long and drops it after `removed`.
//! 5. [`size`](PluginGui::size), [`can_resize`](PluginGui::can_resize),
//!    [`adjust_size`](PluginGui::adjust_size) and [`set_size`](PluginGui::set_size) negotiate the size.
//!    [`focus`](PluginGui::focus), [`wheel`](PluginGui::wheel), [`key_down`](PluginGui::key_down) and
//!    [`key_up`](PluginGui::key_up) pass the user's input on, and [`param_at`](PluginGui::param_at) asks
//!    which parameter is under a point.
//! 6. On Linux, offer [`HostExtensions::RUN_LOOP`](crate::host::HostExtensions::RUN_LOOP) and drive
//!    [`Plugin::run_loop`](crate::plugin::Plugin::run_loop): without it a plugin's editor timers and
//!    descriptors (every VSTGUI and JUCE editor) do nothing (see [`Linux`](#linux)).
//! 7. [`destroy`](PluginGui::destroy) ends the view; dropping the [`Plugin`](crate::plugin::Plugin) does it
//!    too, before the controller is released ("life time … never exceed the life time of this controller",
//!    `ivsteditcontroller.h:534-538`).
//!
//! # Linux
//!
//! "On Linux the host has to provide" `IRunLoop` (`iplugview.h:260-266`): the frame answers it, and so does the
//! host context a plugin gets at `initialize`. Both need
//! [`HostExtensions::RUN_LOOP`](crate::host::HostExtensions::RUN_LOOP) to be offered; without it every
//! registration answers `kNotImplemented` and the editor's timers never run. The app drives the registrations
//! with [`ext::run_loop`](crate::ext::run_loop). The run loop of the *factory's* context
//! (`IPlugFactory3::setHostContext`, `iplugview.h:270-272`) is **missing work**, like Wayland: it is not
//! served, so a plugin that wants timers before it has an instance finds none.
//!
//! # The window
//!
//! The window handle model is the CLAP binding's. [`set_parent`](PluginGui::set_parent) is a safe function
//! over `impl HasWindowHandle + 'static`: making a handle from a raw pointer is the `unsafe`
//! (`WindowHandle::borrow_raw`), and it belongs to the app's window type, the code that knows the window is
//! alive. The handle becomes the platform type and parent pointer the OS embeds:
//!
//! | OS | handle | platform type | parent |
//! |---|---|---|---|
//! | Windows | `Win32` | `"HWND"` | the `HWND` |
//! | macOS | `AppKit` | `"NSView"` | the `NSView*` |
//! | other | `Xlib` or `Xcb` | `"X11EmbedWindowID"` | the window id, as a pointer |
//!
//! A handle of another kind is [`ErrorKind::InvalidInput`]; a Wayland surface is
//! [`ErrorKind::Unsupported`] (see below).
//!
//! # Sizes
//!
//! `getSize` before `onSize` answers the old size, and a plugin that wants a new one calls
//! `IPlugFrame::resizeView`, whose answer the app gives with [`HostGui::resize_view`]: the binding compares
//! the size with `getSize` (the same size answers `kResultTrue` without asking the app), calls the trait, and
//! calls `onSize` itself when the view is still not at the size, in the same call stack, as the header orders it
//! (`iplugview.h:113-120`). As in the SDK's host (`editorhost.cpp:408-415`) only the app's own resize is
//! guarded: a `resizeView` from inside `onSize` or `attached` is answered like any other, and one that
//! arrives while [`HostGui::resize_view`] runs cannot re-enter it and answers `kResultFalse`, counted in
//! [`Counts::busy_calls`](crate::plugin::Counts::busy_calls). A `resizeView` that names
//! no view, another view or no rect answers `kInvalidArgument`. A `resizeView` from another thread is refused
//! (`kResultFalse`), counted in [`Counts::wrong_thread_calls`](crate::plugin::Counts::wrong_thread_calls), and its size
//! recorded in [`Notices::gui`](crate::host::Notices::gui).
//!
//! # Errors
//!
//! Every error of this module is [`Operation::ViewCreate`], `ViewAttach`, `ViewSize`, `ViewSetSize`,
//! `ViewAdjustSize`, `ViewKey` or `ViewFindParameter`, by the call.
//!
//! - [`ErrorKind::InvalidInput`] is a call the binding refuses without calling the plugin: a view that does not
//!   exist or exists already, a size, focus, wheel or key call before the view is attached, a window whose
//!   handle is of the wrong kind for this OS, a rect of the app's with a negative side, a key a `char16` cannot
//!   hold.
//! - [`ErrorKind::Unsupported`] is a Wayland window, a platform type the plugin does not support, or a plugin
//!   answering `kNotImplemented` or `kNoInterface`.
//! - [`ErrorKind::Refused`] is the plugin declining (`kResultFalse`, `kInvalidArgument`, `kInternalError`);
//!   `kNotInitialized` is [`ErrorKind::WrongState`] and `kOutOfMemory` is [`ErrorKind::OutOfMemory`].
//! - [`ErrorKind::Malformed`] is the plugin breaking the spec: a `tresult` outside the set, a rect of
//!   negative size, a parameter id above `0x7FFFFFFF`.
//!
//! The answer's raw `tresult` is [`Error::tresult`].
//!
//! # What the host must do
//!
//! - Register a [`HostGui`] with [`Host::offer_gui`](crate::host::Host::offer_gui) before the plugin is made, to
//!   answer `resizeView`. A plugin made with a host that registered none has its `resizeView` answered
//!   `kResultFalse`.
//! - Apply what the plugin asked for off the main thread: read [`Notices::gui`](crate::host::Notices::gui)
//!   after [`take_notices`](crate::plugin::Plugin::take_notices) and resize the window on the app's own thread.
//! - On Linux, offer [`HostExtensions::RUN_LOOP`](crate::host::HostExtensions::RUN_LOOP) and drive the run loop.
//!
//! # Wayland
//!
//! `kPlatformTypeWaylandSurfaceID` (`iplugview.h:86`) and `IWaylandHost`/`IWaylandFrame` (3.8.0,
//! `iwaylandframe.h`) are **missing work**, not "not applicable". Until a piece implements both, a Wayland
//! window is refused ([`ErrorKind::Unsupported`]), the host context answers `kResultFalse` to
//! `createInstance` of `IWaylandHost`, the frame does not answer `IWaylandFrame`, and X11 embedding covers
//! Linux editors. `"HIView"` (the legacy Carbon view) and `"UIView"` (iOS) are never produced.
//!
//! # Examples
//!
//! Open an editor in a window of the app, size it, and close it:
//!
//! ```no_run
//! use tutti_vst3::ext::gui::{PlatformType, ViewRect, ViewType};
//! use tutti_vst3::plugin::{Inactive, Plugin};
//! use tutti_vst3::raw_window_handle::HasWindowHandle;
//!
//! fn open(
//!     plugin: &mut Plugin<Inactive>,
//!     window: impl HasWindowHandle + 'static,
//! ) -> Result<(), tutti_vst3::Error> {
//!     let Some(mut gui) = plugin.gui() else { return Ok(()) };
//!     if !gui.create(ViewType::Editor)? || !gui.is_platform_supported(PlatformType::NATIVE) {
//!         return Ok(());
//!     }
//!     gui.set_parent(window)?;
//!     let _size = gui.size()?;
//!     if gui.can_resize() {
//!         let wanted = gui.adjust_size(ViewRect::new(0, 0, 800, 600))?;
//!         gui.set_size(wanted)?;
//!     }
//!     gui.destroy();
//!     Ok(())
//! }
//! ```
//!
//! [`ErrorKind::InvalidInput`]: crate::ErrorKind::InvalidInput
//! [`ErrorKind::Unsupported`]: crate::ErrorKind::Unsupported
//! [`ErrorKind::Refused`]: crate::ErrorKind::Refused
//! [`ErrorKind::Malformed`]: crate::ErrorKind::Malformed
//! [`ErrorKind::WrongState`]: crate::ErrorKind::WrongState
//! [`ErrorKind::OutOfMemory`]: crate::ErrorKind::OutOfMemory
//! [`Operation::ViewCreate`]: crate::Operation::ViewCreate

use std::ffi::{CStr, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use keyboard_types::KeyboardEvent;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tutti_rt_main_thread::MainThreadMarker;
use tutti_units::ParamId;
use tutti_vst3_sys::Steinberg::Vst::{
    IEditController, IEditControllerTrait, IParameterFinder, IParameterFinderTrait,
};
use tutti_vst3_sys::Steinberg::{
    IPlugFrame, IPlugView, IPlugViewContentScaleSupport, IPlugViewContentScaleSupportTrait,
    IPlugViewTrait, ViewRect as RawRect, kPlatformTypeHWND, kPlatformTypeNSView,
    kPlatformTypeX11EmbedWindowID,
};
use tutti_vst3_sys::{ComPtr, PinnedWrapper};

use crate::callbacks::MainState;
use crate::error::{Error, ErrorKind, Operation};
use crate::frame::{Core, Frame};
use crate::host::GuiHost;
use crate::id::param_id;
use crate::keys;
use crate::main_cell::MainCell;
use crate::parking::{retire, standing};
use crate::plugin::{InstanceId, Main, Parts};
use crate::shared::Shared;
use crate::tresult::{Reading, read, refusal};

/// A rectangle in the view's own coordinates (`ViewRect`, `iplugview.h:104-113`): pixels, physical on
/// Windows and Linux and logical on macOS (`iplugview.h:98-100`).
///
/// The fields are public and the type is not `non_exhaustive`: it mirrors a 16-byte C struct that cannot grow.
/// It holds no invariant: a rect the binding takes from the app or the plugin
/// is checked where it crosses ([`is_valid`](Self::is_valid)).
///
/// # Examples
///
/// ```
/// use tutti_vst3::ext::gui::ViewRect;
///
/// let rect = ViewRect::new(10, 20, 410, 320);
/// assert_eq!((rect.width(), rect.height()), (400, 300));
/// assert_eq!(ViewRect::from_size(400, 300), Some(ViewRect::new(0, 0, 400, 300)));
/// assert!(!ViewRect::new(5, 0, 1, 1).is_valid());
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ViewRect {
    /// The left edge.
    pub left: i32,
    /// The top edge.
    pub top: i32,
    /// The right edge.
    pub right: i32,
    /// The bottom edge.
    pub bottom: i32,
}

impl ViewRect {
    /// A rect of the given edges.
    #[must_use]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// A rect at the origin of `width` by `height`; `None` when a side does not fit an `int32`.
    #[must_use]
    pub fn from_size(width: u32, height: u32) -> Option<Self> {
        Some(Self::new(
            0,
            0,
            i32::try_from(width).ok()?,
            i32::try_from(height).ok()?,
        ))
    }

    /// The width, `right - left`; negative when `right` is below `left`.
    #[must_use]
    pub fn width(&self) -> i64 {
        i64::from(self.right) - i64::from(self.left)
    }

    /// The height, `bottom - top`; negative when `bottom` is below `top`.
    #[must_use]
    pub fn height(&self) -> i64 {
        i64::from(self.bottom) - i64::from(self.top)
    }

    /// Whether the rect has no negative size.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.right >= self.left && self.bottom >= self.top
    }

    fn raw(self) -> RawRect {
        RawRect {
            left: self.left,
            top: self.top,
            right: self.right,
            bottom: self.bottom,
        }
    }

    fn from_raw(raw: &RawRect) -> Self {
        Self::new(raw.left, raw.top, raw.right, raw.bottom)
    }
}

/// The kind of window an editor is attached to (`kPlatformType*`, `iplugview.h:62-79`).
///
/// Only the kinds the binding can attach are here: `"WaylandSurfaceID"` is missing work, `"HIView"` and
/// `"UIView"` are never produced (see the [module docs](self)).
///
/// # Examples
///
/// ```
/// use tutti_vst3::ext::gui::PlatformType;
///
/// assert_eq!(PlatformType::Hwnd.as_str(), "HWND");
/// assert_eq!(PlatformType::NsView.to_string(), "NSView");
/// assert!(["HWND", "NSView", "X11EmbedWindowID"].contains(&PlatformType::NATIVE.as_str()));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum PlatformType {
    /// `"HWND"`: the parent is a Windows `HWND`.
    Hwnd,
    /// `"NSView"`: the parent is a macOS `NSView*`.
    NsView,
    /// `"X11EmbedWindowID"`: the parent is an X11 window id, as a pointer.
    X11EmbedWindowId,
}

impl PlatformType {
    /// The kind this OS embeds: `HWND` on Windows, `NSView` on macOS, `X11EmbedWindowID` elsewhere.
    pub const NATIVE: PlatformType = if cfg!(windows) {
        PlatformType::Hwnd
    } else if cfg!(target_os = "macos") {
        PlatformType::NsView
    } else {
        PlatformType::X11EmbedWindowId
    };

    /// The header's string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hwnd => "HWND",
            Self::NsView => "NSView",
            Self::X11EmbedWindowId => "X11EmbedWindowID",
        }
    }

    fn c_str(self) -> &'static CStr {
        let raw = match self {
            Self::Hwnd => kPlatformTypeHWND,
            Self::NsView => kPlatformTypeNSView,
            Self::X11EmbedWindowId => kPlatformTypeX11EmbedWindowID,
        };
        // SAFETY: the generated constants are NUL-terminated static strings.
        unsafe { CStr::from_ptr(raw) }
    }
}

impl fmt::Display for PlatformType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The view a controller can make (`ViewType`, `ivsteditcontroller.h`).
///
/// # Examples
///
/// ```
/// use tutti_vst3::ext::gui::ViewType;
///
/// assert_eq!(ViewType::Editor.as_str(), "editor");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ViewType {
    /// `kEditor`, `"editor"`.
    Editor,
}

impl ViewType {
    /// The header's string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Editor => "editor",
        }
    }

    fn c_str(self) -> &'static CStr {
        match self {
            Self::Editor => c"editor",
        }
    }
}

/// What a plugin asked of its editor off the main thread, since the last
/// [`take_notices`](crate::plugin::Plugin::take_notices).
///
/// A level: the last request wins. A `resizeView` made on the main thread reaches the [`HostGui`] and is not
/// recorded here.
///
/// # Examples
///
/// ```
/// use tutti_vst3::ext::gui::GuiNotices;
///
/// assert_eq!(GuiNotices::default().resize, None);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct GuiNotices {
    /// `resizeView` off the main thread: the last size asked for, as a rect at the origin. The call answered
    /// `kResultFalse` (the host did not resize) and was counted in
    /// [`Counts::wrong_thread_calls`](crate::plugin::Counts::wrong_thread_calls); the app may apply the size on its own thread with
    /// [`set_size`](PluginGui::set_size). A request with a negative side is not recorded.
    pub resize: Option<ViewRect>,
}

impl GuiNotices {
    /// The notices of the carrier's wide word (see `Shared::store_gui_resize`).
    pub(crate) fn from_wide(wide: u64) -> Self {
        let resize = (wide >> 63 == 1)
            .then(|| {
                ViewRect::from_size(
                    ((wide >> 31) & 0x7FFF_FFFF) as u32,
                    (wide & 0x7FFF_FFFF) as u32,
                )
            })
            .flatten();
        Self { resize }
    }
}

/// The app's answer to a plugin's request to resize its view, called on the instance's main thread inside
/// the plugin's call.
///
/// Register it with [`Host::offer_gui`](crate::host::Host::offer_gui) before the plugin is made. Every call
/// carries the [`InstanceId`] of the plugin that made it. A call made on another thread does not reach the
/// trait (see [`GuiNotices`]), and a call made while the trait is running answers `kResultFalse` without
/// calling it. The trait must not call the plugin that is calling it.
///
/// # Examples
///
/// Grow the app's editor window to what the plugin asks for, and refuse a size the window cannot have:
///
/// ```no_run
/// use tutti_vst3::ext::gui::{HostGui, ViewRect};
/// use tutti_vst3::host::Host;
/// use tutti_vst3::plugin::InstanceId;
///
/// struct EditorWindow {
///     width: i64,
///     height: i64,
/// }
///
/// impl HostGui for EditorWindow {
///     fn resize_view(&mut self, _plugin: InstanceId, size: ViewRect) -> bool {
///         if size.width() > 4096 || size.height() > 4096 {
///             return false; // the plugin is answered `kResultFalse` and keeps its size
///         }
///         // Resize the app's window here; the binding then calls `onSize` if the view is not at the size.
///         self.width = size.width();
///         self.height = size.height();
///         true
///     }
/// }
///
/// # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
/// let host = Host::new(main, "my host")?.offer_gui(EditorWindow { width: 0, height: 0 });
/// # let _ = host;
/// # Ok(()) }
/// ```
pub trait HostGui {
    /// The plugin asks the host to resize the view's window to `size` (`IPlugFrame::resizeView`). True when
    /// the host resized its window: the binding then calls `onSize` if the view is not at the size yet. False
    /// when the host refuses; the plugin is answered `kResultFalse` and keeps its size.
    fn resize_view(&mut self, plugin: InstanceId, size: ViewRect) -> bool;
}

/// What the instance gives a view.
pub(crate) struct GuiEnv {
    pub(crate) gui: Option<GuiHost>,
    /// The run loop's tables, when the app offered [`HostExtensions::RUN_LOOP`](crate::host::HostExtensions).
    #[cfg(target_os = "linux")]
    pub(crate) run: Option<std::rc::Rc<std::cell::RefCell<crate::ext::run_loop::Tables>>>,
}

/// The view an instance has: the plugin's `IPlugView`, its frame and the window it was attached to.
struct ViewState {
    view: ComPtr<IPlugView>,
    frame: PinnedWrapper<Frame>,
    /// Which view this is: the run loop's registrations name it.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    serial: u64,
    attached: bool,
    /// The window the plugin was attached to: the plugin holds its handle, so it outlives `removed`.
    window: Option<Box<dyn HasWindowHandle>>,
}

/// The one view of an instance, and what it needs from the app.
pub(crate) struct GuiSlot {
    env: GuiEnv,
    view: Option<ViewState>,
    serials: u64,
}

impl GuiSlot {
    pub(crate) fn new(env: GuiEnv) -> Self {
        Self {
            env,
            view: None,
            serials: 0,
        }
    }

    /// Ends the view, if there is one: `setFrame(nullptr)`, `removed`, the frame made inert and retired, the
    /// view released, the window dropped. Main thread.
    pub(crate) fn end(
        &mut self,
        shared: &Arc<Shared>,
        handler: &MainCell<MainState>,
        main: MainThreadMarker,
    ) {
        let Some(state) = self.view.take() else {
            return;
        };
        // The handler's reading of "the view" goes first: a context menu asked for now names no view.
        let _ = handler.with(shared, |s| s.view = 0);
        // SAFETY: `[UI-thread]`; the plugin's own view, alive until it is released below. The frame goes
        // first, then `removed` (`editorhost.cpp:328-329`).
        unsafe { state.view.setFrame(std::ptr::null_mut()) };
        if state.attached {
            // SAFETY: as above.
            unsafe { state.view.removed() };
        }
        #[cfg(target_os = "linux")]
        if let Some(tables) = &self.env.run {
            // The view's registrations end here, and their handlers are released on this thread.
            crate::ext::run_loop::end_owner(
                shared,
                tables,
                crate::ext::run_loop::Owner::View(state.serial),
            );
        }
        state.frame.end(main);
        let ViewState {
            view,
            frame,
            window,
            ..
        } = state;
        drop(view);
        drop(window);
        // Never freed: a plugin thread may be inside `resizeView`. Released again, parked for the next view;
        // still held (`setFrame(nullptr)` did not release it), parked for good.
        let fate = standing(&frame);
        retire(Some(shared.lot()), frame, fate);
    }
}

/// The editor of a plugin (`IPlugView`), taken with [`Plugin::gui`](crate::plugin::Plugin::gui). The
/// [module docs](self) are the guide.
///
/// It is `!Send` and `!Sync`: it borrows the plugin, which stays on the thread that made it.
pub struct PluginGui<'a, C> {
    parts: Parts<'a>,
    controller: &'a ComPtr<IEditController>,
    slot: &'a mut GuiSlot,
    _context: PhantomData<C>,
}

impl<C> fmt::Debug for PluginGui<'_, C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginGui")
            .field("has_view", &self.slot.view.is_some())
            .finish_non_exhaustive()
    }
}

fn invalid(operation: Operation, reason: &'static str) -> Error {
    Error::new(operation, ErrorKind::InvalidInput, reason)
}

/// A plugin's rect, checked.
fn checked(operation: Operation, raw: &RawRect, reason: &'static str) -> Result<ViewRect, Error> {
    let rect = ViewRect::from_raw(raw);
    if rect.is_valid() {
        Ok(rect)
    } else {
        Err(Error::malformed(operation, reason))
    }
}

/// The platform type and the parent pointer of a window handle.
fn parent_of(
    operation: Operation,
    raw: RawWindowHandle,
) -> Result<(PlatformType, *mut c_void), Error> {
    let (platform, parent) = match raw {
        RawWindowHandle::Win32(handle) => (PlatformType::Hwnd, handle.hwnd.get() as *mut c_void),
        RawWindowHandle::AppKit(handle) => (PlatformType::NsView, handle.ns_view.as_ptr()),
        RawWindowHandle::Xlib(handle) => {
            if handle.window == 0 {
                return Err(invalid(operation, "an Xlib window id of 0 is no window"));
            }
            (
                PlatformType::X11EmbedWindowId,
                handle.window as usize as *mut c_void,
            )
        }
        RawWindowHandle::Xcb(handle) => (
            PlatformType::X11EmbedWindowId,
            handle.window.get() as usize as *mut c_void,
        ),
        RawWindowHandle::Wayland(_) => {
            return Err(Error::new(
                operation,
                ErrorKind::Unsupported,
                "kPlatformTypeWaylandSurfaceID needs IWaylandHost and IWaylandFrame, which are missing work",
            ));
        }
        _ => {
            return Err(invalid(
                operation,
                "the window's handle is of a kind no VST 3 platform type carries",
            ));
        }
    };
    if platform != PlatformType::NATIVE {
        return Err(invalid(
            operation,
            "the window is not of the kind this OS embeds",
        ));
    }
    Ok((platform, parent))
}

impl<'a, C: Main> PluginGui<'a, C> {
    pub(crate) fn new(
        parts: Parts<'a>,
        controller: &'a ComPtr<IEditController>,
        slot: &'a mut GuiSlot,
    ) -> Self {
        Self {
            parts,
            controller,
            slot,
            _context: PhantomData,
        }
    }

    fn view(&self, operation: Operation) -> Result<&ComPtr<IPlugView>, Error> {
        self.slot
            .view
            .as_ref()
            .map(|v| &v.view)
            .ok_or_else(|| invalid(operation, "no view was created"))
    }

    /// The view, once it is attached: the SDK's host sends size, focus, wheel and key calls only to an
    /// attached view, and a view may use the window it has not been given.
    fn attached_view(&self, operation: Operation) -> Result<&ComPtr<IPlugView>, Error> {
        match &self.slot.view {
            Some(state) if state.attached => Ok(&state.view),
            Some(_) => Err(invalid(operation, "the view is not attached")),
            None => Err(invalid(operation, "no view was created")),
        }
    }

    /// Whether a view exists: [`create`](Self::create) made one and [`destroy`](Self::destroy) has not
    /// ended it.
    #[must_use]
    pub fn has_view(&self) -> bool {
        self.slot.view.is_some()
    }

    /// Whether the view has its parent window ([`set_parent`](Self::set_parent) succeeded).
    #[must_use]
    pub fn is_attached(&self) -> bool {
        self.slot.view.as_ref().is_some_and(|v| v.attached)
    }

    /// Asks the controller for its view (`createView`) and gives it its frame (`setFrame`). `Ok(false)` is a
    /// plugin with no view of this type (`createView` answered null).
    ///
    /// The view "life time … never exceeds the life time of this controller": the binding ends it before
    /// the plugin is dropped.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] when a view exists already; the plugin's refusal of `setFrame`
    /// ([`ErrorKind::Refused`], [`ErrorKind::Malformed`] for a `tresult` outside the set), in which case the
    /// view is released.
    pub fn create(&mut self, view_type: ViewType) -> Result<bool, Error> {
        let op = Operation::ViewCreate;
        if self.slot.view.is_some() {
            return Err(invalid(op, "a view exists already"));
        }
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; the name is NUL-terminated and lives for the call.
        let raw = unsafe { self.controller.createView(view_type.c_str().as_ptr()) };
        // SAFETY: the controller gives a reference the caller releases; null is "no view".
        let Some(view) = (unsafe { ComPtr::from_raw(raw) }) else {
            return Ok(false);
        };
        let shared = self.parts.shared;
        let main = self.parts.main;
        let core = Core {
            view: view.as_ptr() as usize,
            gui: self.slot.env.gui.clone(),
        };
        self.slot.serials += 1;
        let serial = self.slot.serials;
        #[cfg(target_os = "linux")]
        let run = self
            .slot
            .env
            .run
            .as_ref()
            .map(|tables| crate::ext::run_loop::Registrar {
                tables: tables.clone(),
                owner: crate::ext::run_loop::Owner::View(serial),
            });
        let frame = match shared.lot().take::<PinnedWrapper<Frame>>() {
            Some(frame) => {
                match frame.rearm(
                    main,
                    core,
                    #[cfg(target_os = "linux")]
                    run,
                ) {
                    Ok(()) => frame,
                    Err(_) => {
                        let fate = standing(&frame);
                        retire(Some(shared.lot()), frame, fate);
                        return Err(Error::malformed(op, "a parked frame was busy"));
                    }
                }
            }
            None => Frame::new(
                shared,
                shared.main,
                core,
                #[cfg(target_os = "linux")]
                run,
            ),
        };
        let face = frame
            .as_com_ref::<IPlugFrame>()
            .map(|f| f.as_ptr())
            .ok_or_else(|| Error::malformed(op, "the frame has no IPlugFrame"))?;
        // SAFETY: `[UI-thread]`; the frame outlives the call and is made inert before it is retired.
        let r = unsafe { view.setFrame(face) };
        if read(r) != Reading::Ok {
            frame.end(main);
            let fate = standing(&frame);
            retire(Some(shared.lot()), frame, fate);
            return Err(refusal(op, r, "the plugin refused the view's frame"));
        }
        let address = view.as_ptr() as usize;
        let _ = self.parts.edits.with(shared, |s| s.view = address);
        self.slot.view = Some(ViewState {
            view,
            frame,
            serial,
            attached: false,
            window: None,
        });
        Ok(true)
    }

    /// Ends the view: `setFrame(nullptr)`, `removed`, and the window the plugin was given is dropped. Nothing
    /// happens when there is no view. The next [`create`](Self::create) makes another.
    pub fn destroy(&mut self) {
        self.slot
            .end(self.parts.shared, self.parts.edits, self.parts.main);
    }

    /// Whether the view can be attached to a window of `platform` (`isPlatformTypeSupported`); false when
    /// there is no view.
    #[must_use]
    pub fn is_platform_supported(&self, platform: PlatformType) -> bool {
        let Ok(view) = self.view(Operation::ViewAttach) else {
            return false;
        };
        // SAFETY: `[UI-thread]`; the string is NUL-terminated and static.
        let r = unsafe { view.isPlatformTypeSupported(platform.c_str().as_ptr()) };
        read(r) == Reading::Ok
    }

    /// Attaches the view to `window` (`attached`): the platform type and the parent come from the window's
    /// handle (see the [module docs](self)). `attached` may call `resizeView`; it is answered inside this
    /// call.
    ///
    /// The plugin keeps the handle until the view ends, longer than this borrow, so the binding keeps the
    /// window object and drops it after `removed`. A window the plugin refuses is dropped at once.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before [`create`](Self::create), when the view is attached already, when
    /// the window gives no handle or its handle is not of the kind this OS embeds;
    /// [`ErrorKind::Unsupported`] for a Wayland window, and when the plugin does not support the platform
    /// type of the window (`isPlatformTypeSupported` is asked first, as the SDK's host does,
    /// `editorhost.cpp:353-358`); the plugin's refusal of `attached`, of the kind its `tresult` names
    /// ([`ErrorKind::Refused`], [`ErrorKind::Malformed`] for a `tresult` outside the set, and so on).
    pub fn set_parent(&mut self, window: impl HasWindowHandle + 'static) -> Result<(), Error> {
        let op = Operation::ViewAttach;
        let view = self.view(op)?.clone();
        if self.is_attached() {
            return Err(invalid(op, "the view is attached already"));
        }
        // The window is boxed first: the handle is read from where the window will stay.
        let window: Box<dyn HasWindowHandle> = Box::new(window);
        let raw = window
            .window_handle()
            .map_err(|e| {
                Error::with_source(op, ErrorKind::InvalidInput, "the window gives no handle", e)
            })?
            .as_raw();
        let (platform, parent) = parent_of(op, raw)?;
        // SAFETY: `[UI-thread]`; the string is NUL-terminated and static.
        if read(unsafe { view.isPlatformTypeSupported(platform.c_str().as_ptr()) }) != Reading::Ok {
            return Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the plugin does not support the window's platform type",
            ));
        }
        // SAFETY: `[UI-thread]`; the parent is the window's own native handle, kept alive below, and the type
        // string is NUL-terminated and static.
        let r = unsafe { view.attached(parent, platform.c_str().as_ptr()) };
        if read(r) != Reading::Ok {
            return Err(refusal(op, r, "the plugin refused the parent window"));
        }
        if let Some(state) = &mut self.slot.view {
            state.attached = true;
            state.window = Some(window);
        }
        Ok(())
    }

    /// The view's size (`getSize`). Before `onSize` it is the old size (`iplugview.h:115-116`).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before [`create`](Self::create); the plugin's refusal
    /// ([`ErrorKind::Refused`]); [`ErrorKind::Malformed`] for a rect of negative size or a `tresult` outside
    /// the set.
    pub fn size(&self) -> Result<ViewRect, Error> {
        let op = Operation::ViewSize;
        let view = self.view(op)?;
        // SAFETY: an all-zero `ViewRect` is valid plain data.
        let mut rect: RawRect = unsafe { std::mem::zeroed() };
        // SAFETY: `[UI-thread]`; `rect` is the plugin's out-parameter.
        let r = unsafe { view.getSize(&mut rect) };
        if read(r) != Reading::Ok {
            return Err(refusal(op, r, "the plugin did not give its size"));
        }
        checked(op, &rect, "the plugin's size has a negative side")
    }

    /// Tells the view its new size (`onSize`): the app has resized the window.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before [`create`](Self::create), before the view is attached, or for a rect
    /// of negative size; the plugin's refusal ([`ErrorKind::Refused`], [`ErrorKind::Malformed`] for a `tresult`
    /// outside the set).
    pub fn set_size(&mut self, size: ViewRect) -> Result<(), Error> {
        let op = Operation::ViewSetSize;
        let view = self.attached_view(op)?;
        if !size.is_valid() {
            return Err(invalid(op, "the rect has a negative side"));
        }
        let mut rect = size.raw();
        // SAFETY: `[UI-thread]`; `rect` is the in-parameter. The plugin may call `resizeView` back: the
        // frame reaches it through its own pointer, never through a reference this call holds.
        let r = unsafe { view.onSize(&mut rect) };
        if read(r) != Reading::Ok {
            return Err(refusal(op, r, "the plugin refused the size"));
        }
        Ok(())
    }

    /// Whether the user may resize the window (`canResize`); false when there is no view.
    #[must_use]
    pub fn can_resize(&self) -> bool {
        let Ok(view) = self.view(Operation::ViewSize) else {
            return false;
        };
        // SAFETY: `[UI-thread]`, a plain query.
        read(unsafe { view.canResize() }) == Reading::Ok
    }

    /// The rect the plugin would have for `size` (`checkSizeConstraint`), asked while the user resizes the
    /// window. The view's size is not changed. A plugin that answers `kResultFalse` or `kNotImplemented` has
    /// no constraint: `size` comes back unchanged.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before [`create`](Self::create) or for a rect of negative size;
    /// [`ErrorKind::Refused`] for `kInvalidArgument` or `kInternalError`; [`ErrorKind::Malformed`] for a rect
    /// of negative size or a `tresult` outside the set.
    pub fn adjust_size(&self, size: ViewRect) -> Result<ViewRect, Error> {
        let op = Operation::ViewAdjustSize;
        let view = self.view(op)?;
        if !size.is_valid() {
            return Err(invalid(op, "the rect has a negative side"));
        }
        let mut rect = size.raw();
        // SAFETY: `[UI-thread]`; `rect` is the in/out-parameter.
        let r = unsafe { view.checkSizeConstraint(&mut rect) };
        match read(r) {
            Reading::Ok => checked(
                op,
                &rect,
                "the plugin's constrained size has a negative side",
            ),
            Reading::False | Reading::NotImplemented => Ok(size),
            _ => Err(refusal(op, r, "the plugin refused to constrain the size")),
        }
    }

    /// Tells the view it has the keyboard focus, or has lost it (`onFocus`). Nothing is sent to a view that is
    /// not attached.
    pub fn focus(&mut self, state: bool) {
        if let Ok(view) = self.attached_view(Operation::ViewSize) {
            // SAFETY: `[UI-thread]`.
            unsafe { view.onFocus(u8::from(state)) };
        }
    }

    /// Sends the mouse wheel (`onWheel`): true when the plugin handled it. A distance that is not finite is
    /// not sent and answers false, as does a view that is not attached.
    pub fn wheel(&mut self, distance: f32) -> bool {
        let Ok(view) = self.attached_view(Operation::ViewSize) else {
            return false;
        };
        if !distance.is_finite() {
            return false;
        }
        // SAFETY: `[UI-thread]`.
        read(unsafe { view.onWheel(distance) }) == Reading::Ok
    }

    fn key(&mut self, event: &KeyboardEvent, down: bool) -> Result<bool, Error> {
        let op = Operation::ViewKey;
        let view = self.attached_view(op)?;
        let raw = keys::raw(event)?;
        // SAFETY: `[UI-thread]`; the three numbers are plain values.
        let r = unsafe {
            if down {
                view.onKeyDown(raw.key, raw.code, raw.modifiers)
            } else {
                view.onKeyUp(raw.key, raw.code, raw.modifiers)
            }
        };
        match read(r) {
            Reading::Ok => Ok(true),
            Reading::False | Reading::NotImplemented => Ok(false),
            _ => Err(refusal(op, r, "the plugin refused the key")),
        }
    }

    /// Sends a key press (`onKeyDown`): true when the plugin handled it (`kResultTrue`). The event's own state
    /// is not read: this call is the press. A character key is one UTF-16 unit and a code of the SDK's
    /// `VirtualKeyCodes`, a named key has no unit; the modifier bits follow the OS (`kCommandKey` is the
    /// control key on Windows and Linux and the command key on macOS).
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidInput`] before [`create`](Self::create), before the view is attached, or for a
    /// character outside the Basic Multilingual Plane or several characters (a `char16` is one unit), all
    /// with [`Operation::ViewKey`]; for an answer other than `kResultOk`, `kResultFalse` and `kNotImplemented`
    /// (which are `Ok(true)` and `Ok(false)`), the kind the plugin's `tresult` names
    /// ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`, [`ErrorKind::Malformed`] for a
    /// `tresult` outside the set).
    pub fn key_down(&mut self, event: &KeyboardEvent) -> Result<bool, Error> {
        self.key(event, true)
    }

    /// Sends a key release (`onKeyUp`). As [`key_down`](Self::key_down).
    ///
    /// # Errors
    ///
    /// As [`key_down`](Self::key_down).
    pub fn key_up(&mut self, event: &KeyboardEvent) -> Result<bool, Error> {
        self.key(event, false)
    }

    /// Tells the view the display's scale (`IPlugViewContentScaleSupport::setContentScaleFactor`), `2.0`
    /// being 200%, "directly before or after the plug-in view is attached and when the scale factor changes"
    /// (`iplugviewcontentscalesupport.h:39-41`). True when the plugin handled it; false when it does not (no
    /// such interface, or `kResultFalse`), when no view exists, or when `scale` is not a positive finite
    /// number (the plugin is not called). The plugin then scales and may call `resizeView`.
    #[must_use]
    pub fn set_scale(&mut self, scale: f32) -> bool {
        let Ok(view) = self.view(Operation::ViewSize) else {
            return false;
        };
        if !(scale.is_finite() && scale > 0.0) {
            return false;
        }
        let Some(support) = view.cast::<IPlugViewContentScaleSupport>() else {
            return false;
        };
        // SAFETY: `[UI-thread]`.
        read(unsafe { support.setContentScaleFactor(scale) }) == Reading::Ok
    }

    /// The parameter under a point of the view (`IParameterFinder::findParameter`), in the view's
    /// coordinates.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] when no parameter is under the point, [`ErrorKind::Unsupported`] when the plugin has
    /// no finder; [`ErrorKind::InvalidInput`] before [`create`](Self::create); [`ErrorKind::Malformed`] for an id above
    /// `0x7FFFFFFF` or a `tresult` outside the set.
    pub fn param_at(&self, x: i32, y: i32) -> Result<ParamId, Error> {
        let op = Operation::ViewFindParameter;
        let view = self.view(op)?;
        let Some(finder) = view.cast::<IParameterFinder>() else {
            return Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the plugin has no parameter finder",
            ));
        };
        let mut id = u32::MAX;
        // SAFETY: `[UI-thread & (Initialized | Connected) & plugView]`; `id` is the out-parameter.
        let r = unsafe { finder.findParameter(x, y, &mut id) };
        match read(r) {
            Reading::Ok => param_id(id).ok_or_else(|| {
                Error::malformed(op, "the plugin found a parameter id above 0x7FFFFFFF")
            }),
            Reading::Other => Err(Error::malformed(
                op,
                "findParameter answered a value no header defines",
            )
            .with_tresult(r)),
            _ => Err(Error::new(
                op,
                ErrorKind::NotFound,
                "no parameter is under the point",
            )),
        }
    }
}
