//! `clap.gui`: the plugin's window calls and their `& floating` rules, who owns the window object, and what a
//! plugin's gui requests do on the host side.

use std::num::{NonZeroIsize, NonZeroU32};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tutti_clap::{
    Changed, Embedding, ErrorKind, GuiSize, Host, HostGui, Inactive, InstanceId, Plugin, WindowApi,
    raw_window_handle::{
        AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WaylandWindowHandle,
        Win32WindowHandle, WindowHandle, XcbWindowHandle, XlibWindowHandle,
    },
};
use tutti_clap_test_plugin::ui::gui_op;
use tutti_clap_test_plugin::{Record, fault, kind, op};

use crate::fixture::{Holder, INSTRUMENT, Lib, host, make_with};
use crate::host_side::pack;

/// What the app's `HostGui` was asked, and what it does.
#[derive(Default)]
struct Calls {
    resize: Vec<(InstanceId, GuiSize)>,
    show: Vec<InstanceId>,
    hide: Vec<InstanceId>,
}

struct App {
    calls: Arc<Mutex<Calls>>,
    /// Calls the plugin's `request_show` from inside `request_resize`, and keeps the answer.
    reenter: Option<(extern "C" fn(u32, u32, i64) -> i64, Arc<AtomicI64>)>,
    panics: bool,
}

impl HostGui for App {
    fn request_resize(&mut self, plugin: InstanceId, size: GuiSize) -> bool {
        self.calls.lock().unwrap().resize.push((plugin, size));
        if let Some((call, answer)) = &self.reenter {
            answer.store(call(1, op::GUI_REQUEST_SHOW, 0), Ordering::SeqCst);
        }
        assert!(!self.panics, "the app's gui panics");
        size.width <= 1000
    }

    fn request_show(&mut self, plugin: InstanceId) -> bool {
        self.calls.lock().unwrap().show.push(plugin);
        true
    }

    fn request_hide(&mut self, plugin: InstanceId) -> bool {
        self.calls.lock().unwrap().hide.push(plugin);
        false
    }
}

fn app() -> (App, Arc<Mutex<Calls>>) {
    let calls = Arc::new(Mutex::new(Calls::default()));
    let app = App {
        calls: Arc::clone(&calls),
        reenter: None,
        panics: false,
    };
    (app, calls)
}

fn gui_plugin(lib: &Lib) -> (Plugin<Inactive>, Arc<Mutex<Calls>>) {
    let (app, calls) = app();
    (
        make_with(lib, &host().with_gui(app), INSTRUMENT, None),
        calls,
    )
}

/// The `gui` records the plugin made: its operation and the rest of the record.
fn gui_records(lib: &Lib) -> Vec<Record> {
    lib.of_kind(kind::GUI)
}

fn ops(records: &[Record]) -> Vec<i64> {
    records.iter().map(|r| r.i[0]).collect()
}

/// A window whose drop says what the plugin had done by then.
struct Window {
    raw: RawWindowHandle,
    unavailable: bool,
    on_drop: Box<dyn Fn()>,
}

impl Drop for Window {
    fn drop(&mut self) {
        (self.on_drop)();
    }
}

impl HasWindowHandle for Window {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        if self.unavailable {
            return Err(HandleError::Unavailable);
        }
        // SAFETY: the handle is a made-up value that nothing dereferences; the test plugin only records it.
        Ok(unsafe { WindowHandle::borrow_raw(self.raw) })
    }
}

fn xlib(window: u64) -> RawWindowHandle {
    RawWindowHandle::Xlib(XlibWindowHandle::new(window as _))
}

fn window(raw: RawWindowHandle) -> Window {
    Window {
        raw,
        unavailable: false,
        on_drop: Box::new(|| {}),
    }
}

