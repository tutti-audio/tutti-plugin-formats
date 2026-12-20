//! What a plugin tells the host: requests, the wake, panics in the app's closure, thread-check and log.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use tracing::field::{Field, Visit};
use tracing::{Event, Level, Metadata, span};
use tutti_clap::host::{Host, Requests};
use tutti_clap_test_plugin::{LOG_TEXT, mode, op};
use tutti_rt_log::{LevelFilter, channel};

use crate::fixture::{INSTRUMENT, Lib, activate, host, make};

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
    assert_eq!(plugin.take_notices().requests, Requests::empty());
    lib.host_call(1, RESTART, 0);
    lib.host_call(1, RESTART, 0);
    assert_eq!(
        plugin.take_notices().requests,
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
    let plugin = entry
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
    call_elsewhere(&lib, op::REQUEST_PROCESS, 0);
    assert_eq!(woken.load(Ordering::SeqCst), 2, "a take re-arms the wake");
    assert_eq!(plugin.take_notices().requests, Requests::PROCESS);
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

/// What a `tracing` event carried: its target, level and message.
#[derive(Default, Clone)]
pub(crate) struct Seen(pub(crate) Arc<Mutex<Vec<Logged>>>);

/// A logged event: target, level, message and the other fields.
type Logged = (String, Level, String, Vec<(String, String)>);

pub(crate) struct Capture(pub(crate) Seen);

struct Fields {
    message: String,
    rest: Vec<(String, String)>,
}

impl Visit for Fields {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            self.rest
                .push((field.name().to_owned(), format!("{value:?}")));
        }
    }
}

impl tracing::Subscriber for Capture {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
        span::Id::from_u64(1)
    }
    fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
    fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
    fn event(&self, event: &Event<'_>) {
        let mut fields = Fields {
            message: String::new(),
            rest: Vec::new(),
        };
        event.record(&mut fields);
        let meta = event.metadata();
        (self.0).0.lock().unwrap().push((
            meta.target().to_owned(),
            *meta.level(),
            fields.message,
            fields.rest,
        ));
    }
    fn enter(&self, _: &span::Id) {}
    fn exit(&self, _: &span::Id) {}
}

#[test]
fn a_plugin_log_off_the_audio_thread_goes_to_tracing_at_its_severity() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let _plugin = make(&entry, INSTRUMENT);
    let seen = Seen::default();
    tracing::subscriber::with_default(Capture(seen.clone()), || {
        // CLAP_LOG_WARNING is 2 (DEBUG 0, INFO 1, WARNING 2, ERROR 3).
        assert_eq!(lib.host_call(1, op::LOG, 2), 0);
    });
    let events = seen.0.lock().unwrap();
    assert_eq!(events.len(), 1);
    let (target, level, message, _) = &events[0];
    assert_eq!(target, "tutti_clap::plugin");
    assert_eq!(*level, Level::WARN);
    assert_eq!(message, LOG_TEXT.to_str().unwrap());
}

#[test]
fn a_plugin_log_during_process_goes_through_the_realtime_log_not_tracing() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    lib.set_mode(mode::LOG_IN_PROCESS);
    tutti_rt_log::set_max_level(LevelFilter::DEBUG);
    let seen = Seen::default();
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();
        tracing::subscriber::with_default(Capture(seen.clone()), || {
            crate::process::run_silent_block(&mut audio);
        });
    }
    assert!(
        seen.0.lock().unwrap().is_empty(),
        "nothing went to tracing on the realtime path"
    );
    let (mut tx, mut rx) = channel(8);
    tx.flush(1, 0);
    let record = rx
        .try_recv()
        .expect("the realtime log holds the plugin's message");
    assert_eq!(record.text(), Some(LOG_TEXT.to_str().unwrap()));
    assert_eq!(record.level(), tracing::Level::WARN);
    tutti_rt_log::set_max_level(LevelFilter::OFF);
}

