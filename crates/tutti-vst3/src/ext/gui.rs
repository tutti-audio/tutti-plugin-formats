use std::ffi::{CStr, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use keyboard_types::KeyboardEvent;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tutti_param::ParamId;
use tutti_rt_main_thread::MainThreadMarker;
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
use crate::error::{Call, Error, ErrorKind};
use crate::frame::{Core, Frame};
use crate::host::GuiHost;
use crate::host_run_loop::Registrations;
use crate::host_state::HostState;
use crate::id::param_id;
use crate::keys;
use crate::main_cell::MainCell;
use crate::parking::{retire, standing};
use crate::plugin::{InstanceId, Main, Parts};
use crate::tresult::{Reading, only_ok, read, refusal};

/// The position and size of a plugin's editor (`ViewRect`, `iplugview.h:104-113`).
///
/// The numbers are in the view's own coordinates: physical pixels on Windows and Linux, logical
/// points on macOS (`iplugview.h:98-100`).
///
/// The fields are public, as it mirrors a 16-byte C struct that cannot grow. It keeps no rule of
/// its own: a rect the binding takes from the app or the plugin is checked where it crosses
/// ([`is_valid`](Self::is_valid)).
///
/// # Examples
///
/// ```
/// use tutti_vst3::ViewRect;
///
/// let rect = ViewRect::new(10, 20, 410, 320);
/// assert_eq!((rect.width(), rect.height()), (400, 300));
/// assert_eq!(ViewRect::from_size(400, 300), Some(ViewRect::new(0, 0, 400, 300)));
/// // The right edge is left of the left one.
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
    /// Creates a rect from its edges.
    ///
    /// See [`ViewRect`] for an example.
    #[must_use]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    /// Creates a rect at the origin, `width` by `height`.
    ///
    /// Returns `None` when a side does not fit an `int32`.
    ///
    /// See [`ViewRect`] for an example.
    #[must_use]
    pub fn from_size(width: u32, height: u32) -> Option<Self> {
        Some(Self::new(
            0,
            0,
            i32::try_from(width).ok()?,
            i32::try_from(height).ok()?,
        ))
    }

    /// Returns the width, `right - left`, which is negative when `right` is below `left`.
    #[must_use]
    pub fn width(&self) -> i64 {
        i64::from(self.right) - i64::from(self.left)
    }

    /// Returns the height, `bottom - top`, which is negative when `bottom` is below `top`.
    #[must_use]
    pub fn height(&self) -> i64 {
        i64::from(self.bottom) - i64::from(self.top)
    }

    /// Returns whether neither side is negative.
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

    pub(crate) fn from_raw(raw: &RawRect) -> Self {
        Self::new(raw.left, raw.top, raw.right, raw.bottom)
    }
}

/// The kind of window a plugin's editor goes into (`kPlatformType*`, `iplugview.h:62-79`).
///
/// An app rarely names one: [`PluginGui::set_parent`] takes it from the window's handle.
/// `"WaylandSurfaceID"` is missing work, and `"HIView"` and `"UIView"` are never produced.
///
/// # Examples
///
/// ```
/// use tutti_vst3::PlatformType;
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

    /// Returns the header's string.
    ///
    /// See [`PlatformType`] for an example.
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

