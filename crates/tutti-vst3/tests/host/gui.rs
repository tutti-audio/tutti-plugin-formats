//! The editor: the view's life, the window handle, size negotiation, input, scale and the parameter finder.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;

use tutti_vst3::{
    ErrorKind, Host, HostGui, InstanceId, PlatformType, ViewRect,
    keyboard_types::{Code, Key, KeyState, KeyboardEvent, Location, Modifiers, NamedKey},
    raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, WindowHandle},
};
use tutti_vst3_test_plugin::{GAIN_CLASS, Record, kind, view_call, view_ext, view_fault};

use crate::fixture::{Lib, call_of, capacities, host, make_with, marker, setup};
use tutti_vst3_sys::Steinberg::{
    kInvalidArgument as INVALID_ARGUMENT, kResultFalse as FALSE, kResultOk as OK,
};

/// A window whose handle is a plain number: no display, no widget. The plugin never dereferences it.
struct Window(RawWindowHandle);

impl HasWindowHandle for Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        // SAFETY: the handle is a number nothing dereferences.
        Ok(unsafe { WindowHandle::borrow_raw(self.0) })
    }
}

/// The window of the kind this OS embeds, and the parent pointer the plugin must receive for it.
fn native() -> (Window, i64) {
    #[cfg(windows)]
    {
        use tutti_vst3::raw_window_handle::Win32WindowHandle;
        let handle = Win32WindowHandle::new(std::num::NonZeroIsize::new(0x1000).unwrap());
        (Window(RawWindowHandle::Win32(handle)), 0x1000)
    }
    #[cfg(target_os = "macos")]
    {
        use tutti_vst3::raw_window_handle::AppKitWindowHandle;
        let view = NonNull::<std::ffi::c_void>::dangling();
        let address = view.as_ptr() as i64;
        let handle = AppKitWindowHandle::new(view);
        (Window(RawWindowHandle::AppKit(handle)), address)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        use tutti_vst3::raw_window_handle::XlibWindowHandle;
        (
            Window(RawWindowHandle::Xlib(XlibWindowHandle::new(0x4200))),
            0x4200,
        )
    }
}

/// The platform index the plugin records for the native kind.
const NATIVE_INDEX: i64 = if cfg!(windows) {
    0
} else if cfg!(target_os = "macos") {
    1
} else {
    2
};

#[derive(Default)]
struct Calls {
    sizes: Vec<(InstanceId, ViewRect)>,
}

struct Gui {
    calls: Rc<RefCell<Calls>>,
    answer: bool,
}

impl HostGui for Gui {
    fn resize_view(&mut self, plugin: InstanceId, size: ViewRect) -> bool {
        self.calls.borrow_mut().sizes.push((plugin, size));
        self.answer
    }
}

fn gui_host(answer: bool) -> (Host, Rc<RefCell<Calls>>) {
    let calls = Rc::new(RefCell::new(Calls::default()));
    let host = host().with_gui(Gui {
        calls: Rc::clone(&calls),
        answer,
    });
    (host, calls)
}

fn lib_with_view(exts: u32) -> Lib {
    let lib = Lib::new();
    lib.set_view_exts(view_ext::VIEW | exts);
    lib
}

fn of(records: &[Record], k: u32) -> Vec<Record> {
    records.iter().filter(|r| r.kind == k).cloned().collect()
}

fn key(event: Key, code: Code, modifiers: Modifiers) -> KeyboardEvent {
    KeyboardEvent {
        state: KeyState::Down,
        key: event,
        code,
        location: Location::Standard,
        modifiers,
        repeat: false,
        is_composing: false,
    }
}

fn character(c: &str) -> KeyboardEvent {
    key(Key::Character(c.into()), Code::KeyA, Modifiers::empty())
}

#[test]
fn no_view_without_one_and_calls_before_create_are_refused() {
    let lib = Lib::new();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().expect("the plugin has a controller");
    assert_eq!(
        gui.create_editor().unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert!(!gui.has_view());
    assert!(!gui.is_platform_supported(PlatformType::NATIVE));
    assert!(!gui.can_resize());
    assert_eq!(gui.wheel(1.0).unwrap_err().kind(), ErrorKind::InvalidInput);
    let e = gui.size().unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::InvalidInput, "read the view's size")
    );
    assert_eq!(
        gui.set_parent(native().0).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    gui.destroy();
}