/// CLAP's severities: DEBUG 0, INFO 1, WARNING 2, ERROR 3, FATAL 4, HOST_MISBEHAVING 5, PLUGIN_MISBEHAVING 6;
/// a value past them is no severity CLAP defines and logs as an error.
const SEVERITIES: [(i32, Level); 10] = [
    (0, Level::DEBUG),
    (1, Level::INFO),
    (2, Level::WARN),
    (3, Level::ERROR),
    (4, Level::ERROR),
    (5, Level::ERROR),
    (6, Level::ERROR),
    (7, Level::ERROR),
    (-1, Level::ERROR),
    (i32::MAX, Level::ERROR),
];

#[test]
fn every_severity_off_the_audio_thread_logs_at_its_level_and_keeps_its_value() {
    let lib = Lib::plain();
    let _plugin = make(&lib.entry(), INSTRUMENT);
    let seen = Seen::default();
    tracing::subscriber::with_default(Capture(seen.clone()), || {
        for (severity, _) in SEVERITIES {
            assert_eq!(lib.host_call(1, op::LOG, i64::from(severity)), 0);
        }
    });
    let events = seen.0.lock().unwrap();
    let levels: Vec<Level> = events.iter().map(|e| e.1).collect();
    assert_eq!(levels, SEVERITIES.map(|(_, level)| level));
    assert!(events.iter().all(|e| e.2 == LOG_TEXT.to_str().unwrap()));
}

#[test]
fn a_log_message_that_is_null_or_not_utf8_is_dropped_off_the_audio_thread() {
    let lib = Lib::plain();
    let _plugin = make(&lib.entry(), INSTRUMENT);
    for kind in [1, 2] {
        lib.set_log(2, kind);
        let seen = Seen::default();
        tracing::subscriber::with_default(Capture(seen.clone()), || {
            assert_eq!(lib.host_call(1, op::LOG, 2), 0);
        });
        assert!(seen.0.lock().unwrap().is_empty(), "message kind {kind}");
    }
}

#[test]
fn every_severity_on_the_audio_thread_reaches_the_realtime_log_at_its_level() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make(&lib.entry(), INSTRUMENT));
    lib.set_mode(mode::LOG_IN_PROCESS);
    tutti_rt_log::set_max_level(LevelFilter::DEBUG);
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    audio.start_processing().unwrap();
    let (mut tx, mut rx) = channel(32);
    let mut seen = Vec::new();
    for (severity, _) in SEVERITIES {
        lib.set_log(severity, 0);
        crate::process::run_silent_block(&mut audio);
        // The realtime log's ring is small: drain it after each block.
        tx.flush(1, 0);
        while let Ok(record) = rx.try_recv() {
            seen.push((record.level(), record.text().map(str::to_owned)));
        }
    }
    let expected: Vec<_> = SEVERITIES
        .iter()
        .map(|(_, level)| (*level, Some(LOG_TEXT.to_str().unwrap().to_owned())))
        .collect();
    assert_eq!(seen, expected);
    tutti_rt_log::set_max_level(LevelFilter::OFF);
}

#[test]
fn a_log_message_that_is_null_or_not_utf8_is_dropped_on_the_audio_thread_and_the_next_one_arrives()
{
    let lib = Lib::plain();
    let (mut plugin, mut processor) = activate(make(&lib.entry(), INSTRUMENT));
    lib.set_mode(mode::LOG_IN_PROCESS);
    tutti_rt_log::set_max_level(LevelFilter::DEBUG);
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    audio.start_processing().unwrap();
    for kind in [1, 2, 0] {
        lib.set_log(2, kind);
        crate::process::run_silent_block(&mut audio);
    }
    let (mut tx, mut rx) = channel(8);
    tx.flush(1, 0);
    let texts: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|r| r.text().map(str::to_owned))
        .collect();
    assert_eq!(texts, [Some(LOG_TEXT.to_str().unwrap().to_owned())]);
    tutti_rt_log::set_max_level(LevelFilter::OFF);
}