/// What the plugin had done when a window dropped: `(name, destroys, set_parents, set_transients)`.
type DropLog = Arc<Mutex<Vec<(&'static str, u32, u32, u32)>>>;

fn observed(lib: &Lib, log: &DropLog, name: &'static str, raw: RawWindowHandle) -> Window {
    let count = lib.gui_count_fn();
    let log = Arc::clone(log);
    Window {
        raw,
        unavailable: false,
        on_drop: Box::new(move || {
            log.lock()
                .unwrap()
                .push((name, count(0), count(1), count(2)));
        }),
    }
}

pub(crate) fn embedded(plugin: &mut Plugin<Inactive>) {
    plugin
        .gui()
        .unwrap()
        .create(Some(WindowApi::X11), Embedding::Embedded)
        .unwrap();
}

fn floating(plugin: &mut Plugin<Inactive>) {
    plugin
        .gui()
        .unwrap()
        .create(None, Embedding::Floating)
        .unwrap();
}

#[test]
fn an_embedded_gui_forwards_each_call_with_its_arguments() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut gui = plugin.gui().unwrap();
    assert!(
        gui.is_api_supported(WindowApi::X11, Embedding::Embedded)
            .unwrap()
    );
    assert!(
        !gui.is_api_supported(WindowApi::Wayland, Embedding::Embedded)
            .unwrap()
    );
    assert!(
        gui.is_api_supported(WindowApi::Wayland, Embedding::Floating)
            .unwrap()
    );
    assert_eq!(
        gui.is_api_supported(WindowApi::from("a\0b"), Embedding::Floating)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        gui.preferred_api(),
        Some((WindowApi::X11, Embedding::Embedded))
    );
    gui.create(Some(WindowApi::X11), Embedding::Embedded)
        .unwrap();
    assert_eq!(gui.size(), Some(GuiSize::new(640, 480)));
    gui.set_scale(1.5).unwrap();
    assert_eq!(
        gui.set_scale(3.0).unwrap_err().kind(),
        ErrorKind::Refused,
        "the plugin ignored it, which CLAP allows"
    );
    for scale in [f64::NAN, 0.0, -1.0, f64::INFINITY] {
        let error = gui.set_scale(scale).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidInput, "{scale}");
        assert_eq!(
            error.reason(),
            "set the gui scale: the scale is not a positive finite number"
        );
    }
    assert!(gui.can_resize().unwrap());
    let hints = gui.resize_hints().unwrap();
    assert_eq!(
        (
            hints.can_resize_horizontally,
            hints.can_resize_vertically,
            hints.preserve_aspect_ratio,
            hints.aspect_ratio_width,
            hints.aspect_ratio_height
        ),
        (true, false, true, 16, 9)
    );
    assert_eq!(
        gui.adjust_size(GuiSize::new(803, 605)).unwrap(),
        GuiSize::new(800, 600)
    );
    assert_eq!(
        gui.adjust_size(GuiSize::new(7, 5)).unwrap_err().kind(),
        ErrorKind::Refused,
        "the plugin could not adjust it"
    );
    gui.set_size(GuiSize::new(800, 600)).unwrap();
    assert_eq!(gui.size(), Some(GuiSize::new(800, 600)));
    assert_eq!(
        gui.set_size(GuiSize::new(0, 600)).unwrap_err().kind(),
        ErrorKind::Refused
    );
    gui.show().unwrap();
    gui.hide().unwrap();
    let records = gui_records(&lib);
    // `NaN` and `0.0` never reached the plugin.
    let scales: Vec<f64> = records
        .iter()
        .filter(|r| r.i[0] == gui_op::SET_SCALE)
        .map(|r| r.f[0])
        .collect();
    assert_eq!(scales, [1.5, 3.0]);
    let create = records.iter().find(|r| r.i[0] == gui_op::CREATE).unwrap();
    assert_eq!((create.i[1], create.i[2]), (pack(b"x11"), 0));
    let adjusts: Vec<(i64, i64)> = records
        .iter()
        .filter(|r| r.i[0] == gui_op::ADJUST_SIZE)
        .map(|r| (r.i[1], r.i[2]))
        .collect();
    assert_eq!(adjusts, [(803, 605), (7, 5)]);
}

