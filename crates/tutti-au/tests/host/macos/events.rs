use tutti_au::tutti_buffers::{ChannelCount, Planes, PlanesMut};
use tutti_au::tutti_events::{Events, Timed};
use tutti_au::tutti_music::TimeSignature;
use tutti_au::tutti_ump::midi1::MidiChannel;
use tutti_au::tutti_ump::midi1::channel_voice::NoteNumber;
use tutti_au::tutti_ump::midi2::{ChannelVoice, Velocity};
use tutti_au::tutti_ump::{Message, Ump};
use tutti_au::tutti_units::{Beat, Bpm, Frame, LoopRange, Losses, Samples};
use tutti_au::{
    AudioBufferMut, Error, ErrorKind, Event, MidiEvent, MusicalContext, OutEvents, Parameter,
    ParameterAddress, ParameterEvent, Process, Processor, TransportFlags, TransportState,
};
use tutti_au_test_plugin::{
    CUTOFF, MIDI_PROCESSOR, MUSIC_EFFECT, Seen, V2_EFFECT, Variant, set_asks_transport, take_seen,
};

use super::allocations::count;
use super::support::{FRAMES, activate, load, test_unit};

trials!(
    a_unit_gets_each_event_at_its_frame,
    a_version_2_unit_gets_the_same_events_in_its_own_terms,
    a_value_a_block_brings_a_version_2_unit_is_read_after_it,
    the_midi_a_unit_sends_comes_out_in_order_and_at_its_frame,
    midi_with_no_room_for_it_is_counted,
    a_unit_reads_the_hosts_transport,
    a_transport_change_waits_until_the_unit_asks,
    a_block_that_fails_leaves_no_events_of_the_one_before,
    a_unit_whose_audio_nobody_takes_still_gets_its_events,
    a_midi_processor_without_audio_is_rendered,
    events_that_do_not_fit_are_refused,
    a_block_with_events_allocates_nothing,
    a_midi_message_the_unit_does_not_take_is_counted_and_the_block_runs,
);

const START: usize = 4800;

fn at<T>(offset: usize, value: impl Into<T>) -> Timed<T> {
    Timed::new(Samples::new(offset), value.into())
}

fn note_on(key: u8) -> Ump {
    let note = NoteNumber::new(key).expect("a note number");
    let voice = ChannelVoice::note_on(note, Velocity::new(0x8000));
    Ump::from(Message::midi2(MidiChannel::MIN, voice))
}

fn parameter(address: u64, value: f32, ramp: usize) -> ParameterEvent {
    ParameterEvent {
        address: ParameterAddress::new(address),
        value,
        ramp: Samples::new(ramp),
    }
}

/// Renders one block of a unit with one stereo input and output, after `with` has added to it.
fn render(
    processor: &mut Processor,
    events: &[Timed<Event>],
    out: Option<&mut OutEvents>,
    with: impl for<'a, 'b, 'c> FnOnce(Process<'a, 'b, 'c>) -> Process<'a, 'b, 'c>,
) -> Result<(), Error> {
    let frames = Samples::new(FRAMES);
    let mut audio = [0.0; 2 * FRAMES];
    let mut outputs = [AudioBufferMut::from(
        PlanesMut::new(&mut audio, ChannelCount::STEREO).unwrap(),
    )];
    let inputs = [Planes::new(&[], ChannelCount::EMPTY).unwrap()];
    let mut process = Process::new(frames, Frame::new(START as u64))
        .audio_inputs(&inputs)
        .audio_outputs(&mut outputs)
        .in_events(Events::new(events, frames).unwrap());
    if let Some(out) = out {
        process = process.out_events(out);
    }
    processor.process(with(process))
}