/// What the app does when a plugin asks for its editor window to be bigger or smaller.
///
/// Register it with [`Host::with_gui`](crate::Host::with_gui) before the plugin is made. A plugin
/// made with a host that has none is answered `kResultFalse`.
///
/// # Examples
///
/// Grow the app's editor window to what the plugin asks for, and refuse a size the window cannot
/// have:
///
/// ```no_run
/// use tutti_vst3::{Host, HostGui, InstanceId, ViewRect};
///
/// struct EditorWindow {
///     width: i64,
///     height: i64,
/// }
///
/// impl HostGui for EditorWindow {
///     fn resize_view(&mut self, _plugin: InstanceId, size: ViewRect) -> bool {
///         if size.width() > 4096 || size.height() > 4096 {
///             return false; // the plugin keeps its size
///         }
///         // Resize the app's window here.
///         self.width = size.width();
///         self.height = size.height();
///         true
///     }
/// }
///
/// # fn demo(main: tutti_vst3::tutti_rt_main_thread::MainThreadMarker) -> Result<(), tutti_vst3::Error> {
/// let host = Host::new(main, "my host")?.with_gui(EditorWindow { width: 0, height: 0 });
/// # let _ = host;
/// # Ok(()) }
/// ```
///
/// # When it is called
///
/// It runs on the instance's main thread, inside the plugin's call, and every call carries the
/// [`InstanceId`] of the plugin that made it. It must not call the plugin that is calling it.
///
/// A request made on another thread does not reach the trait. A request made while the trait is
/// running is answered `kResultFalse` without calling it.
///
/// # How a resize goes
///
/// The plugin calls `IPlugFrame::resizeView`. The binding compares the size with `getSize`: the
/// same size answers `kResultTrue` without asking you. Otherwise it calls the trait, and then calls
/// `onSize` itself if the view is still not at the size, in the same call stack, as the header
/// orders it (`iplugview.h:113-120`).
///
/// As in the SDK's host (`editorhost.cpp:408-415`), only your own resize is guarded. A `resizeView`
/// from inside `onSize` or `attached` is answered like any other. One that arrives while
/// [`resize_view`](Self::resize_view) runs answers `kResultFalse` and is counted in
/// [`Counts::busy_calls`](crate::Counts::busy_calls).
///
/// A `resizeView` that names no view, another view or no rect answers `kInvalidArgument`.
///
/// One from another thread is refused (`kResultFalse`) and counted in
/// [`Counts::wrong_thread_calls`](crate::Counts::wrong_thread_calls). The size it asked for is kept
/// as [`Notices::view_resize`](crate::Notices::view_resize), the latest one: apply it with
/// [`PluginGui::set_size`] on the main thread. [`PluginGui::size`] is not the request: until
/// `onSize` it still answers the old size.
pub trait HostGui {
    /// Resizes the plugin's window to `size`, and returns whether it did
    /// (`IPlugFrame::resizeView`).
    ///
    /// On `true`, the binding then calls `onSize` if the view is not at the size yet. On `false`,
    /// the plugin is answered `kResultFalse` and keeps its size.
    ///
    /// See [`HostGui`] for an example.
    fn resize_view(&mut self, plugin: InstanceId, size: ViewRect) -> bool;
}

/// What the instance gives a view.
pub(crate) struct GuiEnv {
    pub(crate) gui: Option<GuiHost>,
    /// The run loop's registrations, where a view's own are made.
    pub(crate) run: Registrations,
}

/// The view an instance has: the plugin's `IPlugView`, its frame and the window it was attached to.
struct ViewState {
    view: ComPtr<IPlugView>,
    frame: PinnedWrapper<Frame>,
    /// Which view this is: the run loop's registrations name it.
    serial: u64,
    attached: bool,
    /// The window the plugin was attached to: the plugin holds its handle, so it outlives
    /// `removed`.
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

    /// Ends the view, if there is one: `setFrame(nullptr)`, `removed`, the waiting menu dismissed,
    /// the frame made inert and retired, the view released, the window dropped. Main thread.
    pub(crate) fn end(
        &mut self,
        host_state: &Arc<HostState>,
        handler: &MainCell<MainState>,
        main: MainThreadMarker,
    ) {
        let Some(state) = self.view.take() else {
            return;
        };
        // The handler's reading of "the view" goes first: a context menu asked for now names no view.
        let _ = handler.with(host_state, |s| s.view = 0);
        // SAFETY: `[UI-thread]`; the plugin's own view, alive until it is released below. The frame goes
        // first, then `removed` (`editorhost.cpp:328-329`).
        unsafe { state.view.setFrame(std::ptr::null_mut()) };
        if state.attached {
            // SAFETY: as above.
            unsafe { state.view.removed() };
        }
        // A target is called only while the view exists, so the waiting menu ends here, one the plugin popped up
        // in `removed` too.
        crate::menu::dismiss(handler, host_state, main);
        // The view's registrations end here, and their handlers are released on this thread.
        self.env.run.end_view(host_state, state.serial);
        state.frame.end(main);
        // After the frame is inert: a call the view makes from now on records nothing.
        host_state.notices.forget_view_resize();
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
        retire(Some(&host_state.lot), frame, fate);
    }
}

