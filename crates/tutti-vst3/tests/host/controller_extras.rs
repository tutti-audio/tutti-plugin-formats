//! The channel context, the XML representation, the automation state, the prefetch support, the parameters by
//! function and the compatible parameters.

use std::io::Cursor;
use std::num::NonZeroU32;

use tutti_param::ParamId;
use tutti_vst3::{
    AutomationState, ChannelContext, ChannelPluginLocation, ErrorKind, Inactive, Plugin,
    Prefetchable, RepresentationInfo, UnitId, function_name, rgb::RGBA8,
};
use tutti_vst3_sys::Steinberg::kResultOk;
use tutti_vst3_test_plugin::{
    GAIN_CLASS, INSTRUMENT_CLASS, Record, extra_call, extra_ext, extra_fault, kind,
};

use crate::fixture::{Lib, call_of, class, make};

fn with(exts: u32, fault: u64) -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    lib.set_extra_exts(exts);
    lib.set_extra_fault(fault);
    let plugin = make(&lib, GAIN_CLASS);
    // What the plugin recorded of the host while it was created is not what the tests ask about.
    let _ = texts(&lib);
    (lib, plugin)
}

fn nz(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).unwrap()
}

fn texts(lib: &Lib) -> Vec<String> {
    let mut all = Vec::new();
    while let Some(t) = lib.take_text() {
        all.push(String::from_utf16(&t).unwrap());
    }
    all
}

/// The `b` and `y` of the records of one call, among `records`.
fn pick(records: &[Record], which: i64) -> Vec<(i64, f64)> {
    records
        .iter()
        .filter(|r| r.a == which)
        .map(|r| (r.b, r.y))
        .collect()
}

/// What the plugin recorded of its calls since the last time (a read takes the records).
fn calls(lib: &Lib, which: i64) -> Vec<(i64, f64)> {
    pick(&lib.of_kind(kind::EXTRA_CALL), which)
}

fn full() -> ChannelContext {
    ChannelContext::new()
        .with_uid("uid-é")
        .with_runtime_id(-5)
        .with_name("Lead Vocal")
        .with_color(RGBA8 {
            r: 0x10,
            g: 0x20,
            b: 0x30,
            a: 0xFF,
        })
        .with_index(nz(2), "Input", nz(1))
        .with_image(vec![0x89, b'P', b'N', b'G'])
        .with_location(ChannelPluginLocation::Panner)
}

// ---- the channel context ----

#[test]
fn the_plugin_reads_every_key_of_the_channel_context_with_the_lengths() {
    let (lib, mut p) = with(extra_ext::INFO_LISTENER, 0);
    p.channel_context().unwrap().set(&full()).unwrap();
    let records = lib.of_kind(kind::EXTRA_CALL);
    assert_eq!(
        pick(&records, extra_call::CHANNEL_INT),
        [
            (0, 5.0),
            (1, -5.0),
            (2, 10.0),
            (3, f64::from(0xFF10_2030u32)),
            (4, 2.0),
            (5, 1.0),
            (6, 5.0),
            (7, 2.0),
        ]
    );
    assert_eq!(texts(&lib), ["uid-é", "Lead Vocal", "Input"]);
    assert_eq!(
        pick(&records, extra_call::CHANNEL_BINARY),
        [(4, f64::from(0x89))]
    );
    assert_eq!(lib.extra_received().unwrap(), [0x89, b'P', b'N', b'G']);
}

#[test]
fn a_text_over_127_units_is_cut_for_a_small_buffer_and_the_length_key_says_the_whole() {
    let (lib, mut p) = with(extra_ext::INFO_LISTENER, 0);
    let name = "n".repeat(200);
    p.channel_context()
        .unwrap()
        .set(&ChannelContext::new().with_name(name))
        .unwrap();
    let records = lib.of_kind(kind::EXTRA_CALL);
    assert_eq!(
        pick(&records, extra_call::CHANNEL_INT),
        [(2, 200.0)],
        "channel name length is the UTF-16 units of the whole"
    );
    assert_eq!(
        texts(&lib),
        ["n".repeat(127)],
        "a 128-unit buffer takes 127"
    );
}

