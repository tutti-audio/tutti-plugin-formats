//! Every value an app can send between processes reads back as it was, and bytes that would make an
//! invalid value are refused. The bytes are `postcard`'s, a format that names no field and can lend
//! a string.

use std::fmt::Debug;
use tutti_buffers::ChannelCount;

use rgb::Rgb;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tutti_music::TimeSignature;
use tutti_units::{Beat, Cents, FrameOffset, Hz, Losses, Normalized, SampleRate, Samples, Seconds};

use crate::*;

fn bytes(value: &impl Serialize) -> Vec<u8> {
    postcard::to_allocvec(value).unwrap()
}

fn round<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: T) {
    assert_eq!(postcard::from_bytes::<T>(&bytes(&value)).unwrap(), value);
}

fn refused<T: DeserializeOwned + Debug>(wire: impl Serialize) {
    let read = postcard::from_bytes::<T>(&bytes(&wire));
    assert!(read.is_err(), "{read:?} was made from refused bytes");
}

fn seconds(value: f64) -> Seconds {
    Seconds::new(value)
}

fn playback(start: f64, duration: f64) -> TimeRange<PlaybackTime> {
    TimeRange::new(seconds(start), seconds(duration))
}

fn modification(start: f64, duration: f64) -> TimeRange<ModificationTime> {
    TimeRange::new(seconds(start), seconds(duration))
}

fn pid(text: &str) -> PersistentIdBuf {
    PersistentIdBuf::new(text).unwrap()
}

#[test]
fn ids_flags_and_plain_enums_read_back() {
    round(MusicalContextId::new(1));
    round(RegionSequenceId::new(2));
    round(AudioSourceId::new(3));
    round(AudioModificationId::new(4));
    round(PlaybackRegionId::new(u64::MAX));
    round(pid("an id"));
    round(playback(1.5, 2.5));
    round(modification(-1.0, 4.0));
    round(TransformationFlags::TIMESTRETCH | TransformationFlags::CONTENT_BASED_FADES);
    round(ContentUpdateFlags::NOTE_REMAINS_UNCHANGED | ContentUpdateFlags::all());
    round(Roles::EDITOR_VIEW | Roles::PLAYBACK_RENDERER);
    for content in [
        ContentTypeId::Notes,
        ContentTypeId::TempoEntries,
        ContentTypeId::BarSignatures,
        ContentTypeId::StaticTuning,
        ContentTypeId::KeySignatures,
        ContentTypeId::SheetChords,
    ] {
        round(content);
    }
    for state in [
        AnalysisState::Started,
        AnalysisState::Updated,
        AnalysisState::Completed,
    ] {
        round(state);
    }
    for grade in [
        ContentGrade::Initial,
        ContentGrade::Detected,
        ContentGrade::Adjusted,
        ContentGrade::Approved,
    ] {
        round(grade);
    }
    for generation in Generation::ALL {
        round(generation);
    }
    round(Companion::Clap);
    round(Companion::Vst3);
    round(Companion::Au);
    round(AssertMode::Count);
    round(AssertMode::Off);
    round(HostContentSubject::MusicalContext(MusicalContextId::new(5)));
    round(HostContentSubject::AudioSource(AudioSourceId::new(6)));
}

