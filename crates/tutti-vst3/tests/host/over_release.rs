//! A plugin that releases a process-time object it does not own, or keeps one past its block: the host's
//! objects stay valid and answer as an empty, refusing object once the block is over.

use tutti_midi1::channel_voice::NoteNumber;
use tutti_units::Losses;
use tutti_vst3::{
    BusChannel, ChangeCapacity, Event, EventBody, EventCapacity, NoteOn, OutChanges, OutEvents,
};
use tutti_vst3_sys::Steinberg::{kInvalidArgument, kResultFalse};
use tutti_vst3_test_plugin::{GAIN_CLASS, INSTRUMENT_CLASS, ext, fault, kind, retained};

use crate::blocks::{self, GAIN, Io, METER, Opts, Synth, at, point, queue};
use crate::fixture::{FRAMES, Rig, rig_with_exts};

#[test]
fn a_plugin_that_releases_the_blocks_objects_every_block_does_not_free_them() {
    let rig = rig_with_exts::<f32>(GAIN_CLASS, 0);
    rig.lib.set_fault(fault::OVER_RELEASE_IN_PROCESS);
    let mut rig = rig;
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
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
        let mut audio = rig
            .plugin
            .enter_on_main_thread(&mut rig.processor)
            .unwrap()
            .0;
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
    let (answer, _) = rig.lib.retained_call(retained::IN_CHANGES_COUNT, 0);
    assert_eq!(answer, 0, "the kept list is empty outside its block");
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
            tutti_units::Velocity::new(0.5).unwrap(),
        ))),
    )];
    let mut data: Vec<f32> = Vec::new();
    {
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
        rig.processor.counts().events_lost.total(),
        0,
        "a stale add is not counted as this block's"
    );
}

#[test]
fn releasing_a_kept_object_more_often_than_it_was_kept_is_harmless_while_the_plugin_lives() {
    let mut rig = rig_with_exts::<f32>(GAIN_CLASS, ext::RETAIN);
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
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
}

/// One block with every list, under `ext::RETAIN`: the plugin keeps the four lists and the first queue.
fn retaining_rig() -> Rig {
    let mut rig = rig_with_exts::<f32>(GAIN_CLASS, ext::RETAIN);
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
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
    drop(audio);
    rig
}

#[test]
fn objects_the_plugin_still_holds_when_the_activation_ends_are_parked_inert_and_counted() {
    let rig = retaining_rig();
    let Rig {
        processor,
        plugin,
        lib,
    } = rig;
    let created = plugin.counts().parked_objects;
    assert_eq!(plugin.counts().parked_objects, created);
    let plugin = plugin.deactivate().expect("deactivate").plugin;
    assert_eq!(
        plugin.counts().parked_objects,
        created,
        "the processor still holds the role"
    );
    drop(processor);
    // The plugin still holds the input and output lists of both kinds: the set stays allocated, parked.
    assert_eq!(plugin.counts().parked_objects, created + 1);
    // They are inert: a call outside a block touches nothing and answers a refusal.
    for call in [
        retained::IN_CHANGES_COUNT,
        retained::OUT_CHANGES_COUNT,
        retained::IN_EVENTS_COUNT,
    ] {
        let (answer, _) = lib.retained_call(call, 0);
        assert_eq!(answer, 0, "call {call}");
    }
    let (answer, _) = lib.retained_call(retained::IN_CHANGES_GET, 0);
    assert_eq!(answer, 0, "no queue is given out");
    let (id, _) = lib.retained_call(retained::QUEUE_ID, 0);
    assert_eq!(id as u32, u32::MAX);
    drop(plugin);
}