#[test]
fn an_astral_character_is_two_units_in_the_text_and_in_its_length_key() {
    let (lib, mut p) = with(extra_ext::INFO_LISTENER, 0);
    p.channel_context()
        .unwrap()
        .set(&ChannelContext::new().with_name("a\u{1F600}b"))
        .unwrap();
    let records = lib.of_kind(kind::EXTRA_CALL);
    assert_eq!(pick(&records, extra_call::CHANNEL_INT), [(2, 4.0)]);
    assert_eq!(texts(&lib), ["a\u{1F600}b"]);
}

#[test]
fn a_field_that_is_none_is_not_in_the_list() {
    let (lib, mut p) = with(extra_ext::INFO_LISTENER, 0);
    p.channel_context()
        .unwrap()
        .set(&ChannelContext::new())
        .unwrap();
    assert_eq!(calls(&lib, extra_call::CHANNEL_CONTEXT), [(1, 0.0)]);
    assert!(calls(&lib, extra_call::CHANNEL_INT).is_empty());
    assert!(texts(&lib).is_empty());
    assert!(lib.extra_received().is_none());
}

#[test]
fn a_text_with_a_nul_is_the_apps_error_and_the_plugin_is_not_called() {
    let (lib, mut p) = with(extra_ext::INFO_LISTENER, 0);
    let e = p
        .channel_context()
        .unwrap()
        .set(&ChannelContext::new().with_name("a\0b"))
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("give the channel context", ErrorKind::InvalidInput)
    );
    assert!(lib.of_kind(kind::EXTRA_CALL).is_empty());
}

#[test]
fn a_plugin_that_refuses_the_context_is_refused() {
    let (_lib, mut p) = with(extra_ext::INFO_LISTENER, extra_fault::CHANNEL_REFUSES);
    let e = p.channel_context().unwrap().set(&full()).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
}

#[test]
fn a_list_the_plugin_keeps_stays_readable_and_is_parked_not_freed() {
    let (lib, mut p) = with(extra_ext::INFO_LISTENER, extra_fault::CHANNEL_KEEP);
    let created = p.counts().parked_objects;
    p.channel_context().unwrap().set(&full()).unwrap();
    assert_eq!(
        p.counts().parked_objects,
        created + 1,
        "the plugin took a reference"
    );
    assert_eq!(lib.extra_kept(0), kResultOk, "the kept list still answers");
    assert_eq!(lib.extra_kept(2), 2, "with the channel index it was given");
    // A later context is another list: the kept one is never taken back or changed.
    p.channel_context()
        .unwrap()
        .set(&ChannelContext::new().with_index(nz(7), "Input", nz(1)))
        .unwrap();
    assert_eq!(p.counts().parked_objects, created + 2);
    assert_eq!(lib.extra_kept(2), 7, "the plugin now keeps the second list");
    assert_eq!(lib.extra_kept(1), 0);
    for round in 0..20u64 {
        p.channel_context().unwrap().set(&full()).unwrap();
        assert_eq!(p.counts().parked_objects, created + 3 + round);
    }
}

#[test]
fn a_list_nobody_kept_is_taken_back_by_the_next_call() {
    let (_lib, mut p) = with(extra_ext::INFO_LISTENER, 0);
    let created = p.counts().parked_objects;
    for _ in 0..50 {
        p.channel_context().unwrap().set(&full()).unwrap();
        assert_eq!(p.counts().parked_objects, created + 1);
    }
}

// ---- the XML representation ----

#[test]
fn the_representation_is_written_to_the_writer() {
    let (lib, mut p) = with(extra_ext::XML, 0);
    let mut out = Cursor::new(Vec::new());
    let info = RepresentationInfo::new("HardwareCompany")
        .with_name("ProductRemote")
        .with_version("1.0")
        .with_host("Nuendo");
    p.xml_representation()
        .unwrap()
        .write(&info, &mut out)
        .unwrap();
    assert_eq!(out.into_inner(), b"<vstXML/>");
    assert_eq!(
        texts(&lib),
        ["HardwareCompany", "ProductRemote", "1.0", "Nuendo"]
    );
}

#[cfg(feature = "representation")]
#[test]
fn the_representation_is_read() {
    let (_lib, mut p) = with(extra_ext::XML, 0);
    let view = p.xml_representation().unwrap();

    let read = view.read(&RepresentationInfo::generic(8)).unwrap().unwrap();

    let [page] = &read.pages[..] else {
        panic!("one page: {read:?}")
    };
    assert_eq!((page.name.as_str(), page.cells.len()), ("Main Page", 2));
    let layer = &page.cells[0].layers[0];
    assert_eq!(layer.kind, Some(tutti_vst3::LayerKind::Knob));
    assert_eq!(layer.param, Some(tutti_vst3::tutti_param::ParamId::new(1)));
    assert!(page.cells[1].layers.is_empty());
    // A remote the plugin has none for, and XML without a representation.
    let none = view.read(&RepresentationInfo::new("Nobody")).unwrap();
    assert_eq!(none, None);
    let empty = view.read(&RepresentationInfo::new("Yamaha")).unwrap_err();
    assert_eq!(empty.kind(), ErrorKind::Malformed);
}

