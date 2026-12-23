//! The typestate: every legal transition, every refusal, the audio-thread role and the order a plugin is torn
//! down in.

use std::sync::mpsc;

use crate::blocks::{Io, Opts, gain};
use tutti_vst3::{
    Active, BlockCapacity, Deactivated, Error, ErrorKind, HostExtensions, Plugin, ProcessMode,
    Processor,
};
use tutti_vst3_sys::Steinberg::{
    kInternalError, kInvalidArgument, kNotImplemented, kNotInitialized, kOutOfMemory, kResultFalse,
    kResultOk,
};
use tutti_vst3_test_plugin::{
    BAD_TRESULT, GAIN_CLASS, INSTRUMENT_CLASS, NO_OVERRIDE, Record, call, ext, fault, kind, role,
};

use crate::fixture::{
    Lib, Rig, call_of, capacities, class, host, make, make_with, marker, rig, setup,
};

fn object_role(r: &Record) -> i64 {
    r.c & 0xFF
}

/// The records of `kinds`, oldest first, whose object has the role `of`.
fn calls_of(records: &[Record], of: u32, kinds: &[u32]) -> Vec<(u32, i64)> {
    records
        .iter()
        .filter(|r| kinds.contains(&r.kind) && object_role(r) == i64::from(of))
        .map(|r| (r.kind, r.a))
        .collect()
}

fn seq_of(records: &[Record], kind: u32, of: u32) -> f64 {
    records
        .iter()
        .find(|r| r.kind == kind && object_role(r) == i64::from(of))
        .unwrap_or_else(|| panic!("no record of kind {kind} for role {of}"))
        .x
}

pub(crate) fn assert_no_illegal(records: &[Record]) {
    let illegal: Vec<_> = records.iter().filter(|r| r.kind == kind::ILLEGAL).collect();
    assert!(
        illegal.is_empty(),
        "the plugin saw illegal calls: {illegal:?}"
    );
}

#[test]
fn a_plugin_goes_through_every_state_and_back_with_only_legal_calls() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    let plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    let plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    let (input, output) = capacities();
    let (mut plugin, mut processor) = plugin.activate(input, output).unwrap();
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();
        audio.stop_processing().unwrap();
    }
    let plugin = plugin.deactivate().expect("deactivate").plugin;
    let plugin = plugin.setup_processing::<f64>(setup()).unwrap();
    plugin.close().unwrap();
    let records = lib.records();
    assert_no_illegal(&records);
    let component = calls_of(
        &records,
        role::GAIN,
        &[
            kind::INITIALIZE,
            kind::CAN_PROCESS_SAMPLE_SIZE,
            kind::SETUP_PROCESSING,
            kind::SET_ACTIVE,
            kind::SET_PROCESSING,
            kind::TERMINATE,
        ],
    );
    // `setupProcessing`'s `a` is the process mode | sample size << 8: kRealtime 0, kSample32 0, kSample64 1.
    assert_eq!(
        component,
        [
            (kind::INITIALIZE, 1),
            (kind::CAN_PROCESS_SAMPLE_SIZE, 0),
            (kind::CAN_PROCESS_SAMPLE_SIZE, 1),
            (kind::SETUP_PROCESSING, 0),
            (kind::SETUP_PROCESSING, 0),
            (kind::SET_ACTIVE, 1),
            (kind::SET_PROCESSING, 1),
            (kind::SET_PROCESSING, 0),
            (kind::SET_ACTIVE, 0),
            (kind::SETUP_PROCESSING, 1 << 8),
            (kind::TERMINATE, 0),
        ]
    );
    // The controller is initialized, handed the handler, and terminated.
    let controller = calls_of(
        &records,
        role::CONTROLLER,
        &[
            kind::INITIALIZE,
            kind::SET_COMPONENT_HANDLER,
            kind::TERMINATE,
        ],
    );
    assert_eq!(
        controller,
        [
            (kind::INITIALIZE, 1),
            (kind::SET_COMPONENT_HANDLER, 1),
            (kind::SET_COMPONENT_HANDLER, 0),
            (kind::TERMINATE, 0),
        ]
    );
}

