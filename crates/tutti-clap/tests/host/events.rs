//! Events both ways: each field the plugin saw, and what is refused, and counted, instead.

use tutti_buffers::{ChannelCount, MaxBlock, PlanesMut};
use tutti_clap::{
    AudioBufferMut, AudioThread, Cookie, ErrorKind, Event, EventBody, EventCapacity, EventFlags,
    Expression, Midi, Midi2, MidiSysex, Note, NoteAddress, NoteExpression, NoteId, NoteOn,
    NoteOnAddress, OutEvents, ParamValue, PortIndex, Process, RawEvent,
};
use tutti_clap_test_plugin::{PLUGIN_COOKIE, Record, kind, mode, slot};
use tutti_events::{Events, Timed};
use tutti_midi1::MidiChannel;
use tutti_midi1::channel_voice::NoteNumber;
use tutti_param::ParamId;
use tutti_units::Samples;
use tutti_units::{Amplitude, Losses, Normalized, SampleRate, Semitones, Velocity};

use crate::fixture::{FRAMES, INSTRUMENT, Lib, make};
use crate::process::{Rig, rig, start_here};

// The CLAP event types of events.h.
const NOTE_ON: i64 = 0;
const NOTE_OFF: i64 = 1;
const NOTE_CHOKE: i64 = 2;
const NOTE_END: i64 = 3;
const NOTE_EXPRESSION: i64 = 4;
const PARAM_VALUE: i64 = 5;
const MIDI: i64 = 10;
const MIDI_SYSEX: i64 = 11;
const MIDI2: i64 = 12;

