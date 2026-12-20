//! A plugin that releases a process-time object it does not own, or keeps one past its block: the host's
//! objects stay valid and answer as an empty, refusing object once the block is over.

use tutti_midi1::channel_voice::NoteNumber;
use tutti_vst3::events::{BusChannel, Event, EventBody, EventCapacity, NoteOn};
use tutti_vst3::param_changes::ChangeCapacity;
use tutti_vst3::process::{OutChanges, OutEvents};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kResultFalse};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, ext, fault, kind, retained};

use crate::blocks::{self, GAIN, Io, METER, Opts, Synth, at, point, queue};
use crate::fixture::{FRAMES, rig_with_exts};

#[test]
fn a_plugin_that_releases_the_blocks_objects_every_block_does_not_free_them() {
    let rig = rig_with_exts::<f32>(GAIN_CLASS, 0);
    rig.lib.set_fault(fault::OVER_RELEASE_IN_PROCESS);
    let mut rig = rig;
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut audio = rig.processor.enter().unwrap();
    audio.start_processing().unwrap();
    for _ in 0..50 {
        let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
        blocks::gain(
            &mut audio,
            &mut io,
            Opts {
                changes: &queues,
                out_changes: Some(&mut out),
                ..Opts::default()
            },
        )
        .unwrap();
        assert_eq!(io.out(0, 1), blocks::main_in(0, 1) * 0.5);
        let mut it = out.iter();
        assert_eq!(it.next().map(|(id, _)| id.get()), Some(METER));
    }
    assert!(!rig.lib.of_kind(kind::PROCESS).is_empty());
}

#[test]
fn the_objects_a_plugin_kept_answer_as_empty_and_refusing_after_their_block() {
    let mut rig = rig_with_exts::<f32>(GAIN_CLASS, ext::RETAIN);
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    {
        let mut audio = rig.processor.enter().unwrap();
        audio.start_processing().unwrap();
        blocks::gain(
            &mut audio,
            &mut io,
            Opts {
                changes: &queues,
                out_changes: Some(&mut out),
                ..Opts::default()
            },
        )
        .unwrap();
    }
    assert_eq!(
        rig.lib.of_kind(kind::RETAINED).len(),
        5,
        "input and output changes, input and output events, and the first queue"
    );
    for call in [
        retained::IN_CHANGES_COUNT,
        retained::OUT_CHANGES_COUNT,
        retained::QUEUE_COUNT,
    ] {
        let (answer, record) = rig.lib.retained_call(call, 0);
        assert_eq!(answer, 0, "call {call} counts nothing");
        assert_eq!(record.kind, kind::RETAINED_CALL);
    }
    for call in [
        retained::IN_CHANGES_GET,
        retained::OUT_CHANGES_GET,
        retained::IN_CHANGES_ADD,
        retained::OUT_CHANGES_ADD,
    ] {
        let (answer, record) = rig.lib.retained_call(call, i64::from(GAIN));
        assert_eq!(answer, 0, "call {call} gives no queue");
        assert_eq!(record.c, 0, "call {call} gives a null pointer");
    }
    for call in [retained::QUEUE_GET_POINT, retained::QUEUE_ADD_POINT] {
        let (answer, _) = rig.lib.retained_call(call, 0);
        assert!(
            answer == kResultFalse || answer == kInvalidArgument,
            "call {call} is refused: {answer}"
        );
    }
    let (id, _) = rig.lib.retained_call(retained::QUEUE_ID, 0);
    assert_eq!(id as u32, u32::MAX, "the stale queue names no parameter");
    // The objects of the kept block are not the next block's.
    rig.lib.over_release(0);
    let (answer, _) = rig.lib.retained_call(retained::IN_CHANGES_COUNT, 0);
    assert_eq!(answer, retained::NO_RETAINED);
}

#[test]
fn stale_event_lists_hold_nothing_and_refuse_every_add() {
    let mut rig = rig_with_exts::<f32>(INSTRUMENT_CLASS, ext::RETAIN);
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 256));
    let events = [at(
        0,
        Event::new(EventBody::NoteOn(NoteOn::new(
            BusChannel::new(0),
            NoteNumber::new(60).unwrap(),
            0.5,
        ))),
    )];
    let mut data: Vec<f32> = Vec::new();
    {
        let mut audio = rig.processor.enter().unwrap();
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
    }
    for call in [retained::IN_EVENTS_COUNT, retained::OUT_EVENTS_COUNT] {
        let (answer, _) = rig.lib.retained_call(call, 0);
        assert_eq!(answer, 0, "call {call}");
    }
    for call in [
        retained::IN_EVENTS_GET,
        retained::OUT_EVENTS_GET,
        retained::IN_EVENTS_ADD,
        retained::OUT_EVENTS_ADD,
    ] {
        let (answer, _) = rig.lib.retained_call(call, 0);
        assert!(
            answer == kResultFalse || answer == kInvalidArgument,
            "call {call} is refused: {answer}"
        );
    }
    assert_eq!(
        rig.processor.refused_events().total(),
        0,
        "a stale add is not counted as this block's"
    );
    rig.lib.over_release(0);
}

#[test]
fn releasing_a_kept_object_more_often_than_it_was_kept_is_harmless_while_the_plugin_lives() {
    let mut rig = rig_with_exts::<f32>(GAIN_CLASS, ext::RETAIN);
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut audio = rig.processor.enter().unwrap();
    audio.start_processing().unwrap();
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            changes: &queues,
            out_changes: Some(&mut out),
            ..Opts::default()
        },
    )
    .unwrap();
    rig.lib.over_release(5);
    out.clear();
    blocks::gain(
        &mut audio,
        &mut io,
        Opts {
            changes: &queues,
            out_changes: Some(&mut out),
            ..Opts::default()
        },
    )
    .unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(io.out(0, 1), blocks::main_in(0, 1) * 0.5);
    rig.lib.over_release(0);
}