#[test]
fn a_view_is_created_attached_sized_and_ended_in_order() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let _ = lib.records();
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        assert_eq!(
            gui.create_editor().unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert!(gui.is_platform_supported(PlatformType::NATIVE));
        assert!(!gui.is_attached());
        let (window, parent) = native();
        gui.set_parent(window).unwrap();
        assert!(gui.is_attached());
        assert_eq!(
            gui.set_parent(native().0).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
        assert_eq!(gui.size().unwrap(), ViewRect::new(0, 0, 400, 300));
        let records = lib.records();
        let attached = of(&records, kind::VIEW_ATTACHED);
        assert_eq!(attached.len(), 1);
        assert_eq!(
            (attached[0].a, attached[0].b, attached[0].c),
            (NATIVE_INDEX, OK as i64, parent)
        );
        let frames = of(&records, kind::VIEW_SET_FRAME);
        assert_eq!(
            (frames[0].a, frames[0].c),
            (1, 1),
            "the frame is set before attached"
        );
        let position = |k: u32| records.iter().position(|r| r.kind == k).unwrap();
        assert!(position(kind::VIEW_SET_FRAME) < position(kind::VIEW_ATTACHED));
        gui.destroy();
        assert!(!gui.has_view());
        gui.destroy();
    }
    let records = lib.records();
    let order: Vec<(u32, i64)> = records
        .iter()
        .filter(|r| r.kind == kind::VIEW_SET_FRAME || r.kind == kind::VIEW_REMOVED)
        .map(|r| (r.kind, r.a))
        .collect();
    assert_eq!(order, [(kind::VIEW_SET_FRAME, 0), (kind::VIEW_REMOVED, 1)]);
    drop(plugin);
    assert_eq!(lib.counts().view_objects_alive, 0);
}

#[test]
fn dropping_the_plugin_ends_an_attached_view_first() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    gui.set_parent(native().0).unwrap();
    let _ = lib.records();
    drop(plugin);
    let records = lib.records();
    let at = |k: u32| records.iter().position(|r| r.kind == k).expect("recorded");
    assert!(at(kind::VIEW_REMOVED) < at(kind::TERMINATE));
    assert_eq!(lib.counts().view_objects_alive, 0);
}

#[test]
fn a_window_of_another_kind_or_wayland_is_refused_without_calling_the_plugin() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let _ = lib.records();
    let web = Window(RawWindowHandle::Web(
        tutti_vst3::raw_window_handle::WebWindowHandle::new(1),
    ));
    let e = gui.set_parent(web).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::InvalidInput, "attach the editor's view")
    );
    let wayland = Window(RawWindowHandle::Wayland(
        tutti_vst3::raw_window_handle::WaylandWindowHandle::new(NonNull::dangling()),
    ));
    assert_eq!(
        gui.set_parent(wayland).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert!(of(&lib.records(), kind::VIEW_ATTACHED).is_empty());
    assert!(!gui.is_attached());
}

#[test]
fn the_plugin_refusing_attached_is_a_refusal_and_a_bad_answer_is_malformed() {
    for (fault, expected) in [
        (view_fault::ATTACHED_FALSE, ErrorKind::Refused),
        (view_fault::ATTACHED_BAD_TRESULT, ErrorKind::Malformed),
    ] {
        let lib = lib_with_view(0);
        lib.set_view_fault(fault);
        let mut plugin = make_with(&lib, GAIN_CLASS, &host());
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        let e = gui.set_parent(native().0).unwrap_err();
        assert_eq!(
            (e.kind(), call_of(&e)),
            (expected, "attach the editor's view")
        );
        assert!(!gui.is_attached());
    }
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::NO_PLATFORM);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    assert!(!gui.is_platform_supported(PlatformType::NATIVE));
}

#[test]
fn resize_view_from_attached_is_answered_and_the_view_is_given_the_size() {
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::RESIZE_IN_ATTACHED);
    let (host, calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let id = plugin.id();
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let _ = lib.records();
    gui.set_parent(native().0).unwrap();
    assert_eq!(calls.borrow().sizes, [(id, ViewRect::new(0, 0, 640, 480))]);
    let records = lib.records();
    let on_size = of(&records, kind::VIEW_ON_SIZE);
    assert_eq!(on_size.len(), 1, "onSize follows the host's resize");
    assert_eq!((on_size[0].c, on_size[0].x as i64), (640, 480));
    let call = of(&records, kind::VIEW_FRAME_CALL);
    assert_eq!((call[0].a, call[0].b, call[0].c), (640, 480, OK as i64));
    assert_eq!(gui.size().unwrap(), ViewRect::new(0, 0, 640, 480));
}