#[test]
fn a_deactivated_plugin_made_inactive_is_set_up_and_activated_again_and_takes_the_inactive_calls() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let (input, output) = capacities();
    let (plugin, _processor) = plugin.activate(input, output).unwrap();
    let plugin = plugin.deactivate().expect("deactivate").plugin;
    let _ = lib.records();
    let mut plugin = plugin.into_inactive();
    assert!(
        lib.records().is_empty(),
        "into_inactive reaches no plugin call"
    );
    // An `Inactive`-only call: the sample widths are asked of the plugin again, and the plugin stays used.
    assert!(plugin.can_process::<f32>() && plugin.can_process::<f64>());
    let asked: Vec<_> = lib
        .of_kind(kind::CAN_PROCESS_SAMPLE_SIZE)
        .iter()
        .map(|r| r.a)
        .collect();
    assert_eq!(asked, [0, 1]);
    let error = plugin.keep_until_destroyed(Box::new(())).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    // It is configured again with another sample size, and activated again.
    let plugin = plugin.setup_processing::<f64>(setup()).unwrap();
    let (input, output) = capacities();
    let (plugin, _processor) = plugin.activate(input, output).unwrap();
    let setups = lib.of_kind(kind::SETUP_PROCESSING);
    assert_eq!(setups.iter().map(|r| r.a).collect::<Vec<_>>(), [1 << 8]);
    plugin.close().unwrap();
    assert_no_illegal(&lib.records());
}

#[test]
fn the_setup_carries_its_mode_block_and_rate_to_the_plugin() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    let _ = lib.records();
    let offline = setup().with_mode(ProcessMode::Offline);
    let _plugin = plugin.setup_processing::<f64>(offline).unwrap();
    let setups = lib.of_kind(kind::SETUP_PROCESSING);
    assert_eq!(setups.len(), 1);
    // kOffline is 2, kSample64 is 1; the maximum block and the rate are the setup's.
    assert_eq!(setups[0].a, 2 | (1 << 8));
    assert_eq!(setups[0].b, 256);
    assert_eq!(setups[0].y, 48_000.0);
}

#[test]
fn a_sample_width_the_plugin_cannot_process_hands_the_plugin_back() {
    for (bit, refused_is_f32) in [(fault::NO_32_BIT, true), (fault::NO_64_BIT, false)] {
        let lib = Lib::new();
        lib.set_fault(bit);
        let plugin = make(&lib, GAIN_CLASS);
        assert_eq!(plugin.can_process::<f32>(), !refused_is_f32);
        assert_eq!(plugin.can_process::<f64>(), refused_is_f32);
        let _ = lib.records();
        let failed = if refused_is_f32 {
            plugin.setup_processing::<f32>(setup()).unwrap_err()
        } else {
            plugin.setup_processing::<f64>(setup()).unwrap_err()
        };
        assert_eq!(failed.error().kind(), ErrorKind::Unsupported);
        assert_eq!(call_of(failed.error()), "set up processing");
        assert!(
            lib.of_kind(kind::SETUP_PROCESSING).is_empty(),
            "the plugin was not asked to set up"
        );
        // The plugin is as it was: the other width configures.
        let plugin = failed.into_inner();
        if refused_is_f32 {
            plugin.setup_processing::<f64>(setup()).unwrap();
        } else {
            plugin.setup_processing::<f32>(setup()).unwrap();
        }
    }
}

#[test]
fn setup_processing_again_keeps_the_answers_canprocesssamplesize_gave_the_first_time() {
    let lib = Lib::new();
    lib.set_fault(fault::NO_64_BIT);
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    lib.set_fault(0);
    let failed = plugin.setup_processing::<f64>(setup()).unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Unsupported);
    // The plugin comes back set up and can be configured for the width it did accept.
    failed
        .into_inner()
        .setup_processing::<f32>(setup())
        .unwrap();
}

#[test]
fn a_refused_setupprocessing_names_who_is_at_fault_and_returns_the_plugin() {
    let cases = [
        (kResultFalse, ErrorKind::Refused),
        (kInvalidArgument, ErrorKind::Refused),
        (kInternalError, ErrorKind::Refused),
        (kNotImplemented, ErrorKind::Unsupported),
        (kNotInitialized, ErrorKind::WrongState),
        (kOutOfMemory, ErrorKind::OutOfMemory),
        (BAD_TRESULT, ErrorKind::Malformed),
    ];
    for (result, expected) in cases {
        let lib = Lib::new();
        lib.set_result(call::SETUP_PROCESSING, result);
        let failed = make(&lib, GAIN_CLASS)
            .setup_processing::<f32>(setup())
            .unwrap_err();
        assert_eq!(failed.error().kind(), expected, "tresult {result}");
        assert_eq!(call_of(failed.error()), "set up processing");
        assert_eq!(failed.error().tresult(), Some(result));
        lib.set_result(call::SETUP_PROCESSING, NO_OVERRIDE);
        failed
            .into_inner()
            .setup_processing::<f32>(setup())
            .unwrap();
    }
}

#[test]
fn a_setupprocessing_answer_no_header_defines_is_malformed() {
    let lib = Lib::new();
    lib.set_fault(fault::BAD_SETUP_RESULT);
    let failed = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Malformed);
    assert_eq!(failed.error().tresult(), Some(BAD_TRESULT));
}

