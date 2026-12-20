//! The plain-data records round-trip through a serde format.
#![cfg(feature = "serde")]

use tutti_units::{Bpm, Normalized, Velocity};
use tutti_vst3::events::{
    BusChannel, ChordMask, EventCapacity, FrameRate, LoopRange, NoteId, NoteOff, PolyPressure,
    QuarterNotes, SignatureNumber, Smpte, TimeSignature, Transport, TransportChord, Tuning,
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
        &NoteOff::new(BusChannel::new(2), pitch, Velocity::new(0.5).unwrap())
            .with_tuning(Tuning::new(12.0).unwrap())
            .with_note_id(NoteId::new(7).unwrap()),
    );
    round_trip(
        &PolyPressure::new(BusChannel::new(2), pitch, Normalized::new(0.25).unwrap())
            .with_note_id(NoteId::new(7).unwrap()),
    );
    round_trip(&EventCapacity::new(3, 4));
    round_trip(&ChangeCapacity::new(3, 4));
    round_trip(&ParamPoint::new(5, Normalized::new(0.5).unwrap()));
    round_trip(&Notices::default());
    let mut transport = Transport::new();
    transport.playing = true;
    transport.cycle = Some(
        LoopRange::new(
            QuarterNotes::new(1.0).unwrap(),
            QuarterNotes::new(2.0).unwrap(),
        )
        .unwrap(),
    );
    transport.time_signature = Some(TimeSignature::new(
        SignatureNumber::new(6).unwrap(),
        SignatureNumber::new(8).unwrap(),
    ));
    transport.tempo = Some(Bpm::new(90.0).unwrap());
    transport.clock = Some(-3);
    transport.smpte = Some(Smpte::new(10, FrameRate::new(30)));
    transport.chord = Some(TransportChord::new(
        pitch,
        NoteNumber::new(62).unwrap(),
        ChordMask::new(0x0FFF).unwrap(),
    ));
    round_trip(&transport);
}