#[test]
fn properties_read_back_owned_or_borrowed_from_the_bytes() {
    let color = Rgb {
        r: 0.25,
        g: 0.5,
        b: 0.75,
    };
    let persistent = PersistentId::new("persistent").unwrap();

    let document = DocumentProperties::new().with_name("song");
    let wire = bytes(&document);
    assert_eq!(
        postcard::from_bytes::<DocumentProperties<'_>>(&wire).unwrap(),
        document
    );

    let context = MusicalContextProperties::new()
        .with_name("context")
        .with_order_index(3)
        .with_color(color);
    let wire = bytes(&context);
    assert_eq!(
        postcard::from_bytes::<MusicalContextProperties<'_>>(&wire).unwrap(),
        context
    );

    let sequence = RegionSequenceProperties::new(MusicalContextId::new(9))
        .with_name("track")
        .with_order_index(-4)
        .with_color(color);
    let wire = bytes(&sequence);
    assert_eq!(
        postcard::from_bytes::<RegionSequenceProperties<'_>>(&wire).unwrap(),
        sequence
    );

    for arrangement in [
        ChannelArrangement::Undefined,
        ChannelArrangement::Vst3(3),
        ChannelArrangement::CoreAudio((121 << 16) | 6),
        ChannelArrangement::ClapMap(vec![2, 1]),
        ChannelArrangement::ClapAmbisonic(ClapAmbisonic::new(1, 4).unwrap()),
    ] {
        let source = AudioSourceProperties::new(
            persistent,
            Samples::new(1234),
            SampleRate::new(96_000.0).unwrap(),
            ChannelCount::STEREO,
        )
        .with_channel_arrangement(arrangement)
        .with_name("take")
        .with_merits_64_bit_samples(true);
        let wire = bytes(&source);
        assert_eq!(
            postcard::from_bytes::<AudioSourceProperties<'_>>(&wire).unwrap(),
            source
        );
    }

    let edit = AudioModificationProperties::new(persistent).with_name("edit");
    let wire = bytes(&edit);
    assert_eq!(
        postcard::from_bytes::<AudioModificationProperties<'_>>(&wire).unwrap(),
        edit
    );

    let region = PlaybackRegionProperties::new(
        RegionSequenceId::new(8),
        modification(1.0, 2.0),
        playback(3.0, 4.0),
    )
    .with_transformation(TransformationFlags::TIMESTRETCH)
    .with_name("clip")
    .with_color(color);
    let wire = bytes(&region);
    assert_eq!(
        postcard::from_bytes::<PlaybackRegionProperties<'_>>(&wire).unwrap(),
        region
    );

    // The borrowed and the owned id are the same bytes.
    assert_eq!(bytes(&persistent), bytes(&persistent.to_owned_id()));
    let wire = bytes(&persistent);
    assert_eq!(
        postcard::from_bytes::<PersistentId<'_>>(&wire).unwrap(),
        persistent
    );
}

#[test]
fn filters_and_a_view_selection_read_back() {
    round(StoreFilter::new());
    round(
        StoreFilter::new()
            .with_document_data(true)
            .with_source(AudioSourceId::new(1))
            .with_modification(AudioModificationId::new(2)),
    );
    round(
        RestoreFilter::new()
            .with_document_data(true)
            .with_source(PersistentId::new("a").unwrap(), AudioSourceId::new(1))
            .with_modification(PersistentId::new("b").unwrap(), AudioModificationId::new(2)),
    );
    round(
        ViewSelection::new()
            .with_regions([PlaybackRegionId::new(1), PlaybackRegionId::new(2)])
            .with_sequences([RegionSequenceId::new(3)])
            .with_time_range(playback(4.0, 5.0)),
    );
    round(ViewSelection::new());
}

fn host_events() -> [HostContentEvent; 6] {
    let mut note = Note::new(seconds(1.0), seconds(2.0))
        .with_pitch(Hz::new(440.0), tutti_music::Note::A4)
        .with_volume(Normalized::new(0.5).unwrap());
    note.attack = seconds(0.25);
    note.signal_duration = seconds(3.0);
    let mut offsets = [Cents::new(0.0); 12];
    for (value, cents) in offsets.iter_mut().zip(1..) {
        *value = Cents::new(f64::from(cents));
    }
    let used = std::array::from_fn(|i| i % 3 == 0);
    let intervals = [0xFF, 0, 3, 0, 5, 0, 0, 7, 0, 9, 11, 13];
    [
        HostContentEvent::Note(note),
        HostContentEvent::Tempo(TempoEntry::new(seconds(1.5), Beat::new(3.0))),
        HostContentEvent::Bar(BarSignature::new(
            TimeSignature::from_numbers(7, 8).unwrap(),
            Beat::new(4.0),
        )),
        HostContentEvent::Tuning(Tuning::new(Hz::new(442.0), 2, offsets).with_name("just")),
        HostContentEvent::Key(KeySignature::new(-1, used, Beat::new(8.0)).with_name("F")),
        HostContentEvent::Chord(Chord::new(1, -2, intervals, Beat::new(9.0)).with_name("C13")),
    ]
}

