//! The binding marks the audio thread itself: a call into the plugin on the audio thread runs inside a
//! `RealtimeScope` the app never entered, a call on the main thread does not, and the scope ends with the call.
//!
//! The plugin is a separate image with its own thread-locals, so what it sees is recorded on the host side: the
//! app's notify closure runs on the thread of the plugin's `freeBlock` (a send from `process`) or of its
//! `restartComponent` (a main-thread call).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tutti_rt_scope::RealtimeScope;
use tutti_vst3::{Host, ProcessMode};
use tutti_vst3_test_plugin::{dx_ext, host_call};

use crate::data_exchange::{
    activate, activate_with, instrument, lib_with, offering, open, process, process_here,
};
use crate::fixture::setup;

/// How often the notify closure ran inside a scope and outside one.
#[derive(Default)]
struct Seen {
    inside: AtomicU32,
    outside: AtomicU32,
}

fn watching() -> (Arc<Seen>, Host) {
    let seen = Arc::new(Seen::default());
    let counted = Arc::clone(&seen);
    let host = offering().with_notify(move |_| {
        let side = if RealtimeScope::is_inside() {
            &counted.inside
        } else {
            &counted.outside
        };
        side.fetch_add(1, Ordering::SeqCst);
    });
    (seen, host)
}

#[test]
fn a_process_call_on_another_thread_runs_inside_a_scope_the_app_never_entered() {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_SEND, 0);
    let (seen, host) = watching();
    let plugin = instrument(&lib, &host);
    open(&lib);
    let (plugin, mut processor) = activate(plugin);
    let _ = plugin.take_notices();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert!(!RealtimeScope::is_inside());
                process(&mut processor, 1);
                assert!(!RealtimeScope::is_inside(), "the scope ends with the calls");
            })
            .join()
            .unwrap();
    });
    assert_eq!(
        seen.inside.load(Ordering::SeqCst),
        1,
        "the send's wake, inside process"
    );
    assert_eq!(seen.outside.load(Ordering::SeqCst), 0);
}

#[test]
fn a_process_call_on_the_plugins_own_thread_is_inside_a_scope_and_a_main_thread_call_is_not() {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_SEND, 0);
    let (seen, host) = watching();
    let plugin = instrument(&lib, &host);
    open(&lib);
    let (mut plugin, mut processor) = activate(plugin);
    let _ = plugin.take_notices();
    process_here(&mut plugin, &mut processor, 1);
    assert!(
        !RealtimeScope::is_inside(),
        "the main thread is not marked between calls"
    );
    assert_eq!(seen.inside.load(Ordering::SeqCst), 1);
    assert_eq!(seen.outside.load(Ordering::SeqCst), 0);
    // The plugin's `restartComponent` on the main thread, outside any audio call, wakes the app outside a scope.
    let _ = plugin.take_notices();
    let (answer, _) = lib.host_call(host_call::HANDLER_RESTART, 1, 0.0);
    assert_eq!(answer, tutti_vst3_sys::Steinberg::kResultOk);
    assert_eq!(seen.inside.load(Ordering::SeqCst), 1);
    assert_eq!(
        seen.outside.load(Ordering::SeqCst),
        1,
        "a main-thread call is not marked"
    );
}

#[test]
fn a_process_call_of_an_offline_setup_is_outside_a_scope() {
    let lib = lib_with(dx_ext::RECEIVER | dx_ext::PROCESS_SEND, 0);
    let (seen, host) = watching();
    let plugin = instrument(&lib, &host);
    open(&lib);
    let (plugin, mut processor) = activate_with(plugin, setup().with_mode(ProcessMode::Offline));
    let _ = plugin.take_notices();
    std::thread::scope(|scope| {
        scope.spawn(|| process(&mut processor, 1)).join().unwrap();
    });
    assert_eq!(seen.inside.load(Ordering::SeqCst), 0);
    assert_eq!(
        seen.outside.load(Ordering::SeqCst),
        1,
        "the plugin may block in its process"
    );
}
