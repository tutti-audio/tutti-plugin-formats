//! The two state blobs: saving, loading, the controller's sync, the stream's context and its misuse.

use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use tutti_vst3::ext::state::{StateContext, StateType};
use tutti_vst3::plugin::{Inactive, Plugin};
use tutti_vst3::{ErrorKind, Operation};
use tutti_vst3_sys::Steinberg::{kInternalError, kNotImplemented, kResultFalse};
use tutti_vst3_test_plugin::{
    CONTROLLER_STATE, GAIN_CLASS, INSTRUMENT_CLASS, call, fault, kind, which,
};

use crate::fixture::{Lib, make};

fn gain() -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    (lib, plugin)
}

fn text(lib: &Lib) -> Vec<String> {
    let mut all = Vec::new();
    while let Some(t) = lib.take_text() {
        all.push(String::from_utf16(&t).unwrap());
    }
    all
}

#[test]
fn both_blobs_are_what_the_plugin_wrote() {
    let (_lib, mut plugin) = gain();
    let mut component = Cursor::new(Vec::new());
    plugin.state().save_component(&mut component).unwrap();
    assert_eq!(component.into_inner(), 1.0f32.to_le_bytes());
    let mut controller = Cursor::new(Vec::new());
    plugin.state().save_controller(&mut controller).unwrap();
    assert_eq!(controller.into_inner(), CONTROLLER_STATE.to_le_bytes());
}

#[test]
fn a_blob_larger_than_a_buffer_arrives_whole() {
    let (lib, mut plugin) = gain();
    let blob: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    lib.set_state(0, &blob);
    let mut out = Cursor::new(Vec::new());
    plugin.state().save_component(&mut out).unwrap();
    assert_eq!(out.into_inner(), blob);
    plugin.state().load(&mut blob.as_slice(), None).unwrap();
    assert_eq!(lib.received_state(which::COMPONENT).unwrap(), blob);
}

#[test]
fn a_load_gives_the_component_blob_to_both_halves_and_the_controller_blob_to_the_controller() {
    let (lib, mut plugin) = gain();
    let component = 1.5f32.to_le_bytes();
    let controller = [1u8, 2, 3, 4, 5];
    plugin
        .state()
        .load(&mut component.as_slice(), Some(&mut controller.as_slice()))
        .unwrap();
    assert_eq!(lib.received_state(which::COMPONENT).unwrap(), component);
    assert_eq!(
        lib.received_state(which::CONTROLLER_COMPONENT).unwrap(),
        component,
        "setComponentState gets the same bytes"
    );
    assert_eq!(lib.received_state(which::CONTROLLER).unwrap(), controller);
    // The order: the component, then the controller's sync, then its own state.
    let order: Vec<u32> = lib
        .records()
        .iter()
        .map(|r| r.kind)
        .filter(|k| {
            [
                kind::COMP_SET_STATE,
                kind::CTRL_SET_COMPONENT_STATE,
                kind::CTRL_SET_STATE,
            ]
            .contains(k)
        })
        .collect();
    assert_eq!(
        order,
        [
            kind::COMP_SET_STATE,
            kind::CTRL_SET_COMPONENT_STATE,
            kind::CTRL_SET_STATE
        ]
    );
}

#[test]
fn the_controller_follows_the_component_blob() {
    let (_lib, mut plugin) = gain();
    plugin
        .state()
        .load(&mut 1.5f32.to_le_bytes().as_slice(), None)
        .unwrap();
    let value = plugin
        .params()
        .unwrap()
        .value(tutti_units::ParamId::new(7))
        .unwrap();
    assert_eq!(
        value.get(),
        0.75,
        "the controller's gain is the blob's, normalized"
    );
}

#[test]
fn an_empty_blob_does_not_call_the_plugin_for_its_part() {
    let (lib, mut plugin) = gain();
    plugin
        .state()
        .load(&mut [].as_slice(), Some(&mut [].as_slice()))
        .unwrap();
    assert!(lib.of_kind(kind::COMP_SET_STATE).is_empty());
    assert!(lib.of_kind(kind::CTRL_SET_COMPONENT_STATE).is_empty());
    assert!(lib.of_kind(kind::CTRL_SET_STATE).is_empty());
}

