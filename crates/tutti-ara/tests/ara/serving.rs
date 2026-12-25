//! What an app that serves a plug-in from another process needs: a cycle it can leave open between calls, the
//! services as facts and as the app's own objects, a wake for a playback request, the event queue on its side of
//! the channel, and reads on memory of its own.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::TrySendError;
use tutti_ara::tutti_buffers::ChannelCount;

use tutti_ara::{
    AudioAccess, AudioBuffers, AudioReader, AudioSourceId, ChannelLengthError, Companion,
    ContentAccess, ContentGrade, ContentTypeId, ContentUpdateFlags, ErrorKind, Event, EventQueue,
    HostContentRequest, HostContentSource, HostContentSubject, HostServices, ModelUpdate,
    MusicalContextId, MusicalContextProperties, PlaybackRequest, ReadError, ReaderFormat,
    RegionSequenceId, RegionSequenceProperties, TimeRange,
};
use tutti_units::{FrameOffset, SampleRate, Samples, Seconds};

use crate::host_side::graph;
use crate::rig::*;

#[test]
fn a_cycle_left_open_is_one_cycle_across_the_guards_that_resume_it() {
    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().build());
    assert!(controller.resume_edit().is_none());
    // SAFETY: the log is the test plug-in's, under `plug`'s lock.
    unsafe { ara_test_log_clear() };

    let context = MusicalContextId::new(1);
    let mut edit = controller.edit().unwrap();
    edit.create_musical_context(context, &MusicalContextProperties::new())
        .unwrap();
    edit.suspend();

    assert_eq!(controller.edit().unwrap_err().kind(), ErrorKind::Busy);
    assert_eq!(
        controller.notify_model_updates().unwrap_err().kind(),
        ErrorKind::Busy
    );
    assert!(lines("endEditing").is_empty());

    let mut edit = controller.resume_edit().expect("the cycle is open");
    edit.create_region_sequence(
        RegionSequenceId::new(1),
        &RegionSequenceProperties::new(context),
    )
    .unwrap();
    edit.finish();

    assert_eq!(lines("beginEditing").len(), 1);
    assert_eq!(lines("endEditing").len(), 1);
    assert_eq!(lines("notifyModelUpdates").len(), 1);
    assert!(controller.resume_edit().is_none());

    // A resumed guard that is dropped ends the cycle, without the notification.
    controller.edit().unwrap().suspend();
    drop(controller.resume_edit());
    assert_eq!(lines("endEditing").len(), 2);
    assert_eq!(lines("notifyModelUpdates").len(), 1);
}

#[test]
fn a_controller_dropped_with_its_cycle_left_open_ends_it() {
    let plug = plug();
    let init = plug.initialize();
    let mut controller = plug.controller(&init, builder().build());
    // SAFETY: as above.
    unsafe { ara_test_log_clear() };
    controller.edit().unwrap().suspend();
    drop(controller);
    assert_eq!(lines("endEditing").len(), 1);
    assert_eq!(lines("destroyDocumentController").len(), 1);
}

#[test]
fn a_queued_playback_request_wakes_the_app_and_a_dropped_one_does_not() {
    let plug = plug();
    let wakes = Arc::new(AtomicUsize::new(0));
    let woken = Arc::clone(&wakes);
    let services = builder()
        .with_playback_requests(1)
        .with_playback_notify(move || {
            woken.fetch_add(1, Ordering::Relaxed);
        })
        .build();
    let (_init, mut controller) = graph(&plug, services);
    let start = || {
        // SAFETY: the door reads only what the controller's creation recorded.
        unsafe { ara_test_playback(0, 0, 0.0, 0.0) };
    };
    start();
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    start();
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    assert_eq!(controller.events().count(), 1);
}

/// Content that answers one grade, so the app's object is told apart.
struct Graded;

impl ContentAccess for Graded {
    fn grade(&mut self, _: HostContentSubject, _: ContentTypeId) -> Option<ContentGrade> {
        Some(ContentGrade::Adjusted)
    }

    fn reader(
        &mut self,
        _: HostContentRequest,
        _: ContentTypeId,
    ) -> Option<Box<dyn HostContentSource>> {
        None
    }
}

/// Audio with no samples.
struct Refusing;

