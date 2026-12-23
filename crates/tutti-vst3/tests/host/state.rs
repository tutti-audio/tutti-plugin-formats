//! The two state blobs: saving, loading, the controller's sync, the stream's context and its misuse.

use std::io::{Cursor, Read, Seek, SeekFrom, Write};

use tutti_vst3::{ErrorKind, Inactive, MAX_BLOB_LEN, Plugin, StateContext, StateType};
use tutti_vst3_sys::Steinberg::{
    kInternalError, kInvalidArgument, kNotImplemented, kResultFalse, kResultOk,
};
use tutti_vst3_test_plugin::{
    CONTROLLER_STATE, GAIN_CLASS, INSTRUMENT_CLASS, Record, call, fault, kind, which,
};

use crate::fixture::{Lib, call_of, make};

/// The gain plugin, with what it recorded of its creation taken: a test reads the records of its own calls.
fn gain() -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    let plugin = make(&lib, GAIN_CLASS);
    let _ = lib.records();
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
    plugin.state().load_component(blob.as_slice()).unwrap();
    assert_eq!(lib.received_state(which::COMPONENT).unwrap(), blob);
}

#[test]
fn a_load_gives_the_component_blob_to_both_halves_and_the_controller_blob_to_the_controller() {
    let (lib, mut plugin) = gain();
    let component = 1.5f32.to_le_bytes();
    let controller = [1u8, 2, 3, 4, 5];
    plugin.state().load_component(component.as_slice()).unwrap();
    plugin
        .state()
        .load_controller(controller.as_slice())
        .unwrap();
    assert_eq!(lib.received_state(which::COMPONENT).unwrap(), component);
    assert_eq!(
        lib.received_state(which::CONTROLLER_COMPONENT).unwrap(),
        component,
        "setComponentState gets the same bytes"
    );
    assert_eq!(lib.received_state(which::CONTROLLER).unwrap(), controller);
    // The order: the component, then the controller's sync, then its own state.
    assert_eq!(
        state_calls(&lib.records()),
        [
            kind::COMP_SET_STATE,
            kind::CTRL_SET_COMPONENT_STATE,
            kind::CTRL_SET_STATE
        ]
    );
}

#[test]
fn a_controller_state_loaded_first_is_given_first_and_nothing_else_is_called_for_it() {
    let (lib, mut plugin) = gain();
    plugin.state().load_controller([5u8, 6].as_slice()).unwrap();
    plugin
        .state()
        .load_component(1.5f32.to_le_bytes().as_slice())
        .unwrap();
    assert_eq!(
        state_calls(&lib.records()),
        [
            kind::CTRL_SET_STATE,
            kind::COMP_SET_STATE,
            kind::CTRL_SET_COMPONENT_STATE
        ]
    );
}

/// The kinds of the state loading calls among `records`, oldest first.
fn state_calls(records: &[Record]) -> Vec<u32> {
    records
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
        .collect()
}

#[test]
fn the_controller_follows_the_component_blob() {
    let (_lib, mut plugin) = gain();
    plugin
        .state()
        .load_component(1.5f32.to_le_bytes().as_slice())
        .unwrap();
    let value = plugin
        .params()
        .unwrap()
        .value(tutti_param::ParamId::new(7))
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
    plugin.state().load_component(std::io::empty()).unwrap();
    plugin.state().load_controller(std::io::empty()).unwrap();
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
    plugin.state().load_component([1u8; 4].as_slice()).unwrap();
    lib.set_result(call::COMP_SET_STATE, kResultFalse);
    let e = plugin
        .state()
        .load_component([1u8; 4].as_slice())
        .unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e), e.tresult()),
        (ErrorKind::Refused, "load the state", Some(kResultFalse))
    );
    lib.set_result(call::CTRL_SET_STATE, kInternalError);
    let e = plugin
        .state()
        .load_controller([2u8; 4].as_slice())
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
        (e.kind(), call_of(&e)),
        (ErrorKind::Refused, "save the state")
    );
}

