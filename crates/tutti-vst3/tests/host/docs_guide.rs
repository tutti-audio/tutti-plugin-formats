//! The claims the crate guide makes about threads and errors that no other suite pins.

use std::error::Error as _;
use std::sync::mpsc;

use tutti_units::ParamId;
use tutti_vst3::{ErrorKind, Operation};
use tutti_vst3::module::Module;
use tutti_vst3_test_plugin::{GAIN_CLASS, call, fault, kind};

use crate::blocks::{Io, Opts, gain};
use crate::fixture::{Bare, Lib, Rig, capacities, make, marker, rig, setup};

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
