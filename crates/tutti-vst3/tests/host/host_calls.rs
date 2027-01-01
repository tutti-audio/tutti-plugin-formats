//! What a plugin may call on the host: the component handler, the host context and the connection, from the
//! main thread and from another one.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use tutti_param::ParamId;
use tutti_units::{Losses, Normalized};
use tutti_vst3::{
    Changed, DEFAULT_COMMAND_CAPACITY, Direction, Host, HostEvent, HostExtensions, Inactive,
    MediaType, Notices, Plugin, ProgramListId, ProgressKind, RestartFlags, UnitId,
};
use tutti_vst3_sys::Steinberg::{
    kInvalidArgument, kNoInterface, kNotImplemented, kResultFalse, kResultOk,
};
use tutti_vst3_test_plugin::{GAIN_CLASS, fault, host_call, kind};

use crate::blocks::GAIN;
use crate::fixture::{Lib, call_of, host, make_with, marker};

fn with(extensions: HostExtensions) -> (Lib, Plugin<Inactive>) {
    let lib = Lib::new();
    let plugin = make_with(&lib, GAIN_CLASS, &host().with_extensions(extensions));
    let _ = lib.records();
    while lib.take_text().is_some() {}
    (lib, plugin)
}

fn plain() -> (Lib, Plugin<Inactive>) {
    with(HostExtensions::empty())
}

fn events(plugin: &mut Plugin<Inactive>) -> Vec<HostEvent> {
    plugin.host_events().collect()
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

#[test]
fn host_events_is_lazy_and_a_command_not_read_stays_queued_when_the_iterator_is_dropped() {
    let (lib, mut plugin) = plain();
    assert_eq!(
        lib.host_call(host_call::BEGIN_EDIT, i64::from(GAIN), 0.0).0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::END_EDIT, i64::from(GAIN), 0.0).0,
        kResultOk
    );
    let mut first = plugin.host_events();
    assert_eq!(first.next(), Some(HostEvent::BeginEdit(ParamId::new(GAIN))));
    drop(first);
    // The command the app did not read is still there, and is not counted as lost.
    assert!(matches!(
        events(&mut plugin).as_slice(),
        [HostEvent::EndEdit { .. }]
    ));
    assert_eq!(plugin.counts().host_events_lost, Losses::default());
    assert!(events(&mut plugin).is_empty());
}

#[test]
fn a_gesture_is_begin_edit_the_edits_and_end_edit_in_order() {
    let (lib, mut plugin) = plain();
    assert_eq!(
        lib.host_call(host_call::BEGIN_EDIT, i64::from(GAIN), 0.0).0,
        kResultOk
    );
    for value in [0.25, 0.5, 0.75] {
        assert_eq!(
            lib.host_call(host_call::PERFORM_EDIT, i64::from(GAIN), value)
                .0,
            kResultOk
        );
    }
    assert_eq!(
        lib.host_call(host_call::END_EDIT, i64::from(GAIN), 0.0).0,
        kResultOk
    );
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::BeginEdit(ParamId::new(GAIN)),
            HostEvent::EndEdit {
                id: ParamId::new(GAIN),
                last: Normalized::new(0.75),
            },
        ]
    );
    let edits = plugin.take_edits();
    assert_eq!(edits.len(), 1, "three values of one parameter are one edit");
    let edits: Vec<_> = edits.collect();
    assert_eq!(
        edits,
        [(ParamId::new(GAIN), Normalized::new(0.75).unwrap())]
    );
    assert_eq!(plugin.take_edits().len(), 0, "a take clears them");
    assert_eq!(plugin.counts().edits_lost, Losses::default());
}

#[test]
fn an_edit_is_kept_with_what_the_hosts_stamp_returned_as_it_was_made() {
    let lib = Lib::new();
    let count = Arc::new(AtomicU64::new(0));
    let host = Host::new(marker(), "tests").unwrap().with_edit_stamp({
        let count = Arc::clone(&count);
        move |_| count.fetch_add(1, Ordering::Relaxed) + 1
    });
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let perform = |value| {
        let (answer, _) = lib.host_call(host_call::PERFORM_EDIT, i64::from(GAIN), value);
        assert_eq!(answer, kResultOk);
    };
    perform(0.25);
    perform(0.5);
    // The app's own change, between the plugin's edit and the app's read of it.
    let between = count.fetch_add(1, Ordering::Relaxed) + 1;
    let edits: Vec<_> = plugin.take_edits().stamped().collect();
    assert_eq!(
        edits,
        [(ParamId::new(GAIN), Normalized::new(0.5).unwrap(), Some(2))],
        "the last value, with its own stamp"
    );
    assert!(Some(between) > edits[0].2);
}

#[test]
fn an_edit_has_no_stamp_without_a_stamp_function_or_when_it_panics() {
    let (lib, mut plugin) = plain();
    let perform = |lib: &Lib| {
        let (answer, _) = lib.host_call(host_call::PERFORM_EDIT, i64::from(GAIN), 0.5);
        assert_eq!(answer, kResultOk);
    };
    perform(&lib);
    let stamps: Vec<_> = plugin.take_edits().stamped().map(|edit| edit.2).collect();
    assert_eq!(stamps, [None]);

    let lib = Lib::new();
    let host = Host::new(marker(), "tests")
        .unwrap()
        .with_edit_stamp(|_| panic!("the test's stamp panics"));
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    perform(&lib);
    let stamps: Vec<_> = plugin.take_edits().stamped().map(|edit| edit.2).collect();
    assert_eq!(stamps, [None]);
    assert_eq!(plugin.counts().panics, 1);
}