/// The plugin's own window, with its knobs and meters: its *editor*.
///
/// The plugin draws it inside a window of your app. Ask for it with
/// [`Plugin::gui`](crate::Plugin::gui), which returns `None` for a plugin with no edit controller.
/// An editor does not depend on activation: it can be open whether the plugin processes audio or
/// not.
///
/// # Examples
///
/// Open the editor, put it in a window, size it and close it:
///
/// ```no_run
/// use tutti_vst3::{Inactive, PlatformType, Plugin, ViewRect};
/// use tutti_vst3::raw_window_handle::HasWindowHandle;
///
/// fn open(
///     plugin: &mut Plugin<Inactive>,
///     window: impl HasWindowHandle + 'static,
/// ) -> Result<(), tutti_vst3::Error> {
///     let Some(mut gui) = plugin.gui() else { return Ok(()) };
///     gui.create_editor()?;
///     if !gui.is_platform_supported(PlatformType::NATIVE) {
///         return Ok(());
///     }
///     gui.set_parent(window)?;
///     let _size = gui.size()?; // make your window this big
///     if gui.can_resize() {
///         let wanted = gui.adjust_size(ViewRect::new(0, 0, 800, 600))?;
///         gui.set_size(wanted)?;
///     }
///     gui.destroy();
///     Ok(())
/// }
/// ```
///
/// Without a window, the editor still exists and can be asked about:
///
/// ```
/// use tutti_vst3::PlatformType;
/// use tutti_vst3::tutti_param::ParamId;
/// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
/// # use tutti_vst3::{Host, Module};
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let path = tutti_vst3_test_plugin::library_path();
/// # // The test plugin offers its optional interfaces only when a test asks for them.
/// # // SAFETY: the library is the test plugin of this workspace.
/// # let library = unsafe { libloading::Library::new(&path)? };
/// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
/// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_view_exts")? };
/// # set(tutti_vst3_test_plugin::view_ext::VIEW | tutti_vst3_test_plugin::view_ext::SCALE | tutti_vst3_test_plugin::view_ext::FINDER | tutti_vst3_test_plugin::view_ext::RESIZABLE | tutti_vst3_test_plugin::view_ext::CONSTRAINT);
/// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
/// # let module = Module::open(main, path)?;
/// # let factory = module.factory(main);
/// # let class = factory.class_infos()?.next().ok_or("no class")??;
/// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
/// // `plugin` came from `Factory::create_plugin`.
/// let mut gui = plugin.gui().ok_or("no edit controller")?;
/// gui.create_editor()?;
/// assert!(gui.has_view() && !gui.is_attached());
/// assert!(gui.is_platform_supported(PlatformType::NATIVE));
/// assert_eq!(gui.param_at(10, 10)?, ParamId::new(7)); // what is under the pointer?
/// gui.destroy();
/// # Ok(())
/// # }
/// ```
///
/// # Using it
///
/// 1. [`create_editor`](Self::create_editor) asks the controller for its editor. The plugin may ask
///    to resize from then on, through your [`HostGui`].
/// 2. [`set_scale`](Self::set_scale) tells it the display's scale, before or after the next step.
/// 3. [`set_parent`](Self::set_parent) puts it into a window of your app.
/// 4. [`size`](Self::size), [`adjust_size`](Self::adjust_size) and [`set_size`](Self::set_size)
///    agree on a size. [`focus`](Self::focus), [`wheel`](Self::wheel) and
///    [`key_down`](Self::key_down) pass the user's input on.
/// 5. [`destroy`](Self::destroy) ends it. Dropping the plugin does too, before the controller is
///    released ("life time … never exceed the life time of this controller",
///    `ivsteditcontroller.h:534-538`).
///
/// # Platform-specific behavior
///
/// On Linux, a plugin's editor needs the host to run its timers. Offer
/// [`HostExtensions::RUN_LOOP`](crate::HostExtensions::RUN_LOOP) and drive
/// [`Plugin::run_loop`](crate::Plugin). Without it, the editors of most frameworks (VSTGUI, JUCE)
/// stay still.
///
/// "On Linux the host has to provide" `IRunLoop` (`iplugview.h:260-266`): the frame answers it, and
/// so does the host context a plugin gets at `initialize`. Both need the flag; without it every
/// registration answers `kNotImplemented`.
///
/// The run loop of the factory's context (`IPlugFactory3::setHostContext`, `iplugview.h:270-272`)
/// is missing work, so a plugin that wants timers before it has an instance finds none.
///
/// # Wayland
///
/// `kPlatformTypeWaylandSurfaceID` (`iplugview.h:86`) and `IWaylandHost`/`IWaylandFrame` (3.8.0,
/// `iwaylandframe.h`) are **missing work**, not "not applicable". Until a piece implements both:
///
/// - a Wayland window is refused ([`ErrorKind::Unsupported`]);
/// - the host context answers `kResultFalse` to `createInstance` of `IWaylandHost`;
/// - the frame does not answer `IWaylandFrame`.
///
/// X11 embedding covers Linux editors. `"HIView"` (the legacy Carbon view) and `"UIView"` (iOS) are
/// never produced.
///
/// # Errors
///
/// Every error names its call at the start of its reason, such as "send the view a key: ...".
///
/// - [`ErrorKind::InvalidInput`]: the binding refused your call without calling the plugin (no
///   view, a view not yet in a window, a bad rect, a key a `char16` cannot hold).
/// - [`ErrorKind::Unsupported`]: a Wayland window, a kind of window the plugin does not take, or a
///   plugin that answers `kNotImplemented` or `kNoInterface`.
/// - [`ErrorKind::Refused`]: the plugin declined (`kResultFalse`, `kInvalidArgument`,
///   `kInternalError`). `kNotInitialized` is [`ErrorKind::WrongState`] and `kOutOfMemory` is
///   [`ErrorKind::OutOfMemory`].
/// - [`ErrorKind::Malformed`]: a `tresult` outside the header's set, a rect of negative size or a
///   parameter id above `0x7FFFFFFF`.
///
/// The plugin's raw answer is [`Error::tresult`](crate::Error::tresult).
///
/// # Specification
///
/// `IPlugView` (`iplugview.h`, `iplugviewcontentscalesupport.h`, `ivstplugview.h`). Every call is
/// `[UI-thread]`; the headers annotate only `setContentScaleFactor`, and the binding reads the rest
/// the same way. The view is `!Send` and `!Sync`: it borrows the plugin, which stays on the thread
/// that made it. Every state of the plugin offers it.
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