#[test]
fn a_single_component_plugin_saves_and_loads_its_component_and_editor_states() {
    let lib = Lib::new();
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    let (mut component, mut editor) = (Vec::new(), Vec::new());
    plugin.state().save_component(&mut component).unwrap();
    plugin.state().save_controller(&mut editor).unwrap();
    assert_eq!(component, 1.0f32.to_le_bytes());
    assert_eq!(editor, CONTROLLER_STATE.to_le_bytes());

    let _ = lib.records();
    let saved = (0.5f32.to_le_bytes(), [9u8, 8, 7, 6]);
    plugin.state().load_component(saved.0.as_slice()).unwrap();
    plugin.state().load_controller(saved.1.as_slice()).unwrap();
    assert_eq!(
        state_calls(&lib.records()),
        [
            kind::COMP_SET_STATE,
            kind::CTRL_SET_COMPONENT_STATE,
            kind::CTRL_SET_STATE
        ],
        "the order of `PresetFile::loadPreset`"
    );
    for (which, bytes) in [
        (which::COMPONENT, saved.0),
        (which::CONTROLLER_COMPONENT, saved.0),
        (which::CONTROLLER, saved.1),
    ] {
        assert_eq!(lib.received_state(which).unwrap(), bytes, "{which}");
    }
}

/// The SDK's base `EditController` answers `kNotImplemented` to all three and writes nothing.
#[test]
fn a_single_component_plugin_with_no_editor_state_saves_and_loads() {
    let lib = Lib::new();
    lib.set_state(1, &[]);
    for call in [
        call::CTRL_GET_STATE,
        call::CTRL_SET_STATE,
        call::CTRL_SET_COMPONENT_STATE,
    ] {
        lib.set_result(call, kNotImplemented);
    }
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    let (mut component, mut editor) = (Vec::new(), Vec::new());
    plugin.state().save_component(&mut component).unwrap();
    plugin.state().save_controller(&mut editor).unwrap();
    assert!(editor.is_empty());
    plugin.state().load_component(component.as_slice()).unwrap();
    plugin.state().load_controller(editor.as_slice()).unwrap();
    // A blob from elsewhere is offered, and declining it is no failure.
    plugin.state().load_controller([1u8; 4].as_slice()).unwrap();
    assert_eq!(lib.of_kind(kind::CTRL_SET_STATE).len(), 1);
}

#[test]
fn a_plugin_with_no_edit_controller_has_the_component_state_alone() {
    let lib = Lib::new();
    lib.set_fault(fault::QUERY_NULL_OK);
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    let e = plugin
        .state()
        .save_controller(&mut Cursor::new(Vec::new()))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    // A reader that panics when read: it is not.
    let e = plugin.state().load_controller(Panicking).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    plugin.state().load_component([1u8; 4].as_slice()).unwrap();
    assert_eq!(state_calls(&lib.records()), [kind::COMP_SET_STATE]);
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
    let e = plugin.state().load_component(Failing).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io);
    assert!(
        std::error::Error::source(&e)
            .unwrap()
            .to_string()
            .contains("disk")
    );
    let e = plugin.state().load_controller(Failing).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Io);
    let e = plugin.state().load_component(Panicking).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Panicked);
    assert!(lib.of_kind(kind::COMP_SET_STATE).is_empty());
    assert!(lib.of_kind(kind::CTRL_SET_STATE).is_empty());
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

struct PanickingWriter;

impl Write for PanickingWriter {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        panic!("writer panic")
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_writer_that_fails_or_panics_is_named() {
    let (_lib, mut plugin) = gain();
    let e = plugin.state().save_component(FailingWriter).unwrap_err();
    assert_eq!((e.kind(), call_of(&e)), (ErrorKind::Io, "save the state"));
    let e = plugin.state().save_component(PanickingWriter).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Panicked, "save the state")
    );
}