#[test]
fn an_edit_outside_the_unit_range_is_refused_and_counted() {
    let (lib, mut plugin) = plain();
    for value in [1.5, -0.5, f64::NAN] {
        let (answer, _) = lib.host_call(host_call::PERFORM_EDIT, i64::from(GAIN), value);
        assert_eq!(answer, kInvalidArgument, "value {value}");
    }
    assert_eq!(plugin.take_edits().len(), 0);
    assert_eq!(plugin.counts().edits_lost.refused, 3);
}

#[test]
fn an_edit_of_an_unknown_parameter_has_a_slot_only_while_the_slack_lasts() {
    let lib = Lib::new();
    let host = Host::new(marker(), "tests").unwrap().with_edit_capacity(2);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    for id in [1000, 1001] {
        assert_eq!(
            lib.host_call(host_call::PERFORM_EDIT, id, 0.5).0,
            kResultOk,
            "id {id}"
        );
    }
    assert_eq!(
        lib.host_call(host_call::PERFORM_EDIT, 1002, 0.5).0,
        kInvalidArgument
    );
    assert_eq!(
        lib.host_call(host_call::PERFORM_EDIT, 1000, 0.75).0,
        kResultOk,
        "an id that has a slot keeps it"
    );
    assert_eq!(plugin.counts().edits_lost.refused, 1);
    let edits: Vec<_> = plugin
        .take_edits()
        .map(|(id, v)| (id.get(), v.get()))
        .collect();
    assert_eq!(edits, [(1000, 0.75), (1001, 0.5)]);
}

#[test]
fn the_command_queue_keeps_its_capacity_and_counts_what_it_drops() {
    let lib = Lib::new();
    let host = Host::new(marker(), "tests")
        .unwrap()
        .with_command_capacity(4);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    assert_eq!(host.command_capacity(), 4);
    for i in 0..10 {
        // A dropped command is still answered kResultOk: the plugin is not told to retry.
        assert_eq!(lib.host_call(host_call::BEGIN_EDIT, i, 0.0).0, kResultOk);
    }
    let kept: Vec<_> = events(&mut plugin);
    assert_eq!(kept.len(), 4);
    let ids: Vec<_> = kept
        .iter()
        .map(|e| match e {
            HostEvent::BeginEdit(id) => id.get(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(ids, [0, 1, 2, 3], "the oldest are kept");
    assert_eq!(plugin.counts().host_events_lost.lost, 6);
    // A take makes room again.
    lib.host_call(host_call::BEGIN_EDIT, 99, 0.0);
    assert_eq!(events(&mut plugin).len(), 1);
}

#[test]
fn a_full_queue_takes_the_ends_of_the_starts_it_took_and_loses_the_others() {
    let lib = Lib::new();
    let host = Host::new(marker(), "tests")
        .unwrap()
        .with_extensions(HostExtensions::COMPONENT_HANDLER_2)
        .with_command_capacity(2);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    let id = ParamId::new(1);
    lib.host_call(host_call::START_GROUP_EDIT, 0, 0.0);
    lib.host_call(host_call::BEGIN_EDIT, 1, 0.0);
    // No room for this start, so its end is lost with it, though there is room for it by then.
    lib.host_call(host_call::BEGIN_EDIT, 2, 0.0);
    // One start is ended from another thread.
    lib.host_call_elsewhere(host_call::END_EDIT, 1, 0.0);
    lib.host_call(host_call::FINISH_GROUP_EDIT, 0, 0.0);
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(1));
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::StartGroupEdit,
            HostEvent::BeginEdit(id),
            HostEvent::EndEdit { id, last: None },
            HostEvent::FinishGroupEdit,
        ]
    );
    lib.host_call(host_call::END_EDIT, 2, 0.0);
    assert!(events(&mut plugin).is_empty());
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(2));
}

#[test]
fn a_gesture_begun_on_another_thread_and_ended_on_main_keeps_its_order() {
    let (lib, mut plugin) = plain();
    let id = ParamId::new(GAIN);
    lib.host_call_elsewhere(host_call::BEGIN_EDIT, i64::from(GAIN), 0.0);
    lib.host_call(host_call::END_EDIT, i64::from(GAIN), 0.0);
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::BeginEdit(id),
            HostEvent::EndEdit { id, last: None }
        ]
    );
}

#[test]
fn a_command_capacity_of_zero_keeps_no_command_and_counts_every_one() {
    let lib = Lib::new();
    let host = Host::new(marker(), "tests")
        .unwrap()
        .with_command_capacity(0);
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    for i in 0..3 {
        assert_eq!(lib.host_call(host_call::BEGIN_EDIT, i, 0.0).0, kResultOk);
    }
    assert!(events(&mut plugin).is_empty());
    assert_eq!(plugin.counts().host_events_lost.lost, 3);
}

#[test]
fn restart_flags_accumulate_until_taken_and_keep_unknown_bits() {
    let (lib, plugin) = plain();
    assert!(plugin.take_notices().is_empty());
    for flags in [1 << 2, 1 << 9, 1 << 20] {
        assert_eq!(
            lib.host_call(host_call::HANDLER_RESTART, flags, 0.0).0,
            kResultOk
        );
    }
    let notices = plugin.take_notices();
    assert_eq!(
        notices.restart.bits(),
        RestartFlags::PARAM_VALUES_CHANGED.bits()
            | RestartFlags::ROUTING_INFO_CHANGED.bits()
            | (1 << 20)
    );
    assert!(!notices.needs_reactivation());
    assert!(
        plugin.take_notices().is_empty(),
        "a take clears the notices"
    );
    lib.host_call(host_call::HANDLER_RESTART, 1 << 3, 0.0);
    let notices = plugin.take_notices();
    assert_eq!(notices.restart, RestartFlags::LATENCY_CHANGED);
    assert!(notices.needs_reactivation());
}

