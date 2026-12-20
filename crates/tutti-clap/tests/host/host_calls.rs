//! What the plugin tells the host through the extensions of this piece: levels from any thread, the
//! `remote_controls.suggest_page` latest value, and the preset commands that only the main thread may make.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tutti_clap::ext::preset_load::PresetLocationOwned;
use tutti_clap::host::{Changed, Host, HostEvent, HostExtensions, Notices, Requests};
use tutti_clap::id::Id;
use tutti_clap_test_plugin::{HOST_EXTS, fault, mode, op};
use tutti_units::Losses;

use crate::alloc_count::count;
use crate::fixture::{INSTRUMENT, Lib, activate, host, make_with};
use crate::host_side::everything;
use crate::process::{run_silent_block, start};

fn elsewhere(lib: &Lib, operation: u32, arg: i64) -> i64 {
    std::thread::scope(|s| s.spawn(|| lib.host_call(1, operation, arg)).join().unwrap())
}

fn woken(count: &Arc<AtomicUsize>) -> Host {
    let count = Arc::clone(count);
    everything().with_notify(move |_| {
        count.fetch_add(1, Ordering::SeqCst);
    })
}

fn indices_offered(lib: &Lib) -> Vec<usize> {
    (0..HOST_EXTS.len())
        .filter(|&i| lib.host_call(1, op::HAS_EXT, i as i64) == 1)
        .collect()
}

#[test]
fn each_new_duty_offers_its_extension_under_its_ids_and_nothing_else() {
    // (flag, the indices of `HOST_EXTS` it offers)
    let table = [
        (HostExtensions::LATENCY, vec![10]),
        (HostExtensions::TAIL, vec![11]),
        (HostExtensions::STATE, vec![12]),
        (HostExtensions::NOTE_NAME, vec![13]),
        (HostExtensions::VOICE_INFO, vec![14]),
        (HostExtensions::REMOTE_CONTROLS, vec![15, 16]),
        (HostExtensions::PRESET_LOAD, vec![17, 18]),
    ];
    for (flag, expected) in table {
        let lib = Lib::plain();
        let _plugin = make_with(&lib, &host().with_extensions(flag), INSTRUMENT, None);
        assert_eq!(indices_offered(&lib), expected, "{flag:?}");
    }
}

#[test]
fn a_change_is_a_level_from_any_thread_and_the_levels_or_together_with_one_wake() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let plugin = make_with(&lib, &woken(&wakes), INSTRUMENT, None);
    lib.host_call(1, op::LATENCY_CHANGED, 0);
    lib.host_call(1, op::LATENCY_CHANGED, 0);
    elsewhere(&lib, op::TAIL_CHANGED, 0);
    elsewhere(&lib, op::STATE_MARK_DIRTY, 0);
    elsewhere(&lib, op::NOTE_NAME_CHANGED, 0);
    elsewhere(&lib, op::VOICE_INFO_CHANGED, 0);
    elsewhere(&lib, op::REMOTE_CONTROLS_CHANGED, 0);
    assert_eq!(wakes.load(Ordering::SeqCst), 1, "one wake until the take");
    let notices = plugin.take_notices();
    assert_eq!(
        notices.changed,
        Changed::LATENCY
            | Changed::TAIL
            | Changed::STATE_DIRTY
            | Changed::NOTE_NAME
            | Changed::VOICE_INFO
            | Changed::REMOTE_CONTROLS
    );
    assert_eq!(notices.requests, Requests::empty());
    assert_eq!(plugin.take_notices(), Notices::default());
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::ZERO,
        "a level is never a lost command"
    );
}

#[test]
fn a_change_the_app_did_not_offer_is_not_reachable_by_the_plugin() {
    let lib = Lib::plain();
    let _plugin = make_with(&lib, &host(), INSTRUMENT, None);
    assert_eq!(
        lib.host_call(1, op::TAIL_CHANGED, 0),
        -1,
        "no extension to call"
    );
}

