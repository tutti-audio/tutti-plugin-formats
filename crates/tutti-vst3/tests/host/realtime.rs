//! The audio-thread handle's paths, run inside a `RealtimeScope` and counted: none allocates or frees.
//!
//! The plugin's own library has an allocator of its own, so the count sees the host binding's allocations and
//! the test's; the plugin is told to stay quiet (`ext::QUIET`) as well.

use tutti_midi1::channel_voice::NoteNumber;
use tutti_rt_scope::RealtimeScope;
use tutti_vst3::{
    BusChannel, ChangeCapacity, Event, EventBody, EventCapacity, NoteOff, NoteOn, OutChanges,
    OutEvents,
};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS};

use crate::alloc_count::count;
use crate::blocks::{self, GAIN, Io, Opts, Synth, at, point, queue};
use crate::fixture::{FRAMES, rig_with_exts};
use tutti_vst3_test_plugin::ext;

#[test]
fn the_count_sees_an_allocation() {
    let (_, counted) = count(|| std::hint::black_box(Vec::<u8>::with_capacity(8)));
    assert_eq!(counted.allocs, 1);
}

#[test]
fn a_gain_block_with_changes_in_and_out_and_a_transport_allocates_nothing() {
    let mut rig = rig_with_exts::<f32>(GAIN_CLASS, ext::QUIET);
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(8, 0.25), point(40, 0.75)];
    let queues = [queue(GAIN, &changes)];
    let flushed = [point(0, 0.5)];
    let flush_queues = [queue(GAIN, &flushed)];
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let mut transport = tutti_vst3::Transport::new();
    transport.playing = true;
    transport.tempo = Some(tutti_units::Bpm::new(120.0).unwrap());
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    // The first block warms what a block may build lazily, outside the count.
    audio.start_processing().unwrap();
    blocks::gain(&mut audio, &mut io, Opts::default()).unwrap();
    let ((), counted) = count(|| {
        let _scope = RealtimeScope::enter();
        for _ in 0..4 {
            out.clear();
            blocks::gain(
                &mut audio,
                &mut io,
                Opts {
                    changes: &queues,
                    out_changes: Some(&mut out),
                    transport: Some(&transport),
                    ..Opts::default()
                },
            )
            .unwrap();
            audio
                .start_processing()
                .unwrap()
                .flush(&flush_queues, &mut out)
                .unwrap();
        }
    });
    assert_eq!((counted.allocs, counted.frees), (0, 0));
    assert_eq!(out.len(), 1, "the meter came back");
    let ((), counted) = count(|| {
        let _scope = RealtimeScope::enter();
        audio.stop_processing().unwrap();
        audio.start_processing().unwrap();
    });
    assert_eq!((counted.allocs, counted.frees), (0, 0), "start and stop");
}

#[test]
fn an_instrument_block_with_events_in_and_out_allocates_nothing() {
    let mut rig = rig_with_exts::<f32>(INSTRUMENT_CLASS, ext::QUIET);
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 256));
    let note = |p: u8| NoteNumber::new(p).unwrap();
    let events = [
        at(
            1,
            Event::new(EventBody::NoteOn(NoteOn::new(
                BusChannel::new(0),
                note(60),
                tutti_units::Velocity::new(0.5).unwrap(),
            ))),
        ),
        at(
            9,
            Event::new(EventBody::NoteOff(NoteOff::new(
                BusChannel::new(0),
                note(60),
                tutti_units::Velocity::new(0.0).unwrap(),
            ))),
        ),
    ];
    let mut data: Vec<f32> = Vec::new();
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &events,
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut data,
    }
    .run(&mut audio)
    .unwrap();
    let (silence, counted) = count(|| {
        let _scope = RealtimeScope::enter();
        out_events.clear();
        Synth {
            frames: FRAMES,
            events: &events,
            events_frames: None,
            out_events: Some(&mut out_events),
            out_changes: None,
            out: &mut data,
        }
        .run(&mut audio)
        .unwrap()
    });
    assert_eq!((counted.allocs, counted.frees), (0, 0));
    assert_eq!(silence.bits(), 0);
    assert_eq!(out_events.len(), 2);
}
