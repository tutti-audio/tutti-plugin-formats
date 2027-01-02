use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::ptr::{self, NonNull};
use std::sync::Arc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send, sel};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView, NSViewFrameDidChangeNotification};
use objc2_core_audio_kit::{
    AUAudioUnit_ViewController, AUAudioUnitViewConfiguration, AUViewControllerBase,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSIndexSet, NSKeyValueObservingOptions, NSNotification,
    NSNotificationCenter, NSObject, NSObjectNSKeyValueObserverRegistration, NSPoint, NSSize,
    NSString, ns_string,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use tutti_rt_lock::Mutex;

use crate::error::{Error, ErrorKind};
use crate::main_object::MainObject;
use crate::notices::{Notices, Record};
use crate::plugin::{Plugin, State};
use crate::shared_unit::SharedUnit;

/// The size of a plugin's window contents, in points (the unit of macOS screen layout).
///
/// # Examples
///
/// A size that was never set is zero in both directions:
///
/// ```
/// use tutti_au::ViewSize;
///
/// assert_eq!(ViewSize::default(), ViewSize { width: 0.0, height: 0.0 });
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ViewSize {
    /// From left to right.
    pub width: f64,
    /// From top to bottom.
    pub height: f64,
}

impl From<NSSize> for ViewSize {
    fn from(size: NSSize) -> Self {
        Self {
            width: size.width,
            height: size.height,
        }
    }
}

impl From<ViewSize> for NSSize {
    fn from(size: ViewSize) -> Self {
        Self::new(size.width, size.height)
    }
}

/// A place the host has for a plugin's view (`AUAudioUnitViewConfiguration`).
///
/// A *view* is the plugin's own editor window content. See
/// [`Plugin::supported_view_configurations`] for an example.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ViewConfiguration {
    /// Its size; zero in a direction that the host does not limit.
    pub size: ViewSize,
    /// The host shows controls of its own beside the view, as a keyboard, so the view needs none.
    pub host_has_controller: bool,
}

impl ViewConfiguration {
    fn to_apple(self) -> Retained<AUAudioUnitViewConfiguration> {
        // SAFETY: a plain object of three numbers.
        unsafe {
            AUAudioUnitViewConfiguration::initWithWidth_height_hostHasController(
                AUAudioUnitViewConfiguration::alloc(),
                self.size.width,
                self.size.height,
                self.host_has_controller,
            )
        }
    }
}

type Slot = Mutex<Option<Result<MainObject<AUViewControllerBase>, Error>>>;

/// A view that is still being made, returned by [`Plugin::request_view`].
///
/// As with an [`Instantiation`](crate::Instantiation), nothing here waits: ask
/// [`try_take`](Self::try_take) again when the host's [`with_notify`](crate::Host::with_notify)
/// call wakes the main thread.
pub struct ViewRequest {
    slot: Arc<Slot>,
    record: Arc<Record>,
    unit: SharedUnit,
}

impl fmt::Debug for ViewRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ViewRequest").finish_non_exhaustive()
    }
}

impl ViewRequest {
    /// Returns the view once the unit has made it, or why there is none.
    ///
    /// Returns `None` while the unit has not answered, and after the answer was taken.
    ///
    /// # Errors
    ///
    /// The inner `Result` is an error of kind [`ErrorKind::Unsupported`] if the unit has no view,
    /// and of kind [`ErrorKind::Refused`] if the unit is in another process and your program has no
    /// `NSApplication` yet.
    ///
    /// See [`Plugin::request_view`] for an example.
    pub fn try_take(&mut self) -> Option<Result<View, Error>> {
        let answer = self.slot.lock().take()?;
        Some(answer.map(|controller| View::new(controller.into_inner(), &self.unit, &self.record)))
    }
}

/// Whether the program has its `NSApplication`, looked at without making one.
fn has_application() -> bool {
    unsafe extern "C" {
        static mut NSApp: *const AnyObject;
    }
    // SAFETY: AppKit's global, nil until the application is made, which the main thread does; this
    // is that thread, as every caller has the `!Send` plugin.
    !unsafe { (&raw const NSApp).read() }.is_null()
}

impl<S: State> Plugin<S> {
    /// Returns `true` if the unit has a view of its own.
    ///
    /// For one that has none, a host shows the [parameters](Self::parameters).
    #[must_use]
    pub fn provides_user_interface(&self) -> bool {
        // SAFETY: a property read on the main thread, as `Plugin` is `!Send`.
        unsafe { self.unit().providesUserInterface() }
    }