#[test]
fn a_save_takes_a_writer_by_value_or_by_mutable_reference_and_appends_to_it() {
    let (_lib, mut plugin) = gain();
    let mut out = b"HEAD".to_vec();
    plugin.state().save_component(&mut out).unwrap();
    assert_eq!(out, [b"HEAD".as_slice(), &1.0f32.to_le_bytes()].concat());
    let mut fixed = [0u8; 4];
    plugin
        .state()
        .save_component(Cursor::new(&mut fixed[..]))
        .unwrap();
    assert_eq!(fixed, 1.0f32.to_le_bytes());
}

#[test]
fn a_refused_save_writes_nothing() {
    let (lib, mut plugin) = gain();
    lib.set_result(call::COMP_GET_STATE, kResultFalse);
    let mut out = b"HEAD".to_vec();
    let e = plugin.state().save_component(&mut out).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
    assert_eq!(out, b"HEAD", "though the plugin wrote before it answered");
    // The writer is not even called.
    let e = plugin.state().save_component(PanickingWriter).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
}

#[test]
fn a_write_past_the_bound_is_malformed_and_writes_nothing() {
    let max = MAX_BLOB_LEN as i64;
    // Far out, then one byte; and the first byte that does not fit.
    for at in [i64::MAX - 8, 1 << 40, max] {
        let (lib, mut plugin) = gain();
        lib.state_script(&[[1, SEEK, at, 0], [1, WRITE, 1, 7]]);
        let mut out = Vec::new();
        let e = plugin.state().save_component(&mut out).unwrap_err();
        assert_eq!(
            e.reason(),
            "save the state: the plugin wrote past MAX_BLOB_LEN bytes",
            "{at}"
        );
        assert_eq!(e.kind(), ErrorKind::Malformed);
        assert_eq!(ops(&lib), [(SEEK, kResultOk, at), (WRITE, kResultFalse, 0)]);
        assert!(out.is_empty());
    }
    // The last byte fits, and a write of no bytes past the bound takes nothing.
    let (lib, mut plugin) = gain();
    lib.state_script(&[
        [1, SEEK, max - 1, 0],
        [1, WRITE, 1, 7],
        [1, SEEK, max + 1, 0],
        [1, WRITE, 0, 0],
        [1, SIZE, 0, 0],
    ]);
    plugin.state().save_component(std::io::sink()).unwrap();
    assert_eq!(ops(&lib)[4], (SIZE, kResultOk, max));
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
        let e = plugin.state().load_component(blob.as_slice()).unwrap_err();
        assert_eq!(
            (e.kind(), call_of(&e)),
            (kind, "load the state"),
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
fn a_stream_used_from_a_thread_of_the_plugins_own_is_refused_and_malformed() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::STATE_FROM_THREAD);
    let mut out = Cursor::new(Vec::new());
    let e = plugin.state().save_component(&mut out).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "save the state")
    );
    assert!(
        out.get_ref().is_empty(),
        "a write from another thread did not reach the writer"
    );
    let e = plugin
        .state()
        .load_component([5u8; 4].as_slice())
        .unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "load the state")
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
        .with_file_stem("lead")
        .with_file_name("lead.vstpreset")
        .with_file_path("/presets/lead.vstpreset");
    plugin
        .state()
        .in_context(&context)
        .save_component(&mut Cursor::new(Vec::new()))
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
            "lead",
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
        .in_context(&context)
        .load_component([1u8; 4].as_slice())
        .unwrap();
    plugin
        .state()
        .in_context(&context)
        .load_controller([1u8; 4].as_slice())
        .unwrap();
    let attrs = lib.of_kind(kind::STREAM_CONTEXT_ATTR);
    assert_eq!(attrs.len(), 12, "three loads, four keys each");
    let set = attrs.iter().filter(|r| r.b == 0).count();
    assert_eq!(set, 3, "only the state type, each time");
}

/// The `STATE_OP` records: `(op, tresult, value)` per step, oldest first.
fn ops(lib: &Lib) -> Vec<(i64, i32, i64)> {
    lib.of_kind(kind::STATE_OP)
        .iter()
        .map(|r| (r.a, r.b as i32, r.c))
        .collect()
}

