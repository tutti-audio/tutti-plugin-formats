//! The claims the crate guide makes about threads and errors that no other suite pins.

use std::error::Error as _;
use std::sync::mpsc;

use tutti_param::ParamId;
use tutti_vst3::ErrorKind;
use tutti_vst3::host::{HostEvent, HostExtensions};
use tutti_vst3::module::Module;
use tutti_vst3_test_plugin::{GAIN_CLASS, call, ext, fault, host_call, kind};

use crate::blocks::{Io, Opts, gain};
use crate::fixture::{
    Bare, Lib, Rig, call_of, capacities, host, make, make_with, marker, rig, setup,
};

#[test]
fn the_handback_errors_print_a_fixed_text_and_the_cause_is_their_source() {
    let lib = Lib::new();
    lib.set_fault(fault::NO_32_BIT);
    let failed = make(&lib, GAIN_CLASS)
        .configure::<f32>(setup())
        .unwrap_err();
    assert_eq!(failed.to_string(), "the plugin was not configured");
    assert_eq!(
        failed.source().unwrap().to_string(),
        failed.error().to_string()
    );

    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS).configure::<f32>(setup()).unwrap();
    lib.set_result(call::SET_ACTIVE, tutti_vst3_sys::Steinberg::kResultFalse);
    let (events, changes) = capacities();
    let failed = plugin.activate(events, changes).unwrap_err();
    assert_eq!(failed.to_string(), "the plugin was not activated");
    assert_eq!(
        failed.source().unwrap().to_string(),
        failed.error().to_string()
    );
    assert_eq!(failed.error().kind(), ErrorKind::Refused);

    let Rig {
        mut processor,
        mut plugin,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    // The `AudioThread` of `enter_on_main_thread` borrows the plugin, so only a forgotten one keeps the role here.
    std::mem::forget(plugin.enter_on_main_thread(&mut processor).unwrap().0);
    let failed = plugin.deactivate().unwrap_err();
    assert_eq!(failed.to_string(), "the plugin was not deactivated");
    assert_eq!(
        failed.source().unwrap().to_string(),
        failed.error().to_string()
    );
    assert_eq!(failed.error().kind(), ErrorKind::Busy);
    std::mem::forget(failed.into_inner());
}

#[test]
fn an_incompatible_module_ends_open_before_any_factory_exists() {
    // The two `Incompatible` sites of `Module::open` are before `GetPluginFactory` answers, so the error has
    // no plugin version to name (the binding has no `plugin_version`).
    let bare = Bare::new(true, true, false);
    let error = Module::open(marker(), &bare.bundle).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Incompatible);
    assert_eq!(call_of(&error), "open the module");
}

#[test]
fn the_main_thread_works_while_the_audio_thread_holds_the_role_and_deactivate_waits_for_the_block()
{
    const BLOCKS: usize = 50;
    let Rig {
        processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let (entered, entered_rx) = mpsc::channel();
    let audio_thread = std::thread::spawn(move || {
        let mut processor = processor;
        {
            let mut audio = processor.enter().unwrap();
            audio.start_processing().unwrap();
            entered.send(()).unwrap();
            let mut io = Io::<f32>::new(64);
            for _ in 0..BLOCKS {
                gain(&mut audio, &mut io, Opts::default()).unwrap();
            }
        }
        processor
    });
    entered_rx.recv().unwrap();
    // None of these takes the role's lock.
    let _ = plugin.take_notices();
    let _ = plugin.params().unwrap().value(ParamId::new(7)).unwrap();
    let mut blob = std::io::Cursor::new(Vec::new());
    plugin.state().save_component(&mut blob).unwrap();
    plugin.latency().unwrap();
    plugin.deactivate().unwrap();
    let processor = audio_thread.join().unwrap();
    let records = lib.records();
    let processed: Vec<f64> = records
        .iter()
        .filter(|r| r.kind == kind::PROCESS)
        .map(|r| r.x)
        .collect();
    let deactivated = records
        .iter()
        .find(|r| r.kind == kind::SET_ACTIVE && r.a == 0)
        .expect("setActive(false)")
        .x;
    assert_eq!(processed.len(), BLOCKS, "every block ran");
    assert!(
        processed.iter().all(|at| *at < deactivated),
        "setActive(false) came after the last block"
    );
    drop(processor);
}

#[test]
fn a_block_the_binding_or_the_plugin_refuses_is_counted_and_one_before_start_is_not() {
    use tutti_vst3_sys::Steinberg::kResultFalse;
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(64);
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    let before = gain(&mut audio, &mut io, Opts::default()).unwrap_err();
    assert_eq!(before.kind(), ErrorKind::NotProcessing);
    audio.start_processing().unwrap();
    lib.set_result(call::PROCESS, kResultFalse);
    let refused = gain(&mut audio, &mut io, Opts::default()).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Refused);
    drop(audio);
    assert_eq!(processor.counts().blocks_lost.total(), 1);
}