#[test]
fn not_implemented_from_get_state_is_an_empty_blob() {
    let (lib, mut plugin) = gain();
    lib.set_result(call::COMP_GET_STATE, kNotImplemented);
    lib.set_result(call::CTRL_GET_STATE, kNotImplemented);
    let mut out = Cursor::new(Vec::new());
    plugin.state().save_component(&mut out).unwrap();
    plugin.state().save_controller(&mut out).unwrap();
    assert_eq!(
        out.into_inner(),
        [1.0f32.to_le_bytes(), CONTROLLER_STATE.to_le_bytes()].concat(),
        "the plugin wrote before it answered; the answer is not a failure"
    );
}

#[test]
fn not_implemented_from_set_state_is_not_a_failure_and_a_refusal_is() {
    let (lib, mut plugin) = gain();
    lib.set_result(call::COMP_SET_STATE, kNotImplemented);
    plugin.state().load(&mut [1u8; 4].as_slice(), None).unwrap();
    lib.set_result(call::COMP_SET_STATE, kResultFalse);
    let e = plugin
        .state()
        .load(&mut [1u8; 4].as_slice(), None)
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.operation(), e.tresult()),
        (ErrorKind::Refused, Operation::StateLoad, Some(kResultFalse))
    );
    lib.set_result(call::COMP_SET_STATE, 0);
    lib.set_result(call::CTRL_SET_STATE, kInternalError);
    let e = plugin
        .state()
        .load(&mut [1u8; 4].as_slice(), Some(&mut [2u8; 4].as_slice()))
        .unwrap_err();
    assert_eq!(e.tresult(), Some(kInternalError));
    let e = {
        lib.set_result(call::CTRL_GET_STATE, kResultFalse);
        plugin
            .state()
            .save_controller(&mut Cursor::new(Vec::new()))
            .unwrap_err()
    };
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::Refused, Operation::StateSave)
    );
}

#[test]
fn a_single_component_plugin_has_one_state() {
    let lib = Lib::new();
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    let e = plugin
        .state()
        .save_controller(&mut Cursor::new(Vec::new()))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    let e = plugin
        .state()
        .load(&mut [1u8; 4].as_slice(), Some(&mut [1u8; 4].as_slice()))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(
        lib.of_kind(kind::COMP_SET_STATE).is_empty(),
        "the plugin was not called"
    );
    plugin.state().load(&mut [1u8; 4].as_slice(), None).unwrap();
    assert_eq!(lib.of_kind(kind::COMP_SET_STATE).len(), 1);
    assert!(
        lib.of_kind(kind::CTRL_SET_COMPONENT_STATE).is_empty(),
        "one object, one state"
    );
}

struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("the disk is gone"))
    }
}

struct Panicking;

impl Read for Panicking {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        panic!("reader panic")
    }
}

#[test]
fn a_reader_that_fails_or_panics_leaves_the_plugin_uncalled() {
    let (lib, mut plugin) = gain();
    let e = plugin.state().load(&mut Failing, None).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io);
    assert!(
        std::error::Error::source(&e)
            .unwrap()
            .to_string()
            .contains("disk")
    );
    let e = plugin
        .state()
        .load(&mut [1u8; 4].as_slice(), Some(&mut Failing))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io);
    let e = plugin.state().load(&mut Panicking, None).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Panicked);
    assert!(lib.of_kind(kind::COMP_SET_STATE).is_empty());
}

struct FailingWriter;

impl Write for FailingWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("full"))
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for FailingWriter {
    fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
        Ok(0)
    }
}

#[test]
fn a_writer_that_fails_is_the_cause_whatever_the_plugin_answered() {
    let (_lib, mut plugin) = gain();
    let e = plugin
        .state()
        .save_component(&mut FailingWriter)
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::Io, Operation::StateSave)
    );
}