const SEEK: i64 = 0;
const TELL: i64 = 1;
const SIZE: i64 = 2;
const SET_SIZE: i64 = 3;
const WRITE: i64 = 4;
const READ: i64 = 5;
const TELL_NULL: i64 = 6;

#[test]
fn a_saved_blobs_positions_are_its_own_and_a_patch_at_zero_leaves_the_apps_bytes() {
    let (lib, mut plugin) = gain();
    lib.state_script(&[
        [0, TELL, 0, 0],
        [0, SIZE, 0, 0],
        [1, SEEK, 0, 0],
        [1, WRITE, 2, 0xAA],
        [1, TELL, 0, 0],
        [1, SEEK, 0, 2],
        [1, SIZE, 0, 0],
        [1, SEEK, -100, 1],
        [1, TELL, 0, 0],
        [1, SEEK, -1, 2],
        [1, SEEK, 10, 0],
        [1, TELL_NULL, 0, 0],
        [1, SET_SIZE, 100, 0],
    ]);
    let mut out = Cursor::new(b"HEADER-APP".to_vec());
    out.seek(SeekFrom::End(0)).unwrap();
    plugin.state().save_component(&mut out).unwrap();
    assert_eq!(
        ops(&lib),
        [
            (TELL, kResultOk, 0),
            (SIZE, kResultOk, 0),
            (SEEK, kResultOk, 0),
            (WRITE, kResultOk, 2),
            (TELL, kResultOk, 2),
            (SEEK, kResultOk, 4),
            (SIZE, kResultOk, 4),
            (SEEK, kInvalidArgument, 0),
            (TELL, kResultOk, 4),
            (SEEK, kResultOk, 3),
            (SEEK, kResultOk, 10),
            (TELL_NULL, kInvalidArgument, 0),
            (SET_SIZE, kResultFalse, 0),
        ],
        "positions count from the blob's start; before it is kInvalidArgument and changes nothing"
    );
    let bytes = out.into_inner();
    assert_eq!(&bytes[..10], b"HEADER-APP", "the app's bytes are untouched");
    assert_eq!(
        &bytes[10..12],
        [0xAA, 0xAA],
        "the patch is at the blob's start"
    );
    assert_eq!(&bytes[12..14], [0x80, 0x3F]);
    assert_eq!(
        bytes.len(),
        14,
        "a seek past the end writes nothing by itself"
    );
}

#[test]
fn a_loaded_blobs_positions_are_its_own_and_a_bad_seek_does_not_fail_the_load() {
    // The script runs in each call that reads a state: `setState`, then `setComponentState`.
    let lib = Lib::new();
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    lib.state_script(&[
        [0, TELL, 0, 0],
        [0, SIZE, 0, 0],
        [1, TELL, 0, 0],
        [1, SEEK, -2, 1],
        [1, READ, 2, 0],
        [1, SEEK, -1, 0],
        [1, SEEK, -100, 2],
        [1, SEEK, 100, 0],
        [1, READ, 4, 0],
        [1, TELL_NULL, 0, 0],
        [1, SET_SIZE, 1, 0],
    ]);
    plugin
        .state()
        .load_component([1u8, 2, 3, 4].as_slice())
        .unwrap();
    let once = [
        (TELL, kResultOk, 0),
        (SIZE, kResultOk, 4),
        (TELL, kResultOk, 4),
        (SEEK, kResultOk, 2),
        (READ, kResultOk, 2),
        (SEEK, kInvalidArgument, 0),
        (SEEK, kInvalidArgument, 0),
        (SEEK, kResultOk, 100),
        (READ, kResultOk, 0),
        (TELL_NULL, kInvalidArgument, 0),
        (SET_SIZE, kResultFalse, 0),
    ];
    assert_eq!(
        ops(&lib),
        [once, once].concat(),
        "a read past the end gives 0 bytes, as the SDK's MemoryStream does"
    );
}