#[test]
fn faces_the_host_did_not_offer_answer_not_implemented() {
    let (lib, mut plugin) = plain();
    for call in [
        host_call::SET_DIRTY,
        host_call::REQUEST_OPEN_EDITOR,
        host_call::START_GROUP_EDIT,
        host_call::FINISH_GROUP_EDIT,
        host_call::PROGRESS_START,
        host_call::PROGRESS_UPDATE,
        host_call::PROGRESS_FINISH,
        host_call::NOTIFY_UNIT_SELECTION,
        host_call::NOTIFY_PROGRAM_LIST_CHANGE,
        host_call::NOTIFY_UNIT_BY_BUS_CHANGE,
        host_call::GET_SYSTEM_TIME,
    ] {
        assert_eq!(
            lib.host_call(call, 1, 0.5).0,
            kNotImplemented,
            "call {call}"
        );
    }
    assert_eq!(
        lib.host_call(host_call::REQUEST_BUS_ACTIVATION, 1 << 32, 0.0)
            .0,
        kNotImplemented
    );
    assert!(events(&mut plugin).is_empty());
    assert!(plugin.take_notices().is_empty());
}

#[test]
fn component_handler_2_gives_the_dirty_flag_and_the_editor_and_group_events() {
    let (lib, mut plugin) = with(HostExtensions::COMPONENT_HANDLER_2);
    assert_eq!(lib.host_call(host_call::SET_DIRTY, 0, 0.0).0, kResultOk);
    assert!(
        plugin.take_notices().is_empty(),
        "setDirty(false) raises nothing"
    );
    assert_eq!(lib.host_call(host_call::SET_DIRTY, 1, 0.0).0, kResultOk);
    assert_eq!(plugin.take_notices().changed, Changed::STATE_DIRTY);
    assert_eq!(
        lib.host_call(host_call::REQUEST_OPEN_EDITOR, 0, 0.0).0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::START_GROUP_EDIT, 0, 0.0).0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::FINISH_GROUP_EDIT, 0, 0.0).0,
        kResultOk
    );
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::OpenEditor {
                name: "editor".to_owned()
            },
            HostEvent::StartGroupEdit,
            HostEvent::FinishGroupEdit,
        ]
    );
}

#[test]
fn bus_activation_requests_name_the_bus_or_are_refused() {
    let (lib, mut plugin) = with(HostExtensions::BUS_ACTIVATION);
    // media | direction << 8 | index << 16 | state << 32
    let request =
        |media: i64, dir: i64, index: i64, state: i64| media | dir << 8 | index << 16 | state << 32;
    assert_eq!(
        lib.host_call(host_call::REQUEST_BUS_ACTIVATION, request(0, 0, 1, 1), 0.0)
            .0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::REQUEST_BUS_ACTIVATION, request(1, 1, 0, 0), 0.0)
            .0,
        kResultOk
    );
    for bad in [request(2, 0, 0, 1), request(0, 2, 0, 1)] {
        assert_eq!(
            lib.host_call(host_call::REQUEST_BUS_ACTIVATION, bad, 0.0).0,
            kInvalidArgument
        );
    }
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::RequestBusActivation {
                media: MediaType::Audio,
                direction: Direction::Input,
                index: 1,
                state: true,
            },
            HostEvent::RequestBusActivation {
                media: MediaType::Event,
                direction: Direction::Output,
                index: 0,
                state: false,
            },
        ]
    );
}

#[test]
fn progress_starts_updates_and_finishes() {
    let (lib, mut plugin) = with(HostExtensions::PROGRESS);
    let (answer, record) = lib.host_call(host_call::PROGRESS_START, 1, 0.0);
    assert_eq!(answer, kResultOk);
    let id = record.c;
    let (second, second_record) = lib.host_call(host_call::PROGRESS_START, 0, 0.0);
    assert_eq!(second, kResultOk);
    assert_ne!(second_record.c, id, "each start has an id of its own");
    assert_eq!(
        lib.host_call(host_call::PROGRESS_UPDATE, id, 0.5).0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::PROGRESS_UPDATE, id, 2.0).0,
        kInvalidArgument,
        "a fraction past one"
    );
    assert_eq!(
        lib.host_call(host_call::PROGRESS_FINISH, id, 0.0).0,
        kResultOk
    );
    let id = id as u64;
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::ProgressStart {
                id,
                kind: ProgressKind::UiBackgroundTask,
                text: Some("progress".to_owned()),
            },
            HostEvent::ProgressStart {
                id: second_record.c as u64,
                kind: ProgressKind::AsyncStateRestoration,
                text: Some("progress".to_owned()),
            },
            HostEvent::ProgressUpdate {
                id,
                value: Normalized::new(0.5).unwrap(),
            },
            HostEvent::ProgressFinish { id },
        ]
    );
    assert_eq!(
        plugin.counts().edits_lost.refused,
        1,
        "the refused update is counted"
    );
}

