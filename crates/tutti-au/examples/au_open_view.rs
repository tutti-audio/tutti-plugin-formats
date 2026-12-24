//! Shows a unit's view in a window, for ten seconds or as many as are named:
//! `cargo run --example au_open_view -- aufx dely appl [seconds]`.
//!
//! The three codes are those that `au_list_plugins` prints. The main thread turns its event loop; when the unit
//! wakes it, or an event does, it asks for what the unit has to say, and prints it: the gestures of the user, and
//! what changed. This is all that a host's main thread does while its audio thread renders.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    window::open()?;
    Ok(())
}

#[cfg(target_os = "macos")]
mod window {
    use std::error::Error;
    use std::ptr::NonNull;
    use std::time::{Duration, Instant};

    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSString};
    use raw_window_handle::{
        AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle,
    };
    use tutti_au::{Component, ComponentId, Host, Notices, tutti_rt_main_thread};

    /// The app's window. A window library's own type stands here in most apps.
    struct Window(Retained<NSWindow>);

    impl HasWindowHandle for Window {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            let view = self.0.contentView().ok_or(HandleError::Unavailable)?;
            let handle = AppKitWindowHandle::new(NonNull::from(&*view).cast());
            // SAFETY: the window keeps its content view as long as it lives.
            Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(handle)) })
        }
    }

    /// Handles the events that come within a moment.
    fn turn(app: &NSApplication) {
        let until = NSDate::dateWithTimeIntervalSinceNow(0.01);
        // SAFETY: the mode is one of the system's constants.
        let mode = unsafe { NSDefaultRunLoopMode };
        while let Some(event) = app.nextEventMatchingMask_untilDate_inMode_dequeue(
            NSEventMask::Any,
            Some(&until),
            mode,
            true,
        ) {
            app.sendEvent(&event);
        }
    }

    pub(crate) fn open() -> Result<(), Box<dyn Error>> {
        let mut args = std::env::args().skip(1);
        let mut code = || {
            args.next()
                .ok_or("usage: au_open_view <type> <subtype> <manufacturer> [seconds]")
        };
        let id = ComponentId {
            kind: code()?.parse()?,
            subtype: code()?.parse()?,
            manufacturer: code()?.parse()?,
        };
        let seconds = args.next().map_or(Ok(10), |seconds| seconds.parse())?;

        let main = MainThreadMarker::new().ok_or("not on the main thread")?;
        let app = NSApplication::sharedApplication(main);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.finishLaunching();

        let main = tutti_rt_main_thread::MainThreadMarker::new().ok_or("not on the main thread")?;
        let component = Component::find(id).ok_or("the system has no such unit")?;
        let mut instantiation = component.instantiate(&Host::new(main));
        let plugin = loop {
            match instantiation.try_take() {
                Some(plugin) => break plugin?,
                None => turn(&app),
            }
        };
        let mut request = plugin.request_view();
        let mut view = loop {
            match request.try_take() {
                Some(view) => break view?,
                None => turn(&app),
            }
        };

        let window = Window(new_window(app.mtm()));
        window.0.setContentSize(view.size().into());
        window
            .0
            .setTitle(&NSString::from_str(&component.name().unwrap_or_default()));
        view.set_parent(&window)?;
        window.0.makeKeyAndOrderFront(None);
        println!("{view:?}");

        let end = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < end && window.0.isVisible() {
            turn(&app);
            for edit in plugin.take_edits() {
                println!("{edit:?}");
            }
            let notices = plugin.take_notices();
            if notices.contains(Notices::VIEW_SIZE) {
                window.0.setContentSize(view.size().into());
            }
            if !notices.is_empty() {
                println!("{notices:?}");
            }
            if notices.contains(Notices::INVALIDATED) {
                break;
            }
        }
        Ok(())
    }

    fn new_window(main: MainThreadMarker) -> Retained<NSWindow> {
        let frame = NSRect::new(
            NSPoint::new(200.0, 200.0),
            tutti_au::ViewSize::default().into(),
        );
        // SAFETY: the window is not released when it closes, so the reference stays the only owner.
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(main),
                frame,
                NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window
        }
    }
}
