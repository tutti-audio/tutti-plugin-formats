//! What a plugin tells the host: requests, the wake, panics in the app's closure, thread-check and log.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tutti_clap::{ErrorKind, Host, LogSeverity, MAX_LOG_CAPACITY, MAX_LOG_MESSAGE_BYTES, Requests};
use tutti_clap_test_plugin::{LOG_TEXT, mode, op};
use tutti_units::Losses;

use crate::fixture::{INSTRUMENT, Lib, activate, host, make, make_with};

const RESTART: u32 = op::REQUEST_RESTART;

/// Calls the host as the plugin's instance 1 on a thread of its own.
fn call_elsewhere(lib: &Lib, operation: u32, arg: i64) -> i64 {
    std::thread::scope(|s| s.spawn(|| lib.host_call(1, operation, arg)).join().unwrap())
}

fn counted_host(count: &Arc<AtomicUsize>) -> Host {
    let count = Arc::clone(count);
    host().with_notify(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    })
}

#[test]
fn a_request_from_the_main_thread_is_a_notice_and_no_wake() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let woken = Arc::new(AtomicUsize::new(0));
    let plugin = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&counted_host(&woken), INSTRUMENT, None)
        .unwrap();
    assert!(plugin.take_notices().is_empty());
    lib.host_call(1, RESTART, 0);
    lib.host_call(1, RESTART, 0);
    let notices = plugin.take_notices();
    assert!(!notices.is_empty());
    assert_eq!(
        notices.requests,
        Requests::RESTART,
        "two raises are one notice"
    );
    assert_eq!(
        plugin.take_notices().requests,
        Requests::empty(),
        "a take clears it"
    );
    assert_eq!(
        woken.load(Ordering::SeqCst),
        0,
        "the main thread is not woken by itself"
    );
}

#[test]
fn a_request_from_another_thread_wakes_the_app_once_per_take() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let woken = Arc::new(AtomicUsize::new(0));
    let mut plugin = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&counted_host(&woken), INSTRUMENT, None)
        .unwrap();
    call_elsewhere(&lib, op::REQUEST_CALLBACK, 0);
    call_elsewhere(&lib, RESTART, 0);
    assert_eq!(woken.load(Ordering::SeqCst), 1, "one wake for two raises");
    assert_eq!(
        plugin.take_notices().requests,
        Requests::CALLBACK | Requests::RESTART
    );
    plugin.on_main_thread();
    call_elsewhere(&lib, op::REQUEST_PROCESS, 0);
    assert_eq!(woken.load(Ordering::SeqCst), 2, "a take re-arms the wake");
    assert_eq!(plugin.take_notices().requests, Requests::PROCESS);
}

#[test]
fn a_callback_request_stands_until_on_main_thread_is_called() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.host_call(1, op::REQUEST_CALLBACK, 0);
    assert_eq!(plugin.take_notices().requests, Requests::CALLBACK);
    assert_eq!(plugin.take_notices().requests, Requests::CALLBACK);
    plugin.on_main_thread();
    assert_eq!(plugin.take_notices().requests, Requests::empty());
    // One made after the call, before a take, is another one.
    lib.host_call(1, op::REQUEST_CALLBACK, 0);
    plugin.on_main_thread();
    lib.host_call(1, op::REQUEST_CALLBACK, 0);
    assert_eq!(plugin.take_notices().requests, Requests::CALLBACK);
}

#[test]
fn a_callback_requested_from_inside_on_main_thread_stands_and_wakes_once_per_take() {
    let lib = Lib::plain();
    let woken = Arc::new(AtomicUsize::new(0));
    let mut plugin = make_with(&lib, &counted_host(&woken), INSTRUMENT, None);
    lib.host_call(1, op::REQUEST_CALLBACK, 0);
    plugin.on_main_thread();
    assert_eq!(woken.load(Ordering::SeqCst), 0, "it asked for no other");
    lib.set_mode(mode::CALLBACK_IN_ON_MAIN_THREAD);
    lib.host_call(1, op::REQUEST_CALLBACK, 0);
    for wakes in 1..=3 {
        plugin.on_main_thread();
        plugin.on_main_thread();
        assert_eq!(woken.load(Ordering::SeqCst), wakes);
        assert_eq!(plugin.take_notices().requests, Requests::CALLBACK);
    }
}

