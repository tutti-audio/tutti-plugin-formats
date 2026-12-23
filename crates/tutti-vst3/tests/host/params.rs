//! The controller's parameters: the list, values, text, conversions, the edit flow and the knob calls.

use std::error::Error as _;

use tutti_param::ParamId;
use tutti_units::{Normalized, OutOfRange};
use tutti_vst3::{
    Error, ErrorKind, HostEvent, Inactive, KnobMode, ParamFlags, ParamInfo, Plugin, UnitId,
};
use tutti_vst3_test_plugin::{
    GAIN_CLASS, INSTRUMENT_CLASS, ext, extra_fault, fault, host_call, kind, param,
};

use crate::fixture::{Lib, Rig, call_of, make, rig_with_exts};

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

fn all(plugin: &mut Plugin<Inactive>) -> Vec<Result<ParamInfo, Error>> {
    plugin.params().unwrap().iter().collect()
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
    assert_eq!(gain.default, Some(n(0.5)));
    assert_eq!(gain.flags, ParamFlags::CAN_AUTOMATE);
    let mode = &infos[3];
    assert_eq!(mode.step_count, 3);
    assert_eq!(mode.unit, UnitId::new(1));
    assert_eq!(mode.flags, ParamFlags::IS_LIST);
    assert_eq!(infos[1].flags, ParamFlags::IS_READ_ONLY);
    assert_eq!(infos[2].flags, ParamFlags::IS_HIDDEN);
    assert_eq!(
        infos[4].flags,
        ParamFlags::IS_PROGRAM_CHANGE | ParamFlags::CAN_AUTOMATE
    );
    assert_eq!(
        infos[5].flags,
        ParamFlags::IS_BYPASS | ParamFlags::CAN_AUTOMATE
    );
    assert_eq!(
        infos[6].flags,
        ParamFlags::CAN_AUTOMATE | ParamFlags::IS_WRAP_AROUND
    );
    assert_eq!(infos[6].units, "deg");
    assert_eq!(plugin.params().unwrap().iter().len(), 7);
    // A clone resumes where the original is, and `for` takes the view by reference.
    let params = plugin.params().unwrap();
    let mut walk = params.iter();
    walk.next();
    let rest = walk.clone();
    assert_eq!(rest.len(), 6);
    assert_eq!(walk.map(Result::unwrap).count(), 6);
    assert_eq!((&params).into_iter().map(Result::unwrap).count(), 7);
}

#[test]
fn the_listing_is_the_same_for_a_single_component_plugin() {
    let lib = Lib::new();
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    assert_eq!(all(&mut plugin).len(), 7);
}

#[test]
fn info_finds_one_parameter_and_none_for_an_unknown_id() {
    let (_lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(params.info(id(13)).unwrap().title, "Mode");
    assert_eq!(params.info(id(12)).unwrap_err().kind(), ErrorKind::NotFound);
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
                assert_eq!(call_of(e), "read a parameter", "{bit:#x}");
                assert_eq!(e.kind(), ErrorKind::Malformed, "{bit:#x}: {e}");
            } else {
                assert!(item.is_ok(), "{bit:#x}: item {i} is good");
            }
        }
    }
}

#[test]
fn a_negative_count_is_one_malformed_item_and_the_end() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_COUNT_NEGATIVE);
    let params = plugin.params().unwrap();
    let mut walk = params.iter();
    assert_eq!(walk.len(), 1);
    let e = walk.next().unwrap().unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "read a parameter")
    );
    assert!(walk.next().is_none());
    assert_eq!(walk.len(), 0);
    assert_eq!(params.info(id(7)).unwrap_err().kind(), ErrorKind::Malformed);
}

#[test]
fn a_count_that_grows_after_creation_is_capped_wherever_it_is_read() {
    for bit in [fault::PARAM_COUNT_HUGE, fault::PARAM_COUNT_ABOVE_CAP] {
        let (lib, mut plugin) = gain();
        lib.set_fault(bit);
        let _ = lib.records();
        let mut params = plugin.params().unwrap();
        // `iter`: one Err item, no allocation sized by the count, no walk of it.
        let items: Vec<_> = params.iter().collect();
        assert_eq!(items.len(), 1, "{bit:#x}");
        assert_eq!(items[0].as_ref().unwrap_err().kind(), ErrorKind::Malformed);
        // `info` and the edit lookups read the count too.
        assert_eq!(
            params.info(id(13)).unwrap_err().kind(),
            ErrorKind::Malformed
        );
        assert_eq!(
            params.begin_edit(id(13)).unwrap_err().kind(),
            ErrorKind::Malformed
        );
        assert!(
            lib.of_kind(kind::GET_PARAMETER_INFO).is_empty(),
            "{bit:#x}: no index is asked for"
        );
        // `end_edit` does not look the parameter up.
        assert!(params.end_edit(id(13)).is_ok());
    }
}

