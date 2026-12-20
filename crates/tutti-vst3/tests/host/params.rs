//! The controller's parameters: the list, values, text, conversions, the edit flow and the knob calls.

use tutti_units::{Normalized, ParamId};
use tutti_vst3::ext::controller::{KnobMode, ParameterFlags, ParameterInfo};
use tutti_vst3::host::HostEvent;
use tutti_vst3::id::UnitId;
use tutti_vst3::plugin::{Inactive, Plugin};
use tutti_vst3::{Error, ErrorKind, Operation};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, ext, fault, host_call, kind, param};

use crate::fixture::{Lib, make};

fn id(raw: u32) -> ParamId {
    ParamId::new(raw)
}

fn n(v: f64) -> Normalized {
    Normalized::new(v).unwrap()
}

/// The controller's optional interfaces on, as an app that uses them meets a plugin that has them.
fn gain() -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::EDIT_CONTROLLER2 | ext::HOST_EDITING);
    let plugin = make(&lib, GAIN_CLASS);
    (lib, plugin)
}

fn all(plugin: &mut Plugin<Inactive>) -> Vec<Result<ParameterInfo, Error>> {
    plugin.params().unwrap().iter().unwrap().collect()
}

#[test]
fn every_parameter_is_listed_with_what_the_plugin_describes() {
    let (_lib, mut plugin) = gain();
    let infos: Vec<_> = all(&mut plugin).into_iter().map(Result::unwrap).collect();
    assert_eq!(infos.len(), 7);
    let ids: Vec<u32> = infos.iter().map(|i| i.id.get()).collect();
    assert_eq!(ids, [7, 9, 11, 13, 15, 17, 19]);
    let gain = &infos[0];
    assert_eq!(gain.title, "Gain");
    assert_eq!(gain.short_title, "Gn");
    assert_eq!(gain.units, "x");
    assert_eq!(gain.step_count, 0);
    assert_eq!(gain.default, n(0.5));
    assert_eq!(gain.flags, ParameterFlags::CAN_AUTOMATE);
    let mode = &infos[3];
    assert_eq!(mode.step_count, 3);
    assert_eq!(mode.unit, UnitId::new(1));
    assert_eq!(mode.flags, ParameterFlags::IS_LIST);
    assert_eq!(infos[1].flags, ParameterFlags::IS_READ_ONLY);
    assert_eq!(infos[2].flags, ParameterFlags::IS_HIDDEN);
    assert_eq!(
        infos[4].flags,
        ParameterFlags::IS_PROGRAM_CHANGE | ParameterFlags::CAN_AUTOMATE
    );
    assert_eq!(
        infos[5].flags,
        ParameterFlags::IS_BYPASS | ParameterFlags::CAN_AUTOMATE
    );
    assert_eq!(
        infos[6].flags,
        ParameterFlags::CAN_AUTOMATE | ParameterFlags::IS_WRAP_AROUND
    );
    assert_eq!(infos[6].units, "deg");
    assert_eq!(plugin.params().unwrap().iter().unwrap().len(), 7);
}

#[test]
fn the_listing_is_the_same_for_a_single_component_plugin() {
    let lib = Lib::new();
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    assert!(!plugin.has_separate_controller());
    assert_eq!(all(&mut plugin).len(), 7);
}

#[test]
fn info_finds_one_parameter_and_none_for_an_unknown_id() {
    let (_lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(params.info(id(13)).unwrap().unwrap().title, "Mode");
    assert_eq!(params.info(id(12)).unwrap(), None);
}

#[test]
fn a_bad_item_is_that_items_error_and_the_walk_continues() {
    for (bit, index) in [
        (fault::PARAM_INFO_FAILS_AT_LAST, 6),
        (fault::PARAM_ID_HIGH, 2),
        (fault::PARAM_TITLE_SURROGATE, 1),
        (fault::PARAM_STEP_NEGATIVE, 3),
        (fault::PARAM_DEFAULT_OUT_OF_RANGE, 4),
    ] {
        let (lib, mut plugin) = gain();
        lib.set_fault(bit);
        let items = all(&mut plugin);
        assert_eq!(items.len(), 7, "{bit:#x}");
        for (i, item) in items.iter().enumerate() {
            if i == index {
                let e = item.as_ref().unwrap_err();
                assert_eq!(e.operation(), Operation::ParamsInfo, "{bit:#x}");
                assert_eq!(e.kind(), ErrorKind::Malformed, "{bit:#x}: {e}");
            } else {
                assert!(item.is_ok(), "{bit:#x}: item {i} is good");
            }
        }
    }
}

#[test]
fn a_negative_count_is_malformed() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_COUNT_NEGATIVE);
    let e = plugin.params().unwrap().iter().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Malformed);
}