#[test]
fn the_page_the_plugin_suggested_last_is_the_notice_and_a_take_clears_it() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let plugin = make_with(&lib, &woken(&wakes), INSTRUMENT, None);
    assert_eq!(plugin.take_notices().suggest_page, None);
    elsewhere(&lib, op::SUGGEST_PAGE, 3);
    elsewhere(&lib, op::SUGGEST_PAGE, 5);
    lib.host_call(1, op::SUGGEST_PAGE, 4);
    assert_eq!(wakes.load(Ordering::SeqCst), 1);
    assert_eq!(
        plugin.take_notices().suggest_page,
        Id::new(4),
        "the latest wins, not the first or the greatest"
    );
    assert_eq!(plugin.take_notices().suggest_page, None);
}

#[test]
fn page_zero_and_the_greatest_page_id_are_pages_and_the_invalid_id_is_not() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let plugin = make_with(&lib, &woken(&wakes), INSTRUMENT, None);
    elsewhere(&lib, op::SUGGEST_PAGE, 0);
    assert_eq!(
        plugin.take_notices().suggest_page,
        Id::new(0),
        "page 0 is not 'none'"
    );
    elsewhere(&lib, op::SUGGEST_PAGE, i64::from(u32::MAX - 1));
    assert_eq!(plugin.take_notices().suggest_page, Id::new(u32::MAX - 1));
    let before = wakes.load(Ordering::SeqCst);
    elsewhere(&lib, op::SUGGEST_PAGE, i64::from(u32::MAX));
    assert_eq!(
        plugin.take_notices().suggest_page,
        None,
        "CLAP_INVALID_ID is no page"
    );
    assert_eq!(wakes.load(Ordering::SeqCst), before, "and wakes nobody");
}

fn file(path: &str) -> PresetLocationOwned {
    PresetLocationOwned::File(PathBuf::from(path))
}

#[test]
fn a_dropped_host_events_iterator_leaves_what_it_did_not_read_queued() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    lib.host_call(1, op::PRESET_LOADED, 0);
    lib.host_call(1, op::PRESET_LOADED, 1);
    lib.host_call(1, op::PRESET_ON_ERROR, 0);
    // The iterator pops one command per `next`: dropping it after one read takes no other.
    let mut drain = plugin.host_events();
    assert!(matches!(drain.next(), Some(HostEvent::PresetLoaded { .. })));
    drop(drain);
    let rest: Vec<_> = plugin.host_events().collect();
    assert_eq!(
        rest.len(),
        2,
        "the two commands it did not read are still queued"
    );
    assert!(matches!(rest[0], HostEvent::PresetLoaded { .. }));
    assert!(matches!(rest[1], HostEvent::PresetError { .. }));
    assert_eq!(plugin.host_events().next(), None);
}

#[test]
fn preset_errors_and_loads_are_commands_with_owned_data_in_order() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    lib.host_call(1, op::PRESET_ON_ERROR, 0);
    lib.host_call(1, op::PRESET_LOADED, 0);
    lib.host_call(1, op::PRESET_LOADED, 1);
    lib.host_call(1, op::PRESET_ON_ERROR, 1);
    let events: Vec<_> = std::iter::from_fn(|| plugin.host_events().next()).collect();
    assert_eq!(
        events,
        [
            HostEvent::PresetError {
                location: file("/presets/a.fxp"),
                load_key: Some("bank/3".into()),
                os_error: 2,
                message: Some("no such file".into()),
            },
            HostEvent::PresetLoaded {
                location: file("/presets/a.fxp"),
                load_key: Some("bank/3".into()),
            },
            HostEvent::PresetLoaded {
                location: PresetLocationOwned::Plugin,
                load_key: None,
            },
            HostEvent::PresetError {
                location: PresetLocationOwned::Plugin,
                load_key: None,
                os_error: 2,
                message: Some("no such file".into()),
            },
        ]
    );
    assert_eq!(plugin.counts().host_events_lost, Losses::ZERO);
}