impl AudioAccess for Refusing {
    fn open(
        &self,
        source: AudioSourceId,
        _: ReaderFormat,
    ) -> Result<Box<dyn AudioReader>, ReadError> {
        Err(ReadError::new(format!("no samples for {}", source.get())))
    }
}

#[test]
fn the_services_give_their_facts_and_the_apps_own_access() {
    let bare = HostServices::builder(Refusing).build();
    let facts = bare.facts();
    assert!(!facts.model_updates());
    assert!(!facts.content_access());
    assert_eq!(facts.playback_requests(), None);
    assert_eq!(facts.max_regions(), 4_096);
    assert!(bare.with_content(|_| ()).is_none());
    assert!(bare.playback_notify().is_none());

    let content_only = HostServices::builder(Refusing)
        .with_content_access(Graded)
        .build()
        .facts();
    assert!(!content_only.model_updates());
    assert!(content_only.content_access());

    let woken = Arc::new(AtomicUsize::new(0));
    let full = HostServices::builder(Refusing)
        .with_model_updates()
        .with_content_access(Graded)
        .with_playback_requests(5)
        .with_playback_notify({
            let woken = Arc::clone(&woken);
            move || {
                woken.fetch_add(1, Ordering::Relaxed);
            }
        })
        .with_max_regions(7)
        .build();
    let facts = full.facts();
    assert!(facts.model_updates());
    assert!(facts.content_access());
    assert_eq!(facts.playback_requests(), Some(5));
    assert_eq!(facts.max_regions(), 7);

    let grade = full.with_content(|content| {
        content.grade(
            HostContentSubject::AudioSource(AudioSourceId::new(1)),
            ContentTypeId::Notes,
        )
    });
    assert_eq!(grade, Some(Some(ContentGrade::Adjusted)));
    let audio: Arc<dyn AudioAccess> = Arc::clone(full.audio_access());
    assert!(Arc::ptr_eq(&audio, full.audio_access()));
    assert!(!Arc::ptr_eq(&audio, bare.audio_access()));
    full.playback_notify().expect("it was given one")();
    assert_eq!(woken.load(Ordering::Relaxed), 1);
}

#[test]
fn the_factorys_facts_are_the_factorys() {
    let plug = plug();
    let factory = plug.factory(Companion::Vst3);
    let info = factory.info().clone();
    assert_eq!(info.companion(), Companion::Vst3);
    assert_eq!(info.document_archive_id(), ARCHIVE_ID);
}

#[test]
fn a_readers_format_is_made_as_the_app_is_given_it() {
    let format = ReaderFormat::new(
        ChannelCount::STEREO,
        SampleRate::HZ_48000,
        Samples::new(100),
    );
    assert_eq!(
        (format.channels, format.is_64_bit),
        (ChannelCount::STEREO, false)
    );
    assert_eq!(format.sample_rate, SampleRate::HZ_48000);
    assert_eq!(format.frames, Samples::new(100));
    let wide = format.with_64_bit();
    assert!(wide.is_64_bit);
    assert_eq!(
        (wide.channels, wide.frames),
        (ChannelCount::STEREO, Samples::new(100))
    );
}

/// Writes the channel's number plus the position into every sample.
struct Numbered;

impl AudioReader for Numbered {
    fn read(
        &mut self,
        position: FrameOffset,
        buffers: &mut AudioBuffers<'_>,
    ) -> Result<(), ReadError> {
        for channel in 0..buffers.channels().count() {
            let value = position.get() + channel as i64;
            if let Some(samples) = buffers.channel_f32(channel) {
                samples[0] += value as f32;
            }
            if let Some(samples) = buffers.channel_f64(channel) {
                samples[0] += value as f64;
            }
        }
        Ok(())
    }
}

#[test]
fn a_reader_reads_into_the_callers_own_memory_which_it_finds_silent() {
    let mut planar = [7.0_f32; 6];
    let mut buffers = AudioBuffers::from_f32(Samples::new(3), planar.chunks_mut(3)).unwrap();
    assert_eq!(
        (buffers.frames(), buffers.channels()),
        (Samples::new(3), ChannelCount::STEREO)
    );
    assert!(!buffers.is_64_bit());
    assert!(buffers.channel_f64(0).is_none());
    assert!(buffers.channel_f32(2).is_none());
    Numbered.read(FrameOffset::new(10), &mut buffers).unwrap();
    assert_eq!(planar, [10.0, 0.0, 0.0, 11.0, 0.0, 0.0]);

    let (mut left, mut right) = ([7.0_f64; 2], [7.0_f64; 2]);
    let mut buffers =
        AudioBuffers::from_f64(Samples::new(2), [&mut left[..], &mut right[..]]).unwrap();
    assert!(buffers.is_64_bit());
    assert!(buffers.channel_f32(0).is_none());
    Numbered.read(FrameOffset::new(20), &mut buffers).unwrap();
    assert_eq!((left, right), ([20.0, 0.0], [21.0, 0.0]));
}