    /// Asks the unit for a new view of its own editor, and returns at once.
    ///
    /// For a unit that is [not in your process](Plugin::is_loaded_in_process), your program must
    /// have its `NSApplication` first. This crate makes none: the first to ask for the shared
    /// application decides its class, and your app or its framework may have its own. Without one the
    /// request answers with [`ErrorKind::Refused`].
    ///
    /// # Examples
    ///
    /// `window` is a window of your app that gives an AppKit handle. `turn_the_run_loop` stands for
    /// your app's event loop:
    ///
    /// ```no_run
    /// use raw_window_handle::HasWindowHandle;
    /// use tutti_au::{Plugin, View};
    /// # fn turn_the_run_loop() {}
    ///
    /// fn open_editor(
    ///     plugin: &Plugin,
    ///     window: &impl HasWindowHandle,
    /// ) -> Result<View, tutti_au::Error> {
    ///     let mut request = plugin.request_view();
    ///     let mut view = loop {
    ///         match request.try_take() {
    ///             Some(view) => break view?,
    ///             None => turn_the_run_loop(),
    ///         }
    ///     };
    ///     view.set_parent(window)?;
    ///     let size = view.size(); // make the window's content this large
    ///     println!("{} x {}", size.width, size.height);
    ///     Ok(view)
    /// }
    /// ```
    #[must_use]
    pub fn request_view(&self) -> ViewRequest {
        self.mark_used();
        let slot: Arc<Slot> = Arc::new(Mutex::new_initialized(None));
        let record = Arc::clone(self.observation().record());
        let request = ViewRequest {
            slot: Arc::clone(&slot),
            unit: self.unit().clone(),
            record: Arc::clone(&record),
        };
        // Without an `NSApplication`, the system's view of a unit in another process raises an
        // exception.
        if !self.is_loaded_in_process() && !has_application() {
            *slot.lock() = Some(Err(Error::new(
                ErrorKind::Refused,
                "request the view: the unit is in another process, and the program has no \
                 NSApplication yet",
            )));
            record.wake();
            return request;
        }
        let completion = RcBlock::new(move |controller: *mut AUViewControllerBase| {
            // SAFETY: the unit passes a controller or null; it lives for the call and is retained here.
            let controller = unsafe { Retained::retain(controller) };
            *slot.lock() = Some(controller.map(MainObject::view).ok_or(Error::new(
                ErrorKind::Unsupported,
                "request the view: the unit has none",
            )));
            record.wake();
        });
        // SAFETY: a call on the main thread; the block may be called on any, as what it holds is `Send` and `Sync`.
        unsafe {
            self.unit()
                .requestViewControllerWithCompletionHandler(&completion);
        }
        request
    }

    /// Returns which of the host's places for a view the unit supports, by index.
    ///
    /// An empty list means that it supports only the largest.
    ///
    /// # Examples
    ///
    /// Offering a small and a large place, and choosing the first the unit takes:
    ///
    /// ```no_run
    /// use tutti_au::{Plugin, ViewConfiguration, ViewSize};
    ///
    /// fn choose(plugin: &Plugin) {
    ///     let place = |width, height| ViewConfiguration {
    ///         size: ViewSize { width, height },
    ///         host_has_controller: false,
    ///     };
    ///     let places = [place(400.0, 200.0), place(900.0, 600.0)];
    ///     if let Some(&index) = plugin.supported_view_configurations(&places).first() {
    ///         plugin.select_view_configuration(places[index]);
    ///     }
    /// }
    /// ```
    #[must_use]
    pub fn supported_view_configurations(&self, available: &[ViewConfiguration]) -> Vec<usize> {
        let list: Vec<_> = available.iter().map(|place| place.to_apple()).collect();
        let list = NSArray::from_retained_slice(&list);
        // SAFETY: a call on the main thread. The unit's own code answers, and may answer nil.
        let supported: Option<Retained<NSIndexSet>> =
            unsafe { msg_send![&***self.unit(), supportedViewConfigurations: &*list] };
        supported.map_or_else(Vec::new, |supported| {
            (0..available.len())
                .filter(|&index| supported.containsIndex(index))
                .collect()
        })
    }

    /// Asks the unit to show its view for one of the places it supports.
    ///
    /// See [`supported_view_configurations`](Self::supported_view_configurations) for an example.
    pub fn select_view_configuration(&self, configuration: ViewConfiguration) {
        // SAFETY: a call on the main thread.
        unsafe {
            self.unit()
                .selectViewConfiguration(&configuration.to_apple());
        }
    }
}

struct Ivars {
    record: Arc<Record>,
    /// The host is changing the frame, so what changes now is no news.
    is_set_by_host: Cell<bool>,
    /// The unit's preferred size is newer than the size the view has.
    is_preferred_newer: Cell<bool>,
}

define_class!(
    // SAFETY: `NSObject` has no rules for subclasses, and `SizeObserver` has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "TuttiAuSizeObserver"]
    #[ivars = Ivars]
    struct SizeObserver;

    impl SizeObserver {
        #[unsafe(method(frameChanged:))]
        fn frame_changed(&self, _: &NSNotification) {
            if !self.ivars().is_set_by_host.get() {
                self.ivars().is_preferred_newer.set(false);
                self.ivars().record.notice(Notices::VIEW_SIZE);
            }
        }

        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(
            &self,
            _key: Option<&NSString>,
            _object: Option<&AnyObject>,
            _change: Option<&NSDictionary>,
            _context: *mut std::ffi::c_void,
        ) {
            // A unit that states its size anew whenever it is resized asks for nothing.
            if !self.ivars().is_set_by_host.get() {
                self.ivars().is_preferred_newer.set(true);
                self.ivars().record.notice(Notices::VIEW_SIZE);
            }
        }
    }
);

