//! The conversion between the public events and the C ones, and the transport and its context.

use tutti_vst3_sys::Steinberg::Vst::ProcessContext_::StatesAndFlags_ as sf;

use super::codec::{Arena, context, decode_into, encode, view};
use super::*;
use tutti_units::Bpm;

fn note(n: u8) -> NoteNumber {
    NoteNumber::new(n).unwrap()
}

fn round_trip(body: EventBody<'_>) {
    let event = Event::new(body)
        .with_bus(1)
        .with_ppq_position(Beat::new(2.5))
        .with_flags(EventFlags::IS_LIVE);
    let channels = [4, 4];
    let mut input = Arena::new(256);
    let raw = encode(&event, 7, &mut input, 2, &channels).expect("the event encodes");
    assert_eq!(raw.sampleOffset, 7);
    let mut stored = Arena::new(256);
    // SAFETY: `raw`'s pointers point into `input`, which is alive and holds what it states.
    let (kept, payload) =
        unsafe { decode_into(&raw, &mut stored, 2, &channels) }.expect("the event decodes");
    assert_eq!(
        view(&kept, payload, &stored),
        Some(event),
        "{:?} comes back as it went",
        event.body
    );
}

#[test]
fn every_kind_of_event_goes_out_and_comes_back_whole() {
    let id = NoteId::new(9);
    let ch = BusChannel::new(3);
    round_trip(EventBody::NoteOn(
        NoteOn::new(ch, note(60), Velocity::new(0.5).unwrap())
            .with_tuning(Tuning::new(-12.5).unwrap())
            .with_length(Samples::new(48))
            .with_note_id(id.unwrap()),
    ));
    round_trip(EventBody::NoteOff(
        NoteOff::new(ch, note(61), Velocity::new(0.25).unwrap())
            .with_tuning(Tuning::new(3.0).unwrap())
            .with_note_id(id.unwrap()),
    ));
    round_trip(EventBody::PolyPressure(
        PolyPressure::new(ch, note(62), Normalized::new(0.75).unwrap()).with_note_id(id.unwrap()),
    ));
    round_trip(EventBody::NoteExpression(NoteExpression::new(
        NoteExpressionTypeId::new(3).unwrap(),
        id,
        Normalized::new(0.125).unwrap(),
    )));
    round_trip(EventBody::NoteExpressionInt {
        type_id: NoteExpressionTypeId::new(4).unwrap(),
        note: id,
        value: 1 << 40,
    });
    round_trip(EventBody::NoteExpressionText {
        type_id: NoteExpressionTypeId::new(5).unwrap(),
        note: None,
        text: "vibrato \u{e9}\u{1d11e}",
    });
    round_trip(EventBody::Data {
        kind: DataKind::SysEx,
        bytes: &[0xF0, 0x7E, 0x00, 0xF7],
    });
    round_trip(EventBody::Chord(ChordEvent::new(
        note(60),
        note(48),
        0b1001_0001,
        "C maj",
    )));
    round_trip(EventBody::Scale(ScaleEvent::new(
        note(2),
        0xAB5,
        "D dorian",
    )));
    round_trip(EventBody::LegacyMidiCcOut(LegacyMidiCcOut::new(
        7,
        MidiChannel::new(2).unwrap(),
        U7::new(3).unwrap(),
        U7::new(4).unwrap(),
    )));
}