#[test]
fn a_writer_that_is_not_at_zero_is_not_the_plugins_concern_on_a_save_through_a_context() {
    let (lib, mut plugin) = gain();
    lib.state_script(&[[1, SEEK, 0, 2], [1, TELL, 0, 0]]);
    let mut out = Cursor::new(vec![9u8; 100]);
    out.set_position(100);
    plugin
        .state()
        .in_context(&StateContext::new(StateType::Project))
        .save_component(&mut out)
        .unwrap();
    assert_eq!(ops(&lib), [(SEEK, kResultOk, 4), (TELL, kResultOk, 4)]);
}

#[test]
fn a_plugin_that_reads_a_save_stream_or_writes_a_load_stream_is_malformed() {
    let (lib, mut plugin) = gain();
    lib.state_script(&[[0, READ, 4, 0]]);
    let e = plugin
        .state()
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "save the state")
    );
    assert_eq!(ops(&lib), [(READ, kNotImplemented, 0)]);
    lib.state_script(&[[0, WRITE, 4, 7]]);
    let e = plugin
        .state()
        .load_component([1u8; 4].as_slice())
        .unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "load the state")
    );
}

/// A writer that takes a few bytes at a time and is interrupted now and then.
struct Awkward {
    inner: Vec<u8>,
    calls: u32,
}