#[test]
fn a_default_of_minus_one_is_no_default_and_a_unit_below_minus_one_is_malformed() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_DEFAULT_MINUS_ONE);
    let items = all(&mut plugin);
    assert_eq!(items[4].as_ref().unwrap().default, None);
    assert_eq!(items[3].as_ref().unwrap().default, Some(n(1.0 / 3.0)));
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_UNIT_BELOW_MINUS_ONE);
    let items = all(&mut plugin);
    assert_eq!(items[3].as_ref().unwrap_err().kind(), ErrorKind::Malformed);
    assert!(items[4].is_ok());
}

#[test]
fn a_second_parameter_with_an_id_is_an_item_error_and_the_walk_continues() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_DUPLICATE_ID);
    let items = all(&mut plugin);
    assert_eq!(items.len(), 7);
    assert_eq!(items[3].as_ref().unwrap().id, id(13));
    assert_eq!(items[4].as_ref().unwrap_err().kind(), ErrorKind::Malformed);
    assert_eq!(items[5].as_ref().unwrap().id, id(17));
}

#[test]
fn undefined_flag_bits_are_passed_through() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_FLAGS_UNDEFINED);
    let items = all(&mut plugin);
    let mode = items[3].as_ref().unwrap();
    assert_eq!(mode.flags.bits(), ParamFlags::IS_LIST.bits() | 1 << 9);
}

#[test]
fn an_empty_title_is_that_items_malformed_and_the_walk_continues() {
    // scanparameters.cpp:170-175 rejects a parameter with no title.
    let (lib, mut plugin) = gain();
    let clean = all(&mut plugin).len();
    lib.set_fault(fault::PARAM_TITLE_EMPTY);
    let items = all(&mut plugin);
    assert_eq!(items.len(), clean);
    let err = items[3].as_ref().unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Malformed);
    assert_eq!(items.iter().filter(|i| i.is_err()).count(), 1);
    assert!(items[4..].iter().all(|i| i.is_ok()), "the walk went on");
}

#[test]
fn info_skips_a_malformed_item_it_is_not_looking_for() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::PARAM_TITLE_SURROGATE);
    assert_eq!(plugin.params().unwrap().info(id(13)).unwrap().title, "Mode");
}

#[test]
fn set_value_reaches_the_plugin_and_value_reads_it_back() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    assert_eq!(params.value(id(7)).unwrap().get(), 0.5);
    params.set_value(id(7), n(0.75)).unwrap();
    assert_eq!(params.value(id(7)).unwrap().get(), 0.75);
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
    assert_eq!(call_of(&e), "set a parameter's value");
    // The error's source holds the number the plugin answered.
    let refused = |fault| {
        lib.set_fault(fault);
        let e = params.value(id(7)).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Malformed);
        let source = e.source().expect("a source");
        source
            .downcast_ref::<OutOfRange<Normalized>>()
            .expect("the number")
            .0
    };
    assert!(refused(fault::PARAM_NORMALIZED_NAN).is_nan());
    assert_eq!(refused(fault::PARAM_NORMALIZED_OUT_OF_RANGE), 1.5);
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
    assert_eq!(plugin.take_edits().len(), 0, "the echo is dropped");
    assert_eq!(plugin.counts().edits_lost.refused, 0, "and is no loss");
    // Outside a `set_value`, the same call is an edit.
    lib.set_fault(0);
    lib.host_call(host_call::PERFORM_EDIT, 7, 0.5);
    assert_eq!(plugin.take_edits().len(), 1);
}

