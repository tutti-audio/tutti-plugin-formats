//! Units and programs: the tree, the program lists, their data, and every way the plugin breaks the header.

use std::io::Cursor;

use tutti_midi1::channel_voice::NoteNumber;
use tutti_vst3::{
    BusChannel, Direction, Error, ErrorKind, Inactive, MediaType, PRESET_ATTRIBUTE_INSTRUMENT,
    PRESET_ATTRIBUTE_STYLE, Plugin, ProgramInfo, ProgramListId, ProgramListInfo, UnitId, UnitInfo,
    UnitTree,
};
use tutti_vst3_test_plugin::{
    GAIN_CLASS, INSTRUMENT_CLASS, extra_call, extra_ext, extra_fault, kind,
};

use crate::fixture::{Lib, call_of, make};

fn unit(raw: i32) -> UnitId {
    UnitId::new(raw).unwrap()
}

fn list(raw: i32) -> ProgramListId {
    ProgramListId::new(raw).unwrap()
}

/// The gain plugin with every interface of this module answering.
fn gain() -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    lib.set_extra_exts(extra_ext::UNIT_INFO | extra_ext::PROGRAM_DATA | extra_ext::UNIT_DATA);
    let plugin = make(&lib, GAIN_CLASS);
    (lib, plugin)
}

fn units(plugin: &mut Plugin<Inactive>) -> Vec<Result<UnitInfo, Error>> {
    plugin.units().unwrap().units().collect()
}

fn lists(plugin: &mut Plugin<Inactive>) -> Vec<Result<ProgramListInfo, Error>> {
    plugin.units().unwrap().program_lists().collect()
}

/// The kinds of the errors among `items`, in order.
fn kinds<T>(items: &[Result<T, Error>]) -> Vec<Option<ErrorKind>> {
    items
        .iter()
        .map(|i| i.as_ref().err().map(Error::kind))
        .collect()
}

#[test]
fn the_units_are_the_tree_the_plugin_describes() {
    let (_lib, mut plugin) = gain();
    let view = plugin.units().unwrap();
    let iter = view.units();
    assert_eq!(iter.len(), 4);
    let all: Vec<UnitInfo> = iter.map(Result::unwrap).collect();
    assert_eq!(all[0], UnitInfo::new(UnitId::ROOT, "Root"));
    assert_eq!(
        all[1],
        UnitInfo::new(unit(1), "Strings")
            .with_parent(Some(UnitId::ROOT))
            .with_program_list(Some(list(1)))
    );
    assert_eq!(all[3].parent, Some(unit(1)));
    assert_eq!(view.unit(unit(2)).unwrap().name, "Keys");
    assert_eq!(view.unit(unit(9)).unwrap_err().kind(), ErrorKind::NotFound);
}

/// ivstunits.h: the root is the component itself, and a unit's `parentUnitId` makes the tree.
#[test]
fn a_units_path_is_the_names_from_the_roots_child_down() {
    let (_lib, mut plugin) = gain();
    let tree: UnitTree = units(&mut plugin).into_iter().map(Result::unwrap).collect();
    assert_eq!(tree.path(unit(3)).unwrap(), ["Strings", "Soft"]);
    assert_eq!(tree.path(unit(2)).unwrap(), ["Keys"]);
    assert!(tree.path(UnitId::ROOT).unwrap().is_empty());
    assert_eq!(tree.path(unit(9)).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
fn a_tree_with_a_loop_or_a_missing_parent_has_no_path() {
    let child = |id, parent| UnitInfo::new(unit(id), "U").with_parent(Some(unit(parent)));
    let tree: UnitTree = [
        child(1, 2),
        child(2, 1),
        child(3, 9),
        UnitInfo::new(unit(4), "Loose"),
        child(5, 3),
        // A second unit with the id 1 is not the unit 1.
        child(1, 0),
    ]
    .into_iter()
    .collect();
    for id in 1..=5 {
        assert_eq!(
            tree.path(unit(id)).unwrap_err().kind(),
            ErrorKind::Malformed,
            "unit {id}"
        );
    }
    let empty = UnitTree::default();
    assert!(empty.path(UnitId::ROOT).unwrap().is_empty());
    assert_eq!(empty.path(unit(1)).unwrap_err().kind(), ErrorKind::NotFound);
}

#[test]
fn a_plugin_without_the_interface_has_no_units() {
    let lib = Lib::new();
    let mut plugin = make(&lib, GAIN_CLASS);
    assert!(plugin.units().is_none());
    assert!(plugin.program_data().is_none());
    assert!(plugin.unit_data().is_none());
    // The instrument's controller is its component, which has no `IUnitInfo` either.
    lib.set_extra_exts(extra_ext::UNIT_INFO);
    let mut instrument = make(&lib, INSTRUMENT_CLASS);
    assert!(instrument.units().is_none());
}

#[test]
fn the_program_lists_and_their_programs_are_listed() {
    let (_lib, mut plugin) = gain();
    let view = plugin.units().unwrap();
    let all: Vec<ProgramListInfo> = view.program_lists().map(Result::unwrap).collect();
    assert_eq!(
        all,
        [
            ProgramListInfo::new(list(1), "Presets", 3),
            ProgramListInfo::new(list(2), "Drums", 2)
        ]
    );
    let programs: Vec<ProgramInfo> = view
        .programs(list(1))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        programs,
        [
            ProgramInfo::new(0, "Init"),
            ProgramInfo::new(1, "Warm"),
            ProgramInfo::new(2, "Bright")
        ]
    );
    assert_eq!(view.program_name(list(2), 1).unwrap(), "Kit B");
    assert_eq!(
        view.program_name(list(2), 2).unwrap_err().kind(),
        ErrorKind::Refused
    );
    let e = view.programs(list(7)).err().unwrap();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("read a program list or a program", ErrorKind::NotFound)
    );
}

