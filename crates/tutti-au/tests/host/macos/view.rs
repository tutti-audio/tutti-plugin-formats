use std::ptr::NonNull;
use std::sync::Arc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use objc2_app_kit::NSAutoresizingMaskOptions as Mask;
use objc2_app_kit::{NSView, NSViewFrameDidChangeNotification};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint};
use raw_window_handle::{
    AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WebWindowHandle,
    WindowHandle,
};
use tutti_au::{
    ErrorKind, Inactive, Notices, Plugin, View, ViewConfiguration, ViewSize, component_type,
};
use tutti_au_test_plugin::{LastUnit, MIDI_PROCESSOR, MUSIC_EFFECT, V2_EFFECT, VIEW_SIZE, Variant};

use super::support::{apple, instantiate, load, test_unit, test_unit_with_wakes};

trials!(
    a_view_wakes_the_host_and_is_given_once,
    a_version_2_unit_gives_its_view_the_same_way,
    a_unit_without_a_view_says_so,
    a_view_goes_into_a_window_and_leaves_it_when_dropped,
    a_size_the_unit_asks_for_is_a_notice_and_the_hosts_is_not,
    a_size_stated_while_the_host_resizes_is_no_notice,
    a_unit_picks_among_the_hosts_places,
    a_unit_that_answers_nil_picks_none_of_the_places,
    a_dropped_view_frees_its_unit,
);

/// The view, once the unit gives it.
fn view_of(plugin: &Plugin<Inactive>) -> View {
    let mut request = plugin.request_view();
    let start = Instant::now();
    loop {
        if let Some(view) = request.try_take() {
            return view.expect("a view");
        }
        assert!(start.elapsed() < Duration::from_secs(20), "no answer");
        std::thread::yield_now();
    }
}

fn size((width, height): (f64, f64)) -> ViewSize {
    ViewSize { width, height }
}

/// A view that stands for the host's window.
struct Window(objc2::rc::Retained<NSView>);

impl Window {
    fn new() -> Self {
        Self(NSView::new(
            objc2::MainThreadMarker::new().expect("the main thread"),
        ))
    }
}

impl HasWindowHandle for Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let handle = AppKitWindowHandle::new(NonNull::from(&*self.0).cast());
        // SAFETY: the view lives as long as the borrow.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(handle)) })
    }
}

/// A window that AppKit did not make.
struct WebWindow;

impl HasWindowHandle for WebWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the handle is a number.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Web(WebWindowHandle::new(1))) })
    }
}

fn a_view_wakes_the_host_and_is_given_once() {
    let (plugin, woken) = test_unit_with_wakes(MUSIC_EFFECT);
    assert!(plugin.provides_user_interface());
    let mut request = plugin.request_view();
    assert_eq!(woken.recv_timeout(Duration::from_secs(20)), Ok(plugin.id()));
    let view = request
        .try_take()
        .expect("an answer after the wake")
        .unwrap();
    assert_eq!(view.size(), size(VIEW_SIZE));
    assert!(request.try_take().is_none());
}

fn a_version_2_unit_gives_its_view_the_same_way() {
    let test = test_unit(V2_EFFECT);
    assert!(test.provides_user_interface());
    assert!(view_of(&test).can_resize());

    let delay = instantiate(apple(component_type::EFFECT, *b"dely")).unwrap();
    assert!(delay.provides_user_interface());
    let shown = view_of(&delay).size();
    assert!(shown.width > 0.0 && shown.height > 0.0, "{shown:?}");
}

fn a_unit_without_a_view_says_so() {
    let plugin = test_unit(MIDI_PROCESSOR);
    assert!(!plugin.provides_user_interface());
    let answer = plugin.request_view().try_take().expect("an answer at once");
    assert_eq!(answer.unwrap_err().kind(), ErrorKind::Unsupported);
}

