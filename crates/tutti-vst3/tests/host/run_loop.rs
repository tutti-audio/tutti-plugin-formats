//! The Linux run loop: the timers and descriptors a plugin registers, driven by the app.

use std::os::fd::RawFd;
use std::time::Duration;

use tutti_vst3::ErrorKind;
use tutti_vst3::ext::gui::ViewType;
use tutti_vst3::host::{Changed, Host, HostExtensions};
use tutti_vst3_test_plugin::{GAIN_CLASS, kind, view_call, view_ext, view_fault};
use web_time::Instant;

use crate::fixture::{Lib, host, make_with};
use tutti_vst3_sys::Steinberg::{
    kInvalidArgument as INVALID_ARGUMENT, kNotImplemented as NOT_IMPLEMENTED,
    kResultFalse as FALSE, kResultOk as OK,
};

const FRAME: i64 = 0;
const CONTEXT: i64 = 1;

fn window() -> impl tutti_vst3::raw_window_handle::HasWindowHandle + 'static {
    use tutti_vst3::raw_window_handle::{
        HandleError, HasWindowHandle, RawWindowHandle, WindowHandle, XlibWindowHandle,
    };
    struct Window;
    impl HasWindowHandle for Window {
        fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
            // SAFETY: a number nothing dereferences.
            Ok(unsafe {
                WindowHandle::borrow_raw(RawWindowHandle::Xlib(XlibWindowHandle::new(0x4200)))
            })
        }
    }
    Window
}

fn offered() -> Host {
    host().offer(HostExtensions::RUN_LOOP)
}

fn lib() -> Lib {
    let lib = Lib::new();
    lib.set_view_exts(view_ext::VIEW);
    lib
}

fn register_timer(lib: &Lib, ms: i64, source: i64, slot: i64) -> i32 {
    lib.view_call(view_call::RL_REGISTER_TIMER, ms, source, slot)
        .0
}

fn called(lib: &Lib, k: u32) -> Vec<i64> {
    lib.of_kind(k).iter().map(|r| r.a).collect()
}

#[test]
fn a_run_loop_that_is_not_offered_answers_not_implemented_and_keeps_nothing() {
    let lib = lib();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host());
    assert_eq!(register_timer(&lib, 50, CONTEXT, 0), NOT_IMPLEMENTED);
    let fd = lib.view_call(view_call::RL_REGISTER_FD, 0, CONTEXT, 0);
    assert_eq!(fd.0, NOT_IMPLEMENTED);
    let run_loop = plugin.run_loop();
    assert!(run_loop.timers().is_empty());
    assert!(run_loop.fds().is_empty());
    assert_eq!(run_loop.deadline(), None);
}

#[test]
fn a_timer_registers_runs_once_per_poll_and_unregisters() {
    let lib = lib();
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    let t0 = Instant::now();
    assert_eq!(register_timer(&lib, 100, CONTEXT, 0), OK);
    assert!(plugin.take_notices().changed.contains(Changed::TIMERS));
    {
        let mut run_loop = plugin.run_loop();
        let timers = run_loop.timers();
        let all: Vec<_> = timers.iter().collect();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].period, Duration::from_millis(100));
        assert!(all[0].next_due >= t0 + Duration::from_millis(100));
        drop(timers);
        assert_eq!(
            run_loop.deadline(),
            Some(run_loop.timers().iter().next().unwrap().next_due)
        );
        assert_eq!(
            run_loop.poll(t0 + Duration::from_millis(99)),
            0,
            "not due yet"
        );
        let late = t0 + Duration::from_secs(10);
        assert_eq!(run_loop.poll(late), 1);
        assert_eq!(
            run_loop.poll(late + Duration::from_millis(50)),
            0,
            "next due is now plus the period"
        );
        assert_eq!(run_loop.poll(late + Duration::from_millis(100)), 1);
        assert_eq!(
            run_loop.poll(late + Duration::from_secs(60)),
            1,
            "a late loop gets one call, not a burst"
        );
    }
    assert_eq!(called(&lib, kind::VIEW_TIMER), [0, 0, 0]);
    assert_eq!(
        lib.view_call(view_call::RL_UNREGISTER_TIMER, 0, CONTEXT, 0)
            .0,
        OK
    );
    assert!(plugin.take_notices().changed.contains(Changed::TIMERS));
    assert_eq!(
        lib.view_call(view_call::RL_UNREGISTER_TIMER, 0, CONTEXT, 0)
            .0,
        FALSE,
        "not registered"
    );
    let run_loop = plugin.run_loop();
    assert!(run_loop.timers().is_empty());
    assert_eq!(run_loop.deadline(), None);
}