#[test]
fn unit_handler_calls_raise_notices_and_events() {
    let (lib, mut plugin) = with(HostExtensions::UNIT_HANDLER);
    assert_eq!(
        lib.host_call(host_call::NOTIFY_UNIT_SELECTION, 3, 0.0).0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::NOTIFY_UNIT_SELECTION, 4, 0.0).0,
        kResultOk
    );
    let notices = plugin.take_notices();
    assert_eq!(notices.unit, UnitId::new(4), "the latest selection");
    assert_eq!(notices.changed, Changed::empty());
    let list = |list: i64, program: i64| list | program << 32;
    assert_eq!(
        lib.host_call(host_call::NOTIFY_PROGRAM_LIST_CHANGE, list(5, 2), 0.0)
            .0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::NOTIFY_PROGRAM_LIST_CHANGE, list(6, -1), 0.0)
            .0,
        kResultOk
    );
    assert_eq!(
        lib.host_call(host_call::NOTIFY_PROGRAM_LIST_CHANGE, list(7, -5), 0.0)
            .0,
        kInvalidArgument
    );
    assert_eq!(
        lib.host_call(host_call::NOTIFY_UNIT_BY_BUS_CHANGE, 0, 0.0)
            .0,
        kResultOk
    );
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::ProgramListChange {
                list: ProgramListId::new(5).unwrap(),
                program: Some(2),
            },
            HostEvent::ProgramListChange {
                list: ProgramListId::new(6).unwrap(),
                program: None,
            },
        ]
    );
    let notices: Notices = plugin.take_notices();
    assert_eq!(
        notices.changed,
        Changed::PROGRAM_LIST | Changed::UNIT_BY_BUS
    );
}

#[test]
fn the_system_time_answers_on_the_main_thread_and_does_not_go_back() {
    let (lib, _plugin) = with(HostExtensions::SYSTEM_TIME);
    let (answer, first) = lib.host_call(host_call::GET_SYSTEM_TIME, 0, 0.0);
    assert_eq!(answer, kResultOk);
    let (_, second) = lib.host_call(host_call::GET_SYSTEM_TIME, 0, 0.0);
    assert!(first.c >= 0);
    assert!(second.c >= first.c, "{} then {}", first.c, second.c);
    assert_eq!(
        lib.host_call_elsewhere(host_call::GET_SYSTEM_TIME, 0, 0.0)
            .0,
        kResultFalse
    );
}

#[test]
fn a_call_from_another_thread_is_refused_counted_and_not_acted_on() {
    let (lib, mut plugin) = with(
        HostExtensions::COMPONENT_HANDLER_2
            | HostExtensions::BUS_ACTIVATION
            | HostExtensions::PROGRESS
            | HostExtensions::UNIT_HANDLER,
    );
    let calls = [
        (host_call::REQUEST_BUS_ACTIVATION, 1 << 32),
        (host_call::PROGRESS_START, 0),
        (host_call::PROGRESS_UPDATE, 0),
        (host_call::PROGRESS_FINISH, 0),
        (host_call::NOTIFY_UNIT_SELECTION, 2),
        (host_call::NOTIFY_PROGRAM_LIST_CHANGE, 1),
        (host_call::NOTIFY_UNIT_BY_BUS_CHANGE, 0),
    ];
    for (n, (call, a)) in calls.into_iter().enumerate() {
        let (answer, _) = lib.host_call_elsewhere(call, a, 0.5);
        assert_eq!(answer, kResultFalse, "call {call}");
        assert_eq!(
            plugin.counts().wrong_thread_calls,
            n as u64 + 1,
            "call {call} is counted"
        );
    }
    assert!(events(&mut plugin).is_empty());
    assert!(plugin.take_notices().is_empty());
    assert_eq!(plugin.take_edits().len(), 0);
    assert_eq!(plugin.counts().panics, 0);
    // The main thread is not affected.
    assert_eq!(lib.host_call(host_call::BEGIN_EDIT, 1, 0.0).0, kResultOk);
    assert_eq!(events(&mut plugin).len(), 1);
}

/// A JUCE plugin with no editor open on Linux calls its handler from a thread it runs its messages on.
#[test]
fn an_edit_and_a_restart_from_a_thread_of_the_plugins_reach_the_main_thread_in_order() {
    let (lib, mut plugin) = with(HostExtensions::COMPONENT_HANDLER_2);
    let gain = i64::from(GAIN);
    let calls = [
        (host_call::HANDLER_RESTART, 1 << 3, 0.0),
        (host_call::SET_DIRTY, 1, 0.0),
        (host_call::START_GROUP_EDIT, 0, 0.0),
        (host_call::BEGIN_EDIT, gain, 0.0),
        (host_call::PERFORM_EDIT, gain, 0.25),
        (host_call::PERFORM_EDIT, gain, 0.5),
        (host_call::END_EDIT, gain, 0.0),
        (host_call::FINISH_GROUP_EDIT, 0, 0.0),
        (host_call::REQUEST_OPEN_EDITOR, 0, 0.0),
    ];
    for (call, a, x) in calls {
        assert_eq!(
            lib.host_call_elsewhere(call, a, x).0,
            kResultOk,
            "call {call}"
        );
    }
    let notices = plugin.take_notices();
    assert_eq!(notices.restart, RestartFlags::LATENCY_CHANGED);
    assert!(notices.changed.contains(Changed::STATE_DIRTY));
    assert_eq!(
        plugin.take_edits().len(),
        0,
        "the edits wait for the commands before them"
    );
    let id = ParamId::new(GAIN);
    let half = Normalized::new(0.5).unwrap();
    assert_eq!(
        events(&mut plugin),
        [
            HostEvent::StartGroupEdit,
            HostEvent::BeginEdit(id),
            HostEvent::EndEdit {
                id,
                last: Some(half)
            },
            HostEvent::FinishGroupEdit,
            HostEvent::OpenEditor {
                name: "editor".to_owned()
            },
        ]
    );
    assert_eq!(plugin.take_edits().collect::<Vec<_>>(), [(id, half)]);
    assert_eq!(plugin.counts().wrong_thread_calls, 0);
    assert_eq!(
        lib.host_call_elsewhere(host_call::PERFORM_EDIT, gain, 1.5)
            .0,
        kInvalidArgument
    );
    assert!(events(&mut plugin).is_empty());
    assert_eq!(plugin.take_edits().len(), 0);
    assert_eq!(plugin.counts().edits_lost, Losses::refused(1));
}