/// The plugin's own editor, an AppKit view, used from the main thread.
///
/// Dropping it takes it out of its window. It may outlive its [`Plugin`] and keeps the unit alive
/// then, but shows a unit that nothing drives any more.
///
/// See [`Plugin::request_view`] for an example.
pub struct View {
    view: Retained<NSView>,
    /// It keeps the view working.
    controller: Retained<AUViewControllerBase>,
    observer: Retained<SizeObserver>,
    _main: PhantomData<*const ()>,
    /// The view of a version 2 unit calls the unit without keeping it alive.
    _unit: SharedUnit,
}

impl fmt::Debug for View {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("View")
            .field("size", &self.size())
            .field("can_resize", &self.can_resize())
            .finish_non_exhaustive()
    }
}

const PREFERRED_SIZE: &str = "preferredContentSize";

impl View {
    fn new(
        controller: Retained<AUViewControllerBase>,
        unit: &SharedUnit,
        record: &Arc<Record>,
    ) -> Self {
        let view = controller.view();
        let observer = SizeObserver::alloc().set_ivars(Ivars {
            record: Arc::clone(record),
            is_set_by_host: Cell::new(false),
            is_preferred_newer: Cell::new(true),
        });
        // SAFETY: the superclass's initialiser.
        let observer: Retained<SizeObserver> = unsafe { msg_send![super(observer), init] };
        view.setPostsFrameChangedNotifications(true);
        // SAFETY: `drop` removes the observer from the controller, and the center forgets it when it is freed; it has the
        // methods they call.
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                &observer,
                sel!(frameChanged:),
                Some(NSViewFrameDidChangeNotification),
                Some(&view),
            );
            controller.addObserver_forKeyPath_options_context(
                &observer,
                ns_string!(PREFERRED_SIZE),
                NSKeyValueObservingOptions::empty(),
                ptr::null_mut(),
            );
        }
        Self {
            view,
            controller,
            observer,
            _main: PhantomData,
            _unit: unit.clone(),
        }
    }

    /// Puts the view in the host's window, at the origin of the handle's view.
    ///
    /// A view that is in another window moves.
    ///
    /// # Errors
    ///
    /// Returns an error of kind [`ErrorKind::InvalidInput`] if the handle is not an AppKit view.
    ///
    /// See [`Plugin::request_view`] for an example.
    pub fn set_parent(&mut self, window: impl HasWindowHandle) -> Result<(), Error> {
        let parent: NonNull<NSView> = match window.window_handle().map(|handle| handle.as_raw()) {
            Ok(RawWindowHandle::AppKit(handle)) => handle.ns_view.cast(),
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "set the view's parent: the window has no AppKit view",
                ));
            }
        };
        // SAFETY: the handle's view is alive while the handle is borrowed, and this is the main thread.
        unsafe { parent.as_ref() }.addSubview(&self.view);
        self.change_frame(|view| view.setFrameOrigin(NSPoint::ZERO));
        Ok(())
    }

    /// Returns the size the view has, or wants.
    ///
    /// It is the unit's preferred size when the unit has stated one since the view last changed.
    /// Give the view that much room when [`Notices::VIEW_SIZE`] says that it changed.
    #[must_use]
    pub fn size(&self) -> ViewSize {
        let preferred = self.controller.preferredContentSize();
        let is_newer = self.observer.ivars().is_preferred_newer.get();
        if is_newer && preferred.width > 0.0 && preferred.height > 0.0 {
            preferred.into()
        } else {
            self.view.frame().size.into()
        }
    }

    /// Returns `true` if the view follows the size of its window (its autoresizing mask).
    #[must_use]
    pub fn can_resize(&self) -> bool {
        self.view.autoresizingMask().intersects(
            NSAutoresizingMaskOptions::ViewWidthSizable
                | NSAutoresizingMaskOptions::ViewHeightSizable,
        )
    }

    /// Gives the view another size.
    ///
    /// # Examples
    ///
    /// When the user resizes the window:
    ///
    /// ```no_run
    /// use tutti_au::{View, ViewSize};
    ///
    /// fn resized(view: &mut View, width: f64, height: f64) {
    ///     if view.can_resize() {
    ///         view.set_size(ViewSize { width, height });
    ///     }
    /// }
    /// ```
    pub fn set_size(&mut self, size: ViewSize) {
        self.change_frame(|view| view.setFrameSize(size.into()));
        self.observer.ivars().is_preferred_newer.set(false);
    }

    /// A change of the frame that is the host's own, so no notice.
    fn change_frame(&self, change: impl FnOnce(&NSView)) {
        let is_set_by_host = &self.observer.ivars().is_set_by_host;
        is_set_by_host.set(true);
        change(&self.view);
        is_set_by_host.set(false);
    }
}

impl Drop for View {
    fn drop(&mut self) {
        // The notification center lets go of an observer that is freed by itself.
        // SAFETY: it was added once, by `new`.
        unsafe {
            self.controller
                .removeObserver_forKeyPath(&self.observer, ns_string!(PREFERRED_SIZE));
        }
        self.view.removeFromSuperview();
    }
}