#[test]
fn info_skips_a_malformed_item_it_is_not_looking_for() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_TITLE_SURROGATE);
    assert_eq!(
        plugin
            .params()
            .unwrap()
            .info(id(13))
            .unwrap()
            .unwrap()
            .title,
        "Mode"
    );
}

#[test]
fn set_value_reaches_the_plugin_and_value_reads_it_back() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    assert_eq!(params.value(id(7)).unwrap(), n(0.5));
    params.set_value(id(7), n(0.75)).unwrap();
    assert_eq!(params.value(id(7)).unwrap(), n(0.75));
    let set = lib.of_kind(kind::SET_PARAM_NORMALIZED);
    assert_eq!(set.len(), 1);
    assert_eq!((set[0].a, set[0].y), (7, 0.75));
}

#[test]
fn a_value_the_plugin_refuses_is_refused_and_one_out_of_range_is_malformed() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    let e = params.set_value(id(1234), n(0.5)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
    assert_eq!(e.operation(), Operation::ParamsSetValue);
    lib.set_fault(fault::PARAM_NORMALIZED_NAN);
    let e = params.value(id(7)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Malformed);
    assert_eq!(e.operation(), Operation::ParamsValue);
    lib.set_fault(fault::PARAM_NORMALIZED_OUT_OF_RANGE);
    assert_eq!(
        params.value(id(7)).unwrap_err().kind(),
        ErrorKind::Malformed
    );
}

#[test]
fn an_id_over_the_range_is_invalid_input_and_the_plugin_is_not_called() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    let big = id(0x8000_0000);
    assert_eq!(
        params.value(big).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        params.set_value(big, n(0.5)).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(lib.of_kind(kind::GET_PARAM_NORMALIZED).is_empty());
    assert!(lib.of_kind(kind::SET_PARAM_NORMALIZED).is_empty());
}

#[test]
fn a_controller_that_echoes_the_hosts_value_is_not_an_edit() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::ECHO_EDIT_IN_SET);
    plugin.params().unwrap().set_value(id(7), n(0.5)).unwrap();
    assert_eq!(plugin.edits().len(), 0, "the echo is dropped");
    assert_eq!(plugin.edits_lost().refused, 1, "and counted");
    // Outside a `set_value`, the same call is an edit.
    lib.set_fault(0);
    lib.host_call(host_call::PERFORM_EDIT, 7, 0.5);
    assert_eq!(plugin.edits().len(), 1);
}

#[test]
fn text_goes_both_ways() {
    let (_lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(
        params
            .value_to_text(id(13), n(2.0 / 3.0))
            .unwrap()
            .as_deref(),
        Some("Mid")
    );
    assert_eq!(
        params.value_to_text(id(7), n(0.5)).unwrap().as_deref(),
        Some("1.00")
    );
    assert_eq!(params.text_to_value(id(13), "High").unwrap(), Some(n(1.0)));
    assert_eq!(params.text_to_value(id(13), "Loud").unwrap(), None);
    assert_eq!(params.text_to_value(id(17), "on").unwrap(), Some(n(1.0)));
    // A parameter the plugin does not know: it refuses.
    assert_eq!(
        params.value_to_text(id(1234), n(0.5)).unwrap_err().kind(),
        ErrorKind::Refused
    );
}

#[test]
fn text_the_plugin_gets_wrong_is_malformed_and_text_the_host_cannot_send_is_refused_before_the_call()
 {
    let (lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    lib.set_fault(fault::PARAM_TEXT_SURROGATE);
    let e = params.value_to_text(id(7), n(0.5)).unwrap_err();
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::Malformed, Operation::ParamsValueToText)
    );
    lib.set_fault(fault::VALUE_BY_STRING_OUT_OF_RANGE);
    let e = params.text_to_value(id(7), "1").unwrap_err();
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::Malformed, Operation::ParamsTextToValue)
    );
    lib.set_fault(0);
    let _ = lib.records();
    for text in ["a\0b".to_owned(), "x".repeat(128)] {
        let e = params.text_to_value(id(7), &text).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
    }
    assert!(lib.of_kind(kind::GET_PARAM_VALUE_BY_STRING).is_empty());
    assert!(params.text_to_value(id(7), &"x".repeat(127)).is_ok());
}