#[test]
fn content_of_every_type_reads_back() {
    for event in host_events() {
        assert!(event.is_valid(), "{event:?}");
        round(event);
    }
    round(Note::new(seconds(0.0), seconds(1.0)));
}

#[test]
fn events_and_notices_read_back() {
    let remains = ContentUpdateFlags::TIMING_REMAINS_UNCHANGED;
    let requests = [
        PlaybackRequest::Start,
        PlaybackRequest::Stop,
        PlaybackRequest::SetPosition(seconds(2.0)),
        PlaybackRequest::SetCycle(TimeRange::new(seconds(1.0), seconds(3.0))),
        PlaybackRequest::EnableCycle(true),
    ];
    let updates = [
        ModelUpdate::AudioSource {
            id: AudioSourceId::new(1),
            range: Some(modification(1.0, 2.0)),
            remains_unchanged: remains,
        },
        ModelUpdate::AudioModification {
            id: AudioModificationId::new(2),
            range: None,
            remains_unchanged: remains,
        },
        ModelUpdate::PlaybackRegion {
            id: PlaybackRegionId::new(3),
            range: Some(playback(3.0, 4.0)),
            remains_unchanged: remains,
        },
    ];
    for update in updates {
        round(Event::ModelUpdate(update));
    }
    for request in requests {
        round(Event::PlaybackRequest(request));
    }
    round(Event::DocumentDataChanged);

    let analysis = AnalysisNotice {
        source: AudioSourceId::new(4),
        state: AnalysisState::Updated,
        progress: Normalized::new(0.5).unwrap(),
    };
    let failure = ReadFailure {
        audio_source: AudioSourceId::new(5),
        error: ReadError::new("the disk went away"),
    };
    round(analysis);
    round(failure.clone());
    let mut notices = Notices::default();
    round(notices.clone());
    notices.analysis = vec![analysis];
    notices.archiving = Some(Normalized::new(0.25).unwrap());
    notices.unarchiving = Some(Normalized::new(0.75).unwrap());
    notices.read_failures = vec![failure];
    round(notices);
}

#[test]
fn the_facts_of_audio_archives_algorithms_and_assertions_read_back() {
    round(ReaderFormat {
        channels: ChannelCount::from_count(6),
        sample_rate: SampleRate::new(44_100.0).unwrap(),
        frames: Samples::new(99),
        is_64_bit: true,
    });
    round(FrameOffset::new(-5));
    round(ArchiveInfo {
        bytes: 7,
        document_archive_id: pid("archive"),
    });
    round(ChunkInfo {
        bytes: 8,
        document_archive_id: pid("archive"),
        open_automatically: true,
        persistent_id: pid("source"),
    });
    for index in [0_i32, 3, i32::MAX] {
        let wire = bytes(&index);
        let read: AlgorithmIndex = postcard::from_bytes(&wire).unwrap();
        assert_eq!(read.get(), index as usize);
        assert_eq!(bytes(&read), wire);
    }
    round(AlgorithmProperties {
        persistent_id: pid("algorithm"),
        name: "Melodic".to_owned(),
    });
    round(AssertCounts {
        unspecified: 1,
        invalid_argument: 2,
        invalid_state: 3,
        invalid_thread: 4,
        other: 5,
    });
    round(Assertion {
        category: 2,
        diagnosis: "diagnosis".to_owned(),
        operation: "operation".to_owned(),
    });
    round(Counts {
        stale_refs: 1,
        panics: 2,
        read_failures: 3,
        concurrent_reads: 4,
        off_model_thread: 5,
        model_updates_outside: 6,
        bad_arguments: 7,
        bad_read_lengths: 8,
        late_archive_calls: 9,
        concurrent_archive_calls: 10,
        bad_content: 11,
        realtime_reads: 12,
        realtime_requests: 13,
        playback_requests_lost: Losses::lost(14),
        bad_head_tail_times: 15,
        wrong_thread_calls: 16,
        late_calls: 17,
        leaked_controllers: 18,
    });
}