impl Write for Awkward {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.calls += 1;
        if self.calls % 2 == 1 {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(3);
        self.inner.extend_from_slice(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_writer_that_takes_less_or_is_interrupted_is_asked_again() {
    let (lib, mut plugin) = gain();
    lib.set_state(0, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    let mut out = Awkward {
        inner: Vec::new(),
        calls: 0,
    };
    plugin.state().save_component(&mut out).unwrap();
    assert_eq!(out.inner, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    let wrote = lib.of_kind(kind::COMP_GET_STATE);
    assert_eq!(wrote[0].a, 10, "the plugin was told all ten were written");
}

/// A reader that gives two bytes at a time and is interrupted now and then.
struct Slow {
    bytes: Vec<u8>,
    at: usize,
    calls: u32,
}

impl Read for Slow {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.calls += 1;
        if self.calls % 2 == 1 {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(2).min(self.bytes.len() - self.at);
        buf[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

#[test]
fn a_reader_that_gives_less_or_is_interrupted_is_read_to_its_end() {
    let (lib, mut plugin) = gain();
    let mut slow = Slow {
        bytes: (0..9).collect(),
        at: 0,
        calls: 0,
    };
    plugin.state().load_component(&mut slow).unwrap();
    assert_eq!(
        lib.received_state(which::COMPONENT).unwrap(),
        (0..9).collect::<Vec<u8>>()
    );
}

#[test]
fn a_blob_over_the_bound_is_invalid_input_and_the_plugin_is_not_called() {
    let (lib, mut plugin) = gain();
    let e = plugin
        .state()
        .load_component(std::io::repeat(7))
        .unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::InvalidInput, "load the state")
    );
    assert!(lib.of_kind(kind::COMP_SET_STATE).is_empty());
    assert_eq!(MAX_BLOB_LEN, 256 << 20);
}

#[test]
fn a_set_component_state_that_answers_not_implemented_is_fine_and_false_is_refused() {
    let (lib, mut plugin) = gain();
    lib.set_result(call::CTRL_SET_COMPONENT_STATE, kNotImplemented);
    plugin.state().load_component([1u8; 4].as_slice()).unwrap();
    plugin.state().load_controller([2u8; 4].as_slice()).unwrap();
    assert_eq!(
        lib.received_state(which::CONTROLLER).unwrap(),
        [2u8; 4],
        "the controller's own state follows"
    );
    lib.set_result(call::CTRL_SET_COMPONENT_STATE, kResultFalse);
    let _ = lib.records();
    let e = plugin
        .state()
        .load_component([3u8; 4].as_slice())
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.tresult()),
        (ErrorKind::Refused, Some(kResultFalse))
    );
    assert_eq!(
        e.reason(),
        "load the state: the controller refused the component's state (setComponentState)"
    );
    assert_eq!(
        state_calls(&lib.records()),
        [kind::COMP_SET_STATE, kind::CTRL_SET_COMPONENT_STATE],
        "the component kept its blob"
    );
}

#[test]
fn a_component_that_refuses_its_blob_is_not_followed_by_set_component_state() {
    let (lib, mut plugin) = gain();
    lib.set_result(call::COMP_SET_STATE, kResultFalse);
    let e = plugin
        .state()
        .load_component([3u8; 4].as_slice())
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
    assert_eq!(
        e.reason(),
        "load the state: the component refused its state (setState)"
    );
    assert!(lib.of_kind(kind::CTRL_SET_COMPONENT_STATE).is_empty());
}

#[test]
fn a_controller_that_refuses_its_own_state_is_named() {
    let (lib, mut plugin) = gain();
    lib.set_result(call::CTRL_SET_STATE, kResultFalse);
    let e = plugin
        .state()
        .load_controller([4u8; 4].as_slice())
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
    assert_eq!(
        e.reason(),
        "load the state: the controller refused its state (setState)"
    );
}

#[test]
fn a_controller_state_alone_and_a_controller_state_saved_in_a_context_reach_the_plugin() {
    let (lib, mut plugin) = gain();
    plugin.state().load_controller([5u8, 6].as_slice()).unwrap();
    assert_eq!(lib.received_state(which::CONTROLLER).unwrap(), [5, 6]);
    assert!(lib.of_kind(kind::COMP_SET_STATE).is_empty());
    let _ = lib.records();
    let mut out = Cursor::new(Vec::new());
    plugin
        .state()
        .in_context(&StateContext::new(StateType::Default).with_name("Init"))
        .save_controller(&mut out)
        .unwrap();
    assert_eq!(out.into_inner(), CONTROLLER_STATE.to_le_bytes());
    let attrs = lib.of_kind(kind::STREAM_CONTEXT_ATTR);
    assert_eq!(
        attrs.iter().filter(|r| r.b == 0).count(),
        2,
        "StateType and Name"
    );
}

#[test]
fn a_context_without_a_file_stem_answers_false_and_a_long_one_is_cut_at_a_string128() {
    let (lib, mut plugin) = gain();
    plugin
        .state()
        .in_context(&StateContext::new(StateType::Project))
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    assert_eq!(
        lib.of_kind(kind::STREAM_CONTEXT)[0].b,
        i64::from(kResultFalse)
    );
    while lib.take_text().is_some() {}
    let long = "s".repeat(300);
    let path = format!("/{}", "p".repeat(2000));
    plugin
        .state()
        .in_context(
            &StateContext::new(StateType::Project)
                .with_file_stem(long)
                .with_file_path(path),
        )
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    let texts = text(&lib);
    assert_eq!(texts[0].len(), 127, "getFileName holds 127 units");
    assert_eq!(
        texts[2].len(),
        1023,
        "getString into 1024 units keeps 1023 and the NUL"
    );
}

#[test]
fn a_context_string_with_a_nul_is_cut_there() {
    let (lib, mut plugin) = gain();
    plugin
        .state()
        .in_context(&StateContext::new(StateType::Project).with_name("Le\0ad"))
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    assert!(text(&lib).contains(&"Le".to_owned()));
}

#[test]
fn a_plugin_that_releases_the_stream_once_too_often_leaves_the_host_sound_and_parks_one() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::STATE_OVER_RELEASE | fault::STATE_NO_QUERY);
    let mut out = Cursor::new(Vec::new());
    plugin.state().save_component(&mut out).unwrap();
    plugin
        .state()
        .load_component(out.into_inner().as_slice())
        .unwrap();
    plugin.state().load_controller([1u8; 4].as_slice()).unwrap();
    assert_eq!(
        plugin.counts().parked_objects,
        1,
        "the stream is parked at the owner's count, not freed"
    );
}

#[test]
fn a_plugin_that_touches_the_streams_count_leaves_it_inert_and_parked() {
    // A query that fails (a plain stream has no IStreamAttributes) touches nothing; one that answers is a
    // new reference the plugin may hold.
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::STATE_OVER_RELEASE);
    plugin
        .state()
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    assert_eq!(
        plugin.counts().parked_objects,
        1,
        "a plain stream, parked and armed again"
    );
    let context = StateContext::new(StateType::Project).with_name("x");
    plugin
        .state()
        .in_context(&context)
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    assert_eq!(
        plugin.counts().parked_objects,
        2,
        "and a contextual one beside it"
    );
    lib.set_fault(fault::STATE_OVER_RELEASE | fault::ATTRIBUTES_OVER_RELEASE);
    plugin
        .state()
        .in_context(&context)
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    assert_eq!(
        plugin.counts().parked_objects,
        2,
        "the touched stream is taken back and re-armed, not replaced"
    );
}

#[test]
fn a_thousand_contextual_saves_by_a_plugin_that_queries_for_stream_attributes_park_one_object() {
    let (lib, mut plugin) = gain();
    let created = plugin.counts().parked_objects;
    let full = StateContext::new(StateType::Project)
        .with_name("Lead")
        .with_file_stem("lead");
    for _ in 0..1000 {
        plugin
            .state()
            .in_context(&full)
            .save_component(&mut Cursor::new(Vec::new()))
            .unwrap();
    }
    assert_eq!(plugin.counts().parked_objects, created + 1);
    // The parked stream is re-armed with each call's context: nothing of the earlier one is left.
    let _ = lib.records();
    while lib.take_text().is_some() {}
    plugin
        .state()
        .in_context(&StateContext::new(StateType::Default))
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    let attrs = lib.of_kind(kind::STREAM_CONTEXT_ATTR);
    assert_eq!(attrs.len(), 4);
    assert_eq!(attrs.iter().filter(|r| r.b == 0).count(), 1, "{attrs:?}");
    assert_eq!(plugin.counts().parked_objects, created + 1);
}

#[test]
fn the_objects_of_a_dropped_plugin_are_freed_when_its_modules_last_holder_drops() {
    use std::sync::Arc;
    let lib = Lib::new();
    let guard = Arc::new(());
    let watch = Arc::downgrade(&guard);
    let host = crate::fixture::host().with_notify({
        let held = Arc::clone(&guard);
        move |_| {
            let _ = &held;
        }
    });
    drop(guard);
    let module = lib.open();
    let factory = module.factory(crate::fixture::marker());
    let mut plugin = factory
        .create_plugin(&host, &crate::fixture::class(GAIN_CLASS))
        .unwrap();
    drop(host);
    let created = plugin.counts().parked_objects;
    plugin
        .state()
        .in_context(&StateContext::new(StateType::Project).with_name("x"))
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    assert_eq!(plugin.counts().parked_objects, created + 1);
    drop(plugin);
    // The parked stream is still allocated (it holds the plugin's shared state, which holds the app's
    // closure): a pointer a plugin kept stays valid while the library is loaded.
    assert!(watch.upgrade().is_some());
    drop(factory);
    drop(module);
    assert!(
        watch.upgrade().is_none(),
        "freed after the exit hook and the unload"
    );
}

#[test]
fn a_stream_the_plugin_keeps_is_inert_and_parked_not_freed() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::STATE_KEEP_STREAM | fault::STATE_NO_QUERY);
    plugin
        .state()
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    assert_eq!(
        plugin.counts().parked_objects,
        1,
        "the plugin took a reference"
    );
    assert_ne!(lib.state_late_write(), kResultOk, "and the stream refuses");
    lib.state_release();
    assert_eq!(plugin.counts().parked_objects, 1);
    for round in 0..10u64 {
        plugin
            .state()
            .save_component(&mut Cursor::new(Vec::new()))
            .unwrap();
        assert_eq!(
            plugin.counts().parked_objects,
            2 + round,
            "a stream the plugin holds is never taken back"
        );
    }
}