#[test]
fn a_refused_setupprocessing_from_setup_returns_the_plugin_set_up() {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    lib.set_result(call::SETUP_PROCESSING, kResultFalse);
    let failed = plugin.setup_processing::<f32>(setup()).unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Refused);
    lib.set_result(call::SETUP_PROCESSING, NO_OVERRIDE);
    let (input, output) = capacities();
    let _ = failed.into_inner().activate(input, output).unwrap();
}

#[test]
fn a_refused_setactive_true_returns_the_plugin_set_up_and_it_can_try_again() {
    let cases = [
        (kResultFalse, ErrorKind::Refused),
        (kNotImplemented, ErrorKind::Unsupported),
        (kNotInitialized, ErrorKind::WrongState),
        (kOutOfMemory, ErrorKind::OutOfMemory),
    ];
    for (result, expected) in cases {
        let lib = Lib::new();
        let plugin = make(&lib, GAIN_CLASS)
            .setup_processing::<f32>(setup())
            .unwrap();
        lib.set_result(call::SET_ACTIVE, result);
        let (input, output) = capacities();
        let failed = plugin.activate(input, output).unwrap_err();
        assert_eq!(failed.error().kind(), expected, "tresult {result}");
        assert_eq!(call_of(failed.error()), "activate");
        assert_eq!(failed.error().tresult(), Some(result));
        lib.set_result(call::SET_ACTIVE, NO_OVERRIDE);
        let (plugin, _processor) = failed.into_inner().activate(input, output).unwrap();
        plugin.deactivate().unwrap();
        assert_no_illegal(&lib.records());
    }
}

#[test]
fn an_activation_capacity_beyond_what_the_binding_reserves_is_refused_before_the_plugin_is_called()
{
    use tutti_vst3::ChangeCapacity;
    use tutti_vst3::EventCapacity;
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS)
        .setup_processing::<f32>(setup())
        .unwrap();
    let _ = lib.records();
    let too_many = [
        (EventCapacity::new(1 << 21, 0), ChangeCapacity::new(1, 1)),
        (EventCapacity::new(1, 1 << 31), ChangeCapacity::new(1, 1)),
        (EventCapacity::new(1, 1), ChangeCapacity::new(1 << 17, 1)),
        (EventCapacity::new(1, 1), ChangeCapacity::new(1, 1 << 21)),
    ];
    let (fits, _) = capacities();
    for (events, changes) in too_many {
        let big = BlockCapacity::new(events, changes);
        for (input, output) in [(big, fits), (fits, big)] {
            let failed = plugin.activate(input, output).unwrap_err();
            assert_eq!(failed.error().kind(), ErrorKind::InvalidInput);
            assert_eq!(call_of(failed.error()), "activate");
            plugin = failed.into_inner();
        }
    }
    assert!(
        lib.of_kind(kind::SET_ACTIVE).is_empty(),
        "the plugin was never asked to activate"
    );
}

#[test]
fn a_refused_setactive_false_still_yields_the_plugin_set_up_with_the_refusal() {
    let Rig {
        mut processor,
        plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    lib.set_result(call::SET_ACTIVE, kResultFalse);
    let Deactivated { plugin, refused } = plugin.deactivate().unwrap();
    let refused = refused.expect("the plugin's answer");
    assert_eq!(
        (refused.kind(), refused.tresult()),
        (ErrorKind::Refused, Some(kResultFalse))
    );
    // The activation is over whatever the plugin said: the processor is gone, the plugin is `SetUp`.
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
    let _: tutti_vst3::Plugin<tutti_vst3::SetUp> = plugin;

    let Rig { plugin, .. } = rig::<f32>(GAIN_CLASS);
    assert!(plugin.deactivate().unwrap().refused.is_none(), "accepted");
}

/// `close` on an active plugin reports the refusal as `deactivate` does.
#[test]
fn close_on_an_active_plugin_answers_a_refused_setactive_false() {
    let Rig { plugin, lib, .. } = rig::<f32>(GAIN_CLASS);
    lib.set_result(call::SET_ACTIVE, kResultFalse);
    let closed = plugin.close().unwrap();
    let refused = closed.refused.expect("the plugin's answer");
    assert_eq!(
        (refused.kind(), refused.tresult()),
        (ErrorKind::Refused, Some(kResultFalse))
    );

    lib.set_result(call::SET_ACTIVE, kResultOk);
    let Rig { plugin, .. } = rig::<f32>(GAIN_CLASS);
    assert!(plugin.close().unwrap().refused.is_none(), "accepted");
}

/// The counts are the activation's: what the instance counted before it, and after it, is not in them.
#[test]
fn the_processors_counts_are_one_activations() {
    let lib = Lib::new();
    let mut plugin = make_with(
        &lib,
        GAIN_CLASS,
        &host().with_extensions(HostExtensions::COMPONENT_HANDLER_2),
    )
    .setup_processing::<f32>(setup())
    .unwrap();
    plugin.activate_default_buses().unwrap();
    let (input, output) = capacities();
    let (mut plugin, mut processor) = plugin.activate(input, output).unwrap();
    // The plugin calls a `[UI-thread]` host callback from inside `process`: refused on the audio thread.
    lib.set_exts(ext::CONNECTION_POINT | ext::PROCESS_HOST_CALL);
    let block = |plugin: &mut Plugin<Active>, processor: &mut Processor| {
        let mut io = Io::<f32>::new(64);
        let mut audio = plugin.enter_on_main_thread(processor).unwrap().0;
        gain(&mut audio, &mut io, Opts::default()).unwrap();
    };
    block(&mut plugin, &mut processor);
    block(&mut plugin, &mut processor);
    assert_eq!(processor.counts().wrong_thread_calls, 2);
    let (input, output) = capacities();
    let (mut plugin, mut second) = plugin
        .deactivate()
        .unwrap()
        .plugin
        .activate(input, output)
        .unwrap();
    assert_eq!(second.counts().wrong_thread_calls, 0, "a new activation");
    block(&mut plugin, &mut second);
    assert_eq!(second.counts().wrong_thread_calls, 1);
    assert_eq!(processor.counts().wrong_thread_calls, 2, "final");
}

#[test]
fn starting_and_stopping_processing_reach_the_plugin_once_each_change() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let _ = lib.records();
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    audio.stop_processing().unwrap();
    assert!(!audio.is_processing());
    audio.start_processing().unwrap();
    assert!(audio.is_processing());
    audio.start_processing().unwrap();
    drop(audio);
    // Processing is the plugin's state, not the role holder's: the next holder finds it on.
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    assert!(audio.is_processing());
    audio.start_processing().unwrap();
    audio.stop_processing().unwrap();
    audio.stop_processing().unwrap();
    assert_eq!(
        set_processing(&lib),
        [1, 0],
        "the plugin saw each change once"
    );
}