#[test]
fn registering_the_same_handler_again_replaces_its_period_and_a_zero_period_is_invalid() {
    let lib = lib();
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    assert_eq!(register_timer(&lib, 100, CONTEXT, 0), OK);
    assert_eq!(register_timer(&lib, 40, CONTEXT, 0), OK);
    assert_eq!(register_timer(&lib, 0, CONTEXT, 1), INVALID_ARGUMENT);
    let run_loop = plugin.run_loop();
    let timers: Vec<_> = run_loop.timers().iter().collect();
    assert_eq!(timers.len(), 1);
    assert_eq!(timers[0].period, Duration::from_millis(40));
}

#[test]
fn a_timer_of_the_frame_ends_with_the_view_and_its_handlers_are_released() {
    let lib = lib();
    lib.set_view_fault(view_fault::RL_KEEP_ON_REMOVED | view_fault::KEEP_FRAME);
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    let before = lib.counts().view_objects_alive;
    {
        let mut gui = plugin.gui().unwrap();
        assert!(gui.create(ViewType::Editor).unwrap());
        // `removed` is only called on an attached view, and it is what drops the plugin's own references.
        gui.set_parent(window()).unwrap();
        assert_eq!(register_timer(&lib, 30, FRAME, 0), OK);
        assert_eq!(lib.view_call(view_call::RL_REGISTER_FD, 0, FRAME, 1).0, OK);
        assert!(lib.view_call(view_call::RL_QUERY, 0, FRAME, 0).0 == OK);
    }
    assert_eq!(plugin.run_loop().timers().len(), 1);
    assert_eq!(plugin.run_loop().fds().len(), 1);
    let _ = plugin.take_notices();
    plugin.gui().unwrap().destroy();
    assert!(
        plugin.run_loop().timers().is_empty(),
        "the view's timers end with it"
    );
    assert!(plugin.run_loop().fds().is_empty());
    let changed = plugin.take_notices().changed;
    assert!(changed.contains(Changed::TIMERS | Changed::FDS));
    assert_eq!(
        lib.counts().view_objects_alive,
        before,
        "the host released its references"
    );
    assert_eq!(
        lib.view_call(view_call::RL_REGISTER_TIMER, 30, FRAME, 0).0,
        FALSE,
        "the frame is inert after the view ends"
    );
}

#[test]
fn a_timer_registered_through_the_host_context_outlives_a_view_and_ends_with_the_plugin() {
    let lib = lib();
    lib.set_view_fault(view_fault::RL_KEEP_ON_REMOVED | view_fault::KEEP_FRAME);
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    let before = lib.counts().view_objects_alive;
    assert_eq!(register_timer(&lib, 30, CONTEXT, 0), OK);
    {
        let mut gui = plugin.gui().unwrap();
        assert!(gui.create(ViewType::Editor).unwrap());
        gui.set_parent(window()).unwrap();
        assert_eq!(register_timer(&lib, 40, FRAME, 1), OK);
    }
    assert_eq!(plugin.run_loop().timers().len(), 2);
    plugin.gui().unwrap().destroy();
    assert_eq!(
        plugin.run_loop().timers().len(),
        1,
        "the view's timer ends with it; the context's stays"
    );
    assert!(
        lib.counts().view_objects_alive > before,
        "the host still holds the context's handler"
    );
    drop(plugin);
    assert_eq!(
        lib.counts().view_objects_alive,
        before,
        "the plugin's end released the rest"
    );
}

#[test]
fn a_descriptor_is_reported_ready_to_the_handlers_registered_for_it() {
    let lib = lib();
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    let (answer, record) = lib.view_call(view_call::RL_REGISTER_FD, 0, CONTEXT, 0);
    assert_eq!(answer, OK);
    let fd = record.x as RawFd;
    assert!(plugin.take_notices().changed.contains(Changed::FDS));
    assert_eq!(lib.view_call(view_call::RL_FD_WRITE, 0, 0, 0).0, OK);
    let mut run_loop = plugin.run_loop();
    assert_eq!(run_loop.fds().iter().collect::<Vec<_>>(), [fd]);
    assert_eq!(run_loop.fd_ready(fd + 1000), 0);
    assert_eq!(run_loop.fd_ready(fd), 1);
    let records = lib.of_kind(kind::VIEW_FD);
    assert_eq!(records.len(), 1);
    assert_eq!(
        (records[0].a, records[0].b, records[0].c),
        (0, i64::from(fd), 1)
    );
    assert_eq!(
        lib.view_call(view_call::RL_UNREGISTER_FD, 0, CONTEXT, 0).0,
        OK
    );
    assert!(plugin.run_loop().fds().is_empty());
    assert_eq!(
        lib.view_call(view_call::RL_UNREGISTER_FD, 0, CONTEXT, 0).0,
        FALSE
    );
}

