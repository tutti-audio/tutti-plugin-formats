//! What the plug-in calls back: the host tables, refs that name nothing, notifications and the defaults.

use tutti_ara::{
    AnalysisState, AudioModificationId, AudioModificationProperties, AudioSourceId,
    ContentUpdateFlags, Event, HostServices, ModelUpdate, MusicalContextId,
    MusicalContextProperties, PlaybackRegionId, PlaybackRegionProperties, RegionSequenceId,
    RegionSequenceProperties,
};
use tutti_ara_sys as sys;
use tutti_units::Seconds;

use crate::rig::*;

const SOURCE: AudioSourceId = AudioSourceId::new(1);
const MODIFICATION: AudioModificationId = AudioModificationId::new(1);
const REGION: PlaybackRegionId = PlaybackRegionId::new(1);

fn services() -> HostServices {
    HostServices::builder().with_model_updates().build()
}

/// A controller with a source, a modification and a region, whose host refs the plug-in recorded.
fn graph(
    plug: &Plug,
    services: HostServices,
) -> (tutti_ara::Initialized, tutti_ara::DocumentController) {
    let init = plug.initialize();
    let mut controller = plug.controller(&init, services);
    let mut edit = controller.edit().unwrap();
    let context = MusicalContextId::new(1);
    let sequence = RegionSequenceId::new(1);
    edit.create_musical_context(context, &MusicalContextProperties::new())
        .unwrap();
    edit.create_region_sequence(sequence, &RegionSequenceProperties::new(context))
        .unwrap();
    edit.create_audio_source(SOURCE, &source_properties("src"))
        .unwrap();
    edit.create_audio_modification(
        MODIFICATION,
        SOURCE,
        &AudioModificationProperties::new(pid("mod")),
    )
    .unwrap();
    edit.create_playback_region(
        REGION,
        MODIFICATION,
        &PlaybackRegionProperties::new(
            sequence,
            tutti_ara::TimeRange::new(Seconds::new(0.0), Seconds::new(1.0)),
            tutti_ara::TimeRange::new(Seconds::new(0.0), Seconds::new(1.0)),
        ),
    )
    .unwrap();
    drop(edit);
    (init, controller)
}

fn host_ref(kind: &str, serial: u32) -> usize {
    // SAFETY: the plug-in's recorded host refs are read under `plug`'s lock.
    unsafe { ara_test_host_ref(c(kind).as_ptr(), serial) }
}

/// Queues a notification the plug-in fires inside its next `notifyModelUpdates`, through its archive.
fn queue(
    controller: &mut tutti_ara::DocumentController,
    kind: &str,
    serial: u32,
    has_range: i32,
    start: f64,
    duration: f64,
    flags: i32,
) {
    let line = if kind == "document_data" {
        "notify document_data
"
        .to_owned()
    } else {
        format!(
            "notify {kind} {serial} {has_range} {start} {duration} {flags}
"
        )
    };
    configure(controller, &line);
}

fn implements(table: &str, field: &str) -> bool {
    unsafe { ara_test_host_implements(c(table).as_ptr(), c(field).as_ptr()) != 0 }
}

#[test]
fn the_host_tables_carry_the_size_of_the_calls_they_wire() {
    let plug = plug();
    let (_init, _controller) = graph(&plug, services());
    let size = |which: &str| unsafe { ara_test_host_struct_size(c(which).as_ptr()) };
    assert_eq!(
        size("audio"),
        sys::implemented_size::<sys::ARAAudioAccessControllerInterface>("destroyAudioReader")
    );
    assert_eq!(
        size("archiving"),
        sys::implemented_size::<sys::ARAArchivingControllerInterface>("getDocumentArchiveID")
    );
    assert_eq!(
        size("model_update"),
        sys::implemented_size::<sys::ARAModelUpdateControllerInterface>(
            "notifyDocumentDataChanged"
        )
    );
    assert!(implements("model_update", "notifyDocumentDataChanged"));
    assert!(implements("audio", "readAudioSamples"));
    // The optional interfaces the host does not provide are absent, with null refs.
    assert_eq!(unsafe { ara_test_content_present() }, 0);
    assert_eq!(unsafe { ara_test_playback_present() }, 0);
    assert_eq!(
        unsafe { ara_test_controller_host_ref(c"content".as_ptr()) },
        0
    );
    assert_eq!(
        unsafe { ara_test_controller_host_ref(c"playback".as_ptr()) },
        0
    );
}