#[test]
fn a_negative_or_null_read_is_named_and_the_stream_reads_nothing_more() {
    for (bit, kind) in [
        (fault::STATE_READ_NEGATIVE, ErrorKind::Malformed),
        (fault::STATE_READ_NULL, ErrorKind::Malformed),
    ] {
        let (lib, mut plugin) = gain();
        lib.set_fault(bit);
        let blob = [7u8, 8, 9, 10];
        let e = plugin.state().load(&mut blob.as_slice(), None).unwrap_err();
        assert_eq!(
            (e.kind(), e.operation()),
            (kind, Operation::StateLoad),
            "{bit:#x}: {e}"
        );
        // A refused stream reads nothing more.
        assert_eq!(
            lib.received_state(which::COMPONENT).unwrap(),
            [] as [u8; 0],
            "{bit:#x}"
        );
    }
}

#[test]
fn a_stream_used_from_a_thread_of_the_plugins_own_is_refused_and_named() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::STATE_FROM_THREAD);
    let mut out = Cursor::new(Vec::new());
    let e = plugin.state().save_component(&mut out).unwrap_err();
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::InvalidInput, Operation::StateSave)
    );
    assert!(
        out.get_ref().is_empty(),
        "a write from another thread did not reach the writer"
    );
    let e = plugin
        .state()
        .load(&mut [5u8; 4].as_slice(), None)
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::InvalidInput, Operation::StateLoad)
    );
    assert_eq!(lib.received_state(which::COMPONENT).unwrap(), [] as [u8; 0]);
}

#[test]
fn a_stream_the_plugin_keeps_is_inert_after_the_call() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::STATE_KEEP_STREAM);
    let mut out = Cursor::new(Vec::new());
    plugin.state().save_component(&mut out).unwrap();
    let written = out.get_ref().clone();
    assert_ne!(lib.state_late_write(), 0, "the host refuses a late write");
    assert_eq!(out.into_inner(), written, "and nothing reached the writer");
    lib.state_release();
}

#[test]
fn a_plain_stream_has_no_context() {
    let (lib, mut plugin) = gain();
    plugin
        .state()
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    let records = lib.of_kind(kind::STREAM_CONTEXT);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].a, 0, "no IStreamAttributes");
}

#[test]
fn a_context_reaches_the_plugin_through_the_stream() {
    let (lib, mut plugin) = gain();
    let context = StateContext::new(StateType::TrackPreset)
        .with_name("Lead")
        .with_file_name("lead.vstpreset")
        .with_file_path("/presets/lead.vstpreset");
    plugin
        .state()
        .save_component_with(&context, &mut Cursor::new(Vec::new()))
        .unwrap();
    let all = lib.records();
    let of = |k: u32| {
        all.iter()
            .filter(|r| r.kind == k)
            .cloned()
            .collect::<Vec<_>>()
    };
    let records = of(kind::STREAM_CONTEXT);
    assert_eq!(records[0].a, 1);
    assert_eq!(records[0].b, 0, "getFileName answered kResultOk");
    let attrs = of(kind::STREAM_CONTEXT_ATTR);
    assert_eq!(attrs.len(), 4);
    assert!(
        attrs.iter().all(|r| r.b == 0),
        "every key is set: {attrs:?}"
    );
    let texts = text(&lib);
    assert_eq!(
        texts[texts.len() - 5..],
        [
            "lead.vstpreset",
            "TrackPreset",
            "Lead",
            "lead.vstpreset",
            "/presets/lead.vstpreset"
        ]
    );
}

#[test]
fn a_context_with_less_leaves_the_other_keys_unset() {
    let (lib, mut plugin) = gain();
    let context = StateContext::new(StateType::Project);
    plugin
        .state()
        .load_with(
            &context,
            &mut [1u8; 4].as_slice(),
            Some(&mut [1u8; 4].as_slice()),
        )
        .unwrap();
    let attrs = lib.of_kind(kind::STREAM_CONTEXT_ATTR);
    assert_eq!(attrs.len(), 12, "three loads, four keys each");
    let set = attrs.iter().filter(|r| r.b == 0).count();
    assert_eq!(set, 3, "only the state type, each time");
}