#[test]
fn a_floating_gui_refuses_the_embedded_only_calls_before_the_plugin_sees_them() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    floating(&mut plugin);
    let mut gui = plugin.gui().unwrap();
    let invalid = |e: tutti_clap::Error| e.kind();
    assert_eq!(
        gui.can_resize().map_err(invalid),
        Err(ErrorKind::InvalidInput)
    );
    assert_eq!(
        gui.resize_hints().map_err(invalid),
        Err(ErrorKind::InvalidInput)
    );
    assert_eq!(
        gui.adjust_size(GuiSize::new(9, 9)).map_err(invalid),
        Err(ErrorKind::InvalidInput)
    );
    assert_eq!(
        gui.set_size(GuiSize::new(9, 9)).map_err(invalid),
        Err(ErrorKind::InvalidInput)
    );
    assert_eq!(
        gui.set_parent(window(xlib(5))).map_err(invalid),
        Err(ErrorKind::InvalidInput)
    );
    gui.set_transient(window(xlib(6))).unwrap();
    gui.suggest_title("Editor").unwrap();
    assert_eq!(
        gui.suggest_title("a\0b").map_err(invalid),
        Err(ErrorKind::InvalidInput)
    );
    let records = gui_records(&lib);
    assert_eq!(
        ops(&records),
        [gui_op::CREATE, gui_op::SET_TRANSIENT, gui_op::SUGGEST_TITLE],
        "no `& !floating` call reached the plugin"
    );
    assert_eq!(records[1].i[2], 6, "the window's handle");
    assert_eq!(records[2].i[1], pack(b"Editor"));
    let create = &records[0];
    assert_eq!(create.i[1], -1, "a floating gui is created with no api");
    assert_eq!(create.i[2], 1);
}

#[test]
fn an_embedded_gui_refuses_the_floating_only_calls() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let mut gui = plugin.gui().unwrap();
    assert_eq!(
        gui.set_transient(window(xlib(6))).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        gui.suggest_title("x").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(ops(&gui_records(&lib)), [gui_op::CREATE]);
}

#[test]
fn a_call_before_create_is_refused_and_create_checks_its_arguments() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut gui = plugin.gui().unwrap();
    assert_eq!(gui.size(), None);
    assert_eq!(
        gui.set_scale(1.0).unwrap_err().kind(),
        ErrorKind::InvalidInput,
        "no gui exists"
    );
    assert_eq!(gui.show().unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(gui.hide().unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(
        gui.can_resize().unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    gui.destroy();
    assert_eq!(
        gui.create(None, Embedding::Embedded).unwrap_err().kind(),
        ErrorKind::InvalidInput,
        "an embedded window needs an api"
    );
    assert_eq!(
        gui.create(Some(WindowApi::from("x\0")), Embedding::Floating)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        gui.create(Some(WindowApi::from("nope")), Embedding::Floating)
            .unwrap_err()
            .kind(),
        ErrorKind::Refused,
        "the plugin refused"
    );
    assert!(gui_records(&lib).iter().all(|r| r.i[0] == gui_op::CREATE));
    gui.create(Some(WindowApi::X11), Embedding::Embedded)
        .unwrap();
    assert_eq!(
        gui.create(Some(WindowApi::X11), Embedding::Embedded)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput,
        "a gui exists already"
    );
}

#[test]
fn a_plugin_that_refuses_show_and_hide_is_an_error() {
    let lib = Lib::plain();
    lib.set_fault(fault::GUI_REFUSES);
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let mut gui = plugin.gui().unwrap();
    assert_eq!(gui.show().unwrap_err().kind(), ErrorKind::Refused);
    assert_eq!(gui.hide().unwrap_err().kind(), ErrorKind::Refused);
}

#[test]
fn a_window_handle_becomes_the_clap_window_of_its_api() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let nonnull = NonNull::new(0x1000 as *mut std::ffi::c_void).unwrap();
    let handles = [
        (WindowApi::X11, xlib(0x42), b"x11".as_slice(), 0x42),
        (
            WindowApi::X11,
            RawWindowHandle::Xcb(XcbWindowHandle::new(NonZeroU32::new(7).unwrap())),
            b"x11".as_slice(),
            7,
        ),
        (
            WindowApi::Win32,
            RawWindowHandle::Win32(Win32WindowHandle::new(NonZeroIsize::new(0x2000).unwrap())),
            b"win32".as_slice(),
            0x2000,
        ),
        (
            WindowApi::Cocoa,
            RawWindowHandle::AppKit(AppKitWindowHandle::new(nonnull)),
            b"cocoa".as_slice(),
            0x1000,
        ),
    ];
    for (created, raw, api, handle) in handles {
        let mut gui = plugin.gui().unwrap();
        gui.destroy();
        gui.create(Some(created), Embedding::Embedded).unwrap();
        let _ = gui_records(&lib);
        gui.set_parent(window(raw)).unwrap();
        let records = gui_records(&lib);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].i[0], gui_op::SET_PARENT);
        assert_eq!(records[0].i[1], pack(api));
        assert_eq!(records[0].i[2], handle);
    }
}

