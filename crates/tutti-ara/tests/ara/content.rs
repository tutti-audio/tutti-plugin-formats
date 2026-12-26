//! The content the plug-in reads: its types, grades and time domains, and the analysis requests. The plug-in
//! synthesizes each event from its index (see `c/ara_test_plugin.c`), so every expected value is computed
//! here.

use tutti_ara::{
    BarSignature, Chord, ContentGrade, ContentTypeId, ErrorKind, KeySignature, ModificationTime,
    Note, PlaybackTime, TempoEntry, TimeRange, Tuning,
};
use tutti_units::Seconds;

use crate::host_side::{MODIFICATION, REGION, SOURCE, graph, services};
use crate::rig::*;

fn range<D>(start: f64, duration: f64) -> TimeRange<D> {
    TimeRange::new(Seconds::new(start), Seconds::new(duration))
}

#[test]
fn notes_have_the_pitch_and_frequency_the_plug_in_left_undefined_as_none() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, "content source 1 10 1 2 4 -1 0\n");
    let availability = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
    assert_eq!(availability.grade(), ContentGrade::Adjusted);
    let reader = controller.content_reader(availability, None).unwrap();
    assert_eq!(reader.len(), 4);
    let notes: Vec<Note> = reader.map(Result::unwrap).collect();
    for (i, note) in notes.iter().enumerate() {
        let index = i as i32;
        assert_eq!(
            note.frequency.map(|f| f.get()),
            (i % 2 == 0).then(|| 440.0 + f64::from(index)),
            "frequency of {i}"
        );
        assert_eq!(
            note.pitch.map(|pitch| pitch.semitones_above_c0() + 12),
            (i % 3 != 2).then_some(60 + index),
            "pitch of {i}"
        );
        assert_eq!(note.volume.get(), 0.5);
        assert_eq!(note.start.get(), 0.5 * f64::from(index));
        assert_eq!(
            (
                note.attack.get(),
                note.duration.get(),
                note.signal_duration.get()
            ),
            (0.01, 0.25, 0.3)
        );
    }
    // The series of calls is the header's, in order, and the reader is destroyed.
    let n = names();
    let tail: Vec<&str> = n
        .iter()
        .skip_while(|n| *n != "isAudioSourceContentAvailable")
        .map(String::as_str)
        .collect();
    assert_eq!(
        tail,
        [
            "isAudioSourceContentAvailable",
            "getAudioSourceContentGrade",
            "createAudioSourceContentReader",
            "getContentReaderEventCount",
            "getContentReaderDataForEvent",
            "getContentReaderDataForEvent",
            "getContentReaderDataForEvent",
            "getContentReaderDataForEvent",
            "destroyContentReader",
        ]
    );
}

#[test]
fn every_content_type_reads_as_its_own_event_type() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(
        &mut controller,
        "content source 1 20 1 1 3 -1 0\ncontent source 1 21 1 3 2 -1 0\ncontent source 1 31 1 0 1 -1 0\ncontent source 1 42 1 2 2 -1 0\ncontent source 1 45 1 1 2 -1 0\n",
    );
    macro_rules! read {
        ($ty:ty) => {{
            let availability = controller.content::<$ty, _>(SOURCE).unwrap().unwrap();
            controller
                .content_reader(availability, None)
                .unwrap()
                .map(Result::unwrap)
                .collect::<Vec<$ty>>()
        }};
    }
    let tempo = read!(TempoEntry);
    assert_eq!(
        tempo
            .iter()
            .map(|t| (t.time.get(), t.quarter.get()))
            .collect::<Vec<_>>(),
        [(0.0, 0.0), (0.5, 1.0), (1.0, 2.0)]
    );
    let bars = read!(BarSignature);
    assert_eq!(
        bars.iter()
            .map(|b| {
                (
                    b.signature.beats_per_bar().get(),
                    b.signature.note_value().get(),
                    b.position.get(),
                )
            })
            .collect::<Vec<_>>(),
        [(3, 4, 0.0), (4, 4, 4.0)]
    );
    let tuning = read!(Tuning);
    assert_eq!(tuning.len(), 1);
    assert_eq!(tuning[0].concert_pitch.get(), 432.0);
    assert_eq!(tuning[0].root, 0);
    assert_eq!(tuning[0].offsets[3].get(), 30.0);
    assert_eq!(tuning[0].name.as_deref(), Some("Just"));
    let keys = read!(KeySignature);
    assert_eq!(
        keys.iter()
            .map(|k| (k.root, k.position.get()))
            .collect::<Vec<_>>(),
        [(-1, 0.0), (0, 4.0)]
    );
    assert_eq!(
        keys[0].used,
        [
            true, false, true, false, true, true, false, true, false, true, false, true
        ]
    );
    assert_eq!(keys[1].name.as_deref(), Some("Major"));
    let chords = read!(Chord);
    assert_eq!(
        chords
            .iter()
            .map(|c| (c.root, c.bass, c.position.get()))
            .collect::<Vec<_>>(),
        [(0, -1, 0.0), (1, -1, 2.0)]
    );
    assert_eq!(chords[0].intervals, [1, 3, 5, 13, 255, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(chords[0].name.as_deref(), Some("C\u{25b3}"));
}

#[test]
fn what_is_not_available_is_none_and_a_grade_outside_the_header_is_malformed() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(
        &mut controller,
        "content source 1 10 1 9 0 -1 0\ncontent region 1 10 0 3 0 -1 0\n",
    );
    assert!(controller.content::<Tuning, _>(SOURCE).unwrap().is_none());
    // Not available: the grade is not asked.
    assert!(controller.content::<Note, _>(REGION).unwrap().is_none());
    assert_eq!(lines("getPlaybackRegionContentGrade").len(), 0);
    let error = controller.content::<Note, _>(SOURCE).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
    // An object the controller does not hold is refused before the plug-in.
    let before = log().len();
    let error = controller
        .content::<Note, _>(tutti_ara::AudioSourceId::new(9))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(log().len(), before);
}