/// The `setProcessing` arguments the plugin saw since its records were last read, in order.
fn set_processing(lib: &Lib) -> Vec<i64> {
    lib.records()
        .iter()
        .filter(|r| r.kind == kind::SET_PROCESSING)
        .map(|r| r.a)
        .collect()
}

#[test]
fn reset_stops_and_restarts_a_processing_plugin_and_calls_nothing_otherwise() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    let _ = lib.records();
    audio.reset().unwrap();
    assert_eq!(set_processing(&lib), [0i64; 0]);
    audio.start_processing().unwrap();
    audio.reset().unwrap();
    assert!(audio.is_processing(), "as before the reset");
    assert_eq!(set_processing(&lib), [1, 0, 1]);

    lib.set_result(call::SET_PROCESSING, kResultFalse);
    assert_eq!(audio.reset().unwrap_err().kind(), ErrorKind::Refused);
    assert!(
        audio.is_processing(),
        "the stop was refused: nothing changed"
    );
    assert_eq!(set_processing(&lib), [0], "no restart after a refused stop");
}

#[test]
fn a_refused_setprocessing_leaves_the_role_as_it_was() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    lib.set_result(call::SET_PROCESSING, kResultFalse);
    let refused = audio.start_processing().unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Refused);
    assert_eq!(refused.tresult(), Some(kResultFalse));
    assert!(!audio.is_processing());
    lib.set_result(call::SET_PROCESSING, NO_OVERRIDE);
    audio.start_processing().unwrap();
    lib.set_result(call::SET_PROCESSING, kResultFalse);
    assert_eq!(
        audio.stop_processing().unwrap_err().kind(),
        ErrorKind::Refused
    );
    assert!(audio.is_processing(), "the plugin did not stop");
    lib.set_result(call::SET_PROCESSING, NO_OVERRIDE);
    audio.stop_processing().unwrap();
}