#[test]
fn a_window_of_another_api_than_the_guis_is_refused_before_the_plugin() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let _ = gui_records(&lib);
    let win32 = RawWindowHandle::Win32(Win32WindowHandle::new(NonZeroIsize::new(0x2000).unwrap()));
    assert_eq!(
        plugin
            .gui()
            .unwrap()
            .set_parent(window(win32))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert!(gui_records(&lib).is_empty());
    // A floating gui created with no api takes any.
    let other = Lib::plain();
    let mut floating_plugin = make_with(&other, &host(), INSTRUMENT, None);
    floating(&mut floating_plugin);
    floating_plugin
        .gui()
        .unwrap()
        .set_transient(window(win32))
        .unwrap();
    // One created for an api takes only that one.
    let third = Lib::plain();
    let mut named = make_with(&third, &host(), INSTRUMENT, None);
    named
        .gui()
        .unwrap()
        .create(Some(WindowApi::X11), Embedding::Floating)
        .unwrap();
    assert_eq!(
        named
            .gui()
            .unwrap()
            .set_transient(window(win32))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn an_xlib_window_of_zero_is_refused() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let _ = gui_records(&lib);
    assert_eq!(
        plugin
            .gui()
            .unwrap()
            .set_parent(window(xlib(0)))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert!(gui_records(&lib).is_empty());
}

#[test]
fn set_scale_is_not_called_on_a_cocoa_or_uikit_gui() {
    for api in [WindowApi::Cocoa, WindowApi::UiKit, WindowApi::X11] {
        let lib = Lib::plain();
        let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
        let mut gui = plugin.gui().unwrap();
        gui.create(Some(api.clone()), Embedding::Embedded).unwrap();
        let _ = gui_records(&lib);
        let applied = gui.set_scale(1.5).is_ok();
        let called = gui_records(&lib)
            .iter()
            .any(|r| r.i[0] == gui_op::SET_SCALE);
        assert_eq!(
            (applied, called),
            (api == WindowApi::X11, api == WindowApi::X11),
            "{api:?}"
        );
    }
}

#[test]
fn resize_hints_changed_on_a_floating_gui_is_ignored() {
    let lib = Lib::plain();
    let (mut plugin, _calls) = gui_plugin(&lib);
    floating(&mut plugin);
    lib.host_call(1, op::GUI_RESIZE_HINTS_CHANGED, 0);
    assert_eq!(plugin.take_notices().changed, Changed::empty());
    plugin.gui().unwrap().destroy();
    embedded(&mut plugin);
    lib.host_call(1, op::GUI_RESIZE_HINTS_CHANGED, 0);
    assert_eq!(plugin.take_notices().changed, Changed::GUI_RESIZE_HINTS);
}

#[test]
fn a_wayland_window_is_refused_before_the_plugin_and_dropped() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let dropped = Arc::new(AtomicUsize::new(0));
    let wayland = || {
        let seen = Arc::clone(&dropped);
        Window {
            raw: RawWindowHandle::Wayland(WaylandWindowHandle::new(
                NonNull::new(0x1000 as *mut std::ffi::c_void).unwrap(),
            )),
            unavailable: false,
            on_drop: Box::new(move || {
                seen.fetch_add(1, Ordering::SeqCst);
            }),
        }
    };
    let mut gui = plugin.gui().unwrap();
    assert_eq!(
        gui.set_parent(wayland()).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
    // `set_transient` refuses it too: no member of `clap_window` carries it.
    let other = Lib::plain();
    let mut floating_plugin = make_with(&other, &host(), INSTRUMENT, None);
    floating(&mut floating_plugin);
    assert_eq!(
        floating_plugin
            .gui()
            .unwrap()
            .set_transient(wayland())
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(dropped.load(Ordering::SeqCst), 2);
    assert!(!ops(&gui_records(&lib)).contains(&gui_op::SET_PARENT));
    assert!(!ops(&gui_records(&other)).contains(&gui_op::SET_TRANSIENT));
}

#[test]
fn a_window_that_gives_no_handle_is_refused_with_its_error() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let mut gui = plugin.gui().unwrap();
    let mut bad = window(xlib(1));
    bad.unavailable = true;
    let error = gui.set_parent(bad).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(std::error::Error::source(&error).is_some());
}

#[test]
fn the_window_drops_only_after_the_plugins_destroy_or_the_next_parent_returned() {
    let lib = Lib::plain();
    let log: DropLog = DropLog::default();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    let mut gui = plugin.gui().unwrap();
    gui.set_parent(observed(&lib, &log, "a", xlib(1))).unwrap();
    assert!(
        log.lock().unwrap().is_empty(),
        "the plugin holds `a`'s handle"
    );
    // A refused window keeps the first: the refused one drops after the call that refused it returned.
    gui.set_parent(observed(&lib, &log, "bad", xlib(0xBAD)))
        .unwrap_err();
    assert_eq!(*log.lock().unwrap(), [("bad", 0, 2, 0)]);
    // A second parent replaces the first, which drops after the plugin's second call returned.
    gui.set_parent(observed(&lib, &log, "b", xlib(2))).unwrap();
    assert_eq!(log.lock().unwrap()[1], ("a", 0, 3, 0));
    assert_eq!(log.lock().unwrap().len(), 2, "`b` is still held");
    gui.destroy();
    assert_eq!(
        log.lock().unwrap()[2],
        ("b", 1, 3, 0),
        "dropped after the plugin's destroy returned"
    );
    // After a destroy there is nothing to destroy again.
    gui.destroy();
    assert_eq!(lib.gui_count_fn()(0), 1);
}

#[test]
fn dropping_the_plugin_destroys_the_gui_first_and_then_drops_the_window() {
    let lib = Lib::plain();
    let log: DropLog = DropLog::default();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    plugin
        .gui()
        .unwrap()
        .set_parent(observed(&lib, &log, "w", xlib(1)))
        .unwrap();
    let (plugin, _processor) = crate::fixture::activate(plugin);
    let _ = lib.records();
    drop(plugin);
    let order: Vec<u32> = lib
        .records()
        .iter()
        .filter(|r| {
            r.kind == kind::DEACTIVATE
                || r.kind == kind::DESTROY
                || (r.kind == kind::GUI && r.i[0] == gui_op::DESTROY)
        })
        .map(|r| if r.kind == kind::GUI { 0 } else { r.kind })
        .collect();
    assert_eq!(
        order,
        [0, kind::DEACTIVATE, kind::DESTROY],
        "CLAP's order: the gui, the activation, the plugin"
    );
    assert_eq!(
        *log.lock().unwrap(),
        [("w", 1, 1, 0)],
        "the window outlived the plugin's destroy of the gui"
    );
}

#[test]
fn a_close_that_fails_keeps_the_gui() {
    let lib = Lib::plain();
    let log: DropLog = DropLog::default();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    embedded(&mut plugin);
    plugin
        .gui()
        .unwrap()
        .set_parent(observed(&lib, &log, "w", xlib(1)))
        .unwrap();
    let (plugin, processor) = crate::fixture::activate(plugin);
    let holder = Holder::hold(processor);
    let plugin = plugin.close().expect_err("the role is held").into_inner();
    assert_eq!(lib.gui_count_fn()(0), 0, "the plugin was not touched");
    assert!(log.lock().unwrap().is_empty());
    let _processor = holder.release();
    plugin.close().expect("the role is free");
    assert_eq!(lib.gui_count_fn()(0), 1);
    assert_eq!(*log.lock().unwrap(), [("w", 1, 1, 0)]);
}

#[test]
fn a_plugin_without_a_gui_has_no_view() {
    let lib = Lib::plain();
    lib.set_exts(
        tutti_clap_test_plugin::ext::ALL & !tutti_clap_test_plugin::ext::GUI,
        0,
    );
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    assert!(plugin.gui().is_none());
}

// ---- the host's side -------------------------------------------------------------------------------

#[test]
fn a_resize_request_on_the_main_thread_reaches_the_trait_with_its_answer() {
    let lib = Lib::plain();
    let (plugin, calls) = gui_plugin(&lib);
    let size = |w: i64, h: i64| (w << 32) | h;
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_RESIZE, size(800, 600)), 1);
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_RESIZE, size(2000, 600)), 0);
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_SHOW, 0), 1);
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_HIDE, 0), 0);
    let calls = calls.lock().unwrap();
    let id = plugin.id();
    assert_eq!(
        calls.resize,
        [(id, GuiSize::new(800, 600)), (id, GuiSize::new(2000, 600))]
    );
    assert_eq!(
        (calls.show.as_slice(), calls.hide.as_slice()),
        (&[id][..], &[id][..])
    );
    let notices = plugin.take_notices();
    assert_eq!(notices.gui.resize, None, "the trait has the size");
    assert_eq!(
        notices.gui.visible,
        Some(true),
        "the show was accepted and the hide was not"
    );
}