/// The edit of a parameter another one depends on is raised on the main thread and is taken at once; the one
/// behind a queued command waits for the next read, however often it changes. A take gives the ids in order.
#[test]
fn a_dependent_edit_behind_a_queued_command_waits_while_a_ready_one_is_taken() {
    let (lib, mut plugin) = plain();
    // Two ids with no parameter of their own: each takes a slack slot.
    let (low, high) = (1000, 1001);
    let elsewhere = |kind, a, x| assert_eq!(lib.host_call_elsewhere(kind, a, x).0, kResultOk);
    let main = |a, x| {
        assert_eq!(lib.host_call(host_call::PERFORM_EDIT, a, x).0, kResultOk);
    };
    let taken = |plugin: &mut Plugin<Inactive>| -> Vec<(u32, f64)> {
        plugin
            .take_edits()
            .map(|(id, v)| (id.get(), v.get()))
            .collect()
    };
    elsewhere(host_call::BEGIN_EDIT, i64::from(GAIN), 0.0);
    elsewhere(host_call::PERFORM_EDIT, high, 0.25);
    elsewhere(host_call::PERFORM_EDIT, high, 0.5);
    main(low, 0.75);
    assert_eq!(taken(&mut plugin), [(low as u32, 0.75)]);
    assert_eq!(
        events(&mut plugin),
        [HostEvent::BeginEdit(ParamId::new(GAIN))]
    );
    assert_eq!(taken(&mut plugin), [(high as u32, 0.5)]);
    assert_eq!(taken(&mut plugin), []);

    // Again, with no command read between: the second take gives what the first left.
    elsewhere(host_call::PERFORM_EDIT, high, 0.125);
    assert_eq!(taken(&mut plugin), []);
    assert_eq!(taken(&mut plugin), [(high as u32, 0.125)]);

    // Raised from high to low, taken from low to high.
    main(high, 0.25);
    main(low, 0.5);
    main(high, 1.0);
    assert_eq!(taken(&mut plugin), [(low as u32, 0.5), (high as u32, 1.0)]);
    assert_eq!(plugin.counts().edits_lost, Losses::default());
}

#[test]
fn a_thread_of_the_plugins_fills_the_command_capacity_and_no_more() {
    let (lib, mut plugin) = with(HostExtensions::COMPONENT_HANDLER_2);
    let more = 3;
    for _ in 0..DEFAULT_COMMAND_CAPACITY + more {
        lib.host_call_elsewhere(host_call::START_GROUP_EDIT, 0, 0.0);
    }
    assert_eq!(events(&mut plugin).len(), DEFAULT_COMMAND_CAPACITY);
    assert_eq!(plugin.counts().host_events_lost, Losses::lost(more as u64));
}

#[test]
fn the_context_menu_host_is_not_there_yet() {
    let (lib, plugin) = plain();
    let (answer, record) = lib.host_call(host_call::CREATE_CONTEXT_MENU, i64::from(GAIN), 0.0);
    assert_eq!(answer, kResultOk);
    assert_eq!(record.c, 0, "no menu");
    let (_, record) = lib.host_call(host_call::CREATE_CONTEXT_MENU, -1, 0.0);
    assert_eq!(record.c, 0);
    drop(plugin);
}

#[test]
fn the_host_context_names_the_host_and_answers_the_queries_the_header_lists() {
    let (lib, _plugin) = plain();
    let (answer, _) = lib.host_call(host_call::CTX_GET_NAME, 0, 0.0);
    assert_eq!(answer, kResultOk);
    assert_eq!(lib.take_text().unwrap(), utf16("tests"));
    // FUnknown, IHostApplication and IPlugInterfaceSupport, and on Linux the run loop (whose calls answer
    // `kNotImplemented` until the app offers it).
    let supported = [
        true,
        true,
        true,
        false,
        cfg!(target_os = "linux"),
        false,
        false,
        false,
    ];
    for (index, want) in supported.into_iter().enumerate() {
        let (answer, record) = lib.host_call(host_call::QUERY_CONTEXT, index as i64, 0.0);
        assert_eq!(record.c == 1, want, "context interface {index}");
        if want {
            assert_eq!(answer, kResultOk);
        } else {
            assert_eq!(answer, kNoInterface, "context interface {index}");
            assert_eq!(record.x, 1.0, "the pointer is null after a refusal");
        }
    }
    assert_eq!(
        lib.host_call(host_call::QUERY_CONTEXT, 8, 0.0).0,
        host_call::BAD_KIND
    );
}

#[test]
fn every_face_of_the_component_handler_answers_queryinterface_whatever_was_offered() {
    let (lib, _plugin) = plain();
    for index in 0..=8 {
        let (answer, record) = lib.host_call(host_call::QUERY_HANDLER, index, 0.0);
        assert_eq!(answer, kResultOk, "handler interface {index}");
        assert_eq!(record.c, 1);
    }
    let (answer, record) = lib.host_call(host_call::QUERY_HANDLER, 9, 0.0);
    assert_eq!(answer, kNoInterface, "an interface no host has");
    assert_eq!(record.x, 1.0);
}