pub(crate) fn event(body: EventBody<'_>) -> Event<'_> {
    Event::new(body)
}

pub(crate) fn at(offset: usize, event: Event<'_>) -> Timed<Event<'_>> {
    Timed::new(Samples::new(offset), event)
}

fn address(id: i32, port: i16, channel: u8, key: u8) -> NoteAddress {
    let address = NoteAddress::default();
    let address = NoteId::new(id).map_or(address, |id| address.with_note_id(id));
    let address = PortIndex::new(port).map_or(address, |port| address.with_port_index(port));
    let address =
        MidiChannel::new(channel).map_or(address, |channel| address.with_channel(channel));
    NoteNumber::new(key).map_or(address, |key| address.with_key(key))
}

/// One block of `frames` frames with the given events, into a stereo scratch output.
pub(crate) fn block(
    audio: &mut AudioThread<'_>,
    frames: usize,
    items: &[Timed<Event<'_>>],
    out: Option<&mut OutEvents>,
) -> Result<(), ErrorKind> {
    let mut data = [0f32; 2 * FRAMES];
    let mut buffers = [AudioBufferMut::from(
        PlanesMut::new(&mut data[..2 * frames], ChannelCount::STEREO).unwrap(),
    )];
    let events = Events::new(items, Samples::new(frames)).unwrap();
    let mut process = Process::<f32>::new(Samples::new(frames))
        .in_events(events)
        .audio_outputs(&mut buffers);
    if let Some(out) = out {
        process = process.out_events(out);
    }
    audio
        .start_processing()
        .unwrap()
        .process(process)
        .map(|_| ())
        .map_err(|e| e.kind())
}

fn events_seen(rig: &Rig) -> Vec<Record> {
    rig.lib.of_kind(kind::EVENT)
}

#[test]
fn an_activation_with_the_default_capacity_takes_events() {
    let lib = Lib::plain();
    let (mut plugin, mut processor) = make(&lib.entry(), INSTRUMENT)
        .activate::<f32>(
            SampleRate::new(48_000.0).unwrap(),
            Samples::new(1),
            MaxBlock::new(Samples::new(FRAMES)).unwrap(),
            EventCapacity::default(),
        )
        .unwrap();
    let mut audio = start_here(&mut plugin, &mut processor, &lib);
    let choke = event(EventBody::NoteChoke(NoteAddress::default()));
    block(&mut audio, FRAMES, &[at(0, choke)], None).unwrap();
    drop(audio);
    assert_eq!(lib.of_kind(kind::EVENT).len(), 1);
}

#[test]
fn note_events_reach_the_plugin_with_their_address_velocity_time_and_flags() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let velocity = Velocity::new(0.75).unwrap();
    let on = NoteOn::new(
        NoteOnAddress::new(
            PortIndex::new(1).unwrap(),
            MidiChannel::new(2).unwrap(),
            NoteNumber::new(60).unwrap(),
        )
        .with_note_id(NoteId::new(5).unwrap()),
        velocity,
    );
    let wildcard = NoteAddress::default();
    let items = [
        at(
            3,
            Event::new(EventBody::NoteOn(on)).with_flags(EventFlags::IS_LIVE),
        ),
        at(4, event(EventBody::NoteOff(Note::new(wildcard, velocity)))),
        at(5, event(EventBody::NoteChoke(address(5, 1, 2, 60)))),
        at(6, event(EventBody::NoteEnd(address(5, 1, 2, 60)))),
    ];
    block(&mut audio, FRAMES, &items, None).unwrap();
    drop(audio);
    let seen = events_seen(&rig);
    assert_eq!(seen.len(), 4);
    let on = &seen[0];
    assert_eq!(
        (on.i[0], on.i[1], on.i[2], on.i[3]),
        (NOTE_ON, 3, 1, 0),
        "type, time, IS_LIVE, core space"
    );
    assert_eq!(on.i[4] % 8, 0, "the struct's size keeps 8-byte alignment");
    assert_eq!(
        (
            on.i[slot::ID],
            on.i[slot::PORT],
            on.i[slot::CHANNEL],
            on.i[slot::KEY]
        ),
        (5, 1, 2, 60)
    );
    assert_eq!(on.f[0], 0.75);
    let off = &seen[1];
    assert_eq!(off.i[0], NOTE_OFF);
    assert_eq!(
        (
            off.i[slot::ID],
            off.i[slot::PORT],
            off.i[slot::CHANNEL],
            off.i[slot::KEY]
        ),
        (-1, -1, -1, -1),
        "an address left out is CLAP's -1 wildcard"
    );
    assert_eq!((seen[2].i[0], seen[2].i[1]), (NOTE_CHOKE, 5));
    assert_eq!((seen[3].i[0], seen[3].i[1]), (NOTE_END, 6));
    assert_eq!(
        (seen[2].f[0], seen[3].f[0]),
        (0.0, 0.0),
        "choke and end carry no velocity"
    );
}

#[test]
fn a_note_expression_and_midi_events_arrive_as_the_spec_lays_them_out() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let sysex = [0xF0u8, 0x7D, 0x01, 0xF7];
    let items = [
        at(
            1,
            event(EventBody::NoteExpression(NoteExpression::new(
                address(1, 0, 0, 64),
                Expression::Tuning(Semitones::new(-2.5)),
            ))),
        ),
        at(
            2,
            event(EventBody::Midi(Midi::new(
                PortIndex::new(1).unwrap(),
                [0x90, 60, 100],
            ))),
        ),
        at(
            3,
            event(EventBody::MidiSysex(MidiSysex::new(
                PortIndex::new(2).unwrap(),
                &sysex,
            ))),
        ),
        at(
            4,
            event(EventBody::Midi2(Midi2::new(
                PortIndex::new(3).unwrap(),
                [0x4090_3C00, 0xC000_0000, 0, 0],
            ))),
        ),
        at(
            5,
            event(EventBody::Raw(RawEvent::new(7, 99, &[1, 2, 3, 4]).unwrap())),
        ),
    ];
    block(&mut audio, FRAMES, &items, None).unwrap();
    drop(audio);
    let seen = events_seen(&rig);
    assert_eq!(seen.len(), 5);
    assert_eq!(seen[0].i[0], NOTE_EXPRESSION);
    assert_eq!(seen[0].i[slot::EXTRA], 2, "CLAP_NOTE_EXPRESSION_TUNING");
    assert_eq!(seen[0].f[0], -2.5);
    assert_eq!(seen[1].i[0], MIDI);
    assert_eq!(seen[1].i[slot::PORT], 1);
    assert_eq!(seen[1].i[7], 0x90 | 60 << 8 | 100 << 16);
    assert_eq!(seen[2].i[0], MIDI_SYSEX);
    assert_eq!((seen[2].i[slot::PORT], seen[2].i[5]), (2, 4));
    assert_eq!(seen[2].i[7], 0xF0 | 0x7D << 8 | 0x01 << 16 | 0xF7 << 24);
    assert_eq!(
        seen[2].i[8],
        sysex.as_ptr() as i64,
        "the SysEx buffer is the caller's slice"
    );
    assert_eq!(seen[3].i[0], MIDI2);
    assert_eq!(&seen[3].i[5..9], &[0x4090_3C00, 0xC000_0000, 0, 0]);
    let raw = &seen[4];
    assert_eq!((raw.i[0], raw.i[3]), (99, 7), "type 99 of event space 7");
    assert_eq!(raw.i[5], 4, "the payload follows the header, whole");
    assert_eq!(raw.i[7], i64::from_le_bytes([1, 2, 3, 4, 0, 0, 0, 0]));
}

#[test]
fn a_raw_event_of_the_core_space_cannot_be_made() {
    assert!(
        RawEvent::new(0, 5, &[1]).is_none(),
        "space 0 is the core space the typed events own"
    );
    let raw = RawEvent::new(7, 1, &[9, 8]).unwrap();
    assert_eq!(
        (raw.space_id(), raw.type_id(), raw.payload()),
        (7, 1, &[9u8, 8][..])
    );
}

#[test]
fn input_the_activation_cannot_hold_is_refused_before_the_plugin_is_called() {
    let mut rig = rig(INSTRUMENT);
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let capacity = crate::fixture::capacity();
    let note = |_: usize| {
        event(EventBody::Midi(Midi::new(
            PortIndex::new(0).unwrap(),
            [0x90, 60, 100],
        )))
    };
    // One event more than the activation's count.
    let too_many: Vec<_> = (0..=capacity.count).map(|i| at(i, note(i))).collect();
    assert_eq!(
        block(&mut audio, FRAMES, &too_many, None),
        Err(ErrorKind::InvalidInput)
    );
    // Raw payloads that total more than the activation's byte budget.
    let payload = vec![0u8; capacity.raw_bytes / 2 + 1];
    let raws = [
        at(
            1,
            event(EventBody::Raw(RawEvent::new(7, 1, &payload).unwrap())),
        ),
        at(
            2,
            event(EventBody::Raw(RawEvent::new(7, 1, &payload).unwrap())),
        ),
    ];
    assert_eq!(
        block(&mut audio, FRAMES, &raws, None),
        Err(ErrorKind::InvalidInput)
    );
    // Values outside events.h's ranges: volume must be above 0, tuning within 120 semitones.
    let volume = [at(
        0,
        event(EventBody::NoteExpression(NoteExpression::new(
            NoteAddress::default(),
            Expression::Volume(Amplitude::new(0.0).unwrap()),
        ))),
    )];
    assert_eq!(
        block(&mut audio, FRAMES, &volume, None),
        Err(ErrorKind::InvalidInput),
        "volume 0"
    );
    let tuning = [at(
        0,
        event(EventBody::NoteExpression(NoteExpression::new(
            NoteAddress::default(),
            Expression::Tuning(Semitones::new(121.0)),
        ))),
    )];
    assert_eq!(
        block(&mut audio, FRAMES, &tuning, None),
        Err(ErrorKind::InvalidInput),
        "tuning 121"
    );
    // A view made for another block length.
    let mut data = [0f32; 2 * FRAMES];
    let mut buffers = [AudioBufferMut::from(
        PlanesMut::new(&mut data, ChannelCount::STEREO).unwrap(),
    )];
    let none: [Timed<Event<'_>>; 0] = [];
    let events = Events::new(&none, Samples::new(FRAMES - 1)).unwrap();
    let error = audio
        .start_processing()
        .unwrap()
        .process(
            Process::<f32>::new(Samples::new(FRAMES))
                .in_events(events)
                .audio_outputs(&mut buffers),
        )
        .unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::InvalidInput,
        "events for 63 frames in a 64-frame block"
    );
    drop(audio);
    assert!(
        rig.lib.of_kind(kind::PROCESS).is_empty(),
        "the plugin was never called"
    );
    // The limits themselves are accepted: the full count, a volume above zero, tuning at 120.
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    let full: Vec<_> = (0..capacity.count).map(|i| at(i, note(i))).collect();
    block(&mut audio, FRAMES, &full, None).unwrap();
    let edge = [
        at(
            0,
            event(EventBody::NoteExpression(NoteExpression::new(
                NoteAddress::default(),
                Expression::Volume(Amplitude::new(4.0).unwrap()),
            ))),
        ),
        at(
            0,
            event(EventBody::NoteExpression(NoteExpression::new(
                NoteAddress::default(),
                Expression::Tuning(Semitones::new(120.0)),
            ))),
        ),
        at(
            0,
            event(EventBody::NoteExpression(NoteExpression::new(
                NoteAddress::default(),
                Expression::Pressure(Normalized::new(1.0).unwrap()),
            ))),
        ),
    ];
    block(&mut audio, FRAMES, &edge, None).unwrap();
}

pub(crate) fn pushed(rig: &mut Rig, frames: usize, out: &mut OutEvents) {
    let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
    block(&mut audio, frames, &[], Some(out)).unwrap();
}

#[test]
fn the_plugins_events_come_back_decoded_in_order() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    pushed(&mut rig, FRAMES, &mut out);
    let results: Vec<i64> = rig
        .lib
        .of_kind(kind::PUSH_RESULT)
        .iter()
        .map(|r| r.i[0])
        .collect();
    assert_eq!(results, [1; 5], "the plugin was told every event was taken");
    let events: Vec<_> = out.iter().collect();
    assert_eq!(events.len(), 5);
    let offsets: Vec<usize> = events.iter().map(|e| e.offset.get()).collect();
    assert_eq!(offsets, [1, 2, 3, 4, 5]);
    let EventBody::ParamValue(value) = events[0].value.body else {
        panic!("a param value first")
    };
    assert_eq!((value.param_id, value.value), (ParamId::new(7), 0.5));
    assert!(value.cookie.is_some());
    assert_eq!(
        events[1].value.body,
        EventBody::Midi(Midi::new(PortIndex::new(0).unwrap(), [0x90, 60, 100]))
    );
    let EventBody::MidiSysex(sysex) = events[2].value.body else {
        panic!("a SysEx third")
    };
    assert_eq!(
        (sysex.port_index, sysex.buffer),
        (PortIndex::new(1).unwrap(), &[0xF0, 0x7D, 0x01, 0xF7][..])
    );
    assert_eq!(
        events[3].value.body,
        EventBody::Midi2(Midi2::new(
            PortIndex::new(2).unwrap(),
            [0x4090_3C00, 0xC000_0000, 0, 0]
        ))
    );
    let EventBody::Raw(raw) = events[4].value.body else {
        panic!("a raw event last")
    };
    assert_eq!(
        (raw.space_id(), raw.type_id(), raw.payload()),
        (7, 99, &[1u8, 2, 3, 4][..])
    );
    assert_eq!(rig.processor.counts().events_lost, Losses::ZERO);
}