#[test]
fn attributes_and_pitch_names_are_what_the_plugin_has() {
    let (_lib, mut plugin) = gain();
    let view = plugin.units().unwrap();
    assert_eq!(
        view.program_info(list(1), 0, PRESET_ATTRIBUTE_INSTRUMENT)
            .unwrap(),
        "Piano"
    );
    assert_eq!(
        view.program_info(list(1), 1, PRESET_ATTRIBUTE_INSTRUMENT)
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );
    assert_eq!(
        view.program_info(list(1), 0, PRESET_ATTRIBUTE_STYLE)
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );
    let e = view.program_info(list(1), 0, "a\0b").unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(view.has_pitch_names(list(2), 0).unwrap());
    assert!(!view.has_pitch_names(list(2), 1).unwrap());
    let kick = NoteNumber::new(36).unwrap();
    assert_eq!(view.pitch_name(list(2), 0, kick).unwrap(), "Kick");
    assert_eq!(
        view.pitch_name(list(2), 0, NoteNumber::new(37).unwrap())
            .unwrap_err()
            .kind(),
        ErrorKind::Refused
    );
}

#[test]
fn a_unit_is_selected_and_the_plugin_may_refuse() {
    let (lib, mut plugin) = gain();
    let mut view = plugin.units().unwrap();
    assert_eq!(view.selected().unwrap(), UnitId::ROOT);
    view.select(unit(2)).unwrap();
    assert_eq!(view.selected().unwrap(), unit(2));
    let e = view.select(unit(9)).unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("read or select a unit", ErrorKind::Refused)
    );
    assert_eq!(view.selected().unwrap(), unit(2));
    let selects: Vec<i64> = lib
        .of_kind(kind::EXTRA_CALL)
        .iter()
        .filter(|r| r.a == extra_call::SELECT_UNIT)
        .map(|r| r.b)
        .collect();
    assert_eq!(selects, [2, 9]);
}

#[test]
fn the_unit_of_a_bus_channel_is_asked_where_the_plugin_knows_it() {
    let (_lib, mut plugin) = gain();
    let view = plugin.units().unwrap();
    let by = |media, dir, bus, ch| view.by_bus(media, dir, bus, BusChannel::new(ch));
    assert_eq!(
        by(MediaType::Event, Direction::Input, 0, 3).unwrap(),
        unit(1)
    );
    assert_eq!(
        by(MediaType::Event, Direction::Input, 0, 12).unwrap(),
        unit(2)
    );
    let refused = |r: Result<_, tutti_vst3::Error>| r.unwrap_err().kind();
    assert_eq!(
        refused(by(MediaType::Event, Direction::Input, 1, 0)),
        ErrorKind::Refused
    );
    assert_eq!(
        refused(by(MediaType::Audio, Direction::Input, 0, 0)),
        ErrorKind::Refused
    );
}