#[test]
fn a_2_0_plug_in_gets_the_model_update_table_that_ends_before_document_data() {
    let plug = plug();
    unsafe {
        ara_test_set_generation_range(
            sys::kARAAPIGeneration_2_0_Final,
            sys::kARAAPIGeneration_2_0_Final,
        )
    };
    let init = plug.initialize();
    let _controller = plug.controller(&init, services());
    assert_eq!(
        unsafe { ara_test_host_struct_size(c"model_update".as_ptr()) },
        sys::implemented_size::<sys::ARAModelUpdateControllerInterface>(
            "notifyPlaybackRegionContentChanged"
        )
    );
    assert!(!implements("model_update", "notifyDocumentDataChanged"));
}

#[test]
fn without_model_updates_the_plug_in_sees_no_such_interface() {
    let plug = plug();
    let (_init, _controller) = graph(&plug, HostServices::builder().build());
    assert_eq!(
        unsafe { ara_test_host_struct_size(c"model_update".as_ptr()) },
        0
    );
    assert_eq!(
        unsafe { ara_test_controller_host_ref(c"model_update".as_ptr()) },
        0
    );
}

#[test]
fn dirty_notices_coalesce_into_one_record_per_object() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    let none = ContentUpdateFlags::empty().bits();
    // Three ranges of one source, one region, then the whole of the source.
    queue(&mut controller, "source", 1, 1, 1.0, 1.0, none);
    queue(&mut controller, "source", 1, 1, 5.0, 1.0, none);
    queue(&mut controller, "region", 1, 1, 0.0, 1.0, none);
    queue(&mut controller, "source", 1, 1, 3.0, 1.0, none);
    queue(&mut controller, "document_data", 0, 0, 0.0, 0.0, 0);
    queue(&mut controller, "document_data", 0, 0, 0.0, 0.0, 0);
    controller.notify_model_updates().unwrap();
    let events: Vec<Event> = controller.events().collect();
    assert_eq!(events.len(), 3, "{events:?}");
    let Event::ModelUpdate(ModelUpdate::AudioSource { id, range, .. }) = events[0] else {
        panic!("{events:?}")
    };
    assert_eq!(id, SOURCE);
    let range = range.unwrap();
    assert_eq!(
        (range.start().get(), range.duration().get()),
        (1.0, 5.0),
        "the union of the three ranges"
    );
    assert!(
        matches!(events[1], Event::ModelUpdate(ModelUpdate::PlaybackRegion { id, .. }) if id == REGION)
    );
    assert_eq!(events[2], Event::DocumentDataChanged);
    assert_eq!(
        controller.events().count(),
        0,
        "events are taken as they are iterated"
    );
    assert_eq!(controller.counts().model_updates_outside, 0);

    queue(&mut controller, "source", 1, 0, 0.0, 0.0, none);
    queue(&mut controller, "source", 1, 1, 1.0, 1.0, none);
    controller.notify_model_updates().unwrap();
    let Some(Event::ModelUpdate(ModelUpdate::AudioSource { range, .. })) =
        controller.events().next()
    else {
        panic!("no event")
    };
    assert!(range.is_none(), "a change everywhere wins over a range");
}

#[test]
fn the_remains_unchanged_flags_of_coalesced_notices_intersect() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    let both = (ContentUpdateFlags::NOTE_REMAINS_UNCHANGED
        | ContentUpdateFlags::TIMING_REMAINS_UNCHANGED)
        .bits();
    let one = ContentUpdateFlags::NOTE_REMAINS_UNCHANGED.bits();
    queue(&mut controller, "source", 1, 0, 0.0, 0.0, both);
    queue(&mut controller, "source", 1, 0, 0.0, 0.0, one);
    controller.notify_model_updates().unwrap();
    let Some(Event::ModelUpdate(ModelUpdate::AudioSource {
        remains_unchanged, ..
    })) = controller.events().next()
    else {
        panic!("no event")
    };
    assert_eq!(
        remains_unchanged,
        ContentUpdateFlags::NOTE_REMAINS_UNCHANGED
    );
}

#[test]
fn a_notification_outside_notify_model_updates_is_recorded_and_counted() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    unsafe { ara_test_notify_source_content(0, host_ref("audio_source", 1), 0, 0.0, 0.0, 0) };
    assert_eq!(controller.counts().model_updates_outside, 1);
    assert_eq!(controller.events().count(), 1, "a dirty mark is never lost");
}