/// The plugin's own thread holds the role through `enter_on_main_thread` while the app makes main-thread calls: they
/// are the main thread's, so the echo guard is on and nothing counts as misthreaded.
#[test]
fn the_echo_guard_holds_on_a_thread_that_holds_the_role_through_enter_on_main_thread() {
    let Rig {
        mut processor,
        mut plugin,
        lib,
    } = rig_with_exts::<f32>(GAIN_CLASS, ext::EDIT_CONTROLLER2 | ext::HOST_EDITING);
    lib.set_fault(fault::ECHO_EDIT_IN_SET);
    let (audio, half) = plugin.enter_on_main_thread(&mut processor).unwrap();
    half.params().unwrap().set_value(id(7), n(0.5)).unwrap();
    assert_eq!(half.take_edits().len(), 0, "the echo is dropped");
    assert_eq!(half.counts().edits_lost.refused, 0, "and is no loss");
    assert_eq!(half.counts().wrong_thread_calls, 0);
    lib.set_fault(0);
    lib.host_call(host_call::PERFORM_EDIT, 7, 0.5);
    assert_eq!(half.take_edits().len(), 1, "an edit outside `set_value`");
    assert_eq!(half.counts().wrong_thread_calls, 0);
    drop(audio);
}

#[test]
fn text_goes_both_ways() {
    let (lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(params.value_to_text(id(13), n(2.0 / 3.0)).unwrap(), "Mid");
    assert_eq!(params.value_to_text(id(7), n(0.5)).unwrap(), "1.00");
    assert_eq!(params.text_to_value(id(13), "High").unwrap(), n(1.0));
    assert_eq!(
        params.text_to_value(id(13), "Loud").unwrap_err().kind(),
        ErrorKind::Refused
    );
    // More than a `String128` holds: nothing could read it, and the plugin is not asked.
    let _ = lib.records();
    assert_eq!(
        params
            .text_to_value(id(7), &"1".repeat(128))
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );
    assert!(lib.of_kind(kind::GET_PARAM_VALUE_BY_STRING).is_empty());
    assert_eq!(params.text_to_value(id(17), "on").unwrap(), n(1.0));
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
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "show a parameter's value as text")
    );
    lib.set_fault(fault::VALUE_BY_STRING_OUT_OF_RANGE);
    let e = params.text_to_value(id(7), "1").unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "read a parameter's value from text")
    );
    lib.set_fault(0);
    let _ = lib.records();
    let e = params.text_to_value(id(7), "a\0b").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(lib.of_kind(kind::GET_PARAM_VALUE_BY_STRING).is_empty());
    // The longest text a `String128` holds reaches the plugin, which does not read it.
    assert_eq!(
        params
            .text_to_value(id(7), &"x".repeat(127))
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );
    assert_eq!(lib.of_kind(kind::GET_PARAM_VALUE_BY_STRING).len(), 1);
}

#[test]
fn a_plain_range_is_the_plugins_ends_lesser_first() {
    let (lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(params.plain_range(id(7)).unwrap(), 0.0..=2.0);
    assert_eq!(params.plain_range(id(19)).unwrap(), 0.0..=360.0);
    // A falling map: plain(0) is 360 and plain(1) is 0.
    lib.set_extra_fault(extra_fault::PHASE_FALLS);
    assert_eq!(params.to_plain(id(19), n(0.0)).unwrap(), 360.0);
    assert_eq!(params.plain_range(id(19)).unwrap(), 0.0..=360.0);
    lib.set_fault(fault::PLAIN_NOT_FINITE);
    assert_eq!(
        params.plain_range(id(7)).unwrap_err().kind(),
        ErrorKind::Malformed
    );
}

#[test]
fn to_plain_and_to_normalized_convert_by_the_plugins_figures() {
    let (lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(params.to_plain(id(7), n(0.25)).unwrap(), 0.5);
    assert_eq!(params.to_plain(id(19), n(0.5)).unwrap(), 180.0);
    assert_eq!(params.to_normalized(id(19), 90.0).unwrap(), n(0.25));
    lib.set_fault(fault::PLAIN_NOT_FINITE);
    let e = params.to_plain(id(7), n(0.25)).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Malformed, "convert a parameter's value")
    );
    lib.set_fault(fault::NORMALIZED_OUT_OF_RANGE);
    assert_eq!(
        params.to_normalized(id(7), 1.0).unwrap_err().kind(),
        ErrorKind::Malformed
    );
    assert_eq!(
        params.to_plain(id(7), n(0.5)).unwrap(),
        1.0,
        "the figure is the plugin's"
    );
}