#[test]
fn a_handler_may_unregister_itself_or_another_from_inside_its_callback() {
    let late = Instant::now() + Duration::from_secs(10);

    // Its own timer: the pass ends and the table is empty.
    let lib = lib();
    lib.set_view_fault(view_fault::RL_TIMER_UNREGISTER_SELF);
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    assert_eq!(register_timer(&lib, 10, CONTEXT, 0), OK);
    assert_eq!(plugin.run_loop().poll(late), 1);
    assert!(plugin.run_loop().timers().is_empty());
    assert_eq!(
        plugin.counts().busy_calls,
        0,
        "no table was held across the callback"
    );

    // Another's timer: the second handler is not called in the pass that removed it.
    let lib = lib_with_fault(view_fault::RL_TIMER_UNREGISTER_OTHER);
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    assert_eq!(register_timer(&lib, 10, CONTEXT, 0), OK);
    assert_eq!(register_timer(&lib, 10, CONTEXT, 1), OK);
    assert_eq!(plugin.run_loop().poll(late), 1);
    assert_eq!(called(&lib, kind::VIEW_TIMER), [0]);
    assert_eq!(plugin.run_loop().timers().len(), 1);

    // A descriptor handler that unregisters timers.
    let lib = lib_with_fault(view_fault::RL_FD_UNREGISTER_TIMERS);
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    assert_eq!(register_timer(&lib, 10, CONTEXT, 0), OK);
    assert_eq!(register_timer(&lib, 10, CONTEXT, 1), OK);
    let fd = lib.view_call(view_call::RL_REGISTER_FD, 0, CONTEXT, 0).1.x as RawFd;
    assert_eq!(lib.view_call(view_call::RL_FD_WRITE, 0, 0, 0).0, OK);
    assert_eq!(plugin.run_loop().fd_ready(fd), 1);
    assert!(plugin.run_loop().timers().is_empty());

    // A timer that registers another: the new one is not called in this pass.
    let lib = lib_with_fault(view_fault::RL_TIMER_REGISTER_IN_CALLBACK);
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    assert_eq!(register_timer(&lib, 10, CONTEXT, 0), OK);
    assert_eq!(plugin.run_loop().poll(late), 1);
    assert_eq!(plugin.run_loop().timers().len(), 2);
}

fn lib_with_fault(bits: u64) -> Lib {
    let lib = lib();
    lib.set_view_fault(bits);
    lib
}

#[test]
fn registration_is_refused_while_the_app_holds_a_guard_and_off_the_main_thread() {
    let lib = lib();
    let mut plugin = make_with(&lib, GAIN_CLASS, &offered());
    assert_eq!(register_timer(&lib, 10, CONTEXT, 0), OK);
    {
        let run_loop = plugin.run_loop();
        let guard = run_loop.timers();
        assert_eq!(register_timer(&lib, 10, CONTEXT, 1), FALSE);
        assert_eq!(
            lib.view_call(view_call::RL_UNREGISTER_TIMER, 0, CONTEXT, 0)
                .0,
            FALSE
        );
        assert_eq!(guard.len(), 1, "nothing changed under the guard");
    }
    assert_eq!(plugin.counts().busy_calls, 2);
    assert_eq!(
        lib.view_call_elsewhere(view_call::RL_REGISTER_TIMER, 10, CONTEXT, 1),
        FALSE
    );
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    assert_eq!(plugin.run_loop().timers().len(), 1);
}

#[test]
fn the_run_loop_is_not_send() {
    trait AmbiguousIfSend<A> {
        fn check() {}
    }
    impl<T: ?Sized> AmbiguousIfSend<()> for T {}
    impl<T: ?Sized + Send> AmbiguousIfSend<u8> for T {}
    <tutti_vst3::ext::run_loop::RunLoop<'static, tutti_vst3::plugin::Inactive> as AmbiguousIfSend<_>>::check();
    let _ = ErrorKind::Refused;
}

/// A plugin that registers while its objects are released (the host's `destroy` has ended the context
/// by then) is refused, and nothing it registered is kept.
#[test]
fn the_host_context_refuses_registrations_made_while_the_plugin_is_released() {
    let lib = lib();
    lib.set_view_fault(view_fault::RL_REGISTER_ON_RELEASE);
    let plugin = make_with(&lib, GAIN_CLASS, &offered());
    let _ = lib.records();
    drop(plugin);
    let answers: Vec<f64> = lib
        .of_kind(kind::VIEW_RUN_LOOP)
        .iter()
        .filter(|r| r.a == 1)
        .map(|r| r.y)
        .collect();
    assert_eq!(answers, [f64::from(NOT_IMPLEMENTED)]);
}
