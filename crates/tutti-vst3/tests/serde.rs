//! The plain-data records round-trip through a serde format.
#![cfg(feature = "serde")]

use tutti_units::Normalized;
use tutti_vst3::events::{
    BusChannel, EventCapacity, FrameRate, NoteId, NoteOff, PolyPressure, Transport, TransportChord,
};
use tutti_vst3::host::Notices;
use tutti_vst3::param_changes::{ChangeCapacity, ParamPoint};

use tutti_vst3::tutti_midi1::channel_voice::NoteNumber;

fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(
    value: &T,
) {
    let json = serde_json::to_string(value).unwrap();
    let back: T = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, value, "{json}");
}

#[test]
fn the_records_round_trip() {
    let pitch = NoteNumber::new(60).unwrap();
    round_trip(
        &NoteOff::new(BusChannel::new(2), pitch, 0.5)
            .with_tuning(12.0)
            .with_note_id(NoteId::new(7).unwrap()),
    );
    round_trip(
        &PolyPressure::new(BusChannel::new(2), pitch, 0.25).with_note_id(NoteId::new(7).unwrap()),
    );
    round_trip(&EventCapacity::new(3, 4));
    round_trip(&ChangeCapacity::new(3, 4));
    round_trip(&ParamPoint::new(5, Normalized::new(0.5).unwrap()));
    round_trip(&Notices::default());
    let mut transport = Transport::new(48_000.0);
    transport.playing = true;
    transport.cycle = Some((1.0, 2.0));
    transport.clock = Some(-3);
    transport.smpte = Some((10, FrameRate::new(30)));
    transport.chord = Some(TransportChord::new(
        pitch,
        NoteNumber::new(62).unwrap(),
        0x0FFF,
    ));
    round_trip(&transport);
}

#[test]
fn the_controller_and_state_records_round_trip() {
    use tutti_vst3::ext::controller::{KnobMode, ParameterFlags, ParameterInfo};
    use tutti_vst3::ext::messaging::{Side, Value};
    use tutti_vst3::ext::state::{StateContext, StateType};
    use tutti_vst3::id::UnitId;

    round_trip(
        &ParameterInfo::new(
            tutti_units::ParamId::new(7),
            "Gain",
            Normalized::new(0.5).unwrap(),
        )
        .with_short_title("Gn")
        .with_units("dB")
        .with_step_count(3)
        .with_unit(UnitId::new(1))
        .with_flags(ParameterFlags::CAN_AUTOMATE | ParameterFlags::IS_LIST),
    );
    round_trip(&KnobMode::Linear);
    round_trip(&Side::Controller);
    for value in [
        Value::Int(-1),
        Value::Float(0.5),
        Value::String("h\u{e9}llo".into()),
        Value::Binary(vec![1, 2]),
    ] {
        round_trip(&value);
    }
    round_trip(
        &StateContext::new(StateType::TrackPreset)
            .with_name("Lead")
            .with_file_stem("lead")
            .with_file_name("lead.vstpreset")
            .with_file_path("/presets/lead.vstpreset"),
    );
}

#[test]
fn a_message_round_trips_and_a_bad_one_is_refused_on_the_way_in() {
    use tutti_vst3::ext::messaging::Message;
    let mut m = Message::new("hello").unwrap();
    m.attributes_mut().set("i", 3_i64).unwrap();
    m.attributes_mut().set("s", "text").unwrap();
    round_trip(&m);
    assert!(serde_json::from_str::<Message>(r#"{"id":"","attributes":[]}"#).is_err());
    assert!(
        serde_json::from_str::<Message>(r#"{"id":"a","attributes":[["",{"Int":1}]]}"#).is_err()
    );
}