#[test]
fn a_preset_call_from_another_thread_is_refused_and_counted_as_misthreaded() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    elsewhere(&lib, op::PRESET_LOADED, 0);
    elsewhere(&lib, op::PRESET_ON_ERROR, 0);
    assert_eq!(
        plugin.host_events().next(),
        None,
        "neither reached the queue"
    );
    assert_eq!(plugin.counts().wrong_thread_calls, 2);
    assert_eq!(
        plugin.counts().host_events_lost,
        Losses::ZERO,
        "counted in one reading"
    );
    // The same calls on the main thread are taken.
    lib.host_call(1, op::PRESET_LOADED, 0);
    assert!(plugin.host_events().next().is_some());
    assert_eq!(plugin.counts().wrong_thread_calls, 2);
}

#[test]
fn a_preset_location_the_binding_cannot_read_is_counted_lost() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    // A kind CLAP does not define, and a file preset with no location.
    for scenario in [2, 3] {
        lib.host_call(1, op::PRESET_LOADED, scenario);
        lib.host_call(1, op::PRESET_ON_ERROR, scenario);
    }
    assert_eq!(plugin.host_events().next(), None);
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(4));
}

#[test]
fn preset_commands_past_the_queues_capacity_are_counted_lost() {
    let lib = Lib::plain();
    let mut plugin = make_with(
        &lib,
        &everything().with_command_capacity(1),
        INSTRUMENT,
        None,
    );
    for _ in 0..3 {
        lib.host_call(1, op::PRESET_LOADED, 1);
    }
    assert!(plugin.host_events().next().is_some());
    assert_eq!(plugin.host_events().next(), None);
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(2));
}

#[test]
fn tail_changed_from_inside_process_raises_the_notice_wakes_once_and_allocates_nothing() {
    let lib = Lib::plain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let (plugin, mut processor) = activate(make_with(&lib, &woken(&wakes), INSTRUMENT, None));
    let quiet = mode::QUIET;
    lib.set_mode(quiet);
    let (counts, wake_count) = std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let mut audio = start(&mut processor, &lib);
                // A first block takes the thread's one-time setup out of the counted ones.
                run_silent_block(&mut audio);
                lib.set_mode(quiet | mode::TAIL_CHANGED_IN_PROCESS);
                let ((), counts) = count(|| {
                    let _scope = tutti_rt_scope::RealtimeScope::enter();
                    run_silent_block(&mut audio);
                    run_silent_block(&mut audio);
                });
                (counts, wakes.load(Ordering::SeqCst))
            })
            .join()
            .unwrap()
    });
    assert_eq!((counts.allocs, counts.frees), (0, 0), "{counts:?}");
    assert_eq!(wake_count, 1, "two raises, one wake");
    let notices = plugin.take_notices();
    assert_eq!(notices.changed, Changed::TAIL);
    assert_eq!(notices.requests, Requests::empty());
}

#[test]
fn preset_text_that_is_not_utf8_is_none_and_the_event_is_kept() {
    let lib = Lib::plain();
    let mut plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    lib.host_call(1, op::PRESET_ON_ERROR, 4);
    lib.host_call(1, op::PRESET_LOADED, 4);
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::PresetError {
            location: file("/presets/b.fxp"),
            load_key: None,
            os_error: 2,
            message: None,
        })
    );
    assert_eq!(
        plugin.host_events().next(),
        Some(HostEvent::PresetLoaded {
            location: file("/presets/b.fxp"),
            load_key: None,
        })
    );
    assert_eq!(plugin.counts().host_events_lost, Losses::ZERO);
}

#[test]
fn latency_changed_during_activate_and_from_another_thread_reaches_the_notice() {
    let lib = Lib::plain();
    lib.set_fault(fault::LATENCY_IN_ACTIVATE);
    let plugin = make_with(&lib, &everything(), INSTRUMENT, None);
    assert_eq!(plugin.take_notices().changed, Changed::empty());
    let (plugin, _processor) = activate(plugin);
    assert_eq!(
        plugin.take_notices().changed,
        Changed::LATENCY,
        "raised by the plugin's own activate"
    );
    elsewhere(&lib, op::LATENCY_CHANGED, 0);
    assert_eq!(plugin.take_notices().changed, Changed::LATENCY);
}