fn a_view_goes_into_a_window_and_leaves_it_when_dropped() {
    let plugin = test_unit(MUSIC_EFFECT);
    let mut view = view_of(&plugin);
    assert_eq!(
        view.set_parent(WebWindow).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let (first, second) = (Window::new(), Window::new());
    view.set_parent(&first).unwrap();
    let shown = first.0.subviews().firstObject().expect("the view");
    shown.setFrameOrigin(NSPoint::new(30.0, 40.0));
    let _ = plugin.take_notices();
    view.set_parent(&second).unwrap();
    assert_eq!(plugin.take_notices(), Notices::empty(), "the host's move");
    assert_eq!(first.0.subviews().len(), 0);
    assert_eq!(second.0.subviews().len(), 1);
    assert_eq!(shown.frame().origin, NSPoint::ZERO);
    drop(view);
    assert_eq!(second.0.subviews().len(), 0);
}

fn a_size_the_unit_asks_for_is_a_notice_and_the_hosts_is_not() {
    let plugin = test_unit(MUSIC_EFFECT);
    let window = Window::new();
    let mut view = view_of(&plugin);
    view.set_parent(&window).unwrap();
    let shown = window.0.subviews().firstObject().unwrap();
    let _ = plugin.take_notices();

    LastUnit::get().unwrap().resize_view((640.0, 480.0));
    assert_eq!(plugin.take_notices(), Notices::VIEW_SIZE);
    assert_eq!(view.size(), size((640.0, 480.0)));

    view.set_size(size((640.0, 480.0)));
    assert_eq!(ViewSize::from(shown.frame().size), size((640.0, 480.0)));
    assert_eq!(plugin.take_notices(), Notices::empty());

    // The unit still prefers what it asked for.
    view.set_size(size((500.0, 400.0)));
    assert_eq!(view.size(), size((500.0, 400.0)));
    assert_eq!(plugin.take_notices(), Notices::empty());

    // A unit, or its window, that changes the view itself.
    shown.setFrameSize(size((200.0, 100.0)).into());
    assert_eq!(plugin.take_notices(), Notices::VIEW_SIZE);
    assert_eq!(view.size(), size((200.0, 100.0)));

    LastUnit::get().unwrap().resize_view((300.0, 200.0));
    assert_eq!(view.size(), size((300.0, 200.0)));

    assert!(view.can_resize());
    shown.setAutoresizingMask(Mask::ViewNotSizable);
    assert!(!view.can_resize());
}

/// Else a host that follows the notice with another resize would never end.
fn a_size_stated_while_the_host_resizes_is_no_notice() {
    let plugin = test_unit(MUSIC_EFFECT);
    let mut view = view_of(&plugin);
    let restate = RcBlock::new(|_: NonNull<NSNotification>| {
        LastUnit::get().unwrap().resize_view((640.0, 480.0));
    });
    // SAFETY: the block is called on this thread, as the frame is changed.
    let observer = unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
            Some(NSViewFrameDidChangeNotification),
            None,
            None,
            &restate,
        )
    };
    let _ = plugin.take_notices();
    view.set_size(size((500.0, 400.0)));
    assert_eq!(plugin.take_notices(), Notices::empty());
    assert_eq!(view.size(), size((500.0, 400.0)));
    // SAFETY: the observer that was added.
    unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer.as_ref()) };
}

fn a_unit_picks_among_the_hosts_places() {
    let plugin = test_unit(MUSIC_EFFECT);
    let place = |width, host_has_controller| ViewConfiguration {
        size: size((width, 200.0)),
        host_has_controller,
    };
    let places = [place(100.0, false), place(300.0, true), place(800.0, false)];
    assert_eq!(plugin.supported_view_configurations(&places), [1, 2]);
    plugin.select_view_configuration(places[1]);
    let unit = LastUnit::get().unwrap();
    assert_eq!(unit.view_configuration(), Some((300.0, 200.0, true)));
}

fn a_unit_that_answers_nil_picks_none_of_the_places() {
    let place = ViewConfiguration {
        size: size((300.0, 200.0)),
        host_has_controller: false,
    };
    let plugin = load(Variant::NilAnswers);
    assert!(plugin.supported_view_configurations(&[place]).is_empty());
}

fn a_dropped_view_frees_its_unit() {
    let value = Arc::new(());
    objc2::rc::autoreleasepool(|_| {
        let mut plugin = test_unit(MUSIC_EFFECT);
        plugin
            .keep_until_destroyed(Box::new(Arc::clone(&value)))
            .expect("a new plugin");
        let view = view_of(&plugin);
        drop(plugin);
        assert!(LastUnit::get().is_some(), "the view keeps its unit");
        assert_eq!(Arc::strong_count(&value), 2, "and the app's value");
        drop(view);
        assert_eq!(Arc::strong_count(&value), 1);
    });
    assert!(LastUnit::get().is_none(), "the unit is still alive");
}