#[test]
fn plug_interface_support_is_the_list_the_binding_has_safe_methods_for() {
    let (lib, _plugin) = plain();
    // IComponent, IAudioProcessor, IEditController, IConnectionPoint, IUnitInfo, IProcessContextRequirements,
    // IAudioPresentationLatency, IMidiMapping, INoteExpressionController, unknown.
    let want = [
        true, true, true, true, false, true, true, false, false, false,
    ];
    for (index, expected) in want.into_iter().enumerate() {
        let (answer, _) = lib.host_call(
            host_call::CTX_IS_PLUG_INTERFACE_SUPPORTED,
            index as i64,
            0.0,
        );
        assert_eq!(answer == kResultOk, expected, "interface {index}");
        if !expected {
            assert_eq!(answer, kResultFalse);
        }
    }
}

#[test]
fn the_editor_interfaces_are_supported_and_the_menu_target_only_when_menus_are_offered() {
    let (lib, _plugin) = plain();
    let ask = |lib: &Lib, index: i64| {
        lib.host_call(host_call::CTX_IS_PLUG_INTERFACE_SUPPORTED, index, 0.0)
            .0
    };
    assert_eq!(ask(&lib, 10), kResultOk, "IParameterFinder");
    assert_eq!(ask(&lib, 11), kResultOk, "IPlugViewContentScaleSupport");
    assert_eq!(ask(&lib, 12), kResultFalse, "no menus offered");

    struct Menus;
    impl tutti_vst3::HostContextMenu for Menus {
        fn create_menu(
            &mut self,
            _: tutti_vst3::InstanceId,
            _: Option<tutti_vst3::tutti_param::ParamId>,
        ) -> Option<Box<dyn tutti_vst3::HostMenu>> {
            None
        }
    }
    let lib = Lib::new();
    let _plugin = make_with(&lib, GAIN_CLASS, &host().with_context_menu(Menus));
    assert_eq!(ask(&lib, 12), kResultOk, "IContextMenuTarget");
}

#[test]
fn create_instance_makes_messages_and_attribute_lists_and_refuses_other_classes() {
    let (lib, _plugin) = plain();
    let (answer, record) = lib.host_call(host_call::CTX_CREATE_ATTRIBUTE_LIST, 0, 0.0);
    assert_eq!(answer, kResultOk);
    assert_eq!(
        (record.c, record.x, record.y),
        (1, 42.0, f64::from(kResultOk))
    );
    let (answer, record) = lib.host_call(host_call::CTX_CREATE_BAD_CLASS, 0, 0.0);
    assert_eq!(answer, kResultFalse);
    assert_eq!(record.c, 1, "the pointer was cleared");
    assert_eq!(record.x, 0.0, "no object");
}

#[test]
fn a_message_the_plugin_sends_reaches_the_other_component_with_its_attributes() {
    for peer in [1, 2] {
        let (lib, plugin) = plain();
        let (_, record) = lib.host_call(host_call::CTX_CREATE_MESSAGE, peer, 0.0);
        assert_eq!(record.c, i64::from(kResultOk), "createInstance");
        assert_eq!(record.x, 4.0, "all four attributes were set");
        assert_eq!(record.b, i64::from(kResultOk), "notify to peer {peer}");
        let records = lib.records();
        let notify: Vec<_> = records.iter().filter(|r| r.kind == kind::NOTIFY).collect();
        assert_eq!(notify.len(), 1);
        assert_eq!(notify[0].a, 1, "a message arrived");
        assert_eq!(notify[0].b, "tutti-test-msg".len() as i64);
        let attributes: Vec<_> = records
            .iter()
            .filter(|r| r.kind == kind::MESSAGE_ATTRIBUTE)
            .map(|r| (r.a, r.b))
            .collect();
        assert_eq!(
            attributes,
            [(0, 0), (1, 0), (2, 0), (3, 0)].map(|(a, b)| (a, b as i64)),
            "int, float, string and binary were read back"
        );
        assert_eq!(
            records
                .iter()
                .find(|r| r.kind == kind::MESSAGE_ATTRIBUTE && r.a == 0)
                .unwrap()
                .c,
            42
        );
        assert_eq!(
            records
                .iter()
                .find(|r| r.kind == kind::MESSAGE_ATTRIBUTE && r.a == 1)
                .unwrap()
                .x,
            2.5
        );
        assert_eq!(plugin.counts().wrong_thread_calls, 0);
    }
}

#[test]
fn create_instance_off_the_main_thread_is_refused_and_counted() {
    let (lib, plugin) = plain();
    let (_, record) = lib.host_call_elsewhere(host_call::CTX_CREATE_ATTRIBUTE_LIST, 0, 0.0);
    assert_eq!(record.c, 0, "no list");
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    let (_, record) = lib.host_call_elsewhere(host_call::CTX_CREATE_MESSAGE, 1, 0.0);
    assert_ne!(record.c, i64::from(kResultOk));
    assert_eq!(plugin.counts().wrong_thread_calls, 2);
}

