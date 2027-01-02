//! The plain values round-trip through a serde format.
#![cfg(all(target_os = "macos", feature = "serde"))]

use tutti_au::tutti_music::TimeSignature;
use tutti_au::tutti_ump::Ump;
use tutti_au::tutti_units::{Beat, Bpm, LoopRange, Samples};
use tutti_au::{
    AudioUnitProcess, ChannelCapability, ComponentId, ComponentVersion, DisplayScale, Event,
    FourCc, MidiEvent, MusicalContext, Notices, ParameterAddress, ParameterEdit, ParameterEditKind,
    ParameterEvent, ParameterFlags, ParameterUnit, Preset, RenderQuality, TransportFlags,
    TransportState, ViewConfiguration, ViewSize, component_type,
};
use tutti_test_support::range_contract::{RangeContract, check_range_serde};

fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(
    value: &T,
) {
    let json = serde_json::to_string(value).unwrap();
    let back: T = serde_json::from_str(&json).unwrap();
    assert_eq!(&back, value, "{json}");
}

#[test]
fn a_quality_outside_the_range_does_not_load() {
    check_range_serde(&RangeContract {
        new: RenderQuality::new,
        get: RenderQuality::get,
        valid: &[0, 127],
        invalid: &[128],
    });
}

#[test]
fn the_values_round_trip() {
    round_trip(&ComponentId {
        kind: component_type::EFFECT,
        subtype: FourCc::new(*b"dely"),
        manufacturer: FourCc::new([0xFF, 0, b'"', b' ']),
    });
    round_trip(&ComponentVersion::from(0x0102_0304));
    round_trip(&(ParameterFlags::CAN_RAMP | ParameterFlags::from_bits_retain(1)));
    round_trip(&[ParameterUnit::Hertz, ParameterUnit::Unknown(99)]);
    round_trip(&DisplayScale::Logarithmic);
    round_trip(&[AudioUnitProcess::SystemDefault, AudioUnitProcess::Separate]);
    round_trip(&(Notices::LATENCY | Notices::VIEW_SIZE));
    let address = ParameterAddress::new(u64::MAX);
    round_trip(&ParameterEdit {
        address,
        kind: ParameterEditKind::Touch,
        value: 0.1,
        host_time: 7,
    });
    round_trip(&Event::from(ParameterEvent {
        address,
        value: 0.1,
        ramp: Samples::new(64),
    }));
    round_trip(&Event::from(MidiEvent {
        cable: 3,
        packet: Ump::default(),
    }));
    round_trip(&ChannelCapability {
        inputs: -1,
        outputs: 2,
    });
    round_trip(&Preset::user("Mine"));
    let beats = [1.0, 5.0].map(Beat::new);
    round_trip(&MusicalContext {
        tempo: Bpm::new(90.0).unwrap(),
        time_signature: TimeSignature::default(),
        beat_position: beats[0],
        samples_to_next_beat: Samples::new(9),
        measure_downbeat: beats[0],
    });
    round_trip(&TransportState {
        flags: TransportFlags::MOVING,
        sample_position: -3,
        cycle: LoopRange::new(beats[0], beats[1]),
    });
    round_trip(&ViewConfiguration {
        size: ViewSize {
            width: 300.0,
            height: 200.0,
        },
        host_has_controller: true,
    });
}