fn a_unit_gets_each_event_at_its_frame() {
    let (_plugin, mut processor) = activate(test_unit(MUSIC_EFFECT));
    let midi = MidiEvent {
        cable: 3,
        packet: note_on(60),
    };
    render(
        &mut processor,
        &[
            at(0, parameter(CUTOFF, 300.0, 0)),
            at(10, midi),
            at(63, parameter(CUTOFF, 900.0, 200)),
        ],
        None,
        |process| process,
    )
    .unwrap();
    assert_eq!(
        take_seen(),
        [
            Seen::Parameter {
                address: CUTOFF,
                offset: 0,
                ramp: 0,
                value: 300.0
            },
            Seen::Midi {
                offset: 10,
                cable: 3,
                words: [0x4090_3C00, 0x8000_0000, 0, 0]
            },
            Seen::Parameter {
                address: CUTOFF,
                offset: 63,
                ramp: 200,
                value: 900.0
            },
        ]
    );
}

fn a_version_2_unit_gets_the_same_events_in_its_own_terms() {
    let plugin = test_unit(V2_EFFECT);
    let address = plugin.parameters()[0].address().get();
    let (_plugin, mut processor) = activate(plugin);
    take_seen();
    let midi = MidiEvent {
        cable: 0,
        packet: note_on(60),
    };
    render(
        &mut processor,
        &[
            at(5, parameter(address, 0.75, 0)),
            at(10, midi),
            at(20, parameter(address, 0.5, 30)),
        ],
        None,
        |process| process,
    )
    .unwrap();
    let seen = take_seen();
    // The 16-bit velocity 0x8000 is 64 in 7 bits. The system may hand a unit its MIDI and parameters in turn.
    let expected = [
        Seen::Parameter {
            address: 11,
            offset: 5,
            ramp: 0,
            value: 0.75,
        },
        Seen::Midi {
            offset: 10,
            cable: 0,
            words: [0x90, 60, 64, 0],
        },
        Seen::Parameter {
            address: 11,
            offset: 20,
            ramp: 30,
            value: 0.5,
        },
    ];
    assert_eq!(seen.len(), expected.len(), "{seen:?}");
    for event in expected {
        assert!(seen.contains(&event), "{event:?} in {seen:?}");
    }
}

/// The system's own copy of a version 2 unit's values does not hear of a change made in a render.
fn a_value_a_block_brings_a_version_2_unit_is_read_after_it() {
    let (plugin, mut processor) = activate(test_unit(V2_EFFECT));
    // One is in the unit's global scope and one in its input scope.
    let parameters = plugin.parameters();
    let before: Vec<_> = parameters.iter().map(Parameter::value).collect();
    assert_eq!(before, [0.25, 0.5]);
    let changes = [(0, 0.75), (1, 0.125)]
        .map(|(index, value)| parameter(parameters[index].address().get(), value, 0));
    render(&mut processor, &changes.map(|c| at(0, c)), None, |p| p).unwrap();
    let after: Vec<_> = parameters.iter().map(Parameter::value).collect();
    assert_eq!(after, [0.75, 0.125]);
}

fn the_midi_a_unit_sends_comes_out_in_order_and_at_its_frame() {
    let (_plugin, mut processor) = activate(test_unit(MUSIC_EFFECT));
    let mut out = OutEvents::with_capacity(8);
    let packet = note_on(60);
    let midi = MidiEvent { cable: 3, packet };
    render(&mut processor, &[at(10, midi)], Some(&mut out), |p| p).unwrap();
    // The unit sends the note back at frame 10 and then, on the next cable, at frame 1 of the block.
    let expected = [at(1, MidiEvent { cable: 4, packet }), at(10, midi)];
    assert_eq!(
        out.events(),
        Events::new(&expected, Samples::new(FRAMES)).unwrap()
    );
    assert_eq!(out.losses(), Losses::ZERO);

    // A block without MIDI empties the list.
    render(&mut processor, &[], Some(&mut out), |p| p).unwrap();
    assert!(out.events().is_empty());
}