#[test]
fn what_the_list_cannot_take_is_refused_to_the_plugin_and_counted() {
    // Events at or past the block's last frame: the plugin pushes offsets 1..=5.
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    pushed(&mut rig, 4, &mut out);
    let results: Vec<i64> = rig
        .lib
        .of_kind(kind::PUSH_RESULT)
        .iter()
        .map(|r| r.i[0])
        .collect();
    assert_eq!(
        results,
        [1, 1, 1, 0, 0],
        "offsets 4 and 5 are not in a 4-frame block"
    );
    assert_eq!(out.len(), 3);
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(2));

    // A full list.
    let mut rig = crate::process::rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(2, 256));
    pushed(&mut rig, FRAMES, &mut out);
    assert_eq!(out.len(), 2);
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(3));

    // A payload arena too small for the raw event (four bytes) after the SysEx took its four.
    let mut rig = crate::process::rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 4));
    pushed(&mut rig, FRAMES, &mut out);
    assert_eq!(out.len(), 4, "everything but the raw event");
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(1));
}

#[test]
fn an_event_out_of_order_or_out_of_range_is_refused_and_the_rest_is_kept() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_BAD);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    pushed(&mut rig, FRAMES, &mut out);
    // The plugin pushes: velocity 2.0 at 0 (out of range), a note at 5, a note at 3 (before the last), then a
    // MIDI, a SysEx and a MIDI 2 event on port 40000 (past the last note port index).
    let results: Vec<i64> = rig
        .lib
        .of_kind(kind::PUSH_RESULT)
        .iter()
        .map(|r| r.i[0])
        .collect();
    assert_eq!(results, [0, 1, 0, 0, 0, 0]);
    assert_eq!(out.len(), 1);
    assert_eq!(out.iter().next().unwrap().offset.get(), 5);
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(5));
    // The list is the app's to empty; the counter is cumulative and not reset by a read.
    out.clear();
    assert!(out.is_empty());
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(5));
}

