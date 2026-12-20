//! The claims of the events guide (`tutti_vst3::events`) that no other test pins: what `process` refuses of an
//! input event, and where the payload capacity ends.

use tutti_midi1::channel_voice::NoteNumber;
use tutti_vst3::events::{
    BusChannel, DataKind, Event, EventBody, NoteExpressionTypeId, NoteOff, NoteOn, PolyPressure,
};
use tutti_vst3::{ErrorKind, Operation};
use tutti_vst3_test_plugin::{INSTRUMENT_CLASS, kind};

use crate::blocks::{self, at};
use crate::fixture::{FRAMES, rig};

fn pitch() -> NoteNumber {
    NoteNumber::new(60).unwrap()
}

/// `capacities()` gives 1024 bytes of payload: the data arena holds exactly that many.
const RAW_BYTES: usize = 1024;

fn run(events: &[Event<'_>]) -> Result<(), tutti_vst3::Error> {
    let mut rig = rig::<f32>(INSTRUMENT_CLASS);
    let mut audio = rig.processor.enter().unwrap();
    audio.start_processing().unwrap();
    let timed: Vec<_> = events.iter().map(|e| at(0, *e)).collect();
    let mut out: Vec<f32> = Vec::new();
    let result = blocks::synth(&mut audio, FRAMES, &timed, &mut out);
    drop(audio);
    if result.is_err() {
        assert!(
            rig.lib.of_kind(kind::PROCESS).is_empty(),
            "a refused block never reaches the plugin"
        );
    }
    result.map(|_| ())
}

fn refused(event: Event<'_>, name: &str) {
    let error = run(&[event]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput, "{name}");
    assert_eq!(error.operation(), Operation::Process, "{name}");
}

#[test]
fn a_pressure_outside_zero_to_one_and_a_tuning_that_is_not_finite_are_refused() {
    let pressure = |p| {
        Event::new(EventBody::PolyPressure(PolyPressure::new(
            BusChannel::new(0),
            pitch(),
            p,
        )))
    };
    refused(pressure(1.5), "a pressure above one");
    refused(pressure(f32::NAN), "a NaN pressure");
    let tuned = |cents| {
        Event::new(EventBody::NoteOn(
            NoteOn::new(BusChannel::new(0), pitch(), 0.5).with_tuning(cents),
        ))
    };
    refused(tuned(f32::NAN), "a NaN tuning");
    refused(tuned(f32::INFINITY), "an infinite tuning");
    refused(
        Event::new(EventBody::NoteOff(
            NoteOff::new(BusChannel::new(0), pitch(), 0.5).with_tuning(f32::NAN),
        )),
        "a NaN tuning on a note off",
    );
    // The header states no range for the tuning (`1.f = +1 cent`): a finite value is passed.
    run(&[tuned(500.0)]).unwrap();
}

#[test]
fn a_payload_fits_the_capacity_exactly_and_one_more_is_refused() {
    let sysex = |bytes: &[u8]| {
        run(&[Event::new(EventBody::Data {
            kind: DataKind::SysEx,
            bytes,
        })])
    };
    let full = vec![0xF0u8; RAW_BYTES];
    sysex(&full).unwrap();
    let over = vec![0xF0u8; RAW_BYTES + 1];
    let error = sysex(&over).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    // A text takes two bytes a unit and one unit of terminator: `RAW_BYTES / 2 - 1` units fit.
    let text = |units: usize| {
        let text = "a".repeat(units);
        run(&[Event::new(EventBody::NoteExpressionText {
            type_id: NoteExpressionTypeId::VOLUME,
            note: None,
            text: &text,
        })])
    };
    text(RAW_BYTES / 2 - 1).unwrap();
    assert_eq!(
        text(RAW_BYTES / 2).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
}