#[test]
fn an_error_keeps_its_kind_reason_and_cause_text() {
    for kind in [
        ErrorKind::Refused,
        ErrorKind::Gone,
        ErrorKind::Busy,
        ErrorKind::InvalidInput,
        ErrorKind::Incompatible,
        ErrorKind::NotFound,
        ErrorKind::Unsupported,
        ErrorKind::Malformed,
        ErrorKind::Panicked,
        ErrorKind::Io,
    ] {
        round(kind);
        let read: Error = postcard::from_bytes(&bytes(&Error::new(kind, "why"))).unwrap();
        assert_eq!((read.kind(), read.reason()), (kind, "why"));
        assert!(std::error::Error::source(&read).is_none());
    }
    let cause = std::io::Error::other(Chain);
    let error = Error::with_source(ErrorKind::Io, "store", "the stream failed", cause);
    let read: Error = postcard::from_bytes(&bytes(&error)).unwrap();
    assert_eq!(
        (read.kind(), read.reason()),
        (ErrorKind::Io, "store: the stream failed")
    );
    let text = std::error::Error::source(&read).unwrap().to_string();
    assert_eq!(text, "outer: inner");
    // Read back and sent on, it says the same.
    assert_eq!(bytes(&read), bytes(&error));
}

#[test]
fn a_read_error_keeps_its_message_and_its_cause_text() {
    let error = ReadError::new(Chain);
    let read: ReadError = postcard::from_bytes(&bytes(&error)).unwrap();
    assert_eq!(read.to_string(), "outer");
    let cause = std::error::Error::source(&read).unwrap();
    assert_eq!(cause.source().unwrap().to_string(), "inner");
    assert_eq!(bytes(&read), bytes(&error));
}

/// "outer", caused by "inner".
#[derive(Debug)]
struct Chain;

#[derive(Debug)]
struct Inner;

impl std::fmt::Display for Chain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("outer")
    }
}

impl std::fmt::Display for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("inner")
    }
}

impl std::error::Error for Chain {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&Inner)
    }
}

impl std::error::Error for Inner {}