#[test]
fn a_plugin_event_with_a_wrong_field_is_refused_whole_and_one_that_is_fine_after_it_is_kept() {
    let mut arena = Arena::new(64);
    let mut stored = Arena::new(64);
    let channels = [4];
    let good = Event::new(EventBody::NoteOn(NoteOn::new(
        BusChannel::new(0),
        note(60),
        Velocity::new(0.5).unwrap(),
    )));
    let raw = encode(&good, 0, &mut arena, 1, &channels).unwrap();
    // A chord root above 127.
    let mut chord = raw;
    chord.r#type = tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kChordEvent as u16;
    chord.__field0.chord = tutti_vst3_sys::Steinberg::Vst::ChordEvent {
        root: 200,
        bassNote: 0,
        mask: 0,
        textLen: 0,
        text: std::ptr::null(),
    };
    // SAFETY: no pointer is followed: the text length is 0.
    assert!(unsafe { decode_into(&chord, &mut stored, 1, &channels) }.is_err());
    // A note-expression value with the invalid type id.
    let mut expression = raw;
    expression.r#type =
        tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kNoteExpressionValueEvent as u16;
    expression.__field0.noteExpressionValue =
        tutti_vst3_sys::Steinberg::Vst::NoteExpressionValueEvent {
            typeId: u32::MAX,
            noteId: -1,
            value: 0.5,
        };
    // SAFETY: as above.
    assert!(unsafe { decode_into(&expression, &mut stored, 1, &channels) }.is_err());
    // A NaN tuning.
    let mut nan = raw;
    nan.__field0.noteOn.tuning = f32::NAN;
    // SAFETY: as above.
    assert!(unsafe { decode_into(&nan, &mut stored, 1, &channels) }.is_err());
    // A legacy controller output with a channel above 15, or a value above 127 (a negative `int8`).
    let mut cc = raw;
    cc.r#type = tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kLegacyMIDICCOutEvent as u16;
    for (channel, value, value2, ok) in [
        (15, 127, 0, true),
        (16, 0, 0, false),
        (-1, 0, 0, false),
        (0, -1, 0, false),
        (0, 0, -128, false),
    ] {
        cc.__field0.midiCCOut = tutti_vst3_sys::Steinberg::Vst::LegacyMIDICCOutEvent {
            controlNumber: 130,
            channel,
            value,
            value2,
        };
        // SAFETY: as above.
        let decoded = unsafe { decode_into(&cc, &mut stored, 1, &channels) };
        assert_eq!(
            decoded.is_ok(),
            ok,
            "channel {channel}, value {value}, value2 {value2}"
        );
    }
    // The good one is kept.
    // SAFETY: as above.
    assert!(unsafe { decode_into(&raw, &mut stored, 1, &channels) }.is_ok());
}

#[test]
fn a_data_event_that_states_more_bytes_than_the_arena_holds_is_refused_before_it_is_read() {
    let mut stored = Arena::new(8);
    // SAFETY: `Event` is plain integers, floats and pointers: all-zero is a valid value.
    let mut raw: tutti_vst3_sys::Steinberg::Vst::Event = unsafe { std::mem::zeroed() };
    raw.r#type = tutti_vst3_sys::Steinberg::Vst::Event_::EventTypes_::kDataEvent as u16;
    // A size far past the arena, over a pointer that is not readable: the size is checked first.
    raw.__field0.data = tutti_vst3_sys::Steinberg::Vst::DataEvent {
        size: u32::MAX,
        r#type: 0,
        bytes: std::ptr::dangling(),
    };
    // SAFETY: the pointer is never followed: the size is refused first.
    let refusal = unsafe { decode_into(&raw, &mut stored, 1, &[1]) };
    assert!(refusal.is_err());
}

#[test]
fn the_context_carries_every_field_of_the_transport_with_its_validity_flag() {
    let mut t = Transport::new();
    t.playing = true;
    t.cycle_active = true;
    t.recording = true;
    t.project_time_samples = 12_345;
    t.project_time_music = Some(Beat::new(8.5));
    t.bar_position = Some(Beat::new(8.0));
    t.cycle = Some(LoopRange::new(Beat::new(4.0), Beat::new(12.0)).unwrap());
    t.tempo = Some(Bpm::new(133.0).unwrap());
    t.time_signature = Some(TimeSignature::new(
        SignatureNumber::new(7).unwrap(),
        SignatureNumber::new(8).unwrap(),
    ));
    t.smpte = Some(Smpte::new(90, FrameRate::new(29)));
    t.clock = Some(-17);
    t.chord = Some(TransportChord::new(
        note(60),
        note(62),
        ChordMask::new(0x0FFF).unwrap(),
    ));
    let c = context(&t, 44_100.0, Some(99), Some(54_321)).unwrap();
    for flag in [
        sf::kPlaying,
        sf::kCycleActive,
        sf::kRecording,
        sf::kSystemTimeValid,
        sf::kContTimeValid,
        sf::kProjectTimeMusicValid,
        sf::kBarPositionValid,
        sf::kCycleValid,
        sf::kTempoValid,
        sf::kTimeSigValid,
        sf::kSmpteValid,
        sf::kClockValid,
        sf::kChordValid,
    ] {
        assert_ne!(c.state & flag as u32, 0, "flag {}", flag as u32);
    }
    assert_eq!(c.sampleRate, 44_100.0);
    assert_eq!(c.projectTimeSamples, 12_345);
    assert_eq!(c.systemTime, 99);
    assert_eq!(c.continousTimeSamples, 54_321);
    assert_eq!(c.projectTimeMusic, 8.5);
    assert_eq!(c.barPositionMusic, 8.0);
    assert_eq!((c.cycleStartMusic, c.cycleEndMusic), (4.0, 12.0));
    assert_eq!(c.tempo, 133.0);
    assert_eq!((c.timeSigNumerator, c.timeSigDenominator), (7, 8));
    assert_eq!(c.smpteOffsetSubframes, 90);
    assert_eq!(c.frameRate.framesPerSecond, 29);
    assert_eq!(c.samplesToNextClock, -17);
    assert_eq!(
        (c.chord.keyNote, c.chord.rootNote, c.chord.chordMask),
        (60, 62, 0x0FFF),
        "the chord mask is its 12 bits"
    );
}