/// The plugin's own thread holds the role through `enter_on_main_thread` while the app opens a view: the view's
/// calls to the host are the main thread's.
#[test]
fn a_view_opened_on_a_thread_that_holds_the_role_through_enter_on_main_thread_is_not_misthreaded() {
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::RESIZE_IN_ATTACHED);
    let (host, calls) = gui_host(true);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    plugin.activate_default_buses().unwrap();
    let (input, output) = capacities();
    let (mut plugin, mut processor) = plugin.activate(input, output).unwrap();
    let id = plugin.id();
    let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    {
        let mut gui = half.gui().unwrap();
        gui.create_editor().unwrap();
        gui.set_parent(native().0).unwrap();
        assert_eq!(gui.size().unwrap(), ViewRect::new(0, 0, 640, 480));
    }
    assert_eq!(calls.borrow().sizes, [(id, ViewRect::new(0, 0, 640, 480))]);
    assert_eq!(half.counts().wrong_thread_calls, 0);
    drop(audio);
}

/// The SDK's host guards only its own window resize (`editorhost.cpp:408-415`): a request from inside
/// `onSize` is answered like any other.
#[test]
fn a_resize_from_inside_on_size_is_answered_as_the_sdk_host_does() {
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::RESIZE_IN_ATTACHED | view_fault::RESIZE_IN_ON_SIZE);
    let (host, calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        let _ = lib.records();
        gui.set_parent(native().0).unwrap();
        assert_eq!(gui.size().unwrap(), ViewRect::new(0, 0, 656, 496));
    }
    let sizes: Vec<_> = calls.borrow().sizes.iter().map(|(_, r)| *r).collect();
    assert_eq!(
        sizes,
        [ViewRect::new(0, 0, 640, 480), ViewRect::new(0, 0, 656, 496)],
        "the nested request reached the app"
    );
    assert_eq!(plugin.counts().busy_calls, 0);
    let records = lib.records();
    let nested: Vec<_> = of(&records, kind::VIEW_FRAME_CALL)
        .into_iter()
        .filter(|r| r.x as i64 == 1)
        .collect();
    assert_eq!(nested.len(), 1);
    assert_eq!(nested[0].c, OK as i64, "answered, not refused");
}

/// While the app's own resize runs the trait cannot be entered again: the request is refused and counted.
#[test]
fn a_resize_that_arrives_while_the_app_resizes_is_refused_and_counted() {
    struct Reenter {
        lib: Rc<Lib>,
        answers: Rc<RefCell<Vec<i32>>>,
    }
    impl HostGui for Reenter {
        fn resize_view(&mut self, _: InstanceId, _: ViewRect) -> bool {
            let answer = self.lib.view_call(view_call::RESIZE_VIEW, 700, 500, 0).0;
            self.answers.borrow_mut().push(answer);
            true
        }
    }
    let lib = Rc::new(lib_with_view(0));
    let answers = Rc::new(RefCell::new(Vec::new()));
    let host = host().with_gui(Reenter {
        lib: Rc::clone(&lib),
        answers: Rc::clone(&answers),
    });
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    assert_eq!(lib.view_call(view_call::RESIZE_VIEW, 320, 240, 0).0, OK);
    assert_eq!(*answers.borrow(), [FALSE]);
    assert_eq!(plugin.counts().busy_calls, 1);
}