/// The fields of a `FactoryInfo`, in its order.
type Factory = (
    Companion,
    i32,
    i32,
    [&'static str; 6],
    Vec<&'static str>,
    Vec<ContentTypeId>,
    TransformationFlags,
    bool,
);

fn factory(lowest: i32, highest: i32, flags: TransformationFlags) -> Factory {
    (
        Companion::Clap,
        lowest,
        highest,
        ["id", "name", "maker", "url", "version", "archive"],
        vec!["older", "oldest"],
        vec![ContentTypeId::Notes, ContentTypeId::SheetChords],
        flags,
        true,
    )
}

#[test]
fn factory_facts_read_back_and_a_range_that_is_empty_or_one_sided_is_refused() {
    let (low, high) = (
        Generation::V2_0Final.to_raw(),
        Generation::V2_3Final.to_raw(),
    );
    let wire = bytes(&factory(
        low,
        high,
        TransformationFlags::CONTENT_BASED_FADES,
    ));
    let info: FactoryInfo = postcard::from_bytes(&wire).unwrap();
    assert_eq!(bytes(&info), wire);
    assert_eq!(info.companion(), Companion::Clap);
    assert_eq!(info.generations(), Generation::ALL);
    assert_eq!(
        [
            info.factory_id(),
            info.plug_in_name(),
            info.manufacturer_name(),
            info.information_url(),
            info.version(),
            info.document_archive_id(),
        ],
        ["id", "name", "maker", "url", "version", "archive"]
    );
    assert!(
        info.compatible_document_archive_ids()
            .eq(["older", "oldest"])
    );
    assert_eq!(
        info.analyzeable_content_types(),
        [ContentTypeId::Notes, ContentTypeId::SheetChords]
    );
    assert_eq!(
        info.supported_transformations(),
        TransformationFlags::CONTENT_BASED_FADES
    );
    assert!(info.supports_storing_audio_file_chunks());

    refused::<FactoryInfo>(factory(high, low, TransformationFlags::NO_CHANGES));
    refused::<FactoryInfo>(factory(
        low,
        high,
        TransformationFlags::CONTENT_BASED_FADE_AT_HEAD,
    ));
    refused::<FactoryInfo>(factory(
        low,
        high,
        TransformationFlags::CONTENT_BASED_FADE_AT_TAIL,
    ));
}

#[test]
fn service_facts_read_back_and_a_figure_above_the_maximum_is_refused() {
    let most = HostServicesBuilder::MAX_PLAYBACK_REQUESTS;
    let regions = HostServicesBuilder::MAX_REGIONS;
    for wire in [
        (true, false, Some(most), regions),
        (false, true, None, 7_usize),
    ] {
        let wire = bytes(&wire);
        let facts: ServiceFacts = postcard::from_bytes(&wire).unwrap();
        assert_eq!(bytes(&facts), wire);
    }
    let facts: ServiceFacts =
        postcard::from_bytes(&bytes(&(true, false, Some(3_usize), 4_usize))).unwrap();
    assert!(facts.model_updates());
    assert!(!facts.content_access());
    assert_eq!(facts.playback_requests(), Some(3));
    assert_eq!(facts.max_regions(), 4);

    refused::<ServiceFacts>((true, true, Some(most + 1), 1_usize));
    refused::<ServiceFacts>((true, true, None::<usize>, regions + 1));
}

#[test]
fn head_and_tail_times_read_back_and_a_negative_or_unbounded_one_is_refused() {
    round(HeadTail::new(seconds(1.0), seconds(2.0)).unwrap());
    round(HeadTail::new(seconds(0.0), seconds(0.0)).unwrap());
    for (head, tail) in [
        (-1.0, 0.0),
        (0.0, -1.0),
        (f64::NAN, 0.0),
        (0.0, f64::INFINITY),
    ] {
        refused::<HeadTail>((head, tail));
        assert_eq!(HeadTail::new(seconds(head), seconds(tail)), None);
    }
}

#[test]
fn a_persistent_id_that_is_not_one_is_refused_wherever_it_is_read() {
    for text in ["", "a\0b", "é"] {
        refused::<PersistentIdBuf>(text);
        refused::<ArchiveInfo>((1_u64, text));
        assert!(postcard::from_bytes::<PersistentId<'_>>(&bytes(&text)).is_err());
        assert!(
            postcard::from_bytes::<AudioModificationProperties<'_>>(&bytes(&(None::<&str>, text)))
                .is_err()
        );
        refused::<RestoreFilter>((false, vec![(text, 1_u64)], Vec::<(&str, u64)>::new()));
    }
    // The same shape with a good id is read, so the refusals above are of the id.
    round(
        postcard::from_bytes::<RestoreFilter>(&bytes(&(
            false,
            vec![("a", 1_u64)],
            Vec::<(&str, u64)>::new(),
        )))
        .unwrap(),
    );
}

#[test]
fn an_ambisonic_arrangement_a_negative_algorithm_and_a_chord_byte_the_header_does_not_list_are_refused()
 {
    refused::<ClapAmbisonic>((2_u32, 0_u32));
    refused::<ClapAmbisonic>((0_u32, 5_u32));
    refused::<AlgorithmIndex>(-1_i32);

    let chord = Chord::new(0, 0, [0; 12], Beat::new(0.0));
    let mut value: Value = serde_json::to_value(&chord).unwrap();
    assert!(serde_json::from_value::<Chord>(value.clone()).is_ok());
    value["intervals"][3] = json!(8);
    assert!(serde_json::from_value::<Chord>(value).is_err());
}

#[test]
fn a_time_that_is_not_finite_is_refused_inside_a_value() {
    for time in [f64::NAN, f64::INFINITY] {
        refused::<TempoEntry>((time, 0.0_f64));
        refused::<TimeRange<PlaybackTime>>((time, 1.0_f64));
        refused::<PlaybackRequest>((2_u32, time));
    }
}