#[test]
fn a_panic_in_the_apps_notify_closure_is_caught_and_counted() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let host = host().with_notify(|_| panic!("the app's closure panics"));
    let plugin = entry
        .plugin_factory()
        .unwrap()
        .create_plugin(&host, INSTRUMENT, None)
        .unwrap();
    assert_eq!(plugin.counts().panics, 0);
    assert_eq!(
        call_elsewhere(&lib, RESTART, 0),
        0,
        "the plugin's call returned"
    );
    assert_eq!(plugin.counts().panics, 1);
    assert_eq!(
        plugin.take_notices().requests,
        Requests::RESTART,
        "the request is still recorded"
    );
}

#[test]
fn thread_check_answers_by_thread_and_is_always_offered() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = make(&entry, INSTRUMENT);
    assert_eq!(lib.host_call(1, op::HAS_THREAD_CHECK_EXT, 0), 1);
    assert_eq!(
        lib.host_call(1, op::HAS_PARAMS_EXT, 0),
        0,
        "no other extension is offered"
    );
    assert_eq!(lib.host_call(1, op::IS_MAIN_THREAD, 0), 1);
    assert_eq!(lib.host_call(1, op::IS_AUDIO_THREAD, 0), 0);
    assert_eq!(call_elsewhere(&lib, op::IS_MAIN_THREAD, 0), 0);
    assert_eq!(call_elsewhere(&lib, op::IS_AUDIO_THREAD, 0), 0);
    drop(plugin);
}

#[test]
fn the_thread_holding_the_audio_role_is_the_audio_thread_and_stays_the_main_thread() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    // Offline, this is the main thread running `process`; while it holds the role it answers audio.
    assert_eq!(lib.host_call(1, op::IS_AUDIO_THREAD, 0), 1);
    assert_eq!(
        lib.host_call(1, op::IS_MAIN_THREAD, 0),
        1,
        "thread-check.h: an offline host's main thread is both"
    );
    assert_eq!(
        call_elsewhere(&lib, op::IS_AUDIO_THREAD, 0),
        0,
        "another thread is not it"
    );
    drop(audio);
    assert_eq!(
        lib.host_call(1, op::IS_AUDIO_THREAD, 0),
        0,
        "letting go gives the role up"
    );
    assert_eq!(lib.host_call(1, op::IS_MAIN_THREAD, 0), 1);
}

#[test]
fn a_plugin_log_is_the_plugins_to_be_taken_once() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    // CLAP_LOG_WARNING is 2 (DEBUG 0, INFO 1, WARNING 2, ERROR 3). From the main thread and from another.
    assert_eq!(lib.host_call(1, op::LOG, 2), 0);
    assert_eq!(call_elsewhere(&lib, op::LOG, 0), 0);
    let text = LOG_TEXT.to_str().unwrap();
    let logs: Vec<_> = plugin
        .plugin_logs()
        .map(|log| (log.severity, log.text))
        .collect();
    assert_eq!(
        logs,
        [
            (LogSeverity::Warning, text.to_owned()),
            (LogSeverity::Debug, text.to_owned())
        ]
    );
    assert_eq!(plugin.plugin_logs().count(), 0);
    assert_eq!(plugin.counts().plugin_logs_lost, Losses::ZERO);
}

#[test]
fn a_log_past_the_ring_or_the_slot_is_counted_lost() {
    let lib = Lib::plain();
    let make_with_host = |host: Host| make_with(&lib, &host, INSTRUMENT, None);
    let mut plugin = make_with_host(host().with_log_capacity(2));
    for severity in 0..3 {
        lib.host_call(1, op::LOG, severity);
    }
    let kept: Vec<_> = plugin.plugin_logs().map(|log| log.severity).collect();
    assert_eq!(kept, [LogSeverity::Debug, LogSeverity::Info], "the oldest");
    assert_eq!(plugin.counts().plugin_logs_lost, Losses::lost(1));

    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    // Kind 3 is the longest a slot holds, kind 4 one byte more.
    for (kind, kept) in [(3, vec![MAX_LOG_MESSAGE_BYTES]), (4, vec![])] {
        lib.set_log(2, kind);
        lib.host_call(1, op::LOG, 2);
        let lengths: Vec<_> = plugin.plugin_logs().map(|log| log.text.len()).collect();
        assert_eq!(lengths, kept, "message kind {kind}");
    }
    assert_eq!(plugin.counts().plugin_logs_lost, Losses::lost(1));
}

