//! Note expressions, key switches and the physical UI mapping: what the plugin has per channel, the text of a
//! value, and every way the plugin breaks the header.

use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::{Normalized, ParamId};
use tutti_vst3::events::{BusChannel, NoteExpressionTypeId};
use tutti_vst3::ext::note_expression::{
    KeyswitchInfo, KeyswitchType, NoteExpressionFlags, NoteExpressionInfo, PhysicalUiType,
};
use tutti_vst3::id::UnitId;
use tutti_vst3::plugin::{Inactive, Plugin};
use tutti_vst3::{Error, ErrorKind, Operation};
use tutti_vst3_test_plugin::{GAIN_CLASS, extra_ext, extra_fault};

use crate::fixture::{Lib, make};

const CH0: BusChannel = BusChannel::from_raw(0);

fn n(v: f64) -> Normalized {
    Normalized::new(v).unwrap()
}

fn key(k: u8) -> NoteNumber {
    NoteNumber::new(k).unwrap()
}

fn id(raw: u32) -> NoteExpressionTypeId {
    NoteExpressionTypeId::new(raw).unwrap()
}

fn plugin(fault: u64) -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    lib.set_extra_exts(extra_ext::NOTE_EXPRESSION | extra_ext::KEYSWITCH | extra_ext::PHYSICAL_UI);
    lib.set_extra_fault(fault);
    let plugin = make(&lib, GAIN_CLASS);
    (lib, plugin)
}

fn expressions(p: &mut Plugin<Inactive>) -> Vec<Result<NoteExpressionInfo, Error>> {
    p.note_expressions()
        .unwrap()
        .list(0, CH0)
        .unwrap()
        .collect()
}

fn switches(p: &mut Plugin<Inactive>) -> Vec<Result<KeyswitchInfo, Error>> {
    p.keyswitches().unwrap().list(0, CH0).unwrap().collect()
}

fn kinds<T>(items: &[Result<T, Error>]) -> Vec<Option<ErrorKind>> {
    items
        .iter()
        .map(|i| i.as_ref().err().map(Error::kind))
        .collect()
}

#[test]
fn the_expressions_of_a_channel_are_what_the_plugin_describes() {
    let (_lib, mut p) = plugin(0);
    let view = p.note_expressions().unwrap();
    let iter = view.list(0, CH0).unwrap();
    assert_eq!(iter.len(), 3);
    let all: Vec<_> = iter.map(Result::unwrap).collect();
    assert_eq!(all[0].type_id, NoteExpressionTypeId::VOLUME);
    assert_eq!(all[0].title, "Volume");
    assert_eq!(all[0].short_title, "Vol");
    assert_eq!(all[0].units, "%");
    assert_eq!(all[0].unit, None);
    assert_eq!(all[0].flags, NoteExpressionFlags::empty());
    assert_eq!(all[0].associated_param, None);
    assert_eq!(all[0].value.default, n(0.5));
    assert_eq!(all[1].type_id, id(100_001));
    assert!(all[1].type_id.is_custom() && !all[0].type_id.is_custom());
    assert_eq!(
        all[1].flags,
        NoteExpressionFlags::IS_BIPOLAR
            | NoteExpressionFlags::IS_ONE_SHOT
            | NoteExpressionFlags::IS_ABSOLUTE
    );
    assert_eq!(all[1].associated_param, Some(ParamId::new(7)));
    assert_eq!(all[1].unit, UnitId::new(1));
    assert_eq!(all[2].value.step_count, 1);
}

#[test]
fn a_channel_the_plugin_has_nothing_for_lists_nothing() {
    let (_lib, mut p) = plugin(0);
    let view = p.note_expressions().unwrap();
    assert_eq!(view.list(0, BusChannel::from_raw(1)).unwrap().len(), 0);
    assert_eq!(view.list(3, CH0).unwrap().count(), 0);
    let ks = p.keyswitches().unwrap();
    assert_eq!(ks.list(0, BusChannel::from_raw(5)).unwrap().count(), 0);
}