/// `iplugview.h:113-120` and `editorhost.cpp:405-406`: a request for the size the view has is answered
/// `kResultTrue` and neither reaches the app nor calls `onSize`.
#[test]
fn a_resize_to_the_size_the_view_has_is_true_without_the_app() {
    let lib = lib_with_view(0);
    let (host, calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let _ = lib.records();
    assert_eq!(lib.view_call(view_call::RESIZE_VIEW, 400, 300, 0).0, OK);
    assert!(calls.borrow().sizes.is_empty());
    assert!(of(&lib.records(), kind::VIEW_ON_SIZE).is_empty());
}

#[test]
fn an_app_set_size_may_make_the_plugin_ask_again_and_is_answered() {
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::RESIZE_IN_ON_SIZE);
    let (host, calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    gui.set_parent(native().0).unwrap();
    gui.set_size(ViewRect::new(0, 0, 500, 400)).unwrap();
    assert_eq!(
        calls.borrow().sizes.last().unwrap().1,
        ViewRect::new(0, 0, 516, 416)
    );
    assert_eq!(gui.size().unwrap(), ViewRect::new(0, 0, 516, 416));
}

#[test]
fn a_host_that_declines_or_is_absent_answers_false_and_never_calls_on_size() {
    for with_host in [false, true] {
        let lib = lib_with_view(0);
        lib.set_view_fault(view_fault::RESIZE_IN_ATTACHED);
        let (host_a, calls) = gui_host(false);
        let host_b = host();
        let mut plugin = make_with(&lib, GAIN_CLASS, if with_host { &host_a } else { &host_b });
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        let _ = lib.records();
        gui.set_parent(native().0).unwrap();
        let records = lib.records();
        assert_eq!(of(&records, kind::VIEW_FRAME_CALL)[0].c, FALSE as i64);
        assert!(of(&records, kind::VIEW_ON_SIZE).is_empty());
        assert_eq!(calls.borrow().sizes.len(), usize::from(with_host));
        assert_eq!(gui.size().unwrap(), ViewRect::new(0, 0, 400, 300));
    }
}

#[test]
fn a_resize_that_names_no_view_or_another_view_or_no_rect_is_invalid() {
    let lib = lib_with_view(0);
    let (host, calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    for k in [
        view_call::RESIZE_VIEW_NULL_VIEW,
        view_call::RESIZE_VIEW_FOREIGN_VIEW,
        view_call::RESIZE_VIEW_NULL_RECT,
    ] {
        assert_eq!(
            lib.view_call(k, 100, 100, 0).0,
            INVALID_ARGUMENT,
            "kind {k}"
        );
    }
    // A rect of negative size is the plugin's mistake too.
    assert_eq!(
        lib.view_call(view_call::RESIZE_VIEW, -5, 10, 0).0,
        INVALID_ARGUMENT
    );
    assert!(calls.borrow().sizes.is_empty());
    assert_eq!(lib.view_call(view_call::RESIZE_VIEW, 320, 240, 0).0, OK);
    assert_eq!(calls.borrow().sizes.len(), 1);
}

#[test]
fn a_resize_from_another_thread_is_refused_counted_and_kept_as_the_latest_requested_size() {
    let lib = lib_with_view(0);
    let (host, calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
    }
    let answers = [
        lib.view_call_elsewhere(view_call::RESIZE_VIEW, 333, 222, 0),
        lib.view_call_elsewhere(view_call::RESIZE_VIEW, 444, 111, 0),
    ];
    assert_eq!(answers, [FALSE, FALSE]);
    assert!(calls.borrow().sizes.is_empty());
    assert_eq!(plugin.counts().wrong_thread_calls, 2);
    // The latest request is a notice; `size` is still the old size, which is not the request.
    let notices = plugin.take_notices();
    assert_eq!(notices.view_resize, Some(ViewRect::new(0, 0, 444, 111)));
    assert!(plugin.take_notices().is_empty(), "taken once");
    assert_eq!(
        lib.view_call_elsewhere(view_call::RESIZE_VIEW, -3, 5, 0),
        FALSE
    );
    assert_eq!(plugin.counts().wrong_thread_calls, 3);
    assert!(
        plugin.take_notices().is_empty(),
        "a rect with a negative size is no request"
    );
}

#[test]
fn a_size_asked_for_by_a_view_that_ended_is_forgotten() {
    let lib = lib_with_view(0);
    let (host, _calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    lib.view_call_elsewhere(view_call::RESIZE_VIEW, 333, 222, 0);
    gui.destroy();
    gui.create_editor().unwrap();
    assert_eq!(plugin.take_notices().view_resize, None);
}

#[test]
fn a_frame_a_plugin_keeps_is_inert_after_the_view_ends_and_the_next_view_works() {
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::KEEP_FRAME);
    let (host, calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        gui.set_parent(native().0).unwrap();
        gui.destroy();
    }
    assert_eq!(lib.view_call(view_call::RESIZE_VIEW, 300, 200, 0).0, FALSE);
    assert!(calls.borrow().sizes.is_empty());
    assert_eq!(plugin.counts().wrong_thread_calls, 0);
    assert!(
        plugin.counts().parked_objects >= 1,
        "a touched frame is parked, never freed"
    );
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    assert_eq!(lib.view_call(view_call::RESIZE_VIEW, 300, 200, 0).0, OK);
    assert_eq!(calls.borrow().sizes.len(), 1);
}

#[test]
fn the_frame_answers_only_the_interfaces_the_binding_offers() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let ask = |index: i64| lib.view_call(view_call::QUERY_FRAME, index, 0, 0);
    assert_eq!(ask(0).0, OK);
    assert_eq!(ask(1).0, OK);
    assert_ne!(ask(3).0, OK, "no IWaylandFrame: Wayland is missing work");
    assert_ne!(ask(4).0, OK);
    let missing = ask(3).1;
    assert_eq!(
        (missing.c, missing.x as i64),
        (0, 1),
        "a refusal writes null"
    );
}

#[test]
fn size_constraints_come_from_the_plugin_and_are_checked() {
    let lib = lib_with_view(view_ext::CONSTRAINT | view_ext::RESIZABLE);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    assert!(gui.can_resize());
    assert_eq!(
        gui.adjust_size(ViewRect::new(0, 0, 100, 50)).unwrap(),
        ViewRect::new(0, 0, 200, 100)
    );
    assert_eq!(
        gui.adjust_size(ViewRect::new(0, 0, 900, 700)).unwrap(),
        ViewRect::new(0, 0, 800, 600)
    );
    let e = gui.adjust_size(ViewRect::new(5, 0, 1, 1)).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (
            ErrorKind::InvalidInput,
            "fit a size to the view's constraints"
        )
    );
    let e = gui.set_size(ViewRect::new(5, 0, 1, 1)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);

    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    assert!(!gui.can_resize());
    let wanted = ViewRect::new(0, 0, 50, 60);
    assert_eq!(
        gui.adjust_size(wanted).unwrap(),
        wanted,
        "no constraint is the size itself"
    );
}