fn invalid(operation: Call, reason: &'static str) -> Error {
    Error::new(operation, ErrorKind::InvalidInput, reason)
}

/// A plugin's rect, checked.
fn checked(operation: Call, raw: &RawRect, reason: &'static str) -> Result<ViewRect, Error> {
    let rect = ViewRect::from_raw(raw);
    if rect.is_valid() {
        Ok(rect)
    } else {
        Err(Error::malformed(operation, reason))
    }
}

/// The platform type a window of this handle is, whether or not this OS embeds it
/// ([`PlatformType::NATIVE`] is the one it does).
///
/// ```
/// use tutti_vst3::PlatformType;
/// use tutti_vst3::raw_window_handle::{RawWindowHandle, XcbWindowHandle, XlibWindowHandle};
///
/// let window = XcbWindowHandle::new(std::num::NonZeroU32::new(7).unwrap());
/// assert_eq!(PlatformType::try_from(RawWindowHandle::Xcb(window))?, PlatformType::X11EmbedWindowId);
/// // An Xlib window of 0 is no window.
/// assert!(PlatformType::try_from(RawWindowHandle::Xlib(XlibWindowHandle::new(0))).is_err());
/// # Ok::<(), tutti_vst3::Error>(())
/// ```
impl TryFrom<RawWindowHandle> for PlatformType {
    type Error = Error;

    /// Returns the kind of window a handle is, whether or not this OS embeds it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Unsupported`] for a Wayland handle; [`ErrorKind::InvalidInput`] for an Xlib
    /// window of 0, or a handle of a kind no platform type has.
    ///
    /// See [`PlatformType`] for an example.
    fn try_from(raw: RawWindowHandle) -> Result<Self, Error> {
        platform_of(Call::ViewAttach, raw).map(|(platform, _)| platform)
    }
}

/// The platform type of a window handle and the parent pointer it carries.
fn platform_of(
    operation: Call,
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
    Ok((platform, parent))
}

