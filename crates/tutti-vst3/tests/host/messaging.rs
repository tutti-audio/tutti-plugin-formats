//! Messages the app sends to a plugin's halves, and replies a half sends from inside the call.

use tutti_vst3::ext::messaging::{Attributes, Message, Side, Value};
use tutti_vst3::{ErrorKind, Operation};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, Record, ext, fault, kind, role};

use crate::fixture::{Lib, make};

fn connected() -> Lib {
    let lib = Lib::new();
    lib.set_exts(ext::CONNECTION_POINT);
    lib
}

fn of(records: &[Record], k: u32) -> Vec<Record> {
    records.iter().filter(|r| r.kind == k).cloned().collect()
}

fn who(r: &Record) -> i64 {
    r.c & 0xFF
}

fn texts(lib: &Lib) -> Vec<String> {
    let mut all = Vec::new();
    while let Some(t) = lib.take_text() {
        all.push(String::from_utf16(&t).unwrap());
    }
    all
}

fn full() -> Message {
    let mut m = Message::new("hello").unwrap();
    let a = m.attributes_mut();
    a.set("int", -5_i64).unwrap();
    a.set("float", 2.5_f64).unwrap();
    a.set("string", "h\u{e9}llo").unwrap();
    a.set("binary", vec![1u8, 2, 3]).unwrap();
    m
}

#[test]
fn a_message_reaches_the_half_it_names_with_its_attributes() {
    for (side, expected) in [
        (Side::Component, i64::from(role::GAIN)),
        (Side::Controller, i64::from(role::CONTROLLER)),
    ] {
        let lib = connected();
        let mut plugin = make(&lib, GAIN_CLASS);
        let _ = lib.records();
        while lib.take_text().is_some() {}
        plugin.messaging().send(side, &full()).unwrap();
        let records = lib.records();
        let notify = of(&records, kind::NOTIFY);
        assert_eq!(notify.len(), 1);
        assert_eq!(who(&notify[0]), expected, "{side:?}");
        assert_eq!(notify[0].b, "hello".len() as i64);
        let attrs = of(&records, kind::MESSAGE_ATTRIBUTE);
        assert_eq!(
            attrs.iter().map(|r| (r.a, r.b)).collect::<Vec<_>>(),
            [(0, 0), (1, 0), (2, 0), (3, 0)],
            "int, float, string and binary were read back"
        );
        assert_eq!(attrs[0].c, -5);
        assert_eq!(attrs[1].x, 2.5);
        let texts = texts(&lib);
        assert_eq!(texts[0], "hello");
        assert!(texts.contains(&"h\u{e9}llo".to_owned()), "{texts:?}");
    }
}

#[test]
fn both_sides_of_a_single_component_plugin_are_its_one_object() {
    let lib = connected();
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    let _ = lib.records();
    for side in [Side::Component, Side::Controller] {
        plugin.messaging().send(side, &full()).unwrap();
    }
    let notify = of(&lib.records(), kind::NOTIFY);
    assert_eq!(notify.len(), 2);
    assert_eq!(who(&notify[0]), who(&notify[1]));
}

#[test]
fn a_half_without_the_connection_interface_is_unsupported() {
    let lib = Lib::new();
    lib.set_exts(0);
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    let e = plugin
        .messaging()
        .send(Side::Component, &full())
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.operation()),
        (ErrorKind::Unsupported, Operation::SendMessage)
    );
}

#[test]
fn a_half_that_does_not_take_the_message_refuses_it() {
    let lib = connected();
    let mut plugin = make(&lib, GAIN_CLASS);
    lib.set_result(
        tutti_vst3_test_plugin::call::NOTIFY,
        tutti_vst3_sys::Steinberg::kResultFalse,
    );
    let e = plugin
        .messaging()
        .send(Side::Controller, &full())
        .unwrap_err();
    assert_eq!(
        (e.kind(), e.operation(), e.tresult()),
        (
            ErrorKind::Refused,
            Operation::SendMessage,
            Some(tutti_vst3_sys::Steinberg::kResultFalse)
        )
    );
}

#[test]
fn a_reply_sent_from_inside_notify_reaches_the_other_half() {
    let lib = connected();
    let mut plugin = make(&lib, GAIN_CLASS);
    lib.set_fault(fault::REPLY_IN_NOTIFY);
    let _ = lib.records();
    plugin
        .messaging()
        .send(Side::Controller, &Message::new("ping").unwrap())
        .unwrap();
    let notify = of(&lib.records(), kind::NOTIFY);
    assert_eq!(notify.len(), 2, "the ping and the reply: {notify:?}");
    assert_eq!(who(&notify[0]), i64::from(role::CONTROLLER));
    assert_ne!(
        who(&notify[1]),
        who(&notify[0]),
        "the reply went to the other half"
    );
    assert_eq!(plugin.misthreaded(), 0);
}

#[test]
fn a_message_is_built_from_values_a_plugin_can_carry() {
    assert_eq!(
        Message::new("").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        Message::new("a\0b").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    let mut a = Attributes::new();
    assert!(a.is_empty());
    for bad_key in ["", "k\0"] {
        assert_eq!(
            a.set(bad_key, 1_i64).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(
        a.set("f", f64::NAN).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        a.set("f", f64::INFINITY).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        a.set("s", "a\0b").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(a.is_empty(), "a refused value leaves nothing");
    assert_eq!(a.set("i", 1_i64).unwrap(), None);
    assert_eq!(a.set("s", "x").unwrap(), None);
    assert_eq!(
        a.set("i", 2_i64).unwrap(),
        Some(Value::Int(1)),
        "the replaced value"
    );
    assert_eq!(a.len(), 2);
    assert_eq!(
        a.iter().map(|(k, _)| k).collect::<Vec<_>>(),
        ["i", "s"],
        "in the order the keys were first set"
    );
    assert_eq!(a.get("i"), Some(&Value::Int(2)));
    assert_eq!(a.remove("s"), Some(Value::String("x".into())));
    assert_eq!(a.get("s"), None);
}
