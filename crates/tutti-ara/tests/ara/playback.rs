//! The plug-in's requests to the host to change playback: queued for the app, counted when dropped, and
//! never reaching a lock on a render thread.

use std::sync::atomic::Ordering;

use tutti_ara::{Event, PlaybackRequest};
use tutti_units::{Losses, Seconds};

use crate::host_side::graph;
use crate::rig::*;

fn request(which: i32, a: f64, b: f64) {
    // SAFETY: the door reads only what the controller's creation recorded.
    unsafe { ara_test_playback(0, which, a, b) };
}

fn requests(controller: &mut tutti_ara::DocumentController) -> Vec<PlaybackRequest> {
    controller
        .events()
        .filter_map(|event| match event {
            Event::PlaybackRequest(request) => Some(request),
            _ => None,
        })
        .collect()
}

#[test]
fn each_request_is_queued_with_its_arguments_the_levels_first_then_the_commands_in_order() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().with_playback_requests(16).build());
    request(0, 0.0, 0.0);
    request(2, 1.5, 0.0);
    request(3, 2.0, 3.0);
    request(4, 1.0, 0.0);
    request(4, 0.0, 0.0);
    request(1, 0.0, 0.0);
    assert_eq!(
        requests(&mut controller),
        [
            PlaybackRequest::SetPosition(Seconds::new(1.5)),
            PlaybackRequest::SetCycle {
                start: Seconds::new(2.0),
                duration: Seconds::new(3.0)
            },
            PlaybackRequest::Start,
            PlaybackRequest::EnableCycle(true),
            PlaybackRequest::EnableCycle(false),
            PlaybackRequest::Stop,
        ]
    );
    assert_eq!(controller.events().count(), 0, "taken once");
    let counts = controller.counts();
    assert_eq!(counts.playback_requests_lost, Losses::ZERO);
    assert_eq!((counts.realtime_requests, counts.bad_arguments), (0, 0));
}

#[test]
fn commands_from_several_threads_all_arrive() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().with_playback_requests(64).build());
    std::thread::scope(|scope| {
        for thread in 0..4 {
            scope.spawn(move || {
                for step in 0..8 {
                    // A command per request: the cycle is enabled for `thread * 8 + step` odd or even.
                    request(4, f64::from((thread * 8 + step) % 2), 0.0);
                }
            });
        }
    });
    let all = requests(&mut controller);
    assert_eq!(all.len(), 32);
    let enabled = all
        .iter()
        .filter(|request| matches!(request, PlaybackRequest::EnableCycle(true)))
        .count();
    assert_eq!(enabled, 16);
    assert_eq!(controller.counts().playback_requests_lost, Losses::ZERO);
}

#[test]
fn a_full_queue_drops_the_newest_command_and_counts_each() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().with_playback_requests(2).build());
    request(0, 0.0, 0.0);
    request(1, 0.0, 0.0);
    request(4, 1.0, 0.0);
    request(0, 0.0, 0.0);
    assert_eq!(
        requests(&mut controller),
        [PlaybackRequest::Start, PlaybackRequest::Stop]
    );
    assert_eq!(controller.counts().playback_requests_lost, Losses::lost(2));
    // The queue has room again once it is drained.
    request(0, 0.0, 0.0);
    assert_eq!(requests(&mut controller), [PlaybackRequest::Start]);
}

/// A position and a cycle range are levels: the latest wins, and a full queue of commands never refuses them.
#[test]
fn a_position_and_a_cycle_range_are_levels_the_latest_of_each_wins() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().with_playback_requests(1).build());
    request(0, 0.0, 0.0);
    request(1, 0.0, 0.0);
    for position in 0..5 {
        request(2, f64::from(position), 0.0);
        request(3, f64::from(position), 1.0);
    }
    assert_eq!(
        requests(&mut controller),
        [
            PlaybackRequest::SetPosition(Seconds::new(4.0)),
            PlaybackRequest::SetCycle {
                start: Seconds::new(4.0),
                duration: Seconds::new(1.0)
            },
            PlaybackRequest::Start,
        ]
    );
    assert_eq!(
        controller.counts().playback_requests_lost,
        Losses::lost(1),
        "only the stop command found the queue full"
    );
}

#[test]
fn arguments_the_header_does_not_allow_are_counted_and_not_queued() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().with_playback_requests(8).build());
    request(2, f64::NAN, 0.0);
    request(3, 1.0, -1.0);
    request(3, f64::INFINITY, 1.0);
    assert!(requests(&mut controller).is_empty());
    assert_eq!(controller.counts().bad_arguments, 3);
}

#[test]
fn a_request_on_a_render_thread_is_counted_and_never_allocates_looks_up_or_locks() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().with_playback_requests(8).build());
    let before = crate::alloc::IN_SCOPE.load(Ordering::Relaxed);
    let scope = tutti_rt_scope::RealtimeScope::enter();
    // A lock or a lookup would panic here in a debug build, or count a late or stale call.
    request(0, 0.0, 0.0);
    request(3, 1.0, 2.0);
    // A ref that names nothing is not looked up either: it is counted as a render-thread request, and
    // not as a late call.
    // SAFETY: as above; the controller ref is made up.
    unsafe { ara_test_playback(usize::MAX - 1, 1, 0.0, 0.0) };
    drop(scope);
    assert_eq!(crate::alloc::IN_SCOPE.load(Ordering::Relaxed), before);
    let counts = controller.counts();
    assert_eq!(counts.realtime_requests, 3);
    assert_eq!(
        (
            counts.late_calls,
            counts.stale_refs,
            counts.wrong_thread_calls
        ),
        (0, 0, 0)
    );
    assert!(requests(&mut controller).is_empty());
    // Off the render thread the same request is queued.
    request(0, 0.0, 0.0);
    assert_eq!(requests(&mut controller), [PlaybackRequest::Start]);
}

#[test]
fn without_the_offer_the_plug_in_sees_no_playback_controller() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().build());
    request(0, 0.0, 0.0);
    assert!(requests(&mut controller).is_empty());
    assert_eq!(
        unsafe { ara_test_controller_host_ref(c"playback".as_ptr()) },
        0
    );
}
