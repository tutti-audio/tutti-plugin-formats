//! The MIDI mapping and MIDI learn: both generations, the assignment lists and every way the plugin breaks the
//! header.

use tutti_midi1::MidiChannel;
use tutti_units::ParamId;
use tutti_vst3::bus::Direction;
use tutti_vst3::events::BusChannel;
use tutti_vst3::ext::midi_mapping::{
    CtrlNumber, MappingKind, Midi1Assignment, Midi2Assignment, Midi2Controller,
};
use tutti_vst3::plugin::{Inactive, Plugin};
use tutti_vst3::{ErrorKind, Operation};
use tutti_vst3_test_plugin::{
    GAIN_CLASS, INSTRUMENT_CLASS, extra_call, extra_ext, extra_fault, kind,
};

use crate::fixture::{Lib, make};

fn ch(n: u8) -> MidiChannel {
    MidiChannel::new(n).unwrap()
}

fn legacy(fault: u64) -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    lib.set_extra_exts(extra_ext::MIDI_MAPPING | extra_ext::MIDI_LEARN);
    lib.set_extra_fault(fault);
    let plugin = make(&lib, GAIN_CLASS);
    (lib, plugin)
}

fn current(fault: u64) -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    lib.set_extra_exts(extra_ext::MIDI_MAPPING2 | extra_ext::MIDI_LEARN2);
    lib.set_extra_fault(fault);
    let plugin = make(&lib, INSTRUMENT_CLASS);
    (lib, plugin)
}

#[test]
fn a_controller_is_assigned_the_parameter_the_plugin_names() {
    let (_lib, mut p) = legacy(0);
    let map = p.midi_mapping().unwrap();
    assert_eq!(map.kind(), MappingKind::Midi1Legacy);
    let at = |ctrl: i16| map.assignment(0, BusChannel::new(3), CtrlNumber::new(ctrl).unwrap());
    assert_eq!(at(1).unwrap(), Some(ParamId::new(7)));
    assert_eq!(
        map.assignment(0, BusChannel::new(0), CtrlNumber::AFTER_TOUCH)
            .unwrap(),
        Some(ParamId::new(9))
    );
    assert_eq!(
        map.assignment(0, BusChannel::new(0), CtrlNumber::PITCH_BEND)
            .unwrap(),
        Some(ParamId::new(11))
    );
    assert_eq!(at(300).unwrap(), Some(ParamId::new(13)));
    assert_eq!(at(2).unwrap(), None);
    assert_eq!(
        map.assignment(1, BusChannel::new(0), CtrlNumber::PITCH_BEND)
            .unwrap(),
        None
    );
}

#[test]
fn a_parameter_id_the_host_owns_is_malformed() {
    let (_lib, mut p) = legacy(extra_fault::MAPPING_ID_HIGH);
    let e = p
        .midi_mapping()
        .unwrap()
        .assignment(0, BusChannel::new(0), CtrlNumber::new(1).unwrap())
        .unwrap_err();
    assert_eq!(
        (e.operation(), e.kind()),
        (Operation::MidiMapping, ErrorKind::Malformed)
    );
}