/// A set taken back had its arrays freed when it was parked: it carries the block's changes both
/// ways as a new one does.
#[test]
fn a_set_taken_back_carries_a_block_as_a_new_one_does() {
    let Rig {
        processor,
        plugin,
        lib: _lib,
    } = run_one_block(0, 0);
    let plugin = plugin.deactivate().unwrap().plugin;
    drop(processor);
    let parked = plugin.counts().parked_objects;
    // The first block's set is the plugin's own: it only called the objects.
    let (input, output) = crate::fixture::capacities();
    let (mut plugin, mut processor) = plugin.activate(input, output).unwrap();
    assert_eq!(plugin.counts().parked_objects, parked - 1, "taken back");
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let mut audio = plugin.enter_on_main_thread(&mut processor).unwrap().0;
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
    assert_eq!(io.out(0, 1), blocks::main_in(0, 1) * 0.5);
    assert_eq!(out.iter().next().map(|(id, _)| id.get()), Some(METER));
    drop(audio);
    assert_eq!(processor.counts().changes_lost, Losses::default());
}

/// The refusals are an activation's own, also when it takes back the set of the one before.
#[test]
fn a_set_taken_back_counts_nothing_of_the_activation_before() {
    let Rig {
        processor,
        plugin,
        lib,
    } = run_one_block(0, fault::OUT_PARAM_TOO_BIG);
    assert_eq!(processor.counts().changes_lost, Losses::refused(1));
    let mut events_rig = rig_with_exts::<f32>(INSTRUMENT_CLASS, 0);
    events_rig.lib.set_fault(fault::OUT_EVENT_BAD_BUS);
    let mut out_events = OutEvents::with_capacity(EventCapacity::new(8, 256));
    let mut data: Vec<f32> = Vec::new();
    let mut audio = events_rig
        .plugin
        .enter_on_main_thread(&mut events_rig.processor)
        .unwrap()
        .0;
    audio.start_processing().unwrap();
    Synth {
        frames: FRAMES,
        events: &[],
        events_frames: None,
        out_events: Some(&mut out_events),
        out_changes: None,
        out: &mut data,
    }
    .run(&mut audio)
    .unwrap();
    drop(audio);
    assert_eq!(
        events_rig.processor.counts().events_lost,
        Losses::refused(1)
    );
    lib.set_fault(0);
    for (processor, plugin) in [
        (processor, plugin),
        (events_rig.processor, events_rig.plugin),
    ] {
        let plugin = plugin.deactivate().unwrap().plugin;
        drop(processor);
        let parked = plugin.counts().parked_objects;
        let (input, output) = crate::fixture::capacities();
        let (plugin, processor) = plugin.activate(input, output).unwrap();
        assert_eq!(plugin.counts().parked_objects, parked - 1, "taken back");
        let counts = processor.counts();
        assert_eq!(counts.changes_lost, Losses::default());
        assert_eq!(counts.events_lost, Losses::default());
    }
}

/// One block with every list under `exts` and `faults`.
fn run_one_block(exts: u32, faults: u64) -> Rig {
    let mut rig = rig_with_exts::<f32>(GAIN_CLASS, exts);
    rig.lib.set_fault(faults);
    let mut io = Io::<f32>::new(FRAMES);
    let changes = [point(0, 0.25)];
    let queues = [queue(GAIN, &changes)];
    let mut out = OutChanges::with_capacity(ChangeCapacity::new(4, 8));
    let mut audio = rig
        .plugin
        .enter_on_main_thread(&mut rig.processor)
        .unwrap()
        .0;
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
    drop(audio);
    rig
}

/// Ends the activation (plugin first deactivated, then the processor dropped) and reads how many more objects
/// are parked than before it ended.
fn parked_by_the_activation(rig: Rig) -> u64 {
    let Rig {
        processor, plugin, ..
    } = rig;
    let before = plugin.counts().parked_objects;
    let plugin = plugin.deactivate().unwrap().plugin;
    drop(processor);
    plugin.counts().parked_objects - before
}

#[test]
fn a_plugin_that_only_calls_the_objects_parks_one_set() {
    let rig = run_one_block(0, 0);
    assert_eq!(parked_by_the_activation(rig), 1, "the set, parked inert");
}