#[test]
fn the_app_drains_while_its_thread_holds_the_audio_role_and_a_plugin_callback_there_is_counted() {
    // The offline path: one thread is the main thread and holds the `AudioThread`. The app's own calls are
    // main-thread calls and are not counted; a host callback the plugin makes inside `process` is not
    // allowed during processing (`[UI-thread]` in the header), so it is refused and counted.
    let lib = Lib::new();
    let mut plugin = make_with(
        &lib,
        GAIN_CLASS,
        &host().with_extensions(HostExtensions::COMPONENT_HANDLER_2),
    )
    .configure::<f32>(setup())
    .unwrap();
    plugin.activate_default_buses().unwrap();
    let (events, changes) = capacities();
    let (mut plugin, mut processor) = plugin.activate(events, changes).unwrap();
    // A command and an edit queued before the block, on the main thread.
    assert_eq!(
        lib.host_call(host_call::REQUEST_OPEN_EDITOR, 0, 0.0).0,
        tutti_vst3_sys::Steinberg::kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::PERFORM_EDIT, i64::from(crate::blocks::GAIN), 0.5)
            .0,
        tutti_vst3_sys::Steinberg::kResultOk
    );
    let (mut audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    audio.start_processing().unwrap();
    assert_eq!(
        half.host_events().collect::<Vec<_>>(),
        [HostEvent::OpenEditor {
            name: "editor".to_owned()
        }]
    );
    assert_eq!(half.take_edits().len(), 1);
    assert_eq!(
        half.counts().wrong_thread_calls,
        0,
        "the app's own drain is not counted"
    );
    // The app's own call between blocks, on the thread that holds the role, is a main-thread call too.
    assert_eq!(
        lib.host_call(host_call::REQUEST_OPEN_EDITOR, 0, 0.0).0,
        tutti_vst3_sys::Steinberg::kResultOk
    );
    assert_eq!(half.host_events().count(), 1);
    assert_eq!(half.counts().wrong_thread_calls, 0);
    // The plugin's callback inside `process`: refused, counted, not acted on.
    lib.set_exts(ext::CONNECTION_POINT | ext::PROCESS_HOST_CALL);
    gain(&mut audio, &mut Io::<f32>::new(64), Opts::default()).unwrap();
    // It happened on the audio thread, so the processor's counts hold it and the plugin's do not: the two
    // readings never count one call twice.
    assert_eq!(audio.counts().wrong_thread_calls, 1);
    assert_eq!(half.counts().wrong_thread_calls, 0);
    assert_eq!(half.host_events().count(), 0);
    audio.stop_processing().unwrap();
    drop(audio);
    plugin.deactivate().unwrap();
}

#[test]
fn a_lost_command_and_a_refused_edit_move_their_own_counters_only() {
    let lib = Lib::new();
    let host = tutti_vst3::host::Host::new(marker(), "tests")
        .unwrap()
        .with_command_capacity(1)
        .with_edit_capacity(0);
    let plugin = make_with(&lib, GAIN_CLASS, &host);
    for id in 0..3 {
        lib.host_call(host_call::BEGIN_EDIT, id, 0.0);
    }
    assert_eq!(plugin.counts().host_events_lost.lost, 2);
    assert_eq!(plugin.counts().host_events_lost.refused, 0);
    assert_eq!(plugin.counts().edits_lost, tutti_units::Losses::default());
    // An id the controller does not list has no slot (no slack): refused, a different counter.
    lib.host_call(host_call::PERFORM_EDIT, 4000, 0.5);
    assert_eq!(plugin.counts().edits_lost.refused, 1);
    assert_eq!(plugin.counts().edits_lost.lost, 0);
    assert_eq!(plugin.counts().host_events_lost.lost, 2, "unchanged");
}

#[test]
fn what_the_plugin_writes_past_the_activation_capacity_is_refused_to_it_and_counted() {
    use tutti_units::Losses;
    use tutti_vst3::events::EventCapacity;
    use tutti_vst3::param_changes::ChangeCapacity;
    use tutti_vst3::process::{OutChanges, OutEvents};
    use tutti_vst3_test_plugin::INSTRUMENT_CLASS;

    // Parameter points: no queue is reserved, so the meter's point is refused to the plugin.
    let mut rig =
        crate::fixture::rig_with::<f32>(Lib::new(), GAIN_CLASS, setup(), ChangeCapacity::new(0, 8));
    let mut io = Io::<f32>::new(crate::fixture::FRAMES);
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    gain(
        &mut audio,
        &mut io,
        Opts {
            out_changes: Some(&mut out),
            ..Opts::default()
        },
    )
    .unwrap();
    drop(audio);
    assert_eq!(rig.processor.counts().changes_lost, Losses::refused(1));
    assert_eq!(out.iter().count(), 0, "nothing the plugin wrote is kept");

    // Events: room for one, and the plugin writes two good note-ons.
    let lib = Lib::new();
    lib.set_fault(fault::OUT_EVENT_PPQ_BACKWARDS);
    let mut plugin = make(&lib, INSTRUMENT_CLASS)
        .configure::<f32>(setup())
        .unwrap();
    plugin.activate_default_buses().unwrap();
    let (mut plugin, mut processor) = plugin
        .activate(EventCapacity::new(1, 64), ChangeCapacity::new(4, 8))
        .unwrap();
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 64));
    let mut samples = Vec::<f32>::new();
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
    audio.start_processing().unwrap();
    crate::blocks::Synth {
        frames: crate::fixture::FRAMES,
        events: &[],
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut samples,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    assert_eq!(out_events.len(), 1);
    assert_eq!(processor.counts().events_lost, Losses::refused(1));
}

#[test]
fn a_host_name_that_is_empty_or_over_127_units_is_invalid_input() {
    use tutti_vst3::host::Host;
    for name in [String::new(), "x".repeat(128)] {
        let error = Host::new(marker(), &name).expect_err("refused");
        assert_eq!(error.kind(), ErrorKind::InvalidInput);
        assert_eq!(call_of(&error), "create the host");
    }
    assert!(Host::new(marker(), &"x".repeat(127)).is_ok());
    // Units, not bytes: 127 two-byte characters fit.
    assert!(Host::new(marker(), &"\u{e9}".repeat(127)).is_ok());
}
