//! The binding marks the audio thread itself: a call into the plugin on the audio thread runs inside a
//! `RealtimeScope`, a main-thread call does not, and the scope ends with the call.
//!
//! The plugin is a separate image with its own thread-locals, so what it sees is recorded on the host side: the
//! app's notify closure runs on the thread of the plugin's `request_callback`, which in `process` is the
//! thread inside the call.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tutti_clap::{HostThreadPool, InstanceId, RenderMode};
use tutti_clap_test_plugin::{mode, op};
use tutti_rt_scope::RealtimeScope;

use crate::fixture::{INSTRUMENT, Lib, activate, host, make_with};
use crate::process::{run_silent_block, start, start_here};

/// How often the notify closure ran inside a scope and outside one.
#[derive(Default)]
struct Seen {
    inside: AtomicU32,
    outside: AtomicU32,
}

fn watching() -> (Arc<Seen>, tutti_clap::Host) {
    let seen = Arc::new(Seen::default());
    let counted = Arc::clone(&seen);
    let host = host().with_notify(move |_| {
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
    let lib = Lib::plain();
    let (seen, host) = watching();
    let plugin = make_with(&lib, &host, INSTRUMENT, None);
    let (plugin, mut processor) = activate(plugin);
    lib.set_mode(mode::CALLBACK_IN_PROCESS);
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                assert!(!RealtimeScope::is_inside());
                let mut audio = start(&mut processor, &lib);
                assert!(!RealtimeScope::is_inside(), "the role is not a call");
                run_silent_block(&mut audio);
                assert!(!RealtimeScope::is_inside(), "the scope ends with the call");
            })
            .join()
            .unwrap();
    });
    assert_eq!(
        seen.inside.load(Ordering::SeqCst),
        1,
        "the plugin asked once, inside process"
    );
    assert_eq!(seen.outside.load(Ordering::SeqCst), 0);
    let _ = plugin.take_notices();
}

#[test]
fn a_plugin_that_took_the_offline_mode_processes_outside_a_scope_and_inside_one_again_in_realtime()
{
    let lib = Lib::plain();
    let (seen, host) = watching();
    let mut plugin = make_with(&lib, &host, INSTRUMENT, None);
    plugin.render().unwrap().set(RenderMode::Offline).unwrap();
    let (mut plugin, mut processor) = activate(plugin);
    lib.set_mode(mode::CALLBACK_IN_PROCESS);
    let mut block = || {
        std::thread::scope(|scope| {
            scope
                .spawn(|| run_silent_block(&mut start(&mut processor, &lib)))
                .join()
                .unwrap();
        });
        (
            seen.inside.load(Ordering::SeqCst),
            seen.outside.load(Ordering::SeqCst),
        )
    };
    assert_eq!(block(), (0, 1), "the plugin may block in its process");
    let _ = plugin.take_notices();
    plugin.render().unwrap().set(RenderMode::Realtime).unwrap();
    assert_eq!(block(), (1, 1));
}

/// Records whether the plugin's `request_exec` arrived inside a scope.
struct Pool(Arc<Seen>);

impl HostThreadPool for Pool {
    fn request_exec(&self, _: InstanceId, _: u32, _: &(dyn Fn(u32) + Sync)) -> bool {
        let side = if RealtimeScope::is_inside() {
            &self.0.inside
        } else {
            &self.0.outside
        };
        side.fetch_add(1, Ordering::SeqCst);
        true
    }
}

#[test]
fn a_process_call_on_the_plugins_own_thread_is_inside_a_scope_and_the_calls_between_are_not() {
    let lib = Lib::plain();
    let seen = Arc::new(Seen::default());
    let plugin = make_with(
        &lib,
        &host().with_thread_pool(Pool(Arc::clone(&seen))),
        INSTRUMENT,
        None,
    );
    let (mut plugin, mut processor) = activate(plugin);
    lib.set_exec_tasks(1);
    {
        let mut audio = start_here(&mut plugin, &mut processor, &lib);
        lib.set_mode(mode::EXEC_IN_PROCESS);
        assert!(!RealtimeScope::is_inside());
        run_silent_block(&mut audio);
        assert!(!RealtimeScope::is_inside(), "the scope ends with the call");
    }
    assert!(
        !RealtimeScope::is_inside(),
        "the main thread is not marked between calls"
    );
    assert_eq!(seen.inside.load(Ordering::SeqCst), 1);
    assert_eq!(seen.outside.load(Ordering::SeqCst), 0);
    // A request that does not come from `process` never reaches the pool: no audio call, no scope.
    lib.set_mode(0);
    assert_eq!(lib.host_call(1, op::REQUEST_EXEC, 1), 0);
    assert_eq!(
        seen.inside.load(Ordering::SeqCst) + seen.outside.load(Ordering::SeqCst),
        1
    );
}