#[test]
fn a_gesture_the_plugin_raises_is_begin_perform_end() {
    let (lib, mut plugin) = gain();
    assert_eq!(lib.host_call(host_call::UI_GESTURE, 7, 0.8).0, 0);
    let events: Vec<_> = plugin.host_events().collect();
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
    let edits: Vec<_> = plugin.take_edits().collect();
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
    params.set_knob_mode(KnobMode::Linear).unwrap();
    assert!(params.can_open_help());
    params.open_help().unwrap();
    assert!(!params.can_open_about());
    assert_eq!(params.open_about().unwrap_err().kind(), ErrorKind::Refused);
    assert!(!lib.of_kind(kind::CTRL2_CALL).is_empty());
}

#[test]
fn a_controller_without_the_second_interface_is_unsupported() {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT | ext::HOST_EDITING);
    let mut plugin = make(&lib, GAIN_CLASS);
    let mut params = plugin.params().unwrap();
    let e = params.set_knob_mode(KnobMode::Circular).unwrap_err();
    assert_eq!(
        (e.kind(), call_of(&e)),
        (ErrorKind::Unsupported, "set the knob mode")
    );
    assert_eq!(
        params.open_help().unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert!(!params.can_open_help());
}

#[test]
fn param_constants_are_the_ids_of_the_plugin_listed_here() {
    assert_eq!([param::GAIN, param::MODE, param::PHASE], [7, 13, 19]);
}

#[test]
fn a_controller_that_has_no_text_answers_none_and_any_other_refusal_is_refused() {
    use tutti_vst3_sys::Steinberg::{kInternalError, kNotImplemented, kResultFalse};
    use tutti_vst3_test_plugin::call;
    let (lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    for answer in [kResultFalse, kNotImplemented] {
        lib.set_result(call::PARAM_STRING_BY_VALUE, answer);
        lib.set_result(call::PARAM_VALUE_BY_STRING, answer);
        let kind = if answer == kNotImplemented {
            ErrorKind::Unsupported
        } else {
            ErrorKind::Refused
        };
        assert_eq!(
            params.value_to_text(id(7), n(0.5)).unwrap_err().kind(),
            kind,
            "{answer}"
        );
        assert_eq!(
            params.text_to_value(id(7), "1").unwrap_err().kind(),
            kind,
            "{answer}"
        );
    }
    lib.set_result(call::PARAM_STRING_BY_VALUE, kInternalError);
    lib.set_result(call::PARAM_VALUE_BY_STRING, kInternalError);
    let e = params.value_to_text(id(7), n(0.5)).unwrap_err();
    assert_eq!(
        (e.kind(), e.tresult()),
        (ErrorKind::Refused, Some(kInternalError))
    );
    let e = params.text_to_value(id(7), "1").unwrap_err();
    assert_eq!(
        (e.kind(), e.tresult()),
        (ErrorKind::Refused, Some(kInternalError))
    );
}

#[test]
fn a_plain_value_that_is_not_finite_is_refused_before_the_call() {
    let (lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    for plain in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let e = params.to_normalized(id(7), plain).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
    }
    assert!(lib.of_kind(kind::PLAIN_TO_NORMALIZED).is_empty());
}

#[test]
fn the_value_of_an_id_the_controller_does_not_have_is_what_it_answers() {
    let (_lib, mut plugin) = gain();
    let params = plugin.params().unwrap();
    assert_eq!(
        params.info(id(1234)).unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        params.value(id(1234)).unwrap(),
        n(0.0),
        "the test plugin answers 0"
    );
}

#[test]
fn a_controller_that_refuses_a_host_edit_is_refused_and_the_edit_is_not_begun_twice() {
    use tutti_vst3_sys::Steinberg::{kInternalError, kResultFalse};
    use tutti_vst3_test_plugin::call;
    for answer in [kResultFalse, kInternalError] {
        let (lib, mut plugin) = gain();
        lib.set_result(call::HOST_EDIT, answer);
        let mut params = plugin.params().unwrap();
        let e = params.begin_edit(id(13)).unwrap_err();
        assert_eq!(
            (e.kind(), call_of(&e), e.tresult()),
            (
                ErrorKind::Refused,
                "edit a parameter from the host",
                Some(answer)
            )
        );
        let e = params.end_edit(id(13)).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Refused);
    }
}