#[test]
fn a_stale_host_ref_answers_the_fallback_and_each_is_counted() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    let source = host_ref("audio_source", 1);
    let stale = |controller: &tutti_ara::DocumentController| controller.counts().stale_refs;
    // A wrong kind: the region's ref where a source is named.
    unsafe { ara_test_notify_source_content(0, host_ref("playback_region", 1), 0, 0.0, 0.0, 0) };
    assert_eq!(stale(&controller), 1);
    {
        let mut edit = controller.edit().unwrap();
        edit.destroy_playback_region(REGION).unwrap();
        edit.destroy_audio_modification(MODIFICATION).unwrap();
        edit.destroy_audio_source(SOURCE).unwrap();
    }
    // A destroyed source, named by a content change, by an analysis notice and by a reader request.
    unsafe { ara_test_notify_source_content(0, source, 0, 0.0, 0.0, 0) };
    assert_eq!(stale(&controller), 2);
    unsafe { ara_test_notify_analysis(0, source, 1, 0.5) };
    assert_eq!(stale(&controller), 3);
    assert_eq!(unsafe { ara_test_audio_create_reader(0, source, 0) }, 0);
    assert_eq!(stale(&controller), 4);
    assert_eq!(controller.events().count(), 0);
    assert!(controller.take_notices().is_empty());
}

#[test]
fn a_call_with_the_ref_of_a_controller_that_is_gone_is_a_late_call_and_never_a_crash() {
    let plug = plug();
    let init = plug.initialize();
    let mut first = plug.controller(&init, services());
    {
        let mut edit = first.edit().unwrap();
        edit.create_audio_source(SOURCE, &source_properties("src"))
            .unwrap();
    }
    let source = host_ref("audio_source", 1);
    let model_update = unsafe { ara_test_controller_host_ref(c"model_update".as_ptr()) };
    let audio = unsafe { ara_test_controller_host_ref(c"audio".as_ptr()) };
    first.close(plug.main).unwrap();
    // The plug-in still has the dead controller's refs: its late calls find a dead key.
    unsafe { ara_test_notify_document_data(model_update) };
    unsafe { ara_test_notify_source_content(model_update, source, 0, 0.0, 0.0, 0) };
    assert_eq!(unsafe { ara_test_audio_create_reader(audio, source, 0) }, 0);
    // A controller that is made afterwards counts them, process-wide: the dead one cannot.
    let second = plug.controller(&init, services());
    assert_eq!(second.counts().late_calls, 3);
    assert_eq!(
        second.counts().stale_refs,
        0,
        "none of them names this controller"
    );
}

#[test]
fn a_callback_from_another_thread_finds_its_controller() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    controller.enable_samples_access(SOURCE).unwrap();
    let source = host_ref("audio_source", 1);
    let reader = unsafe { ara_test_audio_create_reader(0, source, 0) };
    // The plug-in's globals are not thread-safe: one thread calls at a time (the main thread waits).
    std::thread::scope(|scope| {
        scope.spawn(|| {
            unsafe { ara_test_notify_source_content(0, source, 0, 0.0, 0.0, 0) };
            let mut out = vec![1.0_f32; 2 * 4];
            let ok = unsafe { ara_test_audio_read(0, reader, 0, 4, 2, 0, out.as_mut_ptr().cast()) };
            assert_eq!(ok, 0);
            assert!(out.iter().all(|v| *v == 0.0));
        });
    });
    assert_eq!(controller.counts().model_updates_outside, 1);
    assert_eq!(controller.counts().read_failures, 1);
    assert_eq!(controller.counts().stale_refs, 0);
    assert_eq!(controller.events().count(), 1);
}

#[test]
fn analysis_and_archive_progress_are_latest_value_notices() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    let source = host_ref("audio_source", 1);
    unsafe { ara_test_notify_analysis(0, source, 0, 0.1) };
    unsafe { ara_test_notify_analysis(0, source, 1, 0.6) };
    unsafe { ara_test_archive_progress(0, 0.25, 0) };
    unsafe { ara_test_archive_progress(0, 0.75, 0) };
    unsafe { ara_test_archive_progress(0, 0.5, 1) };
    let notices = controller.take_notices();
    assert_eq!(
        notices.analysis.len(),
        1,
        "one notice per source: the latest"
    );
    assert_eq!(notices.analysis[0].source, SOURCE);
    assert_eq!(notices.analysis[0].state, AnalysisState::Updated);
    assert_eq!(notices.analysis[0].progress.get(), 0.6);
    assert_eq!(notices.archiving.unwrap().get(), 0.75);
    assert_eq!(notices.unarchiving.unwrap().get(), 0.5);
    assert!(
        controller.take_notices().is_empty(),
        "a level is taken once"
    );
    // A value outside 0..=1 is a bad argument, not a notice.
    unsafe { ara_test_archive_progress(0, 7.0, 0) };
    assert!(controller.take_notices().is_empty());
    assert_eq!(controller.counts().bad_arguments, 1);
}