#[test]
fn a_plugin_without_a_representation_for_the_remote_refuses() {
    let (_lib, mut p) = with(extra_ext::XML, 0);
    let mut out = Cursor::new(Vec::new());
    let view = p.xml_representation().unwrap();
    let e = view
        .write(&RepresentationInfo::new("Nobody"), &mut out)
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("get the XML representation", ErrorKind::Refused)
    );
    assert!(out.into_inner().is_empty());
    let (_lib, mut p) = with(extra_ext::XML, extra_fault::XML_FALSE);
    let e = p
        .xml_representation()
        .unwrap()
        .write(&RepresentationInfo::new("x"), &mut Cursor::new(Vec::new()))
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Refused);
}

#[test]
fn another_refusal_is_its_own_kind() {
    let (_lib, mut p) = with(extra_ext::XML, extra_fault::XML_INVALID);
    let e = p
        .xml_representation()
        .unwrap()
        .write(&RepresentationInfo::new("x"), &mut Cursor::new(Vec::new()))
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("get the XML representation", ErrorKind::Refused)
    );
}

#[test]
fn a_field_the_header_cannot_hold_is_the_apps_error_and_the_plugin_is_not_called() {
    let (lib, mut p) = with(extra_ext::XML, 0);
    let view = p.xml_representation().unwrap();
    // 32 `é` are 64 bytes: the field holds 63 and the NUL.
    for bad in ["a\0b".to_owned(), "x".repeat(64), "é".repeat(32)] {
        let e = view
            .write(&RepresentationInfo::new(bad), &mut Cursor::new(Vec::new()))
            .unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidInput);
    }
    let ok = RepresentationInfo::new("x".repeat(63));
    view.write(&ok, &mut Cursor::new(Vec::new())).unwrap();
    assert_eq!(calls(&lib, extra_call::XML).len(), 1);
    let _ = texts(&lib);
    // The field is bytes (`char8`), not ASCII: UTF-8 that fits is passed on whole.
    let moebius = RepresentationInfo::new("Möbius").with_name("é".repeat(31));
    view.write(&moebius, &mut Cursor::new(Vec::new())).unwrap();
    assert_eq!(texts(&lib)[..2], ["Möbius".to_owned(), "é".repeat(31)]);
}

// ---- the automation state ----

#[test]
fn the_automation_state_reaches_the_plugin() {
    let (lib, mut p) = with(extra_ext::AUTOMATION_STATE, 0);
    let mut view = p.automation_state().unwrap();
    view.set(AutomationState::READ | AutomationState::WRITE)
        .unwrap();
    view.set(AutomationState::empty()).unwrap();
    assert_eq!(
        calls(&lib, extra_call::AUTOMATION_STATE),
        [(3, 0.0), (0, 0.0)]
    );
}

#[test]
fn a_plugin_that_refuses_the_automation_state_is_refused() {
    let (_lib, mut p) = with(extra_ext::AUTOMATION_STATE, extra_fault::AUTOMATION_REFUSES);
    let e = p
        .automation_state()
        .unwrap()
        .set(AutomationState::READ)
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("set the automation state", ErrorKind::Refused)
    );
}

// ---- the prefetch support ----

#[test]
fn the_prefetch_support_is_what_the_plugin_says() {
    let (_lib, mut p) = with(extra_ext::PREFETCHABLE, 0);
    assert_eq!(p.prefetchable().unwrap().get().unwrap(), Prefetchable::Yes);
    let (_lib, mut p) = with(extra_ext::PREFETCHABLE, extra_fault::PREFETCH_NOT_YET);
    assert_eq!(
        p.prefetchable().unwrap().get().unwrap(),
        Prefetchable::NotYet
    );
}