#[test]
fn a_bus_or_channel_that_does_not_fit_is_the_apps_error() {
    let (_lib, mut p) = plugin(0);
    let view = p.note_expressions().unwrap();
    let e = view.list(u32::MAX, CH0).err().unwrap();
    assert_eq!(
        (e.operation(), e.kind()),
        (Operation::NoteExpression, ErrorKind::InvalidInput)
    );
    let e = view.list(0, BusChannel::from_raw(40_000)).err().unwrap();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_value_is_shown_as_text_and_read_back() {
    let (_lib, mut p) = plugin(0);
    let view = p.note_expressions().unwrap();
    let volume = NoteExpressionTypeId::VOLUME;
    assert_eq!(view.value_to_text(0, CH0, volume, n(0.5)).unwrap(), "50%");
    assert!(
        view.value_to_text(0, CH0, id(100_001), n(0.5)).is_err(),
        "an expression the plugin does not know has no text"
    );
    assert_eq!(view.text_to_value(0, CH0, volume, "25%").unwrap(), n(0.25));
    assert_eq!(
        view.text_to_value(0, CH0, volume, "loud")
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );
    assert!(
        view.text_to_value(0, CH0, id(100_001), "25%").is_err(),
        "an expression the plugin does not know reads no text"
    );
    // The text is a NUL-terminated `TChar*`, not a `String128`: a long one reaches the plugin whole.
    let long = format!("{}25%", "0".repeat(300));
    assert_eq!(view.text_to_value(0, CH0, volume, &long).unwrap(), n(0.25));
    let e = view.text_to_value(0, CH0, volume, "a\0b").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
}

#[test]
fn a_value_out_of_range_for_a_text_is_malformed() {
    let (_lib, mut p) = plugin(extra_fault::NE_VALUE_BY_STRING_OUT_OF_RANGE);
    let e = p
        .note_expressions()
        .unwrap()
        .text_to_value(0, CH0, NoteExpressionTypeId::VOLUME, "50%")
        .unwrap_err();
    assert_eq!(
        (e.operation(), e.kind()),
        (Operation::NoteExpression, ErrorKind::Malformed)
    );
}

#[test]
fn an_expression_that_breaks_a_rule_is_malformed_and_the_walk_goes_on() {
    for (bits, at) in [
        (extra_fault::NE_INVALID_ID, 1),
        (extra_fault::NE_DUPLICATE_ID, 2),
        (extra_fault::NE_UNIT_BELOW, 1),
        (extra_fault::NE_VALUE_OUT_OF_RANGE, 1),
        (extra_fault::NE_STEP_NEGATIVE, 1),
        (extra_fault::NE_ASSOCIATED_ID_HIGH, 1),
        (extra_fault::NE_TITLE_SURROGATE, 0),
    ] {
        let (_lib, mut p) = plugin(bits);
        let items = expressions(&mut p);
        let mut want = vec![None; 3];
        want[at] = Some(ErrorKind::Malformed);
        assert_eq!(kinds(&items), want, "fault {bits:#x}");
    }
}

#[test]
fn an_expression_count_that_is_negative_is_one_malformed_item() {
    let (_lib, mut p) = plugin(extra_fault::NE_COUNT_NEGATIVE);
    assert_eq!(kinds(&expressions(&mut p)), [Some(ErrorKind::Malformed)]);
}

#[test]
fn a_count_above_the_cap_is_one_malformed_item_and_the_end_of_the_walk() {
    let (_lib, mut p) = plugin(extra_fault::NE_COUNT_ABOVE_CAP);
    assert_eq!(kinds(&expressions(&mut p)), [Some(ErrorKind::Malformed)]);
    let (_lib, mut p) = plugin(extra_fault::KS_COUNT_ABOVE_CAP);
    assert_eq!(kinds(&switches(&mut p)), [Some(ErrorKind::Malformed)]);
}

#[test]
fn an_expression_the_plugin_declines_to_describe_is_that_items_error_and_the_walk_goes_on() {
    let (_lib, mut p) = plugin(extra_fault::NE_MIDDLE_FALSE);
    let view = p.note_expressions().unwrap();
    let iter = view.list(0, CH0).unwrap();
    assert_eq!(iter.len(), 3);
    let items: Vec<_> = iter.collect();
    assert_eq!(
        kinds(&items),
        [None, Some(ErrorKind::Refused), None],
        "len() was 3 and the walk yields 3"
    );
}

#[test]
fn the_keyswitches_of_a_channel_are_what_the_plugin_describes() {
    let (_lib, mut p) = plugin(0);
    let all: Vec<_> = switches(&mut p).into_iter().map(Result::unwrap).collect();
    assert_eq!(
        all[0],
        KeyswitchInfo::new(KeyswitchType::NoteOn, "Staccato", key(24), key(24)).with_short("Stac")
    );
    assert_eq!(all[1].kind, KeyswitchType::OnTheFly);
    assert_eq!((all[1].min, all[1].max), (key(25), key(26)));
    assert_eq!(all[1].remapped, Some(key(100)));
    assert_eq!(all[1].unit, UnitId::new(1));
    assert_eq!(all[2].kind, KeyswitchType::KeyRange);
    assert_eq!(
        (all[2].min, all[2].max, all[2].remapped),
        (key(0), key(127), None)
    );
}

#[test]
fn a_keyswitch_that_breaks_a_rule_is_malformed() {
    for bits in [
        extra_fault::KS_BAD_TYPE,
        extra_fault::KS_KEY_OUT_OF_RANGE,
        extra_fault::KS_REMAP_BELOW,
    ] {
        let (_lib, mut p) = plugin(bits);
        assert_eq!(
            kinds(&switches(&mut p)),
            [None, Some(ErrorKind::Malformed), None],
            "fault {bits:#x}"
        );
    }
    let (_lib, mut p) = plugin(extra_fault::KS_COUNT_NEGATIVE);
    assert_eq!(kinds(&switches(&mut p)), [Some(ErrorKind::Malformed)]);
    let (_lib, mut p) = plugin(extra_fault::KS_MIDDLE_FALSE);
    assert_eq!(
        kinds(&switches(&mut p)),
        [None, Some(ErrorKind::Refused), None]
    );
}

#[test]
fn the_physical_axes_are_mapped_to_expressions() {
    let (_lib, mut p) = plugin(0);
    let view = p.physical_ui().unwrap();
    let map = view.mapping(0, CH0).unwrap();
    assert_eq!(map.len(), 3);
    let copy = map.clone();
    let map: Vec<_> = map.collect();
    assert_eq!(copy.collect::<Vec<_>>(), map);
    assert_eq!(
        map,
        [
            (PhysicalUiType::XMovement, Some(id(100_001))),
            (PhysicalUiType::YMovement, None),
            (PhysicalUiType::Pressure, Some(NoteExpressionTypeId::VOLUME)),
        ]
    );
}

#[test]
fn a_channel_without_a_mapping_is_refused_and_another_refusal_is_an_error() {
    let (_lib, mut p) = plugin(0);
    let view = p.physical_ui().unwrap();
    assert_eq!(
        view.mapping(0, BusChannel::from_raw(1)).unwrap_err().kind(),
        ErrorKind::Refused
    );
    assert_eq!(view.mapping(1, CH0).unwrap_err().kind(), ErrorKind::Refused);
    let (_lib, mut p) = plugin(extra_fault::PHYSICAL_REFUSES);
    let e = p.physical_ui().unwrap().mapping(0, CH0).unwrap_err();
    assert_eq!(
        (e.operation(), e.kind()),
        (Operation::PhysicalUi, ErrorKind::Refused)
    );
}

#[test]
fn a_plugin_without_the_interfaces_has_none_of_the_views() {
    let lib = Lib::new();
    let mut p = make(&lib, GAIN_CLASS);
    assert!(p.note_expressions().is_none());
    assert!(p.keyswitches().is_none());
    assert!(p.physical_ui().is_none());
}