#[test]
fn a_host_with_no_log_slots_counts_every_message_and_one_with_too_many_is_refused() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host().with_log_capacity(0), INSTRUMENT, None);
    lib.host_call(1, op::LOG, 2);
    assert_eq!(plugin.plugin_logs().count(), 0);
    assert_eq!(plugin.counts().plugin_logs_lost, Losses::lost(1));

    let error = lib
        .entry()
        .plugin_factory()
        .unwrap()
        .create_plugin(
            &host().with_log_capacity(MAX_LOG_CAPACITY + 1),
            INSTRUMENT,
            None,
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_plugin_log_during_process_is_taken_like_any_other() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make(&lib.entry(), INSTRUMENT));
    lib.set_mode(mode::LOG_IN_PROCESS);
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();
        crate::process::run_silent_block(&mut audio);
    }
    let logs: Vec<_> = plugin.plugin_logs().collect();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].severity, LogSeverity::Warning);
    assert_eq!(logs[0].text, LOG_TEXT.to_str().unwrap());
}

#[test]
fn a_log_from_another_audio_thread_allocates_nothing_kept_or_lost() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &host().with_log_capacity(2), INSTRUMENT, None);
    // Kept, kept, full, too long, null, not UTF-8: every way a message can go.
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let _scope = tutti_rt_scope::RealtimeScope::enter();
            // The first call takes the plugin's one-time setup out of the count.
            lib.host_call(1, op::LOG, 0);
            let ((), counts) = crate::alloc_count::count(|| {
                for kind in [0, 0, 4, 1, 2] {
                    lib.set_log(2, kind);
                    lib.host_call(1, op::LOG, 2);
                }
            });
            assert_eq!((counts.allocs, counts.frees), (0, 0), "{counts:?}");
        });
    });
    assert_eq!(plugin.plugin_logs().count(), 2);
    let mut lost = Losses::lost(2);
    lost += Losses::refused(2);
    assert_eq!(plugin.counts().plugin_logs_lost, lost);
}

#[test]
fn what_a_plugin_logs_while_it_fails_to_be_made_is_on_the_error() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let factory = entry.plugin_factory().unwrap();
    lib.set_mode(mode::LOG_IN_INIT | mode::FAIL_INIT | mode::LOG_IN_DESTROY);
    let error = factory
        .create_plugin(&host(), INSTRUMENT, None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    let texts: Vec<_> = error
        .plugin_logs()
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(texts, [LOG_TEXT.to_str().unwrap(); 2], "init and destroy");
    assert_eq!(error.plugin_logs_lost(), Losses::ZERO);

    lib.set_log(2, 2);
    let error = factory
        .create_plugin(&host(), INSTRUMENT, None)
        .unwrap_err();
    assert_eq!(error.plugin_logs().len(), 0);
    assert_eq!(error.plugin_logs_lost(), Losses::refused(2));
}

#[test]
fn close_returns_what_was_not_taken_with_what_the_plugin_logs_while_destroyed() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    lib.host_call(1, op::LOG, 0);
    assert_eq!(plugin.plugin_logs().count(), 1, "taken before close");
    lib.host_call(1, op::LOG, 1);
    lib.set_log(4, 0);
    lib.set_mode(mode::LOG_IN_DESTROY);
    let closed = plugin.close().unwrap();
    let seen: Vec<_> = closed.logs.iter().map(|log| log.severity).collect();
    assert_eq!(seen, [LogSeverity::Info, LogSeverity::Fatal]);
    assert_eq!(closed.logs_lost, Losses::ZERO);
}

/// CLAP's severities: DEBUG 0, INFO 1, WARNING 2, ERROR 3, FATAL 4, HOST_MISBEHAVING 5, PLUGIN_MISBEHAVING 6;
/// a value past them is no severity CLAP defines.
const SEVERITIES: [i32; 10] = [0, 1, 2, 3, 4, 5, 6, 7, -1, i32::MAX];

#[test]
fn every_severity_keeps_claps_meaning() {
    use LogSeverity as S;
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    for severity in SEVERITIES {
        assert_eq!(lib.host_call(1, op::LOG, i64::from(severity)), 0);
    }
    let seen: Vec<_> = plugin.plugin_logs().map(|log| log.severity).collect();
    assert_eq!(
        seen,
        [
            S::Debug,
            S::Info,
            S::Warning,
            S::Error,
            S::Fatal,
            S::HostMisbehaving,
            S::PluginMisbehaving,
            S::Other(7),
            S::Other(-1),
            S::Other(i32::MAX),
        ]
    );
}

#[test]
fn a_log_message_that_is_null_or_not_utf8_is_counted_refused() {
    let lib = Lib::plain();
    let mut plugin = make(&lib.entry(), INSTRUMENT);
    for (n, kind) in [(1, 1), (2, 2)] {
        lib.set_log(2, kind);
        assert_eq!(lib.host_call(1, op::LOG, 2), 0);
        assert_eq!(plugin.plugin_logs().count(), 0, "message kind {kind}");
        assert_eq!(plugin.counts().plugin_logs_lost, Losses::refused(n));
    }
}
