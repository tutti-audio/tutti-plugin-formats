//! The head and tail time of a playback region, asked of the plug-in from a render thread: no lock, no
//! allocation, and never a call for a region or a controller that is gone.

use std::sync::atomic::Ordering;

use tutti_ara::{
    ErrorKind, HeadTailTimes, PlaybackRegionId, PlaybackRegionProperties, RegionSequenceId,
    TimeRange,
};
use tutti_units::Seconds;

use crate::host_side::{MODIFICATION, REGION, graph};
use crate::rig::*;

fn set(head: f64, tail: f64) {
    // SAFETY: the door writes what the plug-in's next answer is, before any thread asks.
    unsafe { ara_test_set_head_tail(head, tail) };
}

fn calls() -> std::ffi::c_long {
    // SAFETY: a read of the plug-in's counter.
    unsafe { ara_test_head_tail_calls() }
}

fn properties() -> PlaybackRegionProperties<'static> {
    PlaybackRegionProperties::new(
        RegionSequenceId::new(1),
        TimeRange::new(Seconds::new(0.0), Seconds::new(1.0)),
        TimeRange::new(Seconds::new(0.0), Seconds::new(1.0)),
    )
}

#[test]
fn a_live_region_answers_what_the_plug_in_says() {
    let plug = plug();
    let (_init, controller) = graph(&plug, builder().build());
    set(1.5, 0.25);
    let times = controller.head_tail_times(REGION).unwrap();
    let answer = times.get().unwrap();
    assert_eq!(
        (answer.head(), answer.tail()),
        (Seconds::new(1.5), Seconds::new(0.25))
    );
    assert_eq!(calls(), 1);
    // The handle is cloneable and Send + Sync.
    fn assert_sync<T: Send + Sync + Clone>(_: &T) {}
    assert_sync(&times);
}

#[test]
fn an_unknown_region_has_no_handle() {
    let plug = plug();
    let (_init, controller) = graph(&plug, builder().build());
    let error = controller
        .head_tail_times(PlaybackRegionId::new(99))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
}

#[test]
fn a_destroyed_region_answers_none_and_the_plug_in_is_not_asked() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().build());
    let times = controller.head_tail_times(REGION).unwrap();
    controller
        .edit()
        .unwrap()
        .destroy_playback_region(REGION)
        .unwrap();
    assert!(times.get().is_none());
    assert_eq!(
        calls(),
        0,
        "the plug-in is not called for a destroyed region"
    );
}

#[test]
fn a_stale_handle_of_a_reused_slot_does_not_answer_for_the_new_region() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().build());
    let old = controller.head_tail_times(REGION).unwrap();
    let mut edit = controller.edit().unwrap();
    edit.destroy_playback_region(REGION).unwrap();
    let next = PlaybackRegionId::new(2);
    edit.create_playback_region(next, MODIFICATION, &properties())
        .unwrap();
    drop(edit);
    set(2.0, 3.0);
    let new = controller.head_tail_times(next).unwrap();
    assert!(
        old.get().is_none(),
        "the old handle names a region that is gone"
    );
    assert_eq!(new.get().unwrap().head(), Seconds::new(2.0));
    assert_eq!(calls(), 1, "only the live region was asked");
}

#[test]
fn a_closed_controller_answers_none_and_the_plug_in_is_not_asked() {
    let plug = plug();
    let (_init, controller) = graph(&plug, builder().build());
    let times = controller.head_tail_times(REGION).unwrap();
    assert!(times.get().is_some());
    let counts = controller.close(plug.main).unwrap();
    assert_eq!(counts.bad_head_tail_times, 0);
    assert!(times.get().is_none());
    assert_eq!(
        calls(),
        1,
        "the plug-in is not called after the controller is destroyed"
    );
}

#[test]
fn an_answer_the_header_does_not_allow_is_none_and_counted() {
    let plug = plug();
    let (_init, controller) = graph(&plug, builder().build());
    let times = controller.head_tail_times(REGION).unwrap();
    for (head, tail) in [(-1.0, 0.0), (0.0, f64::NAN), (f64::INFINITY, 0.0)] {
        set(head, tail);
        assert!(times.get().is_none(), "{head} {tail}");
    }
    assert_eq!(controller.counts().bad_head_tail_times, 3);
    set(0.0, 0.0);
    assert!(times.get().is_some());
    assert_eq!(controller.counts().bad_head_tail_times, 3);
}

#[test]
fn a_render_thread_asks_without_allocating_locking_or_looking_up() {
    let plug = plug();
    let (_init, controller) = graph(&plug, builder().build());
    set(0.5, 0.5);
    let times = controller.head_tail_times(REGION).unwrap();
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let before = crate::alloc::IN_SCOPE.load(Ordering::Relaxed);
                let block = tutti_rt_scope::RealtimeScope::enter();
                // A lock would panic here in a debug build (the registry's and the tables' are
                // `tutti_rt_lock` mutexes), an allocation or a free is counted, and a late or stale lookup
                // would be counted in the controller.
                for _ in 0..100 {
                    assert!(times.get().is_some());
                }
                drop(block);
                assert_eq!(crate::alloc::IN_SCOPE.load(Ordering::Relaxed), before);
            })
            .join()
            .unwrap();
    });
    assert_eq!(calls(), 100);
    let counts = controller.counts();
    assert_eq!(
        (
            counts.late_calls,
            counts.stale_refs,
            counts.misthreaded,
            counts.panicked
        ),
        (0, 0, 0, 0)
    );
}

#[test]
fn a_destroy_waits_for_the_asks_in_flight_and_no_ask_follows_it() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().build());
    let _hang = hang_guard("head and tail time");
    let times: Vec<HeadTailTimes> = (0..3)
        .map(|_| controller.head_tail_times(REGION).unwrap())
        .collect();
    std::thread::scope(|scope| {
        for times in &times {
            // Asks until the region is gone.
            scope.spawn(move || while times.get().is_some() {});
        }
        controller
            .edit()
            .unwrap()
            .destroy_playback_region(REGION)
            .unwrap();
    });
    // No thread was inside the plug-in when the destroy returned, and none asked after: the count is final.
    let seen = calls();
    assert!(times.iter().all(|times| times.get().is_none()));
    assert_eq!(calls(), seen);
}

#[test]
fn the_table_has_room_for_max_regions_and_a_full_one_is_refused_before_the_plug_in() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, builder().with_max_regions(1).build());
    let created = lines("createPlaybackRegion").len();
    let mut edit = controller.edit().unwrap();
    let error = edit
        .create_playback_region(PlaybackRegionId::new(2), MODIFICATION, &properties())
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy);
    assert_eq!(
        lines("createPlaybackRegion").len(),
        created,
        "the plug-in was not reached"
    );
    // A freed slot is room again.
    edit.destroy_playback_region(REGION).unwrap();
    edit.create_playback_region(PlaybackRegionId::new(2), MODIFICATION, &properties())
        .unwrap();
}