#[test]
fn destroying_the_gui_forgets_what_was_said_of_it() {
    let lib = Lib::plain();
    let (mut plugin, _calls) = gui_plugin(&lib);
    let mut gui = plugin.gui().unwrap();
    assert!(!gui.is_created());
    gui.create(Some(WindowApi::X11), Embedding::Embedded)
        .unwrap();
    assert!(gui.is_created());
    lib.host_call(1, op::GUI_CLOSED, 1);
    lib.host_call_elsewhere(op::GUI_REQUEST_RESIZE, (640 << 32) | 360);
    lib.host_call_elsewhere(op::GUI_REQUEST_SHOW, 0);
    gui.destroy();
    assert!(!gui.is_created());
    gui.create(Some(WindowApi::X11), Embedding::Embedded)
        .unwrap();
    let said = plugin.take_notices().gui;
    assert_eq!((said.closed, said.resize), (None, None));
    assert_eq!(said.visible, Some(true), "a request to show outlives a gui");
}

#[test]
fn a_host_without_the_trait_does_not_offer_the_extension() {
    let lib = Lib::plain();
    let _plugin = make_with(&lib, &host(), INSTRUMENT, None);
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_SHOW, 0), -1);
    assert_eq!(lib.host_call(1, op::GUI_CLOSED, 0), -1);
}