#[test]
fn a_plugin_that_only_calls_its_streams_parks_them_for_reuse() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::STATE_NO_QUERY);
    let mut out = Cursor::new(Vec::new());
    plugin.state().save_component(&mut out).unwrap();
    plugin.state().save_controller(&mut out).unwrap();
    plugin.state().load_component([1u8; 4].as_slice()).unwrap();
    plugin.state().load_controller([2u8; 4].as_slice()).unwrap();
    assert_eq!(
        plugin.counts().parked_objects,
        1,
        "plain streams, parked and armed again"
    );
}

/// The kinds of the connection and state calls among `records`, oldest first.
fn creation_calls(records: &[Record]) -> Vec<u32> {
    records
        .iter()
        .map(|r| r.kind)
        .filter(|k| {
            [
                kind::CONNECT,
                kind::COMP_GET_STATE,
                kind::CTRL_SET_COMPONENT_STATE,
            ]
            .contains(k)
        })
        .collect()
}

#[test]
fn creating_a_two_component_plugin_gives_its_controller_the_components_bytes() {
    let lib = Lib::new();
    // Not the bytes the component writes of its own: a gain of 1.5 and three more.
    let blob = [0, 0, 0xC0, 0x3F, 7, 8, 9];
    lib.set_state(0, &blob);
    let plugin = make(&lib, GAIN_CLASS);
    let records = lib.records();
    assert_eq!(
        creation_calls(&records),
        [
            kind::CONNECT,
            kind::CONNECT,
            kind::COMP_GET_STATE,
            kind::CTRL_SET_COMPONENT_STATE
        ],
        "after both connects, and part of the creation"
    );
    assert_eq!(
        lib.received_state(which::CONTROLLER_COMPONENT).unwrap(),
        blob
    );
    assert_eq!(
        plugin.counts().parked_objects,
        1,
        "one stream served both calls"
    );
}