fn midi_with_no_room_for_it_is_counted() {
    let (_plugin, mut processor) = activate(test_unit(MUSIC_EFFECT));
    let mut out = OutEvents::with_capacity(1);
    let packet = note_on(60);
    let midi = MidiEvent { cable: 3, packet };
    render(&mut processor, &[at(10, midi)], Some(&mut out), |p| p).unwrap();
    assert_eq!(out.events().iter().next(), Some(at(10, &midi)));
    assert_eq!((out.events().len(), out.losses().total()), (1, 1));
}

fn a_unit_reads_the_hosts_transport() {
    let (_plugin, mut processor) = activate(test_unit(MUSIC_EFFECT));
    let context = MusicalContext {
        tempo: Bpm::new(140.0).unwrap(),
        time_signature: TimeSignature::from_numbers(7, 8).unwrap(),
        beat_position: Beat::new(9.25),
        samples_to_next_beat: Samples::new(100),
        measure_downbeat: Beat::new(7.0),
    };
    let state = TransportState {
        flags: TransportFlags::MOVING | TransportFlags::CYCLING,
        sample_position: -300,
        cycle: LoopRange::new(Beat::new(4.0), Beat::new(12.0)),
    };
    render(&mut processor, &[], None, |process| {
        process.musical_context(context).transport_state(state)
    })
    .unwrap();
    assert_eq!(
        take_seen(),
        [
            Seen::Context(140.0, 7.0, 8, 9.25, 100, 7.0),
            Seen::Transport(2 | 8, -300.0, 4.0, 12.0)
        ]
    );
    // Outside a render there is none.
    processor.reset().unwrap();
    assert_eq!(take_seen(), []);
    // It is told that there is none, rather than what it was the last time.
    render(&mut processor, &[], None, |process| process).unwrap();
    assert_eq!(take_seen(), []);
}

fn a_transport_change_waits_until_the_unit_asks() {
    let (_plugin, mut processor) = activate(test_unit(MUSIC_EFFECT));
    let mut block = |flags, asks| {
        set_asks_transport(asks);
        let state = TransportState {
            flags,
            sample_position: 0,
            cycle: None,
        };
        render(&mut processor, &[], None, |process| {
            process.transport_state(state)
        })
        .unwrap();
        take_seen()
    };
    let seen = |flags: TransportFlags| [Seen::Transport(flags.bits(), 0.0, 0.0, 0.0)];
    let (moving, changed) = (TransportFlags::MOVING, TransportFlags::CHANGED);
    assert_eq!(block(moving | changed, false), []);
    assert_eq!(block(moving, true), seen(moving | changed));
    assert_eq!(block(moving, true), seen(moving));
}

fn a_block_that_fails_leaves_no_events_of_the_one_before() {
    let (_plugin, mut processor) = activate(test_unit(MIDI_PROCESSOR));
    let mut out = OutEvents::with_capacity(8);
    let packet = note_on(60);
    let events = [at(10, MidiEvent { cable: 0, packet })];
    let frames = Samples::new(FRAMES);
    let events = Events::new(&events, frames).unwrap();
    let mut block = |frames, out: &mut OutEvents| {
        let process = Process::new(frames, Frame::new(START as u64));
        processor.process(process.in_events(events).out_events(out))
    };
    block(frames, &mut out).unwrap();
    assert_eq!(out.events().len(), 2);
    let error = block(Samples::new(1), &mut out).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(out.events().len(), 0);
}

fn a_unit_whose_audio_nobody_takes_still_gets_its_events() {
    let (_plugin, mut processor) = activate(test_unit(MUSIC_EFFECT));
    let none = || AudioBufferMut::from(PlanesMut::new(&mut [], ChannelCount::EMPTY).unwrap());
    let inputs = [Planes::new(&[], ChannelCount::EMPTY).unwrap()];
    let frames = Samples::new(FRAMES);
    let events = [at(10, parameter(CUTOFF, 300.0, 0))];
    processor
        .process(
            Process::new(frames, Frame::new(START as u64))
                .audio_inputs(&inputs)
                .audio_outputs(&mut [none()])
                .in_events(Events::new(&events, frames).unwrap()),
        )
        .unwrap();
    let seen = take_seen();
    let is_parameter = |seen: &Seen| matches!(seen, Seen::Parameter { offset: 10, .. });
    assert_eq!(
        seen.iter().filter(|seen| is_parameter(seen)).count(),
        1,
        "{seen:?}"
    );
}