#[test]
fn a_request_made_while_the_trait_runs_answers_false_without_calling_it_again() {
    let lib = Lib::plain();
    let (mut app, calls) = app();
    let answer = Arc::new(AtomicI64::new(-5));
    app.reenter = Some((lib.host_call_fn(), Arc::clone(&answer)));
    let plugin = make_with(&lib, &host().with_gui(app), INSTRUMENT, None);
    assert_eq!(
        lib.host_call(1, op::GUI_REQUEST_RESIZE, (100 << 32) | 100),
        1,
        "the outer call completes"
    );
    assert_eq!(
        answer.load(Ordering::SeqCst),
        0,
        "the nested request is refused"
    );
    let calls = calls.lock().unwrap();
    assert_eq!(calls.resize.len(), 1);
    assert!(calls.show.is_empty(), "the trait was not entered twice");
    assert_eq!(plugin.counts().panics, 0);
}

#[test]
fn a_panic_in_the_trait_answers_false_and_is_counted() {
    let lib = Lib::plain();
    let (mut app, _calls) = app();
    app.panics = true;
    let plugin = make_with(&lib, &host().with_gui(app), INSTRUMENT, None);
    std::panic::set_hook(Box::new(|_| {}));
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_RESIZE, (1 << 32) | 1), 0);
    let _ = std::panic::take_hook();
    assert_eq!(plugin.counts().panics, 1);
    // The trait is usable again: the panic did not leave it borrowed.
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_SHOW, 0), 1);
}

