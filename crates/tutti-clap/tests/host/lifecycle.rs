//! The typestate: activation's arguments, the audio-thread role, and the order plugins are torn down in.

use std::sync::mpsc;

use tutti_buffers::MaxBlock;
use tutti_clap::ErrorKind;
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
        .activate::<f32>(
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
        let error = plugin
            .activate::<f32>(rate(), min, max, capacity())
            .unwrap_err();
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
        .activate::<f32>(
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
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    plugin
        .enter_on_main_thread(&mut processor)
        .unwrap()
        .0
        .start_processing()
        .unwrap();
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
    let (mut plugin, mut second) = activate(plugin);
    assert!(
        plugin.enter_on_main_thread(&mut second).is_ok(),
        "the new activation has its own role"
    );
    assert_eq!(
        processor.enter().unwrap_err().kind(),
        ErrorKind::Gone,
        "the old activation stays gone"
    );
}

#[test]
fn deactivate_after_this_thread_forgot_its_audio_thread_is_busy() {
    // `enter_on_main_thread`'s `AudioThread` borrows the plugin, so `deactivate` cannot be written while it lives; a
    // forgotten one is how a thread keeps the role, and `deactivate` then answers `Busy` instead of waiting.
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    std::mem::forget(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    let error = plugin.deactivate().unwrap_err();
    assert_eq!(error.error().kind(), ErrorKind::Busy);
    assert!(
        lib.of_kind(kind::DEACTIVATE).is_empty(),
        "the plugin was not deactivated"
    );
    // The role is held for good: the plugin is neither dropped nor closed here.
    std::mem::forget(error);
    std::mem::forget(processor);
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
    assert_eq!(
        plugin.error().reason(),
        "close the plugin: the plugin's audio-thread role or a background job is held"
    );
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
fn a_plugin_taken_out_of_the_borrow_and_dropped_under_the_role_is_torn_down_when_the_role_ends() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut first, mut processor) = activate(make(&entry, INSTRUMENT));
    let (second, _second_processor) = activate(make(&entry, INSTRUMENT));
    {
        let (mut audio, half) = first.enter_on_main_thread(&mut processor).unwrap();
        audio.start_processing().unwrap();
        // The borrow guards the place, not the value: `replace` hands the plugin back by value.
        let taken = std::mem::replace(half, second);
        let _ = lib.records();
        drop(taken);
        assert!(
            kinds(&lib).is_empty(),
            "nothing is torn down under the role it uses: {:?}",
            kinds(&lib)
        );
        drop(audio);
        assert_eq!(
            kinds(&lib),
            [kind::STOP, kind::DEACTIVATE, kind::DESTROY],
            "the role ended: stop, deactivate, destroy, in a drop's order"
        );
    }
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
}

#[test]
fn the_deferred_teardown_runs_while_the_thread_unwinds() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut first, mut processor) = activate(make(&entry, INSTRUMENT));
    let (second, _second_processor) = activate(make(&entry, INSTRUMENT));
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (mut audio, half) = first.enter_on_main_thread(&mut processor).unwrap();
        audio.start_processing().unwrap();
        let _ = lib.records();
        let _taken = std::mem::replace(half, second);
        // `_taken` drops first (parked), then `audio` (the teardown), while this thread unwinds.
        panic!("an unrelated panic");
    }));
    assert!(unwound.is_err());
    assert_eq!(
        kinds(&lib),
        [kind::STOP, kind::DEACTIVATE, kind::DESTROY],
        "torn down in order, without aborting"
    );
}

#[test]
fn a_plugin_dropped_under_a_forgotten_audio_thread_is_leaked_not_torn_down() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut first, mut processor) = activate(make(&entry, INSTRUMENT));
    let (second, _second_processor) = activate(make(&entry, INSTRUMENT));
    let (audio, half) = first.enter_on_main_thread(&mut processor).unwrap();
    drop(std::mem::replace(half, second));
    std::mem::forget(audio);
    drop(processor);
    assert!(
        kinds(&lib).iter().all(|k| *k != kind::DESTROY),
        "the instance is never freed under a role that never ends: {:?}",
        kinds(&lib)
    );
}

#[test]
fn enter_on_the_plugins_own_thread_is_the_named_wrong_thread_error() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let error = processor.enter().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::WrongThread);
    assert_eq!(error.kind().to_string(), "wrong thread");
    assert_eq!(
        error.reason(),
        "take the audio-thread role: this is the plugin's own thread; take the role here with Plugin::enter_on_main_thread(&mut processor), or run the audio callback on another thread"
    );
    // Nothing was taken: `enter_on_main_thread` gets the role at once.
    drop(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    // Another thread is not the plugin's: the same processor enters there.
    let processor = std::thread::spawn(move || {
        drop(processor.enter().unwrap());
        processor
    })
    .join()
    .unwrap();
    drop(processor);
}

#[test]
fn enter_on_main_thread_refuses_the_processor_of_another_plugin_and_of_an_ended_activation() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut first, _first_processor) = activate(make(&entry, INSTRUMENT));
    let (mut second, mut second_processor) = activate(make(&entry, INSTRUMENT));
    let error = first
        .enter_on_main_thread(&mut second_processor)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(
        error.reason(),
        "take the audio-thread role: the processor belongs to another plugin or activation"
    );
    assert!(
        second.enter_on_main_thread(&mut second_processor).is_ok(),
        "the refusal took nothing: the processor's own plugin enters"
    );
    // An earlier activation's processor is not the plugin's current one.
    let (plugin, mut old) = activate(make(&entry, INSTRUMENT));
    let (mut plugin, _new) = activate(plugin.deactivate().unwrap());
    assert_eq!(
        plugin.enter_on_main_thread(&mut old).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn starting_and_stopping_reach_the_plugin_once_each_change() {
    let lib = Lib::plain();
    let entry = lib.entry();
    let (mut plugin, mut processor) = activate(make(&entry, INSTRUMENT));
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    let _ = lib.records();
    audio.stop_processing();
    assert!(!audio.is_processing());
    audio.start_processing().unwrap();
    assert!(audio.is_processing());
    audio.start_processing().unwrap();
    audio.reset();
    assert!(audio.is_processing(), "reset keeps processing");
    audio.stop_processing();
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