#[test]
fn a_raise_on_the_main_thread_outside_any_host_call_wakes_the_app_once_per_drain() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let woken = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&woken);
    let lib = Lib::new();
    let mut plugin = make_with(
        &lib,
        GAIN_CLASS,
        &host().with_notify(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        }),
    );
    let call = |kind, a, b| lib.host_call(kind, a, b).0;
    assert_eq!(woken.load(Ordering::SeqCst), 0, "nothing raised yet");
    assert_eq!(
        call(
            host_call::HANDLER_RESTART,
            i64::from(RestartFlags::LATENCY_CHANGED.bits()),
            0.0
        ),
        kResultOk
    );
    assert_eq!(woken.load(Ordering::SeqCst), 1, "a notice wakes the app");
    assert_eq!(
        call(
            host_call::HANDLER_RESTART,
            i64::from(RestartFlags::PARAM_VALUES_CHANGED.bits()),
            0.0
        ),
        kResultOk
    );
    assert_eq!(
        woken.load(Ordering::SeqCst),
        1,
        "one wake until the app drains"
    );
    assert!(!plugin.take_notices().restart.is_empty());
    assert_eq!(call(host_call::BEGIN_EDIT, i64::from(GAIN), 0.0), kResultOk);
    assert_eq!(
        woken.load(Ordering::SeqCst),
        2,
        "a command wakes it after the drain"
    );
    assert_eq!(
        call(host_call::PERFORM_EDIT, i64::from(GAIN), 0.5),
        kResultOk
    );
    assert_eq!(woken.load(Ordering::SeqCst), 2, "still undrained");
    assert_eq!(plugin.host_events().count(), 1);
    assert_eq!(
        call(host_call::PERFORM_EDIT, i64::from(GAIN), 0.75),
        kResultOk
    );
    assert_eq!(
        woken.load(Ordering::SeqCst),
        3,
        "an edit wakes it after a drain"
    );
    assert_eq!(plugin.take_edits().count(), 1);
    // Another thread of the plugin's wakes it too, and one that is refused does not.
    let elsewhere = |kind, a, b| lib.host_call_elsewhere(kind, a, b).0;
    assert_eq!(elsewhere(host_call::HANDLER_RESTART, 1, 0.0), kResultOk);
    assert_eq!(woken.load(Ordering::SeqCst), 4);
    assert!(!plugin.take_notices().restart.is_empty());
    assert_eq!(
        elsewhere(host_call::PERFORM_EDIT, i64::from(GAIN), 0.25),
        kResultOk
    );
    assert_eq!(woken.load(Ordering::SeqCst), 5);
    assert_eq!(plugin.host_events().count(), 0);
    assert_eq!(plugin.take_edits().count(), 1);
    assert_ne!(
        elsewhere(host_call::NOTIFY_PROGRAM_LIST_CHANGE, 1, 0.0),
        kResultOk
    );
    assert_eq!(plugin.host_events().count(), 0);
}

thread_local! {
    static KEPT: std::cell::RefCell<Option<Plugin<Inactive>>> = const { std::cell::RefCell::new(None) };
}

#[test]
fn a_plugin_dropped_or_closed_from_the_wake_of_its_own_callback_is_not_torn_down_under_it() {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use tutti_vst3::ErrorKind;

    let closed = Arc::new(AtomicU64::new(0));
    let busy_seen = Arc::new(AtomicBool::new(false));
    let _unused: Option<Rc<Cell<u8>>> = None;
    let lib = Lib::new();
    let plugin = make_with(&lib, GAIN_CLASS, &{
        let closed = Arc::clone(&closed);
        let busy_seen = Arc::clone(&busy_seen);
        host().with_notify(move |_| {
            KEPT.with(|kept| {
                let Some(plugin) = kept.borrow_mut().take() else {
                    return;
                };
                // The plugin's `beginEdit` is on the stack: closing it is refused and gives it back.
                let failed = plugin.close().unwrap_err();
                busy_seen.store(
                    failed.error().kind() == ErrorKind::Busy
                        && call_of(failed.error()) == "close the plugin",
                    Ordering::SeqCst,
                );
                closed.fetch_add(1, Ordering::SeqCst);
                *kept.borrow_mut() = Some(failed.into_inner());
            });
        })
    });
    let _ = lib.records();
    KEPT.with(|kept| *kept.borrow_mut() = Some(plugin));
    let (answer, _) = lib.host_call(host_call::BEGIN_EDIT, i64::from(GAIN), 0.0);
    assert_eq!(answer, kResultOk);
    assert_eq!(closed.load(Ordering::SeqCst), 1, "the wake ran");
    assert!(busy_seen.load(Ordering::SeqCst));
    assert!(
        lib.records()
            .iter()
            .all(|r| r.kind != kind::TERMINATE && r.kind != kind::DESTROY),
        "the plugin was not terminated under its own callback"
    );
    // Outside the callback the same plugin closes.
    KEPT.with(|kept| kept.borrow_mut().take())
        .unwrap()
        .close()
        .unwrap();
}

#[test]
fn a_plugin_dropped_from_the_wake_of_its_own_callback_is_leaked_and_the_drop_panics() {
    let gain = i64::from(GAIN);
    for (call, a) in [
        (host_call::BEGIN_EDIT, gain),
        (host_call::HANDLER_RESTART, 1 << 3),
    ] {
        drop_from_the_wake_of(call, a);
    }
}

fn drop_from_the_wake_of(call: u32, a: i64) {
    let lib = Lib::new();
    let plugin = make_with(
        &lib,
        GAIN_CLASS,
        &host().with_notify(|_| {
            KEPT.with(|kept| drop(kept.borrow_mut().take()));
        }),
    );
    let _ = lib.records();
    KEPT.with(|kept| *kept.borrow_mut() = Some(plugin));
    // The panic of the drop is caught by the callback's guard: the host never unwinds into the plugin.
    let _ = lib.host_call(call, a, 0.0);
    assert!(
        lib.records()
            .iter()
            .all(|r| r.kind != kind::TERMINATE && r.kind != kind::DESTROY),
        "the plugin was leaked, not torn down: it is still in its call {call}"
    );
    assert!(KEPT.with(|kept| kept.borrow().is_none()));
}