#[test]
fn creating_a_single_component_plugin_gives_its_controller_the_component_state() {
    let lib = Lib::new();
    let _plugin = make(&lib, INSTRUMENT_CLASS);
    assert_eq!(
        creation_calls(&lib.records()),
        [kind::COMP_GET_STATE, kind::CTRL_SET_COMPONENT_STATE],
        "and no connect"
    );
    assert_eq!(
        lib.received_state(which::CONTROLLER_COMPONENT).unwrap(),
        1.0f32.to_le_bytes()
    );
}

#[test]
fn a_component_without_a_state_to_give_is_created_and_its_controller_is_not_called() {
    // The first two write before they answer; the last writes and then reads the stream it saves into.
    type Script = fn(&Lib);
    let cases: [(&str, Script); 4] = [
        ("getState refuses", |lib| {
            lib.set_result(call::COMP_GET_STATE, kResultFalse);
        }),
        ("getState is not implemented", |lib| {
            lib.set_result(call::COMP_GET_STATE, kNotImplemented);
        }),
        ("getState writes nothing", |lib| {
            lib.set_state(0, &[]);
        }),
        ("getState misuses the stream", |lib| {
            lib.state_script(&[[1, READ, 4, 0]]);
        }),
    ];
    for (case, script) in cases {
        let lib = Lib::new();
        script(&lib);
        let _plugin = make(&lib, GAIN_CLASS);
        assert_eq!(
            creation_calls(&lib.records()),
            [kind::CONNECT, kind::CONNECT, kind::COMP_GET_STATE],
            "{case}"
        );
    }
}

#[test]
fn a_controller_that_refuses_the_components_state_is_created_all_the_same() {
    let lib = Lib::new();
    lib.set_result(call::CTRL_SET_COMPONENT_STATE, kResultFalse);
    let _plugin = make(&lib, GAIN_CLASS);
    assert_eq!(lib.of_kind(kind::CTRL_SET_COMPONENT_STATE).len(), 1);
}

#[test]
fn a_plugin_is_unused_after_the_controller_was_given_the_components_state() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS);
    assert_eq!(lib.of_kind(kind::CTRL_SET_COMPONENT_STATE).len(), 1);
    plugin.keep_until_destroyed(Box::new(())).unwrap();
}