#[test]
fn enter_while_the_role_is_held_is_busy() {
    let Rig {
        mut processor,
        mut plugin,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    // Forgetting the role leaves it held, as its docs say: the borrow ends and the lock stays.
    std::mem::forget(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    let busy = plugin.enter_on_main_thread(&mut processor).unwrap_err();
    assert_eq!(busy.kind(), ErrorKind::Busy);
    assert_eq!(call_of(&busy), "take the audio-thread role");
    // The plugin is left with its role held: nothing here may end it.
    std::mem::forget(plugin);
}

#[test]
fn deactivate_after_this_thread_forgot_its_role_is_busy_and_returns_the_plugin() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    std::mem::forget(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    let _ = lib.records();
    let failed = plugin.deactivate().unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Busy);
    assert_eq!(call_of(failed.error()), "deactivate");
    assert!(
        lib.of_kind(kind::SET_ACTIVE).is_empty(),
        "the plugin was not deactivated"
    );
    std::mem::forget(failed.into_inner());
}

#[test]
fn close_after_this_thread_forgot_its_role_returns_the_plugin_untouched() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    std::mem::forget(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    let _ = lib.records();
    let failed = plugin.close().unwrap_err();
    assert_eq!(failed.error().kind(), ErrorKind::Busy);
    let plugin = failed.into_inner();
    let records = lib.records();
    assert!(
        records.iter().all(|r| r.kind != kind::SET_ACTIVE
            && r.kind != kind::TERMINATE
            && r.kind != kind::DESTROY),
        "nothing was torn down: {records:?}"
    );
    // The role is held for good, and a drop here would leak (a debug build asserts): leak it explicitly.
    std::mem::forget(plugin);
}

/// What the plugin of `lib` was told of its component's lifecycle, oldest first.
fn lifecycle_calls(lib: &Lib) -> Vec<(u32, i64)> {
    calls_of(
        &lib.records(),
        role::GAIN,
        &[kind::SET_PROCESSING, kind::SET_ACTIVE, kind::TERMINATE],
    )
}

#[test]
fn a_plugin_taken_out_of_the_borrow_and_dropped_under_the_role_is_torn_down_when_the_role_ends() {
    let Rig {
        mut processor,
        plugin: mut first,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let Rig {
        processor: _second_processor,
        plugin: second,
        lib: _second_lib,
    } = rig::<f32>(GAIN_CLASS);
    {
        let (mut audio, half) = first.enter_on_main_thread(&mut processor).unwrap();
        audio.start_processing().unwrap();
        // The borrow guards the place, not the value: `replace` hands the plugin back by value.
        let taken = std::mem::replace(half, second);
        drop(taken);
        let during = lifecycle_calls(&lib);
        assert!(
            !during.contains(&(kind::SET_ACTIVE, 0)) && !during.contains(&(kind::TERMINATE, 0)),
            "nothing is torn down under the role it uses: {during:?}"
        );
        drop(audio);
    }
    let calls = lifecycle_calls(&lib);
    assert!(
        // `lifecycle_calls` above drained the records up to the end of the role.
        calls
            == [
                (kind::SET_PROCESSING, 0),
                (kind::SET_ACTIVE, 0),
                (kind::TERMINATE, 0),
            ],
        "the role ended: stop, deactivate, destroy, in a drop's order: {calls:?}"
    );
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
    assert_no_illegal(&lib.records());
}

#[test]
fn the_deferred_teardown_runs_while_the_thread_unwinds() {
    let Rig {
        mut processor,
        plugin: mut first,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let Rig {
        processor: _second_processor,
        plugin: second,
        lib: _second_lib,
    } = rig::<f32>(GAIN_CLASS);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let (mut audio, half) = first.enter_on_main_thread(&mut processor).unwrap();
        audio.start_processing().unwrap();
        let _taken = std::mem::replace(half, second);
        // `_taken` drops first (parked), then `audio` (the teardown), while this thread unwinds.
        panic!("an unrelated panic");
    }));
    assert!(unwound.is_err());
    let calls = lifecycle_calls(&lib);
    assert!(
        calls.ends_with(&[
            (kind::SET_PROCESSING, 0),
            (kind::SET_ACTIVE, 0),
            (kind::TERMINATE, 0),
        ]),
        "torn down in order, without aborting: {calls:?}"
    );
}