#[test]
fn an_object_asked_for_from_a_realtime_thread_is_refused_and_counted_not_built() {
    let (lib, plugin) = plain();
    let (answer, record) = {
        let _scope = tutti_rt_scope::RealtimeScope::enter();
        lib.host_call(host_call::CTX_CREATE_ATTRIBUTE_LIST, 0, 0.0)
    };
    assert_eq!(answer, kResultFalse);
    assert_eq!(record.c, 0, "no list");
    assert_eq!(plugin.counts().wrong_thread_calls, 1);
    // Outside the scope the same call works.
    let (_, record) = lib.host_call(host_call::CTX_CREATE_ATTRIBUTE_LIST, 0, 0.0);
    assert_eq!(record.x, 42.0);
}

#[test]
fn a_message_sent_through_the_proxy_from_inside_connect_is_delivered() {
    let lib = Lib::new();
    lib.set_fault(fault::MESSAGE_IN_CONNECT);
    let _plugin = make_with(&lib, GAIN_CLASS, &host());
    let delivered: Vec<_> = lib
        .records()
        .into_iter()
        .filter(|r| r.kind == kind::NOTIFY && r.a == 1)
        .collect();
    assert!(
        !delivered.is_empty(),
        "the proxy was free for a call made from inside its own connect"
    );
}

#[test]
fn a_restart_raised_from_inside_set_active_reaches_the_app() {
    use tutti_vst3::{Active, Plugin};
    let lib = Lib::new();
    lib.set_fault(fault::RESTART_IN_SET_ACTIVE);
    let plugin = crate::fixture::make_with(&lib, GAIN_CLASS, &host());
    let mut plugin = plugin
        .setup_processing::<f32>(crate::fixture::setup())
        .unwrap();
    plugin.activate_default_buses().unwrap();
    let (plugin, _processor): (Plugin<Active>, _) = plugin
        .activate(
            tutti_vst3::BlockCapacity::default(),
            tutti_vst3::BlockCapacity::default(),
        )
        .unwrap();
    let notices = plugin.take_notices();
    assert!(
        notices.restart.contains(RestartFlags::LATENCY_CHANGED),
        "{notices:?}"
    );
    assert_eq!(plugin.counts().busy_calls, 0);
}

#[test]
fn an_app_call_made_from_the_wake_of_a_host_callback_is_refused_and_counted_as_borrowed() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let seen = Arc::new(AtomicUsize::new(usize::MAX));
    let lib = Lib::new();
    let plugin = make_with(&lib, GAIN_CLASS, &{
        let seen = Arc::clone(&seen);
        host().with_notify(move |_| {
            KEPT.with(|kept| {
                if let Some(plugin) = kept.borrow_mut().as_mut() {
                    // The plugin's `beginEdit` holds the main-only state: this drain finds it borrowed.
                    seen.store(plugin.take_edits().count(), Ordering::SeqCst);
                }
            });
        })
    });
    KEPT.with(|kept| *kept.borrow_mut() = Some(plugin));
    let (answer, _) = lib.host_call(host_call::BEGIN_EDIT, i64::from(GAIN), 0.0);
    assert_eq!(answer, kResultOk);
    assert_eq!(seen.load(Ordering::SeqCst), 0, "nothing could be taken");
    let plugin = KEPT.with(|kept| kept.borrow_mut().take()).unwrap();
    assert_eq!(plugin.counts().busy_calls, 1);
}

/// A plugin that keeps the component handler past its end still reaches a live handler, and its
/// calls reach no function of the app's.
#[test]
fn the_apps_functions_are_not_called_after_the_plugins_end() {
    let lib = Lib::new();
    let woken = Arc::new(AtomicU64::new(0));
    let stamped = Arc::new(AtomicU64::new(0));
    let host = host()
        .with_extensions(HostExtensions::COMPONENT_HANDLER_2)
        .with_notify({
            let woken = Arc::clone(&woken);
            move |_| {
                woken.fetch_add(1, Ordering::Relaxed);
            }
        })
        .with_edit_stamp({
            let stamped = Arc::clone(&stamped);
            move |_| stamped.fetch_add(1, Ordering::Relaxed)
        });
    // Held, so that the plugin's code is still there to call.
    let _module = lib.open();
    let mut plugin = make_with(&lib, GAIN_CLASS, &host);
    assert!(lib.hold_handler(), "the plugin has a handler");
    // A value edit, a dirty state and a restart, each from a thread of the plugin's and from the
    // main thread: they take different ways to the app's functions.
    let calls = |lib: &Lib| {
        for (kind, a, b) in [
            (host_call::PERFORM_EDIT, i64::from(GAIN), 0.5),
            (host_call::SET_DIRTY, 1, 0.0),
            (
                host_call::HANDLER_RESTART,
                i64::from(RestartFlags::PARAM_VALUES_CHANGED.bits()),
                0.0,
            ),
        ] {
            assert_eq!(lib.host_call_elsewhere(kind, a, b).0, kResultOk, "{kind}");
            lib.host_call(kind, a, b);
        }
    };
    calls(&lib);
    let (before_woken, before_stamped) = (
        woken.load(Ordering::Relaxed),
        stamped.load(Ordering::Relaxed),
    );
    assert!(
        before_woken > 0,
        "the calls wake the app while the plugin lives"
    );
    assert!(before_stamped > 0, "and an edit is stamped");
    // All is taken, so the next call would wake again.
    let _ = plugin.take_notices();
    let _ = plugin.take_edits().count();
    let _ = events(&mut plugin);
    drop(plugin);
    let (woken_at_end, stamped_at_end) = (
        woken.load(Ordering::Relaxed),
        stamped.load(Ordering::Relaxed),
    );

    calls(&lib);
    assert_eq!(woken.load(Ordering::Relaxed), woken_at_end, "notify");
    assert_eq!(
        stamped.load(Ordering::Relaxed),
        stamped_at_end,
        "edit stamp"
    );
}