#[test]
fn requests_off_the_main_thread_are_recorded_acknowledged_and_never_reach_the_trait() {
    let lib = Lib::plain();
    let woken = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&woken);
    let (app, calls) = app();
    let host = host().with_gui(app).with_notify(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    assert_eq!(
        lib.host_call_elsewhere(op::GUI_REQUEST_RESIZE, (2000 << 32) | 300),
        1,
        "gui.h: off the main thread the host only acknowledges"
    );
    assert_eq!(
        lib.host_call_elsewhere(op::GUI_REQUEST_RESIZE, (640 << 32) | 360),
        1
    );
    assert_eq!(lib.host_call_elsewhere(op::GUI_REQUEST_SHOW, 0), 1);
    assert_eq!(
        lib.host_call_elsewhere(op::GUI_REQUEST_HIDE, 0),
        1,
        "the binding's own choice"
    );
    assert_eq!(
        woken.load(Ordering::SeqCst),
        1,
        "one wake for the whole take"
    );
    assert!(calls.lock().unwrap().resize.is_empty());
    let gui = plugin.take_notices().gui;
    assert_eq!(
        gui.resize,
        Some(GuiSize::new(640, 360)),
        "the last request wins"
    );
    assert_eq!(gui.visible, Some(false), "the last of show and hide wins");
    assert_eq!(gui.closed, None);
    assert_eq!(
        plugin.take_notices().gui,
        Default::default(),
        "a take clears it"
    );
    lib.host_call_elsewhere(op::GUI_REQUEST_SHOW, 0);
    assert_eq!(plugin.take_notices().gui.visible, Some(true));
    assert_eq!(woken.load(Ordering::SeqCst), 2, "a take re-arms the wake");
}

#[test]
fn a_size_a_notice_cannot_hold_is_refused_off_the_main_thread() {
    let lib = Lib::plain();
    let (plugin, _calls) = gui_plugin(&lib);
    let huge = (i64::from(u32::MAX) << 32) | 5;
    assert_eq!(lib.host_call_elsewhere(op::GUI_REQUEST_RESIZE, huge), 0);
    assert_eq!(plugin.take_notices().gui.resize, None);
    let edge = (i64::from(i32::MAX) << 32) | i64::from(i32::MAX);
    assert_eq!(lib.host_call_elsewhere(op::GUI_REQUEST_RESIZE, edge), 1);
    assert_eq!(
        plugin.take_notices().gui.resize,
        Some(GuiSize::new(i32::MAX as u32, i32::MAX as u32)),
        "a size is never torn"
    );
    // A zero size is a size, not "none".
    assert_eq!(lib.host_call_elsewhere(op::GUI_REQUEST_RESIZE, 0), 1);
    assert_eq!(plugin.take_notices().gui.resize, Some(GuiSize::new(0, 0)));
}