#[test]
fn a_plugin_dropped_under_a_forgotten_audio_thread_is_leaked_not_torn_down() {
    let Rig {
        mut processor,
        plugin: mut first,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let Rig {
        processor: _second_processor,
        plugin: second,
        lib: _second_lib,
    } = rig::<f32>(GAIN_CLASS);
    let (audio, half) = first.enter_on_main_thread(&mut processor).unwrap();
    drop(std::mem::replace(half, second));
    std::mem::forget(audio);
    drop(processor);
    let calls = lifecycle_calls(&lib);
    assert!(
        !calls.contains(&(kind::TERMINATE, 0)),
        "the instance is never torn down under a role that never ends: {calls:?}"
    );
}

#[test]
fn enter_on_the_plugins_own_thread_is_the_named_main_thread_error() {
    let Rig {
        mut processor,
        mut plugin,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    let error = processor.enter().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MainThread);
    assert_eq!(call_of(&error), "take the audio-thread role");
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
fn enter_on_main_thread_refuses_the_processor_of_another_plugin_and_of_an_earlier_activation() {
    let Rig {
        processor: _first_processor,
        plugin: mut first,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    let Rig {
        processor: mut second_processor,
        plugin: mut second,
        lib: _second_lib,
    } = rig::<f32>(GAIN_CLASS);
    let error = first
        .enter_on_main_thread(&mut second_processor)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(call_of(&error), "take the audio-thread role");
    assert!(
        second.enter_on_main_thread(&mut second_processor).is_ok(),
        "the refusal took nothing: the processor's own plugin enters"
    );
    // An earlier activation's processor is not the plugin's current one.
    let Rig {
        processor: mut old,
        plugin,
        lib: _old_lib,
    } = rig::<f32>(GAIN_CLASS);
    let plugin = plugin.deactivate().expect("deactivate").plugin;
    let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    plugin.activate_default_buses().unwrap();
    let (input, output) = capacities();
    let (mut plugin, _new) = plugin.activate(input, output).unwrap();
    assert_eq!(
        plugin.enter_on_main_thread(&mut old).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}

#[test]
fn close_while_another_thread_holds_the_role_returns_the_plugin_until_it_lets_go() {
    let Rig {
        processor,
        plugin,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    let (entered, entered_rx) = mpsc::channel();
    let (release, release_rx) = mpsc::channel::<()>();
    let audio_thread = std::thread::spawn(move || {
        let mut processor = processor;
        let audio = processor.enter().unwrap();
        entered.send(()).unwrap();
        release_rx.recv().unwrap();
        drop(audio);
        processor
    });
    entered_rx.recv().unwrap();
    let failed = plugin.close().unwrap_err();
    let plugin = failed.into_inner();
    release.send(()).unwrap();
    let mut processor = audio_thread.join().unwrap();
    plugin.close().unwrap();
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
}

#[test]
fn enter_after_deactivation_and_after_the_plugin_is_gone_answers_gone() {
    let Rig {
        mut processor,
        plugin,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    let plugin = plugin.deactivate().expect("deactivate").plugin;
    let gone = processor.enter().unwrap_err();
    assert_eq!(gone.kind(), ErrorKind::Gone);
    assert_eq!(call_of(&gone), "take the audio-thread role");
    drop(plugin);
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
}

#[test]
fn deactivating_a_processing_plugin_stops_it_first() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();
    }
    let _ = lib.records();
    let _plugin = plugin.deactivate().expect("deactivate").plugin;
    let records = lib.records();
    let calls = calls_of(
        &records,
        role::GAIN,
        &[kind::SET_PROCESSING, kind::SET_ACTIVE],
    );
    assert_eq!(calls, [(kind::SET_PROCESSING, 0), (kind::SET_ACTIVE, 0)]);
    assert_no_illegal(&records);
}

#[test]
fn dropping_an_active_processing_plugin_stops_deactivates_terminates_and_destroys_in_order() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    {
        let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
        audio.start_processing().unwrap();
    }
    let _ = lib.records();
    drop(plugin);
    let records = lib.records();
    assert_no_illegal(&records);
    let stop = records
        .iter()
        .find(|r| r.kind == kind::SET_PROCESSING && r.a == 0)
        .unwrap()
        .x;
    let deactivate = records
        .iter()
        .find(|r| r.kind == kind::SET_ACTIVE && r.a == 0)
        .unwrap()
        .x;
    let disconnect = records
        .iter()
        .filter(|r| r.kind == kind::DISCONNECT)
        .map(|r| r.x)
        .fold(f64::MAX, f64::min);
    let terminate_component = seq_of(&records, kind::TERMINATE, role::GAIN);
    let terminate_controller = seq_of(&records, kind::TERMINATE, role::CONTROLLER);
    let destroy_component = seq_of(&records, kind::DESTROY, role::GAIN);
    let destroy_controller = seq_of(&records, kind::DESTROY, role::CONTROLLER);
    let order = [
        stop,
        deactivate,
        disconnect,
        terminate_component,
        terminate_controller,
    ];
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "setProcessing(false), setActive(false), disconnect, terminate the component, terminate the controller: {order:?}"
    );
    assert!(terminate_component < destroy_component);
    assert!(terminate_controller < destroy_controller);
    assert_eq!(
        records
            .iter()
            .filter(|r| r.kind == kind::DISCONNECT)
            .count(),
        2,
        "both sides of the connection are disconnected"
    );
    assert_eq!(processor.enter().unwrap_err().kind(), ErrorKind::Gone);
}

#[test]
fn nothing_of_the_plugin_survives_its_drop_and_the_module_exits_with_the_last_holder() {
    let lib = Lib::new();
    let module = lib.open();
    let counts = lib.counts();
    assert_eq!((counts.module_entry, counts.module_exit), (1, 0));
    assert_eq!((counts.factory_created, counts.factories_alive), (1, 1));
    let plugin = module
        .factory(marker())
        .create_plugin(
            &crate::fixture::class(GAIN_CLASS),
            &crate::fixture::host(),
            None,
        )
        .unwrap();
    let counts = lib.counts();
    assert_eq!(
        (counts.instances_created, counts.instances_alive),
        (2, 2),
        "the component and its controller"
    );
    drop(module);
    assert_eq!(
        lib.counts().module_exit,
        0,
        "the plugin keeps the library loaded"
    );
    drop(plugin);
    let counts = lib.counts();
    assert_eq!(counts.instances_alive, 0);
    assert_eq!(counts.factories_alive, 0);
    assert_eq!((counts.module_entry, counts.module_exit), (1, 1));
}

#[test]
fn a_single_component_plugin_is_initialized_terminated_and_connected_once_or_not_at_all() {
    let lib = Lib::new();
    let plugin = make(&lib, INSTRUMENT_CLASS);
    assert!(plugin.has_controller());
    let records = lib.records();
    assert_eq!(
        calls_of(&records, role::INSTRUMENT, &[kind::INITIALIZE]).len(),
        1
    );
    assert!(
        records
            .iter()
            .all(|r| r.kind != kind::CONNECT && r.kind != kind::DISCONNECT),
        "a single-component plugin is not connected"
    );
    // The component is its own controller, so it is handed the handler.
    assert_eq!(
        calls_of(&records, role::INSTRUMENT, &[kind::SET_COMPONENT_HANDLER]),
        [(kind::SET_COMPONENT_HANDLER, 1)]
    );
    drop(plugin);
    let records = lib.records();
    assert_no_illegal(&records);
    assert_eq!(
        calls_of(&records, role::INSTRUMENT, &[kind::TERMINATE]).len(),
        1,
        "terminated once, not once as a component and once as a controller"
    );
    assert_eq!(lib.counts().instances_alive, 0);
}

#[test]
fn a_refused_initialize_is_not_followed_by_terminate_and_the_object_is_released() {
    for (result, expected) in [
        (kResultFalse, ErrorKind::Refused),
        (kNotInitialized, ErrorKind::WrongState),
    ] {
        let lib = Lib::new();
        lib.set_result(call::INITIALIZE, result);
        let module = lib.open();
        let error = module
            .factory(marker())
            .create_plugin(
                &crate::fixture::class(GAIN_CLASS),
                &crate::fixture::host(),
                None,
            )
            .unwrap_err();
        assert_eq!(error.kind(), expected);
        assert_eq!(call_of(&error), "create the plugin");
        assert_eq!(error.tresult(), Some(result));
        let records = lib.records();
        assert!(
            records.iter().all(|r| r.kind != kind::TERMINATE),
            "the header releases an object whose initialize failed"
        );
        assert!(records.iter().any(|r| r.kind == kind::DESTROY));
        assert_eq!(lib.counts().instances_alive, 0);
    }
}

#[test]
fn a_failed_connection_terminates_what_was_initialized() {
    let lib = Lib::new();
    lib.set_result(call::CONNECT, kResultFalse);
    let module = lib.open();
    let error = module
        .factory(marker())
        .create_plugin(
            &crate::fixture::class(GAIN_CLASS),
            &crate::fixture::host(),
            None,
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(call_of(&error), "connect the components");
    let records = lib.records();
    assert_eq!(
        records.iter().filter(|r| r.kind == kind::TERMINATE).count(),
        2,
        "the component and the controller"
    );
    assert_eq!(lib.counts().instances_alive, 0);
}

#[test]
fn a_refused_controller_connect_is_a_connect_error_and_cleans_up() {
    let lib = Lib::new();
    lib.set_result(call::CONTROLLER_CONNECT, kResultFalse);
    let module = lib.open();
    let error = module
        .factory(marker())
        .create_plugin(
            &crate::fixture::class(GAIN_CLASS),
            &crate::fixture::host(),
            None,
        )
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Refused);
    assert_eq!(call_of(&error), "connect the components");
    assert_eq!(lib.counts().instances_alive, 0);
}

#[test]
fn the_connection_is_wired_component_first_and_the_controller_follows() {
    let lib = Lib::new();
    let _plugin = make(&lib, GAIN_CLASS);
    let records = lib.records();
    assert_no_illegal(&records);
    let connects: Vec<_> = records.iter().filter(|r| r.kind == kind::CONNECT).collect();
    assert_eq!(connects.len(), 2);
    assert_eq!(object_role(connects[0]), i64::from(role::GAIN));
    assert_eq!(object_role(connects[1]), i64::from(role::CONTROLLER));
    assert!(
        connects
            .iter()
            .all(|r| r.a == 1 && r.b == i64::from(kResultOk)),
        "each side is given a peer and answers kResultOk"
    );
    // getControllerClassId and setIoMode come after createInstance and before initialize.
    let init = seq_of(&records, kind::INITIALIZE, role::GAIN);
    assert!(seq_of(&records, kind::GET_CONTROLLER_CLASS_ID, role::GAIN) < init);
}

#[test]
fn a_close_that_did_not_happen_names_its_cause_once_and_gives_the_plugin_back() {
    use std::error::Error as _;
    let Rig {
        mut processor,
        mut plugin,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    // The `AudioThread` of `enter_on_main_thread` borrows the plugin: only a forgotten one keeps the role here.
    std::mem::forget(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    let failed = plugin.close().unwrap_err();
    assert_eq!(failed.to_string(), "the plugin was not closed");
    let cause = failed.source().expect("the cause is the source");
    assert_eq!(
        cause.to_string(),
        "close the plugin: the plugin's audio-thread role is held or one of its host callbacks is running"
    );
    assert_eq!(failed.error().kind(), ErrorKind::Busy);
    assert_eq!(call_of(failed.error()), "close the plugin");
    let (plugin, error) = failed.into_parts();
    assert_eq!(error.kind(), ErrorKind::Busy);
    std::mem::forget(plugin);
    // `?` in a function returning `Error` converts it (dropping the plugin).
    fn convert<S: tutti_vst3::State>(failed: tutti_vst3::Failed<S>) -> Error {
        failed.into()
    }
    let _ = convert::<tutti_vst3::Active>;
}

#[test]
fn a_two_component_plugin_whose_parts_lack_the_connection_interface_is_malformed_and_cleaned_up() {
    let lib = Lib::new();
    lib.set_exts(0);
    let module = lib.open();
    let factory = module.factory(marker());
    let error = factory
        .create_plugin(&class(GAIN_CLASS), &host(), None)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed);
    assert_eq!(call_of(&error), "create the plugin");
    assert_eq!(
        lib.counts().instances_alive,
        0,
        "what was created and initialized is terminated and released"
    );
    let records = lib.records();
    assert!(
        records.iter().filter(|r| r.kind == kind::TERMINATE).count() >= 2,
        "both parts were terminated"
    );
}

#[test]
fn an_interface_asked_for_by_id_is_a_counted_pointer_and_an_unknown_one_is_none() {
    use tutti_vst3::InterfaceId;
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS);
    let processor = InterfaceId::from_bytes(
        tutti_vst3_sys::Steinberg::Vst::IAudioProcessor_iid.map(|b| b as u8),
    );
    {
        let raw = plugin
            .raw_component_interface(&processor)
            .expect("an audio processor");
        assert_ne!(raw.as_ptr() as usize, 0);
    }
    assert!(
        plugin
            .raw_component_interface(&InterfaceId::from_inline_uid(1, 2, 3, 4))
            .is_none()
    );
    drop(plugin);
    assert_eq!(
        lib.counts().instances_alive,
        0,
        "the reference was given back"
    );
}

#[test]
fn the_raw_factory_is_the_modules_own_and_the_module_keeps_working() {
    let lib = Lib::new();
    let module = lib.open();
    let raw = module.raw_factory(marker());
    assert_ne!(raw.as_ptr() as usize, 0);
    assert_eq!(module.factory(marker()).class_infos().unwrap().len(), 4);
}

#[test]
fn a_plugin_names_the_class_it_was_created_from_in_every_state() {
    let lib = Lib::new();
    let module = lib.open();
    let factory = module.factory(marker());
    let listed = factory
        .class_info(&class(INSTRUMENT_CLASS))
        .expect("the factory lists the class");
    assert_ne!(listed.id, class(GAIN_CLASS), "the two classes differ");
    let plugin = factory
        .create_plugin(&class(INSTRUMENT_CLASS), &host(), None)
        .unwrap();
    assert_eq!(plugin.class_id(), &class(INSTRUMENT_CLASS));
    assert_eq!(plugin.class_info(), &listed);
    let plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    assert_eq!(plugin.class_info(), &listed);
    let (input, output) = capacities();
    let (plugin, _processor) = plugin.activate(input, output).unwrap();
    assert_eq!(plugin.class_id(), &class(INSTRUMENT_CLASS));
}

#[test]
fn the_debug_text_of_a_view_names_the_plugin_it_belongs_to() {
    let mut rig = rig::<f32>(GAIN_CLASS);
    let id = format!("{:?}", rig.plugin.id());
    let shows = |text: String, what: &str| {
        assert!(text.contains(&id), "{what} shows its plugin ({id}): {text}");
    };
    shows(format!("{:?}", rig.plugin.params().unwrap()), "params");
    shows(format!("{:?}", rig.plugin.state()), "state");
    shows(format!("{:?}", rig.plugin.messaging()), "messaging");
    shows(format!("{:?}", rig.processor), "the processor");
    assert!(
        format!("{:?}", rig.plugin.take_edits()).contains("left"),
        "the edits show how many are left"
    );
    #[cfg(target_os = "linux")]
    {
        let run_loop = rig.plugin.run_loop();
        assert!(format!("{run_loop:?}").contains("timers"));
    }
}