#[test]
fn an_argument_that_does_not_fit_is_the_apps_error() {
    let (_lib, mut p) = legacy(0);
    let map = p.midi_mapping().unwrap();
    let c = CtrlNumber::new(1).unwrap();
    assert_eq!(
        map.assignment(u32::MAX, BusChannel::new(0), c)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        map.assignment(0, BusChannel::new(40_000), c)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(CtrlNumber::new(-1), None);
}

#[test]
fn a_plugin_with_the_old_interface_has_no_lists() {
    let (_lib, mut p) = legacy(0);
    let map = p.midi_mapping().unwrap();
    let e = map.assignments1(Direction::Input).err().unwrap();
    assert_eq!(
        (e.operation(), e.kind()),
        (Operation::MidiMapping, ErrorKind::Unsupported)
    );
    assert_eq!(
        map.assignments2(Direction::Input).err().unwrap().kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn a_plugin_with_the_new_interface_lists_its_assignments_and_has_no_old_call() {
    let (_lib, mut p) = current(0);
    let map = p.midi_mapping().unwrap();
    assert_eq!(map.kind(), MappingKind::Midi2);
    let two = map.assignments2(Direction::Input).unwrap();
    assert_eq!(two.len(), 2);
    assert_eq!(
        two.collect::<Vec<_>>(),
        [
            Midi2Assignment::new(
                ParamId::new(7),
                0,
                ch(0),
                Midi2Controller::new(1, true, 2).unwrap()
            ),
            Midi2Assignment::new(
                ParamId::new(9),
                0,
                ch(15),
                Midi2Controller::new(3, false, 4).unwrap()
            ),
        ]
    );
    assert_eq!(
        map.assignments1(Direction::Input)
            .unwrap()
            .collect::<Vec<_>>(),
        [
            Midi1Assignment::new(ParamId::new(7), 0, ch(0), CtrlNumber::new(1).unwrap()),
            Midi1Assignment::new(ParamId::new(11), 0, ch(1), CtrlNumber::PITCH_BEND),
        ]
    );
    assert_eq!(map.assignments2(Direction::Output).unwrap().len(), 0);
    assert_eq!(map.assignments1(Direction::Output).unwrap().len(), 0);
    let e = map
        .assignment(0, BusChannel::new(0), CtrlNumber::new(1).unwrap())
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
}

#[test]
fn a_list_with_an_entry_that_breaks_a_rule_is_malformed() {
    for bits in [
        extra_fault::M2_CHANNEL_HIGH,
        extra_fault::M2_PARAM_HIGH,
        extra_fault::M2_COUNT_HUGE,
    ] {
        let (_lib, mut p) = current(bits);
        let e = p
            .midi_mapping()
            .unwrap()
            .assignments2(Direction::Input)
            .err()
            .unwrap();
        assert_eq!(
            (e.operation(), e.kind()),
            (Operation::MidiMapping, ErrorKind::Malformed),
            "fault {bits:#x}"
        );
    }
    for bits in [
        extra_fault::M1_BUS_NEGATIVE,
        extra_fault::M1_CONTROLLER_NEGATIVE,
    ] {
        let (_lib, mut p) = current(bits);
        let e = p
            .midi_mapping()
            .unwrap()
            .assignments1(Direction::Input)
            .err()
            .unwrap();
        assert_eq!(e.kind(), ErrorKind::Malformed, "fault {bits:#x}");
    }
}

#[test]
fn the_reserved_bit_of_a_controller_is_not_read() {
    let (_lib, mut p) = current(extra_fault::M2_RESERVED_BIT);
    let list: Vec<_> = p
        .midi_mapping()
        .unwrap()
        .assignments2(Direction::Input)
        .unwrap()
        .collect();
    assert_eq!(
        list[1].controller,
        Midi2Controller::new(3, false, 4).unwrap()
    );
}

#[test]
fn a_list_the_plugin_will_not_fill_is_refused() {
    let (_lib, mut p) = current(extra_fault::M_FILL_FALSE);
    let map = p.midi_mapping().unwrap();
    assert_eq!(
        map.assignments2(Direction::Input).err().unwrap().kind(),
        ErrorKind::Refused
    );
    assert_eq!(
        map.assignments1(Direction::Input).err().unwrap().kind(),
        ErrorKind::Refused
    );
}

#[test]
fn live_input_reaches_the_old_interface() {
    let (lib, mut p) = legacy(0);
    let mut learn = p.midi_learn().unwrap();
    assert!(!learn.has_midi2());
    learn
        .input(1, BusChannel::new(2), CtrlNumber::new(74).unwrap())
        .unwrap();
    let calls = lib.of_kind(kind::EXTRA_CALL);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0].a, calls[0].b),
        (extra_call::LEARN1, (1 << 24) | (2 << 16) | 74)
    );
    let e = learn
        .input1(0, ch(0), CtrlNumber::new(1).unwrap())
        .unwrap_err();
    assert_eq!(
        (e.operation(), e.kind()),
        (Operation::MidiLearn, ErrorKind::Unsupported)
    );
    assert_eq!(
        learn
            .input2(0, ch(0), Midi2Controller::new(1, true, 1).unwrap())
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn live_input_reaches_the_new_interface_with_the_controller_whole() {
    let (lib, mut p) = current(0);
    let mut learn = p.midi_learn().unwrap();
    assert!(learn.has_midi2());
    learn
        .input2(2, ch(5), Midi2Controller::new(127, true, 100).unwrap())
        .unwrap();
    learn.input1(3, ch(6), CtrlNumber::PITCH_BEND).unwrap();
    let calls = lib.of_kind(kind::EXTRA_CALL);
    assert_eq!(
        (calls[0].a, calls[0].b),
        (extra_call::LEARN2_MIDI2, (2 << 24) | (5 << 16))
    );
    assert_eq!(calls[0].y, f64::from((127 << 9) | (1 << 8) | 100));
    assert_eq!(
        (calls[1].a, calls[1].b),
        (extra_call::LEARN2_MIDI1, (3 << 24) | (6 << 16) | 129)
    );
    assert_eq!(
        learn
            .input(0, BusChannel::new(0), CtrlNumber::new(1).unwrap())
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
}

#[test]
fn a_plugin_that_will_not_learn_refuses() {
    let (_lib, mut p) = legacy(extra_fault::LEARN_REFUSES);
    let e = p
        .midi_learn()
        .unwrap()
        .input(0, BusChannel::new(0), CtrlNumber::new(1).unwrap())
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
}

#[test]
fn a_plugin_without_the_interfaces_has_neither_view() {
    let lib = Lib::new();
    let mut p = make(&lib, GAIN_CLASS);
    assert!(p.midi_mapping().is_none());
    assert!(p.midi_learn().is_none());
}

#[test]
fn a_controller_or_bank_above_the_range_is_not_a_controller() {
    assert_eq!(Midi2Controller::new(128, false, 0), None);
    assert_eq!(Midi2Controller::new(0, false, 128), None);
    let c = Midi2Controller::new(127, true, 127).unwrap();
    assert_eq!((c.bank(), c.registered(), c.index()), (127, true, 127));
}
