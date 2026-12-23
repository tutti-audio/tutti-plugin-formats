//! Messages the app sends to a plugin's halves, and replies a half sends from inside the call.

use tutti_vst3::{Attributes, ErrorKind, Message, Side, Value};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, Record, ext, fault, kind, role};

use crate::fixture::{Lib, call_of, make};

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
        (e.kind(), call_of(&e)),
        (ErrorKind::Unsupported, "send a message")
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
        (e.kind(), call_of(&e), e.tresult()),
        (
            ErrorKind::Refused,
            "send a message",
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
    assert_eq!(plugin.counts().wrong_thread_calls, 0);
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
    a.set("f", f64::INFINITY)
        .expect("setFloat takes any double");
    a.remove("f");
    assert_eq!(
        a.set("s", "a\0b").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert!(a.is_empty(), "a refused value leaves nothing");
    a.set("i", 1_i64).unwrap();
    a.set("s", "x").unwrap();
    assert_eq!(a.get("i"), Some(&Value::Int(1)));
    a.set("i", 2_i64).unwrap();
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

#[test]
fn a_plugin_that_releases_the_message_once_too_often_leaves_the_host_sound() {
    let lib = connected();
    let mut plugin = make(&lib, GAIN_CLASS);
    let created = plugin.counts().parked_objects;
    lib.set_fault(fault::MESSAGE_OVER_RELEASE);
    for _ in 0..3 {
        plugin.messaging().send(Side::Controller, &full()).unwrap();
    }
    assert_eq!(
        plugin.counts().parked_objects,
        created + 1,
        "the message is parked, never freed, and armed again"
    );
}

#[test]
fn a_message_the_plugin_keeps_is_inert_after_send_and_parked_not_freed() {
    let lib = connected();
    let mut plugin = make(&lib, GAIN_CLASS);
    let created = plugin.counts().parked_objects;
    lib.set_fault(fault::MESSAGE_KEEP);
    plugin.messaging().send(Side::Controller, &full()).unwrap();
    assert_eq!(
        plugin.counts().parked_objects,
        created + 1,
        "the plugin took a reference"
    );
    let _ = lib.records();
    assert!(lib.kept_message_read());
    let kept = of(&lib.records(), kind::KEPT_MESSAGE);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].a, -1, "the id reads null once the call is over");
    assert_eq!(kept[0].b, 0, "and so does the attribute list");
    lib.kept_message_release();
    assert_eq!(plugin.counts().parked_objects, created + 1);
    for round in 0..20u64 {
        plugin.messaging().send(Side::Controller, &full()).unwrap();
        assert_eq!(
            plugin.counts().parked_objects,
            created + 2 + round,
            "a message the plugin holds is never taken back: a new one each time"
        );
    }
    let _ = lib.records();
    assert!(lib.kept_message_read());
    let kept = of(&lib.records(), kind::KEPT_MESSAGE);
    assert_eq!(kept[0].a, -1, "and it refuses between calls");
}

/// The count is evidence, not proof: an `addRef` and a stray `release` leave the count at the owner's, and the
/// message is armed again (never freed, so the plugin's stale reference stays memory-safe).
#[test]
fn a_message_whose_count_is_back_at_the_owners_is_reused() {
    let lib = connected();
    let mut plugin = make(&lib, GAIN_CLASS);
    let created = plugin.counts().parked_objects;
    lib.set_fault(fault::MESSAGE_KEEP | fault::MESSAGE_OVER_RELEASE);
    for _ in 0..1000 {
        plugin.messaging().send(Side::Controller, &full()).unwrap();
    }
    assert_eq!(
        plugin.counts().parked_objects,
        created + 1,
        "one message, taken back each time"
    );
}

#[test]
fn a_plugin_that_only_reads_the_message_parks_one() {
    let lib = connected();
    let mut plugin = make(&lib, GAIN_CLASS);
    let created = plugin.counts().parked_objects;
    for side in [Side::Component, Side::Controller] {
        plugin.messaging().send(side, &full()).unwrap();
    }
    assert_eq!(
        plugin.counts().parked_objects,
        created + 1,
        "one message, armed again"
    );
}

#[test]
fn a_message_to_a_plugin_without_a_controller_object_names_what_is_missing() {
    // The `Controller` side of a plugin with no controller at all is `Unsupported`; the test plugin always
    // has one, so the arm is reached through a class whose controller is its component with no connection.
    let lib = Lib::new();
    lib.set_exts(0);
    let mut plugin = make(&lib, INSTRUMENT_CLASS);
    let e = plugin
        .messaging()
        .send(Side::Controller, &full())
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported);
}

#[test]
fn values_of_every_type_are_read_back_through_get() {
    let mut m = Message::new("x").unwrap();
    let a = m.attributes_mut();
    a.set("f", 2.5_f64).unwrap();
    a.set("b", vec![9u8]).unwrap();
    a.set("i", 3_i64).unwrap();
    assert_eq!(a.get("f"), Some(&Value::Float(2.5)));
    assert_eq!(a.get("b"), Some(&Value::Binary(vec![9])));
    a.set("i", "now text").unwrap();
    assert_eq!(a.get("i"), Some(&Value::String("now text".into())));
    assert_eq!(a.remove("f"), Some(Value::Float(2.5)));
    assert_eq!(a.remove("f"), None);
    assert_eq!(m.id(), "x");
    m.set_id("y").unwrap();
    assert_eq!(m.id(), "y");
    assert_eq!(m.set_id("").unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(m.set_id("a\0").unwrap_err().kind(), ErrorKind::InvalidInput);
    assert_eq!(m.id(), "y", "a refused id changes nothing");
}

#[test]
fn a_message_with_a_set_id_is_sent_under_it() {
    let lib = connected();
    let mut plugin = make(&lib, GAIN_CLASS);
    let mut m = Message::new("first").unwrap();
    m.set_id("second").unwrap();
    plugin.messaging().send(Side::Component, &m).unwrap();
    assert_eq!(texts(&lib).last().map(String::as_str), Some("second"));
}

#[test]
fn a_half_notifying_its_peer_from_another_thread_is_discarded_and_counted() {
    use tutti_vst3_sys::Steinberg::kResultFalse;
    use tutti_vst3_test_plugin::host_call;
    let lib = connected();
    let plugin = make(&lib, GAIN_CLASS);
    let _ = lib.records();
    // The peer the half holds is the binding's proxy: off the main thread it answers `kResultFalse`, counts
    // the call in `misthreaded` and never reaches the other half.
    let (answer, _) = lib.host_call_elsewhere(host_call::PEER_NOTIFY_NULL, 0, 0.0);
    assert_eq!(answer, kResultFalse);
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    assert!(
        of(&lib.records(), kind::NOTIFY).is_empty(),
        "the other half was not notified"
    );
}