#[test]
fn a_range_is_in_the_domain_of_its_target_and_reaches_the_plug_in_unchanged() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(
        &mut controller,
        "content source 1 10 1 1 0 -1 0\ncontent modification 1 10 1 1 0 -1 0\ncontent region 1 10 1 1 0 -1 0\n",
    );
    let a = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
    let r = controller
        .content_reader(a, Some(range::<ModificationTime>(1.5, 2.0)))
        .unwrap();
    drop(r);
    let a = controller
        .content::<Note, _>(MODIFICATION)
        .unwrap()
        .unwrap();
    drop(
        controller
            .content_reader(a, Some(range::<ModificationTime>(0.25, 4.0)))
            .unwrap(),
    );
    let a = controller.content::<Note, _>(REGION).unwrap().unwrap();
    drop(
        controller
            .content_reader(a, Some(range::<PlaybackTime>(10.0, 1.0)))
            .unwrap(),
    );
    drop(controller.content_reader(a, None).unwrap());
    let creates: Vec<String> = log()
        .into_iter()
        .filter(|line| line.contains("ContentReader ref"))
        .collect();
    assert_eq!(
        creates,
        [
            "createAudioSourceContentReader ref=0x30001 type=10 range=1.5,2",
            "createAudioModificationContentReader ref=0x40001 type=10 range=0.25,4",
            "createPlaybackRegionContentReader ref=0x50001 type=10 range=10,1",
            "createPlaybackRegionContentReader ref=0x50001 type=10 range=NULL",
        ]
    );
    // A range that is not a range is refused before the plug-in.
    let before = log().len();
    let error = controller
        .content_reader(a, Some(range::<PlaybackTime>(f64::NAN, 1.0)))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    let error = controller
        .content_reader(a, Some(range::<PlaybackTime>(0.0, -1.0)))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    assert_eq!(log().len(), before);
}

#[test]
fn an_event_the_plug_in_does_not_give_is_an_error_in_the_series_and_the_rest_reads() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, "content source 1 20 1 1 3 1 0\n");
    let a = controller
        .content::<TempoEntry, _>(SOURCE)
        .unwrap()
        .unwrap();
    let items: Vec<_> = controller.content_reader(a, None).unwrap().collect();
    assert_eq!(items.len(), 3);
    assert!(items[0].is_ok() && items[2].is_ok());
    assert_eq!(items[1].as_ref().unwrap_err().kind(), ErrorKind::Malformed);
}

#[test]
fn a_reader_left_open_keeps_the_model_busy_and_a_dropped_one_does_not() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, "content source 1 10 1 1 1 -1 0\n");
    let a = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
    drop(controller.content_reader(a, None).unwrap());
    controller.edit().unwrap().finish();
    std::mem::forget(controller.content_reader(a, None).unwrap());
    let error = controller.edit().map(|_| ()).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    let error = controller.notify_model_updates().unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    assert_eq!(lines("destroyContentReader").len(), 1);
}

/// The header allows no other call to the controller while a reader is open, so a forgotten one goes first:
/// the source's access can then be disabled before the source is destroyed.
#[test]
fn a_forgotten_reader_is_destroyed_first_when_the_controller_closes() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(&mut controller, "content source 1 10 1 1 1 -1 0\n");
    controller.enable_samples_access(SOURCE).unwrap();
    let a = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
    controller.edit().unwrap().suspend();
    std::mem::forget(controller.content_reader(a, None).unwrap());
    let before = names().len();
    assert!(controller.resume_edit().is_none());
    controller.close(plug.main).unwrap();
    let after = names().split_off(before);
    assert_eq!(
        after[..3],
        [
            "destroyContentReader",
            "enableAudioSourceSamplesAccess",
            "endEditing"
        ]
    );
    assert_eq!(lines("destroyContentReader").len(), 1);
}