#[test]
fn the_controller_and_state_records_round_trip() {
    use tutti_vst3::ext::controller::{KnobMode, ParamFlags, ParamInfo};
    use tutti_vst3::ext::messaging::{Side, Value};
    use tutti_vst3::ext::state::{StateContext, StateType};
    use tutti_vst3::id::UnitId;

    round_trip(
        &ParamInfo::new(
            tutti_units::ParamId::new(7),
            "Gain",
            Normalized::new(0.5).unwrap(),
        )
        .with_short_title("Gn")
        .with_units("dB")
        .with_step_count(3)
        .with_unit(UnitId::new(1))
        .with_flags(ParamFlags::CAN_AUTOMATE | ParamFlags::IS_LIST),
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

#[test]
fn the_unit_and_note_records_round_trip() {
    use tutti_vst3::events::NoteExpressionTypeId;
    use tutti_vst3::ext::note_expression::{
        KeyswitchInfo, KeyswitchType, NoteExpressionFlags, NoteExpressionInfo, ValueDescription,
    };
    use tutti_vst3::ext::unit::{ProgramInfo, ProgramListInfo, UnitInfo};
    use tutti_vst3::id::{ProgramListId, UnitId};

    round_trip(
        &UnitInfo::new(UnitId::new(2).unwrap(), "Strings")
            .with_parent(Some(UnitId::ROOT))
            .with_program_list(ProgramListId::new(1)),
    );
    round_trip(&ProgramListInfo::new(
        ProgramListId::new(1).unwrap(),
        "Presets",
        3,
    ));
    round_trip(&ProgramInfo::new(2, "Bright"));
    let half = Normalized::new(0.5).unwrap();
    round_trip(
        &NoteExpressionInfo::new(NoteExpressionTypeId::VOLUME, "Volume")
            .with_short_title("Vol")
            .with_units("dB")
            .with_unit(UnitId::new(1))
            .with_value(ValueDescription::new(half, half, half).with_step_count(2))
            .with_associated_param(Some(tutti_units::ParamId::new(4)))
            .with_flags(NoteExpressionFlags::IS_BIPOLAR),
    );
    let key = NoteNumber::new(24).unwrap();
    round_trip(
        &KeyswitchInfo::new(KeyswitchType::OnTheFly, "Legato", key, key)
            .with_short("Leg")
            .with_remapped(NoteNumber::new(100))
            .with_unit(UnitId::new(1)),
    );
}

#[test]
fn the_mapping_the_context_and_the_small_records_round_trip() {
    use tutti_vst3::ext::automation_state::AutomationState;
    use tutti_vst3::ext::channel_context::{ChannelContext, ChannelPluginLocation};
    use tutti_vst3::ext::midi_mapping::{
        CtrlNumber, Midi1Assignment, Midi2Assignment, Midi2Controller,
    };
    use tutti_vst3::ext::prefetch::Prefetchable;
    use tutti_vst3::ext::representation::RepresentationInfo;
    use tutti_vst3::rgb::RGBA8;

    let channel = tutti_midi1::MidiChannel::new(3).unwrap();
    let param = tutti_units::ParamId::new(9);
    round_trip(&Midi1Assignment::new(
        param,
        1,
        channel,
        CtrlNumber::PITCH_BEND,
    ));
    round_trip(&Midi2Assignment::new(
        param,
        1,
        channel,
        Midi2Controller::from_parts(3, true, 4).unwrap(),
    ));
    round_trip(
        &ChannelContext::new()
            .with_name("Lead Vocal")
            .with_uid("uid-\u{e9}")
            .with_runtime_id(-5)
            .with_color(RGBA8::new(1, 2, 3, 255))
            .with_image(vec![1, 2, 3])
            .with_location(ChannelPluginLocation::Panner),
    );
    round_trip(&RepresentationInfo::new("Yamaha").with_name("M\u{f6}bius"));
    round_trip(&(AutomationState::READ | AutomationState::WRITE));
    round_trip(&Prefetchable::NotYet);
}

#[test]
fn the_range_types_serialize_as_their_raw_and_refuse_outside_it() {
    use tutti_test_support::range_contract::{RangeContract, check_range_serde};
    use tutti_vst3::ext::midi_mapping::{CtrlNumber, Midi2Controller};

    check_range_serde(&RangeContract {
        new: CtrlNumber::new,
        get: CtrlNumber::get,
        valid: &[0, 1, 129],
        invalid: &[-1, 130, 300],
    });
    check_range_serde(&RangeContract {
        new: Midi2Controller::new,
        get: Midi2Controller::get,
        valid: &[0, 0x7FFF],
        invalid: &[0x8000, u16::MAX],
    });
}

#[test]
fn the_ids_deserialize_through_their_range() {
    use tutti_test_support::range_contract::{RangeContract, check_range_serde};
    use tutti_vst3::events::NoteExpressionTypeId;
    use tutti_vst3::ext::data_exchange::DataQueueId;
    use tutti_vst3::id::{ProgramListId, UnitId};

    check_range_serde(&RangeContract {
        new: UnitId::new,
        get: UnitId::get,
        valid: &[0, 9],
        invalid: &[-1, -5],
    });
    check_range_serde(&RangeContract {
        new: ProgramListId::new,
        get: ProgramListId::get,
        valid: &[0, 9],
        invalid: &[-1, -5],
    });
    check_range_serde(&RangeContract {
        new: NoteId::new,
        get: NoteId::get,
        valid: &[0, -1000],
        invalid: &[-1],
    });
    check_range_serde(&RangeContract {
        new: NoteExpressionTypeId::new,
        get: NoteExpressionTypeId::get,
        valid: &[0, 7],
        invalid: &[u32::MAX],
    });
    check_range_serde(&RangeContract {
        new: DataQueueId::new,
        get: DataQueueId::get,
        valid: &[0, 7],
        invalid: &[u32::MAX],
    });
}

#[test]
fn the_event_values_deserialize_through_their_range() {
    use tutti_test_support::range_contract::{RangeContract, check_range_serde};
    use tutti_vst3::events::QuarterNotes;

    check_range_serde(&RangeContract {
        new: Tuning::new,
        get: Tuning::get,
        valid: &[0.0, -12.5],
        invalid: &[f64::NAN, f64::INFINITY],
    });
    check_range_serde(&RangeContract {
        new: QuarterNotes::new,
        get: QuarterNotes::get,
        valid: &[0.0, 2.5],
        invalid: &[f64::NAN, f64::INFINITY],
    });
}

#[test]
fn a_loop_range_that_ends_before_it_starts_does_not_deserialize() {
    let range = LoopRange::new(
        QuarterNotes::new(1.0).unwrap(),
        QuarterNotes::new(2.0).unwrap(),
    )
    .unwrap();
    let json = serde_json::to_string(&range).unwrap();
    assert_eq!(serde_json::from_str::<LoopRange>(&json).unwrap(), range);
    let backwards = json.replace("1.0", "5.0");
    assert!(
        serde_json::from_str::<LoopRange>(&backwards).is_err(),
        "{backwards}"
    );
}