fn a_midi_processor_without_audio_is_rendered() {
    let (_plugin, mut processor) = activate(test_unit(MIDI_PROCESSOR));
    let mut out = OutEvents::with_capacity(8);
    let frames = Samples::new(FRAMES);
    let packet = note_on(60);
    let midi = MidiEvent { cable: 0, packet };
    processor
        .process(
            Process::new(frames, Frame::new(START as u64))
                .in_events(Events::new(&[at(10, midi)], frames).unwrap())
                .out_events(&mut out),
        )
        .unwrap();
    assert_eq!(out.events().len(), 2);
    let block = Seen::Block {
        sample_time: START as f64,
        frames: FRAMES as u32,
    };
    assert_eq!(take_seen().iter().filter(|seen| **seen == block).count(), 1);
}

fn events_that_do_not_fit_are_refused() {
    let (_plugin, mut processor) = activate(load(Variant::Plain));
    let silence = Planes::new(&[], ChannelCount::EMPTY).unwrap();
    let mut render = |events: Events<'_, Event>| {
        processor
            .process(
                Process::new(Samples::new(FRAMES), Frame::new(0))
                    .audio_inputs(&[silence, silence])
                    .audio_outputs(&mut [0, 1].map(|_| {
                        AudioBufferMut::from(PlanesMut::new(&mut [], ChannelCount::EMPTY).unwrap())
                    }))
                    .in_events(events),
            )
            .map_err(|error| error.kind())
    };
    let midi = [at(
        0,
        MidiEvent {
            cable: 0,
            packet: note_on(60),
        },
    )];
    // An effect takes no MIDI.
    let events = Events::new(&midi, Samples::new(FRAMES)).unwrap();
    assert_eq!(render(events), Err(ErrorKind::InvalidInput));
    let events = Events::new(&[], Samples::new(FRAMES - 1)).unwrap();
    assert_eq!(render(events), Err(ErrorKind::InvalidInput));
    assert_eq!(
        render(Events::new(&[], Samples::new(FRAMES)).unwrap()),
        Ok(())
    );
}

fn a_block_with_events_allocates_nothing() {
    let (_plugin, mut processor) = activate(test_unit(MUSIC_EFFECT));
    let mut out = OutEvents::with_capacity(8);
    let midi = MidiEvent {
        cable: 0,
        packet: note_on(60),
    };
    let events = [at(0, parameter(CUTOFF, 300.0, 16)), at(10, midi)];
    // The first block may set up what the system keeps for later ones.
    render(&mut processor, &events, Some(&mut out), |p| p).unwrap();
    let allocations = count(|| {
        for _ in 0..50 {
            render(&mut processor, &events, Some(&mut out), |p| p).unwrap();
        }
    });
    assert_eq!(allocations, 0);
    assert_eq!(out.events().len(), 2);
}

fn a_midi_message_the_unit_does_not_take_is_counted_and_the_block_runs() {
    let (_plugin, mut processor) = activate(test_unit(MIDI_PROCESSOR));
    let packet = note_on(60);
    // The unit has four cables.
    let events = [4, 0, 9].map(|cable| at(0, MidiEvent { cable, packet }));
    let mut out = OutEvents::with_capacity(8);
    let frames = Samples::new(FRAMES);
    processor
        .process(
            Process::new(frames, Frame::new(START as u64))
                .in_events(Events::new(&events, frames).unwrap())
                .out_events(&mut out),
        )
        .unwrap();
    assert_eq!(processor.midi_lost(), Losses::refused(2));
    // The one message it took, and its own.
    assert_eq!(out.events().len(), 2);
}