#[test]
fn program_data_is_saved_and_loaded_through_the_component() {
    let (lib, mut plugin) = gain();
    let mut data = plugin.program_data().unwrap();
    assert!(data.supported(list(1)));
    assert!(!data.supported(list(2)));
    let mut out = Cursor::new(Vec::new());
    data.save(list(1), 2, &mut out).unwrap();
    assert_eq!(out.into_inner(), [2, 0xAB, 0xCD]);
    let e = data
        .save(list(2), 0, &mut Cursor::new(Vec::new()))
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("save the data of a program or a unit", ErrorKind::Refused)
    );
    data.load(list(1), 1, &mut [9u8, 8, 7].as_slice()).unwrap();
    assert_eq!(lib.extra_received().unwrap(), [9, 8, 7]);
    let e = data.load(list(2), 0, &mut [1u8].as_slice()).unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("load the data of a program or a unit", ErrorKind::Refused)
    );
    let e = data
        .load(list(1), u32::MAX, &mut [1u8].as_slice())
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
}

#[test]
fn unit_data_is_saved_and_loaded_through_the_component() {
    let (lib, mut plugin) = gain();
    let mut data = plugin.unit_data().unwrap();
    assert!(data.supported(unit(1)));
    assert!(!data.supported(unit(2)));
    let mut out = Cursor::new(Vec::new());
    data.save(unit(1), &mut out).unwrap();
    assert_eq!(out.into_inner(), b"unit-1");
    data.load(unit(1), &mut b"new".as_slice()).unwrap();
    assert_eq!(lib.extra_received().unwrap(), b"new");
    assert_eq!(
        data.load(unit(2), &mut b"x".as_slice()).unwrap_err().kind(),
        ErrorKind::Refused
    );
}

#[test]
fn a_preset_is_sent_to_a_list_or_a_unit_through_the_unit_info() {
    let (lib, mut plugin) = gain();
    let mut view = plugin.units().unwrap();
    view.set_program_data(list(1), 2, &mut b"abc".as_slice())
        .unwrap();
    assert_eq!(lib.extra_received().unwrap(), b"abc");
    view.set_unit_data(unit(1), &mut b"de".as_slice()).unwrap();
    assert_eq!(lib.extra_received().unwrap(), b"de");
    let calls: Vec<(i64, i64, f64)> = lib
        .of_kind(kind::EXTRA_CALL)
        .iter()
        .filter(|r| r.a == extra_call::SET_UNIT_PROGRAM_DATA)
        .map(|r| (r.a, r.b, r.y))
        .collect();
    assert_eq!(
        calls,
        [
            (extra_call::SET_UNIT_PROGRAM_DATA, 1, 2.0),
            (extra_call::SET_UNIT_PROGRAM_DATA, 1, -1.0)
        ]
    );
}

#[test]
fn a_blob_over_the_limit_is_refused_before_the_plugin_is_called() {
    let (lib, mut plugin) = gain();
    let mut view = plugin.units().unwrap();
    struct Endless;
    impl std::io::Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            buf.fill(1);
            Ok(buf.len())
        }
    }
    let e = view.set_program_data(list(1), 0, &mut Endless).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::InvalidInput);
    assert!(
        lib.of_kind(kind::EXTRA_CALL)
            .iter()
            .all(|r| r.a != extra_call::SET_UNIT_PROGRAM_DATA)
    );
}

#[test]
fn a_failing_reader_is_the_error_and_the_plugin_is_not_called() {
    let (lib, mut plugin) = gain();
    let mut view = plugin.units().unwrap();
    struct Broken;
    impl std::io::Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("no"))
        }
    }
    let e = view.set_unit_data(unit(1), &mut Broken).unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("load the data of a program or a unit", ErrorKind::Io)
    );
    assert!(lib.of_kind(kind::EXTRA_CALL).is_empty());
}

fn with_fault(bits: u64) -> (Lib, Plugin<Inactive>) {
    let (lib, plugin) = gain();
    lib.set_extra_fault(bits);
    (lib, plugin)
}

#[test]
fn a_unit_count_that_is_not_a_count_is_one_malformed_item() {
    for bits in [
        extra_fault::UNIT_COUNT_NEGATIVE,
        extra_fault::UNIT_COUNT_ZERO,
        extra_fault::UNIT_COUNT_HUGE,
    ] {
        let (_lib, mut plugin) = with_fault(bits);
        let items = units(&mut plugin);
        assert_eq!(
            kinds(&items),
            [Some(ErrorKind::Malformed)],
            "fault {bits:#x}"
        );
        assert_eq!(
            call_of(items[0].as_ref().unwrap_err()),
            "read or select a unit"
        );
    }
}