#[test]
fn a_channel_of_another_length_is_refused_by_its_index_and_lengths() {
    let (mut four, mut three) = ([0.0_f32; 4], [0.0_f32; 3]);
    let refused =
        AudioBuffers::from_f32(Samples::new(4), [&mut four[..], &mut three[..]]).unwrap_err();
    let ChannelLengthError {
        channel,
        len,
        frames,
        ..
    } = refused;
    assert_eq!((channel, len, frames), (1, 3, 4));
    let mut five = [0.0_f64; 5];
    let refused = AudioBuffers::from_f64(Samples::new(4), [&mut five[..]]).unwrap_err();
    assert_eq!((refused.channel, refused.len, refused.frames), (0, 5, 4));
}

fn update(id: u64, start: f64, duration: f64, remains: ContentUpdateFlags) -> Event {
    Event::ModelUpdate(ModelUpdate::AudioSource {
        id: AudioSourceId::new(id),
        range: Some(TimeRange::new(Seconds::new(start), Seconds::new(duration))),
        remains_unchanged: remains,
    })
}

#[test]
fn an_apps_queue_joins_the_updates_of_one_object_and_forgets_a_destroyed_one() {
    let mut queue = EventQueue::default();
    queue
        .push(update(1, 1.0, 2.0, ContentUpdateFlags::all()))
        .unwrap();
    queue
        .push(update(2, 0.0, 1.0, ContentUpdateFlags::empty()))
        .unwrap();
    queue
        .push(update(
            1,
            4.0,
            2.0,
            ContentUpdateFlags::NOTE_REMAINS_UNCHANGED,
        ))
        .unwrap();
    queue.push(Event::DocumentDataChanged).unwrap();
    queue.forget_source(AudioSourceId::new(2));
    assert_eq!(
        queue.pop(),
        Some(update(
            1,
            1.0,
            5.0,
            ContentUpdateFlags::NOTE_REMAINS_UNCHANGED
        ))
    );
    assert_eq!(queue.pop(), Some(Event::DocumentDataChanged));
    assert_eq!(queue.pop(), None);
}

#[test]
fn an_apps_queue_forgets_a_modification_and_a_region() {
    let mut queue = EventQueue::default();
    let modification = tutti_ara::AudioModificationId::new(1);
    let region = tutti_ara::PlaybackRegionId::new(1);
    queue
        .push(Event::ModelUpdate(ModelUpdate::AudioModification {
            id: modification,
            range: None,
            remains_unchanged: ContentUpdateFlags::empty(),
        }))
        .unwrap();
    queue
        .push(Event::ModelUpdate(ModelUpdate::PlaybackRegion {
            id: region,
            range: None,
            remains_unchanged: ContentUpdateFlags::empty(),
        }))
        .unwrap();
    queue.forget_modification(modification);
    queue.forget_region(region);
    assert_eq!(queue.pop(), None);
}

#[test]
fn an_apps_queue_takes_commands_up_to_its_capacity_and_replaces_a_level() {
    let mut queue = EventQueue::with_request_capacity(1);
    let at = |seconds| Event::PlaybackRequest(PlaybackRequest::SetPosition(Seconds::new(seconds)));
    let start = Event::PlaybackRequest(PlaybackRequest::Start);
    let stop = Event::PlaybackRequest(PlaybackRequest::Stop);
    queue.push(at(1.0)).unwrap();
    queue.push(start).unwrap();
    assert_eq!(queue.push(stop), Err(TrySendError::Full(stop)));
    queue.push(at(2.0)).unwrap();
    assert_eq!(queue.pop(), Some(at(2.0)));
    assert_eq!(queue.pop(), Some(start));
    assert_eq!(queue.pop(), None);
}