#[test]
fn a_plugin_breaking_the_size_rules_is_malformed() {
    let lib = lib_with_view(view_ext::CONSTRAINT);
    lib.set_view_fault(view_fault::SIZE_NEGATIVE | view_fault::CONSTRAINT_NEGATIVE);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let e = gui.size().unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "read the view's size")
    );
    let e = gui.adjust_size(ViewRect::new(0, 0, 300, 300)).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "fit a size to the view's constraints")
    );

    for (fault, expected) in [
        (view_fault::ON_SIZE_FALSE, ErrorKind::Refused),
        (view_fault::ON_SIZE_BAD_TRESULT, ErrorKind::Malformed),
    ] {
        let lib = lib_with_view(0);
        lib.set_view_fault(fault);
        let mut plugin = make_with(&lib, GAIN_CLASS, &host());
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        gui.set_parent(native().0).unwrap();
        let e = gui.set_size(ViewRect::new(0, 0, 10, 10)).unwrap_err();
        assert_eq!((e.kind(), call_of(&e)), (expected, "set the view's size"));
    }
}

#[test]
fn keys_carry_the_unit_the_code_and_the_modifiers() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    gui.set_parent(native().0).unwrap();
    let _ = lib.records();
    assert!(
        gui.key_down(&character("a")).unwrap(),
        "the plugin handles 'a'"
    );
    assert!(!gui.key_down(&character("b")).unwrap());
    let enter = key(Key::Named(NamedKey::Enter), Code::Enter, Modifiers::SHIFT);
    assert!(
        gui.key_up(&enter).unwrap(),
        "the plugin handles every key up"
    );
    let records = of(&lib.records(), kind::VIEW_KEY);
    assert_eq!((records[0].a, records[0].x as i64), (i64::from(b'a'), 0));
    assert_eq!(
        records[0].b,
        i64::from(b'A') - 0x30 + 128,
        "the SDK's ASCII code"
    );
    assert_eq!(
        (
            records[2].a,
            records[2].b,
            records[2].c,
            records[2].x as i64
        ),
        (0, 4, 1, 1)
    );
    let e = gui.key_down(&character("ab")).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::InvalidInput, "send the view a key")
    );
    let e = gui.key_down(&character("\u{1F600}")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(
        of(&lib.records(), kind::VIEW_KEY).is_empty(),
        "a refused key is never sent"
    );
}