/// The plugin is told no, and what the app did not ask for is no loss.
#[test]
fn a_block_without_an_output_list_takes_no_event_and_loses_none() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_OUT);
    {
        let mut audio = start_here(&mut rig.plugin, &mut rig.processor, &rig.lib);
        block(&mut audio, FRAMES, &[], None).unwrap();
    }
    let results: Vec<i64> = rig
        .lib
        .of_kind(kind::PUSH_RESULT)
        .iter()
        .map(|r| r.i[0])
        .collect();
    assert_eq!(results, [0; 5]);
    assert_eq!(rig.processor.counts().events_lost, Losses::ZERO);
}

#[test]
fn events_that_break_events_h_are_refused_and_counted_and_the_valid_ones_after_them_arrive() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_MALFORMED);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    pushed(&mut rig, FRAMES, &mut out);
    // The plugin's events, in order: a header whose size is below 16, a core note with only a header, one a
    // byte short, a SysEx with a null buffer and a size (all four refused); a valid note, an event of an
    // unknown space, a core event of an unknown type, a valid note with flag bits events.h does not define,
    // and a SysEx of size 0 (all taken).
    let results: Vec<i64> = rig
        .lib
        .of_kind(kind::PUSH_RESULT)
        .iter()
        .map(|r| r.i[0])
        .collect();
    assert_eq!(results, [0, 0, 0, 0, 1, 1, 1, 1, 1]);
    assert_eq!(rig.processor.counts().events_lost, Losses::refused(4));
    let events: Vec<_> = out.iter().collect();
    assert_eq!(events.len(), 5);
    assert!(matches!(events[0].value.body, EventBody::NoteOn(_)));
    let EventBody::Raw(unknown) = events[1].value.body else {
        panic!("an unknown space is a raw event")
    };
    assert_eq!(
        (unknown.space_id(), unknown.type_id(), unknown.payload()),
        (0x7777, 5, &[1u8, 2, 3, 4][..])
    );
    let EventBody::Raw(unknown) = events[2].value.body else {
        panic!("an unknown core type is a raw event")
    };
    assert_eq!(
        (unknown.space_id(), unknown.type_id(), unknown.payload()),
        (0, 999, &[][..])
    );
    // Bits events.h does not define are kept as the plugin sent them, not refused.
    assert_eq!(events[3].value.flags.bits(), 0x8000_0003);
    let EventBody::MidiSysex(sysex) = events[4].value.body else {
        panic!("an empty SysEx")
    };
    assert!(sysex.buffer.is_empty());
}