#[test]
fn an_analysis_is_requested_in_one_call_for_types_the_plug_in_offers() {
    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    configure(
        &mut controller,
        "content source 1 10 1 0 0 -1 1\nnotify analysis 1 0 0\nnotify analysis 1 1 0.5\nnotify analysis 1 2 1\n",
    );
    controller
        .request_analysis(SOURCE, &[ContentTypeId::Notes, ContentTypeId::TempoEntries])
        .unwrap();
    assert_eq!(
        lines("requestAudioSourceContentAnalysis"),
        ["requestAudioSourceContentAnalysis ref=0x30001 types=10,20"]
    );
    assert!(controller.analysis_incomplete::<Note>(SOURCE).unwrap());
    assert!(
        !controller
            .analysis_incomplete::<TempoEntry>(SOURCE)
            .unwrap()
    );
    // The progress the plug-in reports is the latest state, with the last progress.
    controller.notify_model_updates().unwrap();
    let notices = controller.take_notices();
    assert_eq!(notices.analysis.len(), 1);
    assert_eq!(
        notices.analysis[0].state,
        tutti_ara::AnalysisState::Completed
    );
    assert_eq!(notices.analysis[0].progress.get(), 1.0);

    // Refused before the plug-in: nothing, a type the factory does not offer, an unknown source.
    let error = controller.request_analysis(SOURCE, &[]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    let error = controller
        .request_analysis(SOURCE, &[ContentTypeId::Notes, ContentTypeId::SheetChords])
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidInput);
    let error = controller
        .request_analysis(tutti_ara::AudioSourceId::new(9), &[ContentTypeId::Notes])
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound);
    assert_eq!(lines("requestAudioSourceContentAnalysis").len(), 1);
}

#[test]
fn the_preserving_query_is_the_plug_ins_answer_per_modification_and_refused_outside_its_context() {
    use tutti_ara::{AudioModificationId, AudioModificationProperties};

    let plug = plug();
    let (_init, mut controller) = graph(&plug, services());
    let second = AudioModificationId::new(2);
    controller
        .edit()
        .unwrap()
        .create_audio_modification(
            second,
            SOURCE,
            &AudioModificationProperties::new(pid("two")),
        )
        .unwrap();
    configure(&mut controller, "preserving 1 1\npreserving 2 0\n");
    assert!(controller.preserves_source_signal(MODIFICATION).unwrap());
    assert!(!controller.preserves_source_signal(second).unwrap());
    assert_eq!(
        lines("isAudioModificationPreservingAudioSourceSignal"),
        [
            "isAudioModificationPreservingAudioSourceSignal ref=0x40001",
            "isAudioModificationPreservingAudioSourceSignal ref=0x40002",
        ]
    );
    // The answer is the plug-in's current one, not a cached one.
    configure(&mut controller, "preserving 1 0\n");
    assert!(!controller.preserves_source_signal(MODIFICATION).unwrap());

    // An unknown modification is refused before the plug-in is asked.
    let asked = lines("isAudioModificationPreservingAudioSourceSignal").len();
    let error = controller
        .preserves_source_signal(AudioModificationId::new(9))
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::NotFound, "{error}");
    // So is a query while a content reader is open.
    configure(&mut controller, "content source 1 10 1 1 1 -1 0\n");
    let a = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
    std::mem::forget(controller.content_reader(a, None).unwrap());
    let error = controller
        .preserves_source_signal(MODIFICATION)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Busy, "{error}");
    assert_eq!(
        lines("isAudioModificationPreservingAudioSourceSignal").len(),
        asked
    );
}

#[test]
fn a_plug_in_without_the_preserving_call_is_malformed() {
    let plug = plug();
    unsafe { ara_test_set_missing(c"isAudioModificationPreservingAudioSourceSignal".as_ptr()) };
    let (_init, controller) = graph(&plug, services());
    let error = controller
        .preserves_source_signal(MODIFICATION)
        .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
}

/// The plug-in with one source that claims `count` notes.
fn claiming(count: i32) -> (Plug, tutti_ara::Initialized, tutti_ara::DocumentController) {
    let plug = plug();
    let (init, mut controller) = graph(&plug, services());
    configure(
        &mut controller,
        &format!("content source 1 10 1 2 {count} -1 0\n"),
    );
    unsafe { ara_test_log_clear() };
    (plug, init, controller)
}

#[test]
fn an_event_count_above_what_a_host_reads_is_malformed_and_the_reader_is_destroyed() {
    for count in [(1 << 20) + 1, i32::MAX] {
        let (_plug, _init, mut controller) = claiming(count);
        let availability = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
        let error = controller.content_reader(availability, None).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::Malformed, "{error}");
        assert_eq!(lines("destroyContentReader").len(), 1);
    }
}

#[test]
fn an_event_count_of_the_most_a_host_reads_is_read() {
    let (_plug, _init, mut controller) = claiming(1 << 20);
    let availability = controller.content::<Note, _>(SOURCE).unwrap().unwrap();
    let reader = controller.content_reader(availability, None).unwrap();
    assert_eq!(reader.len(), 1 << 20);
}
