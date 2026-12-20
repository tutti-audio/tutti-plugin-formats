//! The claims the crate guide makes about threads and errors that no other suite pins.

use std::error::Error as _;
use std::sync::mpsc;

use tutti_units::ParamId;
use tutti_vst3::host::{HostEvent, HostExtensions};
use tutti_vst3::module::Module;
use tutti_vst3::{ErrorKind, Operation};
use tutti_vst3_test_plugin::{GAIN_CLASS, call, fault, host_call, kind};

use crate::blocks::{Io, Opts, gain};
use crate::fixture::{Bare, Lib, Rig, capacities, host, make, make_with, marker, rig, setup};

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
        plugin,
        lib: _lib,
    } = rig::<f32>(GAIN_CLASS);
    let _held = processor.enter().unwrap();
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
    assert_eq!(error.operation(), Operation::Open);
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
        plugin: _plugin,
        lib,
    } = rig::<f32>(GAIN_CLASS);
    let mut io = Io::<f32>::new(64);
    let mut audio = processor.enter().unwrap();
    let before = gain(&mut audio, &mut io, Opts::default()).unwrap_err();
    assert_eq!(before.kind(), ErrorKind::NotProcessing);
    audio.start_processing().unwrap();
    lib.set_result(call::PROCESS, kResultFalse);
    let refused = gain(&mut audio, &mut io, Opts::default()).unwrap_err();
    assert_eq!(refused.kind(), ErrorKind::Refused);
    drop(audio);
    assert_eq!(processor.refused_blocks().total(), 1);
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
        &host().offer(HostExtensions::COMPONENT_HANDLER_2),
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
    let mut audio = processor.enter().unwrap();
    audio.start_processing().unwrap();
    assert_eq!(
        plugin.next_host_event(),
        Some(HostEvent::OpenEditor {
            name: "editor".to_owned()
        })
    );
    assert_eq!(plugin.edits().len(), 1);
    assert_eq!(
        plugin.misthreaded(),
        0,
        "the app's own drain is not counted"
    );
    // The plugin's callback on the thread that is processing: refused, counted, not acted on.
    assert_eq!(
        lib.host_call(host_call::REQUEST_OPEN_EDITOR, 0, 0.0).0,
        tutti_vst3_sys::Steinberg::kResultFalse
    );
    assert_eq!(plugin.misthreaded(), 1);
    assert_eq!(plugin.next_host_event(), None);
    audio.stop_processing().unwrap();
    drop(audio);
    plugin.deactivate().unwrap();
}