#[test]
fn a_position_that_is_not_finite_is_refused_where_it_is_sent() {
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut t = Transport::new();
        t.project_time_music = Some(Beat::new(bad));
        assert!(
            context(&t, 48_000.0, Some(1), None).is_none(),
            "project time {bad}"
        );
        let mut t = Transport::new();
        t.bar_position = Some(Beat::new(bad));
        assert!(
            context(&t, 48_000.0, Some(1), None).is_none(),
            "bar position {bad}"
        );
        assert!(LoopRange::new(Beat::new(bad), Beat::new(1.0)).is_none());
        assert!(LoopRange::new(Beat::new(0.0), Beat::new(bad)).is_none());
        let event = Event::new(EventBody::NoteOff(NoteOff::new(
            BusChannel::new(0),
            NoteNumber::new(60).unwrap(),
            Velocity::new(0.0).unwrap(),
        )))
        .with_ppq_position(Beat::new(bad));
        let mut arena = Arena::new(64);
        assert!(encode(&event, 0, &mut arena, 1, &[4]).is_err(), "ppq {bad}");
    }
    assert!(
        LoopRange::new(Beat::new(2.0), Beat::new(2.0)).is_some(),
        "an empty cycle is a range"
    );
}

#[test]
fn a_time_signature_reaches_the_context_whole_and_an_absent_one_is_four_four_without_its_flag() {
    let big = SignatureNumber::new(i32::MAX).unwrap();
    let mut t = Transport::new();
    t.time_signature = Some(TimeSignature::new(big, SignatureNumber::new(1).unwrap()));
    let c = context(&t, 48_000.0, Some(1), Some(54_321)).unwrap();
    assert_eq!((c.timeSigNumerator, c.timeSigDenominator), (i32::MAX, 1));
    let c = context(&Transport::new(), 48_000.0, Some(1), None).unwrap();
    assert_eq!((c.timeSigNumerator, c.timeSigDenominator), (4, 4));
    assert_eq!(c.state & sf::kTimeSigValid as u32, 0);
}

#[test]
fn a_frame_rate_sends_its_pull_down_and_drop_flags_and_an_absent_field_sets_no_flag() {
    for (pull_down, drop_frame, flags) in [
        (false, false, 0),
        (true, false, 1),
        (false, true, 2),
        (true, true, 3),
    ] {
        let mut t = Transport::new();
        let mut rate = FrameRate::new(30);
        rate.pull_down = pull_down;
        rate.drop_frame = drop_frame;
        t.smpte = Some(Smpte::new(0, rate));
        assert_eq!(
            context(&t, 48_000.0, Some(1), None)
                .unwrap()
                .frameRate
                .flags,
            flags
        );
    }
    let c = context(&Transport::new(), 48_000.0, Some(1), None).unwrap();
    assert_ne!(c.state & sf::kSystemTimeValid as u32, 0, "the binding's");
    let valid = [
        sf::kContTimeValid,
        sf::kProjectTimeMusicValid,
        sf::kBarPositionValid,
        sf::kCycleValid,
        sf::kTempoValid,
        sf::kTimeSigValid,
        sf::kSmpteValid,
        sf::kClockValid,
        sf::kChordValid,
    ];
    assert!(valid.iter().all(|&f| c.state & f as u32 == 0));
}