#[test]
fn the_default_audio_access_reads_silence_and_says_it_failed() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    controller.enable_samples_access(SOURCE).unwrap();
    let source = host_ref("audio_source", 1);
    let reader = unsafe { ara_test_audio_create_reader(0, source, 0) };
    assert_ne!(reader, 0);
    let mut out = vec![1.0_f32; 2 * 16];
    // SAFETY: two channels of 16 samples fit `out`.
    let ok = unsafe { ara_test_audio_read(0, reader, 0, 16, 2, 0, out.as_mut_ptr().cast()) };
    assert_eq!(ok, 0, "the read answers kARAFalse");
    assert!(
        out.iter().all(|v| *v == 0.0),
        "and fills the buffers with silence"
    );
    assert_eq!(controller.counts().read_failures, 1);
    // A 64-bit reader is filled at its width.
    let reader64 = unsafe { ara_test_audio_create_reader(0, source, 1) };
    let mut out = vec![1.0_f64; 2 * 16];
    let ok = unsafe { ara_test_audio_read(0, reader64, 0, 16, 2, 1, out.as_mut_ptr().cast()) };
    assert_eq!(ok, 0);
    assert!(out.iter().all(|v| *v == 0.0));
    unsafe { ara_test_audio_destroy_reader(0, reader) };
    unsafe { ara_test_audio_destroy_reader(0, reader) };
    assert_eq!(
        controller.counts().stale_refs,
        1,
        "a reader destroyed twice is stale the second time"
    );
}

#[test]
fn every_refused_read_still_fills_the_buffers_with_silence() {
    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, services());
    {
        let mut edit = controller.edit().unwrap();
        edit.create_audio_source(SOURCE, &source_properties("src"))
            .unwrap();
    }
    let source = host_ref("audio_source", 1);
    let audio = unsafe { ara_test_controller_host_ref(c"audio".as_ptr()) };
    let reader = unsafe { ara_test_audio_create_reader(0, source, 0) };
    let read = |cref: usize, reader: usize, count: i64| {
        let mut out = vec![1.0_f32; 2 * 8];
        let ok =
            unsafe { ara_test_audio_read(cref, reader, 0, count, 2, 0, out.as_mut_ptr().cast()) };
        assert_eq!(ok, 0);
        out
    };
    // A reader that was destroyed.
    unsafe { ara_test_audio_destroy_reader(0, reader) };
    assert!(
        read(0, reader, 8).iter().all(|v| *v == 0.0),
        "a stale reader"
    );
    assert_eq!(
        controller.counts().stale_refs,
        1,
        "the read of the destroyed reader"
    );
    // A reader whose controller names nothing: the read is a late call.
    let live = unsafe { ara_test_audio_create_reader(0, source, 0) };
    assert!(
        read(audio + 1, live, 8).iter().all(|v| *v == 0.0),
        "a forged controller ref"
    );
    // A length no buffer can have is refused, and counted as such.
    unsafe { ara_test_audio_read(0, live, 0, -1, 0, 0, std::ptr::null_mut()) };
    assert_eq!(controller.counts().bad_read_lengths, 1);
    assert_eq!(controller.counts().bad_arguments, 0);
    // And a controller that is gone.
    controller.close(plug.main).unwrap();
    assert!(
        read(audio, live, 8).iter().all(|v| *v == 0.0),
        "a controller that is gone"
    );
}

#[test]
fn the_default_archiving_is_empty_and_unreadable() {
    let plug = plug();
    let (_init, _controller) = graph(&plug, services());
    assert_eq!(unsafe { ara_test_archive_size(0, 0) }, 0);
    let mut byte = 0_u8;
    assert_eq!(
        unsafe { ara_test_archive_read(0, 0, 0, 1, (&raw mut byte).cast()) },
        0
    );
    assert_eq!(
        unsafe { ara_test_archive_write(0, 0, 0, 1, (&raw const byte).cast()) },
        0
    );
    let id = unsafe { std::ffi::CStr::from_ptr(ara_test_archive_document_id(0, 0)) };
    assert_eq!(id.to_bytes(), b"");
}
