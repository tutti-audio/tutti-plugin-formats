//! The typestate: activation's arguments, the audio-thread role, and the order plugins are torn down in.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;

use tutti_buffers::MaxBlock;
use tutti_clap::{ErrorKind, Operation};
use tutti_clap_test_plugin::kind;
use tutti_units::SampleRate;
use tutti_units::Samples;

use crate::fixture::{INSTRUMENT, Lib, activate, capacity, make};

fn rate() -> SampleRate {
    SampleRate::new(48_000.0).unwrap()
}

fn kinds(lib: &Lib) -> Vec<u32> {
    lib.records().iter().map(|r| r.kind).collect()
}

#[test]
fn activate_passes_the_rate_and_the_frame_range_to_the_plugin() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = make(&entry, INSTRUMENT);
    let _ = lib.records();
    let (_plugin, _processor) = plugin
        .activate(
            rate(),
            Samples::new(16),
            MaxBlock::new(Samples::new(512)).unwrap(),
            capacity(),
        )
        .unwrap();
    let activate = lib.of_kind(kind::ACTIVATE);
    assert_eq!(activate.len(), 1);
    assert_eq!(activate[0].f[0], 48_000.0);
    assert_eq!((activate[0].i[0], activate[0].i[1]), (16, 512));
}

#[test]
fn activate_refuses_a_frame_range_the_header_forbids_before_calling_the_plugin() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let mut plugin = make(&entry, INSTRUMENT);
    let _ = lib.records();
    let too_long = MaxBlock::new(Samples::new(i32::MAX as usize + 1)).unwrap();
    let ranges = [
        (Samples::new(0), MaxBlock::new(Samples::new(64)).unwrap()),
        (Samples::new(65), MaxBlock::new(Samples::new(64)).unwrap()),
        (Samples::new(1), too_long),
    ];
    for (min, max) in ranges {
        let error = plugin.activate(rate(), min, max, capacity()).unwrap_err();
        assert_eq!(error.error().kind(), ErrorKind::InvalidInput);
        plugin = error.into_inner();
    }
    assert!(
        lib.of_kind(kind::ACTIVATE).is_empty(),
        "the plugin was never asked to activate"
    );
    let _ = activate(plugin);
}

#[test]
fn a_plugin_that_refuses_to_activate_comes_back_inactive_and_can_try_again() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let plugin = make(&entry, INSTRUMENT);
    lib.set_fail_activate(true);
    let error = plugin
        .activate(
            rate(),
            Samples::new(1),
            MaxBlock::new(Samples::new(64)).unwrap(),
            capacity(),
        )
        .unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::Refused);
    let plugin = error.into_inner();
    lib.set_fail_activate(false);
    let _ = activate(plugin);
}

#[test]
fn drop_deactivates_before_it_destroys_and_stops_processing_first() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    processor.enter().unwrap().start_processing().unwrap();
    let _ = lib.records();
    drop(plugin);
    assert_eq!(kinds(&lib), [kind::STOP, kind::DEACTIVATE, kind::DESTROY]);
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
}

#[test]
fn deactivate_ends_the_activation_and_the_plugin_activates_again() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let plugin = plugin.deactivate().unwrap();
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
    let (_plugin, mut second) = activate(plugin);
    assert!(
        second.enter().is_ok(),
        "the new activation has its own role"
    );
    assert_eq!(
        processor.enter().unwrap_err().kind(),
        ErrorKind::Gone,
        "the old activation stays gone"
    );
}

#[test]
fn deactivate_while_this_thread_holds_the_role_is_busy_and_works_after_it_lets_go() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let audio = processor.enter().unwrap();
    let error = plugin.deactivate().unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::Busy);
    assert!(
        lib.of_kind(kind::DEACTIVATE).is_empty(),
        "the plugin was not deactivated"
    );
    drop(audio);
    let plugin = error.into_inner();
    plugin.deactivate().unwrap();
    assert_eq!(lib.of_kind(kind::DEACTIVATE).len(), 1);
}

#[test]
fn close_gives_the_plugin_back_while_another_thread_holds_the_role() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let (held_tx, held_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let audio = std::thread::spawn(move || {
        let audio = processor.enter().unwrap();
        held_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        drop(audio);
        processor
    });
    held_rx.recv().unwrap();
    let plugin = plugin
        .close()
        .expect_err("the role is held on another thread");
    assert_eq!(plugin.error().kind(), ErrorKind::Busy);
    assert_eq!(plugin.error().operation(), Operation::Close);
    let plugin = plugin.into_inner();
    assert!(
        lib.of_kind(kind::DESTROY).is_empty(),
        "nothing was destroyed"
    );
    release_tx.send(()).unwrap();
    let _processor = audio.join().unwrap();
    plugin.close().expect("the role is free");
    assert_eq!(lib.of_kind(kind::DESTROY).len(), 1);
}

#[test]
fn dropping_the_plugin_under_this_threads_audio_role_panics_and_leaks_the_instance() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let audio = processor.enter().unwrap();
    let _ = lib.records();
    let result = catch_unwind(AssertUnwindSafe(|| drop(plugin)));
    assert!(result.is_err(), "the drop panics");
    assert!(
        lib.records()
            .iter()
            .all(|r| r.kind != kind::DESTROY && r.kind != kind::DEACTIVATE),
        "the plugin the audio thread uses is neither deactivated nor destroyed"
    );
    drop(audio);
}

#[test]
fn processing_state_is_checked_before_the_plugin_is_called() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (_plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let mut audio = processor.enter().unwrap();
    let _ = lib.records();
    assert_eq!(
        audio.stop_processing().unwrap_err().kind(),
        ErrorKind::NotProcessing
    );
    assert!(!audio.is_processing());
    audio.start_processing().unwrap();
    assert!(audio.is_processing());
    assert_eq!(
        audio.start_processing().unwrap_err().kind(),
        ErrorKind::AlreadyProcessing
    );
    audio.reset();
    audio.stop_processing().unwrap();
    assert_eq!(
        kinds(&lib),
        [kind::START, kind::RESET, kind::STOP],
        "one call each, in order"
    );
}

#[test]
fn on_main_thread_reaches_the_plugin() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let mut plugin = make(&entry, INSTRUMENT);
    let _ = lib.records();
    plugin.on_main_thread();
    assert_eq!(kinds(&lib), [kind::ON_MAIN_THREAD]);
}