#[test]
fn plain_and_normalized_convert_by_the_plugins_figures() {
    let (lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(params.plain(id(7), n(0.25)).unwrap(), 0.5);
    assert_eq!(params.plain(id(19), n(0.5)).unwrap(), 180.0);
    assert_eq!(params.normalized(id(19), 90.0).unwrap(), n(0.25));
    lib.set_fault(fault::PLAIN_NOT_FINITE);
    let e = params.plain(id(7), n(0.25)).unwrap_err();
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::Malformed, Operation::ParamsConvert)
    );
    lib.set_fault(fault::NORMALIZED_OUT_OF_RANGE);
    assert_eq!(
        params.normalized(id(7), 1.0).unwrap_err().kind(),
        ErrorKind::Malformed
    );
    assert_eq!(
        params.plain(id(7), n(0.5)).unwrap(),
        1.0,
        "the figure is the plugin's"
    );
}

#[test]
fn a_gesture_the_plugin_raises_is_begin_perform_end() {
    let (lib, mut plugin) = gain();
    assert_eq!(lib.host_call(host_call::UI_GESTURE, 7, 0.8).0, 0);
    let mut events = Vec::new();
    while let Some(e) = plugin.next_host_event() {
        events.push(e);
    }
    assert_eq!(
        events,
        [
            HostEvent::BeginEdit(id(7)),
            HostEvent::EndEdit {
                id: id(7),
                last: Normalized::new(0.8),
            }
        ]
    );
    let edits: Vec<_> = plugin.edits().collect();
    assert_eq!(edits, [(id(7), n(0.8))], "two values collapse to the last");
}

#[test]
fn a_host_edit_is_allowed_for_a_parameter_the_app_may_not_automate() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    // The parameter "Mode" is a list that cannot automate: a host edit is the way to change it.
    params.begin_edit(id(13)).unwrap();
    params.end_edit(id(13)).unwrap();
    let calls = lib.of_kind(kind::HOST_EDIT);
    assert_eq!(
        calls.iter().map(|r| (r.a, r.b)).collect::<Vec<_>>(),
        [(0, 13), (1, 13)]
    );
}

#[test]
fn a_host_edit_of_an_automatable_read_only_or_hidden_parameter_is_refused_before_the_call() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    for raw in [7, 9, 11] {
        let e = params.begin_edit(id(raw)).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput, "{raw}");
        assert_eq!(
            params.end_edit(id(raw)).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(
        params.begin_edit(id(1234)).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert!(lib.of_kind(kind::HOST_EDIT).is_empty());
}

#[test]
fn a_controller_without_the_host_editing_interface_is_unsupported() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::EDIT_CONTROLLER2);
    let mut plugin = make(&lib, GAIN_CLASS);
    let e = plugin.params().unwrap().begin_edit(id(13)).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
}

#[test]
fn knob_help_and_about_report_what_the_plugin_answered() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    assert!(params.set_knob_mode(KnobMode::Linear));
    assert!(params.can_open_help());
    assert!(params.open_help());
    assert!(!params.can_open_about());
    assert!(!params.open_about());
    assert!(!lib.of_kind(kind::CTRL2_CALL).is_empty());
}

#[test]
fn a_controller_without_the_second_interface_answers_false() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::HOST_EDITING);
    let mut plugin = make(&lib, GAIN_CLASS);
    let mut params = plugin.params().unwrap();
    assert!(!params.set_knob_mode(KnobMode::Circular));
    assert!(!params.open_help());
    assert!(!params.can_open_help());
}

#[test]
fn param_constants_are_the_ids_of_the_plugin() {
    assert_eq!([param::GAIN, param::MODE, param::PHASE], [7, 13, 19]);
}