#[test]
fn wheel_and_focus_reach_the_view_and_a_wheel_that_is_not_a_number_does_not() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    gui.set_parent(native().0).unwrap();
    let _ = lib.records();
    gui.focus(true);
    gui.focus(false);
    let _ = gui.wheel(2.5);
    for bad in [f32::NAN, f32::INFINITY] {
        assert_eq!(gui.wheel(bad).unwrap_err().kind(), ErrorKind::InvalidInput);
    }
    let records = lib.records();
    assert_eq!(
        of(&records, kind::VIEW_FOCUS)
            .iter()
            .map(|r| r.a)
            .collect::<Vec<_>>(),
        [1, 0]
    );
    let wheel = of(&records, kind::VIEW_WHEEL);
    assert_eq!(wheel.len(), 1);
    assert!((wheel[0].x - 2.5).abs() < 1e-6);
}

#[test]
fn the_content_scale_goes_to_a_plugin_that_has_the_interface() {
    let lib = lib_with_view(view_ext::SCALE);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let _ = lib.records();
    gui.set_scale(2.0).unwrap();
    for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert_eq!(
            gui.set_scale(bad).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    let records = of(&lib.records(), kind::VIEW_SCALE);
    assert_eq!(
        records.len(),
        1,
        "a scale that is not positive and finite is not sent"
    );
    assert!((records[0].x - 2.0).abs() < 1e-6);

    lib.set_view_fault(view_fault::SCALE_NOT_HANDLED);
    assert_eq!(
        gui.set_scale(1.5).unwrap_err().kind(),
        ErrorKind::Refused,
        "the plugin answered kResultFalse"
    );

    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    assert_eq!(
        gui.set_scale(2.0).unwrap_err().kind(),
        ErrorKind::Unsupported,
        "no IPlugViewContentScaleSupport"
    );
}

#[test]
fn the_parameter_finder_answers_an_id_or_a_refusal_and_a_bad_id_is_malformed() {
    let lib = lib_with_view(view_ext::FINDER);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        assert_eq!(gui.param_at(10, 10).unwrap().get(), 7);
        assert_eq!(gui.param_at(150, 0).unwrap().get(), 9);
        assert_eq!(
            gui.param_at(300, 0).unwrap_err().kind(),
            ErrorKind::Refused,
            "kResultFalse: the plugin gives no parameter there"
        );
    }
    lib.set_view_fault(view_fault::FINDER_ID_HIGH);
    let gui = plugin.gui().unwrap();
    let e = gui.param_at(10, 10).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "find the parameter at a point")
    );

    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    assert_eq!(
        gui.param_at(10, 10).unwrap_err().kind(),
        ErrorKind::Unsupported,
        "no IParameterFinder"
    );
}

#[test]
fn the_view_types_are_not_send() {
    trait AmbiguousIfSend<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
    trait AmbiguousIfSync<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSync<()> for T {}
    impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}
    // A bound that holds for both impls makes the call ambiguous, so this compiles only when `PluginGui` is
    // neither `Send` nor `Sync`.
    <tutti_vst3::PluginGui<'static, tutti_vst3::Inactive> as AmbiguousIfSend<_>>::check();
    <tutti_vst3::PluginGui<'static, tutti_vst3::Inactive> as AmbiguousIfSync<_>>::check();
    let _ = marker;
}

#[test]
fn size_focus_wheel_and_keys_are_not_sent_to_a_view_that_is_not_attached() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let _ = lib.records();
    let e = gui.set_size(ViewRect::new(0, 0, 10, 10)).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::InvalidInput, "set the view's size")
    );
    assert_eq!(
        gui.key_down(&character("a")).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    gui.focus(true);
    assert_eq!(gui.wheel(1.0).unwrap_err().kind(), ErrorKind::InvalidInput);
    assert!(lib.records().iter().all(|r| {
        ![
            kind::VIEW_ON_SIZE,
            kind::VIEW_KEY,
            kind::VIEW_FOCUS,
            kind::VIEW_WHEEL,
        ]
        .contains(&r.kind)
    }));
    // A view that was never attached is released without `removed`.
    gui.destroy();
    let records = lib.records();
    assert!(of(&records, kind::VIEW_REMOVED).is_empty());
    assert_eq!(of(&records, kind::VIEW_SET_FRAME).len(), 1);
}