#[test]
fn a_prefetch_support_the_header_does_not_define_is_malformed() {
    let (_lib, mut p) = with(extra_ext::PREFETCHABLE, extra_fault::PREFETCH_BAD);
    let e = p.prefetchable().unwrap().get().unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("read the prefetch support", ErrorKind::Malformed)
    );
    let (_lib, mut p) = with(extra_ext::PREFETCHABLE, extra_fault::PREFETCH_REFUSES);
    assert_eq!(
        p.prefetchable().unwrap().get().unwrap_err().kind(),
        ErrorKind::Refused
    );
}

#[test]
fn the_instrument_has_the_prefetch_support_too() {
    let lib = Lib::new();
    lib.set_extra_exts(extra_ext::PREFETCHABLE);
    let mut p = make(&lib, INSTRUMENT_CLASS);
    assert_eq!(p.prefetchable().unwrap().get().unwrap(), Prefetchable::Yes);
}

// ---- the parameters by function and the compatible parameters ----

#[test]
fn a_parameter_is_found_by_its_function_in_its_unit() {
    let (lib, mut p) = with(extra_ext::FUNCTION_NAME, 0);
    let view = p.param_function().unwrap();
    let unit = |n| UnitId::new(n).unwrap();
    assert_eq!(
        view.param_for_function(UnitId::ROOT, function_name::COMP_GAIN_REDUCTION)
            .unwrap(),
        Some(ParamId::new(9))
    );
    assert_eq!(
        view.param_for_function(unit(1), function_name::DRY_WET_MIX)
            .unwrap(),
        Some(ParamId::new(17))
    );
    assert_eq!(
        view.param_for_function(unit(2), function_name::DRY_WET_MIX)
            .unwrap(),
        None,
        "kResultFalse"
    );
    let e = view
        .param_for_function(UnitId::ROOT, function_name::RANDOMIZE)
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("find a parameter by its function", ErrorKind::Malformed),
        "kResultOk with kNoParamId contradicts itself"
    );
    assert_eq!(calls(&lib, extra_call::FUNCTION_NAME).len(), 4);
    assert_eq!(texts(&lib)[0], "Comp:GainReduction");
}

#[test]
fn a_function_name_with_a_nul_is_the_apps_error() {
    let (lib, mut p) = with(extra_ext::FUNCTION_NAME, 0);
    let e = p
        .param_function()
        .unwrap()
        .param_for_function(UnitId::ROOT, "a\0b")
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("find a parameter by its function", ErrorKind::InvalidInput)
    );
    assert!(lib.of_kind(kind::EXTRA_CALL).is_empty());
}

#[test]
fn a_parameter_id_the_host_owns_is_malformed_in_both() {
    let (_lib, mut p) = with(extra_ext::FUNCTION_NAME, extra_fault::FUNCTION_ID_HIGH);
    let e = p
        .param_function()
        .unwrap()
        .param_for_function(UnitId::new(1).unwrap(), function_name::DRY_WET_MIX)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Malformed);
    let (_lib, mut p) = with(extra_ext::REMAP, extra_fault::REMAP_ID_HIGH);
    let e = p
        .remap_param()
        .unwrap()
        .compatible_param(&class(GAIN_CLASS), ParamId::new(3))
        .unwrap_err();
    assert_eq!(
        (call_of(&e), e.kind()),
        ("find the compatible parameter", ErrorKind::Malformed)
    );
}

#[test]
fn the_parameter_that_replaces_another_plugins_is_asked_by_class_and_id() {
    let (lib, mut p) = with(extra_ext::REMAP, 0);
    let view = p.remap_param().unwrap();
    assert_eq!(
        view.compatible_param(&class(GAIN_CLASS), ParamId::new(3))
            .unwrap(),
        Some(ParamId::new(7))
    );
    assert_eq!(
        view.compatible_param(&class(GAIN_CLASS), ParamId::new(4))
            .unwrap(),
        None
    );
    assert_eq!(
        view.compatible_param(&class(INSTRUMENT_CLASS), ParamId::new(3))
            .unwrap(),
        None
    );
    assert_eq!(calls(&lib, extra_call::REMAP).len(), 3);
}

#[test]
fn a_plugin_without_the_interfaces_has_none_of_the_views() {
    let lib = Lib::new();
    let mut p = make(&lib, GAIN_CLASS);
    assert!(p.channel_context().is_none());
    assert!(p.xml_representation().is_none());
    assert!(p.automation_state().is_none());
    assert!(p.prefetchable().is_none());
    assert!(p.param_function().is_none());
    assert!(p.remap_param().is_none());
}