#[test]
fn a_unit_that_breaks_a_rule_is_malformed_and_the_walk_goes_on() {
    for bits in [
        extra_fault::UNIT_DUPLICATE_ID,
        extra_fault::UNIT_NEGATIVE_ID,
        extra_fault::UNIT_PARENT_SELF,
        extra_fault::UNIT_NO_NAME,
        extra_fault::UNIT_PARENT_BELOW_MINUS_ONE,
        extra_fault::UNIT_LIST_BELOW_MINUS_ONE,
        extra_fault::UNIT_NAME_SURROGATE,
        extra_fault::UNIT_ORPHAN_ROOT,
    ] {
        let (_lib, mut plugin) = with_fault(bits);
        let items = units(&mut plugin);
        assert_eq!(items.len(), 4, "fault {bits:#x}");
        let bad: Vec<_> = kinds(&items);
        let culprit =
            if bits == extra_fault::UNIT_DUPLICATE_ID || bits == extra_fault::UNIT_ORPHAN_ROOT {
                3
            } else {
                2
            };
        assert_eq!(bad[culprit], Some(ErrorKind::Malformed), "fault {bits:#x}");
        assert!(items[0].is_ok() && items[1].is_ok(), "fault {bits:#x}");
    }
}

#[test]
fn a_unit_the_plugin_declines_to_describe_is_that_items_error_and_the_walk_goes_on() {
    let (_lib, mut plugin) = with_fault(extra_fault::UNIT_MIDDLE_FALSE);
    let view = plugin.units().unwrap();
    let iter = view.units();
    assert_eq!(iter.len(), 4);
    let items: Vec<_> = iter.collect();
    assert_eq!(
        kinds(&items),
        [None, Some(ErrorKind::Refused), None, None],
        "len() was 4 and the walk yields 4"
    );
    let mut iter = view.units();
    assert_eq!(iter.len(), 4);
    iter.next();
    assert_eq!(iter.len(), 3);
    let clone = iter.clone();
    assert_eq!(clone.count(), 3);
    assert_eq!(iter.by_ref().count(), 3);
    assert!(iter.next().is_none());
    assert!(iter.next().is_none());
}

#[test]
fn a_program_list_that_breaks_a_rule_is_malformed() {
    let (_lib, mut plugin) = with_fault(extra_fault::LIST_COUNT_NEGATIVE);
    assert_eq!(kinds(&lists(&mut plugin)), [Some(ErrorKind::Malformed)]);
    for bits in [
        extra_fault::LIST_DUPLICATE_ID,
        extra_fault::LIST_NO_NAME,
        extra_fault::LIST_PROGRAM_COUNT_NEGATIVE,
        extra_fault::LIST_NEGATIVE_ID,
    ] {
        let (_lib, mut plugin) = with_fault(bits);
        let items = lists(&mut plugin);
        assert_eq!(
            kinds(&items),
            [None, Some(ErrorKind::Malformed)],
            "fault {bits:#x}"
        );
        assert_eq!(
            call_of(items[1].as_ref().unwrap_err()),
            "read a program list or a program"
        );
    }
}

#[test]
fn a_program_without_a_name_is_malformed_and_a_declined_one_is_its_own_error() {
    let (_lib, mut plugin) = with_fault(extra_fault::PROGRAM_NO_NAME);
    let items: Vec<_> = plugin.units().unwrap().programs(list(1)).unwrap().collect();
    assert_eq!(kinds(&items), [None, Some(ErrorKind::Malformed), None]);

    let (_lib, mut plugin) = with_fault(extra_fault::PROGRAM_NAME_SURROGATE);
    let items: Vec<_> = plugin.units().unwrap().programs(list(1)).unwrap().collect();
    assert_eq!(kinds(&items), [None, None, Some(ErrorKind::Malformed)]);

    let (_lib, mut plugin) = with_fault(extra_fault::PROGRAM_MIDDLE_FALSE);
    let items: Vec<_> = plugin.units().unwrap().programs(list(1)).unwrap().collect();
    assert_eq!(kinds(&items), [None, Some(ErrorKind::Refused), None]);
}

#[test]
fn a_negative_unit_id_in_an_answer_is_malformed() {
    let (_lib, mut plugin) = with_fault(extra_fault::SELECTED_NEGATIVE);
    let e = plugin.units().unwrap().selected().unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("read or select a unit", ErrorKind::Malformed)
    );
    let (_lib, mut plugin) = with_fault(extra_fault::BY_BUS_NEGATIVE);
    let e = plugin
        .units()
        .unwrap()
        .by_bus(MediaType::Event, Direction::Input, 0, BusChannel::new(0))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Malformed);
}