#[test]
fn a_key_release_is_sent_as_one_and_the_plugins_answer_is_read() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    gui.set_parent(native().0).unwrap();
    let _ = lib.records();
    let up = key(
        Key::Named(NamedKey::ArrowLeft),
        Code::ArrowLeft,
        Modifiers::empty(),
    );
    assert!(gui.key_up(&up).unwrap());
    let records = of(&lib.records(), kind::VIEW_KEY);
    assert_eq!(
        (records[0].a, records[0].b, records[0].x as i64),
        (0, 11, 1),
        "no unit, the SDK's KEY_LEFT, a release"
    );
}

#[test]
fn the_scale_may_come_before_or_after_the_window() {
    let lib = lib_with_view(view_ext::SCALE);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let _ = lib.records();
    gui.set_scale(1.5).unwrap();
    gui.set_parent(native().0).unwrap();
    gui.set_scale(2.0).unwrap();
    let order: Vec<u32> = lib
        .records()
        .iter()
        .map(|r| r.kind)
        .filter(|k| [kind::VIEW_SCALE, kind::VIEW_ATTACHED].contains(k))
        .collect();
    assert_eq!(
        order,
        [kind::VIEW_SCALE, kind::VIEW_ATTACHED, kind::VIEW_SCALE]
    );
}

#[test]
fn a_platform_the_plugin_does_not_support_is_refused_before_attached() {
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::NO_PLATFORM);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let _ = lib.records();
    let e = gui.set_parent(native().0).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Unsupported, "attach the editor's view")
    );
    assert!(of(&lib.records(), kind::VIEW_ATTACHED).is_empty());
}