#[test]
fn a_cookie_returns_only_to_the_instance_that_issued_it() {
    let mut first = rig(INSTRUMENT);
    first.lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    pushed(&mut first, FRAMES, &mut out);
    let EventBody::ParamValue(issued) = out.iter().next().unwrap().value.body else {
        panic!("a param value first")
    };
    let cookie: Cookie = issued.cookie.unwrap();
    first.lib.set_mode(0);
    let _ = first.lib.records();

    let echo = |cookie: Option<Cookie>| {
        event(EventBody::ParamValue(
            ParamValue::new(ParamId::new(7), 0.25)
                .with_cookie(cookie)
                .with_address(NoteAddress::default()),
        ))
    };
    {
        let mut audio = start_here(&mut first.plugin, &mut first.processor, &first.lib);
        block(
            &mut audio,
            FRAMES,
            &[at(0, echo(Some(cookie))), at(1, echo(None))],
            None,
        )
        .unwrap();
    }
    let seen = events_seen(&first);
    assert_eq!(seen[0].i[0], PARAM_VALUE);
    assert_eq!(
        seen[0].i[slot::EXTRA],
        PLUGIN_COOKIE as i64,
        "the plugin's own pointer, as issued"
    );
    assert_eq!(seen[1].i[slot::EXTRA], 0, "no cookie is null");

    // Another instance of the same library, with the cookie of the first.
    let entry = first.lib.entry();
    let (mut second_plugin, mut second_processor) =
        crate::fixture::activate(crate::fixture::make(&entry, INSTRUMENT));
    let _ = first.lib.records();
    {
        let mut audio = start_here(&mut second_plugin, &mut second_processor, &first.lib);
        block(&mut audio, FRAMES, &[at(0, echo(Some(cookie)))], None).unwrap();
    }
    let seen = events_seen(&first);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        seen[0].i[slot::EXTRA],
        0,
        "a cookie of another instance arrives as null"
    );
    drop(second_plugin);
}

#[test]
fn process_empties_the_out_list_when_it_starts() {
    let mut rig = rig(INSTRUMENT);
    rig.lib.set_mode(mode::PUSH_OUT);
    let mut out = OutEvents::with_capacity(EventCapacity::new(16, 256));
    pushed(&mut rig, FRAMES, &mut out);
    pushed(&mut rig, FRAMES, &mut out);
    assert_eq!(
        out.len(),
        5,
        "the second block's five, not ten: nothing needed a clear"
    );
    assert_eq!(rig.processor.counts().events_lost, Losses::ZERO);
}

#[test]
fn an_expression_says_whether_the_header_allows_its_value() {
    let volume = |raw| Expression::Volume(Amplitude::new(raw).unwrap()).is_in_range();
    assert_eq!(
        [0.0, 0.001, 4.0, 4.001].map(volume),
        [false, true, true, false]
    );
    let tuning = |raw| Expression::Tuning(Semitones::new(raw)).is_in_range();
    assert_eq!(
        [-120.1, -120.0, 120.0, 120.1, f64::NAN].map(tuning),
        [false, true, true, false, false]
    );
}