#[test]
fn a_plugin_that_asks_for_an_interface_and_gives_it_back_parks_the_object() {
    // The count is back at its start, but a counted reference existed: the object is not freed.
    let rig = run_one_block(0, fault::QUERY_IN_PROCESS);
    assert_eq!(parked_by_the_activation(rig), 1, "the input event list");
}

#[test]
fn an_add_ref_and_a_stray_release_that_bring_the_count_back_to_one_still_park() {
    let rig = run_one_block(ext::RETAIN, 0);
    // One release of the five kept references: the count reads one again for each object.
    rig.lib.over_release(0);
    assert_eq!(parked_by_the_activation(rig), 1, "the set of four lists");
}

#[test]
fn a_set_the_plugin_still_holds_is_never_reused_and_stays_inert() {
    let Rig {
        processor,
        plugin,
        lib,
    } = retaining_rig();
    let created = plugin.counts().parked_objects;
    let plugin = plugin.deactivate().unwrap().plugin;
    drop(processor);
    assert_eq!(plugin.counts().parked_objects, created + 1);
    let mut plugin = plugin;
    for round in 0..20u64 {
        let (input, output) = crate::fixture::capacities();
        let (mut active, mut processor) = plugin.activate(input, output).unwrap();
        {
            let mut io = Io::<f32>::new(FRAMES);
            let changes = [point(0, 0.25)];
            let queues = [queue(GAIN, &changes)];
            let mut audio = active.enter_on_main_thread(&mut processor).unwrap().0;
            audio.start_processing().unwrap();
            blocks::gain(
                &mut audio,
                &mut io,
                Opts {
                    changes: &queues,
                    ..Opts::default()
                },
            )
            .unwrap();
        }
        let back = active.deactivate().unwrap().plugin;
        drop(processor);
        plugin = back;
        assert_eq!(
            plugin.counts().parked_objects,
            created + 2 + round,
            "a new set each time"
        );
    }
    // The kept pointers still answer a refusal between blocks.
    let (answer, _) = lib.retained_call(retained::IN_CHANGES_COUNT, 0);
    assert_eq!(answer, 0);
}

/// The count is evidence: a plugin that took a counted reference and gave it back leaves the set at the
/// owner's count, and the next activation of the same shape arms it again.
#[test]
fn a_set_the_plugin_gave_every_reference_back_is_reused_by_the_next_activation() {
    let Rig {
        processor, plugin, ..
    } = run_one_block(0, fault::QUERY_IN_PROCESS);
    let created = plugin.counts().parked_objects;
    let mut plugin = plugin.deactivate().unwrap().plugin;
    drop(processor);
    assert_eq!(plugin.counts().parked_objects, created + 1);
    for _ in 0..20 {
        let (input, output) = crate::fixture::capacities();
        let (active, processor) = plugin.activate(input, output).unwrap();
        let back = active.deactivate().unwrap().plugin;
        drop(processor);
        plugin = back;
        assert_eq!(
            plugin.counts().parked_objects,
            created + 1,
            "the same set, again"
        );
    }
}

#[test]
fn a_reference_taken_past_the_plugins_end_keeps_the_objects_valid() {
    for processor_first in [false, true] {
        let Rig {
            processor,
            plugin,
            lib,
        } = retaining_rig();
        assert_eq!(lib.hold_kept(), 5, "four lists and a queue");
        if processor_first {
            drop(processor);
            drop(plugin);
        } else {
            drop(plugin);
            drop(processor);
        }
        // The component is gone and released its own references, and so is the module; the held
        // one is why this memory is still there.
        for call in [retained::IN_CHANGES_COUNT, retained::OUT_EVENTS_COUNT] {
            let (answer, _) = lib.retained_call(call, 0);
            assert_eq!(answer, 0, "call {call}, processor first {processor_first}");
        }
        let (id, _) = lib.retained_call(retained::QUEUE_ID, 0);
        assert_eq!(id as u32, u32::MAX, "processor first {processor_first}");
    }
}