#[cfg(not(any(windows, target_os = "macos")))]
#[test]
fn an_xcb_window_is_embedded_and_an_xlib_id_of_zero_is_refused() {
    use tutti_vst3::raw_window_handle::{XcbWindowHandle, XlibWindowHandle};
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let zero = Window(RawWindowHandle::Xlib(XlibWindowHandle::new(0)));
    assert_eq!(
        gui.set_parent(zero).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let _ = lib.records();
    let xcb = Window(RawWindowHandle::Xcb(XcbWindowHandle::new(
        std::num::NonZeroU32::new(0x77).unwrap(),
    )));
    gui.set_parent(xcb).unwrap();
    let attached = of(&lib.records(), kind::VIEW_ATTACHED);
    assert_eq!((attached[0].a, attached[0].c), (NATIVE_INDEX, 0x77));
}

#[test]
fn a_wayland_window_is_refused_on_every_os() {
    let lib = lib_with_view(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    let mut gui = plugin.gui().unwrap();
    gui.create_editor().unwrap();
    let wayland = Window(RawWindowHandle::Wayland(
        tutti_vst3::raw_window_handle::WaylandWindowHandle::new(NonNull::dangling()),
    ));
    assert_eq!(
        gui.set_parent(wayland).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
}

/// A plugin that took the frame with `setFrame` and let it go with `setFrame(nullptr)` leaves it at the
/// owner's count: the next view arms it again, so a long session parks one frame.
#[test]
fn frames_the_plugin_released_are_reused_by_the_next_view() {
    let lib = lib_with_view(0);
    let (host, _calls) = gui_host(true);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let created = plugin.counts().parked_objects;
    for _ in 0..200 {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        gui.set_parent(native().0).unwrap();
        gui.destroy();
    }
    assert_eq!(plugin.counts().parked_objects, created + 1);
}

/// A frame the plugin still holds after `setFrame(nullptr)` is never reused: each view makes its own, the held
/// ones are parked inert (the plugin may call them from any thread). A frame it holds is never freed,
/// and so the app's `notify` function, which the frame holds, is never dropped.
#[test]
fn frames_the_plugin_keeps_are_parked_inert_and_never_freed() {
    use std::sync::Arc;
    let lib = lib_with_view(0);
    lib.set_view_fault(view_fault::KEEP_FRAME);
    let guard = Arc::new(());
    let watch = Arc::downgrade(&guard);
    let (host, calls) = gui_host(true);
    let host = host.with_notify({
        let held = Arc::clone(&guard);
        move |_| {
            let _ = &held;
        }
    });
    drop(guard);
    let module = lib.open();
    let factory = module.factory(marker());
    let mut plugin = factory
        .create_plugin(&host, &crate::fixture::class(GAIN_CLASS))
        .expect("create the plugin");
    drop(host);
    let created = plugin.counts().parked_objects;
    for round in 1..=5u64 {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        gui.set_parent(native().0).unwrap();
        gui.destroy();
        assert_eq!(
            plugin.counts().parked_objects,
            created + round,
            "a new frame for each view"
        );
        assert_eq!(
            lib.view_call(view_call::RESIZE_VIEW, 300, 200, 0).0,
            FALSE,
            "the frame the plugin kept refuses"
        );
    }
    assert!(calls.borrow().sizes.is_empty());
    drop(plugin);
    assert!(watch.upgrade().is_some(), "parked, alive");
    assert_eq!(
        lib.view_call(view_call::RESIZE_VIEW, 300, 200, 0).0,
        FALSE,
        "and inert after the plugin ended"
    );
    drop(factory);
    drop(module);
    assert!(watch.upgrade().is_some(), "held, so never freed");
    // Nor once the module is gone: the frame still answers a plugin whose library stayed loaded.
    assert_eq!(lib.view_call(view_call::RESIZE_VIEW, 300, 200, 0).0, FALSE);
}

/// A frame the plugin gave back with its view is parked when the plugin ends, and freed with the
/// module.
#[test]
fn a_frame_the_plugin_gave_back_is_freed_with_the_module() {
    use std::sync::Arc;
    let lib = lib_with_view(0);
    let guard = Arc::new(());
    let watch = Arc::downgrade(&guard);
    let (host, _calls) = gui_host(true);
    let host = host.with_notify({
        let held = Arc::clone(&guard);
        move |_| {
            let _ = &held;
        }
    });
    drop(guard);
    let module = lib.open();
    let factory = module.factory(marker());
    let mut plugin = factory
        .create_plugin(&host, &crate::fixture::class(GAIN_CLASS))
        .expect("create the plugin");
    drop(host);
    {
        let mut gui = plugin.gui().unwrap();
        gui.create_editor().unwrap();
        gui.set_parent(native().0).unwrap();
        gui.destroy();
    }
    drop(plugin);
    assert!(watch.upgrade().is_some(), "the frame is parked, alive");
    drop(factory);
    drop(module);
    assert!(watch.upgrade().is_none(), "freed with the module");
}

/// A plugin thread that holds the frame by the pointer it was given, with no count of its own, calls
/// `resizeView` while the host ends the view. Nothing lent to a plugin is freed while its module lives, so
/// every call lands on a live, inert frame (answered or refused, never freed under the thread).
#[test]
fn a_plugin_thread_calling_the_frame_while_the_view_ends_never_meets_a_freed_frame() {
    for drop_plugin_first in [false, true] {
        let lib = lib_with_view(0);
        let (host, _calls) = gui_host(true);
        let module = lib.open();
        let factory = module.factory(marker());
        let mut plugin = factory
            .create_plugin(&host, &crate::fixture::class(GAIN_CLASS))
            .expect("create the plugin");
        {
            let mut gui = plugin.gui().unwrap();
            gui.create_editor().unwrap();
            gui.set_parent(native().0).unwrap();
        }
        assert_eq!(lib.view_call(view_call::FRAME_THREAD_START, 0, 0, 0).0, OK);
        // The thread is released at a barrier, as the view ends.
        let go = std::thread::scope(|s| {
            let go = s.spawn(|| lib.view_call(view_call::FRAME_THREAD_GO, 0, 0, 0).0);
            {
                let mut gui = plugin.gui().unwrap();
                gui.destroy();
            }
            if drop_plugin_first {
                drop(plugin);
            }
            go.join().expect("the release did not panic")
        });
        assert_eq!(go, OK);
        let (answer, record) = lib.view_call(view_call::FRAME_THREAD_JOIN, 0, 0, 0);
        assert_eq!(answer, OK);
        assert!(record.c >= 1, "the thread called the frame");
        assert_eq!(
            record.x as i64, 0,
            "every answer was kResultOk or kResultFalse"
        );
        drop(factory);
        drop(module);
    }
}