/// The platform type and the parent pointer of a window handle this OS embeds.
fn parent_of(operation: Call, raw: RawWindowHandle) -> Result<(PlatformType, *mut c_void), Error> {
    let (platform, parent) = platform_of(operation, raw)?;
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

    fn view(&self, operation: Call) -> Result<&ComPtr<IPlugView>, Error> {
        self.slot
            .view
            .as_ref()
            .map(|v| &v.view)
            .ok_or_else(|| invalid(operation, "no view was created"))
    }

    /// The view, once it is attached: the SDK's host sends size, focus, wheel and key calls only to
    /// an attached view, and a view may use the window it has not been given.
    fn attached_view(&self, operation: Call) -> Result<&ComPtr<IPlugView>, Error> {
        match &self.slot.view {
            Some(state) if state.attached => Ok(&state.view),
            Some(_) => Err(invalid(operation, "the view is not attached")),
            None => Err(invalid(operation, "no view was created")),
        }
    }

    /// Returns whether a view exists: [`create_editor`](Self::create_editor) made one and
    /// [`destroy`](Self::destroy) has not ended it.
    #[must_use]
    pub fn has_view(&self) -> bool {
        self.slot.view.is_some()
    }

    /// Returns whether the view is in a window: [`set_parent`](Self::set_parent) succeeded.
    #[must_use]
    pub fn is_attached(&self) -> bool {
        self.slot.view.as_ref().is_some_and(|v| v.attached)
    }

    /// Creates the plugin's editor (`createView("editor")`) and gives it its frame (`setFrame`).
    ///
    /// "editor" is the one view type the header defines. The view's "life time … never exceeds the
    /// life time of this controller": the binding ends it before the plugin is dropped.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: a view exists already.
    /// - [`ErrorKind::Unsupported`]: the plugin has no editor (`createView` answered null).
    /// - The plugin's refusal of `setFrame` ([`ErrorKind::Refused`], or [`ErrorKind::Malformed`]
    ///   for a `tresult` outside the set). The view is then released.
    ///
    /// # Examples
    ///
    /// A plugin with no editor of its own:
    ///
    /// ```
    /// use tutti_vst3::ErrorKind;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut gui = plugin.gui().ok_or("no edit controller")?;
    /// // The test plugin has no editor unless a test asks for one.
    /// let answer = gui.create_editor();
    /// assert_eq!(answer.unwrap_err().kind(), ErrorKind::Unsupported);
    /// # Ok(())
    /// # }
    /// ```
    pub fn create_editor(&mut self) -> Result<(), Error> {
        let op = Call::ViewCreate;
        if self.slot.view.is_some() {
            return Err(invalid(op, "a view exists already"));
        }
        self.parts.host_state.mark_used();
        // SAFETY: `[UI-thread & (Initialized | Connected)]`; the name is NUL-terminated and lives for the call.
        let raw = unsafe { self.controller.createView(c"editor".as_ptr()) };
        // SAFETY: the controller gives a reference the caller releases; null is "no view".
        let Some(view) = (unsafe { ComPtr::from_raw(raw) }) else {
            return Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the plugin has no editor view",
            ));
        };
        let host_state = self.parts.host_state;
        let main = self.parts.main;
        let core = Core {
            view: view.as_ptr() as usize,
            gui: self.slot.env.gui.clone(),
        };
        self.slot.serials += 1;
        let serial = self.slot.serials;
        let run = self.slot.env.run.view_registrar(serial);
        let frame = match host_state.lot.take::<PinnedWrapper<Frame>>() {
            Some(frame) => match frame.rearm(main, core, run) {
                Ok(()) => frame,
                Err(_) => {
                    let fate = standing(&frame);
                    retire(Some(&host_state.lot), frame, fate);
                    return Err(Error::malformed(op, "a parked frame was busy"));
                }
            },
            None => Frame::new(host_state, host_state.threads.main, core, run),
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
            retire(Some(&host_state.lot), frame, fate);
            return Err(refusal(op, r, "the plugin refused the view's frame"));
        }
        let address = view.as_ptr() as usize;
        let _ = self.parts.edits.with(host_state, |s| s.view = address);
        self.slot.view = Some(ViewState {
            view,
            frame,
            serial,
            attached: false,
            window: None,
        });
        Ok(())
    }

    /// Closes the editor: `setFrame(nullptr)`, `removed`, and the window the plugin was given is
    /// dropped.
    ///
    /// A context menu that waits for a choice ([`Popup::Later`](crate::Popup::Later)) is dismissed.
    /// Nothing happens when there is no view. The next [`create_editor`](Self::create_editor) makes
    /// another.
    pub fn destroy(&mut self) {
        self.slot
            .end(self.parts.host_state, self.parts.edits, self.parts.main);
    }

    /// Returns whether the editor can go into a window of `platform` (`isPlatformTypeSupported`).
    ///
    /// It returns `false` when there is no view.
    ///
    /// See [`PluginGui`] for an example.
    #[must_use]
    pub fn is_platform_supported(&self, platform: PlatformType) -> bool {
        let Ok(view) = self.view(Call::ViewAttach) else {
            return false;
        };
        // SAFETY: `[UI-thread]`; the string is NUL-terminated and static.
        let r = unsafe { view.isPlatformTypeSupported(platform.c_str().as_ptr()) };
        read(r) == Reading::Ok
    }

    /// Puts the editor into `window` (`attached`).
    ///
    /// The kind of window and the parent come from the window's handle. `attached` may ask to
    /// resize; your [`HostGui`] is called inside this call.
    ///
    /// The plugin keeps the handle until the view ends, longer than this borrow, so the binding
    /// keeps the window object and drops it after `removed`. A window the plugin refuses is dropped
    /// at once. Making a handle from a raw pointer is `unsafe`, and belongs to your window type,
    /// which knows the window is alive.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: no editor ([`create_editor`](Self::create_editor)), a view
    ///   already in a window, a window that gives no handle, or a handle of a kind this OS does not
    ///   embed.
    /// - [`ErrorKind::Unsupported`]: a Wayland window, or a kind the plugin does not take
    ///   (`isPlatformTypeSupported` is asked first, as the SDK's host does,
    ///   `editorhost.cpp:353-358`).
    /// - The plugin's refusal of `attached`, of the kind its `tresult` names
    ///   ([`ErrorKind::Refused`], [`ErrorKind::Malformed`] for a `tresult` outside the set, and so
    ///   on).
    ///
    /// # Platform-specific behavior
    ///
    /// | OS | handle | platform type | parent |
    /// |---|---|---|---|
    /// | Windows | `Win32` | `"HWND"` | the `HWND` |
    /// | macOS | `AppKit` | `"NSView"` | the `NSView*` |
    /// | other | `Xlib` or `Xcb` | `"X11EmbedWindowID"` | the window id, as a pointer |
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::raw_window_handle::HasWindowHandle;
    /// use tutti_vst3::{Inactive, Plugin};
    ///
    /// fn show(
    ///     plugin: &mut Plugin<Inactive>,
    ///     window: impl HasWindowHandle + 'static,
    /// ) -> Result<(), tutti_vst3::Error> {
    ///     let Some(mut gui) = plugin.gui() else { return Ok(()) };
    ///     gui.create_editor()?;
    ///     gui.set_parent(window)
    /// }
    /// ```
    pub fn set_parent(&mut self, window: impl HasWindowHandle + 'static) -> Result<(), Error> {
        let op = Call::ViewAttach;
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

    /// Returns the editor's size (`getSize`), to size your window by.
    ///
    /// Before `onSize` it is the old size (`iplugview.h:115-116`), so it is not what the plugin
    /// asked to become.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: no editor.
    /// - [`ErrorKind::Refused`]: the plugin refused.
    /// - [`ErrorKind::Malformed`]: a rect of negative size, or a `tresult` outside the set.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_view_exts")? };
    /// # set(tutti_vst3_test_plugin::view_ext::VIEW | tutti_vst3_test_plugin::view_ext::SCALE | tutti_vst3_test_plugin::view_ext::FINDER | tutti_vst3_test_plugin::view_ext::RESIZABLE | tutti_vst3_test_plugin::view_ext::CONSTRAINT);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut gui = plugin.gui().ok_or("no edit controller")?;
    /// gui.create_editor()?;
    /// let size = gui.size()?;
    /// assert!(size.is_valid());
    /// # Ok(())
    /// # }
    /// ```
    pub fn size(&self) -> Result<ViewRect, Error> {
        let op = Call::ViewSize;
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

    /// Tells the editor its new size (`onSize`), after your app resized the window.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: no editor, a view not in a window, or a rect of negative
    ///   size.
    /// - [`ErrorKind::Refused`]: the plugin refused; [`ErrorKind::Malformed`] for a `tresult`
    ///   outside the set.
    ///
    /// See [`PluginGui`] for an example.
    pub fn set_size(&mut self, size: ViewRect) -> Result<(), Error> {
        let op = Call::ViewSetSize;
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

    /// Returns whether the user may resize the editor (`canResize`), `false` when there is no view.
    #[must_use]
    pub fn can_resize(&self) -> bool {
        let Ok(view) = self.view(Call::ViewSize) else {
            return false;
        };
        // SAFETY: `[UI-thread]`, a plain query.
        read(unsafe { view.canResize() }) == Reading::Ok
    }

    /// Returns the size the plugin would take for a wanted `size` (`checkSizeConstraint`).
    ///
    /// Ask it while the user drags the window's edge; the editor's size does not change. A plugin
    /// that answers `kResultFalse` or `kNotImplemented` has no limits, and `size` comes back
    /// unchanged.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: no editor, or a rect of negative size.
    /// - [`ErrorKind::Refused`]: `kInvalidArgument` or `kInternalError`.
    /// - [`ErrorKind::Malformed`]: the plugin's rect has a negative side, or a `tresult` outside
    ///   the set.
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ViewRect;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_view_exts")? };
    /// # set(tutti_vst3_test_plugin::view_ext::VIEW | tutti_vst3_test_plugin::view_ext::SCALE | tutti_vst3_test_plugin::view_ext::FINDER | tutti_vst3_test_plugin::view_ext::RESIZABLE | tutti_vst3_test_plugin::view_ext::CONSTRAINT);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut gui = plugin.gui().ok_or("no edit controller")?;
    /// gui.create_editor()?;
    /// // This editor is at least 200 by 100.
    /// let tiny = ViewRect::new(0, 0, 10, 10);
    /// assert_eq!(gui.adjust_size(tiny)?, ViewRect::new(0, 0, 200, 100));
    /// # Ok(())
    /// # }
    /// ```
    pub fn adjust_size(&self, size: ViewRect) -> Result<ViewRect, Error> {
        let op = Call::ViewAdjustSize;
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

    /// Tells the editor it has the keyboard focus, or has lost it (`onFocus`).
    ///
    /// Nothing is sent to a view that is not in a window.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn f(mut gui: tutti_vst3::PluginGui<'_, tutti_vst3::Inactive>) {
    /// gui.focus(true); // the user clicked into the editor's window
    /// # }
    /// ```
    pub fn focus(&mut self, state: bool) {
        if let Ok(view) = self.attached_view(Call::ViewSize) {
            // SAFETY: `[UI-thread]`.
            unsafe { view.onFocus(u8::from(state)) };
        }
    }

    /// Sends a turn of the mouse wheel (`onWheel`), and returns whether the plugin used it.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: the view is not in a window, or `distance` is not finite (the
    ///   plugin is not called).
    /// - The kind the plugin's `tresult` names, for any answer but `kResultOk`, `kResultFalse` and
    ///   `kNotImplemented`.
    ///
    /// Every error is "send the view the mouse wheel".
    ///
    /// # Examples
    ///
    /// ```no_run
    /// # fn f(mut gui: tutti_vst3::PluginGui<'_, tutti_vst3::Inactive>) -> Result<(), tutti_vst3::Error> {
    /// if !gui.wheel(1.0)? {
    ///     // The plugin did not use it: scroll your own window instead.
    /// }
    /// # Ok(()) }
    /// ```
    pub fn wheel(&mut self, distance: f32) -> Result<bool, Error> {
        let op = Call::ViewWheel;
        let view = self.attached_view(op)?;
        if !distance.is_finite() {
            return Err(invalid(op, "the wheel distance is not finite"));
        }
        // SAFETY: `[UI-thread]`.
        let r = unsafe { view.onWheel(distance) };
        match read(r) {
            Reading::Ok => Ok(true),
            Reading::False | Reading::NotImplemented => Ok(false),
            _ => Err(refusal(op, r, "the plugin refused the wheel")),
        }
    }

    fn key(&mut self, event: &KeyboardEvent, down: bool) -> Result<bool, Error> {
        let op = Call::ViewKey;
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

    /// Sends a key press to the editor (`onKeyDown`), and returns whether the plugin used it.
    ///
    /// The event's own up or down state is not read: this call is the press. A character key is one
    /// UTF-16 unit and a code of the SDK's `VirtualKeyCodes`; a named key has no unit.
    ///
    /// # Errors
    ///
    /// With "send the view a key":
    ///
    /// - [`ErrorKind::InvalidInput`]: no editor, a view not in a window, or a character outside the
    ///   Basic Multilingual Plane, or several characters (a `char16` is one unit).
    /// - The kind the plugin's `tresult` names, for any answer but `kResultOk`, `kResultFalse` and
    ///   `kNotImplemented` ([`ErrorKind::Refused`] for `kInvalidArgument` and `kInternalError`,
    ///   [`ErrorKind::Malformed`] for a `tresult` outside the set).
    ///
    /// # Platform-specific behavior
    ///
    /// The modifier bits follow the OS: `kCommandKey` is the control key on Windows and Linux, and
    /// the command key on macOS.
    ///
    /// # Examples
    ///
    /// ```no_run
    /// use tutti_vst3::keyboard_types::{Key, KeyboardEvent};
    ///
    /// # fn f(mut gui: tutti_vst3::PluginGui<'_, tutti_vst3::Inactive>) -> Result<(), tutti_vst3::Error> {
    /// let a = KeyboardEvent { key: Key::Character("a".into()), ..Default::default() };
    /// if !gui.key_down(&a)? {
    ///     // Not used by the plugin: treat it as your app's shortcut.
    /// }
    /// gui.key_up(&a)?;
    /// # Ok(()) }
    /// ```
    pub fn key_down(&mut self, event: &KeyboardEvent) -> Result<bool, Error> {
        self.key(event, true)
    }

    /// Sends a key release to the editor (`onKeyUp`).
    ///
    /// # Errors
    ///
    /// As [`key_down`](Self::key_down).
    ///
    /// See [`key_down`](Self::key_down) for an example.
    pub fn key_up(&mut self, event: &KeyboardEvent) -> Result<bool, Error> {
        self.key(event, false)
    }

    /// Tells the editor the display's scale, `2.0` being 200% (`setContentScaleFactor`).
    ///
    /// Call it "directly before or after the plug-in view is attached and when the scale factor
    /// changes" (`iplugviewcontentscalesupport.h:39-41`). The plugin then scales and may ask to
    /// resize.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::InvalidInput`]: no view, or `scale` is not a positive finite number (the
    ///   plugin is not called).
    /// - [`ErrorKind::Unsupported`]: the plugin has no `IPlugViewContentScaleSupport`.
    /// - The kind the plugin's `tresult` names, for any answer but `kResultOk`
    ///   ([`ErrorKind::Refused`] for `kResultFalse`).
    ///
    /// Every error is "set the view's scale".
    ///
    /// # Examples
    ///
    /// ```
    /// use tutti_vst3::ErrorKind;
    /// # use tutti_vst3::tutti_rt_main_thread::MainThreadMarker;
    /// # use tutti_vst3::{Host, Module};
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let path = tutti_vst3_test_plugin::library_path();
    /// # // The test plugin offers its optional interfaces only when a test asks for them.
    /// # // SAFETY: the library is the test plugin of this workspace.
    /// # let library = unsafe { libloading::Library::new(&path)? };
    /// # // SAFETY: the symbol is an `extern "C" fn(u32)`.
    /// # let set = unsafe { library.get::<extern "C" fn(u32)>(b"tutti_test_set_view_exts")? };
    /// # set(tutti_vst3_test_plugin::view_ext::VIEW | tutti_vst3_test_plugin::view_ext::SCALE | tutti_vst3_test_plugin::view_ext::FINDER | tutti_vst3_test_plugin::view_ext::RESIZABLE | tutti_vst3_test_plugin::view_ext::CONSTRAINT);
    /// # let main = MainThreadMarker::new().ok_or("not on the main thread")?;
    /// # let module = Module::open(main, path)?;
    /// # let factory = module.factory(main);
    /// # let class = factory.class_infos()?.next().ok_or("no class")??;
    /// # let mut plugin = factory.create_plugin(&Host::new(main, "my host")?, &class.id)?;
    /// let mut gui = plugin.gui().ok_or("no edit controller")?;
    /// gui.create_editor()?;
    /// gui.set_scale(2.0)?; // a high-density display
    /// let answer = gui.set_scale(0.0);
    /// assert_eq!(answer.unwrap_err().kind(), ErrorKind::InvalidInput);
    /// # Ok(())
    /// # }
    /// ```
    pub fn set_scale(&mut self, scale: f32) -> Result<(), Error> {
        let op = Call::ViewScale;
        let view = self.view(op)?;
        if !(scale.is_finite() && scale > 0.0) {
            return Err(invalid(op, "the scale is not a positive finite number"));
        }
        let Some(support) = view.cast::<IPlugViewContentScaleSupport>() else {
            return Err(Error::new(
                op,
                ErrorKind::Unsupported,
                "the view has no IPlugViewContentScaleSupport",
            ));
        };
        // SAFETY: `[UI-thread]`.
        let r = unsafe { support.setContentScaleFactor(scale) };
        only_ok(op, r, "the plugin refused the scale")
    }

    /// Returns the parameter under a point of the editor (`IParameterFinder::findParameter`).
    ///
    /// The point is in the view's coordinates. Use it to show a menu for the knob the user clicked.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::Refused`]: there is no parameter at the point (`kResultFalse`).
    /// - [`ErrorKind::Unsupported`]: the plugin has no finder.
    /// - [`ErrorKind::InvalidInput`]: no editor.
    /// - [`ErrorKind::Malformed`]: an id above `0x7FFFFFFF`, or a `tresult` outside the set.
    ///
    /// See [`PluginGui`] for an example.
    pub fn param_at(&self, x: i32, y: i32) -> Result<ParamId, Error> {
        let op = Call::ViewFindParameter;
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
            _ => Err(refusal(
                op,
                r,
                "the plugin found no parameter under the point",
            )),
        }
    }
}
