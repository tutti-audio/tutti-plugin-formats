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