#[test]
fn a_floating_gui_refuses_resize_requests_unrecorded_and_without_the_trait() {
    let lib = Lib::plain();
    let (mut plugin, calls) = gui_plugin(&lib);
    floating(&mut plugin);
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_RESIZE, (10 << 32) | 10), 0);
    assert_eq!(
        lib.host_call_elsewhere(op::GUI_REQUEST_RESIZE, (10 << 32) | 10),
        0
    );
    assert!(calls.lock().unwrap().resize.is_empty());
    assert_eq!(plugin.take_notices().gui.resize, None);
    // Show and hide are `[thread-safe]` without the `!floating`.
    assert_eq!(lib.host_call(1, op::GUI_REQUEST_SHOW, 0), 1);
    plugin.gui().unwrap().destroy();
    assert_eq!(
        lib.host_call(1, op::GUI_REQUEST_RESIZE, (10 << 32) | 10),
        1,
        "after destroy the gui is not floating any more"
    );
}

#[test]
fn a_resize_request_from_inside_create_sees_the_embedding_being_created() {
    let lib = Lib::plain();
    lib.set_fault(fault::GUI_RESIZE_IN_CREATE);
    let (mut plugin, calls) = gui_plugin(&lib);
    embedded(&mut plugin);
    plugin.gui().unwrap().destroy();
    floating(&mut plugin);
    let answers: Vec<i64> = gui_records(&lib)
        .iter()
        .filter(|r| r.i[0] == gui_op::CREATE)
        .map(|r| r.i[5])
        .collect();
    assert_eq!(answers, [1, 0], "embedded: the trait; floating: refused");
    assert_eq!(calls.lock().unwrap().resize.len(), 1);
}

#[test]
fn resize_hints_changed_and_closed_are_levels_from_any_thread() {
    let lib = Lib::plain();
    let woken = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&woken);
    let (app, _calls) = app();
    let host: Host = host().with_gui(app).with_notify(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    lib.host_call(1, op::GUI_RESIZE_HINTS_CHANGED, 0);
    lib.host_call(1, op::GUI_CLOSED, 0);
    let notices = plugin.take_notices();
    assert_eq!(notices.changed, Changed::GUI_RESIZE_HINTS);
    assert_eq!(notices.gui.closed.map(|c| c.was_destroyed), Some(false));
    assert_eq!(
        woken.load(Ordering::SeqCst),
        0,
        "the main thread is not woken"
    );
    lib.host_call_elsewhere(op::GUI_CLOSED, 0);
    lib.host_call_elsewhere(op::GUI_CLOSED, 1);
    lib.host_call_elsewhere(op::GUI_CLOSED, 0);
    assert_eq!(woken.load(Ordering::SeqCst), 1);
    assert_eq!(
        plugin.take_notices().gui.closed.map(|c| c.was_destroyed),
        Some(true),
        "a destroyed gui wins over a later close"
    );
    assert_eq!(plugin.take_notices().gui.closed, None);
}

#[cfg(not(feature = "unstable-drafts"))]
#[test]
fn the_webview_api_is_a_name_and_a_gui_for_it_needs_the_drafts() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host(), INSTRUMENT, None);
    let mut gui = plugin.gui().unwrap();
    assert_eq!(WindowApi::from("webview"), WindowApi::Webview);
    let error = gui
        .create(Some(WindowApi::Webview), Embedding::Embedded)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert!(
        error.reason().contains("needs unstable-drafts"),
        "{}",
        error
    );
}