#[test]
fn an_edit_that_began_ends_even_if_the_flags_changed_in_between() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::FLIP_FLAGS_ON_BEGIN);
    let mut params = plugin.params().unwrap();
    params.begin_edit(id(13)).unwrap();
    assert!(
        params
            .info(id(13))
            .unwrap()
            .flags
            .contains(ParamFlags::CAN_AUTOMATE),
        "the plugin made it automatable"
    );
    params.end_edit(id(13)).unwrap();
    assert_eq!(
        lib.of_kind(kind::HOST_EDIT)
            .iter()
            .map(|r| r.a)
            .collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(
        params.begin_edit(id(13)).unwrap_err().kind(),
        ErrorKind::InvalidInput,
        "a new edit is checked against the flags it has now"
    );
}

#[test]
fn an_edit_of_another_parameter_during_set_value_is_the_plugins_own() {
    let (lib, mut plugin) = gain();
    lib.set_fault(fault::ECHO_OTHER_EDIT_IN_SET);
    plugin.params().unwrap().set_value(id(7), n(0.5)).unwrap();
    let edits: Vec<_> = plugin.take_edits().collect();
    assert_eq!(edits, [(id(9), n(0.5))], "the Meter edit is recorded");
    assert_eq!(plugin.counts().edits_lost.refused, 0);
}

#[test]
fn the_echo_flag_is_back_after_set_value_even_when_it_is_refused() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    assert!(params.set_value(id(1234), n(0.5)).is_err());
    lib.host_call(host_call::PERFORM_EDIT, 1234, 0.5);
    assert_eq!(
        plugin.take_edits().len(),
        1,
        "an edit outside `set_value` is recorded"
    );
    lib.set_fault(fault::ECHO_EDIT_IN_SET);
    let mut params = plugin.params().unwrap();
    params.set_value(id(7), n(0.25)).unwrap();
    params.set_value(id(7), n(0.75)).unwrap();
    assert_eq!(
        plugin.take_edits().len(),
        0,
        "each call dropped its own echo"
    );
    assert_eq!(plugin.counts().edits_lost.refused, 0);
}

#[test]
fn the_knob_mode_and_the_only_check_flag_reach_the_plugin() {
    let (lib, mut plugin) = gain();
    let mut params = plugin.params().unwrap();
    for (mode, number) in [
        (KnobMode::Circular, 0),
        (KnobMode::RelativeCircular, 1),
        (KnobMode::Linear, 2),
    ] {
        params.set_knob_mode(mode).unwrap();
        let calls = lib.of_kind(kind::CTRL2_CALL);
        assert_eq!((calls[0].a, calls[0].b), (0, number));
    }
    assert!(params.can_open_help());
    params.open_help().unwrap();
    assert!(!params.can_open_about());
    assert!(params.open_about().is_err());
    let calls: Vec<_> = lib
        .of_kind(kind::CTRL2_CALL)
        .iter()
        .map(|r| (r.a, r.b))
        .collect();
    assert_eq!(
        calls,
        [(1, 1), (1, 0), (2, 1), (2, 0)],
        "onlyCheck is 1 for can_*, 0 for open_*"
    );
}

#[test]
fn the_views_work_on_a_plugin_that_is_set_up_and_one_that_is_active() {
    use crate::fixture::{rig, setup};
    use std::io::Cursor;
    use tutti_vst3_test_plugin::GAIN_CLASS as GAIN;
    let lib = Lib::new();
    let plugin = make(&lib, GAIN);
    let mut plugin = plugin.setup_processing::<f32>(setup()).unwrap();
    assert_eq!(plugin.params().unwrap().iter().len(), 7);
    plugin.params().unwrap().set_value(id(7), n(0.75)).unwrap();
    assert_eq!(plugin.params().unwrap().value(id(7)).unwrap().get(), 0.75);
    plugin
        .state()
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    let mut active = rig::<f32>(GAIN);
    let mut params = active.plugin.params().unwrap();
    assert_eq!(params.iter().len(), 7);
    params.set_value(id(7), n(0.75)).unwrap();
    assert_eq!(params.value(id(7)).unwrap().get(), 0.75);
    // `getState` is callable while processing (`ivstcomponent.h`).
    let (mut audio, half) = active
        .plugin
        .enter_on_main_thread(&mut active.processor)
        .unwrap();
    audio.start_processing().unwrap();
    half.state()
        .save_component(&mut Cursor::new(Vec::new()))
        .unwrap();
    half.state()
        .load_component(1.0f32.to_le_bytes().as_slice())
        .unwrap();
    half.messaging();
    audio.stop_processing().unwrap();
}
